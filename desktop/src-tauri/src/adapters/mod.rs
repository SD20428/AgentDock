//! Integration adapters.
//!
//! * `shell`  — implemented: PowerShell / pwsh / CMD / WSL managed sessions.
//! * `ingest` — extension point for structured event sources (Claude Code
//!   hooks, Codex `exec --json`, training JSONL / CSV, TensorBoard). Adapters translate their
//!   native records into `AgentDockEvent`s and hand them to
//!   `SessionManager::ingest_event`, so the SessionManager never needs to
//!   change when a new adapter is added.

pub mod claude;
pub mod claude_install;
pub mod claude_stream;
pub mod codex;
pub mod shell;
pub mod tensorboard;
pub mod training;
pub mod training_csv;

use serde::Serialize;

use crate::core::event::AgentDockEvent;

/// Status of an adapter as exposed to the UI. Planned adapters are listed so
/// the UI can show "개발 예정" honestly instead of fake buttons.
#[derive(Debug, Clone, Serialize)]
pub struct AdapterInfo {
    pub id: &'static str,
    pub name: &'static str,
    pub status: &'static str, // "available" | "planned"
    pub planned_events: Vec<&'static str>,
}

/// Translates one record (usually one JSONL line) of a structured source
/// into zero or more AgentDock events. Must never panic on bad input.
pub trait IngestAdapter: Send + Sync {
    fn id(&self) -> &'static str;
    fn parse_record(&self, line: &str, ctx: &IngestContext) -> Result<Vec<AgentDockEvent>, String>;
    /// Forget per-stream state (e.g. a CSV header) when the source was truncated.
    fn reset(&self) {}
}

#[derive(Debug, Clone)]
pub struct IngestContext {
    pub host_id: String,
    pub project_id: Option<String>,
    pub session_id: String,
}

/// Line adapter selected for a managed session (`SessionSpec::adapter`).
pub fn line_adapter(id: &str) -> Option<Box<dyn IngestAdapter>> {
    match id {
        "codex_jsonl" => Some(Box::new(codex::CodexJsonlAdapter)),
        "claude_stream" => Some(Box::new(claude_stream::ClaudeStreamAdapter::new())),
        "training_jsonl" => Some(Box::new(training::TrainingJsonlAdapter)),
        "training_csv" => Some(Box::new(training_csv::TrainingCsvAdapter::new())),
        "agentdock_jsonl" => Some(Box::new(AgentDockJsonlAdapter)),
        _ => None,
    }
}

/// Passthrough adapter for producers that already emit AgentDock Event v1
/// JSONL (e.g. the Python prototype or an instrumented training script).
pub struct AgentDockJsonlAdapter;

impl IngestAdapter for AgentDockJsonlAdapter {
    fn id(&self) -> &'static str {
        "agentdock_jsonl"
    }

    fn parse_record(
        &self,
        line: &str,
        _ctx: &IngestContext,
    ) -> Result<Vec<AgentDockEvent>, String> {
        let line = line.trim();
        if line.is_empty() {
            return Ok(vec![]);
        }
        AgentDockEvent::from_json(line)
            .map(|e| vec![e])
            .map_err(|e| e.to_string())
    }
}

pub fn adapter_catalog() -> Vec<AdapterInfo> {
    let a = |id, name, planned_events| AdapterInfo {
        id,
        name,
        status: "available",
        planned_events,
    };
    vec![
        a("powershell", "PowerShell", vec![]),
        a("cmd", "CMD", vec![]),
        a("wsl", "WSL", vec![]),
        a("agentdock_jsonl", "AgentDock Event JSONL", vec![]),
        a(
            "claude_code",
            "Claude Code Hooks",
            vec!["SessionStart", "SessionEnd", "UserPromptSubmit", "PreToolUse", "PostToolUse", "PostToolUseFailure", "Stop", "Notification", "SubagentStart", "SubagentStop"],
        ),
        a("claude_stream", "Claude Code print mode (stream-json, AgentDock 실행)", vec!["system.init", "assistant text/tool_use", "tool_result", "result"]),
        a("codex_jsonl", "Codex CLI (exec --json)", vec!["thread.started", "turn.*", "item.* (command_execution, file_change, mcp_tool_call, web_search, todo_list, agent_message)"]),
        a("training_jsonl", "Training JSONL", vec!["training.started", "training.progress", "training.completed", "training.failed"]),
        a("training_csv", "Training CSV log", vec!["header row + numeric rows → training.progress"]),
        a("training_tensorboard", "TensorBoard event log", vec!["scalar summaries (simple_value / scalar tensor) → training.progress"]),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn jsonl_passthrough() {
        let ctx = IngestContext {
            host_id: "h".into(),
            project_id: None,
            session_id: "s".into(),
        };
        let a = AgentDockJsonlAdapter;
        let line = include_str!("../../tests/fixtures/schema/valid-training-progress.json")
            .replace('\n', "");
        let evs = a.parse_record(&line, &ctx).unwrap();
        assert_eq!(evs.len(), 1);
        assert!(a.parse_record("{broken", &ctx).is_err());
        assert!(a.parse_record("   ", &ctx).unwrap().is_empty());
    }
}
