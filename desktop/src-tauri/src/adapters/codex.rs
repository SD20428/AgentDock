//! Codex CLI adapter: `codex exec --json` JSONL events.
//!
//! Line format (one JSON object per line), e.g.
//! `{"type":"thread.started","thread_id":"…"}`, `{"type":"turn.started"}`,
//! `{"type":"item.started","item":{"type":"command_execution","command":"…","status":"in_progress"}}`,
//! `{"type":"item.completed","item":{"type":"file_change","changes":[…]}}`,
//! `{"type":"turn.completed","usage":{…}}`, `{"type":"turn.failed","error":{"message":"…"}}`.
//! Non-JSON lines (banners, logs) are ignored. Unknown item/event types are
//! kept as `agent.codex.*` events without changing state.

use serde_json::{json, Value};

use super::claude::clip;
use super::{IngestAdapter, IngestContext};
use crate::core::event::{sources, types, AgentDockEvent, Confidence};

pub const AGENT: &str = "codex";

pub struct CodexJsonlAdapter;

fn item_summary(item: &Value) -> (String, Option<String>) {
    let ty = item
        .get("type")
        .and_then(Value::as_str)
        .unwrap_or("item")
        .to_string();
    let s = |k: &str| item.get(k).and_then(Value::as_str).map(str::to_string);
    let summary = match ty.as_str() {
        "command_execution" => s("command").map(|c| format!("command: {}", clip(&c, 160))),
        "file_change" => item.get("changes").and_then(Value::as_array).map(|c| {
            let files: Vec<String> = c
                .iter()
                .filter_map(|ch| {
                    let p = ch.get("path").and_then(Value::as_str)?;
                    let k = ch.get("kind").and_then(Value::as_str).unwrap_or("update");
                    Some(format!("{k} {p}"))
                })
                .take(5)
                .collect();
            format!("file_change: {}", files.join(", "))
        }),
        "mcp_tool_call" => Some(format!(
            "mcp: {}/{}",
            s("server").unwrap_or_default(),
            s("tool").unwrap_or_default()
        )),
        "web_search" => s("query").map(|q| format!("web_search: {}", clip(&q, 120))),
        "agent_message" | "reasoning" => {
            s("text").map(|t| clip(&t.replace(['\r', '\n'], " "), 160))
        }
        "error" => s("message").map(|m| format!("error: {}", clip(&m, 160))),
        _ => None,
    };
    (ty, summary)
}

impl IngestAdapter for CodexJsonlAdapter {
    fn id(&self) -> &'static str {
        "codex_jsonl"
    }

    fn parse_record(&self, line: &str, ctx: &IngestContext) -> Result<Vec<AgentDockEvent>, String> {
        let line = line.trim();
        if !line.starts_with('{') {
            return Ok(vec![]);
        }
        let v: Value = serde_json::from_str(line).map_err(|e| e.to_string())?;
        let Some(kind) = v.get("type").and_then(Value::as_str) else {
            return Ok(vec![]);
        };
        let ev = |ty: &str, mut payload: Value| {
            if let Some(o) = payload.as_object_mut() {
                o.insert("agent".into(), json!(AGENT));
                o.insert("codex_type".into(), json!(kind));
            }
            AgentDockEvent::new(
                &ctx.host_id,
                ctx.project_id.clone(),
                &ctx.session_id,
                sources::CODEX_JSONL,
                ty,
                Confidence::Observed,
                payload,
            )
        };
        let item = v.get("item").cloned().unwrap_or(Value::Null);
        let out = match kind {
            "thread.started" => vec![ev(
                types::AGENT_STARTED,
                json!({"thread_id": v.get("thread_id"), "summary": "Codex 작업 시작"}),
            )],
            "turn.started" => vec![ev(types::TASK_STARTED, json!({"summary": "turn started"}))],
            "turn.completed" => vec![ev(
                types::TASK_COMPLETED,
                json!({"usage": v.get("usage"), "summary": "turn completed"}),
            )],
            "turn.failed" => {
                let msg = v
                    .pointer("/error/message")
                    .and_then(Value::as_str)
                    .unwrap_or("turn failed");
                vec![ev(types::TASK_FAILED, json!({"error": clip(msg, 300)}))]
            }
            "error" => {
                let msg = v.get("message").and_then(Value::as_str).unwrap_or("error");
                vec![ev("agent.error", json!({"error": clip(msg, 300)}))]
            }
            "item.started" | "item.updated" | "item.completed" => {
                let (ity, summary) = item_summary(&item);
                let done = kind == "item.completed";
                match ity.as_str() {
                    "command_execution" | "file_change" | "mcp_tool_call" | "web_search" => {
                        let exit = item.get("exit_code").and_then(Value::as_i64);
                        let status = item.get("status").and_then(Value::as_str);
                        let success = match (exit, status) {
                            (Some(c), _) => c == 0,
                            (None, Some(st)) => st != "failed",
                            _ => true,
                        };
                        // Full command / touched files for result review.
                        let command = item
                            .get("command")
                            .and_then(Value::as_str)
                            .map(|c| clip(c, 1000));
                        let files: Option<Vec<Value>> =
                            item.get("changes").and_then(Value::as_array).map(|c| {
                                c.iter()
                                    .filter_map(|ch| {
                                        let p = ch.get("path").and_then(Value::as_str)?;
                                        let k = ch
                                            .get("kind")
                                            .and_then(Value::as_str)
                                            .unwrap_or("update");
                                        Some(json!({"path": p, "kind": k}))
                                    })
                                    .take(200)
                                    .collect()
                            });
                        if done {
                            vec![ev(
                                types::AGENT_TOOL_COMPLETED,
                                json!({"tool_name": ity, "summary": summary, "exit_code": exit, "success": success, "result_source": if exit.is_some() { "exit_code" } else { "status" }, "command": command, "files": files, "item_id": item.get("id")}),
                            )]
                        } else if kind == "item.started" {
                            vec![ev(
                                types::AGENT_TOOL_STARTED,
                                json!({"tool_name": ity, "summary": summary, "command": command, "item_id": item.get("id")}),
                            )]
                        } else {
                            vec![]
                        }
                    }
                    "todo_list" => {
                        let items = item
                            .get("items")
                            .and_then(Value::as_array)
                            .cloned()
                            .unwrap_or_default();
                        let total = items.len();
                        let done_n = items
                            .iter()
                            .filter(|i| i.get("completed").and_then(Value::as_bool) == Some(true))
                            .count();
                        // Plan progress is reported as counts, not as work progress.
                        vec![ev(
                            "agent.plan",
                            json!({"todo_done": done_n, "todo_total": total, "summary": format!("계획 {done_n}/{total}")}),
                        )]
                    }
                    "agent_message" if done => {
                        let text = item
                            .get("text")
                            .and_then(Value::as_str)
                            .map(|t| clip(t, super::claude_stream::MAX_TEXT));
                        vec![ev(
                            "agent.message",
                            json!({"summary": summary, "text": text}),
                        )]
                    }
                    "error" if done => vec![ev("agent.error", json!({"error": summary}))],
                    _ => vec![],
                }
            }
            other => vec![ev(
                &format!(
                    "agent.codex.{}",
                    other
                        .replace(|c: char| !c.is_ascii_alphanumeric(), "_")
                        .to_lowercase()
                ),
                json!({}),
            )],
        };
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    pub const SAMPLE: &str = include_str!("../../tests/fixtures/codex-exec.jsonl");

    #[test]
    fn parses_fixture() {
        let ctx = IngestContext {
            host_id: "h".into(),
            project_id: None,
            session_id: "s".into(),
        };
        let a = CodexJsonlAdapter;
        let evs: Vec<AgentDockEvent> = SAMPLE
            .lines()
            .flat_map(|l| a.parse_record(l, &ctx).unwrap())
            .collect();
        let tys: Vec<&str> = evs.iter().map(|e| e.event_type.as_str()).collect();
        assert_eq!(
            tys,
            vec![
                "agent.started",
                "task.started",
                "agent.plan",
                "agent.tool.started",
                "agent.tool.completed",
                "agent.tool.completed",
                "agent.plan",
                "agent.message",
                "task.completed",
                "task.started",
                "agent.tool.started",
                "agent.tool.completed",
                "task.failed",
            ]
        );
        assert_eq!(evs[4].payload["exit_code"], 0);
        assert_eq!(
            evs[5].payload["summary"],
            "file_change: add src/new.rs, update src/lib.rs"
        );
        assert_eq!(evs[11].payload["success"], false);
        for e in &evs {
            e.validate().unwrap();
        }
        assert!(a
            .parse_record("Reading prompt from stdin...", &ctx)
            .unwrap()
            .is_empty());
        assert!(a.parse_record("{broken", &ctx).is_err());
    }

    /// Output recorded from a real `codex exec --json` run (codex-cli 0.167.0,
    /// read-only sandbox, one shell command). Not hand-written.
    #[test]
    fn parses_real_codex_0_167_output() {
        let ctx = IngestContext {
            host_id: "h".into(),
            project_id: None,
            session_id: "s".into(),
        };
        let a = CodexJsonlAdapter;
        let real = include_str!("../../tests/fixtures/codex-0.167-real.jsonl");
        let evs: Vec<AgentDockEvent> = real
            .lines()
            .flat_map(|l| a.parse_record(l, &ctx).expect("every real line parses"))
            .collect();
        let tys: Vec<&str> = evs.iter().map(|e| e.event_type.as_str()).collect();
        assert_eq!(
            tys,
            vec![
                "agent.started",
                "task.started",
                "agent.message",
                "agent.tool.started",
                "agent.tool.completed",
                "agent.message",
                "task.completed",
            ]
        );
        let tool = &evs[4].payload;
        assert_eq!(tool["exit_code"], 0);
        assert_eq!(tool["success"], true);
        assert!(
            tool["summary"].as_str().unwrap().contains("cat note.txt"),
            "{tool}"
        );
        assert_eq!(evs[5].payload["summary"], "done");
        for e in &evs {
            e.validate().unwrap();
        }
    }

    fn parse_all(text: &str) -> Vec<AgentDockEvent> {
        let ctx = IngestContext {
            host_id: "h".into(),
            project_id: None,
            session_id: "s".into(),
        };
        let evs: Vec<AgentDockEvent> = text
            .lines()
            .flat_map(|l| {
                CodexJsonlAdapter
                    .parse_record(l, &ctx)
                    .expect("every real line parses")
            })
            .collect();
        for e in &evs {
            e.validate().unwrap();
        }
        evs
    }

    /// Real codex-cli 0.167.0, `-s workspace-write`, file edited with apply_patch.
    #[test]
    fn parses_real_codex_0_167_file_change() {
        let evs = parse_all(include_str!(
            "../../tests/fixtures/codex-0.167-real-file-change.jsonl"
        ));
        let tys: Vec<&str> = evs.iter().map(|e| e.event_type.as_str()).collect();
        assert_eq!(
            tys,
            vec![
                "agent.started",
                "task.started",
                "agent.message",
                "agent.tool.started",
                "agent.tool.completed",
                "agent.tool.started",
                "agent.tool.completed",
                "agent.message",
                "task.completed",
            ]
        );
        assert_eq!(
            evs[4].payload["summary"],
            "file_change: update /work/proj/a.txt"
        );
        assert_eq!(evs[4].payload["tool_name"], "file_change");
        assert_eq!(evs[6].payload["exit_code"], 0);
    }

    /// Real codex-cli 0.167.0 failing turn (unsupported model).
    #[test]
    fn parses_real_codex_0_167_error() {
        let evs = parse_all(include_str!(
            "../../tests/fixtures/codex-0.167-real-error.jsonl"
        ));
        let tys: Vec<&str> = evs.iter().map(|e| e.event_type.as_str()).collect();
        assert_eq!(
            tys,
            vec![
                "agent.started",
                "agent.error",
                "task.started",
                "agent.error",
                "task.failed",
            ]
        );
        let failed = evs.last().unwrap();
        assert!(
            failed.payload.to_string().contains("not supported"),
            "{}",
            failed.payload
        );
    }
}
