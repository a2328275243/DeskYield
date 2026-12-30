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
    staged: Vec<Reading>,
    flushed: Instant,
    pub background: bool,
    sampled: Instant,
    checked: Instant,
    warning: Option<String>,
}

impl Engine {
    pub fn new(db: Store, tray: bool) -> DyResult<Self> {
        let settings = db.load::<Settings>("config")?.unwrap_or_default();
        settings.validate()?;
        let mut benchmark = Benchmark::default();
        benchmark.last = db.load("benchmark")?;
        let history = db.readings(HISTORY_SECONDS)?;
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
            staged: Vec::new(),
            flushed: Instant::now(),
            background: false,
            monitor,
            activity: platform::activity(),
            #[cfg(windows)]
            external: Default::default(),
            sampled: Instant::now(),
            checked: Instant::now(),
            warning: None,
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
    pub fn next_wake(&self) -> Duration {
        Duration::from_millis(if self.benchmark.active() {
            200
        } else if self.background && !self.needs_feedback() {
            2000
        } else {
            500
        })
    }
    pub fn tick(&mut self) {
        if self.benchmark.tick()
            && let Err(e) = self.db.store("benchmark", &self.benchmark.last)
        {
            self.warning = Some(e)
        }
        let idle = self.background && !self.needs_feedback();
        if !idle
            && self.checked.elapsed()
                >= Duration::from_millis(if cfg!(windows) && self.settings.guardian {
                    750
                } else {
                    2000
                })
        {
            self.activity = platform::activity();
            self.checked = Instant::now();
        }
        if self.sampled.elapsed()
            >= Duration::from_millis(if !self.monitor.ready {
                350
            } else if idle {
                10000
            } else {
                SAMPLE_MS
            })
        {
            self.sampled = Instant::now();
            self.monitor.measure(&self.settings, !self.background);
            let r = &self.monitor.reading;
            self.staged.push(r.clone());
            if self.staged.len() > 120 {
                self.staged.remove(0);
            }
            self.history
                .retain(|v| v.at < r.at && v.at >= r.at.saturating_sub(HISTORY_SECONDS * 1000));
            self.history.push_back(r.clone());
            while self.history.len() > HISTORY_SECONDS as usize * 1000 / SAMPLE_MS as usize + 2 {
                self.history.pop_front();
            }
            self.regulate();
        }
        if self.flushed.elapsed() >= Duration::from_secs(60)
            && let Err(e) = self.flush()
        {
            self.warning = Some(e);
            self.flushed = Instant::now();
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
    fn snapshot(&self) -> Value {
        let (mode, reason) = self.settings.effective(&self.activity);
        #[cfg(windows)]
        let overhead = &self.monitor.meter;
        #[cfg(not(windows))]
        let overhead = Value::Null;
        json!({"overhead":overhead,"background":self.background,"audit":self.audit.status(),"platform":self.monitor.platform,"settings":self.settings,
        "effective":mode,"reason":reason,"activity":self.activity,"sampleMs":SAMPLE_MS,
        "ready":self.monitor.ready,"reading":self.monitor.reading,"rows":self.monitor.rows,
        "history":self.history,"plan":self.plan,"warning":self.warning,"clients":crate::providers::CLIENTS,
        "benchmark":{"active":self.benchmark.active(),"first":self.benchmark.first,"limit":self.benchmark.limit,
        "elapsedMs":self.benchmark.elapsed(),"last":self.benchmark.last,"error":self.benchmark.error}})
    }
    fn set_guardian(&mut self, enabled: bool) -> DyResult<()> {
        if enabled && !cfg!(windows) {
            return Err("unsupported".into());
        }
        let mut next = self.settings.clone();
        next.guardian = enabled;
        self.db.store("config", &next)?;
        self.settings = next;
        self.sampled = Instant::now() - Duration::from_secs(11);
        self.regulate();
        Ok(())
    }
    pub fn handle(&mut self, request: Request) -> DyResult<Value> {
        match request {
            Request::Artifacts
            | Request::EarlierArtifacts { .. }
            | Request::Capture { .. }
            | Request::Decide { .. } => {
                return self.audit.handle(request);
            }
            Request::Snapshot => return Ok(self.snapshot()),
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
            Request::ReleaseAll => {
                self.set_guardian(false)?;
                #[cfg(windows)]
                self.external.clear()?;
                self.regulate();
            }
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
}

#[cfg(test)]
mod tests {
    use super::*;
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
