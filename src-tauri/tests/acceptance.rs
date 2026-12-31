//! Run only self-contained fixtures. No real user session is suspended or killed.
use deskyield::{
    engine::Engine,
    model::{Mode, Request},
    storage::Store,
};
use std::{
    thread,
    time::{Duration, Instant},
};

fn sample(e: &mut Engine) {
    let start = Instant::now();
    while !e.monitor.ready && start.elapsed() < Duration::from_secs(15) {
        thread::sleep(Duration::from_millis(100));
        e.tick()
    }
    assert!(e.monitor.ready);
}

#[test]
fn tray_history_and_no_launcher() {
    let d = tempfile::tempdir().unwrap();
    {
        let mut e = Engine::new(Store::open(d.path()).unwrap(), false).unwrap();
        sample(&mut e);
        let snapshot = e.handle(Request::Snapshot).unwrap();
        assert!(snapshot.get("tasks").is_none());
        assert!(snapshot["plan"]["workers"].is_number());
        assert!(snapshot["reading"]["totalMib"].as_u64().unwrap() > 0);
        assert!(e.monitor.rows.iter().all(|p| p.pid != std::process::id()));
        e.background(true);
        assert!(e.next_wake() >= Duration::from_secs(1));
        e.handle(Request::Mode { mode: Mode::Game }).unwrap();
        e.flush().unwrap();
        e.audit.finish();
    }
    let mut reopened = Engine::new(Store::open(d.path()).unwrap(), false).unwrap();
    let v = reopened.handle(Request::Snapshot).unwrap();
    assert_eq!(v["effective"], "game");
    assert!(!v["history"].as_array().unwrap().is_empty());
    assert_eq!(v["settings"]["guardian"], false);
    assert!(
        reopened
            .handle(Request::EndSelected { targets: vec![] })
            .is_err()
    );
    reopened.audit.finish();
}

#[test]
fn no_fake_identity_or_crash_on_unknown_controls() {
    let mut e = Engine::new(Store::memory().unwrap(), false).unwrap();
    assert!(
        e.handle(Request::External {
            pid: std::process::id(),
            birth: "0".into(),
            operation: deskyield::model::ExternalAction::Stop
        })
        .is_err()
    );
    let mut s = e.settings.clone();
    s.guardian = true;
    e.handle(Request::Settings {
        settings: Box::new(s),
    })
    .unwrap();
    assert!(
        !e.settings.guardian,
        "only the dedicated confirmation can enable guard"
    );
    assert!(serde_json::from_str::<Request>(r#"{"type":"external","pid":0,"birth":"0","operation":{"action":"run","program":"any"}}"#).is_err());
    e.handle(Request::ReleaseAll).unwrap();
    e.audit.finish();
}

#[cfg(unix)]
#[test]
#[ignore = "child of unix_probe_is_isolated"]
fn unix_probe_child() {
    assert_eq!(std::env::var("DY_TEST_UNIX_PROBE").as_deref(), Ok("1"));
    thread::sleep(Duration::from_secs(30));
}

#[cfg(unix)]
#[test]
fn unix_probe_is_isolated() {
    use deskyield::platform::Job;
    use std::{
        env,
        process::{Command, Stdio},
    };
    let mut child = Command::new(env::current_exe().unwrap());
    child
        .args(["--ignored", "--exact", "unix_probe_child"])
        .env("DY_TEST_UNIX_PROBE", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::null());
    let mut job = Job::spawn(child, 4_000, 128, false).unwrap();
    let pid = job.id();
    assert_ne!(pid, std::process::id());
    assert!(job.members().contains(&pid));
    assert!(!job.members().contains(&std::process::id()));
    assert!(job.try_wait().unwrap().is_none());
    job.limit(2_000).unwrap();
    #[cfg(target_os = "linux")]
    let dir = env::var_os("DESKYIELD_CGROUP_ROOT").map(|root| {
        use std::fs;
        assert_eq!(job.backend(), "cgroup");
        let record = fs::read_to_string(format!("/proc/{pid}/cgroup")).unwrap();
        let relative = record
            .lines()
            .find_map(|line| line.strip_prefix("0::/"))
            .unwrap();
        let path = std::path::Path::new("/sys/fs/cgroup").join(relative);
        assert_eq!(path.parent().unwrap(), fs::canonicalize(root).unwrap());
        let read = |name: &str| {
            fs::read_to_string(path.join(name))
                .unwrap()
                .trim()
                .to_string()
        };
        assert_eq!(read("memory.max"), (128 * 1024 * 1024).to_string());
        assert_eq!(read("pids.max"), "512");
        let cores = thread::available_parallelism().unwrap().get();
        assert_eq!(read("cpu.max"), format!("{} 100000", cores * 20_000));
        path
    });
    #[cfg(target_os = "linux")]
    if dir.is_none() {
        assert_eq!(job.backend(), "processGroup");
    }
    job.limit(10_000).unwrap();
    job.stop().unwrap();
    assert!(job.try_wait().unwrap().is_some());
    drop(job);
    #[cfg(target_os = "linux")]
    if let Some(dir) = dir {
        assert!(!dir.exists());
    }
}

#[cfg(windows)]
#[test]
#[ignore = "manual smoke test for an installed DeepSeek Harness, version query only"]
fn installed_dsh_entry_is_detected() {
    use std::os::windows::io::AsRawHandle;
    use std::os::windows::process::{ChildExt, CommandExt};
    use std::{
        path::PathBuf,
        process::{Command, Stdio},
    };
    use windows_sys::Win32::System::Threading::{CREATE_NO_WINDOW, CREATE_SUSPENDED, ResumeThread};
    let script = std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
        .map(|p| p.join("node_modules/@deepseek-ai/dsh/lib/bin.js"))
        .find(|p| p.is_file())
        .unwrap();
    let node = std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
        .map(|p| p.join("node.exe"))
        .find(|p| p.is_file())
        .unwrap();
    let tmp = tempfile::tempdir().unwrap();
    // This disposable version query starts paused so a fast CLI cannot exit before the snapshot.
    let child = Command::new(&node)
        .arg(&script)
        .arg("--version")
        .env("DSH_HOME", tmp.path())
        .current_dir(tmp.path())
        .creation_flags(CREATE_NO_WINDOW | CREATE_SUSPENDED)
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut sys = sysinfo::System::new().unwrap();
    let pid = sysinfo::Pid::from_u32(child.id());
    sys.refresh_processes_specifics(
        sysinfo::ProcessesToUpdate::Some(&[pid]),
        false,
        sysinfo::ProcessRefreshKind::nothing().with_cmd(sysinfo::UpdateKind::Always),
    );
    let observed = sys
        .process(pid)
        .and_then(|v| deskyield::providers::script_identity("node", v.cmd()));
    let resume = unsafe { ResumeThread(child.main_thread_handle().as_raw_handle().cast()) };
    let version = child.wait_with_output().unwrap();
    assert_ne!(resume, u32::MAX);
    assert!(version.status.success());
    println!(
        "DeepSeek Harness CLI {}: live interpreter entry identified = {}",
        String::from_utf8_lossy(&version.stdout).trim(),
        observed.is_some()
    );
    assert_eq!(observed, Some("DeepSeek Harness"));
    assert!(PathBuf::from(&script).is_absolute());
}
