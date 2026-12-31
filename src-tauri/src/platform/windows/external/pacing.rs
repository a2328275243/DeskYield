//! Windows pressure guard. No suspend, terminate, EmptyWorkingSet or commit
//! allocation failures are used here. The target remains schedulable.
use super::recovery::{Ticket, Undo};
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(super) struct Limits {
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
pub(super) fn observed_cap(h: HANDLE) -> Option<f64> {
    let actual = limits(h).ok()?;
    Some(if actual.flags & QUOTA_LIMITS_HARDWS_MAX_ENABLE != 0 {
        actual.max as f64 / MIB as f64
    } else {
        0.
    })
}
pub(super) fn current_cap(key: Identity) -> Option<f64> {
    let (_, born, cap) = crate::evidence::win::query_process(key.0, observed_cap)?;
    (born == key.1).then_some(cap).flatten()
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
    slow: u8,
    recent_cpu: f64,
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
            // Treat CPU time as a progress hint only. A sustained rate collapse
            // must coincide with faults and no I/O before relaxing early.
            let rate =
                next.cpu.saturating_sub(prev.cpu) as f64 / 10_000_000. / elapsed.as_secs_f64();
            let stalled = self.recent_cpu > 0.20
                && rate < self.recent_cpu * 0.1
                && self.faults > 256
                && next.io == prev.io;
            self.slow = if stalled {
                self.slow.saturating_add(1)
            } else {
                0
            };
            if !stalled {
                self.recent_cpu = (self.recent_cpu * 0.75).max(rate);
            }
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
        self.hot >= 2
            || self.slow >= 2
            || self.faults > 16384
            || self.stale >= Duration::from_secs(8)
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
    resident_undo: Option<Ticket>,
    priority_undo: Option<Ticket>,
    page_undo: Option<Ticket>,
    soft_candidate: Option<Limits>,
}
fn disarm(t: &mut Option<Ticket>) {
    if let Some(mut g) = t.take() {
        g.disarm()
    }
}
pub(super) fn recover(process: &OwnedHandle, undo: Undo) {
    let h = raw(process);
    match undo {
        Undo::Resident { before, applied }
            if limits(h).is_ok_and(|l| {
                l.flags & QUOTA_LIMITS_HARDWS_MAX_ENABLE != 0
                    && l.max as u64 == applied.saturating_mul(MIB)
                    && l.min == before.min
            }) =>
        {
            let _ = set_limits(h, before, None);
        }
        Undo::Priority if unsafe { GetPriorityClass(h) } == BELOW_NORMAL_PRIORITY_CLASS => {
            let _ = unsafe { SetPriorityClass(h, NORMAL_PRIORITY_CLASS) };
        }
        Undo::Pages { prior } if memory_priority(h) == Ok(MEMORY_PRIORITY_BELOW_NORMAL) => {
            let _ = set_memory_priority(h, prior);
        }
        _ => {}
    }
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
            resident_undo: None,
            priority_undo: None,
            page_undo: None,
            soft_candidate: None,
        })
    }
    fn alive(&self) -> bool {
        unsafe { WaitForSingleObject(raw(&self.process), 0) == WAIT_TIMEOUT }
    }
    fn check_owned_settings(&mut self) -> DyResult<()> {
        let h = raw(&self.process);
        if self.soft_candidate.is_some() {
            return Err("externalOverride".into());
        }
        // Revalidate manual caps too. A different application may have
        // changed these settings since we last confirmed them.
        self.cap(self.cap)?;
        if self.priority.is_some() {
            let now = unsafe { GetPriorityClass(h) };
            if now == 0 {
                return Err(api(std::io::Error::last_os_error()));
            }
            if now != BELOW_NORMAL_PRIORITY_CLASS {
                self.priority = None;
                disarm(&mut self.priority_undo);
                return Err("externalOverride".into());
            }
        }
        if self.memory.is_some() && memory_priority(h)? != MEMORY_PRIORITY_BELOW_NORMAL {
            self.memory = None;
            disarm(&mut self.page_undo);
            return Err("externalOverride".into());
        }
        Ok(())
    }
    fn verify_cap(&mut self, observed: Limits) -> DyResult<()> {
        let Some(current) = self.cap else {
            return if observed == self.original {
                Ok(())
            } else {
                Err("externalOverride".into())
            };
        };
        let same_min = observed.min == self.original.min
            && (observed.flags ^ self.original.flags) & QUOTA_LIMITS_HARDWS_MIN_ENABLE == 0;
        let hard = observed.flags & QUOTA_LIMITS_HARDWS_MAX_ENABLE != 0;
        if same_min && hard && observed.max as u64 == current * MIB {
            return Ok(());
        }
        // Windows can retain our hard flag when another program lowers the
        // numeric target. Preserve the external value and mode by default.
        // Offer a separate, confirmed action only for a soft -> hard change
        // that we applied and independently verified on this process.
        if same_min
            && hard
            && self.original.flags & QUOTA_LIMITS_HARDWS_MAX_ENABLE == 0
            && observed.max > 0
            && (observed.max as u64) < current * MIB
        {
            self.soft_candidate = Some(observed);
        }
        self.cap = None;
        disarm(&mut self.resident_undo);
        Err("externalOverride".into())
    }
    fn cap(&mut self, target: Option<u64>) -> DyResult<()> {
        let h = raw(&self.process);
        if self.cap.is_some() {
            self.verify_cap(limits(h)?)?;
        }
        if self.cap == target {
            return Ok(());
        }
        // An automatic adjustment never takes ownership of a pre-existing
        // external ceiling. A manual lower cap preserves the original settings.
        if target.is_some()
            && self.cap.is_none()
            && !self.manual
            && self.original.flags & QUOTA_LIMITS_HARDWS_MAX_ENABLE != 0
        {
            return Err("existingCap".into());
        }
        let mut ticket = target
            .map(|applied| {
                Ticket::arm(
                    &self.process,
                    Undo::Resident {
                        before: self.original,
                        applied,
                    },
                )
            })
            .transpose()?;
        if let Some(t) = ticket.as_mut() {
            // An external controller may have changed the limit while the
            // recovery registration was in flight. Recheck before applying.
            self.verify_cap(limits(h)?)?;
            t.retry_on_drop();
        }
        match set_limits(h, self.original, target) {
            Ok(()) => {
                disarm(&mut self.resident_undo);
                self.resident_undo = ticket;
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
            let mut t = Ticket::arm(&self.process, Undo::Priority)?;
            unsafe { check(SetPriorityClass(h, BELOW_NORMAL_PRIORITY_CLASS)).map_err(api)? }
            t.retry_on_drop();
            self.priority_undo = Some(t);
            self.priority = Some(current);
        } else if !priority && let Some(old) = self.priority {
            if current == BELOW_NORMAL_PRIORITY_CLASS {
                unsafe {
                    check(SetPriorityClass(h, old)).map_err(api)?;
                }
            }
            self.priority = None;
            disarm(&mut self.priority_undo);
        }
        if memory && self.memory.is_none() {
            let current = memory_priority(h)?;
            if current > MEMORY_PRIORITY_BELOW_NORMAL {
                let mut t = Ticket::arm(&self.process, Undo::Pages { prior: current })?;
                t.retry_on_drop();
                set_memory_priority(h, MEMORY_PRIORITY_BELOW_NORMAL)?;
                self.page_undo = Some(t);
                self.memory = Some(current)
            }
        } else if !memory && let Some(old) = self.memory {
            if memory_priority(h)? == MEMORY_PRIORITY_BELOW_NORMAL {
                set_memory_priority(h, old)?
            }
            self.memory = None;
            disarm(&mut self.page_undo);
        }
        if self.cap == cap {
            Ok(())
        } else {
            self.cap(cap)
        }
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
                disarm(&mut self.page_undo);
                self.memory = None
            }
        }
        if let Some(was) = self.priority
            && unsafe { GetPriorityClass(h) } == BELOW_NORMAL_PRIORITY_CLASS
        {
            let ok = unsafe { check(SetPriorityClass(h, was)).map_err(api) };
            if ok.is_ok() {
                disarm(&mut self.priority_undo);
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

struct SoftChoice {
    change: u32,
    observed: Limits,
    at: Instant,
}
const REVIEW_WINDOW: Duration = Duration::from_secs(300);

#[derive(Default)]
pub(super) struct Pacing {
    active: HashMap<Identity, Protection>,
    cooldown: HashMap<Identity, (Instant, &'static str)>,
    setbacks: HashMap<Identity, (Instant, u8)>,
    soft_choices: HashMap<Identity, SoftChoice>,
    sequence: u32,
}
fn retry_delay(failures: u8) -> Duration {
    Duration::from_secs((45u64 << failures.saturating_sub(1).min(3)).min(300))
}
fn hold_off(failures: u8, why: &str) -> Duration {
    if matches!(why, "externalOverride" | "existingCap" | "softRestored") {
        Duration::from_secs(300)
    } else {
        retry_delay(failures)
    }
}
fn failure_reason(error: &str) -> &'static str {
    match error.split('|').next().unwrap_or("") {
        "recoveryUnavailable" => "recoveryUnavailable",
        "existingCap" => "existingCap",
        "externalOverride" => "externalOverride",
        "limitReadback" => "limitReadback",
        "externalStale" => "externalStale",
        _ => "permissions",
    }
}
fn relieve_count(map: &mut HashMap<Identity, (Instant, u8)>, id: Identity) {
    let n = map
        .get(&id)
        .filter(|(when, _)| when.elapsed() < Duration::from_secs(600))
        .map_or(1, |(_, count)| count.saturating_add(1));
    map.insert(id, (Instant::now(), n));
}
impl Pacing {
    fn remember_override(&mut self, id: Identity, g: &mut Protection) {
        if let Some(observed) = g.soft_candidate.take() {
            self.sequence = self.sequence.wrapping_add(1);
            self.soft_choices.insert(
                id,
                SoftChoice {
                    change: self.sequence,
                    observed,
                    at: Instant::now(),
                },
            );
        }
    }
    pub(super) fn restore_soft(&mut self, id: Identity, change: u32) -> DyResult<()> {
        let chosen = self
            .soft_choices
            .get(&id)
            .filter(|v| v.change == change && v.at.elapsed() <= REVIEW_WINDOW)
            .ok_or("quotaChanged")?;
        if self.active.contains_key(&id) {
            return Err("quotaChanged".into());
        }
        let handle = validated(id.0, id.1, PROCESS_SET_QUOTA | PROCESS_QUERY_INFORMATION)?;
        let h = raw(&handle);
        let now = limits(h)?;
        if now != chosen.observed || now.flags & QUOTA_LIMITS_HARDWS_MAX_ENABLE == 0 {
            self.soft_choices.remove(&id);
            return Err("quotaChanged".into());
        }
        let soft = Limits {
            flags: (now.flags & !QUOTA_LIMITS_HARDWS_MAX_ENABLE) | QUOTA_LIMITS_HARDWS_MAX_DISABLE,
            ..now
        };
        // No numeric input comes from the renderer. Keep the current minimum
        // and maximum exactly as read back on this validated handle.
        set_limits(h, soft, None)?;
        self.soft_choices.remove(&id);
        self.cooldown.insert(id, (Instant::now(), "softRestored"));
        Ok(())
    }
    pub(super) fn attach_cpu(
        &mut self,
        id: Identity,
        leader: OwnedHandle,
        cpu: u8,
    ) -> DyResult<super::Lease> {
        // On Windows, joining even a CPU-only job can disable a hard working
        // set flag. Only pause a ceiling we own, and re-arm it on either path.
        let mut guard = self.active.get_mut(&id);
        let original = match &guard {
            Some(g) => g.original,
            None => limits(raw(&leader))?,
        };
        if original.flags & (QUOTA_LIMITS_HARDWS_MIN_ENABLE | QUOTA_LIMITS_HARDWS_MAX_ENABLE) != 0 {
            return Err("existingCap".into());
        }
        let cap = guard.as_ref().and_then(|g| g.cap);
        if let Some(g) = guard.as_mut() {
            g.cap(None)?;
        }
        // The lane can have a priority change without owning any quota.
        // Never let job assignment clear a hard cap added in the meantime.
        let actual = limits(raw(&leader))?;
        if actual.flags & (QUOTA_LIMITS_HARDWS_MIN_ENABLE | QUOTA_LIMITS_HARDWS_MAX_ENABLE) != 0 {
            return Err("existingCap".into());
        }
        let result = super::Lease::new(leader, cpu);
        if let Some(g) = guard {
            g.cap(cap)?;
        }
        result
    }
    pub fn manual(&mut self, id: Identity, mib: u64) -> DyResult<()> {
        if !(64..=4_194_304).contains(&mib) {
            return Err("badResidentCap".into());
        }
        self.release(id)?;
        let mut guard = Protection::new(id, true)?;
        guard.cap(Some(mib))?;
        self.soft_choices.remove(&id);
        self.active.insert(id, guard);
        Ok(())
    }
    pub fn release(&mut self, id: Identity) -> DyResult<()> {
        self.cooldown.remove(&id);
        if let Some(mut g) = self.active.remove(&id) {
            let result = g.restore();
            self.remember_override(id, &mut g);
            if let Err(e) = result {
                if g.cap.is_some() || g.memory.is_some() || g.priority.is_some() {
                    self.active.insert(id, g);
                }
                return Err(e);
            }
        }
        Ok(())
    }
    pub fn restore_all(&mut self) -> DyResult<()> {
        self.release_matching(true)
    }
    pub fn release_automatic(&mut self) -> DyResult<()> {
        self.release_matching(false)
    }
    fn release_matching(&mut self, all: bool) -> DyResult<()> {
        let mut errors = Vec::new();
        for id in self
            .active
            .iter()
            .filter(|(_, p)| all || !p.manual)
            .map(|(id, _)| *id)
            .collect::<Vec<_>>()
        {
            if let Err(e) = self.release(id) {
                errors.push(e)
            }
        }
        self.cooldown.clear();
        self.setbacks.clear();
        errors.into_iter().next().map_or(Ok(()), Err)
    }
    pub fn engaged(&self) -> bool {
        !self.active.is_empty()
    }
    pub fn adjust(&mut self, rows: &mut [ProcessRow], plan: &mut Plan) {
        let mut valid = HashSet::new();
        let indices: HashMap<_, _> = rows.iter().enumerate().map(|(i, p)| (p.pid, i)).collect();
        self.setbacks
            .retain(|_, (at, _)| at.elapsed() < Duration::from_secs(600));
        self.cooldown.retain(|id, (t, why)| {
            t.elapsed() < hold_off(self.setbacks.get(id).map_or(1, |(_, n)| *n), why)
        });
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
            let had_resident = self.active.get(&key).is_some_and(|g| g.cap.is_some());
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
                        d.reason = failure_reason(&err);
                        d.error = Some(err);
                        self.cooldown.insert(key, (Instant::now(), d.reason));
                    }
                }
            }
            let mut release = !manual && !needs;
            if let Some(g) = self.active.get_mut(&key) {
                let supervised = if [&g.resident_undo, &g.priority_undo, &g.page_undo]
                    .into_iter()
                    .flatten()
                    .any(|u| !u.healthy())
                {
                    Err("recoveryUnavailable".into())
                } else {
                    g.check_owned_settings()
                };
                if let Err(error) = supervised {
                    release = true;
                    d.state = "cooldown";
                    d.reason = failure_reason(&error);
                    d.error = Some(error);
                    self.cooldown.insert(key, (Instant::now(), d.reason));
                } else if let Some(next) = sample(raw(&g.process)) {
                    if g.watch.step(next) {
                        let cause = if g.watch.stale >= Duration::from_secs(8) {
                            "noProgress"
                        } else if g.watch.slow >= 2 {
                            "slowing"
                        } else {
                            "faults"
                        };
                        relieve_count(&mut self.setbacks, key);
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
                    d.reason = failure_reason(&e);
                    d.error = Some(e);
                    d.state = "denied";
                    release = true;
                    self.cooldown.insert(key, (Instant::now(), d.reason));
                }
            }
            if release && let Some(mut g) = self.active.remove(&key) {
                let result = g.restore();
                self.remember_override(key, &mut g);
                c.system_resident_mib = observed_cap(raw(&g.process));
                if let Err(err) = result {
                    d.state = "denied";
                    d.error = Some(err);
                    if g.cap.is_some() || g.memory.is_some() || g.priority.is_some() {
                        self.active.insert(key, g);
                    }
                }
            } else if c.resident_cap_mib.is_some() && !self.active.contains_key(&key) {
                c.system_resident_mib = current_cap(key);
            }
            let active = self.active.get(&key);
            d.cooldown_secs = self
                .cooldown
                .get(&key)
                .map(|(at, why)| {
                    hold_off(self.setbacks.get(&key).map_or(1, |(_, n)| *n), why)
                        .saturating_sub(at.elapsed())
                        .as_secs_f64()
                        .ceil() as u64
                })
                .unwrap_or_default();
            d.priority = active.is_some_and(|g| g.priority.is_some());
            d.memory_priority = active.is_some_and(|g| g.memory.is_some());
            d.resident_mib = active.and_then(|g| g.cap);
            c.resident_cap_mib = d.resident_mib;
            if let Some(mib) = c.resident_cap_mib {
                c.system_resident_mib = Some(mib as f64);
            } else if had_resident && let Some(g) = active {
                // A worker can keep lower priority after releasing only its
                // working set. Do not label our stale sample as an outside cap.
                c.system_resident_mib = observed_cap(raw(&g.process));
            }
            if self.soft_choices.get(&key).is_some_and(|v| {
                v.at.elapsed() > REVIEW_WINDOW
                    || c.system_resident_mib != Some(v.observed.max as f64 / MIB as f64)
                    || c.resident_cap_mib.is_some()
            }) {
                self.soft_choices.remove(&key);
            }
            c.soft_recovery = self.soft_choices.get(&key).map(|v| v.change);
            if c.limit.is_some() && d.state != "cooldown" && d.error.is_none() {
                d.state = "manual";
                d.reason = "user"
            }
        }
        self.active
            .retain(|key, g| valid.contains(key) && g.alive());
        self.cooldown.retain(|id, _| valid.contains(id));
        self.setbacks.retain(|id, _| valid.contains(id));
        self.soft_choices.retain(|id, _| valid.contains(id));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn progress_collapse_relaxes_early_and_repeated_alarms_back_off() {
        let mut w = Watch::default();
        let t = Instant::now();
        let s = |i, cpu, io, faults| Reading {
            time: t + Duration::from_secs(i),
            cpu,
            io,
            faults,
        };
        assert!(!w.step(s(0, 0, 0, 0)));
        assert!(!w.step(s(1, 10_000_000, 0, 20)));
        assert!(!w.step(s(2, 10_010_000, 0, 450)));
        assert!(w.step(s(3, 10_015_000, 0, 900)));
        assert!(!w.step(s(4, 10_035_000, 8192, 1350)));
        let mut m = HashMap::new();
        for seconds in [45, 90, 180, 300, 300] {
            relieve_count(&mut m, (8, 55));
            assert_eq!(retry_delay(m[&(8, 55)].1).as_secs(), seconds);
        }
        relieve_count(&mut m, (8, 56));
        assert_eq!(retry_delay(m[&(8, 56)].1).as_secs(), 45);
    }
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
    #[ignore = "disposable controller for the parent-loss test"]
    fn interrupted_controller_fixture() {
        if std::env::var_os("DY_TEST_CONTROLLER").is_none() {
            return;
        }
        let mut worker = Command::new(std::env::current_exe().unwrap())
            .args([
                "--ignored",
                "--exact",
                "platform::windows::external::tests::controlled_burn",
            ])
            .env("DY_CPU_FIXTURE", "1")
            .creation_flags(CREATE_NO_WINDOW | NORMAL_PRIORITY_CLASS)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let h = worker.as_raw_handle().cast();
        let stamp = super::super::birth(h).unwrap();
        let original = limits(h).unwrap();
        let base = memory_priority(h).unwrap();
        let class = unsafe { GetPriorityClass(h) };
        let mut protection = Protection::new((worker.id(), stamp), false).unwrap();
        let cpu_first = std::env::var_os("DY_CPU_FIRST").is_some();
        if !cpu_first {
            protection.tune(true, true, Some(160)).unwrap();
        }
        let mut group = Pacing::default();
        let id = (worker.id(), stamp);
        group.active.insert(id, protection);
        let lease = group
            .attach_cpu(
                id,
                validated(
                    worker.id(),
                    stamp,
                    PROCESS_SET_QUOTA | PROCESS_TERMINATE | PROCESS_QUERY_INFORMATION,
                )
                .unwrap(),
                3,
            )
            .unwrap();
        if cpu_first {
            group
                .active
                .get_mut(&id)
                .unwrap()
                .tune(true, true, Some(160))
                .unwrap();
        }
        println!(
            "DY-CRASH {} {} {} {} {} {} {} {} {}",
            worker.id(),
            stamp,
            original.min,
            original.max,
            original.flags,
            class,
            base,
            raw(&lease.job) as usize,
            super::super::recovery::pid().unwrap()
        );
        let mut command = String::new();
        std::io::stdin().read_line(&mut command).unwrap();
        if command.trim() == "interrupt" {
            std::process::exit(88)
        }
        let _ = worker.kill();
        let _ = worker.wait();
    }
    #[test]
    fn abrupt_exit_restores_cpu_residency_and_priorities_without_ending_worker() {
        for first in [true, false] {
            check_interrupted(first);
        }
    }
    fn check_interrupted(cpu_first: bool) {
        use std::{os::windows::io::FromRawHandle, ptr::null_mut};
        use windows_sys::Win32::Foundation::{DuplicateHandle, WAIT_OBJECT_0};
        let mut cmd = Command::new(std::env::current_exe().unwrap());
        if cpu_first {
            cmd.env("DY_CPU_FIRST", "1");
        } else {
            cmd.env_remove("DY_CPU_FIRST");
        }
        let mut child = cmd
            .args(["--ignored","--exact","platform::windows::external::pacing::memory_integration::interrupted_controller_fixture","--nocapture"])
            .env("DY_TEST_CONTROLLER","1").creation_flags(CREATE_NO_WINDOW)
            .stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
        let row = BufReader::new(child.stdout.take().unwrap())
            .lines()
            .map_while(Result::ok)
            .find_map(|v| v.split_once("DY-CRASH ").map(|(_, v)| v.to_string()))
            .expect("controller handshake");
        let f: Vec<u64> = row.split_whitespace().map(|x| x.parse().unwrap()).collect();
        let target = validated(
            f[0] as u32,
            f[1],
            PROCESS_QUERY_INFORMATION | PROCESS_TERMINATE,
        )
        .unwrap();
        let helper = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, f[8] as u32) };
        assert!(!helper.is_null());
        let helper = unsafe { OwnedHandle::from_raw_handle(helper.cast()) };
        assert_eq!(
            crate::evidence::win::process(f[0] as u32).unwrap().0,
            std::env::current_exe().unwrap()
        );
        let h = raw(&target);
        let mut local = null_mut();
        // Only this test child and a read-only job query handle are involved.
        assert_ne!(
            unsafe {
                DuplicateHandle(
                    child.as_raw_handle().cast(),
                    f[7] as HANDLE,
                    GetCurrentProcess(),
                    &mut local,
                    4,
                    0,
                    0,
                )
            },
            0
        );
        let job = unsafe { OwnedHandle::from_raw_handle(local.cast()) };
        struct EndFixture(HANDLE);
        impl Drop for EndFixture {
            fn drop(&mut self) {
                unsafe {
                    TerminateProcess(self.0, 0);
                }
            }
        }
        let _end = EndFixture(h);
        println!(
            "CPU first {cpu_first}, before crash {:?}, original max {}",
            limits(h).unwrap(),
            f[3]
        );
        assert!(super::super::rate_confirmed(&job, Some(300)));
        assert_eq!(limits(h).unwrap().max, 160 * MIB as usize);
        assert_ne!(limits(h).unwrap().flags & QUOTA_LIMITS_HARDWS_MAX_ENABLE, 0);
        assert_eq!(unsafe { GetPriorityClass(h) }, BELOW_NORMAL_PRIORITY_CLASS);
        assert_eq!(memory_priority(h).unwrap(), MEMORY_PRIORITY_BELOW_NORMAL);
        let at = Instant::now();
        writeln!(child.stdin.as_mut().unwrap(), "interrupt").unwrap();
        assert_eq!(child.wait().unwrap().code(), Some(88));
        assert_eq!(
            unsafe { WaitForSingleObject(raw(&helper), 5000) },
            WAIT_OBJECT_0
        );
        assert_eq!(unsafe { WaitForSingleObject(h, 0) }, WAIT_TIMEOUT);
        assert!(super::super::rate_confirmed(&job, None));
        let now = limits(h).unwrap();
        assert_eq!(
            (now.min as u64, now.max as u64, now.flags as u64),
            (f[2], f[3], f[4])
        );
        assert_eq!(unsafe { GetPriorityClass(h) }, f[5] as u32);
        assert_eq!(memory_priority(h).unwrap(), f[6] as u32);
        println!(
            "Controller crash recovery: {} ms. CPU, WS and both priorities restored. Helper gone, worker alive.",
            at.elapsed().as_millis()
        );
        assert_eq!(unsafe { WaitForSingleObject(h, 0) }, WAIT_TIMEOUT);
    }
    #[test]
    fn working_set_control_preserves_data_and_heartbeat() {
        // An independent Windows quota writer can interrupt a trial. Such a
        // run must preserve the new quota and the child's data. It never
        // counts as a successful unmodified watchdog run.
        for _ in 0..3 {
            if residency_trial(false) {
                return;
            }
        }
        panic!("No uninterrupted working-set trial. Check for external quota changes.")
    }

    #[test]
    fn externally_changed_ceiling_preserves_the_worker_and_is_reported() {
        assert!(!residency_trial(true));
    }

    fn observe_limit(
        controller: &mut Pacing,
        rows: &mut [ProcessRow],
        plan: &mut Plan,
        h: HANDLE,
    ) -> bool {
        let before = limits(h).unwrap();
        let externally_changed =
            before.flags & QUOTA_LIMITS_HARDWS_MAX_ENABLE != 0 && before.max != 192 * MIB as usize;
        controller.adjust(rows, plan);
        let entry = &plan.entries[0];
        if externally_changed {
            // Require independent readback both before and after the adjustment.
            assert_eq!(entry.reason, "externalOverride");
            assert_eq!(entry.error.as_deref(), Some("externalOverride"));
            assert_eq!(entry.state, "cooldown");
            assert!(entry.resident_mib.is_none());
            assert!(entry.cooldown_secs >= 290);
            assert_eq!(limits(h).unwrap(), before);
            assert_eq!(
                rows[0].control.as_ref().unwrap().system_resident_mib,
                Some(before.max as f64 / MIB as f64)
            );
            return true;
        }
        assert!(
            entry.error.is_none(),
            "Unexpected release: before {before:?}, current {:?}, counters {:?}, directive {entry:?}",
            limits(h),
            bytes(h)
        );
        false
    }

    fn residency_trial(inject: bool) -> bool {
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
            private_mib: Some(before.1 as f64),
            ports: Vec::new(),
            alerts: Vec::new(),
            control: Some(crate::model::ExternalIdentity {
                birth: birth.to_string(),
                limit: None,
                resident_cap_mib: None,
                system_resident_mib: observed_cap(h),
                soft_recovery: None,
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
        let mut changed = false;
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
                if !changed && beats.len().is_multiple_of(12) {
                    if inject && beats.len() == 24 {
                        set_limits(h, original, Some(148)).unwrap();
                    }
                    changed = observe_limit(&mut controller, &mut rows, &mut plan, h);
                    if !changed {
                        assert_eq!(
                            plan.entries[0].resident_mib,
                            Some(192),
                            "{:?}",
                            plan.entries[0]
                        );
                    }
                }
            }
        }
        let gap = beats.windows(2).map(|v| v[1] - v[0]).max().unwrap_or(0);
        assert_eq!(beats.len(), 85);
        if !changed {
            changed = observe_limit(&mut controller, &mut rows, &mut plan, h);
        }
        if !changed {
            assert_eq!(limits(h).unwrap().max, 192 * MIB as usize);
            let reduced = bytes(h);
            println!("Memory MiB (resident, private), before {before:?}, capped {reduced:?}");
            assert!(reduced.0 < before.0 && reduced.0 <= 205);
            let t = Instant::now();
            while t.elapsed() < Duration::from_secs(15) {
                thread::sleep(Duration::from_millis(1000));
                changed = observe_limit(&mut controller, &mut rows, &mut plan, h);
                if changed || plan.entries[0].state == "cooldown" {
                    break;
                }
            }
        }
        if changed {
            let foreign = limits(h).unwrap();
            controller.restore_all().unwrap();
            assert_eq!(limits(h).unwrap(), foreign);
            assert!(child.try_wait().unwrap().is_none());
            writeln!(input, "continue").unwrap();
            assert!(lines.any(|s| s.contains("fixture-complete")));
            assert!(child.wait().unwrap().success());
            println!(
                "External quota preserved, injected={inject}, all 85 pulses and final checksum verified."
            );
            return false;
        }
        assert!(!inject, "Injected change was not detected");
        assert_eq!(
            plan.entries[0].reason, "noProgress",
            "{:?}",
            plan.entries[0]
        );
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
        // An external quota change while a manual limit is active must
        // invalidate the claim immediately and survive automatic rollback.
        controller.manual((pid, birth), 176).unwrap();
        set_limits(h, original, Some(148)).unwrap();
        plan.entries[0] = Directive::new(pid, "watch", "disabled");
        controller.adjust(&mut rows, &mut plan);
        assert_eq!(plan.entries[0].reason, "externalOverride");
        assert_eq!(plan.entries[0].resident_mib, None);
        assert_eq!(
            rows[0].control.as_ref().unwrap().system_resident_mib,
            Some(148.)
        );
        assert!(plan.entries[0].cooldown_secs > 290);
        assert_eq!(limits(h).unwrap().max, 148 * MIB as usize);
        plan.entries[0] = Directive::new(pid, "yield", "physical");
        plan.entries[0].resident_mib = Some(128);
        controller.adjust(&mut rows, &mut plan);
        assert_eq!(plan.entries[0].state, "cooldown");
        assert_eq!(plan.entries[0].reason, "externalOverride");
        assert_eq!(limits(h).unwrap().max, 148 * MIB as usize);
        controller.restore_all().unwrap();
        assert_eq!(limits(h).unwrap().max, 148 * MIB as usize);
        let id = (pid, birth);
        let change = rows[0].control.as_ref().unwrap().soft_recovery.unwrap();
        assert!(controller.restore_soft(id, change + 1).is_err());
        assert!(controller.restore_soft((pid, birth + 1), change).is_err());
        assert_eq!(observed_cap(h), Some(148.));
        controller.restore_soft(id, change).unwrap();
        let soft = limits(h).unwrap();
        assert_eq!(soft.max, 148 * MIB as usize);
        assert_eq!(soft.min, original.min);
        assert_eq!(observed_cap(h), Some(0.));
        assert!(controller.restore_soft(id, change).is_err());
        // A second writer invalidates an open confirmation.
        set_limits(h, original, None).unwrap();
        controller.manual(id, 176).unwrap();
        set_limits(h, original, Some(146)).unwrap();
        plan.entries[0] = Directive::new(pid, "watch", "disabled");
        controller.adjust(&mut rows, &mut plan);
        let next = rows[0].control.as_ref().unwrap().soft_recovery.unwrap();
        set_limits(h, original, Some(144)).unwrap();
        assert!(controller.restore_soft(id, next).is_err());
        assert_eq!(observed_cap(h), Some(144.));
        // An expired review cannot change a live process, even if its
        // numeric quota is still the same and the identity has not changed.
        set_limits(h, original, None).unwrap();
        controller.manual(id, 176).unwrap();
        set_limits(h, original, Some(144)).unwrap();
        plan.entries[0] = Directive::new(pid, "watch", "disabled");
        controller.adjust(&mut rows, &mut plan);
        let pending = rows[0].control.as_ref().unwrap().soft_recovery.unwrap();
        controller.soft_choices.get_mut(&id).unwrap().at =
            Instant::now() - REVIEW_WINDOW - Duration::from_secs(1);
        assert!(controller.restore_soft(id, pending).is_err());
        controller.adjust(&mut rows, &mut plan);
        assert!(rows[0].control.as_ref().unwrap().soft_recovery.is_none());
        assert_eq!(observed_cap(h), Some(144.));
        // An existing external hard cap never gives us a right to soften it.
        controller.manual(id, 128).unwrap();
        set_limits(h, original, Some(110)).unwrap();
        plan.entries[0] = Directive::new(pid, "watch", "disabled");
        controller.adjust(&mut rows, &mut plan);
        assert!(rows[0].control.as_ref().unwrap().soft_recovery.is_none());
        assert_eq!(observed_cap(h), Some(110.));
        controller.restore_all().unwrap();
        set_limits(h, original, None).unwrap();
        writeln!(input, "continue").unwrap();
        let done = lines.any(|s| s.contains("fixture-complete"));
        println!(
            "Heartbeat received {}, maximum gap {gap} ms. Original quota restored: {restored:?}",
            beats.len()
        );
        assert_eq!(beats.len(), 85);
        assert!(done && child.wait().unwrap().success());
        true
    }
}
