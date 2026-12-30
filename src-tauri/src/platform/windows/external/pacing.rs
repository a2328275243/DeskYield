//! Windows pressure guard. No suspend, terminate, EmptyWorkingSet or commit
//! allocation failures are used here. The target remains schedulable.
use super::{api, check, raw, validated};
use crate::{
    model::{DyResult, MIB, ProcessRow},
    policy::Plan,
};
use std::{
    collections::{HashMap, HashSet},
    os::windows::io::OwnedHandle,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::{FILETIME, HANDLE, WAIT_TIMEOUT},
    System::{Memory::*, ProcessStatus::*, Threading::*},
};

type Identity = (u32, u64);

#[derive(Debug, Clone, Copy)]
struct Limits {
    min: usize,
    max: usize,
    flags: u32,
}

fn limits(h: HANDLE) -> DyResult<Limits> {
    let (mut min, mut max, mut flags) = (0, 0, 0);
    // SAFETY: query the handle that passed the account and creation-time checks.
    unsafe {
        check(GetProcessWorkingSetSizeEx(
            h, &mut min, &mut max, &mut flags,
        ))
        .map_err(api)?;
    }
    Ok(Limits { min, max, flags })
}
fn set_limits(h: HANDLE, base: Limits, cap: Option<u64>) -> DyResult<()> {
    let mut flags = if base.flags & QUOTA_LIMITS_HARDWS_MIN_ENABLE != 0 {
        QUOTA_LIMITS_HARDWS_MIN_ENABLE
    } else {
        QUOTA_LIMITS_HARDWS_MIN_DISABLE
    };
    let max = if let Some(mib) = cap {
        if !(64..=4_194_304).contains(&mib) {
            return Err("badResidentCap".into());
        }
        let bytes = usize::try_from(mib * MIB).map_err(|_| "badResidentCap")?;
        if bytes < base.min
            || (base.flags & QUOTA_LIMITS_HARDWS_MAX_ENABLE != 0 && bytes > base.max)
        {
            return Err("existingCap".into());
        }
        flags |= QUOTA_LIMITS_HARDWS_MAX_ENABLE;
        bytes
    } else {
        flags |= if base.flags & QUOTA_LIMITS_HARDWS_MAX_ENABLE != 0 {
            QUOTA_LIMITS_HARDWS_MAX_ENABLE
        } else {
            QUOTA_LIMITS_HARDWS_MAX_DISABLE
        };
        base.max
    };
    // SAFETY: the quota changes page residency only. It neither frees virtual
    // memory nor caps commitment. The previous minimum is always preserved.
    unsafe { check(SetProcessWorkingSetSizeEx(h, base.min, max, flags)).map_err(api)? }
    let actual = limits(h)?;
    let mask = QUOTA_LIMITS_HARDWS_MIN_ENABLE | QUOTA_LIMITS_HARDWS_MAX_ENABLE;
    if actual.flags & mask != flags & mask || actual.max != max {
        return Err("limitReadback".into());
    }
    Ok(())
}

fn memory_priority(h: HANDLE) -> DyResult<u32> {
    let mut v = MEMORY_PRIORITY_INFORMATION::default();
    unsafe {
        check(GetProcessInformation(
            h,
            ProcessMemoryPriority,
            (&mut v as *mut MEMORY_PRIORITY_INFORMATION).cast(),
            size_of_val(&v) as u32,
        ))
        .map_err(api)?
    }
    Ok(v.MemoryPriority)
}
fn set_memory_priority(h: HANDLE, value: u32) -> DyResult<()> {
    let v = MEMORY_PRIORITY_INFORMATION {
        MemoryPriority: value,
    };
    unsafe {
        check(SetProcessInformation(
            h,
            ProcessMemoryPriority,
            (&v as *const MEMORY_PRIORITY_INFORMATION).cast(),
            size_of_val(&v) as u32,
        ))
        .map_err(api)?
    }
    if memory_priority(h)? != value {
        return Err("limitReadback".into());
    }
    Ok(())
}

struct Reading {
    time: Instant,
    io: u64,
    cpu: u64,
    faults: u32,
}
fn sample(h: HANDLE) -> Option<Reading> {
    let (mut t0, mut t1, mut k, mut u) = (
        FILETIME::default(),
        FILETIME::default(),
        FILETIME::default(),
        FILETIME::default(),
    );
    let mut counts = PROCESS_MEMORY_COUNTERS::default();
    let mut io = IO_COUNTERS::default();
    // SAFETY: counters only. No memory contents, arguments or user data.
    unsafe {
        if GetProcessTimes(h, &mut t0, &mut t1, &mut k, &mut u) == 0
            || K32GetProcessMemoryInfo(h, &mut counts, size_of::<PROCESS_MEMORY_COUNTERS>() as u32)
                == 0
            || GetProcessIoCounters(h, &mut io) == 0
        {
            return None;
        }
    }
    let ticks = |t: FILETIME| (u64::from(t.dwHighDateTime) << 32) + u64::from(t.dwLowDateTime);
    Some(Reading {
        time: Instant::now(),
        io: io.ReadTransferCount.wrapping_add(io.WriteTransferCount),
        cpu: ticks(k) + ticks(u),
        faults: counts.PageFaultCount,
    })
}

#[derive(Default)]
struct Watch {
    last: Option<Reading>,
    stale: Duration,
    faults: u64,
    hot: u8,
}
impl Watch {
    fn step(&mut self, next: Reading) -> bool {
        if let Some(prev) = self.last.as_ref() {
            let elapsed = next.time.saturating_duration_since(prev.time);
            if elapsed < Duration::from_millis(450) {
                return false;
            }
            self.faults =
                (next.faults.wrapping_sub(prev.faults) as f64 / elapsed.as_secs_f64()) as u64;
            // Soft faults count, too. A false alarm safely relaxes, never clamps down.
            self.hot = if self.faults > 2048 {
                self.hot.saturating_add(1)
            } else {
                0
            };
            if next.cpu == prev.cpu && next.io == prev.io {
                self.stale += elapsed
            } else {
                self.stale = Duration::ZERO
            }
        }
        self.last = Some(next);
        self.hot >= 2 || self.faults > 16384 || self.stale >= Duration::from_secs(8)
    }
}

struct Protection {
    process: OwnedHandle,
    original: Limits,
    cap: Option<u64>,
    priority: Option<u32>,
    memory: Option<u32>,
    manual: bool,
    watch: Watch,
}
impl Protection {
    fn new(id: Identity, manual: bool) -> DyResult<Self> {
        let access = PROCESS_SET_QUOTA
            | PROCESS_QUERY_INFORMATION
            | if manual { 0 } else { PROCESS_SET_INFORMATION };
        let process = validated(id.0, id.1, access)?;
        let original = limits(raw(&process))?;
        let watch = Watch {
            last: sample(raw(&process)),
            ..Default::default()
        };
        Ok(Self {
            process,
            original,
            cap: None,
            priority: None,
            memory: None,
            manual,
            watch,
        })
    }
    fn alive(&self) -> bool {
        unsafe { WaitForSingleObject(raw(&self.process), 0) == WAIT_TIMEOUT }
    }
    fn cap(&mut self, target: Option<u64>) -> DyResult<()> {
        let h = raw(&self.process);
        if let Some(current) = self.cap {
            let existing = limits(h)?;
            if existing.flags & QUOTA_LIMITS_HARDWS_MAX_ENABLE == 0
                || existing.max as u64 != current * MIB
            {
                self.cap = None;
                return Err("externalOverride".into());
            }
        }
        if self.cap == target {
            return Ok(());
        }
        match set_limits(h, self.original, target) {
            Ok(()) => {
                self.cap = target;
                Ok(())
            }
            Err(e) => {
                if e == "limitReadback" {
                    let _ = set_limits(h, self.original, None);
                    self.cap = None;
                }
                Err(e)
            }
        }
    }
    fn tune(&mut self, priority: bool, memory: bool, cap: Option<u64>) -> DyResult<()> {
        let h = raw(&self.process);
        // Never raise an externally configured idle priority.
        let current = unsafe { GetPriorityClass(h) };
        if priority && self.priority.is_none() && current == NORMAL_PRIORITY_CLASS {
            unsafe { check(SetPriorityClass(h, BELOW_NORMAL_PRIORITY_CLASS)).map_err(api)? }
            self.priority = Some(current);
        } else if !priority && let Some(old) = self.priority {
            if current == BELOW_NORMAL_PRIORITY_CLASS {
                unsafe {
                    check(SetPriorityClass(h, old)).map_err(api)?;
                }
            }
            self.priority = None;
        }
        if memory && self.memory.is_none() {
            let current = memory_priority(h)?;
            if current > MEMORY_PRIORITY_BELOW_NORMAL {
                set_memory_priority(h, MEMORY_PRIORITY_BELOW_NORMAL)?;
                self.memory = Some(current)
            }
        } else if !memory && let Some(old) = self.memory {
            if memory_priority(h)? == MEMORY_PRIORITY_BELOW_NORMAL {
                set_memory_priority(h, old)?
            }
            self.memory = None;
        }
        self.cap(cap)
    }
    fn restore(&mut self) -> DyResult<()> {
        if !self.alive() {
            return Ok(());
        }
        let caps = self.cap(None);
        let h = raw(&self.process);
        let mut other = Ok(());
        if let Some(was) = self.memory
            && memory_priority(h) == Ok(MEMORY_PRIORITY_BELOW_NORMAL)
        {
            other = set_memory_priority(h, was);
            if other.is_ok() {
                self.memory = None
            }
        }
        if let Some(was) = self.priority
            && unsafe { GetPriorityClass(h) } == BELOW_NORMAL_PRIORITY_CLASS
        {
            let ok = unsafe { check(SetPriorityClass(h, was)).map_err(api) };
            if ok.is_ok() {
                self.priority = None
            }
            other = other.and(ok);
        }
        caps.and(other)
    }
}
impl Drop for Protection {
    fn drop(&mut self) {
        let _ = self.restore();
    }
}

#[derive(Default)]
pub(super) struct Pacing {
    active: HashMap<Identity, Protection>,
    cooldown: HashMap<Identity, (Instant, &'static str)>,
}
impl Pacing {
    pub fn manual(&mut self, id: Identity, mib: u64) -> DyResult<()> {
        if !(64..=4_194_304).contains(&mib) {
            return Err("badResidentCap".into());
        }
        self.release(id)?;
        let mut guard = Protection::new(id, true)?;
        guard.cap(Some(mib))?;
        self.active.insert(id, guard);
        Ok(())
    }
    pub fn release(&mut self, id: Identity) -> DyResult<()> {
        self.cooldown.remove(&id);
        if let Some(mut g) = self.active.remove(&id)
            && let Err(e) = g.restore()
        {
            self.active.insert(id, g);
            return Err(e);
        }
        Ok(())
    }
    pub fn restore_all(&mut self) -> DyResult<()> {
        let mut errors = Vec::new();
        for id in self.active.keys().copied().collect::<Vec<_>>() {
            if let Err(e) = self.release(id) {
                errors.push(e)
            }
        }
        self.cooldown.clear();
        errors.into_iter().next().map_or(Ok(()), Err)
    }
    pub fn engaged(&self) -> bool {
        !self.active.is_empty()
    }
    pub fn adjust(&mut self, rows: &mut [ProcessRow], plan: &mut Plan) {
        let mut valid = HashSet::new();
        let indices: HashMap<_, _> = rows.iter().enumerate().map(|(i, p)| (p.pid, i)).collect();
        self.cooldown
            .retain(|_, (t, _)| t.elapsed() < Duration::from_secs(45));
        for d in &mut plan.entries {
            let Some(&idx) = indices.get(&d.pid) else {
                continue;
            };
            let row = &mut rows[idx];
            let Some(c) = row.control.as_mut() else {
                if d.state == "yield" {
                    d.state = "watch";
                    d.reason = "unverified";
                }
                d.priority = false;
                d.memory_priority = false;
                d.resident_mib = None;
                continue;
            };
            let Ok(birth) = c.birth.parse() else { continue };
            let key = (row.pid, birth);
            valid.insert(key);
            let manual = self.active.get(&key).is_some_and(|g| g.manual);
            if let Some((_, why)) = self.cooldown.get(&key) {
                d.state = "cooldown";
                d.reason = why;
            }
            let needs = d.state == "yield" && row.worker;
            if needs && !self.active.contains_key(&key) {
                match Protection::new(key, false) {
                    Ok(lease) => {
                        self.active.insert(key, lease);
                    }
                    Err(err) => {
                        d.state = "denied";
                        d.error = Some(err);
                        self.cooldown.insert(key, (Instant::now(), "permissions"));
                    }
                }
            }
            let mut release = !manual && !needs;
            if let Some(g) = self.active.get_mut(&key) {
                if let Some(next) = sample(raw(&g.process)) {
                    if g.watch.step(next) {
                        let cause = if g.watch.stale >= Duration::from_secs(8) {
                            "noProgress"
                        } else {
                            "faults"
                        };
                        self.cooldown.insert(key, (Instant::now(), cause));
                        d.state = "cooldown";
                        d.reason = cause;
                        release = true;
                    }
                } else {
                    d.state = "cooldown";
                    d.reason = "lostCounters";
                    release = true;
                    self.cooldown.insert(key, (Instant::now(), "lostCounters"));
                }
                d.stale_secs = g.watch.stale.as_secs() as u32;
                d.fault_rate = Some(g.watch.faults);
                if manual && !release {
                    d.state = "manual";
                    d.reason = "user"
                }
                if !release
                    && !manual
                    && let Err(e) = g.tune(d.priority, d.memory_priority, d.resident_mib)
                {
                    d.error = Some(e);
                    d.state = "denied";
                    release = true;
                    self.cooldown.insert(key, (Instant::now(), "permissions"));
                }
            }
            if release
                && let Some(mut g) = self.active.remove(&key)
                && let Err(err) = g.restore()
            {
                d.state = "denied";
                d.error = Some(err);
                self.active.insert(key, g);
            }
            let active = self.active.get(&key);
            d.priority = active.is_some_and(|g| g.priority.is_some());
            d.memory_priority = active.is_some_and(|g| g.memory.is_some());
            d.resident_mib = active.and_then(|g| g.cap);
            c.resident_cap_mib = d.resident_mib;
            if c.limit.is_some() && d.state != "cooldown" && d.error.is_none() {
                d.state = "manual";
                d.reason = "user"
            }
        }
        self.active
            .retain(|key, g| valid.contains(key) && g.alive());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn watchdog_relaxes_residency_during_thrashing_or_missing_progress() {
        let start = Instant::now();
        let sample = |second, cpu, faults| Reading {
            time: start + Duration::from_secs(second),
            io: 0,
            cpu,
            faults,
        };
        let mut w = Watch::default();
        assert!(!w.step(sample(0, 0, 0)));
        assert!(!w.step(sample(1, 1, 3000)));
        assert!(w.step(sample(2, 2, 7000)));
        let mut idle = Watch::default();
        assert!(!idle.step(sample(0, 0, 0)));
        assert!(!idle.step(sample(6, 0, 0)));
        assert!(idle.step(sample(8, 0, 0)));
        assert!(!idle.step(sample(9, 1, 0)));
    }
}

#[cfg(test)]
mod memory_integration {
    use super::*;
    use crate::policy::Directive;
    use std::{
        io::{BufRead, BufReader, Write},
        os::windows::{io::AsRawHandle, process::CommandExt},
        process::{Command, Stdio},
        thread,
    };

    #[test]
    #[ignore = "standalone worker for the bounded memory and heartbeat test"]
    fn resident_fixture() {
        if std::env::var_os("DY_MEMORY_WORKER").is_none() {
            return;
        }
        let mut data = vec![0u8; 288 * 1024 * 1024];
        for (i, page) in data.chunks_mut(4096).enumerate() {
            page[0] = (i % 239 + 1) as u8;
        }
        println!("fixture-ready");
        let signal = |expected: &str| {
            let mut cmd = String::new();
            std::io::stdin().read_line(&mut cmd).unwrap();
            assert_eq!(cmd.trim(), expected);
        };
        signal("go");
        let start = Instant::now();
        let mut checksum = 0u64;
        for i in 0..85 {
            // 8 MiB active data, a much larger cold allocation and a regular heartbeat.
            for j in (0..8 * 1024 * 1024).step_by(4096) {
                checksum = checksum.wrapping_add(data[j] as u64);
            }
            println!("pulse {i} {}", start.elapsed().as_millis());
            thread::sleep(Duration::from_millis(65));
        }
        assert!(checksum > 0);
        println!("waiting-for-input");
        signal("continue");
        for (i, page) in data.chunks(4096).enumerate() {
            assert_eq!(page[0], (i % 239 + 1) as u8);
        }
        println!("fixture-complete");
    }
    fn bytes(h: HANDLE) -> (u64, u64) {
        let mut m = PROCESS_MEMORY_COUNTERS_EX::default();
        assert_ne!(
            unsafe {
                K32GetProcessMemoryInfo(
                    h,
                    (&mut m as *mut PROCESS_MEMORY_COUNTERS_EX).cast(),
                    size_of_val(&m) as u32,
                )
            },
            0
        );
        (m.WorkingSetSize as u64 / MIB, m.PrivateUsage as u64 / MIB)
    }
    #[test]
    fn working_set_control_preserves_data_and_heartbeat() {
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args([
                "--ignored",
                "--exact",
                "platform::windows::external::pacing::memory_integration::resident_fixture",
                "--nocapture",
            ])
            .creation_flags(CREATE_NO_WINDOW)
            .env("DY_MEMORY_WORKER", "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut lines = BufReader::new(child.stdout.take().unwrap())
            .lines()
            .map_while(Result::ok);
        assert!(lines.by_ref().any(|s| s.contains("fixture-ready")));
        let pid = child.id();
        let h = child.as_raw_handle().cast();
        let birth = super::super::birth(h).unwrap();
        let before = bytes(h);
        let original = limits(h).unwrap();
        let priority = unsafe { GetPriorityClass(h) };
        let page_priority = memory_priority(h).unwrap();
        assert!(
            before.0 > 224,
            "need warm working set for this test: {before:?}"
        );
        let mut controller = Pacing::default();
        let mut rows = vec![ProcessRow {
            pid,
            parent: Some(std::process::id()),
            name: "fixture.exe".into(),
            agent: None,
            worker: true,
            started: 1,
            elapsed: 0,
            cpu: 1.,
            memory_mib: before.0 as f64,
            ports: Vec::new(),
            alerts: Vec::new(),
            control: Some(crate::model::ExternalIdentity {
                birth: birth.to_string(),
                limit: None,
                resident_cap_mib: None,
            }),
        }];
        let mut directive = Directive::new(pid, "yield", "physical");
        directive.priority = true;
        directive.memory_priority = true;
        directive.resident_mib = Some(192);
        let mut plan = Plan {
            entries: vec![directive],
            ..Default::default()
        };
        controller.adjust(&mut rows, &mut plan);
        assert!(plan.entries[0].error.is_none(), "{:?}", plan.entries[0]);
        assert_eq!(limits(h).unwrap().max, 192 * MIB as usize);
        assert_ne!(limits(h).unwrap().flags & QUOTA_LIMITS_HARDWS_MAX_ENABLE, 0);
        let mut input = child.stdin.take().unwrap();
        writeln!(input, "go").unwrap();
        let mut beats = vec![];
        for line in lines.by_ref() {
            if line.contains("waiting-for-input") {
                break;
            }
            if line.starts_with("pulse ") {
                beats.push(
                    line.split_whitespace()
                        .last()
                        .unwrap()
                        .parse::<u64>()
                        .unwrap(),
                );
                if beats.len() % 12 == 0 {
                    controller.adjust(&mut rows, &mut plan);
                    assert_eq!(plan.entries[0].resident_mib, Some(192));
                }
            }
        }
        let gap = beats.windows(2).map(|v| v[1] - v[0]).max().unwrap_or(0);
        assert_eq!(beats.len(), 85);
        assert_eq!(limits(h).unwrap().max, 192 * MIB as usize);
        let reduced = bytes(h);
        println!("Memory MiB (resident, private), before {before:?}, capped {reduced:?}");
        assert!(reduced.0 < before.0 && reduced.0 <= 205);
        // Simulate a quiet client waiting for a response. The watchdog must
        // restore limits and leave the process alive and able to accept input.
        let t = Instant::now();
        while t.elapsed() < Duration::from_secs(15) {
            thread::sleep(Duration::from_millis(1000));
            controller.adjust(&mut rows, &mut plan);
            if plan.entries[0].state == "cooldown" {
                break;
            }
        }
        assert_eq!(plan.entries[0].reason, "noProgress");
        assert!(plan.entries[0].stale_secs >= 8);
        assert!(child.try_wait().unwrap().is_none());
        println!(
            "No-progress relief at {} seconds, worker still alive",
            plan.entries[0].stale_secs
        );
        plan.entries[0].state = "yield";
        plan.entries[0].resident_mib = Some(192);
        controller.adjust(&mut rows, &mut plan);
        assert_eq!(plan.entries[0].state, "cooldown");
        assert_eq!(plan.entries[0].resident_mib, None);
        assert_eq!(unsafe { GetPriorityClass(h) }, priority);
        assert_eq!(memory_priority(h).unwrap(), page_priority);
        let restored = limits(h).unwrap();
        assert_eq!(
            restored.flags & QUOTA_LIMITS_HARDWS_MAX_ENABLE,
            original.flags & QUOTA_LIMITS_HARDWS_MAX_ENABLE
        );
        assert_eq!(restored.max, original.max);
        controller.manual((pid, birth), 176).unwrap();
        assert_eq!(limits(h).unwrap().max, 176 * MIB as usize);
        controller.release((pid, birth)).unwrap();
        assert_eq!(limits(h).unwrap().max, original.max);
        writeln!(input, "continue").unwrap();
        let done = lines.any(|s| s.contains("fixture-complete"));
        println!(
            "Heartbeat received {}, maximum gap {gap} ms. Original quota restored: {restored:?}",
            beats.len()
        );
        assert_eq!(beats.len(), 85);
        assert!(done && child.wait().unwrap().success());
    }
}
