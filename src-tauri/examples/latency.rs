//! Non-privileged, synthetic stress test. Uses a fresh CODEX_HOME and a live
//! resource controller. Nothing in the user's actual sessions is read or changed.
use deskyield::{engine::Engine, model::Request, platform, storage::Store};
use serde_json::json;
use std::{
    env, fs,
    io::Write,
    process::Command,
    thread,
    time::{Duration, Instant},
};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

fn main() {
    if platform::child_mode() {
        return;
    }
    if !env::args_os().any(|a| a == "--fixture-child") {
        let root = tempfile::Builder::new()
            .prefix("dy-worker-latency-")
            .tempdir()
            .unwrap();
        let status = Command::new(env::current_exe().unwrap())
            .arg("--fixture-child")
            .current_dir(root.path())
            .env("CODEX_HOME", root.path().join("codex"))
            .status()
            .unwrap();
        assert!(status.success());
        return;
    }
    let dir = env::current_dir().unwrap();
    assert!(
        dir.file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with("dy-worker-latency-")
    );
    let project = dir.join("project-A");
    let target = dir.join("global-tools");
    let logs = dir.join("codex/sessions");
    for path in [&project, &target, &logs] {
        fs::create_dir_all(path).unwrap()
    }
    let id = "11111111-1111-7111-8111-111111111111";
    let path = logs.join(format!("rollout-{id}.jsonl"));
    let mut file = fs::File::create_new(&path).unwrap();
    writeln!(
        &mut file,
        "{}",
        json!({"type":"session_meta","payload":{"id":id,"cwd":project}})
    )
    .unwrap();
    let now = OffsetDateTime::now_utc().format(&Rfc3339).unwrap();
    let mut changes = serde_json::Map::new();
    for n in 0..1200 {
        let f = target.join(format!("tool-{n}.txt"));
        fs::write(&f, b"small fixture").unwrap();
        changes.insert(
            f.to_str().unwrap().to_string(),
            json!({"type":"add","content":"small fixture"}),
        );
    }
    writeln!(
        &mut file,
        "{}",
        json!({"timestamp":now,"type":"event_msg","payload":{"type":"patch_apply_end",
        "success":true,"changes":changes}})
    )
    .unwrap();
    drop(file);
    let mut engine = Engine::new(Store::open(&dir.join("data")).unwrap(), false).unwrap();
    engine.settings.reserve_mib = 64;
    let service = engine.audit.clone();
    let t = Instant::now();
    let importer = thread::spawn(move || service.import(path).unwrap());
    thread::sleep(Duration::from_millis(20));
    let overlapped = !importer.is_finished();
    let before = Instant::now();
    engine.handle(Request::ReleaseAll).unwrap();
    let stop_ms = before.elapsed().as_secs_f64() * 1000.;
    let began = Instant::now();
    let _ = engine
        .audit
        .handle(Request::Recovery { before: None })
        .unwrap();
    let review_ms = began.elapsed().as_secs_f64() * 1000.;
    let concurrent_review = !importer.is_finished();
    let mut timings = vec![];
    while !importer.is_finished() && timings.len() < 2000 {
        let t = Instant::now();
        engine.tick();
        let _ = engine.handle(Request::Snapshot).unwrap();
        timings.push(t.elapsed().as_secs_f64() * 1000.);
        thread::sleep(Duration::from_millis(8));
    }
    let result = importer.join().unwrap();
    timings.sort_by(f64::total_cmp);
    let p95 = timings.get((timings.len() * 95) / 100).copied();
    println!(
        "{}",
        json!({"imported":result["count"],"loadMs":t.elapsed().as_millis(),"overlapped":overlapped,
        "releaseMs":stop_ms,"reviewMs":review_ms,"reviewOverlapped":concurrent_review,
        "samples":timings.len(),"snapshotP95Ms":p95,"guard":engine.settings.guardian})
    );
    assert_eq!(result["count"], 1200);
    assert!(!engine.settings.guardian);
    engine.audit.finish();
}
