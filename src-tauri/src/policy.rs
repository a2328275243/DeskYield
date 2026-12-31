//! Scheduling existing agent workers. No task launcher, no clock-based kills,
//! and no suspended process queue. A yielding worker is still runnable.
use crate::model::{Budget, Mode, ProcessRow, QueuePolicy, Reading, Settings};
use serde::Serialize;
use std::collections::{BTreeMap, HashMap, VecDeque};

#[cfg(windows)]
pub fn commit_status() -> (Option<u64>, Option<u64>) {
    use windows_sys::Win32::System::ProcessStatus::{GetPerformanceInfo, PERFORMANCE_INFORMATION};
    let mut info = PERFORMANCE_INFORMATION::default();
    // SAFETY: fixed-size native output structure. Commit headroom and available
    // physical memory are different resources. Keep them separate throughout.
    if unsafe { GetPerformanceInfo(&mut info, size_of::<PERFORMANCE_INFORMATION>() as u32) } == 0 {
        return (None, None);
    }
    let mib =
        |pages: usize| (pages as u64).saturating_mul(info.PageSize as u64) / crate::model::MIB;
    (
        Some(mib(info.CommitLimit.saturating_sub(info.CommitTotal))),
        Some(mib(info.CommitLimit)),
    )
}
#[cfg(not(windows))]
pub fn commit_status() -> (Option<u64>, Option<u64>) {
    (None, None)
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Forecast {
    pub samples: usize,
    pub available_mib: Option<u64>,
    pub seconds_to_reserve: Option<u64>,
    pub rate_mib_s: Option<f64>,
    pub commit_rate_mib_s: Option<f64>,
    pub commit_seconds_to_reserve: Option<u64>,
    pub stability: &'static str,
}

fn median(mut values: Vec<f64>) -> f64 {
    values.sort_by(f64::total_cmp);
    let n = values.len();
    if n.is_multiple_of(2) {
        (values[n / 2 - 1] + values[n / 2]) / 2.0
    } else {
        values[n / 2]
    }
}

/// Median slopes (Theil–Sen), limited to a short window and at most 24 points.
/// Do not extrapolate across suspend, clock jumps or unrelated recordings.
pub fn forecast(h: &VecDeque<Reading>, reserve: u64) -> Forecast {
    let Some(last) = h.back() else {
        return Forecast::default();
    };
    let mut data = Vec::new();
    let mut previous = last.at;
    for r in h.iter().rev().take(24) {
        if r.total_mib != last.total_mib
            || r.at > previous
            || previous - r.at > 15_000
            || last.at - r.at > 90_000
        {
            break;
        }
        data.push(r);
        previous = r.at;
    }
    let mut result = Forecast {
        samples: data.len(),
        stability: "collecting",
        ..Default::default()
    };
    if data.len() < 6 || last.at - previous < 10_000 {
        return result;
    }
    let mut slopes = vec![];
    let mut commit = vec![];
    for (i, a) in data.iter().enumerate() {
        for b in &data[i + 1..] {
            let dt = (a.at - b.at) as f64 / 1000.;
            if dt >= 4. {
                slopes.push((a.available_mib as f64 - b.available_mib as f64) / dt);
                if a.commit_limit_mib == last.commit_limit_mib
                    && b.commit_limit_mib == last.commit_limit_mib
                    && let (Some(x), Some(y)) = (a.commit_free_mib, b.commit_free_mib)
                {
                    commit.push((x as f64 - y as f64) / dt);
                }
            }
        }
    }
    if slopes.is_empty() {
        return result;
    }
    let rate = median(slopes.clone());
    let deviation = median(slopes.iter().map(|x| (x - rate).abs()).collect());
    // This is trend consistency, not a probability or an OOM guarantee.
    result.stability = if deviation > rate.abs().max(8.) * 0.8 {
        "noisy"
    } else if data.len() >= 10 && last.at - previous >= 18_000 {
        "steady"
    } else {
        "short"
    };
    if commit.len() >= 10
        && let (Some(free), Some(limit)) = (last.commit_free_mib, last.commit_limit_mib)
    {
        let slope = median(commit.clone());
        let threshold = (limit / 16).clamp(768, 4096);
        result.commit_rate_mib_s = Some(slope);
        if slope < -8.
            && free > threshold
            && commit.iter().filter(|v| **v < -2.).count() * 4 >= commit.len() * 3
        {
            result.commit_seconds_to_reserve =
                Some(((free - threshold) as f64 / -slope).ceil() as u64);
        }
    }
    result.rate_mib_s = Some(rate);
    let available = last.available_mib as f64;
    result.available_mib = Some(
        (available + 60. * rate)
            .clamp(0., last.total_mib as f64)
            .round() as u64,
    );
    if result.stability != "noisy" && rate < -2.0 && available > reserve as f64 {
        result.seconds_to_reserve = Some(((available - reserve as f64) / -rate).ceil() as u64);
    }
    result
}

#[derive(Debug, Serialize, Clone, Copy, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum Pressure {
    #[default]
    Normal,
    Approaching,
    Tight,
    Critical,
}

#[derive(Debug, Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct Directive {
    pub pid: u32,
    pub state: &'static str,
    pub reason: &'static str,
    pub resident_mib: Option<u64>,
    pub priority: bool,
    pub memory_priority: bool,
    pub fault_rate: Option<u64>,
    pub stale_secs: u32,
    pub error: Option<String>,
    pub role: &'static str,
    pub preferred: bool,
    pub waited_secs: u64,
    pub cooldown_secs: u64,
    pub guard_group: Option<u32>,
}
impl Directive {
    pub fn new(pid: u32, state: &'static str, reason: &'static str) -> Self {
        Self {
            pid,
            state,
            reason,
            resident_mib: None,
            priority: false,
            memory_priority: false,
            fault_rate: None,
            stale_secs: 0,
            error: None,
            role: "other",
            preferred: false,
            waited_secs: 0,
            cooldown_secs: 0,
            guard_group: None,
        }
    }
}

#[derive(Default, Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Plan {
    pub pressure: Pressure,
    pub reason: &'static str,
    pub reserve_mib: u64,
    pub forecast: Forecast,
    pub workers: usize,
    pub promoted: usize,
    pub groups: usize,
    pub effective_slots: usize,
    pub commit_reserve_mib: u64,
    pub entries: Vec<Directive>,
}

#[derive(Default)]
pub struct Controller {
    pressure: Pressure,
    clear_ticks: u8,
    reason: &'static str,
    baselines: HashMap<(u32, u64), u64>,
    first_wait: HashMap<(u32, u64), u64>,
    fair_start: Option<u64>,
    last_pressure_tick: Option<u64>,
}

fn role(row: &ProcessRow) -> &'static str {
    if row.agent.is_some() {
        return "agent";
    }
    let name = crate::model::normalized_exe(&row.name);
    if name.contains("mcp") {
        return "mcp";
    }
    if matches!(
        name.as_str(),
        "powershell" | "pwsh" | "cmd" | "bash" | "zsh" | "windowsterminal" | "conhost" | "sh"
    ) {
        return "terminal";
    }
    if matches!(
        name.as_str(),
        "rust-analyzer"
            | "clangd"
            | "tsserver"
            | "gopls"
            | "pyright-langserver"
            | "language_server_windows_x64"
    ) {
        return "indexer";
    }
    if matches!(
        name.as_str(),
        "ollama" | "llama-server" | "llama-cli" | "lm-studio" | "vllm"
    ) {
        return "inference";
    }
    if matches!(
        name.as_str(),
        "pytest" | "vitest" | "jest" | "ctest" | "nunit3-console"
    ) {
        return "test";
    }
    if row.worker
        && matches!(
            name.as_str(),
            "python" | "python3" | "node" | "nodejs" | "bun"
        )
    {
        return "tool";
    }
    if row.worker {
        return "compiler";
    }
    if !row.ports.is_empty() {
        return "service";
    }
    "other"
}
fn owner(row: &ProcessRow, by_pid: &HashMap<u32, &ProcessRow>) -> u32 {
    let mut root = row.parent.unwrap_or(row.pid);
    for _ in 0..32 {
        let Some(parent) = by_pid.get(&root) else {
            break;
        };
        if parent.agent.is_some() {
            break;
        }
        let Some(above) = parent.parent else { break };
        if above == root {
            break;
        }
        root = above;
    }
    root
}

impl Controller {
    fn pressure(&mut self, r: &Reading, fc: &Forecast, reserve: u64, budget: Budget) {
        let commit = r.commit_free_mib.unwrap_or(u64::MAX);
        let critical = (reserve / 2).clamp(256, 1024);
        let low_commit = (r.commit_limit_mib.unwrap_or_default() / 16).clamp(768, 4096);
        let (level, why) = if commit < critical {
            (Pressure::Critical, "commit")
        } else if r.available_mib < critical {
            (Pressure::Critical, "physical")
        } else if commit < low_commit {
            (Pressure::Tight, "commit")
        } else if r.available_mib < reserve {
            (Pressure::Tight, "physical")
        } else if fc.commit_seconds_to_reserve.is_some_and(|v| v <= 20) {
            (Pressure::Approaching, "commitForecast")
        } else if fc.seconds_to_reserve.is_some_and(|v| v <= 20)
            && fc.rate_mib_s.is_some_and(|v| v < -8.)
        {
            (Pressure::Approaching, "forecast")
        } else if r.agent_mib > budget.memory_mib {
            (Pressure::Approaching, "budget")
        } else {
            (Pressure::Normal, "normal")
        };
        let is_new = self.last_pressure_tick != Some(r.at);
        self.last_pressure_tick = Some(r.at);
        if self.pressure != Pressure::Normal && level == Pressure::Normal {
            if r.available_mib < reserve + 256
                || commit < low_commit + 256
                || r.agent_mib > budget.memory_mib * 95 / 100
            {
                self.clear_ticks = 0;
            } else if is_new {
                self.clear_ticks = self.clear_ticks.saturating_add(1)
            }
            if self.clear_ticks < 3 {
                self.reason = "recovering";
                return;
            }
        }
        self.clear_ticks = 0;
        self.pressure = level;
        self.reason = why;
    }

    pub fn plan(
        &mut self,
        history: &VecDeque<Reading>,
        rows: &[ProcessRow],
        settings: &Settings,
        mode: Mode,
        foreground: Option<&str>,
    ) -> Plan {
        let Some(r) = history.back() else {
            return Plan::default();
        };
        let b = settings.budget(mode);
        let automatic = (r.total_mib
            / match mode {
                Mode::Game => 8,
                Mode::Idle => 32,
                _ => 16,
            })
        .clamp(512, 4096);
        let reserve = settings
            .reserve_mib
            .max(automatic)
            .min((r.total_mib / 2).max(512));
        let fc = forecast(history, reserve);
        self.pressure(r, &fc, reserve, b);
        let pressured = self.pressure != Pressure::Normal;
        let configured = usize::from(b.slots);
        let slots = match self.pressure {
            Pressure::Critical => 1,
            Pressure::Tight => configured.div_ceil(2),
            Pressure::Approaching => configured.saturating_sub(1).max(1),
            Pressure::Normal => configured,
        };
        let by_pid: HashMap<_, _> = rows.iter().map(|r| (r.pid, r)).collect();
        let mut workers: Vec<_> = rows
            .iter()
            .filter(|p| {
                p.worker
                    && p.parent.is_some()
                    && (!cfg!(windows) || p.control.is_some())
                    && !foreground.is_some_and(|f| f.eq_ignore_ascii_case(&p.name))
                    && (p.cpu >= 0.1
                        || p.memory_mib >= 64.
                        || self.first_wait.contains_key(&(p.pid, p.started)))
            })
            .collect();
        let mut current = HashMap::new();
        let mut waiting = HashMap::new();
        workers.sort_by_key(|p| {
            let age = self
                .first_wait
                .get(&(p.pid, p.started))
                .copied()
                .map(|v| r.at.saturating_sub(v))
                .unwrap_or_default();
            let size = if settings.policy == QueuePolicy::Fit && age < 120_000 {
                p.memory_mib as u64 / 128
            } else {
                0
            };
            (
                age < 120_000,
                if age >= 120_000 { u64::MAX - age } else { 0 },
                size,
                p.started,
                p.pid,
            )
        });
        // One worker per conversation root before any root gets a second
        // slot. Rotate the lead root in 30s epochs, keeping the chosen
        // FIFO/fit order and age protection within each group.
        let mut groups = BTreeMap::new();
        for &p in &workers {
            groups
                .entry(owner(p, &by_pid))
                .or_insert_with(VecDeque::new)
                .push_back(p);
        }
        let group_count = groups.len();
        if group_count > 1 && workers.len() > slots {
            let since = *self.fair_start.get_or_insert(r.at);
            let index = (r.at.saturating_sub(since) / 30_000) as usize % group_count;
            let mut lanes: Vec<_> = groups.into_values().collect();
            lanes.rotate_left(index);
            workers.clear();
            while !lanes.is_empty() {
                for lane in &mut lanes {
                    if let Some(p) = lane.pop_front() {
                        workers.push(p)
                    }
                }
                lanes.retain(|lane| !lane.is_empty());
            }
        } else {
            self.fair_start = None;
        }
        let ranking: HashMap<_, _> = workers
            .iter()
            .enumerate()
            .map(|(n, p)| (p.pid, n))
            .collect();
        let total_cpu: f32 = workers.iter().map(|p| p.cpu).sum();
        let crowded = workers.len() > slots;
        let cpu_hot = total_cpu >= f32::from(b.cpu);
        let mut entries: Vec<Directive> = rows
            .iter()
            .map(|p| {
                let Some(&rank) = ranking.get(&p.pid) else {
                    let category = if foreground.is_some_and(|f| f.eq_ignore_ascii_case(&p.name)) {
                        "foreground"
                    } else {
                        "conversation"
                    };
                    return Directive::new(p.pid, "protected", category);
                };
                if !settings.guardian {
                    return Directive::new(p.pid, "watch", "disabled");
                }
                if !cfg!(windows) {
                    return Directive::new(p.pid, "watch", "platform");
                }
                if p.control.is_none() {
                    return Directive::new(p.pid, "watch", "unverified");
                }
                let id = (p.pid, p.started);
                let initial = self
                    .baselines
                    .get(&id)
                    .copied()
                    .unwrap_or(p.memory_mib.ceil() as u64);
                let excess = rank >= slots;
                let yield_cpu = excess || cpu_hot || mode == Mode::Game || pressured;
                if crowded && excess {
                    waiting.insert(id, self.first_wait.get(&id).copied().unwrap_or(r.at));
                }
                if !yield_cpu {
                    return Directive::new(p.pid, "normal", "slot");
                }
                let reason = if pressured {
                    self.reason
                } else if excess {
                    "slots"
                } else if mode == Mode::Game {
                    "game"
                } else {
                    "cpu"
                };
                let mut d = Directive::new(p.pid, "yield", reason);
                // Retain relative priority for the selected group under
                // pressure. Game and CPU triggers still protect foreground work.
                d.priority =
                    excess || cpu_hot || mode == Mode::Game || self.pressure == Pressure::Critical;
                d.memory_priority = pressured && (excess || self.pressure != Pressure::Approaching);
                // Stable pre-pressure reference: do not recursively shrink an already
                // reduced working set. Even under high pressure keep a hot-page floor.
                if pressured && initial >= 256 {
                    current.insert(id, initial);
                    let percent = match self.pressure {
                        Pressure::Critical => 70,
                        Pressure::Tight => 80,
                        _ => 90,
                    };
                    let cap = (initial
                        * (percent
                            + if !excess && self.pressure == Pressure::Tight {
                                5
                            } else {
                                0
                            })
                        / 100)
                        .max(192);
                    if cap < initial && self.reason != "recovering" {
                        d.resident_mib = Some(cap)
                    }
                }
                if !d.priority && !d.memory_priority && d.resident_mib.is_none() {
                    d.state = "normal";
                    d.reason = "slot"
                }
                d
            })
            .collect();
        for (d, row) in entries.iter_mut().zip(rows) {
            d.role = role(row);
            if let Some(&rank) = ranking.get(&d.pid) {
                d.guard_group = Some(owner(row, &by_pid));
                d.preferred = rank < slots;
                d.waited_secs = waiting
                    .get(&(row.pid, row.started))
                    .map(|at| r.at.saturating_sub(*at) / 1000)
                    .unwrap_or(0);
            } else if row.worker && row.control.is_none() && cfg!(windows) {
                d.reason = "unverified";
            }
        }
        self.baselines = current;
        self.first_wait = waiting;
        Plan {
            pressure: self.pressure,
            reason: self.reason,
            reserve_mib: reserve,
            forecast: fc,
            workers: workers.len(),
            promoted: slots.min(workers.len()),
            groups: group_count,
            effective_slots: slots,
            commit_reserve_mib: (r.commit_limit_mib.unwrap_or_default() / 16).clamp(768, 4096),
            entries,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::ExternalIdentity;
    fn reading(i: u64, free: u64) -> Reading {
        Reading {
            at: i * 2000,
            total_mib: 16_384,
            available_mib: free,
            commit_free_mib: Some(8000),
            commit_limit_mib: Some(24_000),
            ..Reading::default()
        }
    }
    fn row(id: u32) -> ProcessRow {
        ProcessRow {
            pid: id,
            parent: Some(1),
            name: "rustc.exe".into(),
            agent: None,
            worker: true,
            elapsed: 12,
            started: u64::from(id),
            cpu: 2.,
            memory_mib: 512.,
            private_mib: None,
            alerts: vec![],
            ports: vec![],
            control: Some(ExternalIdentity {
                birth: id.to_string(),
                limit: None,
                resident_cap_mib: None,
                system_resident_mib: None,
                soft_recovery: None,
            }),
        }
    }
    #[test]
    fn pressure_samples_are_unique_and_lanes_rotate_without_stopping_workers() {
        let mut policy = Controller::default();
        let mut cfg = Settings {
            guardian: true,
            ..Settings::default()
        };
        cfg.work.slots = 2;
        let rows: Vec<_> = (1..=10)
            .map(|i| {
                let mut r = row(i);
                r.parent = Some(if i <= 8 { 100 } else { 100 + i });
                r
            })
            .collect();
        let mut seen = std::collections::HashSet::new();
        for i in [0, 15, 30] {
            let plan = policy.plan(
                &VecDeque::from([reading(i, 6000)]),
                &rows,
                &cfg,
                Mode::Work,
                None,
            );
            let chosen: std::collections::HashSet<_> = plan
                .entries
                .iter()
                .filter(|e| e.preferred)
                .filter_map(|e| e.guard_group)
                .collect();
            assert_eq!(chosen.len(), 2);
            assert_eq!(plan.groups, 3);
            seen.extend(chosen);
        }
        assert_eq!(seen.len(), 3);
        let low = policy.plan(
            &VecDeque::from([reading(32, 390)]),
            &rows,
            &cfg,
            Mode::Work,
            None,
        );
        assert_eq!(low.effective_slots, 1);
        for _ in 0..5 {
            policy.plan(
                &VecDeque::from([reading(34, 5000)]),
                &rows,
                &cfg,
                Mode::Work,
                None,
            );
        }
        assert_ne!(policy.pressure, Pressure::Normal);
        for i in [35, 36] {
            policy.plan(
                &VecDeque::from([reading(i, 5000)]),
                &rows,
                &cfg,
                Mode::Work,
                None,
            );
        }
        assert_eq!(policy.pressure, Pressure::Normal);
    }
    #[test]
    fn forecasts_commit_separately_and_scales_reserve_by_mode() {
        let mut policy = Controller::default();
        let history = (0..12)
            .map(|i| {
                let mut r = reading(i, 9000);
                r.commit_free_mib = Some(4400 - i * 200);
                r
            })
            .collect();
        let plan = policy.plan(&history, &[], &Settings::default(), Mode::Game, None);
        assert_eq!(plan.reserve_mib, 2048);
        assert_eq!(plan.forecast.stability, "steady");
        assert_eq!(plan.forecast.commit_rate_mib_s, Some(-100.));
        assert_eq!(plan.forecast.commit_seconds_to_reserve, Some(7));
        assert_eq!(plan.reason, "commitForecast");
        let noisy: VecDeque<_> = (0..12)
            .map(|i| reading(i, if i % 2 == 0 { 8100 } else { 2000 }))
            .collect();
        let f = forecast(&noisy, 1024);
        assert!(f.seconds_to_reserve.is_none());
    }
    #[test]
    fn prediction_robust_to_outlier_and_gap() {
        let mut h = VecDeque::new();
        for i in 0..10 {
            h.push_back(reading(i, if i == 4 { 100 } else { 4096 - 40 * i }))
        }
        let estimate = forecast(&h, 1024);
        assert_eq!(estimate.rate_mib_s, Some(-20.));
        assert_eq!(estimate.available_mib, Some(2536));
        h.push_back(reading(85, 1700));
        assert!(forecast(&h, 1024).available_mib.is_none());
    }
    #[test]
    fn pressure_releases_after_three_good_samples() {
        let mut ctrl = Controller::default();
        let settings = Settings {
            guardian: true,
            ..Settings::default()
        };
        let mut p = row(5);
        let mut h = VecDeque::from([reading(0, 400)]);
        let a = ctrl.plan(&h, &[p.clone()], &settings, Mode::Work, None);
        assert_eq!(a.pressure, Pressure::Critical);
        if cfg!(windows) {
            assert_eq!(a.entries[0].resident_mib, Some(358))
        }
        p.memory_mib = 350.;
        h.push_back(reading(1, 400));
        let b = ctrl.plan(&h, &[p.clone()], &settings, Mode::Work, None);
        if cfg!(windows) {
            assert_eq!(b.entries[0].resident_mib, Some(358))
        }
        for i in 2..5 {
            h.push_back(reading(i, 5000));
            ctrl.plan(&h, &[p.clone()], &settings, Mode::Work, None);
        }
        assert_eq!(ctrl.pressure, Pressure::Normal);
    }
    #[test]
    fn eight_existing_workers_two_priority_slots_never_suspend() {
        let mut policy = Controller::default();
        let mut s = Settings {
            guardian: true,
            ..Settings::default()
        };
        s.work.slots = 2;
        let h = VecDeque::from([reading(1, 8192)]);
        let mut processes: Vec<_> = (4..12).map(row).collect();
        let mut chat = row(15);
        chat.worker = false;
        chat.name = "codex.exe".into();
        processes.push(chat);
        let p = policy.plan(&h, &processes, &s, Mode::Work, None);
        assert_eq!(p.workers, 8);
        assert_eq!(p.promoted, 2);
        assert_eq!(p.entries[8].state, "protected");
        if cfg!(windows) {
            assert_eq!(p.entries.iter().filter(|d| d.state == "yield").count(), 6)
        }
        processes.remove(0);
        let next = policy.plan(&h, &processes, &s, Mode::Work, None);
        if cfg!(windows) {
            assert_eq!(next.entries[1].state, "normal");
        }
    }
    #[test]
    #[cfg(windows)]
    fn fit_policy_promotes_an_aged_large_worker_without_suspending_it() {
        let mut policy = Controller::default();
        let mut settings = Settings {
            guardian: true,
            policy: QueuePolicy::Fit,
            ..Settings::default()
        };
        settings.work.slots = 1;
        let mut large = row(4);
        large.memory_mib = 1400.;
        let mut small = row(5);
        small.memory_mib = 160.;
        let rows = [large, small];
        for (sample, expected) in [(0, "yield"), (59, "yield"), (60, "normal")] {
            let h = VecDeque::from([reading(sample, 8192)]);
            let plan = policy.plan(&h, &rows, &settings, Mode::Work, None);
            assert_eq!(plan.entries[0].state, expected);
            assert_eq!(
                plan.entries.iter().filter(|d| d.state == "normal").count(),
                1
            );
        }
    }
    #[test]
    fn reserve_applies_to_commit_and_foreground_is_never_paced() {
        let mut r = reading(1, 6200);
        r.commit_free_mib = Some(120);
        let h = VecDeque::from([r]);
        let mut policy = Controller::default();
        let p = policy.plan(
            &h,
            &[row(3)],
            &Settings {
                guardian: true,
                ..Settings::default()
            },
            Mode::Work,
            Some("Rustc.exe"),
        );
        assert_eq!(p.pressure, Pressure::Critical);
        assert_eq!(p.reason, "commit");
        assert_eq!(p.entries[0].state, "protected");
    }
}
