//! A repeatable, cancellable A/B comparison with no downloaded code or fabricated telemetry.
//! The host jitter probe is outside the capped job. It measures timer wake-up delay, not FPS.
use crate::{
    model::{DyResult, now_ms},
    platform::Job,
};
use serde::{Deserialize, Serialize};
use std::{
    env,
    io::Read,
    process::{Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

const WINDOW_MS: u64 = 4000;
const TIMEOUT_MS: u64 = 30_000;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResultRow {
    #[serde(default)]
    pub started_at: u64,
    #[serde(default)]
    pub ended_at: u64,
    pub cpu: f64,
    pub workers: usize,
    pub ops_per_sec: f64,
    pub elapsed_ms: u64,
    pub jitter_ms: f64,
    pub peak_mib: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Comparison {
    pub at: u64,
    pub cpu_limit: u8,
    pub baseline: ResultRow,
    pub scheduled: ResultRow,
    pub backend: String,
}

#[derive(Default)]
pub struct Benchmark {
    pub last: Option<Comparison>,
    pub error: Option<String>,
    pub limit: u8,
    pub first: Option<ResultRow>,
    phase: Option<Phase>,
}

struct Phase {
    job: Job,
    started: Instant,
    wake: Arc<AtomicBool>,
    timer: Option<thread::JoinHandle<f64>>,
}

impl Drop for Phase {
    fn drop(&mut self) {
        self.wake.store(false, Ordering::Release);
        if let Some(handle) = self.timer.take() {
            let _ = handle.join();
        }
    }
}

fn jitter(wake: Arc<AtomicBool>) -> f64 {
    let mut lags = Vec::new();
    let delay = Duration::from_millis(12);
    while wake.load(Ordering::Acquire) {
        let t = Instant::now();
        thread::sleep(delay);
        lags.push(t.elapsed().saturating_sub(delay).as_micros());
    }
    lags.sort_unstable();
    if lags.is_empty() {
        return 0.0;
    }
    lags[(lags.len() * 95).div_ceil(100) - 1] as f64 / 1000.0
}

fn spawn(rate: u32) -> DyResult<Phase> {
    let mut command = Command::new(env::current_exe().map_err(|e| e.to_string())?);
    command
        .arg("--dy-probe")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let job = Job::spawn(command, rate, 256, false).map_err(|e| format!("launch|{e}"))?;
    let wake = Arc::new(AtomicBool::new(true));
    let w = wake.clone();
    let timer = thread::Builder::new()
        .name("dy-jitter".into())
        .spawn(move || jitter(w))
        .map_err(|e| format!("launch|{e}"))?;
    Ok(Phase {
        job,
        wake,
        timer: Some(timer),
        started: Instant::now(),
    })
}

impl Benchmark {
    pub fn active(&self) -> bool {
        self.phase.is_some()
    }
    pub fn elapsed(&self) -> u64 {
        self.phase
            .as_ref()
            .map_or(0, |p| p.started.elapsed().as_millis() as u64)
    }
    pub fn start(&mut self, limit: u8) -> DyResult<()> {
        if !(1..=99).contains(&limit) {
            return Err("invalidBudget".into());
        }
        if self.active() {
            return Err("busy".into());
        }
        self.error = None;
        self.first = None;
        self.limit = limit;
        self.phase = Some(spawn(10_000)?);
        Ok(())
    }
    pub fn cancel(&mut self) {
        if let Some(mut p) = self.phase.take() {
            let _ = p.job.stop();
        }
        self.first = None;
    }
    pub fn tick(&mut self) -> bool {
        match self.next() {
            Ok(saved) => saved,
            Err(e) => {
                self.cancel();
                self.error = Some(e);
                false
            }
        }
    }
    fn next(&mut self) -> DyResult<bool> {
        let Some(p) = &mut self.phase else {
            return Ok(false);
        };
        if p.started.elapsed().as_millis() > TIMEOUT_MS as u128 {
            return Err("timeout".into());
        }
        let Some(status) = p.job.try_wait().map_err(|e| format!("launch|{e}"))? else {
            return Ok(false);
        };
        if !status.success() {
            return Err("probeFailure".into());
        }
        let mut text = String::new();
        p.job
            .child()
            .stdout
            .take()
            .ok_or("probeFailure")?
            .take(4096)
            .read_to_string(&mut text)
            .map_err(|_| "probeFailure")?;
        let mut row: ResultRow = serde_json::from_str(text.trim()).map_err(|_| "probeFailure")?;
        let backend = p.job.backend().to_string();
        row.peak_mib = p.job.peak_mib();
        p.wake.store(false, Ordering::Release);
        row.jitter_ms = p
            .timer
            .take()
            .ok_or("probeFailure")?
            .join()
            .map_err(|_| "probeFailure")?;
        self.phase = None;
        if let Some(baseline) = self.first.take() {
            self.last = Some(Comparison {
                at: now_ms(),
                cpu_limit: self.limit,
                baseline,
                scheduled: row,
                backend,
            });
            Ok(true)
        } else {
            self.first = Some(row);
            self.phase = Some(spawn(u32::from(self.limit) * 100)?);
            Ok(false)
        }
    }
}

#[cfg(windows)]
fn cpu_time() -> f64 {
    use windows_sys::Win32::{
        Foundation::FILETIME,
        System::Threading::{GetCurrentProcess, GetProcessTimes},
    };
    let (mut created, mut end, mut k, mut u) = (
        FILETIME::default(),
        FILETIME::default(),
        FILETIME::default(),
        FILETIME::default(),
    );
    // SAFETY: pseudo-handle of the calling process, valid output buffers.
    let ok =
        unsafe { GetProcessTimes(GetCurrentProcess(), &mut created, &mut end, &mut k, &mut u) };
    if ok == 0 {
        return 0.0;
    }
    let ticks =
        |t: FILETIME| ((u64::from(t.dwHighDateTime) << 32) + u64::from(t.dwLowDateTime)) as f64;
    (ticks(k) + ticks(u)) / 10_000_000.0
}
#[cfg(unix)]
fn cpu_time() -> f64 {
    // SAFETY: getrusage initializes the stack-allocated rusage.
    unsafe {
        let mut r: libc::rusage = std::mem::zeroed();
        if libc::getrusage(libc::RUSAGE_SELF, &mut r) != 0 {
            return 0.0;
        }
        (r.ru_utime.tv_sec + r.ru_stime.tv_sec) as f64
            + (r.ru_utime.tv_usec + r.ru_stime.tv_usec) as f64 / 1_000_000.0
    }
}

pub fn run_probe() {
    let cores = thread::available_parallelism()
        .map(|x| x.get())
        .unwrap_or(1);
    let workers = cores.clamp(1, 4);
    let start_cpu = cpu_time();
    let started_at = now_ms();
    let start = Instant::now();
    let deadline = start + Duration::from_millis(WINDOW_MS);
    let count = thread::scope(|s| {
        let threads: Vec<_> = (0..workers)
            .map(|index| {
                s.spawn(move || {
                    let mut x = 0.315 + (index as f64 / 10.);
                    let mut count = 0u64;
                    while Instant::now() < deadline {
                        for _ in 0..32_768 {
                            x = 3.875 * x * (1.0 - x)
                        }
                        std::hint::black_box(x);
                        count += 32_768;
                    }
                    count
                })
            })
            .collect();
        threads
            .into_iter()
            .map(|h| h.join().unwrap_or(0))
            .sum::<u64>()
    });
    let elapsed = start.elapsed();
    let cpu =
        ((cpu_time() - start_cpu) * 100.0 / elapsed.as_secs_f64() / cores as f64).clamp(0., 100.);
    let metrics = ResultRow {
        started_at,
        ended_at: now_ms(),
        workers,
        cpu,
        ops_per_sec: count as f64 / elapsed.as_secs_f64(),
        elapsed_ms: elapsed.as_millis() as u64,
        peak_mib: 0,
        jitter_ms: 0.0,
    };
    println!("{}", serde_json::to_string(&metrics).unwrap());
}
