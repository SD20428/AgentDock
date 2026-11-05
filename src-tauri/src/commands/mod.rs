//! Tauri IPC commands. Thin layer: validation and business logic live in the core.

use std::sync::Arc;

use serde::Serialize;
use tauri::ipc::Channel;
use tauri::{AppHandle, State};

use crate::adapters::shell::ShellOption;
use crate::adapters::{adapter_catalog, shell::available_shells, AdapterInfo};
use crate::core::event::AgentDockEvent;
use crate::core::resource::ResourceSample;
use crate::core::session::{SessionSnapshot, SessionSpec};
use crate::core::state::ApplyOutcome;
use crate::core::{AppCore, AppSettings};
use crate::storage::{Project, TransitionRecord};
use crate::workspace::{ProjectInfo, WorkspaceManager, WslStatus};

type Core<'a> = State<'a, Arc<AppCore>>;

#[derive(Serialize)]
pub struct AppInfo {
    pub name: &'static str,
    pub version: &'static str,
    pub host_id: String,
    pub platform: &'static str,
    pub db_version: String,
    pub event_schema_version: &'static str,
    pub running_sessions: usize,
    /// Honest capability flag (PRD 7.5): sessions do not survive a full quit yet.
    pub sessions_survive_quit: bool,
}

#[tauri::command]
pub fn app_info(core: Core) -> Result<AppInfo, String> {
    Ok(AppInfo {
        name: "AgentDock",
        version: env!("CARGO_PKG_VERSION"),
        host_id: core.host_id.clone(),
        platform: std::env::consts::OS,
        db_version: core.storage.db_version().map_err(|e| e.to_string())?,
        event_schema_version: crate::core::event::SCHEMA_VERSION,
        running_sessions: core.sessions.running_count(),
        sessions_survive_quit: false,
    })
}

#[tauri::command]
pub async fn wsl_status() -> WslStatus {
    tauri::async_runtime::spawn_blocking(WorkspaceManager::detect_wsl)
        .await
        .unwrap_or(WslStatus {
            installed: false,
            distros: vec![],
            default_distro: None,
            error: Some("detection failed".into()),
        })
}

#[tauri::command]
pub async fn list_shells() -> Vec<ShellOption> {
    let wsl = wsl_status().await;
    available_shells(&wsl.distros)
}

#[tauri::command]
pub async fn create_session(core: Core<'_>, spec: SessionSpec) -> Result<SessionSnapshot, String> {
    let core = core.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        core.sessions
            .create_session(spec)
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub fn list_sessions(core: Core) -> Vec<SessionSnapshot> {
    core.sessions.list_sessions()
}

#[tauri::command]
pub fn get_session(core: Core, id: String) -> Option<SessionSnapshot> {
    core.sessions.snapshot(&id).or_else(|| {
        core.sessions
            .list_sessions()
            .into_iter()
            .find(|s| s.id == id)
    })
}

#[tauri::command]
pub async fn stop_session(core: Core<'_>, id: String) -> Result<(), String> {
    let core = core.inner().clone();
    tauri::async_runtime::spawn_blocking(move || core.sessions.stop(&id).map_err(|e| e.to_string()))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
pub fn remove_session(core: Core, id: String) -> Result<(), String> {
    core.sessions.remove_session(&id).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn write_input(core: Core, id: String, data: String) -> Result<(), String> {
    core.sessions
        .write_input(&id, &data)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn resize_session(core: Core, id: String, cols: u16, rows: u16) -> Result<(), String> {
    core.sessions
        .resize(&id, cols, rows)
        .map_err(|e| e.to_string())
}

/// Stream output of a session to the UI through a Tauri Channel.
#[tauri::command]
pub fn attach_output(core: Core, id: String, channel: Channel<String>) -> Result<u64, String> {
    core.sessions
        .attach_output(&id, Box::new(move |chunk| channel.send(chunk).is_ok()))
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn detach_output(core: Core, id: String, attach_id: u64) {
    core.sessions.detach_output(&id, attach_id)
}

#[tauri::command]
pub fn session_output_text(core: Core, id: String) -> Option<String> {
    core.sessions.output_text(&id)
}

#[tauri::command]
pub fn list_events(
    core: Core,
    session_id: Option<String>,
    project_id: Option<String>,
    limit: Option<u32>,
) -> Result<Vec<AgentDockEvent>, String> {
    core.storage
        .list_events(
            session_id.as_deref(),
            project_id.as_deref(),
            limit.unwrap_or(200).min(2000),
        )
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn list_transitions(core: Core, session_id: String) -> Result<Vec<TransitionRecord>, String> {
    core.storage
        .list_transitions(&session_id)
        .map_err(|e| e.to_string())
}

/// Ingest an AgentDock Event v1 JSON document (adapter / prototype entry point).
#[tauri::command]
pub fn ingest_event(core: Core, json: String) -> Result<String, String> {
    let ev = AgentDockEvent::from_json(&json).map_err(|e| e.to_string())?;
    Ok(match core.sessions.ingest_event(ev)? {
        ApplyOutcome::Duplicate => "duplicate".into(),
        ApplyOutcome::Ignored(r) => format!("ignored: {r}"),
        ApplyOutcome::NoChange => "stored".into(),
        ApplyOutcome::Changed(t) => format!("state {} -> {}", t.from.as_str(), t.to.as_str()),
    })
}

#[tauri::command]
pub fn get_settings(core: Core) -> AppSettings {
    core.settings()
}

#[tauri::command]
pub fn save_settings(core: Core, settings: AppSettings) -> Result<AppSettings, String> {
    core.save_settings(settings)
}

#[tauri::command]
pub async fn list_projects(core: Core<'_>) -> Result<Vec<ProjectInfo>, String> {
    let core = core.inner().clone();
    tauri::async_runtime::spawn_blocking(move || core.workspace.list(true))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
pub fn register_project(
    core: Core,
    name: String,
    path: String,
    environment: String,
    wsl_distro: Option<String>,
) -> Result<Project, String> {
    core.workspace
        .register(&name, &path, &environment, wsl_distro)
}

#[tauri::command]
pub fn unregister_project(core: Core, id: String) -> Result<bool, String> {
    core.workspace.unregister(&id)
}

#[tauri::command]
pub async fn resource_sample(core: Core<'_>) -> Result<ResourceSample, String> {
    let core = core.inner().clone();
    tauri::async_runtime::spawn_blocking(move || core.resources.sample(&core.sessions.live_pids()))
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn adapters() -> Vec<AdapterInfo> {
    adapter_catalog()
}

/// Full quit. Managed sessions are stopped first because they do not survive
/// the process (no standalone supervisor yet).
#[tauri::command]
pub fn quit_app(app: AppHandle, core: Core) {
    core.sessions.stop_all();
    app.exit(0);
}
