//! Non-elevated, monitor-only wall-clock probe and accelerated history replay.
//! No application settings, conversation data, or process names are logged.
use deskyield::{
    engine::Engine,
    model::{Reading, Request, now_ms},
    storage::Store,
};
use serde_json::json;
use std::{
    env, thread,
    time::{Duration, Instant},
};

fn replay(hours: u64) {
    let d = tempfile::Builder::new()
        .prefix("dy-retention-")
        .tempdir()
        .unwrap();
    let mut db = Store::open(d.path()).unwrap();
    let start = Instant::now();
    let origin = now_ms() - hours * 3600 * 1000;
    let mut total = 0;
    for minute in 0..hours * 60 {
        let samples: Vec<_> = (1..=30)
            .map(|n| Reading {
                at: origin + (minute * 30 + n) * 2000,
                available_mib: 8192 - (minute + n) % 1024,
                total_mib: 16384,
                used_mib: 8192 + (minute + n) % 1024,
                agent_mib: 256 + minute % 768,
                agent_cpu: 3.1,
                cpu: 12.5,
                ..Default::default()
            })
            .collect();
        db.record_batch(&samples).unwrap();
        total += samples.len();
    }
    let retained = db.readings(86400).unwrap();
    assert!(!retained.is_empty() && retained.len() <= 43201);
    assert!(
        retained
            .iter()
            .zip(retained.iter().skip(1))
            .all(|(a, b)| b.at - a.at == 2000)
    );
    let end = retained.back().unwrap().at;
    assert!(end - retained.front().unwrap().at <= 86_400_000);
    drop(db);
    let reopened = Store::open(d.path()).unwrap();
    assert_eq!(reopened.readings(86400).unwrap().back().unwrap().at, end);
    println!(
        "{}",
        json!({"mode":"replay","simulatedHours":hours,"written":total,"last24h":retained.len(),
        "elapsedMs":start.elapsed().as_millis(),"dbBytes":std::fs::metadata(d.path().join("desk.db")).unwrap().len()})
    );
}
#[cfg(windows)]
fn handles() -> u32 {
    use windows_sys::Win32::System::Threading::*;
    let mut n = 0;
    // SAFETY: a scalar counter on this test process only.
    assert_ne!(
        unsafe { GetProcessHandleCount(GetCurrentProcess(), &mut n) },
        0
    );
    n
}
#[cfg(not(windows))]
fn handles() -> u32 {
    0
}

fn monitor(seconds: u64, mixed: bool) {
    let d = tempfile::Builder::new()
        .prefix("dy-endurance-")
        .tempdir()
        .unwrap();
    let mut e = Engine::new(Store::open(d.path()).unwrap(), false).unwrap();
    e.background(true);
    let start = Instant::now();
    let timeout = Duration::from_secs(seconds);
    let mut next = Duration::ZERO;
    let mut samples = 0usize;
    let mut previous = 0u64;
    let mut worst = 0u64;
    let mut transitions = 0;
    let mut foreground_samples = 0;
    let mut repeats = 0;
    let mut previous_epoch = None;
    loop {
        // Periodically sample as a visible controller without starting any
        // actual desktop view or affecting the user's existing instance.
        let background = !mixed || (start.elapsed().as_secs() % 900) >= 30;
        if background != e.background {
            e.background(background);
            transitions += 1;
        }
        e.tick();
        let now = start.elapsed();
        let at = e.monitor.reading.at;
        if at > 0 && at != previous {
            samples += 1;
            if !background {
                foreground_samples += 1
            }
            if mixed {
                if let Some(epoch) = previous_epoch {
                    let delta = e
                        .handle(Request::Poll {
                            after: previous,
                            epoch,
                        })
                        .unwrap();
                    previous_epoch = delta["historyEpoch"].as_u64();
                    assert!(
                        delta["history"]
                            .as_array()
                            .unwrap()
                            .last()
                            .is_some_and(|x| x["at"] == at)
                    );
                    if delta["historyAnchor"].is_null() {
                        repeats += 1;
                    }
                } else {
                    let initial = e.handle(Request::Snapshot).unwrap();
                    previous_epoch = initial["historyEpoch"].as_u64();
                }
            }
            if previous > 0 {
                worst = worst.max(at.saturating_sub(previous));
            }
            previous = at;
        }
        if (e.monitor.ready && now >= next) || now >= timeout {
            let state = e.handle(Request::Snapshot).unwrap();
            let count = state["history"].as_array().unwrap().len();
            assert!(
                count <= 452 && !e.settings.guardian && state["audit"]["live"]["status"] == "off"
            );
            let bytes = ["desk.db", "desk.db-shm", "desk.db-wal"]
                .iter()
                .filter_map(|f| std::fs::metadata(d.path().join(f)).ok())
                .map(|m| m.len())
                .sum::<u64>();
            println!(
                "{}",
                json!({"mode":if mixed{"mixed"}else{"wall"},"at":now_ms(),"elapsed":now.as_secs(),"samples":samples,
                "transitions":transitions,"foregroundSamples":foreground_samples,"fullRefreshes":repeats,
                "privateMiB":state["overhead"]["current"]["privateMib"],"cpu":state["overhead"]["current"]["cpu"],
                "handles":handles(),"history":count,"dbBytes":bytes,"longestGapMs":worst,
                "storageWarning":!state["warning"].is_null(),"done":now>=timeout})
            );
            next = now + Duration::from_secs(60);
        }
        if now >= timeout {
            break;
        }
        thread::sleep(e.next_wake().min(timeout.saturating_sub(now)));
    }
    e.prepare_exit().unwrap();
    e.audit.shutdown().unwrap();
    drop(e);
    let db = Store::open(d.path()).unwrap();
    let entries = db.readings(86400).unwrap();
    assert!(entries.back().is_some_and(|r| r.at == previous));
    println!(
        "{}",
        json!({"mode":"reopen","lastSampleFound":true,"retained":entries.len()})
    );
}
fn main() {
    let args: Vec<_> = env::args().collect();
    let n = args.get(2).and_then(|v| v.parse::<u64>().ok()).unwrap_or(0);
    match args.get(1).map(String::as_str) {
        Some("--replay-hours") if (1..=168).contains(&n) => replay(n),
        Some("--wall-seconds") if (2..=259200).contains(&n) => monitor(n, false),
        Some("--mixed-seconds") if (2..=259200).contains(&n) => monitor(n, true),
        _ => eprintln!("endurance --wall-seconds 86400 | --mixed-seconds 3600 | --replay-hours 48"),
    }
}
