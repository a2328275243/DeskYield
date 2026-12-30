//! Thin native shell. Webview commands call the same Engine as the acceptance tests.
use crate::{
    engine::Engine,
    model::{DyResult, Language, Request},
    storage::Store,
};
use serde_json::Value;
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
};
use tauri::{
    AppHandle, Manager, State, WindowEvent,
    menu::{Menu, MenuItem, PredefinedMenuItem},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
};
use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogKind};

type Shared = Arc<Mutex<Engine>>;
struct Wake(thread::Thread);
#[derive(Default)]
struct Dormant(AtomicBool);

#[cfg(windows)]
fn renderer_budget(app: &AppHandle, minimized: bool) {
    use webview2_com::Microsoft::Web::WebView2::Win32::{
        COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW, COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL,
        ICoreWebView2_19,
    };
    use windows_core::Interface;
    let Some(view) = app.get_webview_window("main") else {
        return;
    };
    // Closing to the tray destroys this renderer. A normal minimize keeps
    // unsaved forms intact and only asks this WebView to reduce residency.
    if minimized && !view.is_minimized().unwrap_or(false) {
        return;
    }
    let _ = view.with_webview(move |window| {
        // SAFETY: the platform callback owns a live WebView2 controller on
        // the UI thread. Older runtimes simply decline this optional interface.
        unsafe {
            let Ok(core) = window.controller().CoreWebView2() else {
                return;
            };
            let Ok(budget) = core.cast::<ICoreWebView2_19>() else {
                return;
            };
            let target = if minimized {
                COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW
            } else {
                COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL
            };
            let _ = budget.SetMemoryUsageTargetLevel(target);
        }
    });
}

fn background(app: &AppHandle, v: bool) {
    if let Some(state) = app.try_state::<Dormant>() {
        #[cfg(windows)]
        if state.0.load(Ordering::Acquire) != v {
            renderer_budget(app, v);
        }
        state.0.store(v, Ordering::Release);
        if let Some(shared) = app.try_state::<Shared>()
            && let Ok(mut engine) = shared.lock()
        {
            engine.background(v);
        }
        if let Some(worker) = app.try_state::<Wake>() {
            worker.0.unpark()
        }
    }
}

#[tauri::command]
async fn dispatch(app: AppHandle, state: State<'_, Shared>, request: Request) -> DyResult<Value> {
    if matches!(
        request,
        Request::Artifacts
            | Request::EarlierArtifacts { .. }
            | Request::Capture { .. }
            | Request::Decide { .. }
    ) {
        let worker = app.state::<crate::evidence::Service>().inner().clone();
        return tauri::async_runtime::spawn_blocking(move || worker.handle(request))
            .await
            .map_err(|_| "internal".to_string())?;
    }
    let shared = state.inner().clone();
    let needs_wake = !matches!(request, Request::Snapshot | Request::Artifacts);
    tauri::async_runtime::spawn_blocking(move || {
        let result = shared
            .lock()
            .map_err(|_| "internal".to_string())?
            .handle(request);
        if needs_wake && let Some(worker) = app.try_state::<Wake>() {
            worker.0.unpark()
        }
        result
    })
    .await
    .map_err(|_| "internal".to_string())?
}

#[tauri::command]
async fn preview_budget(
    client: crate::build_budget::Client,
    jobs: u8,
) -> DyResult<crate::build_budget::Preview> {
    tauri::async_runtime::spawn_blocking(move || crate::build_budget::preview(client, jobs))
        .await
        .map_err(|_| "internal".to_string())?
}

#[tauri::command]
async fn apply_budget(
    app: AppHandle,
    client: crate::build_budget::Client,
    jobs: u8,
    revision: String,
) -> DyResult<crate::build_budget::Preview> {
    tauri::async_runtime::spawn_blocking(move || {
        let p = crate::build_budget::preview(client, jobs)?;
        if p.revision != revision {
            return Err("configChanged".into());
        }
        if p.conflict {
            return Err("configConflict".into());
        }
        let remove = p.current == Some(jobs);
        let zh = app
            .state::<Shared>()
            .lock()
            .is_ok_and(|e| e.settings.language == Language::Zh);
        let action = match (zh, remove) {
            (true, true) => "移除 DeskYield 添加的并发配置".into(),
            (true, false) => format!("将构建并发数设为 {jobs}"),
            (false, true) => "Remove DeskYield's build profile".into(),
            (false, false) => format!("Limit supported build tools to {jobs} parallel jobs"),
        };
        let question = format!("{action}\n{}\n\n{}", p.path, p.snippet);
        let confirmed = app
            .dialog()
            .message(question)
            .title("DeskYield")
            .kind(MessageDialogKind::Info)
            .buttons(MessageDialogButtons::OkCancel)
            .blocking_show();
        if !confirmed {
            return Err("configCancelled".into());
        }
        crate::build_budget::apply(client, jobs, &revision)
    })
    .await
    .map_err(|_| "internal".to_string())?
}

#[tauri::command]
async fn save_history(app: AppHandle, state: State<'_, Shared>) -> DyResult<bool> {
    let shared = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let Some(path) = app
            .dialog()
            .file()
            .set_file_name("DeskYield-history.json")
            .add_filter("JSON", &["json"])
            .blocking_save_file()
        else {
            return Ok(false);
        };
        let path = path.into_path().map_err(|_| "jsonOnly")?;
        if !path
            .extension()
            .is_some_and(|s| s.eq_ignore_ascii_case("json"))
        {
            return Err("jsonOnly".to_string());
        }
        let export = shared.lock().map_err(|_| "internal")?.history_export()?;
        // Only snapshot setup holds the controller lock. Disk work is isolated.
        export.write_atomic(&path)?;
        Ok(true)
    })
    .await
    .map_err(|_| "internal".to_string())?
}

fn open_window(app: &AppHandle) -> tauri::Result<()> {
    if let Some(config) = app.config().app.windows.first() {
        let builder = tauri::WebviewWindowBuilder::from_config(app, config)?;
        let builder = if std::env::args_os().any(|a| a == "--no-focus") {
            builder.focused(false)
        } else {
            builder
        };
        builder.build()?;
        background(app, false)
    }
    Ok(())
}
fn show(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        background(app, false);
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
    } else {
        let app = app.clone();
        let _ = app.clone().run_on_main_thread(move || {
            if app.get_webview_window("main").is_none()
                && let Err(e) = open_window(&app)
            {
                app.dialog()
                    .message(e.to_string())
                    .title("DeskYield")
                    .show(|_| {});
            }
        });
    }
}

#[tauri::command]
async fn import_session(app: AppHandle) -> DyResult<Value> {
    let worker = app.state::<crate::evidence::Service>().inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let Some(path) = app
            .dialog()
            .file()
            .add_filter("Codex / Claude Code", &["jsonl"])
            .blocking_pick_file()
        else {
            return Ok(Value::Null);
        };
        let path = path.into_path().map_err(|_| "sessionLocation")?;
        worker.import(path)
    })
    .await
    .map_err(|_| "internal".to_string())?
}

#[tauri::command]
async fn reveal_folder(id: i64, app: AppHandle) -> DyResult<()> {
    let worker = app.state::<crate::evidence::Service>().inner().clone();
    let dir = tauri::async_runtime::spawn_blocking(move || worker.reveal(id))
        .await
        .map_err(|_| "internal")??;
    #[cfg(windows)]
    let program = std::path::PathBuf::from(std::env::var_os("SystemRoot").ok_or("internal")?)
        .join("explorer.exe");
    #[cfg(target_os = "macos")]
    let program = "/usr/bin/open";
    #[cfg(target_os = "linux")]
    let program = "/usr/bin/xdg-open";
    std::thread::spawn(move || {
        let _ = std::process::Command::new(program).arg(dir).status();
    });
    Ok(())
}

#[tauri::command]
fn installed_apps() -> DyResult<()> {
    #[cfg(windows)]
    {
        use std::ptr::{null, null_mut};
        use windows_sys::{
            Win32::UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL},
            core::w,
        };
        // Only the built-in Settings pane, never an UninstallString from the registry.
        let result = unsafe {
            ShellExecuteW(
                null_mut(),
                w!("open"),
                w!("ms-settings:appsfeatures"),
                null(),
                null(),
                SW_SHOWNORMAL,
            )
        };
        if result as isize > 32 {
            return Ok(());
        }
    }
    Err("unsupported".into())
}

fn finish(app: &AppHandle) {
    if let Some(shared) = app.try_state::<Shared>()
        && let Ok(mut e) = shared.lock()
    {
        let _ = e.handle(Request::CancelBenchmark);
        e.release_external();
        let _ = e.flush();
        e.audit.finish();
    }
    app.exit(0);
}

#[tauri::command]
fn quit_app(app: AppHandle) {
    let (busy, zh) = app
        .try_state::<Shared>()
        .and_then(|s| {
            s.lock()
                .ok()
                .map(|e| (e.is_busy(), e.settings.language == Language::Zh))
        })
        .unwrap_or((true, true));
    if !busy {
        finish(&app);
        return;
    }
    show(&app);
    let (msg, ok, cancel) = if zh {
        (
            "退出会结束内置性能测试、恢复限制，不会终止外部智能体。是否退出？",
            "停止并退出",
            "取消",
        )
    } else {
        (
            "Quit and stop the benchmark? DeskYield will release its limits and leave agents running.",
            "Stop and quit",
            "Cancel",
        )
    };
    let handle = app.clone();
    app.dialog()
        .message(msg)
        .title("DeskYield")
        .kind(MessageDialogKind::Warning)
        .buttons(MessageDialogButtons::OkCancelCustom(
            ok.to_owned(),
            cancel.to_owned(),
        ))
        .show(move |yes| {
            if yes {
                finish(&handle)
            }
        });
}

fn install_tray(app: &tauri::App) -> tauri::Result<()> {
    let open = MenuItem::with_id(app, "open", "打开 DeskYield · Open", true, None::<&str>)?;
    let pause = MenuItem::with_id(app, "pause", "关闭守护 · Guard off", true, None::<&str>)?;
    let resume = MenuItem::with_id(app, "resume", "开启守护 · Guard on", true, None::<&str>)?;
    let exit = MenuItem::with_id(app, "exit", "退出 · Quit", true, None::<&str>)?;
    let sep = PredefinedMenuItem::separator(app)?;
    let menu = Menu::with_items(app, &[&open, &pause, &resume, &sep, &exit])?;
    let icon = tauri::image::Image::from_bytes(include_bytes!("../icons/32x32.png"))?;
    TrayIconBuilder::with_id("desk")
        .menu(&menu)
        .icon(icon)
        .tooltip("DeskYield")
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id.as_ref() {
            "open" => show(app),
            "exit" => quit_app(app.clone()),
            "pause" | "resume" => {
                if let Some(s) = app.try_state::<Shared>()
                    && let Ok(mut e) = s.lock()
                {
                    let _ = e.handle(Request::Guardian {
                        enabled: event.id.as_ref() == "resume",
                    });
                }
            }
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if matches!(
                event,
                TrayIconEvent::Click {
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                    ..
                }
            ) {
                show(tray.app_handle())
            }
        })
        .build(app)?;
    Ok(())
}

pub fn run() {
    let result = tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _, _| show(app)))
        .plugin(tauri_plugin_dialog::init())
        .setup(|app| {
            let portable = std::env::args_os().any(|a| a == "--portable");
            let dir = if portable {
                std::env::current_exe()?
                    .parent()
                    .ok_or_else(|| std::io::Error::other("path"))?
                    .join("DeskYieldData")
            } else {
                app.path().app_local_data_dir()?
            };
            let tray = install_tray(app).is_ok();
            let db = Store::open(&dir).map_err(std::io::Error::other)?;
            let engine = Engine::new(db, tray).map_err(std::io::Error::other)?;
            let hidden = tray
                && !cfg!(target_os = "linux")
                && (engine.settings.start_in_tray || std::env::args_os().any(|a| a == "--tray"))
                && !std::env::args_os().any(|a| a == "--show");
            let state = Arc::new(Mutex::new(engine));
            app.manage(state.clone());
            app.manage(
                state
                    .lock()
                    .map_err(|_| std::io::Error::other("startup"))?
                    .audit
                    .clone(),
            );
            app.manage(Dormant(AtomicBool::new(hidden)));
            if let Ok(mut engine) = state.lock() {
                engine.background(hidden);
            }
            let weak = Arc::downgrade(&state);
            let thread = thread::Builder::new()
                .name("dy-scheduler".into())
                .spawn(move || {
                    loop {
                        let Some(shared) = weak.upgrade() else { break };
                        let Ok(mut engine) = shared.lock() else { break };
                        engine.tick();
                        let delay = engine.next_wake();
                        drop(engine);
                        drop(shared);
                        thread::park_timeout(delay);
                    }
                })?;
            app.manage(Wake(thread.thread().clone()));
            if !hidden {
                open_window(app.handle())?;
            }
            Ok(())
        })
        .on_window_event(|window, event| {
            if let WindowEvent::CloseRequested { api, .. } = event {
                api.prevent_close();
                let hide = window.try_state::<Shared>().is_some_and(|s| {
                    s.lock().is_ok_and(|e| {
                        e.monitor.platform.tray
                            && e.settings.minimize_to_tray
                            && !cfg!(target_os = "linux")
                    })
                });
                if hide {
                    // Release Chromium and the renderer. The native controller,
                    // history buffer and tray stay alive in the Rust process.
                    background(window.app_handle(), true);
                    if window.destroy().is_err() {
                        let _ = window.hide();
                    }
                } else {
                    quit_app(window.app_handle().clone());
                }
            } else if matches!(event, WindowEvent::Resized(_)) {
                let mini = window.is_minimized().unwrap_or(false);
                if window
                    .try_state::<Dormant>()
                    .is_some_and(|s| s.0.load(Ordering::Acquire) != mini)
                {
                    background(window.app_handle(), mini);
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            dispatch,
            save_history,
            preview_budget,
            apply_budget,
            quit_app,
            import_session,
            reveal_folder,
            installed_apps
        ])
        .build(tauri::generate_context!());
    match result {
        Ok(app) => app.run(|app, ev| {
            if let tauri::RunEvent::ExitRequested {
                api, code: None, ..
            } = ev
            {
                api.prevent_exit();
                if !app
                    .try_state::<Dormant>()
                    .is_some_and(|s| s.0.load(Ordering::Acquire))
                {
                    quit_app(app.clone());
                }
            }
        }),
        Err(e) => {
            eprintln!("DeskYield startup failed: {e}");
            std::process::exit(1);
        }
    }
}
