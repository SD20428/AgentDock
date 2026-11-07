//! Orchestration documents (stored as JSON in the v4 tables, see `storage`).
//!
//! * `ProjectConfig` — per project: description, default runtime, repository
//!   connection, the current manager placement and the delegation policy.
//! * `Placement` — an agent definition *placed* in a project (manager or
//!   worker). A placement is not a process; it can be used by many tasks.
//! * `Task` — a unit of work (tree via `parent_task_id`, ordering via
//!   `depends_on`). Task status is the work state, not the process state.
//! * `Run` — one execution attempt (a manager turn or a task attempt) with the
//!   definition snapshot it used, its session, branch/worktree and result.
//! * `Delivery` — an item in the manager's inbox (a task result, a user
//!   message or an answer). Consumed exactly once by a manager turn.

use serde::{Deserialize, Serialize};

pub const RUNTIMES: [&str; 2] = ["claude_code", "codex"];

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Policy {
    /// off: the manager cannot create tasks | approve: its tasks wait for the
    /// user's approval | auto: they start within the limits below.
    pub auto_delegate: String,
    /// Running task attempts per project.
    pub max_concurrency: u32,
    /// Task depth (a task created by the manager has depth 1).
    pub max_depth: u32,
    /// Retries the manager may request per task (user retries are not limited).
    pub max_retries: u32,
    /// Tasks the manager may create in one turn.
    pub max_tasks_per_turn: u32,
    /// Consecutive manager turns started automatically (results) without new
    /// user input; then the manager waits for the user.
    pub max_auto_turns: u32,
    /// The manager may assign work to an ad-hoc worker with the project's
    /// default runtime when no placed worker fits.
    pub allow_generic_worker: bool,
    /// worktree | shared — default isolation of file-changing tasks.
    pub default_isolation: String,
    /// cancel | keep — what happens to sub-tasks when a task is cancelled.
    pub child_cancel: String,
    /// Workers may commit to their own task branch (never push/merge).
    pub worker_commit: bool,
    /// Start a manager turn automatically when results arrive.
    pub auto_followup: bool,
    /// Stop starting new runs once the cost the runtimes *reported* for this
    /// project reaches this (USD). Runs without a reported cost are counted
    /// separately, never as 0. None: no budget.
    pub budget_usd: Option<f64>,
}

impl Default for Policy {
    fn default() -> Self {
        Self {
            auto_delegate: "auto".into(),
            max_concurrency: 2,
            max_depth: 2,
            max_retries: 1,
            max_tasks_per_turn: 6,
            max_auto_turns: 8,
            allow_generic_worker: true,
            default_isolation: "worktree".into(),
            child_cancel: "cancel".into(),
            worker_commit: true,
            auto_followup: true,
            budget_usd: None,
        }
    }
}

impl Policy {
    pub fn validated(mut self) -> Result<Self, String> {
        if !["off", "approve", "auto"].contains(&self.auto_delegate.as_str()) {
            return Err(format!("unknown auto_delegate '{}'", self.auto_delegate));
        }
        if !["worktree", "shared"].contains(&self.default_isolation.as_str()) {
            return Err(format!("unknown isolation '{}'", self.default_isolation));
        }
        if !["cancel", "keep"].contains(&self.child_cancel.as_str()) {
            return Err(format!("unknown child_cancel '{}'", self.child_cancel));
        }
        self.max_concurrency = self.max_concurrency.clamp(1, 16);
        self.max_depth = self.max_depth.clamp(1, 5);
        self.max_retries = self.max_retries.min(5);
        self.max_tasks_per_turn = self.max_tasks_per_turn.clamp(1, 20);
        self.max_auto_turns = self.max_auto_turns.clamp(1, 50);
        self.budget_usd = self.budget_usd.filter(|b| *b > 0.0);
        Ok(self)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct ProjectConfig {
    pub description: String,
    /// claude_code | codex
    pub default_runtime: String,
    pub default_model: Option<String>,
    /// existing | clone | init | none — how the repository was connected.
    pub repo_mode: String,
    /// Clone source (masked; never contains credentials).
    pub remote_url: Option<String>,
    /// Current manager AI placement.
    pub manager_placement_id: Option<String>,
    pub policy: Policy,
    /// Consecutive automatic manager turns (reset by user input).
    pub auto_turns: u32,
    /// Manager paused waiting for the user (limit reached / question asked).
    pub manager_hold: Option<String>,
    /// Usage the runtimes reported for finished runs (accumulated once per run
    /// in `finalize_run`; runs finished before this field existed are not in it).
    pub usage: ProjectUsage,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(default)]
pub struct ProjectUsage {
    pub reported_cost_usd: f64,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub manager_runs: u32,
    pub worker_runs: u32,
    pub manager_cost_usd: f64,
    pub worker_cost_usd: f64,
    /// Finished runs whose runtime reported no cost (unknown, not free).
    pub runs_without_cost: u32,
    pub since: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(default)]
pub struct RunUsage {
    pub input_tokens: Option<u64>,
    pub output_tokens: Option<u64>,
    pub cost_usd: Option<f64>,
}

impl Default for ProjectConfig {
    fn default() -> Self {
        Self {
            description: String::new(),
            default_runtime: "claude_code".into(),
            default_model: None,
            repo_mode: "existing".into(),
            remote_url: None,
            manager_placement_id: None,
            policy: Policy::default(),
            auto_turns: 0,
            manager_hold: None,
            usage: ProjectUsage::default(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(default)]
pub struct Placement {
    pub id: String,
    pub project_id: String,
    /// manager | worker
    pub role: String,
    /// Library asset this placement was made from (None: written here).
    pub asset_id: Option<String>,
    pub name: String,
    /// What this agent is for (shown in the tree, given to the manager).
    pub role_description: String,
    /// Base instructions (added to the asset's definition text).
    pub instructions: String,
    /// claude_code | codex
    pub runtime: String,
    pub model: Option<String>,
    /// Working sub-folder relative to the task's work tree (None: its root).
    pub work_path: Option<String>,
    /// Runtime tool names allowed without a prompt (Claude Code `--allowedTools`).
    pub allowed_tools: Vec<String>,
    /// Claude Code: default | acceptEdits | plan. Codex: read-only | workspace-write.
    pub permission_mode: String,
    /// Tool assets (MCP servers) attached to runs of this placement.
    pub tool_asset_ids: Vec<String>,
    /// Runtime conversation of the manager (continued with `--resume`).
    pub runtime_session_id: Option<String>,
    /// Replaced manager / removed worker: kept for history, not used for new work.
    pub retired_at: Option<String>,
    pub replaced_by: Option<String>,
    /// Implicit ad-hoc worker created for the manager (`allow_generic_worker`).
    pub generic: bool,
    pub created_at: String,
    pub updated_at: String,
}

/// Task status (work), separate from the process state of its runs.
pub mod task_status {
    pub const NEEDS_APPROVAL: &str = "needs_approval";
    pub const PENDING: &str = "pending";
    pub const BLOCKED: &str = "blocked";
    pub const RUNNING: &str = "running";
    pub const NEEDS_INPUT: &str = "needs_input";
    pub const COMPLETED: &str = "completed";
    pub const FAILED: &str = "failed";
    pub const CANCELLED: &str = "cancelled";
    pub const UNKNOWN: &str = "unknown";

    pub fn is_terminal(s: &str) -> bool {
        matches!(s, COMPLETED | FAILED | CANCELLED)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(default)]
pub struct Task {
    pub id: String,
    pub project_id: String,
    /// Parent task (None: directly under the manager / the project).
    pub parent_task_id: Option<String>,
    /// Tasks that must complete first (ordering, not hierarchy).
    pub depends_on: Vec<String>,
    /// Assigned placement.
    pub placement_id: Option<String>,
    pub title: String,
    pub instructions: String,
    /// Completion criteria.
    pub acceptance: String,
    pub constraints: String,
    pub status: String,
    pub status_reason: String,
    /// user | manager | agent
    pub created_by: String,
    /// Run that created it (manager turn or a worker run).
    pub created_by_run: Option<String>,
    /// worktree | shared
    pub isolation: String,
    pub base_ref: Option<String>,
    pub branch: Option<String>,
    pub worktree_path: Option<String>,
    pub depth: u32,
    /// Attempts started (runs of this task).
    pub attempts: u32,
    /// Retries requested by the manager (limited by policy).
    pub manager_retries: u32,
    pub current_run_id: Option<String>,
    /// Same creator + same content = same task (duplicate tool calls).
    pub dedupe_key: Option<String>,
    pub created_at: String,
    pub updated_at: String,
    pub started_at: Option<String>,
    pub ended_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(default)]
pub struct DefinitionSnapshot {
    pub placement_id: String,
    pub asset_id: Option<String>,
    /// Asset `updated_at` and content hash at run time (later library edits do
    /// not change this record).
    pub asset_updated_at: Option<String>,
    pub asset_hash: Option<String>,
    pub name: String,
    pub role_description: String,
    /// Full definition text given to the runtime (asset body + instructions).
    pub definition: String,
    pub runtime: String,
    pub model: Option<String>,
    pub allowed_tools: Vec<String>,
    pub permission_mode: String,
    pub tools: Vec<String>,
    /// How the definition was adapted to the runtime.
    pub conversion: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(default)]
pub struct Verification {
    pub command: String,
    pub result: String,
    pub passed: Option<bool>,
}

/// What AgentDock collected itself (not the AI's claim).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(default)]
pub struct Collected {
    pub exit_code: Option<i64>,
    pub session_state: Option<String>,
    pub changed_files: Vec<crate::workspace::git::ChangedFile>,
    pub commits: Vec<String>,
    pub tool_calls: u32,
    pub tool_failures: u32,
    /// Commands the agent ran with Claude/Codex's own success report.
    pub commands: Vec<Verification>,
    /// Runtime's final message (`result` / last agent message).
    pub final_text: Option<String>,
    pub runtime_error: bool,
    /// What the runtime reported (None: nothing reported).
    pub usage: Option<RunUsage>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(default)]
pub struct RunResult {
    /// The agent called `report_result`.
    pub reported: bool,
    /// AI claim: success | partial | failed.
    pub outcome: Option<String>,
    pub summary: String,
    pub artifacts: Vec<String>,
    pub changed_files: Vec<String>,
    pub verification: Vec<Verification>,
    pub remaining_issues: Vec<String>,
    pub reported_at: Option<String>,
    pub collected: Collected,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(default)]
pub struct Question {
    pub id: String,
    pub text: String,
    pub asked_at: String,
    pub answer: Option<String>,
    pub answered_at: Option<String>,
}

pub mod run_status {
    pub const STARTING: &str = "starting";
    pub const RUNNING: &str = "running";
    pub const COMPLETED: &str = "completed";
    pub const FAILED: &str = "failed";
    pub const CANCELLED: &str = "cancelled";
    pub const UNKNOWN: &str = "unknown";

    pub fn is_active(s: &str) -> bool {
        matches!(s, STARTING | RUNNING)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(default)]
pub struct Run {
    pub id: String,
    pub project_id: String,
    /// manager_turn | task
    pub kind: String,
    pub task_id: Option<String>,
    pub placement_id: String,
    pub attempt: u32,
    /// Previous attempt of the same task (retry chain).
    pub previous_run_id: Option<String>,
    pub session_id: Option<String>,
    /// Capability of this run for the AgentDock MCP tools. Never sent to the UI.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub token: String,
    pub snapshot: DefinitionSnapshot,
    /// Input text given to the runtime (the system part is in the snapshot).
    pub prompt: String,
    /// goal | message | answer | results | user_assign | manager | agent | retry
    pub trigger: String,
    pub cwd: Option<String>,
    pub branch: Option<String>,
    pub status: String,
    pub status_reason: String,
    pub runtime_session_id: Option<String>,
    pub resumed_from: Option<String>,
    /// AgentDock asked this run to stop (cancel / stop manager / unregister).
    /// Finalisation honours it whatever exit state is observed: the process
    /// exit and the session's "stopped" state are not recorded atomically.
    pub stop_requested_at: Option<String>,
    pub stop_reason: Option<String>,
    pub exit_code: Option<i64>,
    pub result: Option<RunResult>,
    /// Manager turns: deliveries this turn consumed.
    pub consumed: Vec<String>,
    /// Manager turns: plan reported with `report_plan`.
    pub plan: Vec<String>,
    pub questions: Vec<Question>,
    /// Tasks created by this run.
    pub created_tasks: Vec<String>,
    pub created_at: String,
    pub started_at: Option<String>,
    pub ended_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(default)]
pub struct Delivery {
    /// `result:<run_id>`, `msg:<uuid>`, `answer:<question id>`.
    pub id: String,
    pub project_id: String,
    /// result | message | answer
    pub kind: String,
    pub run_id: Option<String>,
    pub task_id: Option<String>,
    pub text: String,
    /// Automatic (results) vs user input (resets the auto-turn counter).
    pub from_user: bool,
    /// Turns that claimed it but failed before processing it.
    pub failed_attempts: u32,
    /// Gave up after repeated failures (shown; the user can re-queue).
    pub dead: bool,
    pub created_at: String,
    #[serde(skip_deserializing)]
    pub consumed_by: Option<String>,
    #[serde(skip_deserializing)]
    pub consumed_at: Option<String>,
}
