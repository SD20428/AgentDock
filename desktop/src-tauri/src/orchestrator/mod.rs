//! Project-centred AI work: a manager AI per project, placed agent
//! definitions, a task tree, run attempts and result delivery.
//!
//! Flow: the user sends a goal → it becomes a `Delivery` (inbox) → the pump
//! starts a manager turn (a real runtime process, see `runtime`) → the
//! manager calls the AgentDock MCP tools (`tools`, through `agentdock mcp` and
//! the supervisor RPC) to create tasks → the pump starts each task as a run in
//! its own worktree → the worker reports its result → when the run ends the
//! result (AI report + what AgentDock collected) is put into the inbox exactly
//! once → the next manager turn receives it and follows up.
//!
//! Everything is persisted (v4 tables) and only the pump changes run / task
//! status, under one lock. Nothing is started by opening a screen: runs start
//! from user actions or from the inbox. After a supervisor restart, runs whose
//! process is gone become `unknown` (never re-run automatically).

pub mod model;
pub mod prompts;
pub mod runtime;
pub mod tools;

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock, Weak};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::assets::{content_hash, AgentAsset};
use crate::core::event::{now_rfc3339, types};
use crate::core::event_bus::{BusMessage, EventBus};
use crate::core::session::{SessionManager, SessionSnapshot, SessionSpec};
use crate::core::state::SessionState;
use crate::storage::{Project, StorageManager};
use crate::workspace::{git, git_ops, is_host_path};
use model::*;

/// Where runs keep their files and how the MCP server is started.
#[derive(Debug, Clone)]
pub struct OrchEnv {
    pub exe: PathBuf,
    pub data_dir: PathBuf,
}

pub struct Orchestrator {
    storage: Arc<StorageManager>,
    sessions: SessionManager,
    bus: EventBus,
    env: RwLock<Option<OrchEnv>>,
    /// Serialises every mutation and the pump.
    lock: Mutex<()>,
    clones: Mutex<HashMap<String, Arc<git_ops::CloneJob>>>,
    /// Active (starting / running) run ids per project, so the 700 ms pump
    /// does not read the whole run history. Built once per project from the
    /// store, then kept current by `save_run` (the only writer of run status).
    active: Mutex<HashMap<String, HashSet<String>>>,
}

const BUDGET_HOLD: &str = "프로젝트 예산에 도달했습니다";

fn new_id() -> String {
    uuid::Uuid::new_v4().to_string()
}

fn short(id: &str) -> &str {
    &id[..id.len().min(8)]
}

fn slug(s: &str) -> String {
    let mut out = String::new();
    for c in s.chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
        } else if !out.ends_with('-') && !out.is_empty() {
            out.push('-');
        }
        if out.len() >= 24 {
            break;
        }
    }
    let t = out.trim_matches('-').to_string();
    if t.is_empty() {
        "task".into()
    } else {
        t
    }
}

fn clean(s: Option<&str>, max: usize) -> String {
    let s = s.unwrap_or("").trim();
    s.chars().take(max).collect()
}

/// Input for a new placement (manager or worker).
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(default)]
pub struct PlacementInput {
    pub role: Option<String>,
    pub asset_id: Option<String>,
    pub name: Option<String>,
    pub role_description: Option<String>,
    pub instructions: Option<String>,
    pub runtime: Option<String>,
    pub model: Option<String>,
    pub work_path: Option<String>,
    pub allowed_tools: Option<Vec<String>>,
    pub permission_mode: Option<String>,
    pub tool_asset_ids: Option<Vec<String>>,
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(default)]
pub struct TaskInput {
    pub title: Option<String>,
    pub instructions: Option<String>,
    pub acceptance: Option<String>,
    pub constraints: Option<String>,
    pub placement_id: Option<String>,
    pub parent_task_id: Option<String>,
    pub depends_on: Option<Vec<String>>,
    pub isolation: Option<String>,
    pub base_ref: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(default)]
pub struct CreateProjectInput {
    pub name: String,
    pub description: String,
    pub path: String,
    pub environment: Option<String>,
    pub wsl_distro: Option<String>,
    /// existing | clone | init | none
    pub repo_mode: String,
    pub remote_url: Option<String>,
    pub branch: Option<String>,
    pub default_runtime: Option<String>,
    pub default_model: Option<String>,
    pub manager: Option<PlacementInput>,
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(default)]
pub struct ProjectPatch {
    pub name: Option<String>,
    pub description: Option<String>,
    pub default_runtime: Option<String>,
    pub default_model: Option<String>,
    pub policy: Option<Policy>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Board {
    pub project: Project,
    pub placements: Vec<Placement>,
    pub tasks: Vec<Task>,
    pub runs: Vec<Run>,
    pub inbox: Vec<Delivery>,
    pub runtimes: Vec<runtime::RuntimeSupport>,
    pub manager_busy: bool,
    pub git_root: Option<String>,
    /// Older runs left out of this view (`board_view(.., full: false)`).
    pub omitted_runs: usize,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct CancelReport {
    pub cancelled: Vec<String>,
    pub stopped_runs: Vec<String>,
    pub kept: Vec<String>,
    pub already_finished: Vec<String>,
}

impl Orchestrator {
    pub fn new(storage: Arc<StorageManager>, sessions: SessionManager, bus: EventBus) -> Self {
        Self {
            storage,
            sessions,
            bus,
            env: RwLock::new(None),
            lock: Mutex::new(()),
            clones: Mutex::new(HashMap::new()),
            active: Mutex::new(HashMap::new()),
        }
    }

    pub fn set_env(&self, env: OrchEnv) {
        *self.env.write().unwrap() = Some(env);
    }

    fn env(&self) -> Result<OrchEnv, String> {
        self.env
            .read()
            .unwrap()
            .clone()
            .ok_or_else(|| "orchestrator is not started (no supervisor environment)".into())
    }

    /// Pump on a dedicated thread (every 700 ms). Holds only a weak reference.
    pub fn start(self: &Arc<Self>, env: OrchEnv) {
        self.set_env(env);
        let weak: Weak<Self> = Arc::downgrade(self);
        std::thread::Builder::new()
            .name("agentdock-orchestrator".into())
            .spawn(move || loop {
                let Some(o) = weak.upgrade() else { break };
                o.pump();
                drop(o);
                std::thread::sleep(Duration::from_millis(700));
            })
            .expect("spawn orchestrator thread");
    }

    fn notify(&self, project_id: &str) {
        self.bus
            .publish(BusMessage::Orchestration(json!({"project_id": project_id})));
    }

    // ------------------------------------------------------------ persistence

    fn load<T: serde::de::DeserializeOwned>(
        &self,
        table: &str,
        id: &str,
    ) -> Result<Option<T>, String> {
        Ok(self
            .storage
            .get_doc(table, id)
            .map_err(|e| e.to_string())?
            .and_then(|d| serde_json::from_str(&d).ok()))
    }

    pub(crate) fn list<T: serde::de::DeserializeOwned>(
        &self,
        table: &str,
        project_id: Option<&str>,
    ) -> Result<Vec<T>, String> {
        Ok(self
            .storage
            .list_docs(table, project_id)
            .map_err(|e| e.to_string())?
            .into_iter()
            .filter_map(|d| serde_json::from_str(&d).ok())
            .collect())
    }

    fn save<T: Serialize>(
        &self,
        table: &str,
        id: &str,
        project_id: &str,
        v: &T,
    ) -> Result<(), String> {
        let data = serde_json::to_string(v).map_err(|e| e.to_string())?;
        self.storage
            .put_doc(table, id, project_id, &data)
            .map_err(|e| e.to_string())
    }

    pub fn project(&self, id: &str) -> Result<Project, String> {
        self.storage
            .list_projects()
            .map_err(|e| e.to_string())?
            .into_iter()
            .find(|p| p.id == id)
            .ok_or_else(|| format!("프로젝트를 찾을 수 없습니다: {id}"))
    }

    fn save_config(&self, p: &Project) -> Result<(), String> {
        self.storage
            .set_project_config(
                &p.id,
                &serde_json::to_string(&p.config).map_err(|e| e.to_string())?,
            )
            .map_err(|e| e.to_string())
            .map(|_| ())
    }

    pub fn placement(&self, id: &str) -> Result<Placement, String> {
        self.load("placements", id)?
            .ok_or_else(|| format!("배치를 찾을 수 없습니다: {id}"))
    }

    pub fn task(&self, id: &str) -> Result<Task, String> {
        self.load("tasks", id)?
            .ok_or_else(|| format!("작업을 찾을 수 없습니다: {id}"))
    }

    pub fn run(&self, id: &str) -> Result<Run, String> {
        self.load("runs", id)?
            .ok_or_else(|| format!("실행을 찾을 수 없습니다: {id}"))
    }

    fn save_task(&self, t: &mut Task) -> Result<(), String> {
        t.updated_at = now_rfc3339();
        self.save("tasks", &t.id.clone(), &t.project_id.clone(), t)
    }

    pub(crate) fn save_run(&self, r: &Run) -> Result<(), String> {
        self.save("runs", &r.id, &r.project_id, r)?;
        let mut idx = self.active.lock().unwrap();
        if let Some(set) = idx.get_mut(&r.project_id) {
            if run_status::is_active(&r.status) {
                set.insert(r.id.clone());
            } else {
                set.remove(&r.id);
            }
        }
        Ok(())
    }

    /// Active runs of a project (index; full scan only the first time).
    pub(crate) fn active_runs(&self, project_id: &str) -> Result<Vec<Run>, String> {
        let ids: Vec<String> = {
            let mut idx = self.active.lock().unwrap();
            if !idx.contains_key(project_id) {
                drop(idx);
                let set: HashSet<String> = self
                    .list::<Run>("runs", Some(project_id))?
                    .into_iter()
                    .filter(|r| run_status::is_active(&r.status))
                    .map(|r| r.id)
                    .collect();
                idx = self.active.lock().unwrap();
                idx.entry(project_id.to_string()).or_insert(set);
            }
            idx[project_id].iter().cloned().collect()
        };
        let mut out = vec![];
        for id in ids {
            match self.load::<Run>("runs", &id)? {
                Some(r) if run_status::is_active(&r.status) => out.push(r),
                _ => {
                    // Changed outside `save_run` or deleted: drop from the index.
                    if let Some(set) = self.active.lock().unwrap().get_mut(project_id) {
                        set.remove(&id);
                    }
                }
            }
        }
        out.sort_by(|a, b| a.created_at.cmp(&b.created_at));
        Ok(out)
    }

    fn save_placement(&self, p: &mut Placement) -> Result<(), String> {
        p.updated_at = now_rfc3339();
        self.save("placements", &p.id.clone(), &p.project_id.clone(), p)
    }

    pub(crate) fn deliveries(&self, project_id: &str) -> Result<Vec<Delivery>, String> {
        Ok(self
            .storage
            .list_deliveries(project_id)
            .map_err(|e| e.to_string())?
            .into_iter()
            .filter_map(|(d, by, at)| {
                let mut x: Delivery = serde_json::from_str(&d).ok()?;
                x.consumed_by = by;
                x.consumed_at = at;
                Some(x)
            })
            .collect())
    }

    /// Put an item into the manager's inbox. Idempotent by id.
    fn deliver(&self, d: &Delivery) -> Result<bool, String> {
        let data = serde_json::to_string(d).map_err(|e| e.to_string())?;
        self.storage
            .insert_doc_if_absent("deliveries", &d.id, &d.project_id, &data)
            .map_err(|e| e.to_string())
    }

    // ------------------------------------------------------------ projects

    /// Create a project: connect an existing repository, `git init` a folder,
    /// clone a remote (asynchronous job) or no Git at all.
    pub fn create_project(
        self: &Arc<Self>,
        input: CreateProjectInput,
        workspace: &crate::workspace::WorkspaceManager,
    ) -> Result<Value, String> {
        let mut input = input;
        let (norm_path, env_kind, norm_distro) = crate::workspace::normalize_location(
            &input.path,
            input.environment.as_deref().unwrap_or("windows"),
            input.wsl_distro.clone(),
        )?;
        input.path = norm_path;
        input.wsl_distro = norm_distro;
        let runtime = input
            .default_runtime
            .clone()
            .filter(|r| !r.is_empty())
            .unwrap_or_else(|| "claude_code".into());
        if !RUNTIMES.contains(&runtime.as_str()) {
            return Err(format!("알 수 없는 런타임: {runtime}"));
        }
        let path = input.path.trim().to_string();
        let mut config = ProjectConfig {
            description: clean(Some(&input.description), 2000),
            default_runtime: runtime,
            default_model: input.default_model.clone().filter(|m| !m.trim().is_empty()),
            repo_mode: input.repo_mode.clone(),
            ..Default::default()
        };
        let host = is_host_path(&path);
        match input.repo_mode.as_str() {
            "existing" => {
                if host && git::toplevel(Path::new(&path)).is_err() {
                    return Err("Git 저장소가 아닙니다. 'Git 없이' 또는 'init'을 선택하세요".into());
                }
            }
            "init" => {
                if !host {
                    return Err(
                        "WSL 내부 경로에서는 init을 지원하지 않습니다 (Windows 경로를 사용하세요)"
                            .into(),
                    );
                }
                git_ops::init(Path::new(&path), input.branch.as_deref())?;
            }
            "none" => {
                if host && !Path::new(&path).is_dir() {
                    std::fs::create_dir_all(&path)
                        .map_err(|e| format!("폴더를 만들 수 없습니다: {e}"))?;
                }
            }
            "clone" => {
                if !host {
                    return Err("WSL 내부 경로로의 clone은 지원하지 않습니다".into());
                }
                let url = input.remote_url.clone().unwrap_or_default();
                git_ops::validate_remote_url(&url)?;
                config.remote_url = Some(git_ops::mask_url(&url));
                // Validate the registration before cloning (name, duplicate path).
                if input.name.trim().is_empty() {
                    return Err("프로젝트 이름은 1~80자여야 합니다".into());
                }
                let me = self.clone();
                let ws_storage = self.storage.clone();
                let (name, distro, manager) = (
                    input.name.clone(),
                    input.wsl_distro.clone(),
                    input.manager.clone(),
                );
                let p2 = path.clone();
                let job = git_ops::start_clone(
                    &url,
                    Path::new(&path),
                    Box::new(move || {
                        let ws = crate::workspace::WorkspaceManager::new(ws_storage);
                        let mut p = ws.register(&name, &p2, &env_kind, distro)?;
                        p.config = config;
                        me.save_config(&p)?;
                        if let Some(m) = manager {
                            me.set_manager(&p.id, m, false)?;
                        }
                        Ok(p.id)
                    }),
                )?;
                let view = job.view();
                self.clones.lock().unwrap().insert(view.id.clone(), job);
                return Ok(json!({"project": Value::Null, "clone_job": view}));
            }
            other => return Err(format!("알 수 없는 저장소 연결 방식: {other}")),
        }
        let mut p = workspace.register(&input.name, &path, &env_kind, input.wsl_distro.clone())?;
        p.config = config;
        self.save_config(&p)?;
        if let Some(m) = input.manager {
            self.set_manager(&p.id, m, false)?;
        }
        Ok(json!({"project": self.project(&p.id)?, "clone_job": Value::Null}))
    }

    pub fn clone_job(&self, id: &str) -> Result<git_ops::CloneJobView, String> {
        self.clones
            .lock()
            .unwrap()
            .get(id)
            .map(|j| j.view())
            .ok_or_else(|| "clone 작업을 찾을 수 없습니다".into())
    }

    pub fn cancel_clone(&self, id: &str) -> Result<(), String> {
        let j = self
            .clones
            .lock()
            .unwrap()
            .get(id)
            .cloned()
            .ok_or("clone 작업을 찾을 수 없습니다")?;
        j.cancel();
        Ok(())
    }

    pub fn update_project(&self, id: &str, patch: ProjectPatch) -> Result<Project, String> {
        let _g = self.lock.lock().unwrap();
        let mut p = self.project(id)?;
        if let Some(n) = patch.name {
            let n = n.trim();
            if n.is_empty() || n.chars().count() > 80 {
                return Err("프로젝트 이름은 1~80자여야 합니다".into());
            }
            self.storage
                .rename_project(id, n)
                .map_err(|e| e.to_string())?;
        }
        if let Some(d) = patch.description {
            p.config.description = clean(Some(&d), 2000);
        }
        if let Some(r) = patch.default_runtime {
            if !RUNTIMES.contains(&r.as_str()) {
                return Err(format!("알 수 없는 런타임: {r}"));
            }
            p.config.default_runtime = r;
        }
        if let Some(m) = patch.default_model {
            p.config.default_model = Some(m.trim().to_string()).filter(|m| !m.is_empty());
        }
        if let Some(pol) = patch.policy {
            p.config.policy = pol.validated()?;
        }
        self.save_config(&p)?;
        self.notify(id);
        self.project(id)
    }

    /// Connect Git later: `git init` in the project folder (+ optional remote).
    pub fn connect_git(
        &self,
        id: &str,
        branch: Option<&str>,
        remote_url: Option<&str>,
    ) -> Result<Project, String> {
        let _g = self.lock.lock().unwrap();
        let mut p = self.project(id)?;
        if !is_host_path(&p.path) {
            return Err("WSL 내부 경로 프로젝트의 Git 기능은 지원하지 않습니다".into());
        }
        let dir = PathBuf::from(&p.path);
        if git::toplevel(&dir).is_err() {
            git_ops::init(&dir, branch)?;
            p.config.repo_mode = "init".into();
        }
        if let Some(u) = remote_url.map(str::trim).filter(|u| !u.is_empty()) {
            git_ops::add_remote(&dir, "origin", u)?;
            p.config.remote_url = Some(git_ops::mask_url(u));
        }
        self.save_config(&p)?;
        self.notify(id);
        Ok(p)
    }

    /// Before a project is unregistered: stop its active runs. Its history
    /// (placements, tasks, runs) stays in the database; nothing on disk is deleted.
    pub fn stop_project_runs(&self, id: &str) -> Result<usize, String> {
        let _g = self.lock.lock().unwrap();
        let mut n = 0;
        for r in self.list::<Run>("runs", Some(id))? {
            if run_status::is_active(&r.status)
                && self.stop_run_locked(&r.id, "프로젝트 등록 해제")?
            {
                n += 1;
            }
        }
        Ok(n)
    }

    /// Record the stop request on the run, then kill its process. Returns
    /// whether a stop signal was sent. The record comes first so that a
    /// finalisation racing with the exit still sees it (`finalize_run`).
    fn stop_run_locked(&self, run_id: &str, reason: &str) -> Result<bool, String> {
        let mut r = self.run(run_id)?;
        if !run_status::is_active(&r.status) {
            return Ok(false);
        }
        let Some(sid) = r.session_id.clone() else {
            return Ok(false);
        };
        if r.stop_requested_at.is_none() {
            r.stop_requested_at = Some(now_rfc3339());
            r.stop_reason = Some(reason.to_string());
            self.save_run(&r)?;
        }
        Ok(self.sessions.stop(&sid).is_ok())
    }

    // ------------------------------------------------------------ placements

    fn asset(&self, id: &str) -> Result<AgentAsset, String> {
        self.storage
            .get_asset(id)
            .map_err(|e| e.to_string())?
            .ok_or_else(|| format!("보관함 정의를 찾을 수 없습니다: {id}"))
    }

    fn build_placement(
        &self,
        project: &Project,
        role: &str,
        input: PlacementInput,
        base: Option<Placement>,
    ) -> Result<Placement, String> {
        let now = now_rfc3339();
        let mut p = base.unwrap_or_else(|| Placement {
            id: new_id(),
            project_id: project.id.clone(),
            role: role.into(),
            runtime: project.config.default_runtime.clone(),
            model: project.config.default_model.clone(),
            created_at: now.clone(),
            ..Default::default()
        });
        if let Some(aid) = input.asset_id.clone().filter(|a| !a.is_empty()) {
            let a = self.asset(&aid)?;
            if a.kind != "agent" {
                return Err(
                    "도구 자산은 에이전트로 배치할 수 없습니다 — 배치의 '도구'에 연결하세요".into(),
                );
            }
            p.asset_id = Some(a.id.clone());
            if input.name.is_none() {
                p.name = a.name.clone();
            }
            if input.role_description.is_none() && p.role_description.is_empty() {
                p.role_description = a.description.clone();
            }
            if input.runtime.is_none() && RUNTIMES.contains(&a.runtime.as_str()) {
                p.runtime = a.runtime.clone();
            }
            // Claude Code sub-agent front matter: tools / model as defaults.
            if a.format == "claude_agent_md" {
                let (fm, _) = runtime::split_front_matter(&a.content);
                for (k, v) in fm {
                    if k == "tools" && input.allowed_tools.is_none() && p.allowed_tools.is_empty() {
                        p.allowed_tools = v
                            .split(',')
                            .map(|x| x.trim().to_string())
                            .filter(|x| !x.is_empty())
                            .collect();
                    }
                    if k == "model" && input.model.is_none() && !v.is_empty() && v != "inherit" {
                        p.model = Some(v);
                    }
                }
            }
        }
        if let Some(n) = input.name {
            p.name = clean(Some(&n), 80);
        }
        if p.name.is_empty() {
            p.name = if role == "manager" {
                "메인 관리 AI".into()
            } else {
                "작업자".into()
            };
        }
        if let Some(r) = input.role_description {
            p.role_description = clean(Some(&r), 1000);
        }
        if let Some(i) = input.instructions {
            p.instructions = clean(Some(&i), 20_000);
        }
        if let Some(r) = input.runtime.filter(|r| !r.is_empty()) {
            if !RUNTIMES.contains(&r.as_str()) {
                return Err(format!(
                    "실행 런타임이 아닙니다: {r} (Claude Code 또는 Codex)"
                ));
            }
            if r != p.runtime && input.permission_mode.is_none() {
                // Modes differ per runtime: fall back to the new runtime's default.
                p.permission_mode.clear();
            }
            p.runtime = r;
        }
        if let Some(m) = input.model {
            p.model = Some(m.trim().to_string()).filter(|m| !m.is_empty());
        }
        if let Some(w) = input.work_path {
            let w = w.trim();
            p.work_path =
                if w.is_empty() {
                    None
                } else {
                    Some(git_ops::valid_rel_path(w).map_err(|_| {
                        "작업 경로는 작업 트리 안의 상대 경로여야 합니다".to_string()
                    })?)
                };
        }
        if let Some(t) = input.allowed_tools {
            p.allowed_tools = t
                .into_iter()
                .map(|x| x.trim().to_string())
                .filter(|x| !x.is_empty())
                .take(50)
                .collect();
        }
        if let Some(m) = input.permission_mode {
            p.permission_mode = m;
        }
        if let Some(ids) = input.tool_asset_ids {
            for id in &ids {
                let a = self.asset(id)?;
                if a.kind != "tool" {
                    return Err(format!("'{}'은 도구 자산이 아닙니다", a.name));
                }
            }
            p.tool_asset_ids = ids;
        }
        // Defaults per role.
        if role == "manager" {
            if p.allowed_tools.is_empty() {
                p.allowed_tools = vec!["Read".into(), "Glob".into(), "Grep".into()];
            }
            if p.permission_mode.is_empty() {
                p.permission_mode = if p.runtime == "codex" {
                    "read-only".into()
                } else {
                    "dontAsk".into()
                };
            }
        } else {
            if p.allowed_tools.is_empty() {
                p.allowed_tools = ["Read", "Glob", "Grep", "Edit", "Write", "Bash"]
                    .iter()
                    .map(|s| s.to_string())
                    .collect();
            }
            if p.permission_mode.is_empty() {
                p.permission_mode = if p.runtime == "codex" {
                    "workspace-write".into()
                } else {
                    "acceptEdits".into()
                };
            }
        }
        let sup = runtime::support(&p.runtime);
        if !sup.permission_modes.contains(&p.permission_mode.as_str()) {
            return Err(format!(
                "{}에서 지원하지 않는 권한 모드입니다: {} (가능: {})",
                sup.label,
                p.permission_mode,
                sup.permission_modes.join(", ")
            ));
        }
        p.role = role.into();
        p.updated_at = now;
        Ok(p)
    }

    pub fn create_placement(
        &self,
        project_id: &str,
        input: PlacementInput,
    ) -> Result<Placement, String> {
        let role = input.role.clone().unwrap_or_else(|| "worker".into());
        if role == "manager" {
            return self.set_manager(project_id, input, false).map(|(p, _)| p);
        }
        let _g = self.lock.lock().unwrap();
        let project = self.project(project_id)?;
        let mut p = self.build_placement(&project, "worker", input, None)?;
        self.save_placement(&mut p)?;
        self.notify(project_id);
        Ok(p)
    }

    pub fn update_placement(&self, id: &str, input: PlacementInput) -> Result<Placement, String> {
        let _g = self.lock.lock().unwrap();
        let cur = self.placement(id)?;
        if cur.retired_at.is_some() {
            return Err("교체·해제된 배치는 수정할 수 없습니다 (이력 보존)".into());
        }
        let project = self.project(&cur.project_id)?;
        let role = cur.role.clone();
        let mut p = self.build_placement(
            &project,
            &role,
            PlacementInput {
                asset_id: None,
                ..input
            },
            Some(cur),
        )?;
        self.save_placement(&mut p)?;
        self.notify(&p.project_id);
        Ok(p)
    }

    /// Remove a worker from new work. Its history (tasks, runs) is kept.
    pub fn retire_placement(&self, id: &str) -> Result<Placement, String> {
        let _g = self.lock.lock().unwrap();
        let mut p = self.placement(id)?;
        if p.role == "manager" {
            return Err("관리 AI는 해제 대신 교체하세요".into());
        }
        p.retired_at = Some(now_rfc3339());
        self.save_placement(&mut p)?;
        self.notify(&p.project_id);
        Ok(p)
    }

    /// Set or replace the project's manager AI. The previous manager is kept
    /// (retired) with its history; an active turn of it keeps running unless
    /// `stop_active`, and its outputs are still processed. Returns the new
    /// placement and a description of what happened to the active turn.
    pub fn set_manager(
        &self,
        project_id: &str,
        input: PlacementInput,
        stop_active: bool,
    ) -> Result<(Placement, String), String> {
        let _g = self.lock.lock().unwrap();
        let mut project = self.project(project_id)?;
        let mut p = self.build_placement(&project, "manager", input, None)?;
        let mut note = "새 관리 AI를 지정했습니다.".to_string();
        if let Some(old_id) = project.config.manager_placement_id.clone() {
            if let Ok(mut old) = self.placement(&old_id) {
                old.retired_at = Some(now_rfc3339());
                old.replaced_by = Some(p.id.clone());
                self.save_placement(&mut old)?;
                let active: Vec<Run> = self
                    .list::<Run>("runs", Some(project_id))?
                    .into_iter()
                    .filter(|r| r.placement_id == old_id && run_status::is_active(&r.status))
                    .collect();
                note = if active.is_empty() {
                    format!(
                        "관리 AI \"{}\"를 교체했습니다. 이전 이력은 보존됩니다.",
                        old.name
                    )
                } else if stop_active {
                    for r in &active {
                        let _ = self.stop_run_locked(&r.id, "관리 AI 교체");
                    }
                    format!("관리 AI \"{}\"를 교체하고 진행 중인 턴 {}개를 중지했습니다 (처리 전 전달 항목은 새 관리 AI에게 다시 전달됩니다).", old.name, active.len())
                } else {
                    format!("관리 AI \"{}\"를 교체했습니다. 진행 중인 턴 {}개는 끝까지 실행되고 그 결과(위임 작업 포함)는 유지되며, 이후 턴은 새 관리 AI가 처리합니다.", old.name, active.len())
                };
            }
        }
        self.save_placement(&mut p)?;
        project.config.manager_placement_id = Some(p.id.clone());
        project.config.manager_hold = None;
        self.save_config(&project)?;
        self.notify(project_id);
        Ok((p, note))
    }

    // ------------------------------------------------------------ tasks

    fn generic_worker(&self, project: &Project) -> Result<Placement, String> {
        if let Some(p) = self
            .list::<Placement>("placements", Some(&project.id))?
            .into_iter()
            .find(|p| {
                p.generic && p.retired_at.is_none() && p.runtime == project.config.default_runtime
            })
        {
            return Ok(p);
        }
        let mut p = self.build_placement(
            project,
            "worker",
            PlacementInput {
                name: Some("범용 작업자".into()),
                role_description: Some(
                    "관리 AI가 배치된 작업자 없이 위임한 일반 작업을 수행합니다.".into(),
                ),
                ..Default::default()
            },
            None,
        )?;
        p.generic = true;
        self.save_placement(&mut p)?;
        Ok(p)
    }

    /// Parent chain and dependency graph checks for a (new or changed) task.
    fn check_graph(&self, all: &[Task], t: &Task) -> Result<(), String> {
        let by_id: HashMap<&str, &Task> = all.iter().map(|x| (x.id.as_str(), x)).collect();
        // Parent chain must not reach the task itself.
        let mut seen = HashSet::new();
        let mut cur = t.parent_task_id.clone();
        while let Some(pid) = cur {
            if pid == t.id || !seen.insert(pid.clone()) {
                return Err("순환 부모 관계는 만들 수 없습니다".into());
            }
            let parent = by_id
                .get(pid.as_str())
                .ok_or_else(|| format!("상위 작업을 찾을 수 없습니다: {pid}"))?;
            if parent.project_id != t.project_id {
                return Err("다른 프로젝트의 작업은 상위로 지정할 수 없습니다".into());
            }
            cur = parent.parent_task_id.clone();
        }
        // Dependencies: DFS over depends_on, starting from t's deps, must not reach t.
        let mut stack: Vec<String> = t.depends_on.clone();
        let mut visited = HashSet::new();
        while let Some(d) = stack.pop() {
            if d == t.id {
                return Err("순환 의존성은 만들 수 없습니다".into());
            }
            if !visited.insert(d.clone()) {
                continue;
            }
            let dep = by_id
                .get(d.as_str())
                .ok_or_else(|| format!("선행 작업을 찾을 수 없습니다: {d}"))?;
            if dep.project_id != t.project_id {
                return Err("다른 프로젝트의 작업에는 의존할 수 없습니다".into());
            }
            stack.extend(dep.depends_on.iter().cloned());
        }
        Ok(())
    }

    /// Create a task. `creator` is the run that asked for it (manager/worker
    /// delegation) or None (the user). Both use the same task/run model.
    pub fn create_task(
        &self,
        project_id: &str,
        input: TaskInput,
        creator: Option<&Run>,
    ) -> Result<Task, String> {
        let _g = self.lock.lock().unwrap();
        self.create_task_locked(project_id, input, creator)
    }

    fn create_task_locked(
        &self,
        project_id: &str,
        input: TaskInput,
        creator: Option<&Run>,
    ) -> Result<Task, String> {
        let project = self.project(project_id)?;
        let policy = &project.config.policy;
        let title = clean(input.title.as_deref(), 200);
        let instructions = clean(input.instructions.as_deref(), 20_000);
        if title.is_empty() || instructions.is_empty() {
            return Err("작업 제목과 지시 내용이 필요합니다".into());
        }
        let all: Vec<Task> = self.list("tasks", Some(project_id))?;
        let created_by = match creator {
            None => "user",
            Some(r) if r.kind == "manager_turn" => "manager",
            Some(_) => "agent",
        };
        // Duplicate tool call → the same task.
        let dedupe_key =
            creator.map(|r| content_hash(&format!("{}\n{}\n{}", r.id, title, instructions)));
        if let Some(k) = &dedupe_key {
            if let Some(t) = all.iter().find(|t| t.dedupe_key.as_ref() == Some(k)) {
                return Ok(t.clone());
            }
        }
        let mut parent_id = input.parent_task_id.clone().filter(|p| !p.is_empty());
        if let Some(r) = creator.filter(|r| r.kind == "task") {
            // A worker's sub-task always hangs under the worker's own task.
            parent_id = r.task_id.clone();
        }
        let depth = match parent_id.as_deref() {
            Some(pid) => all
                .iter()
                .find(|t| t.id == pid)
                .map(|t| t.depth + 1)
                .ok_or_else(|| format!("상위 작업을 찾을 수 없습니다: {pid}"))?,
            None => 1,
        };
        if let Some(r) = creator {
            if policy.auto_delegate == "off" {
                return Err("이 프로젝트는 AI의 자동 위임이 꺼져 있습니다 — ask_user로 사용자에게 요청하세요".into());
            }
            if depth > policy.max_depth {
                return Err(format!("최대 위임 깊이({})를 넘습니다", policy.max_depth));
            }
            if r.created_tasks.len() as u32 >= policy.max_tasks_per_turn {
                return Err(format!(
                    "이 실행에서 만들 수 있는 작업 수({})를 넘었습니다",
                    policy.max_tasks_per_turn
                ));
            }
        }
        let placement = match input.placement_id.as_deref().filter(|p| !p.is_empty()) {
            Some("generic") => {
                if creator.is_some() && !policy.allow_generic_worker {
                    return Err(
                        "배치된 작업자에게만 위임할 수 있습니다 (list_assignees 참고)".into(),
                    );
                }
                Some(self.generic_worker(&project)?)
            }
            Some(pid) => {
                let placements: Vec<Placement> = self.list("placements", Some(project_id))?;
                let p = placements
                    .iter()
                    .find(|p| p.id == pid || p.name == pid)
                    .cloned()
                    .ok_or_else(|| format!("작업자를 찾을 수 없습니다: {pid}"))?;
                if p.retired_at.is_some() {
                    return Err(format!("'{}'는 해제된 배치입니다", p.name));
                }
                if p.role == "manager" {
                    return Err(
                        "관리 AI에게 작업을 할당할 수 없습니다 — 작업자를 지정하세요".into(),
                    );
                }
                Some(p)
            }
            None if creator.is_some() => {
                if !policy.allow_generic_worker {
                    return Err("assignee가 필요합니다 (list_assignees 참고)".into());
                }
                Some(self.generic_worker(&project)?)
            }
            None => None,
        };
        let isolation = input
            .isolation
            .clone()
            .filter(|i| !i.is_empty())
            .unwrap_or_else(|| policy.default_isolation.clone());
        if !["worktree", "shared"].contains(&isolation.as_str()) {
            return Err(format!("알 수 없는 격리 방식: {isolation}"));
        }
        let now = now_rfc3339();
        let mut t = Task {
            id: new_id(),
            project_id: project_id.into(),
            parent_task_id: parent_id,
            depends_on: input
                .depends_on
                .clone()
                .unwrap_or_default()
                .into_iter()
                .filter(|d| !d.is_empty())
                .collect(),
            placement_id: placement.as_ref().map(|p| p.id.clone()),
            title,
            instructions,
            acceptance: clean(input.acceptance.as_deref(), 5000),
            constraints: clean(input.constraints.as_deref(), 5000),
            status: if creator.is_some() && policy.auto_delegate == "approve" {
                task_status::NEEDS_APPROVAL.into()
            } else {
                task_status::PENDING.into()
            },
            status_reason: if placement.is_none() {
                "담당 작업자 미지정".into()
            } else {
                String::new()
            },
            created_by: created_by.into(),
            created_by_run: creator.map(|r| r.id.clone()),
            isolation,
            base_ref: input.base_ref.clone().filter(|b| !b.trim().is_empty()),
            depth,
            dedupe_key,
            created_at: now.clone(),
            updated_at: now,
            ..Default::default()
        };
        self.check_graph(&all, &t)?;
        self.save_task(&mut t)?;
        if let Some(r) = creator {
            let mut r = self.run(&r.id)?;
            r.created_tasks.push(t.id.clone());
            self.save_run(&r)?;
        }
        self.notify(project_id);
        Ok(t)
    }

    /// Assign / reassign a task that has not started yet (user).
    pub fn assign_task(&self, id: &str, placement_id: &str) -> Result<Task, String> {
        let _g = self.lock.lock().unwrap();
        let mut t = self.task(id)?;
        if !matches!(
            t.status.as_str(),
            task_status::PENDING
                | task_status::NEEDS_APPROVAL
                | task_status::BLOCKED
                | task_status::FAILED
                | task_status::UNKNOWN
                | task_status::CANCELLED
        ) {
            return Err("실행 중이거나 완료된 작업의 담당자는 바꿀 수 없습니다".into());
        }
        let p = self.placement(placement_id)?;
        if p.project_id != t.project_id || p.role != "worker" || p.retired_at.is_some() {
            return Err("이 프로젝트의 사용 가능한 작업자가 아닙니다".into());
        }
        t.placement_id = Some(p.id);
        if t.status_reason == "담당 작업자 미지정" {
            t.status_reason.clear();
        }
        self.save_task(&mut t)?;
        self.notify(&t.project_id);
        Ok(t)
    }

    pub fn set_dependencies(&self, id: &str, deps: Vec<String>) -> Result<Task, String> {
        let _g = self.lock.lock().unwrap();
        let mut t = self.task(id)?;
        let all: Vec<Task> = self.list("tasks", Some(&t.project_id))?;
        t.depends_on = deps.into_iter().filter(|d| !d.is_empty()).collect();
        self.check_graph(&all, &t)?;
        self.save_task(&mut t)?;
        self.notify(&t.project_id);
        Ok(t)
    }

    pub fn approve_task(&self, id: &str) -> Result<Task, String> {
        let _g = self.lock.lock().unwrap();
        let mut t = self.task(id)?;
        if t.status != task_status::NEEDS_APPROVAL {
            return Err("승인 대기 중인 작업이 아닙니다".into());
        }
        t.status = task_status::PENDING.into();
        t.status_reason = "사용자 승인".into();
        self.save_task(&mut t)?;
        self.notify(&t.project_id);
        Ok(t)
    }

    /// Cancel a task: stop its active run and apply the project's child
    /// policy to its sub-tasks. Returns what was actually done.
    pub fn cancel_task(&self, id: &str, reason: &str) -> Result<CancelReport, String> {
        let _g = self.lock.lock().unwrap();
        self.cancel_task_locked(id, reason)
    }

    fn cancel_task_locked(&self, id: &str, reason: &str) -> Result<CancelReport, String> {
        let t = self.task(id)?;
        let project = self.project(&t.project_id)?;
        let all: Vec<Task> = self.list("tasks", Some(&t.project_id))?;
        let mut rep = CancelReport::default();
        let mut queue = vec![(t.id.clone(), true)];
        while let Some((tid, is_root)) = queue.pop() {
            let mut x = self.task(&tid)?;
            if task_status::is_terminal(&x.status) {
                rep.already_finished.push(tid.clone());
            } else {
                if let Some(rid) = x.current_run_id.clone() {
                    if self.stop_run_locked(&rid, "작업 취소").unwrap_or(false) {
                        rep.stopped_runs.push(rid.clone());
                    }
                }
                x.status = task_status::CANCELLED.into();
                x.status_reason = if is_root {
                    reason.to_string()
                } else {
                    format!("상위 작업 취소로 취소됨 ({})", short(id))
                };
                x.ended_at = Some(now_rfc3339());
                self.save_task(&mut x)?;
                rep.cancelled.push(tid.clone());
            }
            for c in all
                .iter()
                .filter(|c| c.parent_task_id.as_deref() == Some(tid.as_str()))
            {
                if project.config.policy.child_cancel == "cancel" {
                    queue.push((c.id.clone(), false));
                } else if !task_status::is_terminal(&c.status) {
                    rep.kept.push(c.id.clone());
                }
            }
        }
        if rep.cancelled.len() > 1 || !rep.kept.is_empty() {
            let mut root = self.task(id)?;
            root.status_reason = format!(
                "{} · 하위 작업 취소 {} · 유지 {} · 이미 종료 {}",
                reason,
                rep.cancelled.len().saturating_sub(1),
                rep.kept.len(),
                rep.already_finished.len()
            );
            self.save_task(&mut root)?;
        }
        self.notify(&t.project_id);
        Ok(rep)
    }

    /// Retry: a new attempt (new run) linked to the previous one. `by_manager`
    /// retries are limited by the project policy.
    pub fn retry_task(&self, id: &str, by_manager: bool) -> Result<Task, String> {
        let _g = self.lock.lock().unwrap();
        self.retry_task_locked(id, by_manager, "재시도 요청")
    }

    fn retry_task_locked(&self, id: &str, by_manager: bool, reason: &str) -> Result<Task, String> {
        let mut t = self.task(id)?;
        if !matches!(
            t.status.as_str(),
            task_status::FAILED
                | task_status::CANCELLED
                | task_status::UNKNOWN
                | task_status::NEEDS_INPUT
                | task_status::BLOCKED
        ) {
            return Err(format!("재시도할 수 없는 상태입니다: {}", t.status));
        }
        if let Some(rid) = &t.current_run_id {
            if self
                .run(rid)
                .is_ok_and(|r| run_status::is_active(&r.status))
            {
                return Err("이전 실행이 아직 끝나지 않았습니다".into());
            }
        }
        if by_manager {
            let project = self.project(&t.project_id)?;
            if t.manager_retries >= project.config.policy.max_retries {
                return Err(format!(
                    "관리 AI 재시도 한도({})에 도달했습니다 — 사용자에게 확인하세요",
                    project.config.policy.max_retries
                ));
            }
            t.manager_retries += 1;
        }
        t.status = task_status::PENDING.into();
        t.status_reason = reason.into();
        t.ended_at = None;
        self.save_task(&mut t)?;
        self.notify(&t.project_id);
        Ok(t)
    }

    // ------------------------------------------------------------ manager input

    /// Send a goal / message to the manager AI (queued in its inbox; a turn
    /// starts as soon as the manager is idle).
    pub fn send_message(
        &self,
        project_id: &str,
        text: &str,
        acceptance: &str,
        constraints: &str,
    ) -> Result<Delivery, String> {
        let _g = self.lock.lock().unwrap();
        let mut project = self.project(project_id)?;
        if project.config.manager_placement_id.is_none() {
            return Err("먼저 메인 관리 AI를 지정하세요".into());
        }
        let text = text.trim();
        if text.is_empty() || text.len() > 50_000 {
            return Err("메시지를 입력하세요".into());
        }
        let mut body = text.to_string();
        if !acceptance.trim().is_empty() {
            body.push_str(&format!("\n\n완료 조건:\n{}", acceptance.trim()));
        }
        if !constraints.trim().is_empty() {
            body.push_str(&format!("\n\n제약:\n{}", constraints.trim()));
        }
        let d = Delivery {
            id: format!("msg:{}", new_id()),
            project_id: project_id.into(),
            kind: "message".into(),
            text: body,
            from_user: true,
            created_at: now_rfc3339(),
            ..Default::default()
        };
        self.deliver(&d)?;
        project.config.auto_turns = 0;
        project.config.manager_hold = None;
        self.save_config(&project)?;
        self.notify(project_id);
        Ok(d)
    }

    /// Answer a question an agent asked with `ask_user`.
    pub fn answer_question(
        &self,
        run_id: &str,
        question_id: &str,
        answer: &str,
    ) -> Result<Run, String> {
        let _g = self.lock.lock().unwrap();
        let mut r = self.run(run_id)?;
        let answer = answer.trim();
        if answer.is_empty() {
            return Err("답변을 입력하세요".into());
        }
        let q = r
            .questions
            .iter_mut()
            .find(|q| q.id == question_id)
            .ok_or("질문을 찾을 수 없습니다")?;
        if q.answer.is_some() {
            return Err("이미 답변한 질문입니다".into());
        }
        q.answer = Some(answer.to_string());
        q.answered_at = Some(now_rfc3339());
        let qtext = q.text.clone();
        self.save_run(&r)?;
        if r.kind == "manager_turn" {
            let mut project = self.project(&r.project_id)?;
            self.deliver(&Delivery {
                id: format!("answer:{question_id}"),
                project_id: r.project_id.clone(),
                kind: "answer".into(),
                run_id: Some(r.id.clone()),
                text: format!("질문: {qtext}\n답변: {answer}"),
                from_user: true,
                created_at: now_rfc3339(),
                ..Default::default()
            })?;
            project.config.auto_turns = 0;
            project.config.manager_hold = None;
            self.save_config(&project)?;
        } else if let Some(tid) = &r.task_id {
            // A worker's question: the answer goes into a new attempt.
            let t = self.task(tid)?;
            if t.status == task_status::NEEDS_INPUT
                && !r.questions.iter().any(|q| q.answer.is_none())
            {
                self.retry_task_locked(tid, false, "사용자 답변 후 재시도")?;
            }
        }
        self.notify(&r.project_id);
        Ok(r)
    }

    /// Stop the manager's active turn (user).
    pub fn stop_manager(&self, project_id: &str) -> Result<usize, String> {
        let _g = self.lock.lock().unwrap();
        let mut n = 0;
        for r in self.list::<Run>("runs", Some(project_id))? {
            if r.kind == "manager_turn"
                && run_status::is_active(&r.status)
                && self.stop_run_locked(&r.id, "사용자가 관리 AI 중지")?
            {
                n += 1;
            }
        }
        let mut p = self.project(project_id)?;
        p.config.manager_hold =
            Some("사용자가 관리 AI를 중지했습니다 — 새 메시지를 보내면 다시 시작합니다".into());
        self.save_config(&p)?;
        self.notify(project_id);
        Ok(n)
    }

    /// Put an AI-support diagnosis into the manager's inbox (idempotent by
    /// `id`). It is reference material for the manager, never user input:
    /// it does not reset the automatic-turn counter or a hold.
    pub fn deliver_support(&self, project_id: &str, id: &str, text: &str) -> Result<bool, String> {
        let _g = self.lock.lock().unwrap();
        let project = self.project(project_id)?;
        if project.config.manager_placement_id.is_none() {
            return Err("이 프로젝트에는 메인 관리 AI가 없습니다".into());
        }
        let inserted = self.deliver(&Delivery {
            id: id.to_string(),
            project_id: project_id.into(),
            kind: "support".into(),
            text: text.chars().take(8000).collect(),
            from_user: false,
            created_at: now_rfc3339(),
            ..Default::default()
        })?;
        self.notify(project_id);
        Ok(inserted)
    }

    /// Re-queue deliveries that were given up after repeated failures.
    pub fn requeue_inbox(&self, project_id: &str) -> Result<usize, String> {
        let _g = self.lock.lock().unwrap();
        let mut n = 0;
        for mut d in self.deliveries(project_id)? {
            if d.dead && d.consumed_by.is_none() {
                d.dead = false;
                d.failed_attempts = 0;
                self.save("deliveries", &d.id.clone(), project_id, &d)?;
                n += 1;
            }
        }
        let mut p = self.project(project_id)?;
        p.config.manager_hold = None;
        p.config.auto_turns = 0;
        self.save_config(&p)?;
        self.notify(project_id);
        Ok(n)
    }

    // ------------------------------------------------------------ views

    pub fn board(&self, project_id: &str) -> Result<Board, String> {
        let project = self.project(project_id)?;
        let runs: Vec<Run> = self
            .list::<Run>("runs", Some(project_id))?
            .into_iter()
            .map(|mut r| {
                r.token.clear();
                r
            })
            .collect();
        let manager_busy = runs
            .iter()
            .any(|r| r.kind == "manager_turn" && run_status::is_active(&r.status));
        let git_root = is_host_path(&project.path)
            .then(|| git::toplevel(Path::new(&project.path)).ok())
            .flatten()
            .map(|p| p.display().to_string());
        Ok(Board {
            placements: self.list("placements", Some(project_id))?,
            tasks: self.list("tasks", Some(project_id))?,
            inbox: self.deliveries(project_id)?,
            runtimes: {
                let wsl = Self::wsl_of(&project);
                RUNTIMES
                    .iter()
                    .map(|r| runtime::support_in_env(r, wsl.as_deref(), false))
                    .collect()
            },
            runs,
            manager_busy,
            git_root,
            project,
            omitted_runs: 0,
        })
    }

    /// Board for screens: unless `full`, only the latest attempts per task
    /// (5), the latest manager turns (30) and every active run; the number
    /// left out is reported so the UI can load the rest on demand.
    pub fn board_view(&self, project_id: &str, full: bool) -> Result<Board, String> {
        let mut b = self.board(project_id)?;
        if full {
            return Ok(b);
        }
        const PER_TASK: usize = 5;
        const TURNS: usize = 30;
        let mut keep: HashSet<String> = HashSet::new();
        let mut by_task: HashMap<String, Vec<&Run>> = HashMap::new();
        let mut turns: Vec<&Run> = vec![];
        for r in &b.runs {
            if run_status::is_active(&r.status) {
                keep.insert(r.id.clone());
            }
            match (&r.kind[..], &r.task_id) {
                ("manager_turn", _) => turns.push(r),
                (_, Some(t)) => by_task.entry(t.clone()).or_default().push(r),
                _ => {
                    keep.insert(r.id.clone());
                }
            }
        }
        for list in by_task.values_mut() {
            list.sort_by(|a, z| {
                z.attempt
                    .cmp(&a.attempt)
                    .then(z.created_at.cmp(&a.created_at))
            });
            keep.extend(list.iter().take(PER_TASK).map(|r| r.id.clone()));
        }
        turns.sort_by(|a, z| z.created_at.cmp(&a.created_at));
        keep.extend(turns.iter().take(TURNS).map(|r| r.id.clone()));
        let before = b.runs.len();
        b.runs.retain(|r| keep.contains(&r.id));
        b.omitted_runs = before - b.runs.len();
        Ok(b)
    }

    /// Placements of an asset across projects (Agents screen).
    pub fn asset_placements(&self, asset_id: &str) -> Result<Vec<Placement>, String> {
        Ok(self
            .list::<Placement>("placements", None)?
            .into_iter()
            .filter(|p| p.asset_id.as_deref() == Some(asset_id))
            .collect())
    }

    // ------------------------------------------------------------ pump

    /// One step: finish ended runs, start eligible tasks, start a manager turn.
    pub fn pump(&self) {
        let Ok(projects) = self.storage.list_projects() else {
            return;
        };
        let _g = self.lock.lock().unwrap();
        for p in projects {
            if let Err(e) = self.pump_project(&p) {
                eprintln!("[agentdock] orchestrator ({}): {e}", p.name);
            }
        }
    }

    pub(crate) fn session(&self, id: &str) -> Option<SessionSnapshot> {
        self.sessions
            .snapshot(id)
            .or_else(|| self.storage.get_session(id).ok().flatten())
    }

    fn pump_project(&self, project: &Project) -> Result<(), String> {
        let mut changed = false;
        // 1. Finished runs (active ones only: see `active_runs`).
        for r in self.active_runs(&project.id)? {
            let ended = match r.session_id.as_deref().and_then(|s| self.session(s)) {
                Some(s) => {
                    !s.live || s.state.is_terminal() || s.state == SessionState::Disconnected
                }
                // No session at all (never spawned / removed): unknown.
                None => true,
            };
            if ended {
                self.finalize_run(project, r)?;
                changed = true;
            }
        }
        let project = &self.project(&project.id)?;
        // Budget (reported cost): no new runs once reached; running ones finish.
        if let Some(reason) = Self::over_budget(project) {
            if project.config.manager_hold.as_deref() != Some(reason.as_str()) {
                let mut p = project.clone();
                p.config.manager_hold = Some(reason);
                self.save_config(&p)?;
                self.notify(&project.id);
            }
            return Ok(());
        } else if project
            .config
            .manager_hold
            .as_deref()
            .is_some_and(|h| h.starts_with(BUDGET_HOLD))
        {
            let mut p = project.clone();
            p.config.manager_hold = None;
            self.save_config(&p)?;
            changed = true;
        }
        let project = &self.project(&project.id)?;
        // 2. Tasks.
        changed |= self.schedule_tasks(project)?;
        // 3. Manager inbox.
        changed |= self.maybe_start_manager(project)?;
        if changed {
            self.notify(&project.id);
        }
        Ok(())
    }

    /// WSL distro the project's processes run in (Windows only; on Linux
    /// the app already runs inside the distro). No distro stored: the
    /// default one, as the project screen shows it.
    pub(crate) fn wsl_of(p: &Project) -> Option<String> {
        if !cfg!(windows) || p.environment != "wsl" {
            return None;
        }
        p.wsl_distro
            .clone()
            .filter(|d| !d.is_empty())
            .or_else(|| crate::workspace::WorkspaceManager::detect_wsl().default_distro)
    }

    /// Folder check in the project's own environment (WSL share on Windows).
    fn dir_exists(p: &Project, path: &str) -> bool {
        match Self::wsl_of(p) {
            Some(d) => crate::workspace::fs_browse::native(&crate::workspace::fs_browse::Loc {
                env: "wsl".into(),
                distro: Some(d),
                path: path.to_string(),
            })
            .map(|x| x.is_dir())
            .unwrap_or(false),
            None => Path::new(path).is_dir(),
        }
    }

    fn over_budget(p: &Project) -> Option<String> {
        let b = p.config.policy.budget_usd?;
        let u = &p.config.usage;
        (u.reported_cost_usd >= b).then(|| {
            format!(
                "{BUDGET_HOLD} (런타임 보고 비용 ${:.2} / 예산 ${b:.2}, 비용 미보고 실행 {}건) — 새 실행을 시작하지 않습니다. 정책에서 예산을 올리거나 해제하세요",
                u.reported_cost_usd, u.runs_without_cost
            )
        })
    }

    fn schedule_tasks(&self, project: &Project) -> Result<bool, String> {
        let policy = &project.config.policy;
        let mut tasks: Vec<Task> = self.list("tasks", Some(&project.id))?;
        let runs: Vec<Run> = self.active_runs(&project.id)?;
        let mut running = runs
            .iter()
            .filter(|r| r.kind == "task" && run_status::is_active(&r.status))
            .count() as u32;
        let mut busy_paths: Vec<String> = runs
            .iter()
            .filter(|r| r.kind == "task" && run_status::is_active(&r.status))
            .filter_map(|r| r.cwd.clone())
            .collect();
        let status_of: HashMap<String, String> = tasks
            .iter()
            .map(|t| (t.id.clone(), t.status.clone()))
            .collect();
        let mut changed = false;
        for t in tasks.iter_mut() {
            if !matches!(
                t.status.as_str(),
                task_status::PENDING | task_status::BLOCKED
            ) {
                continue;
            }
            let failed_dep = t.depends_on.iter().find(|d| {
                matches!(
                    status_of.get(*d).map(String::as_str),
                    Some(task_status::FAILED | task_status::CANCELLED | task_status::UNKNOWN)
                        | None
                )
            });
            if let Some(d) = failed_dep {
                let reason = format!(
                    "선행 작업 {} 이(가) {} — 자동으로 진행하지 않습니다",
                    short(d),
                    status_of.get(d).map(String::as_str).unwrap_or("없음")
                );
                if t.status != task_status::BLOCKED || t.status_reason != reason {
                    t.status = task_status::BLOCKED.into();
                    t.status_reason = reason;
                    self.save_task(t)?;
                    changed = true;
                }
                continue;
            }
            if t.status == task_status::BLOCKED {
                t.status = task_status::PENDING.into();
                t.status_reason = "선행 작업 재개".into();
                self.save_task(t)?;
                changed = true;
            }
            if !t
                .depends_on
                .iter()
                .all(|d| status_of.get(d).map(String::as_str) == Some(task_status::COMPLETED))
            {
                let reason = "선행 작업 완료 대기".to_string();
                if t.status_reason != reason {
                    t.status_reason = reason;
                    self.save_task(t)?;
                    changed = true;
                }
                continue;
            }
            if t.placement_id.is_none() {
                continue;
            }
            if running >= policy.max_concurrency {
                let reason = format!("동시 실행 한도({}) 대기", policy.max_concurrency);
                if t.status_reason != reason {
                    t.status_reason = reason;
                    self.save_task(t)?;
                    changed = true;
                }
                continue;
            }
            match self.start_task_run(project, t, &busy_paths) {
                Ok(Some(cwd)) => {
                    running += 1;
                    busy_paths.push(cwd);
                    changed = true;
                }
                Ok(None) => {}
                Err(e) => {
                    t.status = task_status::FAILED.into();
                    t.status_reason = format!("실행을 시작할 수 없습니다: {e}");
                    t.ended_at = Some(now_rfc3339());
                    self.save_task(t)?;
                    changed = true;
                }
            }
        }
        Ok(changed)
    }

    /// Worktree of a task (created on first start; reused by retries).
    fn ensure_worktree(
        &self,
        project: &Project,
        t: &mut Task,
        all: &[Task],
    ) -> Result<Option<String>, String> {
        if t.isolation != "worktree" {
            return Ok(None);
        }
        if let Some(w) = &t.worktree_path {
            if Path::new(w).is_dir() {
                return Ok(Some(w.clone()));
            }
        }
        if !is_host_path(&project.path) || git::toplevel(Path::new(&project.path)).is_err() {
            t.isolation = "shared".into();
            t.status_reason =
                "Git 저장소가 아니어서 공유 작업 경로에서 실행합니다 (직렬 실행)".into();
            return Ok(None);
        }
        let repo = git::toplevel(Path::new(&project.path))?;
        let has_head = git::git(&repo, &["rev-parse", "--verify", "-q", "HEAD"]).is_ok();
        if !has_head {
            t.isolation = "shared".into();
            t.status_reason =
                "커밋이 없는 저장소라 worktree를 만들 수 없어 공유 경로에서 실행합니다".into();
            return Ok(None);
        }
        let base = t.base_ref.clone().or_else(|| {
            t.parent_task_id
                .as_ref()
                .and_then(|p| all.iter().find(|x| &x.id == p))
                .and_then(|p| p.branch.clone())
        });
        let branch = t
            .branch
            .clone()
            .unwrap_or_else(|| format!("agentdock/{}-{}", slug(&t.title), short(&t.id)));
        let wt = git::create_worktree(&repo, &branch, None, base.as_deref())?;
        t.branch = Some(branch);
        t.worktree_path = Some(wt.path.clone());
        Ok(Some(wt.path))
    }

    fn snapshot_for(&self, p: &Placement) -> DefinitionSnapshot {
        let mut snap = DefinitionSnapshot {
            placement_id: p.id.clone(),
            asset_id: p.asset_id.clone(),
            name: p.name.clone(),
            role_description: p.role_description.clone(),
            runtime: p.runtime.clone(),
            model: p.model.clone(),
            allowed_tools: p.allowed_tools.clone(),
            permission_mode: p.permission_mode.clone(),
            tools: p.tool_asset_ids.clone(),
            ..Default::default()
        };
        let mut def = String::new();
        if let Some(a) = p
            .asset_id
            .as_deref()
            .and_then(|id| self.storage.get_asset(id).ok().flatten())
        {
            snap.asset_updated_at = Some(a.updated_at.clone());
            snap.asset_hash = Some(content_hash(&a.content));
            let (text, conv) = runtime::convert_definition(&a.format, &a.content, &p.runtime);
            snap.conversion = conv;
            def.push_str(text.trim());
        }
        if !p.instructions.trim().is_empty() {
            if !def.is_empty() {
                def.push_str("\n\n");
            }
            def.push_str(p.instructions.trim());
        }
        snap.definition = def;
        snap
    }

    /// MCP servers from the placement's tool assets (refused when a secret
    /// was masked in the stored copy and cannot be re-read from the source).
    fn tool_servers(&self, p: &Placement) -> Result<Vec<runtime::McpServer>, String> {
        let mut out = vec![];
        for id in &p.tool_asset_ids {
            let a = self.asset(id)?;
            if a.format != "mcp_json" {
                return Err(format!(
                    "도구 '{}' ({})는 이 버전에서 실행에 연결할 수 없습니다 (mcpServers JSON 형식만 지원)",
                    a.name, a.format
                ));
            }
            let mut cfg = a.meta.clone();
            if serde_json::to_string(&cfg)
                .unwrap_or_default()
                .contains(crate::security::MASK)
            {
                // Masked copy: re-read the raw entry from the referenced source.
                let raw = a
                    .source_path
                    .as_deref()
                    .filter(|_| a.storage == "reference")
                    .and_then(|sp| crate::assets::parse_file(Path::new(sp)).ok())
                    .and_then(|items| items.into_iter().find(|i| i.item == a.source_item))
                    .and_then(|i| serde_json::from_str::<Value>(&i.raw).ok());
                cfg = raw.ok_or_else(|| {
                    format!(
                        "도구 '{}'의 비밀값이 보관 사본에서 마스킹되어 실행에 쓸 수 없습니다 — '참조' 모드로 다시 가져오세요",
                        a.name
                    )
                })?;
            }
            out.push(runtime::McpServer {
                name: a.source_item.clone().unwrap_or_else(|| a.name.clone()),
                config: cfg,
            });
        }
        Ok(out)
    }

    /// Start one attempt of a task. Ok(None): not started now (waiting).
    fn start_task_run(
        &self,
        project: &Project,
        t: &mut Task,
        busy_paths: &[String],
    ) -> Result<Option<String>, String> {
        let env = self.env()?;
        let placement = self.placement(t.placement_id.as_deref().unwrap_or(""))?;
        let wsl = Self::wsl_of(project);
        let sup = runtime::support_in(&placement.runtime, wsl.as_deref());
        if !sup.available {
            return Err(sup.note);
        }
        let all: Vec<Task> = self.list("tasks", Some(&project.id))?;
        let wt = self.ensure_worktree(project, t, &all)?;
        let root = wt.clone().unwrap_or_else(|| project.path.clone());
        let cwd = match &placement.work_path {
            // A WSL path is a Linux path even when this is Windows.
            Some(w) if wsl.is_some() => format!(
                "{}/{}",
                root.trim_end_matches('/'),
                w.trim_start_matches('/')
            ),
            Some(w) => Path::new(&root).join(w).display().to_string(),
            None => root.clone(),
        };
        if wt.is_none()
            && busy_paths.iter().any(|b| {
                git::same_path(b, &cwd) || git::path_within(&cwd, b) || git::path_within(b, &cwd)
            })
        {
            let reason = "같은 작업 경로를 쓰는 작업이 실행 중 — 직렬 실행 대기".to_string();
            if t.status_reason != reason {
                t.status_reason = reason;
                self.save_task(t)?;
            }
            return Ok(None);
        }
        if !Self::dir_exists(project, &cwd) {
            return Err(format!("작업 경로가 없습니다: {cwd}"));
        }
        let previous = t.current_run_id.as_deref().and_then(|id| self.run(id).ok());
        let mut run = Run {
            id: new_id(),
            project_id: project.id.clone(),
            kind: "task".into(),
            task_id: Some(t.id.clone()),
            placement_id: placement.id.clone(),
            attempt: t.attempts + 1,
            previous_run_id: previous.as_ref().map(|r| r.id.clone()),
            token: format!(
                "{}{}",
                uuid::Uuid::new_v4().simple(),
                uuid::Uuid::new_v4().simple()
            ),
            snapshot: self.snapshot_for(&placement),
            trigger: if previous.is_some() {
                "retry".into()
            } else {
                t.created_by.clone()
            },
            cwd: Some(cwd.clone()),
            branch: t.branch.clone(),
            status: run_status::STARTING.into(),
            created_at: now_rfc3339(),
            ..Default::default()
        };
        let can_delegate = t.depth < project.config.policy.max_depth
            && project.config.policy.auto_delegate != "off";
        run.prompt = prompts::worker_task(
            t,
            &run,
            &project.config.policy,
            can_delegate,
            previous.as_ref(),
        );
        let system = prompts::worker_system(&placement, &run.snapshot.definition);
        let servers = self.tool_servers(&placement)?;
        let run_dir = env.data_dir.join("runs").join(&run.id);
        runtime::write_run_file(&run_dir, "token", &run.token)?;
        let launch = runtime::build(&runtime::LaunchInput {
            runtime: &placement.runtime,
            model: placement.model.as_deref(),
            permission_mode: &placement.permission_mode,
            allowed_tools: &placement.allowed_tools,
            system: &system,
            prompt: &run.prompt,
            cwd: Path::new(&cwd),
            run_id: &run.id,
            run_dir: &run_dir,
            exe: &env.exe,
            data_dir: &env.data_dir,
            extra_servers: &servers,
            resume: None,
            label: sup.label.to_string(),
            mcp_role: None,
            builtin_tools: None,
            wsl_distro: wsl.as_deref(),
        })?;
        // Persist the attempt before the process exists: a crash in between
        // leaves an attempt that is finalised as unknown, never a hidden process.
        self.save_run(&run)?;
        t.attempts += 1;
        t.current_run_id = Some(run.id.clone());
        t.status = task_status::RUNNING.into();
        t.status_reason = format!("실행 {} (시도 {})", short(&run.id), run.attempt);
        t.started_at = Some(now_rfc3339());
        self.save_task(t)?;
        let snap = self
            .sessions
            .create_session(SessionSpec {
                name: Some(
                    format!("{} · {}", placement.name, t.title)
                        .chars()
                        .take(80)
                        .collect(),
                ),
                cwd: Some(cwd.clone()),
                project_id: Some(project.id.clone()),
                adapter: Some(launch.adapter.into()),
                category: Some("ai".into()),
                exec: Some(launch.exec),
                run_id: Some(run.id.clone()),
                ..Default::default()
            })
            .map_err(|e| e.to_string());
        match snap {
            Ok(s) => {
                run.session_id = Some(s.id);
                run.status = run_status::RUNNING.into();
                run.started_at = Some(now_rfc3339());
            }
            Err(e) => {
                run.status = run_status::FAILED.into();
                run.status_reason = e.clone();
                run.ended_at = Some(now_rfc3339());
                self.save_run(&run)?;
                return Err(e);
            }
        }
        self.save_run(&run)?;
        Ok(Some(cwd))
    }

    fn maybe_start_manager(&self, project: &Project) -> Result<bool, String> {
        let Some(mid) = project.config.manager_placement_id.clone() else {
            return Ok(false);
        };
        if self
            .active_runs(&project.id)?
            .iter()
            .any(|r| r.kind == "manager_turn")
        {
            return Ok(false);
        }
        let inbox: Vec<Delivery> = self
            .deliveries(&project.id)?
            .into_iter()
            .filter(|d| d.consumed_by.is_none() && !d.dead)
            .collect();
        if inbox.is_empty() {
            return Ok(false);
        }
        let from_user = inbox.iter().any(|d| d.from_user);
        if !from_user {
            if !project.config.policy.auto_followup || project.config.manager_hold.is_some() {
                return Ok(false);
            }
            // Batch results: wait while other tasks are still running/pending.
            let tasks: Vec<Task> = self.list("tasks", Some(&project.id))?;
            if tasks.iter().any(|t| {
                matches!(
                    t.status.as_str(),
                    task_status::RUNNING | task_status::PENDING
                ) && t.placement_id.is_some()
            }) {
                return Ok(false);
            }
            if project.config.auto_turns >= project.config.policy.max_auto_turns {
                let mut p = project.clone();
                p.config.manager_hold = Some(format!(
                    "자동 후속 턴 한도({})에 도달 — 결과 {}건이 사용자 확인을 기다립니다",
                    project.config.policy.max_auto_turns,
                    inbox.len()
                ));
                self.save_config(&p)?;
                return Ok(true);
            }
        }
        let placement = self.placement(&mid)?;
        let sup = runtime::support_in(&placement.runtime, Self::wsl_of(project).as_deref());
        if !sup.available {
            let mut p = project.clone();
            let hold = format!("관리 AI를 실행할 수 없습니다: {}", sup.note);
            if p.config.manager_hold.as_deref() != Some(hold.as_str()) {
                p.config.manager_hold = Some(hold);
                self.save_config(&p)?;
                return Ok(true);
            }
            return Ok(false);
        }
        self.start_manager_turn(project, &placement, inbox, from_user)?;
        Ok(true)
    }

    fn start_manager_turn(
        &self,
        project: &Project,
        placement: &Placement,
        inbox: Vec<Delivery>,
        from_user: bool,
    ) -> Result<(), String> {
        let env = self.env()?;
        let mut run = Run {
            id: new_id(),
            project_id: project.id.clone(),
            kind: "manager_turn".into(),
            placement_id: placement.id.clone(),
            attempt: 1,
            token: format!(
                "{}{}",
                uuid::Uuid::new_v4().simple(),
                uuid::Uuid::new_v4().simple()
            ),
            snapshot: self.snapshot_for(placement),
            trigger: if inbox.iter().any(|d| d.kind == "message") {
                "message".into()
            } else if inbox.iter().any(|d| d.kind == "answer") {
                "answer".into()
            } else {
                "results".into()
            },
            cwd: Some(project.path.clone()),
            status: run_status::STARTING.into(),
            created_at: now_rfc3339(),
            ..Default::default()
        };
        // Claim the inbox for this turn (exactly once).
        let mut claimed = vec![];
        for d in inbox {
            if self
                .storage
                .claim_delivery(&d.id, &run.id)
                .map_err(|e| e.to_string())?
            {
                claimed.push(d);
            }
        }
        if claimed.is_empty() {
            return Ok(());
        }
        run.consumed = claimed.iter().map(|d| d.id.clone()).collect();
        let placements: Vec<Placement> = self.list("placements", Some(&project.id))?;
        let names = |id: &str| {
            placements
                .iter()
                .find(|p| p.id == id)
                .map(|p| p.name.clone())
                .unwrap_or_else(|| id.to_string())
        };
        let tasks: Vec<Task> = self.list("tasks", Some(&project.id))?;
        let resume = placement
            .runtime_session_id
            .clone()
            .filter(|_| runtime::support(&placement.runtime).resume);
        run.resumed_from = resume.clone();
        run.prompt = prompts::manager_turn(
            &claimed,
            &tasks,
            &names,
            resume.is_none() && placement.runtime_session_id.is_some(),
        );
        let system = prompts::manager_system(
            &project.name,
            placement,
            &run.snapshot.definition,
            &project.config.policy,
        );
        let fail = |run: &mut Run, e: String| -> Result<(), String> {
            // Could not even start (configuration problem): park the items until
            // the user re-queues them, instead of retrying every pump.
            for mut d in self
                .deliveries(&run.project_id)?
                .into_iter()
                .filter(|d| d.consumed_by.as_deref() == Some(run.id.as_str()))
            {
                d.failed_attempts += 1;
                d.dead = true;
                self.save("deliveries", &d.id.clone(), &run.project_id, &d)?;
            }
            let _ = self.storage.release_deliveries(&run.id);
            run.status = run_status::FAILED.into();
            run.status_reason = e.clone();
            run.ended_at = Some(now_rfc3339());
            self.save_run(run)?;
            let mut p = project.clone();
            p.config.manager_hold = Some(format!("관리 AI 턴을 시작할 수 없습니다: {e}"));
            self.save_config(&p)
        };
        let servers = match self.tool_servers(placement) {
            Ok(s) => s,
            Err(e) => return fail(&mut run, e),
        };
        let run_dir = env.data_dir.join("runs").join(&run.id);
        if let Err(e) = runtime::write_run_file(&run_dir, "token", &run.token) {
            return fail(&mut run, e);
        }
        let launch = match runtime::build(&runtime::LaunchInput {
            runtime: &placement.runtime,
            model: placement.model.as_deref(),
            permission_mode: &placement.permission_mode,
            allowed_tools: &placement.allowed_tools,
            system: &system,
            prompt: &run.prompt,
            cwd: Path::new(&project.path),
            run_id: &run.id,
            run_dir: &run_dir,
            exe: &env.exe,
            data_dir: &env.data_dir,
            extra_servers: &servers,
            resume: resume.as_deref(),
            label: format!("{} (관리 AI)", runtime::support(&placement.runtime).label),
            mcp_role: None,
            builtin_tools: None,
            wsl_distro: Self::wsl_of(project).as_deref(),
        }) {
            Ok(l) => l,
            Err(e) => return fail(&mut run, e),
        };
        self.save_run(&run)?;
        let snap = self.sessions.create_session(SessionSpec {
            name: Some(
                format!("{} · 관리 AI 턴", placement.name)
                    .chars()
                    .take(80)
                    .collect(),
            ),
            cwd: Some(project.path.clone()),
            project_id: Some(project.id.clone()),
            adapter: Some(launch.adapter.into()),
            category: Some("ai".into()),
            exec: Some(launch.exec),
            run_id: Some(run.id.clone()),
            ..Default::default()
        });
        match snap {
            Ok(s) => {
                run.session_id = Some(s.id);
                run.status = run_status::RUNNING.into();
                run.started_at = Some(now_rfc3339());
                self.save_run(&run)?;
            }
            Err(e) => return fail(&mut run, e.to_string()),
        }
        let mut p = self.project(&project.id)?;
        p.config.auto_turns = if from_user {
            0
        } else {
            p.config.auto_turns + 1
        };
        p.config.manager_hold = None;
        self.save_config(&p)?;
        Ok(())
    }

    /// Collected facts of a finished run from its stored events and Git.
    fn collect(&self, r: &Run, s: Option<&SessionSnapshot>) -> (Collected, Option<String>, bool) {
        let mut c = Collected {
            exit_code: s.and_then(|s| s.exit_code),
            session_state: s.map(|s| s.state.as_str().to_string()),
            ..Default::default()
        };
        let mut runtime_session = None;
        let mut started = false;
        if let Some(sid) = &r.session_id {
            let mut evs = self
                .storage
                .list_events(Some(sid), None, 2000)
                .unwrap_or_default();
            evs.reverse();
            let mut pending_cmd: HashMap<String, String> = HashMap::new();
            for e in &evs {
                let p = &e.payload;
                match e.event_type.as_str() {
                    types::AGENT_STARTED => {
                        started = true;
                        if let Some(x) = p
                            .get("runtime_session_id")
                            .or_else(|| p.get("thread_id"))
                            .and_then(Value::as_str)
                        {
                            runtime_session = Some(x.to_string());
                        }
                    }
                    types::AGENT_TOOL_STARTED => {
                        if let (Some(id), Some(cmd)) = (
                            p.get("tool_use_id")
                                .or_else(|| p.get("item_id"))
                                .and_then(Value::as_str),
                            p.get("command").and_then(Value::as_str),
                        ) {
                            pending_cmd.insert(id.to_string(), cmd.to_string());
                        }
                    }
                    types::AGENT_TOOL_COMPLETED => {
                        c.tool_calls += 1;
                        let ok = p.get("success").and_then(Value::as_bool).unwrap_or(true);
                        if !ok {
                            c.tool_failures += 1;
                        }
                        let id = p
                            .get("tool_use_id")
                            .or_else(|| p.get("item_id"))
                            .and_then(Value::as_str)
                            .unwrap_or("");
                        let cmd = p
                            .get("command")
                            .and_then(Value::as_str)
                            .map(str::to_string)
                            .or_else(|| pending_cmd.remove(id));
                        if let Some(cmd) = cmd {
                            let exit = p.get("exit_code").and_then(Value::as_i64);
                            c.commands.push(Verification {
                                command: cmd,
                                result: match exit {
                                    Some(x) => format!("exit {x}"),
                                    None => format!(
                                        "{} (런타임 보고)",
                                        if ok { "성공" } else { "오류" }
                                    ),
                                },
                                passed: Some(ok),
                            });
                            if c.commands.len() > 50 {
                                c.commands.remove(0);
                            }
                        }
                    }
                    "agent.result" => {
                        if let Some(t) = p.get("result").and_then(Value::as_str) {
                            c.final_text = Some(t.to_string());
                        }
                        let cost = p.get("total_cost_usd").and_then(Value::as_f64);
                        let u = p.get("usage");
                        let tin = u
                            .and_then(|u| u.get("input_tokens"))
                            .and_then(Value::as_u64);
                        let tout = u
                            .and_then(|u| u.get("output_tokens"))
                            .and_then(Value::as_u64);
                        if cost.is_some() || tin.is_some() || tout.is_some() {
                            c.usage = Some(RunUsage {
                                input_tokens: tin,
                                output_tokens: tout,
                                cost_usd: cost,
                            });
                        }
                        if p.get("is_error").and_then(Value::as_bool) == Some(true) {
                            c.runtime_error = true;
                        }
                        if let Some(x) = p.get("runtime_session_id").and_then(Value::as_str) {
                            runtime_session = Some(x.to_string());
                        }
                    }
                    "agent.message" => {
                        if let Some(t) = p.get("text").and_then(Value::as_str) {
                            c.final_text = Some(t.to_string());
                        }
                    }
                    types::TASK_FAILED => c.runtime_error = true,
                    // Codex reports token usage per turn (no cost).
                    types::TASK_COMPLETED => {
                        if let Some(u) = p.get("usage").filter(|u| u.is_object()) {
                            let x = c.usage.get_or_insert_with(RunUsage::default);
                            let add = |a: Option<u64>, k: &str| {
                                u.get(k)
                                    .and_then(Value::as_u64)
                                    .map(|v| a.unwrap_or(0) + v)
                                    .or(a)
                            };
                            x.input_tokens = add(x.input_tokens, "input_tokens");
                            x.output_tokens = add(x.output_tokens, "output_tokens");
                        }
                    }
                    _ => {}
                }
            }
        }
        if r.kind == "task" {
            if let Some(cwd) = &r.cwd {
                let dir = Path::new(cwd);
                let baseline = s.and_then(|s| s.git_baseline.as_ref());
                // Uncommitted changes, without files that were already dirty
                // when the run started (shared folders: the user's own work).
                if let Ok(ch) = git::changes(dir, 200) {
                    c.changed_files = ch
                        .files
                        .into_iter()
                        .filter(|f| !baseline.is_some_and(|b| b.dirty.contains(&f.path)))
                        .collect();
                }
                if let Some(head) = baseline.and_then(|b| b.head.clone()) {
                    c.commits = git::commits_since(dir, &head).unwrap_or_default();
                    if !c.commits.is_empty() {
                        // Files changed by the run's own commits.
                        if let Ok(out) = git::git(
                            dir,
                            &[
                                "diff",
                                "--name-status",
                                "--no-renames",
                                &format!("{head}..HEAD"),
                            ],
                        ) {
                            for l in out.lines() {
                                if let Some((st, p)) = l.split_once('\t') {
                                    if !c.changed_files.iter().any(|f| f.path == p) {
                                        c.changed_files.push(git::ChangedFile {
                                            status: format!("{st} (커밋)"),
                                            path: p.to_string(),
                                        });
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        (c, runtime_session, started)
    }

    fn finalize_run(&self, project: &Project, mut r: Run) -> Result<(), String> {
        let s = r.session_id.as_deref().and_then(|id| self.session(id));
        let (collected, runtime_session, started) = self.collect(&r, s.as_ref());
        let state = s.as_ref().map(|s| s.state);
        r.exit_code = collected.exit_code;
        if r.stop_requested_at.is_some()
            && !matches!(
                state,
                Some(SessionState::Stopped) | None | Some(SessionState::Disconnected)
            )
        {
            // The process exit was observed before the session recorded the
            // stop (see `stop_requested_at`): diagnostic trace, then cancelled.
            eprintln!(
                "[agentdock] run {} (task {:?}) stopped at {:?}: finalised with session state {:?}, live {:?}, exit {:?}",
                r.id,
                r.task_id,
                r.stop_requested_at,
                state.map(|x| x.as_str()),
                s.as_ref().map(|s| s.live),
                collected.exit_code
            );
        }
        r.status = match state {
            Some(_)
                if r.stop_requested_at.is_some() && state != Some(SessionState::Disconnected) =>
            {
                r.status_reason = format!(
                    "중지됨 ({})",
                    r.stop_reason.as_deref().unwrap_or("사용자 요청")
                );
                run_status::CANCELLED.into()
            }
            None => {
                if r.status_reason.is_empty() {
                    r.status_reason = "실행 세션을 찾을 수 없습니다".into();
                }
                run_status::UNKNOWN.into()
            }
            Some(SessionState::Disconnected) => {
                r.status_reason = "Supervisor 재시작으로 프로세스 상태를 확인할 수 없습니다 (자동 재실행하지 않음)".into();
                run_status::UNKNOWN.into()
            }
            Some(SessionState::Stopped) => {
                r.status_reason = "중지됨".into();
                run_status::CANCELLED.into()
            }
            Some(_) if collected.exit_code == Some(0) && !collected.runtime_error => {
                run_status::COMPLETED.into()
            }
            Some(_) => {
                if r.status_reason.is_empty() {
                    r.status_reason = match (collected.exit_code, collected.runtime_error) {
                        (_, true) => "런타임이 오류 결과를 보고했습니다".into(),
                        (Some(c), _) => format!("종료 코드 {c}"),
                        (None, _) => s
                            .as_ref()
                            .and_then(|s| s.error.clone())
                            .unwrap_or_else(|| "종료 코드를 알 수 없습니다".into()),
                    };
                }
                run_status::FAILED.into()
            }
        };
        r.runtime_session_id = runtime_session.clone();
        r.ended_at = Some(now_rfc3339());
        // Project usage, once per run (finalize_run runs once: the run leaves
        // the active set here). Unknown cost is counted, never added as 0.
        {
            let mut p = self.project(&project.id)?;
            let u = &mut p.config.usage;
            if u.since.is_none() {
                u.since = Some(now_rfc3339());
            }
            let cost = collected.usage.as_ref().and_then(|x| x.cost_usd);
            if let Some(x) = &collected.usage {
                u.input_tokens += x.input_tokens.unwrap_or(0);
                u.output_tokens += x.output_tokens.unwrap_or(0);
            }
            match cost {
                Some(c) => u.reported_cost_usd += c,
                None => u.runs_without_cost += 1,
            }
            if r.kind == "manager_turn" {
                u.manager_runs += 1;
                u.manager_cost_usd += cost.unwrap_or(0.0);
            } else {
                u.worker_runs += 1;
                u.worker_cost_usd += cost.unwrap_or(0.0);
            }
            self.save_config(&p)?;
        }
        let mut result = r.result.clone().unwrap_or_default();
        result.collected = collected;
        r.result = Some(result);
        // The token dies with the run.
        if let Ok(env) = self.env() {
            let _ = std::fs::remove_file(env.data_dir.join("runs").join(&r.id).join("token"));
        }
        if r.kind == "manager_turn" {
            let mut placement = self.placement(&r.placement_id)?;
            if r.status == run_status::COMPLETED {
                if runtime_session.is_some() {
                    placement.runtime_session_id = runtime_session;
                }
            } else {
                if r.resumed_from.is_some() && !started {
                    // The conversation could not be resumed: next turn starts a
                    // new conversation with the state handed over in the prompt.
                    placement.runtime_session_id = None;
                }
                // Not processed: give the inbox items back (bounded).
                for mut d in self
                    .deliveries(&r.project_id)?
                    .into_iter()
                    .filter(|d| d.consumed_by.as_deref() == Some(r.id.as_str()))
                {
                    d.failed_attempts += 1;
                    d.dead = d.failed_attempts >= 3;
                    self.save("deliveries", &d.id.clone(), &r.project_id, &d)?;
                }
                self.storage
                    .release_deliveries(&r.id)
                    .map_err(|e| e.to_string())?;
                if r.status != run_status::CANCELLED {
                    let mut p = self.project(&project.id)?;
                    if self
                        .deliveries(&project.id)?
                        .iter()
                        .any(|d| d.dead && d.consumed_by.is_none())
                    {
                        p.config.manager_hold = Some("관리 AI 턴이 반복 실패해 전달을 멈췄습니다 — 원인을 확인한 뒤 '다시 전달'을 누르세요".into());
                    }
                    self.save_config(&p)?;
                }
            }
            if r.questions.iter().any(|q| q.answer.is_none()) {
                let mut p = self.project(&project.id)?;
                p.config.manager_hold = Some("관리 AI가 확인을 요청했습니다".into());
                self.save_config(&p)?;
            }
            if placement.retired_at.is_none() || r.status == run_status::COMPLETED {
                self.save_placement(&mut placement)?;
            }
            self.save_run(&r)?;
            return Ok(());
        }
        // Task attempt.
        self.save_run(&r)?;
        let Some(tid) = r.task_id.clone() else {
            return Ok(());
        };
        let mut t = self.task(&tid)?;
        if t.current_run_id.as_deref() == Some(r.id.as_str()) && t.status != task_status::CANCELLED
        {
            let ai_failed = r.result.as_ref().and_then(|x| x.outcome.as_deref()) == Some("failed");
            let open_question = r.questions.iter().any(|q| q.answer.is_none());
            (t.status, t.status_reason) = match r.status.as_str() {
                run_status::COMPLETED if open_question => (
                    task_status::NEEDS_INPUT.into(),
                    "작업자가 사용자 확인을 요청했습니다".into(),
                ),
                run_status::COMPLETED if ai_failed => (
                    task_status::FAILED.into(),
                    "작업자가 실패를 보고했습니다 (AI 보고)".into(),
                ),
                run_status::COMPLETED => (
                    task_status::COMPLETED.into(),
                    if r.result.as_ref().is_some_and(|x| x.reported) {
                        "완료 (종료 코드 0 · 결과 보고 있음)".into()
                    } else {
                        "완료 (종료 코드 0 · 결과 보고 없음)".into()
                    },
                ),
                run_status::CANCELLED => (task_status::CANCELLED.into(), "실행 중지됨".into()),
                run_status::UNKNOWN => (task_status::UNKNOWN.into(), r.status_reason.clone()),
                _ => (task_status::FAILED.into(), r.status_reason.clone()),
            };
            t.ended_at = Some(now_rfc3339());
            self.save_task(&mut t)?;
        }
        // Result into the manager's inbox (exactly once per attempt).
        let placements: Vec<Placement> = self.list("placements", Some(&project.id))?;
        let assignee = placements
            .iter()
            .find(|p| p.id == r.placement_id)
            .map(|p| p.name.clone())
            .unwrap_or_default();
        self.deliver(&Delivery {
            id: format!("result:{}", r.id),
            project_id: project.id.clone(),
            kind: "result".into(),
            run_id: Some(r.id.clone()),
            task_id: Some(tid),
            text: prompts::result_text(&t, &r, &assignee),
            from_user: false,
            created_at: now_rfc3339(),
            ..Default::default()
        })?;
        Ok(())
    }

    // ------------------------------------------------------------ MCP tools

    /// Authenticate a tool call: the run must exist, be active, and the token
    /// must match (each run has its own capability).
    fn authed_run(&self, run_id: &str, token: &str) -> Result<Run, String> {
        let r = self.run(run_id)?;
        if r.token.is_empty()
            || r.token.len() != token.len()
            || r.token
                .as_bytes()
                .iter()
                .zip(token.as_bytes())
                .fold(0u8, |a, (x, y)| a | (x ^ y))
                != 0
        {
            return Err("invalid run token".into());
        }
        if !run_status::is_active(&r.status) {
            return Err("이 실행은 이미 종료되었습니다".into());
        }
        Ok(r)
    }

    pub fn tool_list(&self, run_id: &str, token: &str) -> Result<Value, String> {
        let r = self.authed_run(run_id, token)?;
        let project = self.project(&r.project_id)?;
        Ok(Value::Array(tools::definitions(&r, &project)))
    }

    pub fn tool_call(
        &self,
        run_id: &str,
        token: &str,
        name: &str,
        args: &Value,
    ) -> Result<Value, String> {
        let _g = self.lock.lock().unwrap();
        let r = self.authed_run(run_id, token)?;
        let project = self.project(&r.project_id)?;
        let out = tools::call(self, &r, &project, name, args);
        self.notify(&r.project_id);
        out
    }
}

#[cfg(test)]
pub(crate) mod tests;
