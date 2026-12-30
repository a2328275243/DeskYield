//! Scheduling existing agent workers. No task launcher, no clock-based kills,
//! and no suspended process queue. A yielding worker is still runnable.
use crate::model::{Budget, Mode, ProcessRow, QueuePolicy, Reading, Settings};
use serde::Serialize;
use std::collections::{HashMap, VecDeque};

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
        ..Default::default()
    };
    if data.len() < 6 || last.at - previous < 10_000 {
        return result;
    }
    let mut slopes = vec![];
    for (i, a) in data.iter().enumerate() {
        for b in &data[i + 1..] {
            let dt = (a.at - b.at) as f64 / 1000.;
            if dt >= 4. {
                slopes.push((a.available_mib as f64 - b.available_mib as f64) / dt)
            }
        }
    }
    if slopes.is_empty() {
        return result;
    }
    let rate = median(slopes);
    result.rate_mib_s = Some(rate);
    let available = last.available_mib as f64;
    result.available_mib = Some(
        (available + 60. * rate)
            .clamp(0., last.total_mib as f64)
            .round() as u64,
    );
    if rate < -2.0 && available > reserve as f64 {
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
    pub entries: Vec<Directive>,
}

#[derive(Default)]
pub struct Controller {
    pressure: Pressure,
    clear_ticks: u8,
    reason: &'static str,
    baselines: HashMap<(u32, u64), u64>,
    first_wait: HashMap<(u32, u64), u64>,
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
        } else if fc.seconds_to_reserve.is_some_and(|v| v <= 20)
            && fc.rate_mib_s.is_some_and(|v| v < -8.)
        {
            (Pressure::Approaching, "forecast")
        } else if r.agent_mib > budget.memory_mib {
            (Pressure::Approaching, "budget")
        } else {
            (Pressure::Normal, "normal")
        };
        if self.pressure != Pressure::Normal && level == Pressure::Normal {
            if r.available_mib < reserve + 256
                || commit < low_commit + 256
                || r.agent_mib > budget.memory_mib * 95 / 100
            {
                self.clear_ticks = 0;
            } else {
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
        let reserve = settings
            .reserve_mib
            .max(512)
            .min((r.total_mib / 2).max(512));
        let fc = forecast(history, reserve);
        self.pressure(r, &fc, reserve, b);
        let pressured = self.pressure != Pressure::Normal;
        let slots = usize::from(b.slots);
        let mut workers: Vec<_> = rows
            .iter()
            .filter(|p| {
                p.worker
                    && p.parent.is_some()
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
            (age < 120_000, size, p.started, p.pid)
        });
        let ranking: HashMap<_, _> = workers
            .iter()
            .enumerate()
            .map(|(n, p)| (p.pid, n))
            .collect();
        let total_cpu: f32 = workers.iter().map(|p| p.cpu).sum();
        let crowded = workers.len() > slots;
        let cpu_hot = total_cpu >= f32::from(b.cpu);
        let entries = rows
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
                d.priority = excess || cpu_hot || pressured || mode == Mode::Game;
                d.memory_priority = pressured;
                // Stable pre-pressure reference: do not recursively shrink an already
                // reduced working set. Even under high pressure keep a hot-page floor.
                if pressured && initial >= 256 {
                    current.insert(id, initial);
                    let percent = match self.pressure {
                        Pressure::Critical => 70,
                        Pressure::Tight => 80,
                        _ => 90,
                    };
                    let cap = (initial * percent / 100).max(192);
                    if cap < initial && self.reason != "recovering" {
                        d.resident_mib = Some(cap)
                    }
                }
                d
            })
            .collect();
        self.baselines = current;
        self.first_wait = waiting;
        Plan {
            pressure: self.pressure,
            reason: self.reason,
            reserve_mib: reserve,
            forecast: fc,
            workers: workers.len(),
            promoted: slots.min(workers.len()),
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
            alerts: vec![],
            ports: vec![],
            control: Some(ExternalIdentity {
                birth: id.to_string(),
                limit: None,
                resident_cap_mib: None,
            }),
        }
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
