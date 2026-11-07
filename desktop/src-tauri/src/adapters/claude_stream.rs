//! Claude Code print-mode adapter: `claude -p --output-format stream-json --verbose`.
//!
//! Line format (one JSON object per line):
//! * `{"type":"system","subtype":"init","session_id":"…","model":"…","cwd":"…"}`
//! * `{"type":"assistant","message":{"content":[{"type":"text","text":"…"},{"type":"tool_use","id":"…","name":"Bash","input":{…}}]}}`
//! * `{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"…","is_error":false}]}}`
//! * `{"type":"result","subtype":"success","is_error":false,"result":"…","session_id":"…","num_turns":1}`
//!
//! Non-JSON lines are ignored; unknown types are not turned into events.
//! Used by AgentDock-managed agent runs (`orchestrator`), where the runtime
//! session id is needed to continue the conversation (`--resume`).

use std::collections::HashMap;
use std::sync::Mutex;

use serde_json::{json, Value};

use super::claude::{clip, tool_summary, AGENT};
use super::{IngestAdapter, IngestContext};
use crate::core::event::{sources, types, AgentDockEvent, Confidence};

/// Max characters of an assistant message / final result kept in an event.
pub const MAX_TEXT: usize = 8000;

#[derive(Default)]
pub struct ClaudeStreamAdapter {
    /// tool_use id → tool name (a tool result only carries the id).
    tools: Mutex<HashMap<String, String>>,
}

impl ClaudeStreamAdapter {
    pub fn new() -> Self {
        Self::default()
    }
}

impl IngestAdapter for ClaudeStreamAdapter {
    fn id(&self) -> &'static str {
        "claude_stream"
    }

    fn reset(&self) {
        self.tools.lock().unwrap().clear();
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
            }
            AgentDockEvent::new(
                &ctx.host_id,
                ctx.project_id.clone(),
                &ctx.session_id,
                sources::CLAUDE_STREAM,
                ty,
                Confidence::Observed,
                payload,
            )
        };
        let mut out = Vec::new();
        match kind {
            "system" if v.get("subtype").and_then(Value::as_str) == Some("init") => {
                out.push(ev(
                    types::AGENT_STARTED,
                    json!({
                        "runtime_session_id": v.get("session_id"),
                        "model": v.get("model"),
                        "cwd": v.get("cwd"),
                        "summary": "Claude Code 실행 시작",
                    }),
                ));
            }
            "assistant" => {
                let content = v
                    .pointer("/message/content")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                for c in content {
                    match c.get("type").and_then(Value::as_str) {
                        Some("text") => {
                            let text = c.get("text").and_then(Value::as_str).unwrap_or("");
                            if text.trim().is_empty() {
                                continue;
                            }
                            out.push(ev(
                                "agent.message",
                                json!({
                                    "text": clip(text, MAX_TEXT),
                                    "summary": clip(&text.replace(['\r', '\n'], " "), 160),
                                }),
                            ));
                        }
                        Some("tool_use") => {
                            let name = c.get("name").and_then(Value::as_str).unwrap_or("tool");
                            let id = c.get("id").and_then(Value::as_str).unwrap_or("");
                            if !id.is_empty() {
                                let mut t = self.tools.lock().unwrap();
                                if t.len() > 4096 {
                                    t.clear();
                                }
                                t.insert(id.to_string(), name.to_string());
                            }
                            let input = c.get("input");
                            let command = (name == "Bash")
                                .then(|| {
                                    input.and_then(|i| i.get("command")).and_then(Value::as_str)
                                })
                                .flatten()
                                .map(|c| clip(c, 1000));
                            out.push(ev(
                                types::AGENT_TOOL_STARTED,
                                json!({
                                    "tool_name": name,
                                    "summary": tool_summary(name, input),
                                    "tool_use_id": id,
                                    "command": command,
                                }),
                            ));
                        }
                        _ => {}
                    }
                }
            }
            "user" => {
                let content = v
                    .pointer("/message/content")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                for c in content {
                    if c.get("type").and_then(Value::as_str) != Some("tool_result") {
                        continue;
                    }
                    let id = c.get("tool_use_id").and_then(Value::as_str).unwrap_or("");
                    let name = self
                        .tools
                        .lock()
                        .unwrap()
                        .remove(id)
                        .unwrap_or_else(|| "tool".into());
                    let is_error = c.get("is_error").and_then(Value::as_bool).unwrap_or(false);
                    out.push(ev(
                        types::AGENT_TOOL_COMPLETED,
                        json!({
                            "tool_name": name,
                            "summary": format!("{name} {}", if is_error { "오류" } else { "완료" }),
                            "tool_use_id": id,
                            // Claude Code's own report of the tool call, not an
                            // independent check of e.g. a command's exit code.
                            "success": !is_error,
                            "result_source": "claude_stream",
                        }),
                    ));
                }
            }
            "result" => {
                let is_error = v.get("is_error").and_then(Value::as_bool).unwrap_or(false)
                    || v.get("subtype").and_then(Value::as_str) != Some("success");
                let text = v.get("result").and_then(Value::as_str).unwrap_or("");
                out.push(ev(
                    "agent.result",
                    json!({
                        "result": clip(text, MAX_TEXT),
                        "is_error": is_error,
                        "subtype": v.get("subtype"),
                        "runtime_session_id": v.get("session_id"),
                        "num_turns": v.get("num_turns"),
                        "total_cost_usd": v.get("total_cost_usd"),
                        "usage": v.get("usage"),
                        "summary": clip(&text.replace(['\r', '\n'], " "), 160),
                    }),
                ));
                if is_error {
                    out.push(ev(
                        types::TASK_FAILED,
                        json!({"error": clip(if text.is_empty() { "Claude Code 실행 오류" } else { text }, 300)}),
                    ));
                } else {
                    out.push(ev(types::TASK_COMPLETED, json!({"summary": "응답 완료"})));
                }
            }
            _ => {}
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ctx() -> IngestContext {
        IngestContext {
            host_id: "h".into(),
            project_id: Some("p".into()),
            session_id: "s".into(),
        }
    }

    #[test]
    fn parses_stream_json() {
        let a = ClaudeStreamAdapter::new();
        let c = ctx();
        assert!(a.parse_record("not json", &c).unwrap().is_empty());
        let e = a
            .parse_record(
                r#"{"type":"system","subtype":"init","session_id":"abc","model":"m"}"#,
                &c,
            )
            .unwrap();
        assert_eq!(e[0].event_type, types::AGENT_STARTED);
        assert_eq!(e[0].payload["runtime_session_id"], "abc");
        let e = a
            .parse_record(
                r#"{"type":"assistant","message":{"content":[{"type":"text","text":"계획"},{"type":"tool_use","id":"t1","name":"Bash","input":{"command":"ls"}}]}}"#,
                &c,
            )
            .unwrap();
        assert_eq!(e.len(), 2);
        assert_eq!(e[0].event_type, "agent.message");
        assert_eq!(e[0].payload["text"], "계획");
        assert_eq!(e[1].payload["command"], "ls");
        let e = a
            .parse_record(
                r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t1","is_error":true}]}}"#,
                &c,
            )
            .unwrap();
        assert_eq!(e[0].payload["tool_name"], "Bash");
        assert_eq!(e[0].payload["success"], false);
        let e = a
            .parse_record(
                r#"{"type":"result","subtype":"success","is_error":false,"result":"done","session_id":"abc","num_turns":2}"#,
                &c,
            )
            .unwrap();
        assert_eq!(e[0].event_type, "agent.result");
        assert_eq!(e[0].payload["result"], "done");
        assert_eq!(e[1].event_type, types::TASK_COMPLETED);
        for x in &e {
            x.validate().unwrap();
        }
    }
}
