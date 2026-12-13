#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

use praxis_relay::{service::Relay, update};
use serde_json::Value;
use std::sync::Arc;
use tauri::Emitter;
use tauri::{
    menu::{Menu, MenuItem},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
    Manager,
};
mod platform;
use platform::show;

#[tauri::command]
async fn relay_update(
    window: tauri::WebviewWindow,
    relay: tauri::State<'_, Arc<Relay>>,
    version: Option<String>,
) -> Result<Value, String> {
    let report = |message: String| {
        let _ = window.emit("update-progress", message);
    };
    let result = update::fetch(version.as_deref(), &report)
        .await
        .map_err(|e| format!("{e:#}"))?;
    let message = match result {
        update::State::Info(s) => s,
        update::State::Available(v, s, portable) => {
            return Ok(serde_json::json!({"message":s,"version":v,"portable":portable}))
        }
        update::State::Ready(p) if p.native() => p.package(true).map_err(|e| format!("{e:#}"))?,
        update::State::Ready(p) => {
            report("Ожидаю завершения запросов…".into());
            let start = relay
                .drain_for_update()
                .await
                .map_err(|e| format!("{e:#}"))?;
            report("Устанавливаю обновление и перезапускаю окно…".into());
            if let Err(e) = p.handoff(start) {
                relay
                    .inner()
                    .cancel_update(start)
                    .await
                    .map_err(|err| format!("{e:#}. {err:#}"))?;
                return Err(format!("{e:#}"));
            }
            window.app_handle().exit(0);
            "Перезапуск…".into()
        }
    };
    Ok(serde_json::json!({"message":message}))
}

#[tauri::command]
async fn relay_command(
    window: tauri::WebviewWindow,
    relay: tauri::State<'_, Arc<Relay>>,
    op: String,
    slot: Option<String>,
    port: Option<u16>,
    settings: Option<Value>,
) -> Result<Value, String> {
    if op == "update_ready" {
        update::desktop_ready().map_err(|e| format!("{e:#}"))?;
        return Ok(Value::String(
            std::env::var("RELAY_UPDATE_RESULT").unwrap_or_default(),
        ));
    }
    if op == "configure" {
        return relay
            .configure(settings.unwrap_or(Value::Null))
            .await
            .map_err(|e| format!("{e:#}"));
    }
    let mut value = relay
        .inner()
        .command(&op, slot.as_deref(), port)
        .await
        .map_err(|e| format!("{e:#}"))?;
    if value.get("product").is_some() {
        value["window_visible"] = Value::Bool(window.is_visible().unwrap_or(false));
        value["tray_available"] = Value::Bool(platform::tray_available());
    }
    Ok(value)
}

#[tauri::command]
fn window_command(window: tauri::WebviewWindow, action: String) -> Result<bool, String> {
    let result = match action.as_str() {
        "drag" => window.start_dragging(),
        "minimize" | "close" => platform::hide(window.app_handle()),
        "maximize" => window.is_maximized().and_then(|maximized| {
            if maximized {
                window.unmaximize()
            } else {
                window.maximize()
            }
        }),
        "quit" => {
            window.app_handle().exit(0);
            Ok(())
        }
        _ => return Err("Unknown window action".into()),
    };
    result.map_err(|e| e.to_string())?;
    Ok(window.is_maximized().unwrap_or(false))
}

fn main() {
    let mut context = tauri::generate_context!();
    if std::env::args().nth(1).as_deref() == Some("--update-probe") {
        if std::env::args().nth(2).as_deref() != Some(env!("CARGO_PKG_VERSION")) {
            std::process::exit(1)
        }
        return;
    }
    let idle_api = std::env::args().any(|a| a == "--idle-api");
    let start_api = std::env::args().any(|argument| argument == "--start-api");
    let minimized = std::env::args().any(|argument| argument == "--minimized");
    let root = praxis_relay::auth_root().expect("Relay data directory unavailable");
    std::fs::create_dir_all(&root).expect("Relay data directory is not writable");
    let root = std::fs::canonicalize(root).expect("Relay data directory cannot be resolved");
    use std::hash::{Hash, Hasher};
    let mut identity = std::collections::hash_map::DefaultHasher::new();
    #[cfg(windows)]
    root.to_string_lossy().to_lowercase().hash(&mut identity);
    #[cfg(not(windows))]
    root.hash(&mut identity);
    let instance = format!(
        "{}.profile{:016x}",
        context.config().identifier,
        identity.finish()
    );
    #[cfg(not(target_os = "linux"))]
    {
        context.config_mut().identifier = instance.clone();
    }
    let application = tauri::Builder::default()
        .plugin(
            tauri_plugin_single_instance::Builder::new()
                .dbus_id(instance)
                .callback(|app, _, _| show(app))
                .build(),
        )
        .setup(move |app| {
            #[cfg(target_os = "macos")]
            app.set_menu(tauri::menu::Menu::default(app.handle())?)?;
            let relay = tauri::async_runtime::block_on(Relay::new())?;
            // Open the management window even before login or when the API port
            // is occupied. An actionable startup error remains visible in the UI.
            let preferences = tauri::async_runtime::block_on(relay.preferences());
            app.manage(relay.clone());
            if let Some(window) = app.get_webview_window("main") {
                #[cfg(not(target_os = "macos"))]
                if let Some(icon) = app.default_window_icon() {
                    window.set_icon(icon.clone())?;
                }
                if let Some(monitor) = window.current_monitor()? {
                    let area = monitor.work_area();
                    let scale = monitor.scale_factor();
                    let width = (area.size.width as f64 / scale - 32.0).max(1.0).min(1120.0);
                    let height = (area.size.height as f64 / scale - 32.0).max(1.0).min(760.0);
                    window.set_min_size(Some(tauri::LogicalSize::new(
                        width.min(720.0),
                        height.min(560.0),
                    )))?;
                    window.set_size(tauri::LogicalSize::new(width, height))?;
                    window.set_position(tauri::PhysicalPosition::new(
                        area.position.x
                            + (area.size.width as f64 - width * scale).max(0.0) as i32 / 2,
                        area.position.y
                            + (area.size.height as f64 - height * scale).max(0.0) as i32 / 2,
                    ))?;
                }
            }
            let open = MenuItem::with_id(app, "open", "Открыть praxis-relay", true, None::<&str>)?;
            let quit =
                MenuItem::with_id(app, "quit", "Выйти и остановить реле", true, None::<&str>)?;
            let menu = Menu::with_items(app, &[&open, &quit])?;
            let icon = app
                .default_window_icon()
                .cloned()
                .ok_or_else(|| std::io::Error::other("The application icon is missing"))?;
            // If creating the tray fails, startup fails visibly instead of
            // allowing the window to hide somewhere the user cannot restore it.
            TrayIconBuilder::with_id("relay")
                .icon(icon)
                .tooltip("praxis-relay")
                .menu(&menu)
                .show_menu_on_left_click(cfg!(target_os = "linux"))
                .on_menu_event(|app, event| match event.id.as_ref() {
                    "open" => show(app),
                    "quit" => app.exit(0),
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
                        show(tray.app_handle());
                    }
                })
                .build(app)?;
            let startup_ok = if (preferences.auto_start_api && !idle_api) || start_api {
                match tauri::async_runtime::block_on(relay.start()) {
                    Ok(()) => true,
                    Err(error) => {
                        tauri::async_runtime::block_on(relay.startup_error(format!("{error:#}")));
                        false
                    }
                }
            } else {
                true
            };
            if !startup_ok && std::env::var_os("RELAY_UPDATE_READY").is_some() {
                std::process::exit(1);
            }
            if !(preferences.start_in_tray || minimized)
                || !startup_ok
                || !platform::tray_available()
            {
                show(app.handle());
            } else {
                platform::hide(app.handle())?;
            }
            Ok(())
        })
        .on_window_event(|window, event| match event {
            tauri::WindowEvent::CloseRequested { api, .. } => {
                api.prevent_close();
                let _ = platform::hide(window.app_handle());
            }
            tauri::WindowEvent::Resized(_) => {
                if window.is_minimized().unwrap_or(false) && platform::tray_available() {
                    let _ = platform::hide(window.app_handle());
                }
            }
            _ => {}
        })
        .invoke_handler(tauri::generate_handler![
            relay_command,
            relay_update,
            window_command
        ])
        .build(context);
    let application = match application {
        Ok(application) => application,
        Err(error) => {
            let message = format!("Unable to open Praxis Relay:\n\n{error}");
            #[cfg(windows)]
            {
                #[link(name = "user32")]
                unsafe extern "system" {
                    fn MessageBoxW(
                        window: *mut std::ffi::c_void,
                        text: *const u16,
                        title: *const u16,
                        kind: u32,
                    ) -> i32;
                }
                let text: Vec<u16> = message.encode_utf16().chain(Some(0)).collect();
                let title: Vec<u16> = "Praxis Relay".encode_utf16().chain(Some(0)).collect();
                unsafe {
                    MessageBoxW(std::ptr::null_mut(), text.as_ptr(), title.as_ptr(), 0x10);
                }
            }
            eprintln!("{message}");
            std::process::exit(1);
        }
    };
    application.run(|app, event| {
        #[cfg(target_os = "macos")]
        if matches!(&event, tauri::RunEvent::Reopen { .. }) {
            show(app);
        }
        if let tauri::RunEvent::Exit = event {
            let relay = app.state::<Arc<Relay>>();
            tauri::async_runtime::block_on(async {
                relay.cancel_login().await;
                let _ = relay.stop().await;
            });
        }
    });
}
