//! Transport-independent backend. Policy changes are serialized.
//! Monitoring continues when the webview is closed to the tray.
use crate::{
    benchmark::Benchmark,
    model::*,
    monitor::Monitor,
    platform,
    policy::{Controller, Plan},
    storage::Store,
};
use serde_json::{Value, json};
use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};

pub struct Engine {
    #[cfg(windows)]
    external: crate::platform::ExternalManager,
    pub audit: crate::evidence::Service,
    policy: Controller,
    plan: Plan,
    db: Store,
    pub settings: Settings,
    pub monitor: Monitor,
    pub benchmark: Benchmark,
    activity: Activity,
    history: VecDeque<Reading>,
    history_epoch: u64,
    pub compact_tray: bool,
    staged: Vec<Reading>,
    flushed: Instant,
    pub background: bool,
    sampled: Instant,
    checked: Instant,
    warning: Option<String>,
    retry_disable: Option<Instant>,
    closing: bool,
}

impl Engine {
    pub fn new(db: Store, tray: bool) -> DyResult<Self> {
        let saved = db.load::<Settings>("config")?;
        let first_run = saved.is_none();
        let mut settings = saved.unwrap_or_default();
        settings.validate()?;
        // An interrupted session must not silently restore a cap, even when
        // the previous process could not write its last "guard off" request.
        let mut warning = None;
        let mut retry_disable = None;
        if settings.guardian
            && (!cfg!(windows)
                || db.load::<bool>("guardSessionOpen")?.unwrap_or(false)
                || db.store("guardSessionOpen", &true).is_err())
        {
            settings.guardian = false;
            warning = Some("guardRecovery".into());
            if db.store("config", &settings).is_err() {
                retry_disable = Some(Instant::now());
            }
        }
        let mut benchmark = Benchmark::default();
        benchmark.last = db.load("benchmark")?;
        let history = db.readings(HISTORY_SECONDS)?;
        // A separate preference preserves the strict RC2 settings schema.
        let compact_tray = cfg!(windows)
            && tray
            && match db.load::<bool>("compactTray")? {
                Some(existing) => existing,
                None => {
                    let fresh = first_run && history.is_empty();
                    // Remember this initial choice even when the user first edits an unrelated setting.
                    if fresh {
                        let _ = db.store("compactTray", &true);
                    }
                    fresh
                }
            };
        let monitor = Monitor::new(tray)?;
        let audit = crate::evidence::Service::new(db.receipt_store()?)?;
        Ok(Self {
            db,
            audit,
            policy: Default::default(),
            plan: Default::default(),
            settings,
            benchmark,
            history,
            history_epoch: now_ms(),
            compact_tray,
            staged: Vec::new(),
            flushed: Instant::now(),
            background: false,
            monitor,
            activity: platform::activity(),
            #[cfg(windows)]
            external: Default::default(),
            sampled: Instant::now(),
            checked: Instant::now(),
            warning,
            retry_disable,
            closing: false,
        })
    }

    pub fn is_busy(&self) -> bool {
        self.benchmark.active()
    }

    pub fn flush(&mut self) -> DyResult<()> {
        self.db.record_batch(&self.staged)?;
        self.staged.clear();
        self.flushed = Instant::now();
        Ok(())
    }
    pub fn background(&mut self, v: bool) {
        if self.background && !v {
            self.sampled = Instant::now() - Duration::from_secs(12);
        }
        self.background = v;
    }
    fn needs_feedback(&self) -> bool {
        #[cfg(windows)]
        {
            self.settings.guardian || self.external.adjusting()
        }
        #[cfg(not(windows))]
        {
            false
        }
    }
    fn sample_period(&self, idle: bool) -> Duration {
        Duration::from_millis(if !self.monitor.ready {
            350
        } else if idle {
            10_000
        } else {
            SAMPLE_MS
        })
    }
    fn activity_period(&self) -> Duration {
        Duration::from_millis(if cfg!(windows) && self.settings.guardian {
            750
        } else {
            2000
        })
    }
    pub fn next_wake(&self) -> Duration {
        if self.closing {
            return Duration::from_secs(1);
        }
        let idle = self.background && !self.needs_feedback();
        let mut due = self
            .sample_period(idle)
            .saturating_sub(self.sampled.elapsed())
            .min(Duration::from_secs(60).saturating_sub(self.flushed.elapsed()));
        if !idle {
            due = due.min(
                self.activity_period()
                    .saturating_sub(self.checked.elapsed()),
            );
        }
        if self.benchmark.active() {
            due = due.min(Duration::from_millis(200));
        }
        // Control changes and window transitions unpark the native worker.
        due.max(Duration::from_millis(1))
    }
    pub fn tick(&mut self) {
        if self.closing {
            return;
        }
        if self
            .retry_disable
            .is_some_and(|at| at.elapsed() >= Duration::from_secs(5))
        {
            self.persist_disabled();
        }
        if self.benchmark.tick()
            && let Err(e) = self.db.store("benchmark", &self.benchmark.last)
        {
            self.warning = Some(e)
        }
        let idle = self.background && !self.needs_feedback();
        if !idle && self.checked.elapsed() >= self.activity_period() {
            self.activity = platform::activity();
            self.checked = Instant::now();
        }
        if self.sampled.elapsed() >= self.sample_period(idle) {
            self.sampled = Instant::now();
            self.monitor.measure(&self.settings, !self.background);
            self.push_reading(self.monitor.reading.clone());
            self.regulate();
        }
        if self.flushed.elapsed() >= Duration::from_secs(60)
            && let Err(e) = self.flush()
        {
            self.warning = Some(e);
            self.flushed = Instant::now();
        }
    }
    fn push_reading(&mut self, r: Reading) {
        if self.history.back().is_some_and(|v| v.at >= r.at) {
            // Clock rollback can make a timestamp refer to a different point.
            self.history_epoch = self.history_epoch.wrapping_add(1);
            while self.history.back().is_some_and(|v| v.at >= r.at) {
                self.history.pop_back();
            }
            self.staged.retain(|v| v.at < r.at);
        }
        let oldest = r.at.saturating_sub(HISTORY_SECONDS * 1000);
        while self.history.front().is_some_and(|v| v.at < oldest) {
            self.history.pop_front();
        }
        self.staged.push(r.clone());
        if self.staged.len() > 120 {
            self.staged.remove(0);
        }
        self.history.push_back(r);
        while self.history.len() > HISTORY_SECONDS as usize * 1000 / SAMPLE_MS as usize + 2 {
            self.history.pop_front();
        }
    }
    fn regulate(&mut self) {
        if !self.monitor.ready {
            return;
        }
        let mode = self.settings.effective(&self.activity).0;
        self.plan = self.policy.plan(
            &self.history,
            &self.monitor.rows,
            &self.settings,
            mode,
            self.activity.foreground.as_deref(),
        );
        #[cfg(windows)]
        self.external.govern(&mut self.monitor.rows, &mut self.plan);
    }
    fn snapshot(&self, cursor: Option<(u64, u64)>) -> Value {
        let start = cursor.and_then(|(after, epoch)| {
            if epoch != self.history_epoch {
                return None;
            }
            self.history
                .iter()
                .rposition(|v| v.at == after)
                .map(|pos| pos + 1)
        });
        let history: Vec<_> = self.history.range(start.unwrap_or(0)..).collect();
        let anchor = start.map(|index| self.history[index - 1].at);
        let (mode, reason) = self.settings.effective(&self.activity);
        #[cfg(windows)]
        let overhead = &self.monitor.meter;
        #[cfg(not(windows))]
        let overhead = Value::Null;
        json!({"overhead":overhead,"background":self.background,"audit":self.audit.status(),"platform":self.monitor.platform,"settings":self.settings,
        "effective":mode,"reason":reason,"activity":self.activity,"sampleMs":SAMPLE_MS,
        "ready":self.monitor.ready,"reading":self.monitor.reading,"rows":self.monitor.rows,
        "history":history,"historyAnchor":anchor,"historyEpoch":self.history_epoch,"historyStart":self.history.front().map(|v|v.at),
        "compactTray":self.compact_tray,"plan":self.plan,"warning":if self.retry_disable.is_some(){Some("guardOffPending")}else{self.warning.as_deref()},"clients":crate::providers::CLIENTS,
        "benchmark":{"active":self.benchmark.active(),"first":self.benchmark.first,"limit":self.benchmark.limit,
        "elapsedMs":self.benchmark.elapsed(),"last":self.benchmark.last,"error":self.benchmark.error}})
    }
    fn persist_disabled(&mut self) {
        if self.db.store("config", &self.settings).is_err() {
            self.retry_disable = Some(Instant::now());
        } else {
            self.retry_disable = None;
            let _ = self.db.store("guardSessionOpen", &false);
        }
    }
    fn disable(&mut self, all: bool) -> DyResult<()> {
        self.settings.guardian = false;
        self.sampled = Instant::now() - Duration::from_secs(11);
        // The user must be able to release jobs even with a locked database,
        // a read-only profile or no disk space. Attempt every release first.
        #[cfg(windows)]
        let released = if all {
            self.external.clear()
        } else {
            self.external.release_automatic()
        };
        #[cfg(not(windows))]
        let released = {
            let _ = all;
            Ok(())
        };
        self.regulate();
        self.persist_disabled();
        released
    }
    fn set_guardian(&mut self, enabled: bool) -> DyResult<()> {
        if !enabled {
            return self.disable(false);
        }
        if !cfg!(windows) {
            return Err("unsupported".into());
        }
        let mut next = self.settings.clone();
        next.guardian = enabled;
        self.db.store("guardSessionOpen", &true)?;
        self.db.store("config", &next)?;
        self.retry_disable = None;
        if self.warning.as_deref() == Some("guardRecovery") {
            self.warning = None;
        }
        self.settings = next;
        self.sampled = Instant::now() - Duration::from_secs(11);
        self.regulate();
        Ok(())
    }
    pub fn handle(&mut self, request: Request) -> DyResult<Value> {
        if self.closing
            && !matches!(
                request,
                Request::Snapshot | Request::Poll { .. } | Request::ReleaseAll
            )
        {
            return Err("closing".into());
        }
        match request {
            Request::Artifacts
            | Request::Accounts { .. }
            | Request::ProjectFiles { .. }
            | Request::FindMoves { .. }
            | Request::Recovery { .. }
            | Request::EarlierArtifacts { .. }
            | Request::Capture { .. }
            | Request::Decide { .. } => {
                return self.audit.handle(request);
            }
            Request::Snapshot => return Ok(self.snapshot(None)),
            Request::Poll { after, epoch } => return Ok(self.snapshot(Some((after, epoch)))),
            Request::CompactTray { enabled } => {
                if !cfg!(windows) || !self.monitor.platform.tray {
                    return Err("unsupported".into());
                }
                self.db.store("compactTray", &enabled)?;
                self.compact_tray = enabled;
            }
            Request::Mode { mode } => {
                let mut new = self.settings.clone();
                new.mode = mode;
                self.db.store("config", &new)?;
                self.settings = new;
                self.regulate()
            }
            Request::Settings { mut settings } => {
                settings.validate()?;
                // A stale editor cannot enable or disable the controller.
                settings.guardian = self.settings.guardian;
                self.db.store("config", &settings)?;
                self.settings = *settings;
                self.monitor.reset_attribution();
                self.regulate();
            }
            Request::Guardian { enabled } => self.set_guardian(enabled)?,
            Request::ReleaseAll => self.disable(true)?,
            Request::EndSelected { targets } => {
                #[cfg(windows)]
                self.external
                    .stop_selected(&mut self.monitor.rows, &targets)?;
                #[cfg(not(windows))]
                {
                    let _ = targets;
                    return Err("unsupported".into());
                }
                #[cfg(windows)]
                {
                    self.sampled = Instant::now() - Duration::from_secs(11);
                }
            }
            Request::External {
                pid,
                birth,
                operation,
            } => {
                #[cfg(windows)]
                {
                    self.external
                        .apply(&mut self.monitor.rows, pid, &birth, operation)?;
                    self.regulate();
                }
                #[cfg(not(windows))]
                {
                    let _ = (pid, birth, operation);
                    return Err("unsupported".into());
                }
            }
            Request::StartBenchmark { cpu } => {
                if self.benchmark.active() {
                    return Err("busy".into());
                }
                if self.monitor.reading.available_mib < self.settings.reserve_mib + 256
                    || self
                        .monitor
                        .reading
                        .commit_free_mib
                        .is_some_and(|v| v < 512)
                {
                    return Err("lowMemory".into());
                }
                self.benchmark.start(cpu)?;
            }
            Request::CancelBenchmark => self.benchmark.cancel(),
            Request::ClearHistory => {
                if self.benchmark.active() {
                    return Err("busy".into());
                }
                self.db.clear()?;
                self.staged.clear();
                self.history.clear();
                self.history_epoch = self.history_epoch.wrapping_add(1);
                self.benchmark.last = None;
                self.benchmark.error = None;
                // Clearing old telemetry must not silently remove a manual
                // working-set limit. Keep the live plan until a fresh sample.
                self.sampled = Instant::now() - Duration::from_secs(11);
            }
        }
        Ok(Value::Null)
    }
    pub fn history_export(&mut self) -> DyResult<crate::storage::HistoryExport> {
        self.flush()?;
        self.db.history_export(self.benchmark.last.clone())
    }
    pub fn import_receipts(&mut self, path: &std::path::Path) -> DyResult<Value> {
        self.audit.import(path.to_path_buf())
    }
    pub fn release_external(&mut self) {
        #[cfg(windows)]
        {
            let _ = self.external.clear();
        }
    }
    pub fn prepare_exit(&mut self) -> DyResult<()> {
        self.closing = true;
        self.benchmark.cancel();
        let was_on = self.settings.guardian;
        self.settings.guardian = false;
        #[cfg(windows)]
        let result = self.external.clear();
        #[cfg(not(windows))]
        let result: DyResult<()> = Ok(());
        if !was_on && self.retry_disable.is_some() {
            self.persist_disabled();
        }
        if result.is_ok() && was_on {
            let _ = self.db.store("guardSessionOpen", &false);
        }
        let flushed = self.flush();
        result.and(flushed)
    }
    pub fn resume_after_exit_failure(&mut self) {
        self.closing = false;
        self.settings.guardian = false;
        self.persist_disabled();
        self.sampled = Instant::now() - Duration::from_secs(11);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[cfg(windows)]
    fn emergency_unlimits_real_process_while_sqlite_is_read_only() {
        use std::os::windows::process::CommandExt;
        use std::process::{Command, Stdio};
        let exe = std::env::current_exe().unwrap();
        let mut child = Command::new(&exe)
            .args([
                "--ignored",
                "--exact",
                "monitor::tests::temporary_runtime_fixture",
            ])
            .creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW)
            .env("DY_TEMPORARY_CHILD", "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        let pid = child.id();
        let stamp = crate::evidence::win::process(pid).unwrap().1;
        let mut e = Engine::new(Store::memory().unwrap(), false).unwrap();
        e.monitor.rows = vec![ProcessRow {
            pid,
            parent: None,
            name: exe.file_name().unwrap().to_string_lossy().into_owned(),
            agent: Some("fixture".into()),
            worker: false,
            started: stamp / 10_000_000 - 11_644_473_600,
            elapsed: 5,
            cpu: 0.,
            memory_mib: 0.,
            private_mib: None,
            ports: vec![],
            alerts: vec![],
            control: None,
        }];
        crate::platform::mark_controllable(
            &mut e.monitor.rows,
            &std::collections::HashSet::from([pid]),
        );
        e.monitor.ready = true;
        e.push_reading(point(now_ms()));
        for operation in [
            ExternalAction::Resident { mib: 160 },
            ExternalAction::Limit { cpu: 5 },
        ] {
            e.handle(Request::External {
                pid,
                birth: stamp.to_string(),
                operation,
            })
            .unwrap();
        }
        assert_eq!(e.monitor.rows[0].control.as_ref().unwrap().limit, Some(5));
        assert_eq!(
            e.monitor.rows[0].control.as_ref().unwrap().resident_cap_mib,
            Some(160)
        );
        e.db.conn.execute_batch("PRAGMA query_only=ON").unwrap();
        e.handle(Request::ReleaseAll).unwrap();
        let state = e.monitor.rows[0].control.as_ref().unwrap();
        assert!(state.limit.is_none() && state.resident_cap_mib.is_none());
        assert!(child.try_wait().unwrap().is_none());
        assert!(e.retry_disable.is_some());
        drop(child.stdin.take());
        assert!(child.wait().unwrap().success());
        e.audit.finish();
    }
    #[test]
    fn release_does_not_depend_on_writable_config() {
        let mut e = Engine::new(Store::memory().unwrap(), false).unwrap();
        e.settings.guardian = true;
        e.db.store("config", &e.settings).unwrap();
        e.db.conn.execute_batch("PRAGMA query_only=ON").unwrap();
        e.handle(Request::ReleaseAll).unwrap();
        assert!(!e.settings.guardian);
        assert_eq!(
            e.handle(Request::Snapshot).unwrap()["warning"],
            "guardOffPending"
        );
        e.db.conn.execute_batch("PRAGMA query_only=OFF").unwrap();
        e.retry_disable = Some(Instant::now() - Duration::from_secs(8));
        e.tick();
        assert!(!e.db.load::<Settings>("config").unwrap().unwrap().guardian);
        assert!(e.retry_disable.is_none());
        e.audit.finish();
    }
    #[cfg(windows)]
    #[test]
    fn fault_during_disable_never_rearms_guard_on_restart() {
        let tmp = tempfile::tempdir().unwrap();
        {
            let mut e = Engine::new(Store::open(tmp.path()).unwrap(), false).unwrap();
            e.handle(Request::Guardian { enabled: true }).unwrap();
            e.db.conn.execute_batch("PRAGMA query_only=ON").unwrap();
            e.handle(Request::ReleaseAll).unwrap();
            assert!(e.retry_disable.is_some());
            e.audit.finish();
        }
        let mut e = Engine::new(Store::open(tmp.path()).unwrap(), false).unwrap();
        assert!(!e.settings.guardian);
        assert_eq!(e.warning.as_deref(), Some("guardRecovery"));
        e.handle(Request::Guardian { enabled: true }).unwrap();
        e.prepare_exit().unwrap();
        e.audit.finish();
        drop(e);
        let mut resumed = Engine::new(Store::open(tmp.path()).unwrap(), false).unwrap();
        assert!(resumed.settings.guardian);
        resumed.handle(Request::ReleaseAll).unwrap();
        resumed.audit.finish();
    }
    fn point(at: u64) -> Reading {
        Reading {
            at,
            total_mib: 16384,
            available_mib: 8192,
            used_mib: 8192,
            cpu: 32.5,
            agent_cpu: 7.5,
            agent_mib: 1762,
            commit_free_mib: Some(12400),
            commit_limit_mib: Some(36000),
        }
    }
    #[test]
    fn history_increment_transfers_only_new_points_and_resets_safely() {
        let mut e = Engine::new(Store::memory().unwrap(), false).unwrap();
        let start = 1_700_000_000_000;
        for i in 0..450 {
            e.push_reading(point(start + i * SAMPLE_MS))
        }
        let epoch = e.history_epoch;
        let after = e.history.back().unwrap().at;
        let full = e.handle(Request::Snapshot).unwrap();
        let unchanged = e.handle(Request::Poll { after, epoch }).unwrap();
        assert_eq!(full["history"].as_array().unwrap().len(), 450);
        assert!(unchanged["history"].as_array().unwrap().is_empty());
        e.push_reading(point(after + SAMPLE_MS));
        let next = e.handle(Request::Poll { after, epoch }).unwrap();
        assert_eq!(next["historyAnchor"], after);
        assert_eq!(next["history"].as_array().unwrap().len(), 1);
        assert_eq!(next["history"][0]["at"], after + SAMPLE_MS);
        let whole = e.handle(Request::Snapshot).unwrap();
        let full_bytes = serde_json::to_vec(&whole).unwrap().len();
        let delta_bytes = serde_json::to_vec(&next).unwrap().len();
        println!(
            "History stress {} points. Full {} bytes, incremental {} bytes, unchanged {} bytes (isolated engine)",
            whole["history"].as_array().unwrap().len(),
            full_bytes,
            delta_bytes,
            serde_json::to_vec(&unchanged).unwrap().len()
        );
        assert!(delta_bytes * 8 < full_bytes);
        e.push_reading(point(after + 2 * SAMPLE_MS));
        assert_eq!(e.history.front().unwrap().at, start + SAMPLE_MS);
        let stale = e
            .handle(Request::Poll {
                after: start,
                epoch,
            })
            .unwrap();
        assert!(stale["historyAnchor"].is_null());
        assert_eq!(stale["history"].as_array().unwrap().len(), 451);
        e.push_reading(point(after));
        let rolled = e.handle(Request::Poll { after, epoch }).unwrap();
        assert_ne!(rolled["historyEpoch"], epoch);
        assert!(rolled["historyAnchor"].is_null());
        assert_eq!(e.history.back().unwrap().at, after);
        let before_clear = e.history_epoch;
        e.handle(Request::ClearHistory).unwrap();
        e.push_reading(point(after));
        let fresh = e
            .handle(Request::Poll {
                after,
                epoch: before_clear,
            })
            .unwrap();
        assert!(fresh["historyAnchor"].is_null());
        assert_eq!(fresh["history"].as_array().unwrap().len(), 1);
        e.audit.finish();
    }
    #[test]
    fn tray_waits_for_real_deadlines_and_wakes_on_restore() {
        let mut e = Engine::new(Store::memory().unwrap(), true).unwrap();
        e.monitor.ready = true;
        e.background(true);
        e.sampled = Instant::now();
        e.flushed = Instant::now();
        assert!(e.next_wake() >= Duration::from_secs(9));
        e.flushed = Instant::now() - Duration::from_secs(59);
        assert!(e.next_wake() <= Duration::from_secs(1));
        e.flushed = Instant::now();
        e.background(false);
        assert_eq!(e.next_wake(), Duration::from_millis(1));
        e.audit.finish();
    }
    #[cfg(windows)]
    #[test]
    fn compact_minimize_is_optional_and_backward_compatible() {
        let d = tempfile::tempdir().unwrap();
        {
            let mut e = Engine::new(Store::open(d.path()).unwrap(), true).unwrap();
            assert!(e.compact_tray);
            e.handle(Request::CompactTray { enabled: false }).unwrap();
            assert!(!e.compact_tray);
            assert!(e.db.load::<Settings>("config").unwrap().is_none());
            e.audit.finish();
        }
        {
            let mut e = Engine::new(Store::open(d.path()).unwrap(), true).unwrap();
            assert!(!e.compact_tray);
            e.handle(Request::CompactTray { enabled: true }).unwrap();
            assert!(e.compact_tray);
            e.audit.finish();
        }
        let prior = Store::memory().unwrap();
        prior.store("config", &Settings::default()).unwrap();
        let previous = Engine::new(prior, true).unwrap();
        assert!(!previous.compact_tray);
        previous.audit.finish();
        let mut e = Engine::new(Store::open(d.path()).unwrap(), false).unwrap();
        assert!(!e.compact_tray);
        assert!(e.handle(Request::CompactTray { enabled: true }).is_err());
        e.audit.finish();
    }
    #[test]
    fn no_command_launcher_or_generic_kill_ipc_remains() {
        for json in [
            r#"{"type":"enqueue","spec":{}}"#,
            r#"{"type":"tools"}"#,
            r#"{"type":"stop","id":1}"#,
            r#"{"type":"emergency"}"#,
        ] {
            assert!(serde_json::from_str::<Request>(json).is_err())
        }
    }
}
