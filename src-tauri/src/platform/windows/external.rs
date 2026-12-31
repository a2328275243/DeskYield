//! Explicit control of existing AI processes. No CPU limiter in this module
//! uses KILL_ON_JOB_CLOSE. A rate change does not turn an external process into
//! a managed task, nor give emergency stop permission to kill it.
mod pacing;
pub(crate) mod recovery;
use super::{check, rate_confirmed, raw, set_rate};
use crate::model::{DyResult, ExternalAction, ExternalIdentity, ProcessRow};
use std::{
    collections::{HashMap, HashSet},
    io,
    os::windows::io::{FromRawHandle, OwnedHandle},
    path::Path,
    ptr::{null, null_mut},
};
use windows_sys::Win32::{
    Foundation::{FILETIME, HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT},
    Security::{EqualSid, GetTokenInformation, TOKEN_QUERY, TOKEN_USER, TokenUser},
    System::{JobObjects::*, RemoteDesktop::ProcessIdToSessionId, Threading::*},
};

fn denied() -> String {
    "externalDenied".into()
}
fn api(e: io::Error) -> String {
    format!("externalFailure|{e}")
}
fn birth(handle: HANDLE) -> DyResult<u64> {
    let (mut create, mut exit, mut k, mut u) = (
        FILETIME::default(),
        FILETIME::default(),
        FILETIME::default(),
        FILETIME::default(),
    );
    // SAFETY: query-only call on a process handle owned by the caller.
    unsafe {
        check(GetProcessTimes(
            handle,
            &mut create,
            &mut exit,
            &mut k,
            &mut u,
        ))
        .map_err(api)?
    };
    Ok((u64::from(create.dwHighDateTime) << 32) + u64::from(create.dwLowDateTime))
}
fn user(handle: HANDLE) -> DyResult<Box<[usize; 256]>> {
    let mut token = null_mut();
    let mut buf = Box::new([0usize; 256]);
    let mut needed = 0;
    // SAFETY: TokenUser writes a TOKEN_USER followed by its SID in aligned storage.
    // The owning allocation stays in place for EqualSid. We request no other token info.
    unsafe {
        check(OpenProcessToken(handle, TOKEN_QUERY, &mut token)).map_err(api)?;
        let token = OwnedHandle::from_raw_handle(token.cast());
        check(GetTokenInformation(
            raw(&token),
            TokenUser,
            buf.as_mut_ptr().cast(),
            size_of_val(buf.as_ref()) as u32,
            &mut needed,
        ))
        .map_err(api)?;
    }
    Ok(buf)
}
fn same_owner(process: HANDLE) -> DyResult<bool> {
    // SAFETY: both buffers hold TOKEN_USER data returned by the OS and remain alive.
    unsafe {
        let a = user(GetCurrentProcess())?;
        let b = user(process)?;
        Ok(EqualSid(
            (*a.as_ptr().cast::<TOKEN_USER>()).User.Sid,
            (*b.as_ptr().cast::<TOKEN_USER>()).User.Sid,
        ) != 0)
    }
}

pub fn same_account(pid: u32) -> bool {
    // SAFETY: limited identity query. Never requests adjustment or termination.
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if process.is_null() {
            return false;
        }
        let handle = OwnedHandle::from_raw_handle(process.cast());
        same_owner(raw(&handle)).unwrap_or(false)
    }
}

fn protected(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|s| s.to_str()) else {
        return true;
    };
    if matches!(
        name.to_ascii_lowercase().as_str(),
        "explorer.exe"
            | "sihost.exe"
            | "dwm.exe"
            | "csrss.exe"
            | "svchost.exe"
            | "wininit.exe"
            | "winlogon.exe"
            | "services.exe"
            | "conhost.exe"
            | "windowsterminal.exe"
            | "deskyield.exe"
            | "auditcheck.exe"
            | "bridge.exe"
            | "taskmgr.exe"
            | "msedge.exe"
            | "chrome.exe"
            | "firefox.exe"
            | "word.exe"
            | "winword.exe"
            | "excel.exe"
            | "powerpnt.exe"
    ) {
        return true;
    }
    let p = path.to_string_lossy().to_lowercase();
    std::env::var("SystemRoot").is_ok_and(|root| p.starts_with(&(root.to_lowercase() + "\\")))
}

fn validated(pid: u32, expected: u64, extra: u32) -> DyResult<OwnedHandle> {
    if pid <= 4 || pid == std::process::id() {
        return Err(denied());
    }
    // SAFETY: after opening, validate creation time on the same handle used to
    // change the process. PID reuse cannot redirect the requested operation.
    unsafe {
        let ptr = OpenProcess(
            PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE | extra,
            0,
            pid,
        );
        if ptr.is_null() {
            return Err(api(io::Error::last_os_error()));
        }
        let h = OwnedHandle::from_raw_handle(ptr.cast());
        let mut critical = 0;
        let (mut mine, mut target) = (0, 0);
        if birth(ptr)? != expected || WaitForSingleObject(ptr, 0) != WAIT_TIMEOUT {
            return Err("externalStale".into());
        }
        if IsProcessCritical(ptr, &mut critical) == 0
            || critical != 0
            || ProcessIdToSessionId(pid, &mut target) == 0
            || ProcessIdToSessionId(std::process::id(), &mut mine) == 0
            || mine != target
            || !same_owner(ptr)?
        {
            return Err(denied());
        }
        let mut buf = [0u16; 4096];
        let mut len = buf.len() as u32;
        check(QueryFullProcessImageNameW(
            ptr,
            0,
            buf.as_mut_ptr(),
            &mut len,
        ))
        .map_err(api)?;
        let path = String::from_utf16(&buf[..len as usize]).map_err(|_| denied())?;
        if protected(Path::new(&path)) {
            return Err(denied());
        }
        Ok(h)
    }
}

pub fn mark_controllable(rows: &mut [ProcessRow], recognized: &HashSet<u32>) {
    let parents: HashMap<u32, u32> = rows
        .iter()
        .filter_map(|p| p.parent.map(|id| (p.pid, id)))
        .collect();
    for p in rows {
        if p.started == 0 || p.pid == std::process::id() {
            continue;
        }
        let mut node = p.pid;
        for _ in 0..32 {
            if recognized.contains(&node) {
                break;
            }
            let Some(&up) = parents.get(&node) else { break };
            node = up;
        }
        if !recognized.contains(&node) {
            continue;
        }
        let Some((file, born, system_resident_mib)) =
            crate::evidence::win::query_process(p.pid, pacing::observed_cap)
        else {
            continue;
        };
        if protected(&file)
            || file
                .file_name()
                .is_none_or(|n| !n.to_string_lossy().eq_ignore_ascii_case(&p.name))
        {
            continue;
        }
        let unix = (born / 10_000_000).saturating_sub(11_644_473_600);
        if unix.abs_diff(p.started) > 1 {
            continue;
        }
        p.control = Some(ExternalIdentity {
            birth: born.to_string(),
            limit: None,
            resident_cap_mib: None,
            system_resident_mib,
            soft_recovery: None,
        });
    }
}

struct Lease {
    leader: OwnedHandle,
    job: OwnedHandle,
    rate: Option<u8>,
    rescue: Option<recovery::Ticket>,
}

impl Lease {
    fn new(leader: OwnedHandle, cpu: u8) -> DyResult<Self> {
        // SAFETY: no name, no inheritance, no memory policy and no kill-on-close.
        let job = unsafe {
            let h = CreateJobObjectW(null(), null());
            if h.is_null() {
                return Err(api(io::Error::last_os_error()));
            }
            OwnedHandle::from_raw_handle(h.cast())
        };
        let mut rescue = recovery::Ticket::arm(&job, recovery::Undo::Cpu)?;
        set_rate(&job, u32::from(cpu) * 100).map_err(api)?;
        rescue.retry_on_drop();
        unsafe { check(AssignProcessToJobObject(raw(&job), raw(&leader))).map_err(api)? };
        let mut lease = Self {
            leader,
            job,
            rate: Some(cpu),
            rescue: Some(rescue),
        };
        if !lease.confirmed(cpu) {
            let _ = lease.release();
            return Err("externalUnverified".into());
        }
        Ok(lease)
    }
    fn confirmed(&self, rate: u8) -> bool {
        rate_confirmed(&self.job, Some(u32::from(rate) * 100))
    }
    fn update(&mut self, cpu: u8) -> DyResult<()> {
        if self.rescue.as_ref().is_none_or(|r| !r.healthy()) {
            let mut rescue = recovery::Ticket::arm(&self.job, recovery::Undo::Cpu)?;
            rescue.retry_on_drop();
            self.rescue = Some(rescue);
        }
        set_rate(&self.job, u32::from(cpu) * 100).map_err(api)?;
        if !self.confirmed(cpu) {
            let _ = self.release();
            return Err("externalUnverified".into());
        }
        self.rate = Some(cpu);
        Ok(())
    }
    fn release(&mut self) -> DyResult<()> {
        reset_job(&self.job)?;
        self.rate = None;
        if let Some(mut t) = self.rescue.take() {
            t.disarm();
        }
        Ok(())
    }
    fn alive(&self) -> bool {
        unsafe { WaitForSingleObject(raw(&self.leader), 0) == WAIT_TIMEOUT }
    }
}
fn reset_job(job: &OwnedHandle) -> DyResult<()> {
    let info = JOBOBJECT_CPU_RATE_CONTROL_INFORMATION::default();
    // SAFETY: no CPU control flags. Membership in an existing Windows job
    // can persist until the process exits, even after the limit is removed.
    let result = unsafe {
        SetInformationJobObject(
            raw(job),
            JobObjectCpuRateControlInformation,
            (&info as *const JOBOBJECT_CPU_RATE_CONTROL_INFORMATION).cast(),
            size_of_val(&info) as u32,
        )
    };
    if result == 0 || !rate_confirmed(job, None) {
        set_rate(job, 10_000).map_err(api)?;
        if !rate_confirmed(job, None) {
            return Err("externalUnverified".into());
        }
    }
    Ok(())
}
impl Drop for Lease {
    fn drop(&mut self) {
        if self.rate.is_some() {
            let _ = self.release();
        }
    }
}

#[derive(Default)]
pub struct ExternalManager {
    leases: HashMap<(u32, u64), Lease>,
    pacing: pacing::Pacing,
}

impl ExternalManager {
    pub fn refresh(&mut self, rows: &mut [ProcessRow]) {
        self.leases.retain(|_, v| v.alive());
        for lease in self.leases.values_mut() {
            if lease.rescue.as_ref().is_some_and(|r| !r.healthy()) {
                let _ = lease.release();
            }
        }
        for row in rows {
            if let Some(ctrl) = &mut row.control
                && let Ok(b) = ctrl.birth.parse::<u64>()
            {
                ctrl.limit = self.leases.get(&(row.pid, b)).and_then(|l| l.rate);
            }
        }
    }
    pub fn clear(&mut self) -> DyResult<()> {
        let mut err = None;
        for lease in self.leases.values_mut() {
            if let Err(e) = lease.release() {
                err = Some(e)
            }
        }
        if let Err(e) = self.pacing.restore_all() {
            err = Some(e)
        }
        err.map_or(Ok(()), Err)
    }
    pub fn adjusting(&self) -> bool {
        self.pacing.engaged() || self.leases.values().any(|l| l.rate.is_some())
    }
    pub fn release_automatic(&mut self) -> DyResult<()> {
        self.pacing.release_automatic()
    }
    pub fn govern(&mut self, rows: &mut [ProcessRow], plan: &mut crate::policy::Plan) {
        self.refresh(rows);
        self.pacing.adjust(rows, plan);
    }
    pub fn stop_selected(
        &mut self,
        rows: &mut [ProcessRow],
        items: &[crate::model::Selected],
    ) -> DyResult<()> {
        let mut unique = HashSet::new();
        if items.is_empty() || items.len() > 64 {
            return Err("invalidSelection".into());
        }
        let mut approved = Vec::new();
        for item in items {
            let pid = item.pid;
            if !unique.insert(pid) {
                return Err("invalidSelection".into());
            }
            if !rows
                .iter()
                .any(|r| r.pid == pid && r.control.as_ref().is_some_and(|c| c.birth == item.birth))
            {
                return Err("externalStale".into());
            }
            let b = item.birth.parse::<u64>().map_err(|_| denied())?;
            approved.push((pid, b, validated(pid, b, PROCESS_TERMINATE)?));
        }
        let mut failed = 0;
        for (pid, birth, handle) in approved {
            // SAFETY: holds every approved handle across the batch. No lookup after confirmation.
            let ok = unsafe {
                WaitForSingleObject(raw(&handle), 0) == WAIT_OBJECT_0
                    || TerminateProcess(raw(&handle), 1) != 0
            };
            if ok {
                self.leases.remove(&(pid, birth));
                let _ = self.pacing.release((pid, birth));
                if let Some(r) = rows.iter_mut().find(|v| v.pid == pid) {
                    r.control = None
                }
            } else {
                failed += 1
            }
        }
        if failed > 0 {
            return Err(format!("partialStop|{failed}"));
        }
        Ok(())
    }
    pub fn apply(
        &mut self,
        rows: &mut [ProcessRow],
        pid: u32,
        identity: &str,
        op: ExternalAction,
    ) -> DyResult<()> {
        let p = rows
            .iter_mut()
            .find(|r| r.pid == pid)
            .ok_or("externalStale")?;
        let c = p
            .control
            .as_mut()
            .filter(|c| c.birth == identity)
            .ok_or("externalDenied")?;
        let started = identity.parse::<u64>().map_err(|_| denied())?;
        let key = (pid, started);
        match op {
            ExternalAction::Resident { mib } => {
                self.pacing.manual(key, mib)?;
                c.resident_cap_mib = Some(mib);
                c.system_resident_mib = Some(mib as f64);
            }
            ExternalAction::ReleaseResident => {
                self.pacing.release(key)?;
                c.resident_cap_mib = None;
                c.system_resident_mib = pacing::current_cap(key);
            }
            ExternalAction::RestoreSoft { change } => {
                if c.soft_recovery != Some(change) {
                    return Err("quotaChanged".into());
                }
                self.pacing.restore_soft(key, change)?;
                c.system_resident_mib = Some(0.);
                c.soft_recovery = None;
            }
            ExternalAction::Limit { cpu } => {
                if !(1..=99).contains(&cpu) {
                    return Err("invalidBudget".into());
                }
                if let Some(lease) = self.leases.get_mut(&key) {
                    if !lease.alive() {
                        return Err("externalStale".into());
                    }
                    lease.update(cpu)?;
                } else {
                    let h = validated(
                        pid,
                        started,
                        PROCESS_SET_QUOTA | PROCESS_TERMINATE | PROCESS_QUERY_INFORMATION,
                    )?;
                    self.leases
                        .insert(key, self.pacing.attach_cpu(key, h, cpu)?);
                }
                c.limit = Some(cpu);
            }
            ExternalAction::Release => {
                self.leases
                    .get_mut(&key)
                    .ok_or("externalStale")?
                    .release()?;
                c.limit = None;
            }
            ExternalAction::Stop => {
                let h = validated(pid, started, PROCESS_TERMINATE)?;
                // SAFETY: one revalidated process only, never a process group or executable name.
                unsafe {
                    check(TerminateProcess(raw(&h), 1)).map_err(api)?;
                    if WaitForSingleObject(raw(&h), 750) != WAIT_OBJECT_0 {
                        return Err("externalWaiting".into());
                    }
                }
                self.leases.remove(&key);
                p.control = None;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        os::windows::process::CommandExt,
        process::{Command, Stdio},
        time::{Duration, Instant},
    };
    #[test]
    #[ignore = "bounded CPU child, started only by the external-control test"]
    fn controlled_burn() {
        if std::env::var_os("DY_CPU_FIXTURE").is_none() {
            return;
        }
        let end = Instant::now() + Duration::from_secs(16);
        std::thread::scope(|scope| {
            for _ in 0..2 {
                scope.spawn(|| {
                    let mut x = 0.53;
                    while Instant::now() < end {
                        for _ in 0..30_000 {
                            x = 3.8 * x * (1.0 - x);
                        }
                        std::hint::black_box(x);
                    }
                });
            }
        });
    }
    fn load(h: HANDLE, ms: u64) -> f64 {
        let counter = || {
            let mut f = [FILETIME::default(); 4];
            let mut creation = FILETIME::default();
            let mut exit = FILETIME::default();
            unsafe {
                assert_ne!(
                    GetProcessTimes(h, &mut creation, &mut exit, &mut f[0], &mut f[1]),
                    0
                )
            }
            f.iter()
                .map(|x| (u64::from(x.dwHighDateTime) << 32) + u64::from(x.dwLowDateTime))
                .sum::<u64>()
        };
        let now = Instant::now();
        let start = counter();
        std::thread::sleep(Duration::from_millis(ms));
        let cores = unsafe { GetActiveProcessorCount(u16::MAX) }.max(1);
        (counter() - start) as f64 / 100_000. / now.elapsed().as_secs_f64() / f64::from(cores)
    }
    #[test]
    fn priority_slots_rotate_across_real_workers_without_suspending_them() {
        use crate::model::{Mode, Reading, Settings};
        use crate::policy::Controller;
        use std::{collections::VecDeque, io::Write, os::windows::io::AsRawHandle};
        let exe = std::env::current_exe().unwrap();
        let mut children = Vec::new();
        let mut rows = Vec::new();
        // Real process handles and priorities. Synthetic measurements and
        // parent groups keep the test independent of any installed AI client.
        for group in [1, 1, 1, 1, 2, 2, 3, 3] {
            let child = Command::new(&exe)
                .args([
                    "--ignored",
                    "--exact",
                    "monitor::tests::temporary_runtime_fixture",
                ])
                .creation_flags(CREATE_NO_WINDOW | NORMAL_PRIORITY_CLASS)
                .env("DY_TEMPORARY_CHILD", "1")
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .spawn()
                .unwrap();
            let h = child.as_raw_handle().cast();
            let stamp = birth(h).unwrap();
            let pid = child.id();
            rows.push(ProcessRow {
                pid,
                parent: Some(u32::MAX - group),
                agent: None,
                name: exe.file_name().unwrap().to_string_lossy().into_owned(),
                worker: true,
                started: stamp / 10_000_000 - 11_644_473_600,
                elapsed: 1,
                cpu: 1.,
                memory_mib: 20.,
                private_mib: None,
                ports: vec![],
                alerts: vec![],
                control: None,
            });
            children.push(child);
        }
        let recognized = rows.iter().map(|p| p.pid).collect();
        mark_controllable(&mut rows, &recognized);
        let mut config = Settings {
            guardian: true,
            ..Default::default()
        };
        config.work.slots = 2;
        let mut policy = Controller::default();
        let mut manager = ExternalManager::default();
        let mut served = HashSet::new();
        for at in [1_000, 31_000, 61_000] {
            let r = Reading {
                at,
                total_mib: 16_384,
                available_mib: 8000,
                commit_free_mib: Some(8000),
                commit_limit_mib: Some(24000),
                ..Default::default()
            };
            let mut plan = policy.plan(&VecDeque::from([r]), &rows, &config, Mode::Work, None);
            manager.govern(&mut rows, &mut plan);
            assert_eq!((plan.workers, plan.groups, plan.promoted), (8, 3, 2));
            let mut selected = HashSet::new();
            for (d, child) in plan.entries.iter().zip(&children) {
                assert_eq!(d.pid, child.id());
                assert!(d.error.is_none(), "{d:?}");
                let actual = unsafe { GetPriorityClass(child.as_raw_handle().cast()) };
                if d.preferred {
                    assert_eq!(actual, NORMAL_PRIORITY_CLASS);
                    let group = d.guard_group.unwrap();
                    selected.insert(group);
                    served.insert(group);
                } else {
                    assert_eq!(actual, BELOW_NORMAL_PRIORITY_CLASS);
                }
            }
            assert_eq!(selected.len(), 2);
        }
        assert_eq!(served.len(), 3);
        // Workers including the ones that yielded must still accept input.
        for child in &mut children {
            writeln!(child.stdin.as_mut().unwrap(), "finish").unwrap();
            assert_eq!(
                unsafe { WaitForSingleObject(child.as_raw_handle().cast(), 5000) },
                WAIT_OBJECT_0
            );
            assert!(child.wait().unwrap().success());
        }
        manager.clear().unwrap();
    }
    #[test]
    fn batch_rejects_stale_or_duplicate_selection_before_stopping_any_child() {
        use crate::model::Selected;
        use std::os::windows::io::AsRawHandle;
        let exe = std::env::current_exe().unwrap();
        let mut children = Vec::new();
        let mut rows = Vec::new();
        let mut targets = Vec::new();
        for _ in 0..3 {
            let child = Command::new(&exe)
                .args([
                    "--ignored",
                    "--exact",
                    "monitor::tests::temporary_runtime_fixture",
                ])
                .creation_flags(CREATE_NO_WINDOW)
                .env("DY_TEMPORARY_CHILD", "1")
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .spawn()
                .unwrap();
            let pid = child.id();
            let stamp = birth(child.as_raw_handle().cast()).unwrap();
            rows.push(ProcessRow {
                pid,
                parent: None,
                name: exe.file_name().unwrap().to_string_lossy().into_owned(),
                agent: Some("fixture".into()),
                worker: false,
                started: stamp / 10_000_000 - 11_644_473_600,
                elapsed: 0,
                cpu: 0.,
                memory_mib: 0.,
                private_mib: None,
                ports: vec![],
                alerts: vec![],
                control: None,
            });
            targets.push(Selected {
                pid,
                birth: stamp.to_string(),
            });
            children.push(child);
        }
        let allowed = targets.iter().map(|s| s.pid).collect();
        mark_controllable(&mut rows, &allowed);
        let mut manager = ExternalManager::default();
        let mut stale = targets[..2].to_vec();
        stale[1].birth = "0".into();
        assert!(manager.stop_selected(&mut rows, &stale).is_err());
        assert!(
            manager
                .stop_selected(&mut rows, &[targets[0].clone(), targets[0].clone()])
                .is_err()
        );
        assert!(manager.stop_selected(&mut rows, &[]).is_err());
        assert!(children.iter_mut().all(|p| p.try_wait().unwrap().is_none()));
        manager.stop_selected(&mut rows, &targets[..2]).unwrap();
        for p in &mut children[..2] {
            assert_eq!(p.wait().unwrap().code(), Some(1));
        }
        assert!(children[2].try_wait().unwrap().is_none());
        drop(children[2].stdin.take());
        assert!(children[2].wait().unwrap().success());
    }
    #[test]
    fn external_limit_release_and_exact_stop() {
        use std::os::windows::io::AsRawHandle;
        let exe = std::env::current_exe().unwrap();
        let mut child = Command::new(&exe)
            .args([
                "--ignored",
                "--exact",
                "platform::windows::external::tests::controlled_burn",
            ])
            .creation_flags(CREATE_NO_WINDOW)
            .env("DY_CPU_FIXTURE", "1")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let pid = child.id();
        let h = child.as_raw_handle().cast();
        let stamp = birth(h).unwrap();
        let id = stamp.to_string();
        let mut rows = vec![ProcessRow {
            pid,
            parent: None,
            name: exe.file_name().unwrap().to_string_lossy().into_owned(),
            agent: Some("fixture".into()),
            worker: false,
            started: stamp / 10_000_000 - 11_644_473_600,
            elapsed: 0,
            cpu: 0.,
            memory_mib: 0.,
            private_mib: None,
            ports: vec![],
            alerts: vec![],
            control: None,
        }];
        let mut manager = ExternalManager::default();
        assert!(
            manager
                .apply(&mut rows, pid, &id, ExternalAction::Stop)
                .is_err()
        );
        mark_controllable(&mut rows, &HashSet::from([pid]));
        assert!(
            manager
                .apply(&mut rows, pid, "0", ExternalAction::Stop)
                .is_err()
        );
        assert!(
            manager
                .apply(&mut rows, pid, &id, ExternalAction::Limit { cpu: 0 })
                .is_err()
        );
        std::thread::sleep(Duration::from_millis(180));
        let baseline = load(h, 1600);
        manager
            .apply(&mut rows, pid, &id, ExternalAction::Limit { cpu: 3 })
            .unwrap();
        assert!(manager.leases[&(pid, stamp)].confirmed(3));
        assert!(manager.adjusting());
        let capped = load(h, 2500);
        manager
            .apply(&mut rows, pid, &id, ExternalAction::Release)
            .unwrap();
        let released = load(h, 1400);
        assert!(rate_confirmed(&manager.leases[&(pid, stamp)].job, None));
        assert!(!manager.adjusting());
        println!(
            "Two-thread fixture CPU: before {baseline:.2}%, cap 3% measured {capped:.2}%, released {released:.2}%"
        );
        assert!(child.try_wait().unwrap().is_none());
        manager
            .apply(&mut rows, pid, &id, ExternalAction::Limit { cpu: 9 })
            .unwrap();
        manager.clear().unwrap();
        assert!(child.try_wait().unwrap().is_none());
        manager
            .apply(&mut rows, pid, &id, ExternalAction::Stop)
            .unwrap();
        assert_eq!(child.wait().unwrap().code(), Some(1));
        assert!(
            manager
                .apply(&mut rows, pid, &id, ExternalAction::Stop)
                .is_err()
        );
        assert!(
            capped < 7.,
            "rate should respect the Windows job cap within scheduler granularity"
        );
        if baseline.min(released) > 7. {
            assert!(
                capped < baseline.min(released) * 0.7,
                "CPU reduction was not observed"
            );
        }
    }
}
