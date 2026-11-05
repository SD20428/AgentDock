//! Integration adapters.
//!
//! * `shell`  — implemented: PowerShell / pwsh / CMD / WSL managed sessions.
//! * `ingest` — extension point for structured event sources (Claude Code
//!   hooks, Codex `exec --json`, training JSONL). Adapters translate their
//!   native records into `AgentDockEvent`s and hand them to
//!   `SessionManager::ingest_event`, so the SessionManager never needs to
//!   change when a new adapter is added.

pub mod shell;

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
}

#[derive(Debug, Clone)]
pub struct IngestContext {
    pub host_id: String,
    pub project_id: Option<String>,
    pub session_id: String,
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
    vec![
        AdapterInfo {
            id: "powershell",
            name: "PowerShell",
            status: "available",
            planned_events: vec![],
        },
        AdapterInfo {
            id: "cmd",
            name: "CMD",
            status: "available",
            planned_events: vec![],
        },
        AdapterInfo {
            id: "wsl",
            name: "WSL",
            status: "available",
            planned_events: vec![],
        },
        AdapterInfo {
            id: "agentdock_jsonl",
            name: "AgentDock Event JSONL",
            status: "available",
            planned_events: vec![],
        },
        AdapterInfo {
            id: "claude_code",
            name: "Claude Code Hooks",
            status: "planned",
            planned_events: vec![
                "SessionStart",
                "SessionEnd",
                "PreToolUse",
                "PostToolUse",
                "PostToolUseFailure",
                "Stop",
                "Notification",
                "SubagentStart",
                "SubagentStop",
            ],
        },
        AdapterInfo {
            id: "codex_cli",
            name: "Codex CLI (exec --json)",
            status: "planned",
            planned_events: vec![
                "JSONL 이벤트 수집",
                "명령 실행 감지",
                "작업 종료 감지",
                "오류 및 결과 기록",
            ],
        },
        AdapterInfo {
            id: "training",
            name: "Training (JSONL / CSV / TensorBoard)",
            status: "planned",
            planned_events: vec![
                "training.started",
                "training.progress (epoch/step, loss, accuracy)",
                "training.completed",
                "training.failed",
            ],
        },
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
        let line = include_str!("../../../schemas/examples/valid-training-progress.json")
            .replace('\n', "");
        let evs = a.parse_record(&line, &ctx).unwrap();
        assert_eq!(evs.len(), 1);
        assert!(a.parse_record("{broken", &ctx).is_err());
        assert!(a.parse_record("   ", &ctx).unwrap().is_empty());
    }
}
