//! Claude Code hooks adapter.
//!
//! Translates the JSON a Claude Code command hook receives on stdin into
//! AgentDock events. Observation only: the forwarder prints nothing and always
//! exits 0, so it never influences Claude Code's permission decisions.
//!
//! Session ids are namespaced as `claude-<session_id>`.

use serde_json::{json, Map, Value};

use crate::core::event::{sources, types, AgentDockEvent, Confidence};
use crate::security::mask_secrets;

pub const AGENT: &str = "claude_code";

pub fn session_key(claude_session_id: &str) -> String {
    format!("claude-{claude_session_id}")
}

pub fn clip(s: &str, n: usize) -> String {
    let m = mask_secrets(s.trim());
    let mut out: String = m.chars().take(n).collect();
    if m.chars().count() > n {
        out.push('…');
    }
    out
}

/// One-line, masked summary of a tool call input.
pub fn tool_summary(tool: &str, input: Option<&Value>) -> String {
    let Some(input) = input.and_then(Value::as_object) else {
        return tool.to_string();
    };
    let pick = |keys: &[&str]| {
        keys.iter()
            .find_map(|k| input.get(*k).and_then(Value::as_str))
            .map(str::to_string)
    };
    let detail = pick(&[
        "command",
        "file_path",
        "path",
        "pattern",
        "url",
        "query",
        "description",
        "prompt",
        "notebook_path",
    ])
    .or_else(|| input.values().find_map(Value::as_str).map(str::to_string))
    .unwrap_or_default();
    if detail.is_empty() {
        tool.to_string()
    } else {
        format!("{tool}: {}", clip(&detail.replace(['\r', '\n'], " "), 160))
    }
}

/// Fields kept for result review: the full (masked, bounded) shell command of a
/// Bash call and the files an editing tool touched. Only what the hook carries.
fn tool_details(tool: &str, input: Option<&Value>, out: &mut Map<String, Value>) {
    let Some(input) = input.and_then(Value::as_object) else {
        return;
    };
    let get = |k: &str| input.get(k).and_then(Value::as_str);
    if tool == "Bash" {
        if let Some(c) = get("command") {
            out.insert("command".into(), json!(clip(c, 1000)));
        }
    }
    if matches!(tool, "Edit" | "Write" | "MultiEdit" | "NotebookEdit") {
        if let Some(f) = get("file_path").or_else(|| get("notebook_path")) {
            out.insert(
                "files".into(),
                json!([{"path": f, "kind": if tool == "Write" { "write" } else { "edit" }}]),
            );
        }
    }
}

fn s<'a>(p: &'a Map<String, Value>, k: &str) -> Option<&'a str> {
    p.get(k).and_then(Value::as_str)
}

/// Parse one hook payload. Returns an error only when the payload is not a
/// Claude hook object at all.
pub fn parse_hook(payload: &Value, host_id: &str) -> Result<Vec<AgentDockEvent>, String> {
    let p = payload
        .as_object()
        .ok_or("hook payload must be a JSON object")?;
    let hook = s(p, "hook_event_name").ok_or("missing hook_event_name")?;
    let sid = s(p, "session_id").ok_or("missing session_id")?;
    if sid.is_empty() || sid.len() > 100 {
        return Err("invalid session_id".into());
    }
    let session = session_key(sid);
    let cwd = s(p, "cwd").map(str::to_string);
    let agent_id = s(p, "agent_id").map(str::to_string);
    let agent_type = s(p, "agent_type").map(str::to_string);

    let base = |ty: &str, mut payload: Value| {
        if let Some(o) = payload.as_object_mut() {
            o.insert("agent".into(), json!(AGENT));
            o.insert("hook".into(), json!(hook));
            if let Some(c) = &cwd {
                o.entry("cwd").or_insert(json!(c));
            }
            if let Some(a) = &agent_id {
                o.entry("agent_id").or_insert(json!(a));
            }
            if let Some(t) = &agent_type {
                o.entry("agent_type").or_insert(json!(t));
            }
        }
        AgentDockEvent::new(
            host_id,
            None,
            &session,
            sources::CLAUDE_HOOK,
            ty,
            Confidence::Observed,
            payload,
        )
    };

    let tool = s(p, "tool_name").unwrap_or("tool");
    let mut out = Vec::new();
    match hook {
        "SessionStart" => {
            let source = s(p, "source").unwrap_or("startup");
            out.push(base(
                types::SESSION_STARTED,
                json!({"source": source, "model": p.get("model")}),
            ));
            // After start-up/resume/clear Claude Code waits for a prompt. A
            // "compact" start happens mid-turn, so it says nothing about input.
            if source != "compact" {
                out.push(base(
                    types::SESSION_WAITING_INPUT,
                    json!({"reason": "세션 시작 — 프롬프트 대기"}),
                ));
            }
        }
        "UserPromptSubmit" => {
            let prompt = s(p, "prompt").map(|t| clip(t, 120));
            out.push(base(
                types::TASK_STARTED,
                json!({"summary": prompt.map(|t| format!("프롬프트: {t}"))}),
            ));
        }
        "PreToolUse" => {
            let mut payload = json!({"tool_name": tool, "summary": tool_summary(tool, p.get("tool_input")), "tool_use_id": p.get("tool_use_id")});
            tool_details(tool, p.get("tool_input"), payload.as_object_mut().unwrap());
            out.push(base(types::AGENT_TOOL_STARTED, payload));
        }
        "PostToolUse" => {
            // `success` = Claude Code reported no tool error (its own report,
            // not an independent check of the command's result).
            let mut payload = json!({"tool_name": tool, "summary": tool_summary(tool, p.get("tool_input")), "success": true, "result_source": "claude_hook", "tool_use_id": p.get("tool_use_id")});
            tool_details(tool, p.get("tool_input"), payload.as_object_mut().unwrap());
            out.push(base(types::AGENT_TOOL_COMPLETED, payload));
        }
        "PostToolUseFailure" => {
            let err = s(p, "error").map(|e| clip(e, 200));
            let mut payload = json!({"tool_name": tool, "summary": tool_summary(tool, p.get("tool_input")), "success": false, "result_source": "claude_hook", "error": err, "tool_use_id": p.get("tool_use_id")});
            tool_details(tool, p.get("tool_input"), payload.as_object_mut().unwrap());
            out.push(base(types::AGENT_TOOL_COMPLETED, payload));
        }
        "Notification" => {
            let msg = s(p, "message").unwrap_or("");
            let kind = s(p, "notification_type").unwrap_or("");
            let lower = msg.to_lowercase();
            let payload = json!({"message": clip(msg, 200), "notification_type": kind});
            if kind == "permission_prompt" || (kind.is_empty() && lower.contains("permission")) {
                out.push(base(types::SESSION_WAITING_APPROVAL, payload));
            } else if kind == "idle_prompt"
                || (kind.is_empty() && lower.contains("waiting for your input"))
            {
                out.push(base(types::SESSION_WAITING_INPUT, payload));
            } else {
                out.push(base("agent.notification", payload));
            }
        }
        "Stop" => {
            out.push(base(types::TASK_COMPLETED, json!({"summary": "응답 완료"})));
            out.push(base(
                types::SESSION_WAITING_INPUT,
                json!({"reason": "응답 완료 — 다음 입력 대기"}),
            ));
        }
        "SubagentStart" => {
            // The delegated task, only when the hook carries one.
            let task = ["prompt", "description", "task"]
                .iter()
                .find_map(|k| s(p, k))
                .map(|t| clip(t, 300));
            let mut ev = base(types::AGENT_SUBAGENT_STARTED, json!({"task": task}));
            ev.parent_session_id = Some(session.clone());
            out.push(ev);
        }
        "SubagentStop" => {
            // Completion summary only when the hook carries the final message.
            let summary = s(p, "last_assistant_message").map(|t| clip(t, 400));
            let mut ev = base(
                types::AGENT_SUBAGENT_STOPPED,
                json!({"result_summary": summary}),
            );
            ev.parent_session_id = Some(session.clone());
            out.push(ev);
        }
        "SessionEnd" => {
            out.push(base(
                types::SESSION_COMPLETED,
                json!({"reason": s(p, "reason").unwrap_or("other"), "summary": format!("세션 종료 ({})", s(p, "reason").unwrap_or("other"))}),
            ));
        }
        "PreCompact" => out.push(base("agent.compact", json!({"trigger": s(p, "trigger")}))),
        other => out.push(base("agent.hook", json!({"hook_event_name": other}))),
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn types_of(evs: &[AgentDockEvent]) -> Vec<&str> {
        evs.iter().map(|e| e.event_type.as_str()).collect()
    }

    #[test]
    fn maps_core_hooks() {
        let h = "host";
        let start = parse_hook(&json!({"hook_event_name":"SessionStart","session_id":"abc","cwd":"C:\\p","source":"startup"}), h).unwrap();
        assert_eq!(
            types_of(&start),
            vec!["session.started", "session.waiting_input"]
        );
        assert_eq!(start[0].session_id, "claude-abc");
        assert_eq!(start[0].payload["cwd"], "C:\\p");
        let compact = parse_hook(
            &json!({"hook_event_name":"SessionStart","session_id":"abc","source":"compact"}),
            h,
        )
        .unwrap();
        assert_eq!(types_of(&compact), vec!["session.started"]);

        let pre = parse_hook(&json!({"hook_event_name":"PreToolUse","session_id":"abc","tool_name":"Bash","tool_input":{"command":"npm test -- --token=abcdef123"}}), h).unwrap();
        assert_eq!(pre[0].event_type, "agent.tool.started");
        let summary = pre[0].payload["summary"].as_str().unwrap();
        assert!(summary.starts_with("Bash: npm test"));
        assert!(!summary.contains("abcdef123"), "masked: {summary}");

        let fail = parse_hook(&json!({"hook_event_name":"PostToolUseFailure","session_id":"abc","tool_name":"Bash","error":"boom"}), h).unwrap();
        assert_eq!(fail[0].payload["success"], false);

        let perm = parse_hook(&json!({"hook_event_name":"Notification","session_id":"abc","message":"Claude needs your permission to use Bash"}), h).unwrap();
        assert_eq!(perm[0].event_type, "session.waiting_approval");
        let idle = parse_hook(&json!({"hook_event_name":"Notification","session_id":"abc","notification_type":"idle_prompt","message":"x"}), h).unwrap();
        assert_eq!(idle[0].event_type, "session.waiting_input");
        let other = parse_hook(&json!({"hook_event_name":"Notification","session_id":"abc","notification_type":"auth_success","message":"ok"}), h).unwrap();
        assert_eq!(other[0].event_type, "agent.notification");

        let stop = parse_hook(&json!({"hook_event_name":"Stop","session_id":"abc"}), h).unwrap();
        assert_eq!(
            types_of(&stop),
            vec!["task.completed", "session.waiting_input"]
        );

        let sub = parse_hook(&json!({"hook_event_name":"SubagentStart","session_id":"abc","agent_id":"a1","agent_type":"Explore"}), h).unwrap();
        assert_eq!(sub[0].event_type, "agent.subagent.started");
        assert_eq!(sub[0].payload["agent_id"], "a1");
        assert_eq!(sub[0].parent_session_id.as_deref(), Some("claude-abc"));

        let end = parse_hook(&json!({"hook_event_name":"SessionEnd","session_id":"abc","reason":"prompt_input_exit"}), h).unwrap();
        assert_eq!(end[0].event_type, "session.completed");
        for e in start.iter().chain(&pre).chain(&end) {
            e.validate().unwrap();
        }
    }

    #[test]
    fn rejects_garbage() {
        assert!(parse_hook(&json!([1]), "h").is_err());
        assert!(parse_hook(&json!({"session_id":"x"}), "h").is_err());
        assert!(parse_hook(&json!({"hook_event_name":"Stop"}), "h").is_err());
    }
}
