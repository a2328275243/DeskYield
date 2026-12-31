//! Opt-in, offline version-query checks for explicitly supplied test packages.
//! The product never launches clients. This test uses a disposable profile and
//! observes real Windows processes before resuming their version query.
#[cfg(windows)]
#[test]
#[ignore = "requires the isolated packages described in docs/verification.md"]
fn installed_client_entries() {
    use std::{
        ffi::OsString,
        os::windows::{
            io::AsRawHandle,
            process::{ChildExt, CommandExt},
        },
        path::PathBuf,
        process::{Command, Stdio},
        time::{Duration, Instant},
    };
    use windows_sys::Win32::System::Threading::{CREATE_NO_WINDOW, CREATE_SUSPENDED, ResumeThread};
    let base = PathBuf::from(
        std::env::var_os("DY_PROBE_PACKAGES").expect("supply a disposable package root"),
    );
    assert!(base.is_absolute());
    let resolved_base = base.canonicalize().unwrap();
    let node = std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
        .map(|p| p.join("node.exe"))
        .find(|f| f.is_file())
        .unwrap();
    let mut passed = 0;
    let cases = [
        ("TRAE CLI", "TraeCLI/bin/traex.exe"),
        (
            "Qwen Code",
            "node_modules/@qwen-code/qwen-code/cli-entry.js",
        ),
        (
            "CodeBuddy",
            "node_modules/@tencent-ai/codebuddy-code/bin/codebuddy",
        ),
        (
            "Qoder CLI",
            "node_modules/@qoder-ai/qodercli/bundle/qodercli.js",
        ),
        (
            "iFlow CLI",
            "node_modules/@iflow-ai/iflow-cli/bundle/entry.js",
        ),
        (
            "Kimi Code",
            "kimi/node_modules/@moonshot-ai/kimi-code/dist/main.mjs",
        ),
        (
            "Gemini CLI",
            "node_modules/@google/gemini-cli/bundle/gemini.js",
        ),
        (
            "Claude Code",
            "node_modules/@anthropic-ai/claude-code-win32-x64/claude.exe",
        ),
    ];
    for (expected, file) in cases {
        let script = base.join(file.replace('/', "\\"));
        let resolved = script.canonicalize().unwrap();
        assert!(resolved.is_file() && resolved.starts_with(&resolved_base));
        let tmp = tempfile::tempdir_in(&base).unwrap();
        let home = tmp.path();
        let exe = file.ends_with(".exe");
        let mut cmd = if exe {
            Command::new(&script)
        } else {
            let mut c = Command::new(&node);
            c.arg(&script);
            c
        };
        let win = PathBuf::from(std::env::var_os("SystemRoot").unwrap());
        let path = std::env::join_paths([
            node.parent().unwrap().to_path_buf(),
            win.join("System32"),
            win.clone(),
        ])
        .unwrap();
        let out = std::fs::File::create(home.join("stdout.txt")).unwrap();
        let err = std::fs::File::create(home.join("stderr.txt")).unwrap();
        cmd.arg("--version")
            .env_clear()
            .env("PATH", path)
            .env("SystemRoot", &win)
            .env("WINDIR", &win)
            .env("ComSpec", win.join("System32/cmd.exe"))
            .env("CI", "true")
            .env("TERM", "dumb")
            .env("NO_COLOR", "1")
            .env("NO_UPDATE_NOTIFIER", "1")
            .env("DISABLE_AUTOUPDATER", "1")
            .env("DISABLE_TELEMETRY", "1")
            .env("QWEN_TELEMETRY_ENABLED", "false")
            .env("DO_NOT_TRACK", "1")
            .env("HTTP_PROXY", "http://127.0.0.1:9")
            .env("HTTPS_PROXY", "http://127.0.0.1:9");
        for key in [
            "HOME",
            "USERPROFILE",
            "APPDATA",
            "LOCALAPPDATA",
            "TEMP",
            "TMP",
            "XDG_CONFIG_HOME",
            "XDG_CACHE_HOME",
            "CLAUDE_CONFIG_DIR",
            "QWEN_HOME",
            "KIMI_HOME",
            "KIMI_CODE_HOME",
            "IFLOW_HOME",
            "QODER_HOME",
            "TRAECLI_HOME",
            "TRAECLI_STATE_DIR",
            "KIMI_SHARE_DIR",
            "CODEBUDDY_CONFIG_DIR",
        ] {
            cmd.env(key, home);
        }
        let mut child = cmd
            .current_dir(home)
            .creation_flags(CREATE_NO_WINDOW | CREATE_SUSPENDED)
            .stdin(Stdio::null())
            .stdout(out)
            .stderr(err)
            .spawn()
            .unwrap();
        let pid = sysinfo::Pid::from_u32(child.id());
        let mut sys = sysinfo::System::new().unwrap();
        sys.refresh_processes_specifics(
            sysinfo::ProcessesToUpdate::Some(&[pid]),
            false,
            sysinfo::ProcessRefreshKind::nothing().with_cmd(sysinfo::UpdateKind::Always),
        );
        let observed = sys.process(pid).and_then(|p| {
            let name = deskyield::model::normalized_exe(&p.name().to_string_lossy());
            let display = deskyield::providers::builtin(&name, p.cmd(), false);
            if !exe && deskyield::providers::installed_script(&name, p.cmd()) != Some(expected) {
                return None;
            }
            display
        });
        let raw = unsafe { ResumeThread(child.main_thread_handle().as_raw_handle().cast()) };
        assert_ne!(raw, u32::MAX);
        let start = Instant::now();
        let status = loop {
            if let Some(s) = child.try_wait().unwrap() {
                break s;
            }
            if start.elapsed() > Duration::from_secs(35) {
                child.kill().unwrap();
                break child.wait().unwrap();
            }
            std::thread::sleep(Duration::from_millis(50))
        };
        let output = std::fs::read_to_string(home.join("stdout.txt")).unwrap_or_default();
        let stderr = std::fs::read_to_string(home.join("stderr.txt")).unwrap_or_default();
        let clean = output
            .lines()
            .chain(stderr.lines())
            .find(|s| {
                s.split_whitespace().any(|v| {
                    v.trim_start_matches('v')
                        .split('.')
                        .take(3)
                        .filter(|part| part.starts_with(|c: char| c.is_ascii_digit()))
                        .count()
                        == 3
                }) && !s.contains(['\\', '/'])
            })
            .unwrap_or("no-version")
            .chars()
            .take(72)
            .collect::<String>();
        println!(
            "Client check {expected}: match={} exit={:?} version={clean}",
            observed == Some(expected),
            status.code()
        );
        if observed == Some(expected) && status.success() && clean != "no-version" {
            passed += 1;
        }
        assert_eq!(
            deskyield::providers::builtin(
                "node",
                &[
                    OsString::from("node"),
                    OsString::from("-e"),
                    script.into_os_string()
                ],
                false
            ),
            None
        );
    }
    assert_eq!(passed, cases.len());
}
