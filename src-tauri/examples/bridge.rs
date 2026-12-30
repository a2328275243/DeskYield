//! Test-only stdio transport. No host port. Invoke only with trusted local test inputs.
//! The packaged webview has its own typed IPC and does not ship this binary.
use deskyield::{engine::Engine, model::Request, platform, storage::Store};
use serde_json::json;
use std::{
    io::{self, BufRead, Write},
    sync::mpsc,
    thread,
    time::Duration,
};

fn main() {
    if platform::child_mode() {
        return;
    }
    let mut engine = Engine::new(Store::memory().unwrap(), false).unwrap();
    if let Some(path) = std::env::var_os("DY_TEST_SESSION") {
        let result = engine
            .import_receipts(std::path::Path::new(&path))
            .expect("verified test session");
        assert!(result["count"].as_u64().unwrap_or_default() > 0);
    }
    let (tx, rx) = mpsc::channel::<String>();
    thread::spawn(move || {
        for line in io::stdin().lock().lines().map_while(Result::ok) {
            if tx.send(line).is_err() {
                break;
            }
        }
    });
    loop {
        engine.tick();
        match rx.recv_timeout(Duration::from_millis(100)) {
            Ok(line) => {
                if std::env::var_os("DY_TEST_SESSION").is_some()
                    && let Ok(envelope) = serde_json::from_str::<serde_json::Value>(&line)
                    && envelope["type"] == "fixturePreview"
                {
                    let home = std::env::var_os("CODEX_HOME")
                        .map(std::path::PathBuf::from)
                        .unwrap();
                    let fixture = std::env::var_os("DY_TEST_SESSION")
                        .map(std::path::PathBuf::from)
                        .unwrap();
                    assert!(fixture.starts_with(&home));
                    let n = envelope["jobs"].as_u64().unwrap_or(0) as u8;
                    let result =
                        deskyield::build_budget::preview(deskyield::build_budget::Client::Codex, n);
                    let output = match result {
                        Ok(v) => json!({"ok":v}),
                        Err(e) => json!({"error":e}),
                    };
                    println!("{output}");
                    continue;
                }
                let result = serde_json::from_str::<Request>(&line)
                    .map_err(|e| e.to_string())
                    .and_then(|request| match request {
                        Request::External { .. }
                        | Request::EndSelected { .. }
                        | Request::Capture { .. }
                        | Request::Guardian { .. } => Err("unsafe test operation".into()),
                        _ => engine.handle(request),
                    });
                let response = match result {
                    Ok(v) => json!({"ok":v}),
                    Err(e) => json!({"error":e}),
                };
                println!("{response}");
                let _ = io::stdout().flush();
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(_) => break,
        }
    }
    engine.release_external();
    engine.audit.finish();
}
