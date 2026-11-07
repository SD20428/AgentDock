//! Support documents (stored as JSON in the v5 tables, see `storage`).
//!
//! * `SupportConfig` — global settings (`settings` key `support`).
//! * `Diagnosis` — one problem or one user question: observed facts, the
//!   support AI's hypotheses / next steps, the evidence it cited and what it
//!   actually read. Repeated failures of the same target are grouped by
//!   `fingerprint`. Its status is the support workflow, never a session state.
//! * `Action` — a proposed / executed remedy with the target state it was
//!   based on, the approval (user or policy), the execution and its check.
//! * `SupportRun` — one support AI process (an analysis or a connection test).

use serde::{Deserialize, Serialize};

pub const ACTIONS: [&str; 6] = [
    "recheck",
    "forward_to_manager",
    "retry_task",
    "cancel_task",
    "stop_manager",
    "requeue_inbox",
];

/// Actions that only read / deliver: may run under the automatic policy.
pub const AUTO_ALLOWED: [&str; 3] = ["recheck", "forward_to_manager", "retry_task"];

pub const TRIGGERS: [&str; 3] = ["run_failed", "run_unknown", "manager_failed"];

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct SupportConfig {
    pub enabled: bool,
    /// claude_code | codex
    pub runtime: String,
    pub model: Option<String>,
    /// all | selected
    pub scope: String,
    pub project_ids: Vec<String>,
    /// manual: failures are collected, the AI runs only when asked |
    /// auto: failures are analysed automatically within the limits below.
    pub mode: String,
    /// Event kinds that create diagnoses (see `TRIGGERS`).
    pub triggers: Vec<String>,
    /// Automatic analyses: minimum seconds between two for one project.
    pub min_interval_secs: u64,
    /// Automatic analyses per project per hour.
    pub max_auto_per_hour: u32,
    /// Support AI processes at the same time.
    pub max_concurrent: u32,
    /// Support AI runs (manual + automatic) per 24 h.
    pub daily_request_limit: u32,
    /// Reported cost per 24 h (None: no cost limit; estimates never count).
    pub daily_cost_limit_usd: Option<f64>,
    /// One support run is stopped after this many seconds.
    pub timeout_secs: u64,
    /// Analyses per diagnosis (automatic re-analysis after new failures).
    pub max_analyses_per_diagnosis: u32,
    /// Actions executed without asking (subset of `AUTO_ALLOWED`).
    pub auto_actions: Vec<String>,
    /// Policy retries per task (only when `retry_task` is in `auto_actions`).
    pub auto_retry_max: u32,
    /// Forwards to the manager AI per diagnosis (round-trip limit).
    pub max_forwards_per_diagnosis: u32,
    /// Answered questions are removed after this many days (0: kept).
    pub retain_days: u32,
    /// When support was (re)enabled: older failures are not picked up.
    pub enabled_at: Option<String>,
}

impl Default for SupportConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            runtime: "claude_code".into(),
            model: None,
            scope: "all".into(),
            project_ids: vec![],
            mode: "manual".into(),
            triggers: TRIGGERS.iter().map(|s| s.to_string()).collect(),
            min_interval_secs: 120,
            max_auto_per_hour: 4,
            max_concurrent: 1,
            daily_request_limit: 40,
            daily_cost_limit_usd: None,
            timeout_secs: 240,
            max_analyses_per_diagnosis: 2,
            auto_actions: vec!["recheck".into()],
            auto_retry_max: 1,
            max_forwards_per_diagnosis: 1,
            retain_days: 30,
            enabled_at: None,
        }
    }
}

impl SupportConfig {
    pub fn validated(mut self) -> Result<Self, String> {
        if !crate::orchestrator::model::RUNTIMES.contains(&self.runtime.as_str()) {
            return Err(format!("지원 AI 런타임이 아닙니다: {}", self.runtime));
        }
        if !["all", "selected"].contains(&self.scope.as_str()) {
            return Err(format!("unknown scope '{}'", self.scope));
        }
        if !["manual", "auto"].contains(&self.mode.as_str()) {
            return Err(format!("unknown mode '{}'", self.mode));
        }
        self.model = self
            .model
            .map(|m| m.trim().to_string())
            .filter(|m| !m.is_empty());
        self.triggers.retain(|t| TRIGGERS.contains(&t.as_str()));
        self.triggers.dedup();
        for a in &self.auto_actions {
            if !AUTO_ALLOWED.contains(&a.as_str()) {
                return Err(format!("자동 실행할 수 없는 조치입니다: {a}"));
            }
        }
        self.auto_actions.dedup();
        self.project_ids.dedup();
        self.min_interval_secs = self.min_interval_secs.clamp(10, 86_400);
        self.max_auto_per_hour = self.max_auto_per_hour.clamp(1, 60);
        self.max_concurrent = self.max_concurrent.clamp(1, 4);
        self.daily_request_limit = self.daily_request_limit.clamp(1, 1000);
        self.daily_cost_limit_usd = self.daily_cost_limit_usd.filter(|c| *c > 0.0);
        self.timeout_secs = self.timeout_secs.clamp(30, 1800);
        self.max_analyses_per_diagnosis = self.max_analyses_per_diagnosis.clamp(1, 5);
        self.auto_retry_max = self.auto_retry_max.min(3);
        self.max_forwards_per_diagnosis = self.max_forwards_per_diagnosis.min(3);
        self.retain_days = self.retain_days.min(3650);
        Ok(self)
    }

    pub fn in_scope(&self, project_id: &str) -> bool {
        self.scope == "all" || self.project_ids.iter().any(|p| p == project_id)
    }
}

/// A pointer to something the user can open (task, run, session, event…).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(default)]
pub struct EvidenceRef {
    /// project | task | run | session | event | log | environment
    pub kind: String,
    pub id: String,
    pub project_id: Option<String>,
    pub label: String,
    /// Filled when listing: the source can still be opened (log retention).
    #[serde(skip_deserializing)]
    pub available: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(default)]
pub struct Fact {
    pub text: String,
    /// collected (AgentDock) | ai (the support AI's reading of a source)
    pub source: String,
    pub refs: Vec<EvidenceRef>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(default)]
pub struct Trigger {
    /// run_failed | run_unknown | manager_failed
    pub kind: String,
    pub task_id: Option<String>,
    /// Failed runs grouped into this diagnosis (deduplication key).
    pub run_ids: Vec<String>,
    pub occurrences: u32,
    pub first_at: String,
    pub last_at: String,
    /// The failed manager turn had consumed a support delivery: no automatic
    /// forward from this diagnosis (support ↔ manager loop guard).
    pub caused_by_support: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(default)]
pub struct Usage {
    pub input_tokens: Option<u64>,
    pub output_tokens: Option<u64>,
    pub cost_usd: Option<f64>,
    /// reported (by the runtime) | none
    pub source: String,
}

pub mod diag_status {
    pub const NEW: &str = "new";
    pub const ANALYZING: &str = "analyzing";
    pub const ANSWERED: &str = "answered";
    pub const PROPOSED: &str = "proposed";
    pub const ACTING: &str = "acting";
    pub const RESOLVED: &str = "resolved";
    pub const ON_HOLD: &str = "on_hold";
    pub const ANALYSIS_FAILED: &str = "analysis_failed";

    pub fn is_open(s: &str) -> bool {
        !matches!(s, RESOLVED)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(default)]
pub struct Diagnosis {
    pub id: String,
    /// None: a question over every project in the support scope.
    pub project_id: Option<String>,
    /// question | event
    pub kind: String,
    pub fingerprint: Option<String>,
    pub title: String,
    pub status: String,
    pub status_reason: String,
    pub question: Option<String>,
    /// Context the user attached to a question (selected task / session).
    pub task_id: Option<String>,
    pub run_id: Option<String>,
    pub session_id: Option<String>,
    pub trigger: Option<Trigger>,
    /// Observed facts (AgentDock collected, or read by the AI from a source).
    pub facts: Vec<Fact>,
    /// Probable causes (the AI's hypotheses, never facts).
    pub hypotheses: Vec<String>,
    pub impact: String,
    pub next_steps: Vec<String>,
    pub answer: String,
    /// Evidence the AI cited (validated against the store).
    pub evidence: Vec<EvidenceRef>,
    /// What the support AI actually read through its tools (send scope).
    pub accessed: Vec<EvidenceRef>,
    pub support_runs: Vec<String>,
    pub actions: Vec<String>,
    /// Manager inbox deliveries made from this diagnosis.
    pub forwarded: Vec<String>,
    pub analyses: u32,
    /// The user asked for an analysis (not limited by the automatic pacing).
    pub requested_by_user: bool,
    pub created_at: String,
    pub updated_at: String,
    pub resolved_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(default)]
pub struct StateBasis {
    pub task_status: Option<String>,
    pub current_run_id: Option<String>,
    pub run_status: Option<String>,
    pub attempts: u32,
    pub manager_busy: bool,
    pub dead_deliveries: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(default)]
pub struct Approval {
    /// user | policy
    pub by: String,
    pub policy: Option<String>,
    pub at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(default)]
pub struct Execution {
    pub key: Option<String>,
    pub started_at: String,
    pub ended_at: Option<String>,
    pub ok: Option<bool>,
    pub detail: String,
    pub new_run_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(default)]
pub struct Check {
    /// pending | resolved | not_resolved | delivered | unverifiable
    pub status: String,
    pub note: String,
    pub checked_at: String,
}

pub mod action_status {
    pub const PROPOSED: &str = "proposed";
    pub const ON_HOLD: &str = "on_hold";
    pub const REJECTED: &str = "rejected";
    pub const EXECUTING: &str = "executing";
    pub const EXECUTED: &str = "executed";
    pub const FAILED: &str = "failed";
    pub const STALE: &str = "stale";
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(default)]
pub struct Action {
    pub id: String,
    pub project_id: String,
    pub diagnosis_id: String,
    pub action: String,
    pub task_id: Option<String>,
    pub run_id: Option<String>,
    /// Target state when proposed (re-checked right before execution).
    pub basis: StateBasis,
    pub rationale: String,
    pub expected_impact: String,
    pub verify_how: String,
    /// Files the target run changed (shown before approval).
    pub related_files: Vec<String>,
    /// forward_to_manager: the text delivered.
    pub text: String,
    /// ai | system
    pub proposed_by: String,
    pub status: String,
    pub status_reason: String,
    pub approval: Option<Approval>,
    pub execution: Option<Execution>,
    pub check: Option<Check>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(default)]
pub struct ToolCall {
    pub name: String,
    pub ok: bool,
    pub at: String,
    pub note: String,
}

pub mod run_state {
    pub const RUNNING: &str = "running";
    pub const COMPLETED: &str = "completed";
    pub const FAILED: &str = "failed";
    pub const TIMEOUT: &str = "timeout";
    pub const CANCELLED: &str = "cancelled";
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(default)]
pub struct SupportRun {
    pub id: String,
    /// analysis | test
    pub kind: String,
    pub diagnosis_id: Option<String>,
    /// Projects this run may read (fixed when it starts).
    pub projects: Vec<String>,
    /// user | auto
    pub requested_by: String,
    /// Never sent to the UI.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub token: String,
    pub runtime: String,
    pub model: Option<String>,
    pub session_id: Option<String>,
    pub status: String,
    pub status_reason: String,
    pub tool_calls: Vec<ToolCall>,
    pub submitted: bool,
    pub usage: Usage,
    pub final_text: Option<String>,
    /// The runtime could not authenticate (from its own error result).
    pub auth_error: bool,
    pub created_at: String,
    pub deadline_at: String,
    pub ended_at: Option<String>,
}
