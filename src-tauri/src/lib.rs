//! AgentDock — Tauri entry point. GUI wiring only; all logic lives in `core`.

pub mod adapters;
pub mod commands;
pub mod core;
pub mod security;
pub mod storage;
pub mod workspace;

use std::sync::Arc;
use std::time::Duration;

use tauri::menu::{Menu, MenuItem};
use tauri::tray::TrayIconBuilder;
use tauri::{Emitter, Manager, WindowEvent};
use tokio::sync::broadcast::error::RecvError;

use crate::core::event_bus::BusMessage;
use crate::core::AppCore;

/// Forward core bus messages to the webview. Runs on the async runtime and is
/// independent from session I/O threads: a slow UI never blocks collection.
fn spawn_ui_bridge(app: tauri::AppHandle, core: Arc<AppCore>) {
    let mut rx = core.bus.subscribe();
    tauri::async_runtime::spawn(async move {
        loop {
            match rx.recv().await {
                Ok(msg) => {
                    let _ = match &msg {
                        BusMessage::SessionUpdated(s) => app.emit("session-updated", s),
                        BusMessage::StateChanged(t) => app.emit("state-changed", t),
                        BusMessage::Event(e) => app.emit("agentdock-event", e),
                        BusMessage::Resource(r) => app.emit("resource-sample", r),
                    };
                }
                // Messages are idempotent snapshots; skipping is safe.
                Err(RecvError::Lagged(_)) => continue,
                Err(RecvError::Closed) => break,
            }
        }
    });
}

fn show_main(app: &tauri::AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.show();
        let _ = w.unminimize();
        let _ = w.set_focus();
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .setup(|app| {
            let data_dir = app.path().app_data_dir()?;
            std::fs::create_dir_all(&data_dir)?;
            let db_path = data_dir.join("agentdock.db");
            let core = Arc::new(
                AppCore::new(Some(&db_path)).map_err(|e| format!("core init failed: {e}"))?,
            );
            core.start_resource_loop(Duration::from_secs(2));
            spawn_ui_bridge(app.handle().clone(), core.clone());
            app.manage(core);

            let show = MenuItem::with_id(app, "show", "AgentDock 열기", true, None::<&str>)?;
            let quit = MenuItem::with_id(
                app,
                "quit",
                "완전 종료 (실행 중 세션 중지)",
                true,
                None::<&str>,
            )?;
            let menu = Menu::with_items(app, &[&show, &quit])?;
            let mut tray = TrayIconBuilder::with_id("main-tray")
                .tooltip("AgentDock")
                .menu(&menu)
                .on_menu_event(|app, ev| match ev.id().as_ref() {
                    "show" => show_main(app),
                    "quit" => {
                        if let Some(core) = app.try_state::<Arc<AppCore>>() {
                            core.sessions.stop_all();
                        }
                        app.exit(0);
                    }
                    _ => {}
                });
            if let Some(icon) = app.default_window_icon() {
                tray = tray.icon(icon.clone());
            }
            tray.build(app)?;
            Ok(())
        })
        .on_window_event(|window, event| {
            // Closing the window while sessions run hides it to the tray so
            // monitoring continues (PRD 7.5).
            if let WindowEvent::CloseRequested { api, .. } = event {
                let app = window.app_handle();
                let running = app
                    .try_state::<Arc<AppCore>>()
                    .map(|c| c.sessions.running_count())
                    .unwrap_or(0);
                if running > 0 {
                    api.prevent_close();
                    let _ = window.hide();
                } else {
                    // Nothing to monitor: quit fully (the tray icon would
                    // otherwise keep a window-less process alive).
                    app.exit(0);
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            commands::app_info,
            commands::wsl_status,
            commands::list_shells,
            commands::create_session,
            commands::list_sessions,
            commands::get_session,
            commands::stop_session,
            commands::remove_session,
            commands::write_input,
            commands::resize_session,
            commands::attach_output,
            commands::detach_output,
            commands::session_output_text,
            commands::list_events,
            commands::list_transitions,
            commands::ingest_event,
            commands::get_settings,
            commands::save_settings,
            commands::list_projects,
            commands::register_project,
            commands::unregister_project,
            commands::resource_sample,
            commands::adapters,
            commands::quit_app,
        ])
        .run(tauri::generate_context!())
        .expect("error while running AgentDock");
}
