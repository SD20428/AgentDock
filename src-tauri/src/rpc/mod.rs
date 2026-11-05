//! Local RPC between the GUI (and hook forwarders) and the Session Supervisor.
//!
//! Transport: TCP on 127.0.0.1, newline-delimited JSON. The first line of a
//! connection must be a `Hello` with the token from `supervisor.json`
//! (only readable by the current user). Requests are
//! `{"id":1,"method":"…","params":{…}}`; responses `{"id":1,"result":…}` or
//! `{"id":1,"error":"…"}`; server pushes `{"event":"…","data":…}`.

pub mod client;
pub mod server;

use std::io::{BufRead, BufReader, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::adapters::{adapter_catalog, claude, claude_install, shell::available_shells};
use crate::core::event::AgentDockEvent;
use crate::core::session::SessionSpec;
use crate::core::state::ApplyOutcome;
use crate::core::{AppCore, AppSettings};
use crate::paths::RuntimeInfo;
use crate::workspace::WorkspaceManager;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Hello {
    pub auth: String,
    /// "gui" | "hook" | "test"
    pub client: String,
    /// Receive bus pushes (session updates, notifications…).
    #[serde(default)]
    pub subscribe: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Request {
    pub id: u64,
    pub method: String,
    #[serde(default)]
    pub params: Value,
}

/// Environment the dispatcher needs besides the core.
pub struct DispatchEnv {
    /// Executable used in Claude Code hook commands.
    pub exe: PathBuf,
    /// Claude settings file (overridable for tests).
    pub claude_settings: PathBuf,
    pub data_dir: PathBuf,
}

fn p_str(p: &Value, k: &str) -> Result<String, String> {
    p.get(k)
        .and_then(Value::as_str)
        .map(str::to_string)
        .ok_or_else(|| format!("missing string param '{k}'"))
}

fn p_opt(p: &Value, k: &str) -> Option<String> {
    p.get(k).and_then(Value::as_str).map(str::to_string)
}

fn to_value<T: Serialize>(v: T) -> Result<Value, String> {
    serde_json::to_value(v).map_err(|e| e.to_string())
}

fn outcome_text(o: ApplyOutcome) -> String {
    match o {
        ApplyOutcome::Duplicate => "duplicate".into(),
        ApplyOutcome::Ignored(r) => format!("ignored: {r}"),
        ApplyOutcome::NoChange => "stored".into(),
        ApplyOutcome::Changed(t) => format!("state {} -> {}", t.from.as_str(), t.to.as_str()),
    }
}

/// Blocking dispatcher for every stateless method (everything except
/// attach/detach/shutdown, which need the connection and live in the server).
pub fn dispatch(
    core: &Arc<AppCore>,
    env: &DispatchEnv,
    method: &str,
    p: &Value,
) -> Result<Value, String> {
    let s = &core.sessions;
    match method {
        "ping" => Ok(json!({
            "pid": std::process::id(),
            "version": env!("CARGO_PKG_VERSION"),
            "running_sessions": s.running_count(),
        })),
        "app_info" => Ok(json!({
            "name": "AgentDock",
            "version": env!("CARGO_PKG_VERSION"),
            "host_id": core.host_id,
            "platform": std::env::consts::OS,
            "db_version": core.storage.db_version().map_err(|e| e.to_string())?,
            "event_schema_version": crate::core::event::SCHEMA_VERSION,
            "running_sessions": s.running_count(),
            "sessions_survive_quit": true,
            "supervisor_pid": std::process::id(),
            "data_dir": env.data_dir.display().to_string(),
        })),
        "wsl_status" => to_value(WorkspaceManager::detect_wsl()),
        "list_shells" => to_value(available_shells(&WorkspaceManager::detect_wsl().distros)),
        "create_session" => {
            let spec: SessionSpec =
                serde_json::from_value(p.get("spec").cloned().unwrap_or(Value::Null))
                    .map_err(|e| format!("invalid spec: {e}"))?;
            to_value(s.create_session(spec).map_err(|e| e.to_string())?)
        }
        "list_sessions" => to_value(s.list_sessions()),
        "get_session" => {
            let id = p_str(p, "id")?;
            to_value(
                s.snapshot(&id)
                    .or_else(|| s.list_sessions().into_iter().find(|x| x.id == id)),
            )
        }
        "stop_session" => {
            s.stop(&p_str(p, "id")?).map_err(|e| e.to_string())?;
            Ok(Value::Null)
        }
        "remove_session" => {
            s.remove_session(&p_str(p, "id")?)
                .map_err(|e| e.to_string())?;
            Ok(Value::Null)
        }
        "write_input" => {
            s.write_input(&p_str(p, "id")?, &p_str(p, "data")?)
                .map_err(|e| e.to_string())?;
            Ok(Value::Null)
        }
        "resize_session" => {
            let n = |k| {
                p.get(k)
                    .and_then(Value::as_u64)
                    .map(|v| v.min(u16::MAX as u64) as u16)
                    .ok_or(format!("missing {k}"))
            };
            s.resize(&p_str(p, "id")?, n("cols")?, n("rows")?)
                .map_err(|e| e.to_string())?;
            Ok(Value::Null)
        }
        "session_output_text" => to_value(s.output_text(&p_str(p, "id")?)),
        "training_metrics" => to_value(s.training_metrics(&p_str(p, "session_id")?)),
        "list_events" => {
            let limit = p
                .get("limit")
                .and_then(Value::as_u64)
                .unwrap_or(200)
                .min(2000) as u32;
            to_value(
                core.storage
                    .list_events(
                        p_opt(p, "session_id").as_deref(),
                        p_opt(p, "project_id").as_deref(),
                        limit,
                    )
                    .map_err(|e| e.to_string())?,
            )
        }
        "list_transitions" => to_value(
            core.storage
                .list_transitions(&p_str(p, "session_id")?)
                .map_err(|e| e.to_string())?,
        ),
        "ingest_event" => {
            let ev = AgentDockEvent::from_json(&p_str(p, "json")?).map_err(|e| e.to_string())?;
            Ok(json!(outcome_text(s.ingest_event(ev)?)))
        }
        "ingest_hook" => {
            let source = p_str(p, "source")?;
            if source != "claude" {
                return Err(format!("unknown hook source '{source}'"));
            }
            let payload = p.get("payload").cloned().unwrap_or(Value::Null);
            let evs = claude::parse_hook(&payload, &core.host_id)?;
            let results: Vec<String> = evs
                .into_iter()
                .map(|e| outcome_text(s.dispatch(e)))
                .collect();
            Ok(json!(results))
        }
        "get_settings" => to_value(core.settings()),
        "save_settings" => {
            let st: AppSettings =
                serde_json::from_value(p.get("settings").cloned().unwrap_or(Value::Null))
                    .map_err(|e| format!("invalid settings: {e}"))?;
            to_value(core.save_settings(st)?)
        }
        "list_projects" => to_value(core.workspace.list(true)?),
        "register_project" => to_value(core.workspace.register(
            &p_str(p, "name")?,
            &p_str(p, "path")?,
            &p_str(p, "environment")?,
            p_opt(p, "wsl_distro"),
        )?),
        "unregister_project" => to_value(core.workspace.unregister(&p_str(p, "id")?)?),
        "resource_sample" => to_value(core.resources.sample(&s.live_pids())),
        "adapters" => to_value(adapter_catalog()),
        "list_notifications" => {
            let limit = p
                .get("limit")
                .and_then(Value::as_u64)
                .unwrap_or(100)
                .min(1000) as u32;
            to_value(
                core.storage
                    .list_notifications(limit)
                    .map_err(|e| e.to_string())?,
            )
        }
        "mark_notifications_read" => {
            let ids: Option<Vec<String>> = p
                .get("ids")
                .and_then(|v| serde_json::from_value(v.clone()).ok());
            to_value(
                core.storage
                    .mark_notifications_read(ids.as_deref())
                    .map_err(|e| e.to_string())?,
            )
        }
        "clear_notifications" => to_value(
            core.storage
                .clear_notifications()
                .map_err(|e| e.to_string())?,
        ),
        "claude_hooks_status" => to_value(claude_install::status(&env.claude_settings, &env.exe)),
        "claude_hooks_preview" => {
            let current: Value = std::fs::read_to_string(&env.claude_settings)
                .ok()
                .map(|t| {
                    serde_json::from_str(&t)
                        .map_err(|e| format!("settings.json이 올바른 JSON이 아닙니다: {e}"))
                })
                .transpose()?
                .unwrap_or(json!({}));
            let merged = claude_install::merged(&current, &env.exe)?;
            Ok(
                json!({"before": current, "after": merged, "settings_path": env.claude_settings.display().to_string()}),
            )
        }
        "claude_hooks_install" => {
            if p.get("consent").and_then(Value::as_bool) != Some(true) {
                return Err("사용자 동의(consent=true)가 필요합니다".into());
            }
            to_value(claude_install::install(&env.claude_settings, &env.exe)?)
        }
        "claude_hooks_uninstall" => {
            to_value(claude_install::uninstall(&env.claude_settings, &env.exe)?)
        }
        other => Err(format!("unknown method '{other}'")),
    }
}

/// Synchronous one-shot call (hook forwarder, liveness checks). Never blocks
/// longer than `timeout` per step.
pub fn call_once(
    info: &RuntimeInfo,
    client: &str,
    method: &str,
    params: Value,
    timeout: Duration,
) -> Result<Value, String> {
    let addr = SocketAddr::from(([127, 0, 0, 1], info.port));
    let stream = TcpStream::connect_timeout(&addr, timeout).map_err(|e| e.to_string())?;
    stream.set_read_timeout(Some(timeout)).ok();
    stream.set_write_timeout(Some(timeout)).ok();
    let mut w = stream.try_clone().map_err(|e| e.to_string())?;
    let hello = serde_json::to_string(&Hello {
        auth: info.token.clone(),
        client: client.into(),
        subscribe: false,
    })
    .unwrap();
    let req = serde_json::to_string(&Request {
        id: 1,
        method: method.into(),
        params,
    })
    .unwrap();
    w.write_all(format!("{hello}\n{req}\n").as_bytes())
        .map_err(|e| e.to_string())?;
    let mut r = BufReader::new(stream);
    loop {
        let mut line = String::new();
        if r.read_line(&mut line).map_err(|e| e.to_string())? == 0 {
            return Err("connection closed".into());
        }
        let v: Value = serde_json::from_str(line.trim()).map_err(|e| e.to_string())?;
        if v.get("id").and_then(Value::as_u64) == Some(1) {
            if let Some(e) = v.get("error").and_then(Value::as_str) {
                return Err(e.to_string());
            }
            return Ok(v.get("result").cloned().unwrap_or(Value::Null));
        }
    }
}

pub fn ping(info: &RuntimeInfo) -> Result<Value, String> {
    call_once(
        info,
        "ping",
        "ping",
        Value::Null,
        Duration::from_millis(800),
    )
}

pub fn runtime_alive(dir: &Path) -> Option<(RuntimeInfo, Value)> {
    let info = crate::paths::read_runtime(dir)?;
    let pong = ping(&info).ok()?;
    Some((info, pong))
}
