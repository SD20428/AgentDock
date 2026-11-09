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
use crate::assets::{scan_sources, AssetInput, AssetLibrary};
use crate::core::event::AgentDockEvent;
use crate::core::review::{self, SessionNotes};
use crate::core::session::SessionSpec;
use crate::core::state::ApplyOutcome;
use crate::core::{AppCore, AppSettings};
use crate::paths::RuntimeInfo;
use crate::workspace::{git, WorkspaceManager};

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

/// Whether a shell can be started here, from the shells detected once now.
fn shell_check() -> crate::core::session::ShellCheck {
    let shells = available_shells(&WorkspaceManager::detect_wsl().distros);
    Arc::new(move |k| {
        // WSL without a distro = the default distro: any detected one will do.
        let default_wsl = matches!(k, crate::adapters::shell::ShellKind::Wsl { distro: None });
        let found = shells.iter().find(|o| {
            &o.shell == k
                || (default_wsl && matches!(o.shell, crate::adapters::shell::ShellKind::Wsl { .. }))
        });
        match found {
            Some(o) if o.available => Ok(()),
            Some(o) => Err(format!(
                "셸을 사용할 수 없습니다: {}{}",
                o.label,
                o.note
                    .as_deref()
                    .map(|n| format!(" ({n})"))
                    .unwrap_or_default()
            )),
            None => Err(format!("이 환경에 없는 셸입니다: {}", k.label())),
        }
    })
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
        "set_ai_identity" => to_value(
            s.set_ai_identity(
                &p_str(p, "id")?,
                p_opt(p, "runtime").as_deref(),
                p.get("retry").and_then(Value::as_bool).unwrap_or(false),
            )
            .map_err(|e| e.to_string())?,
        ),
        "restart_session" => to_value(
            s.restart_session(&p_str(p, "id")?)
                .map_err(|e| e.to_string())?,
        ),
        "restart_plan" => {
            let check = shell_check();
            to_value(s.restart_plan(p_opt(p, "project_id").as_deref(), &check))
        }
        "restart_sessions" => {
            let targets: Vec<crate::core::session::RestartTarget> =
                serde_json::from_value(p.get("targets").cloned().unwrap_or(Value::Null))
                    .map_err(|e| format!("invalid targets: {e}"))?;
            to_value(
                s.restart_sessions(
                    &p_str(p, "batch_id")?,
                    p_opt(p, "project_id").as_deref(),
                    targets,
                    p.get("allow_running")
                        .and_then(Value::as_bool)
                        .unwrap_or(false),
                    shell_check(),
                )
                .map_err(|e| e.to_string())?,
            )
        }
        "restart_batch" => to_value(s.restart_batch(&p_str(p, "batch_id")?)),
        "restart_batches" => to_value(s.restart_batches()),
        "cancel_restart_batch" => to_value(
            s.cancel_restart_batch(&p_str(p, "batch_id")?)
                .map_err(|e| e.to_string())?,
        ),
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
        "set_session_category" => to_value(
            s.set_category(&p_str(p, "id")?, p_opt(p, "category").as_deref())
                .map_err(|e| e.to_string())?,
        ),
        "session_log" => {
            let after = p.get("after").and_then(Value::as_u64).unwrap_or(0);
            let limit = p.get("limit").and_then(Value::as_u64).unwrap_or(2000) as usize;
            to_value(s.session_log(&p_str(p, "id")?, after, limit))
        }
        "get_session_notes" => to_value(
            core.storage
                .get_notes(&p_str(p, "id")?)
                .map_err(|e| e.to_string())?
                .unwrap_or_default(),
        ),
        "set_session_notes" => {
            let id = p_str(p, "id")?;
            if s.snapshot(&id).is_none()
                && core
                    .storage
                    .get_session(&id)
                    .map_err(|e| e.to_string())?
                    .is_none()
            {
                return Err(format!("session not found: {id}"));
            }
            let notes: SessionNotes =
                serde_json::from_value(p.get("notes").cloned().unwrap_or(Value::Null))
                    .map_err(|e| format!("invalid notes: {e}"))?;
            let notes = notes.validated()?;
            core.storage
                .put_notes(&id, &notes)
                .map_err(|e| e.to_string())?;
            to_value(notes)
        }
        "list_session_notes" => to_value(
            core.storage
                .all_notes()
                .map_err(|e| e.to_string())?
                .into_iter()
                .collect::<std::collections::HashMap<_, _>>(),
        ),
        "session_review" => {
            let id = p_str(p, "id")?;
            let all = s.list_sessions();
            let snap = all
                .iter()
                .find(|x| x.id == id)
                .cloned()
                .ok_or_else(|| format!("session not found: {id}"))?;
            to_value(review::build(&core.storage, &snap, &all))
        }
        "session_file_diff" => {
            // Read-only diff of one file in the session's own working folder.
            let id = p_str(p, "id")?;
            let snap = s
                .list_sessions()
                .into_iter()
                .find(|x| x.id == id)
                .ok_or_else(|| format!("session not found: {id}"))?;
            let cwd = snap.cwd.ok_or("작업 폴더가 기록되지 않았습니다")?;
            to_value(git::diff_file(Path::new(&cwd), &p_str(p, "path")?)?)
        }
        "event_evidence" => {
            let ids: Vec<String> = p
                .get("ids")
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(|v| v.as_str().map(str::to_string))
                        .take(200)
                        .collect()
                })
                .unwrap_or_default();
            let mut out = Vec::new();
            for id in ids {
                if let Some((ev, received_at)) = core
                    .storage
                    .event_with_received(&id)
                    .map_err(|e| e.to_string())?
                {
                    out.push(json!({"event": ev, "received_at": received_at}));
                }
            }
            Ok(Value::Array(out))
        }
        "list_assets" => to_value(
            AssetLibrary::new(&core.storage)
                .list(p_opt(p, "query").as_deref(), p_opt(p, "kind").as_deref())?,
        ),
        "get_asset" => to_value(AssetLibrary::new(&core.storage).get(&p_str(p, "id")?)?),
        "create_asset" => {
            let input: AssetInput =
                serde_json::from_value(p.get("asset").cloned().unwrap_or(Value::Null))
                    .map_err(|e| format!("invalid asset: {e}"))?;
            to_value(AssetLibrary::new(&core.storage).create(input)?)
        }
        "update_asset" => {
            let input: AssetInput =
                serde_json::from_value(p.get("asset").cloned().unwrap_or(Value::Null))
                    .map_err(|e| format!("invalid asset: {e}"))?;
            to_value(AssetLibrary::new(&core.storage).update(&p_str(p, "id")?, input)?)
        }
        "delete_asset" => to_value(AssetLibrary::new(&core.storage).delete(&p_str(p, "id")?)?),
        "import_assets" => to_value(AssetLibrary::new(&core.storage).import(
            &p_str(p, "path")?,
            p_opt(p, "mode").as_deref().unwrap_or("copy"),
            p_opt(p, "project_id"),
        )?),
        "refresh_asset" => to_value(AssetLibrary::new(&core.storage).refresh(&p_str(p, "id")?)?),
        "scan_asset_sources" => {
            let project_path = match p_opt(p, "project_id").filter(|x| !x.is_empty()) {
                Some(pid) => Some(
                    core.storage
                        .list_projects()
                        .map_err(|e| e.to_string())?
                        .into_iter()
                        .find(|x| x.id == pid)
                        .ok_or_else(|| format!("project not found: {pid}"))?
                        .path,
                ),
                None => None,
            };
            to_value(scan_sources(project_path.as_deref()))
        }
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
        "export_events" => {
            let session_id = p_opt(p, "session_id");
            let project_id = p_opt(p, "project_id");
            let dir = env.data_dir.join("exports");
            std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
            let scope = match (&session_id, &project_id) {
                (Some(sid), _) => format!("session-{}", safe_name(sid)),
                (None, Some(pid)) => format!("project-{}", safe_name(pid)),
                (None, None) => "all".into(),
            };
            let path = dir.join(format!(
                "agentdock-events-{scope}-{}.jsonl",
                chrono::Local::now().format("%Y%m%d-%H%M%S")
            ));
            let mut f =
                std::io::BufWriter::new(std::fs::File::create(&path).map_err(|e| e.to_string())?);
            let n = core
                .storage
                .export_events_jsonl(session_id.as_deref(), project_id.as_deref(), &mut f)
                .map_err(|e| e.to_string())?;
            f.flush().map_err(|e| e.to_string())?;
            Ok(json!({"path": path.display().to_string(), "count": n}))
        }
        "delete_events" => {
            if p.get("confirm").and_then(Value::as_bool) != Some(true) {
                return Err("삭제 확인(confirm=true)이 필요합니다".into());
            }
            to_value(
                core.storage
                    .delete_events(
                        p_opt(p, "session_id").as_deref(),
                        p_opt(p, "project_id").as_deref(),
                    )
                    .map_err(|e| e.to_string())?,
            )
        }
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
        "unregister_project" => {
            let id = p_str(p, "id")?;
            core.orchestrator.stop_project_runs(&id)?;
            to_value(core.workspace.unregister(&id)?)
        }
        m if m.starts_with("orch_") || ORCH_METHODS.contains(&m) => orch_dispatch(core, m, p),
        m if m.starts_with("support_") => support_dispatch(core, m, p),
        m if m.starts_with("remote_") => remote_dispatch(core, m, p),
        m if m.starts_with("fs_") || m.starts_with("paths_") => fs_dispatch(core, m, p),
        m if (m.starts_with("git_") && m != "git_changes")
            || m == "repo_overview"
            || m == "merge_preview"
            || m == "merge_branch" =>
        {
            git_dispatch(core, m, p)
        }
        "project_worktrees" => {
            let pr = core.workspace.git_project(&p_str(p, "project_id")?)?;
            let list = git::list_worktrees(Path::new(&pr.path), true)?;
            to_value(worktrees_with_sessions(list, &s.list_sessions()))
        }
        "git_changes" => {
            let path = p_str(p, "path")?;
            let limit = p.get("limit").and_then(Value::as_u64).unwrap_or(200) as usize;
            to_value(git::changes(Path::new(&path), limit)?)
        }
        "create_worktree" => {
            let pr = core.workspace.git_project(&p_str(p, "project_id")?)?;
            let path = p_opt(p, "path").filter(|x| !x.trim().is_empty());
            to_value(git::create_worktree(
                Path::new(&pr.path),
                &p_str(p, "branch")?,
                path.as_deref().map(|x| Path::new(x.trim())),
                p_opt(p, "base").as_deref(),
            )?)
        }
        "suggest_worktree_path" => {
            let pr = core.workspace.git_project(&p_str(p, "project_id")?)?;
            let top = git::toplevel(Path::new(&pr.path))?;
            Ok(json!(git::suggest_worktree_path(
                &top,
                &p_str(p, "branch")?
            )
            .display()
            .to_string()))
        }
        "remove_worktree" => {
            let pr = core.workspace.git_project(&p_str(p, "project_id")?)?;
            let path = p_str(p, "path")?;
            if let Some(x) = s
                .list_sessions()
                .into_iter()
                .find(|x| x.live && x.cwd.as_deref().is_some_and(|c| git::path_within(c, &path)))
            {
                return Err(format!(
                    "실행 중인 세션이 이 Worktree를 사용 중입니다: {}",
                    x.name
                ));
            }
            git::remove_worktree(Path::new(&pr.path), &path)?;
            Ok(Value::Null)
        }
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

const ORCH_METHODS: [&str; 22] = [
    "runtimes",
    "create_project",
    "clone_job",
    "cancel_clone",
    "update_project",
    "connect_git",
    "project_board",
    "create_placement",
    "update_placement",
    "retire_placement",
    "set_manager",
    "asset_placements",
    "create_task",
    "assign_task",
    "set_task_dependencies",
    "approve_task",
    "cancel_task",
    "retry_task",
    "send_message",
    "answer_question",
    "stop_manager",
    "requeue_inbox",
];

fn p_val<T: serde::de::DeserializeOwned + Default>(p: &Value, k: &str) -> Result<T, String> {
    match p.get(k) {
        None | Some(Value::Null) => Ok(T::default()),
        Some(v) => serde_json::from_value(v.clone()).map_err(|e| format!("invalid {k}: {e}")),
    }
}

/// Project work (orchestrator) methods.
fn orch_dispatch(core: &Arc<AppCore>, method: &str, p: &Value) -> Result<Value, String> {
    use crate::orchestrator::{
        runtime, CreateProjectInput, PlacementInput, ProjectPatch, TaskInput,
    };
    let o = &core.orchestrator;
    match method {
        "runtimes" => to_value(
            crate::orchestrator::model::RUNTIMES
                .iter()
                .map(|r| runtime::support(r))
                .collect::<Vec<_>>(),
        ),
        "create_project" => {
            let input: CreateProjectInput = p_val(p, "project")?;
            o.create_project(input, &core.workspace)
        }
        "clone_job" => to_value(o.clone_job(&p_str(p, "id")?)?),
        "cancel_clone" => {
            o.cancel_clone(&p_str(p, "id")?)?;
            Ok(Value::Null)
        }
        "update_project" => {
            let patch: ProjectPatch = p_val(p, "patch")?;
            to_value(o.update_project(&p_str(p, "id")?, patch)?)
        }
        "connect_git" => to_value(o.connect_git(
            &p_str(p, "id")?,
            p_opt(p, "branch").as_deref(),
            p_opt(p, "remote_url").as_deref(),
        )?),
        "project_board" => to_value(o.board_view(
            &p_str(p, "project_id")?,
            p.get("full").and_then(Value::as_bool).unwrap_or(false),
        )?),
        "create_placement" => {
            let input: PlacementInput = p_val(p, "placement")?;
            to_value(o.create_placement(&p_str(p, "project_id")?, input)?)
        }
        "update_placement" => {
            let input: PlacementInput = p_val(p, "placement")?;
            to_value(o.update_placement(&p_str(p, "id")?, input)?)
        }
        "retire_placement" => to_value(o.retire_placement(&p_str(p, "id")?)?),
        "set_manager" => {
            let input: PlacementInput = p_val(p, "placement")?;
            let stop = p
                .get("stop_active")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let (pl, note) = o.set_manager(&p_str(p, "project_id")?, input, stop)?;
            Ok(json!({"placement": pl, "note": note}))
        }
        "asset_placements" => to_value(o.asset_placements(&p_str(p, "asset_id")?)?),
        "create_task" => {
            let input: TaskInput = p_val(p, "task")?;
            to_value(o.create_task(&p_str(p, "project_id")?, input, None)?)
        }
        "assign_task" => to_value(o.assign_task(&p_str(p, "id")?, &p_str(p, "placement_id")?)?),
        "set_task_dependencies" => {
            let deps: Vec<String> = p_val(p, "depends_on")?;
            to_value(o.set_dependencies(&p_str(p, "id")?, deps)?)
        }
        "approve_task" => to_value(o.approve_task(&p_str(p, "id")?)?),
        "cancel_task" => to_value(o.cancel_task(
            &p_str(p, "id")?,
            p_opt(p, "reason").as_deref().unwrap_or("사용자가 취소"),
        )?),
        "retry_task" => to_value(o.retry_task(&p_str(p, "id")?, false)?),
        "send_message" => to_value(o.send_message(
            &p_str(p, "project_id")?,
            &p_str(p, "text")?,
            p_opt(p, "acceptance").as_deref().unwrap_or(""),
            p_opt(p, "constraints").as_deref().unwrap_or(""),
        )?),
        "answer_question" => to_value(o.answer_question(
            &p_str(p, "run_id")?,
            &p_str(p, "question_id")?,
            &p_str(p, "answer")?,
        )?),
        "stop_manager" => Ok(json!(o.stop_manager(&p_str(p, "project_id")?)?)),
        "requeue_inbox" => Ok(json!(o.requeue_inbox(&p_str(p, "project_id")?)?)),
        "orch_tools" => o.tool_list(&p_str(p, "run_id")?, &p_str(p, "token")?),
        "orch_tool" => o.tool_call(
            &p_str(p, "run_id")?,
            &p_str(p, "token")?,
            &p_str(p, "tool")?,
            p.get("args").unwrap_or(&Value::Null),
        ),
        other => Err(format!("unknown method '{other}'")),
    }
}

/// AI support system methods (`support`). `support_tools` / `support_tool`
/// are the support AI's MCP calls (run token checked by `Support`).
fn support_dispatch(core: &Arc<AppCore>, method: &str, p: &Value) -> Result<Value, String> {
    use crate::support::{model::SupportConfig, AskInput};
    let s = &core.support;
    match method {
        "support_state" => to_value(s.state_view(
            p_opt(p, "project_id").as_deref(),
            p.get("full").and_then(Value::as_bool).unwrap_or(false),
        )?),
        "support_set_config" => {
            let cfg: SupportConfig = p_val(p, "config")?;
            to_value(s.set_config(cfg)?)
        }
        "support_test" => {
            let cfg: Option<SupportConfig> = match p.get("config") {
                None | Some(Value::Null) => None,
                Some(v) => Some(serde_json::from_value(v.clone()).map_err(|e| e.to_string())?),
            };
            to_value(s.test_connection(cfg)?)
        }
        "support_ask" => {
            let input: AskInput = p_val(p, "input")?;
            to_value(s.ask(input)?)
        }
        "support_analyze" => to_value(s.analyze(&p_str(p, "id")?)?),
        "support_set_status" => {
            to_value(s.set_diagnosis_status(&p_str(p, "id")?, &p_str(p, "status")?)?)
        }
        "support_propose" => to_value(s.propose(
            &p_str(p, "diagnosis_id")?,
            &p_str(p, "action")?,
            p_opt(p, "task_id"),
            p_opt(p, "text").as_deref().unwrap_or(""),
        )?),
        "support_decide" => {
            to_value(s.decide(&p_str(p, "id")?, &p_str(p, "decision")?, p_opt(p, "key"))?)
        }
        "support_tools" => s.tool_list(&p_str(p, "run_id")?, &p_str(p, "token")?),
        "support_tool" => s.tool_call(
            &p_str(p, "run_id")?,
            &p_str(p, "token")?,
            &p_str(p, "tool")?,
            p.get("args").unwrap_or(&Value::Null),
        ),
        other => Err(format!("unknown method '{other}'")),
    }
}

/// Path pickers: read-only browsing on the host or in a WSL distro, and the
/// recent / favourite locations.
fn fs_dispatch(core: &Arc<AppCore>, method: &str, p: &Value) -> Result<Value, String> {
    use crate::workspace::fs_browse::{self as fb, Loc, SavedPaths};
    let loc = || -> Result<Loc, String> { p_val::<Loc>(p, "loc") };
    let saved = || -> SavedPaths {
        core.storage
            .get_setting("paths")
            .ok()
            .flatten()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    };
    let store = |s: &SavedPaths| -> Result<(), String> {
        core.storage
            .set_setting(
                "paths",
                &serde_json::to_string(s).map_err(|e| e.to_string())?,
            )
            .map_err(|e| e.to_string())
    };
    match method {
        "fs_roots" => to_value(fb::roots(
            &p_opt(p, "env").unwrap_or_else(|| "host".into()),
            p_opt(p, "distro").as_deref(),
        )),
        "fs_list" => to_value(fb::list(
            &loc()?,
            p.get("files").and_then(Value::as_bool).unwrap_or(true),
            &p_list(p, "exts")
                .into_iter()
                .map(|e| e.trim_start_matches('.').to_lowercase())
                .collect::<Vec<_>>(),
        )?),
        "fs_check" => to_value(fb::check(&loc()?)),
        "fs_search" => to_value(fb::search(
            &loc()?,
            &p_str(p, "query")?,
            p.get("files").and_then(Value::as_bool).unwrap_or(true),
            p.get("max_results").and_then(Value::as_u64).unwrap_or(200) as usize,
            p.get("max_secs").and_then(Value::as_u64).unwrap_or(5),
        )?),
        "paths_get" => to_value(saved()),
        "paths_touch" => {
            let mut s = saved();
            s.touch(loc()?, &p_opt(p, "kind").unwrap_or_else(|| "dir".into()));
            store(&s)?;
            to_value(s)
        }
        "paths_favorite" => {
            let mut s = saved();
            s.favorite(
                loc()?,
                &p_opt(p, "kind").unwrap_or_else(|| "dir".into()),
                p.get("on").and_then(Value::as_bool).unwrap_or(true),
            );
            store(&s)?;
            to_value(s)
        }
        other => Err(format!("unknown method '{other}'")),
    }
}

/// Phone connection settings, pairing and devices (owner side, local GUI only).
fn remote_dispatch(core: &Arc<AppCore>, method: &str, p: &Value) -> Result<Value, String> {
    use crate::remote::model::RemoteConfig;
    let r = &core.remote;
    let scope = |p: &Value| -> (String, String, Vec<String>) {
        (
            p_opt(p, "permission").unwrap_or_else(|| "read".into()),
            p_opt(p, "project_scope").unwrap_or_else(|| "all".into()),
            p_list(p, "project_ids"),
        )
    };
    match method {
        "remote_state" => to_value(r.state()?),
        "remote_set_config" => {
            let cfg: RemoteConfig = p_val(p, "config")?;
            to_value(r.set_config(cfg)?)
        }
        "remote_pair_start" => {
            let (perm, sc, ids) = scope(p);
            to_value(r.pair_start(&perm, &sc, ids)?)
        }
        "remote_pair_cancel" => Ok(json!(r.pair_cancel(&p_str(p, "code")?))),
        "remote_device_update" => {
            let (perm, sc, ids) = scope(p);
            to_value(r.update_device(&p_str(p, "id")?, p_opt(p, "name"), &perm, &sc, ids)?)
        }
        "remote_revoke" => to_value(r.revoke(&p_str(p, "id")?)?),
        other => Err(format!("unknown method '{other}'")),
    }
}

/// Folder of a project's repository for a Git command: the project folder, or
/// `path` when it is the project folder or one of its worktrees.
fn project_repo(core: &Arc<AppCore>, p: &Value) -> Result<PathBuf, String> {
    let pr = core.workspace.git_project(&p_str(p, "project_id")?)?;
    let root = PathBuf::from(&pr.path);
    match p_opt(p, "path").filter(|x| !x.trim().is_empty()) {
        None => Ok(root),
        Some(path) => {
            if git::path_within(&path, &pr.path) {
                return Ok(PathBuf::from(path));
            }
            let wts = git::list_worktrees(&root, false).unwrap_or_default();
            if wts.iter().any(|w| git::path_within(&path, &w.path)) {
                return Ok(PathBuf::from(path));
            }
            Err("프로젝트 폴더나 그 Worktree가 아닙니다".into())
        }
    }
}

fn p_list(p: &Value, k: &str) -> Vec<String> {
    p.get(k)
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .take(1000)
                .collect()
        })
        .unwrap_or_default()
}

/// Git operations started by the user in the project screen (`git_ops`).
fn git_dispatch(core: &Arc<AppCore>, method: &str, p: &Value) -> Result<Value, String> {
    use crate::workspace::git_ops;
    let dir = project_repo(core, p)?;
    let flag = |k: &str| p.get(k).and_then(Value::as_bool).unwrap_or(false);
    match method {
        "repo_overview" => to_value(git_ops::overview(&dir)),
        "git_add_remote" => {
            git_ops::add_remote(&dir, &p_str(p, "name")?, &p_str(p, "url")?)?;
            Ok(Value::Null)
        }
        "git_set_remote_url" => {
            git_ops::set_remote_url(&dir, &p_str(p, "name")?, &p_str(p, "url")?)?;
            Ok(Value::Null)
        }
        "git_check_remote" => {
            Ok(json!({"heads": git_ops::check_remote(&dir, &p_str(p, "name")?)?}))
        }
        "git_fetch" => Ok(json!(git_ops::fetch(&dir, &p_str(p, "remote")?)?)),
        "git_create_branch" => {
            git_ops::create_branch(
                &dir,
                &p_str(p, "name")?,
                p_opt(p, "base").as_deref(),
                flag("switch"),
            )?;
            Ok(Value::Null)
        }
        "git_switch_branch" => {
            git_ops::switch_branch(&dir, &p_str(p, "name")?)?;
            Ok(Value::Null)
        }
        "git_stage" => {
            git_ops::stage(&dir, &p_list(p, "files"))?;
            Ok(Value::Null)
        }
        "git_unstage" => {
            git_ops::unstage(&dir, &p_list(p, "files"))?;
            Ok(Value::Null)
        }
        "git_diff" => to_value(git_ops::diff(
            &dir,
            flag("cached"),
            p_opt(p, "file").as_deref(),
        )?),
        "git_commit" => Ok(json!(git_ops::commit(&dir, &p_str(p, "message")?)?)),
        "git_pull" => Ok(json!(git_ops::pull(
            &dir,
            &p_str(p, "remote")?,
            &p_str(p, "branch")?,
            p_opt(p, "mode").as_deref().unwrap_or("ff-only"),
        )?)),
        "git_push" => Ok(json!(git_ops::push(
            &dir,
            &p_str(p, "remote")?,
            &p_str(p, "branch")?,
            flag("set_upstream"),
        )?)),
        "git_abort" => Ok(json!(git_ops::abort_operation(&dir)?)),
        "merge_preview" => to_value(git_ops::merge_preview(
            &dir,
            &p_str(p, "branch")?,
            &p_str(p, "target")?,
        )?),
        "merge_branch" => {
            // Explicit confirmation from the UI after the preview.
            if p.get("confirm").and_then(Value::as_bool) != Some(true) {
                return Err("통합 확인(confirm=true)이 필요합니다".into());
            }
            Ok(json!(git_ops::merge_branch(
                &dir,
                &p_str(p, "branch")?,
                &p_str(p, "target")?
            )?))
        }
        other => Err(format!("unknown method '{other}'")),
    }
}

fn safe_name(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .take(64)
        .collect()
}

#[derive(Debug, Clone, Serialize)]
pub struct WorktreeSession {
    pub id: String,
    pub name: String,
    pub state: String,
    pub agent: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct WorktreeView {
    #[serde(flatten)]
    pub worktree: git::WorktreeInfo,
    /// Live sessions whose working directory is in this worktree.
    pub sessions: Vec<WorktreeSession>,
    /// Two or more live sessions (at least one AI agent) share this worktree.
    pub conflict: bool,
}

/// Attach live sessions to the worktree containing their cwd (most specific
/// worktree wins, since linked worktrees may be nested in the main one).
pub fn worktrees_with_sessions(
    list: Vec<git::WorktreeInfo>,
    sessions: &[crate::core::session::SessionSnapshot],
) -> Vec<WorktreeView> {
    let mut views: Vec<WorktreeView> = list
        .into_iter()
        .map(|w| WorktreeView {
            worktree: w,
            sessions: vec![],
            conflict: false,
        })
        .collect();
    for x in sessions.iter().filter(|x| x.live) {
        let Some(cwd) = x.cwd.as_deref() else {
            continue;
        };
        if let Some(v) = views
            .iter_mut()
            .filter(|v| git::path_within(cwd, &v.worktree.path))
            .max_by_key(|v| v.worktree.path.len())
        {
            v.sessions.push(WorktreeSession {
                id: x.id.clone(),
                name: x.name.clone(),
                state: x.state.as_str().to_string(),
                agent: x.agent.clone(),
            });
        }
    }
    for v in views.iter_mut() {
        v.conflict = v.sessions.len() >= 2 && v.sessions.iter().any(|s| s.agent.is_some());
    }
    views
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
