//! AgentDock.
//!
//! One executable, three roles (see `main.rs`):
//! * GUI (default): Tauri window, a thin client of the supervisor (`commands`).
//! * `--supervisor`: background process owning the core (`supervisor`, `rpc`).
//! * `hook claude`: Claude Code hook forwarder (`hook`).

pub mod adapters;
pub mod assets;
#[cfg(feature = "gui")]
pub mod commands;
pub mod core;
pub mod hook;
pub mod mcp;
pub mod orchestrator;
pub mod paths;
pub mod remote;
pub mod rpc;
pub mod security;
pub mod storage;
pub mod supervisor;
pub mod support;
pub mod workspace;

#[cfg(feature = "gui")]
use std::sync::Arc;

#[cfg(feature = "gui")]
use tauri::menu::{Menu, MenuItem};
#[cfg(feature = "gui")]
use tauri::tray::TrayIconBuilder;
#[cfg(feature = "gui")]
use tauri::{Manager, WindowEvent};

#[cfg(feature = "gui")]
use crate::commands::Gui;

#[cfg(feature = "gui")]
fn show_main(app: &tauri::AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.show();
        let _ = w.unminimize();
        let _ = w.set_focus();
    }
}

#[cfg(feature = "gui")]
#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_dialog::init())
        .setup(|app| {
            let gui = Gui::new(app.handle().clone(), paths::data_dir());
            gui.start();
            app.manage(gui);

            let show = MenuItem::with_id(app, "show", "AgentDock 열기", true, None::<&str>)?;
            let quit_gui = MenuItem::with_id(
                app,
                "quit_gui",
                "GUI 종료 (세션은 계속 실행)",
                true,
                None::<&str>,
            )?;
            let quit_all = MenuItem::with_id(
                app,
                "quit_all",
                "모두 종료 (실행 중 세션 중지)",
                true,
                None::<&str>,
            )?;
            let menu = Menu::with_items(app, &[&show, &quit_gui, &quit_all])?;
            let mut tray = TrayIconBuilder::with_id("main-tray")
                .tooltip("AgentDock")
                .menu(&menu)
                .on_menu_event(|app, ev| match ev.id().as_ref() {
                    "show" => show_main(app),
                    "quit_gui" => {
                        if let Some(g) = app.try_state::<Arc<Gui>>() {
                            g.begin_quit();
                        }
                        app.exit(0);
                    }
                    "quit_all" => {
                        let app = app.clone();
                        tauri::async_runtime::spawn(async move {
                            if let Some(g) = app.try_state::<Arc<Gui>>() {
                                let g = g.inner().clone();
                                g.begin_quit();
                                let _ = commands::shutdown_all(&g).await;
                            }
                            app.exit(0);
                        });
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
            // While anything is being monitored, closing the window hides it to
            // the tray so notifications keep arriving. Otherwise the GUI exits;
            // the supervisor shuts itself down once idle.
            if let WindowEvent::CloseRequested { api, .. } = event {
                let app = window.app_handle();
                let live = app
                    .try_state::<Arc<Gui>>()
                    .map(|g| g.live_count())
                    .unwrap_or(0);
                if live > 0 {
                    api.prevent_close();
                    let _ = window.hide();
                } else {
                    if let Some(g) = app.try_state::<Arc<Gui>>() {
                        g.begin_quit();
                    }
                    app.exit(0);
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            commands::rpc,
            commands::attach_output,
            commands::detach_output,
            commands::supervisor_status,
            commands::quit_app,
        ])
        .run(tauri::generate_context!())
        .expect("error while running AgentDock");
}

/// Headless build: no GUI available.
#[cfg(not(feature = "gui"))]
pub fn run() {
    eprintln!(
        "AgentDock was built without the GUI (feature \"gui\"); use --supervisor or hook claude."
    );
    std::process::exit(2);
}
