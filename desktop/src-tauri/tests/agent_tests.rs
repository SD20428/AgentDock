//! Phase 3/4 integration tests: Codex JSONL, training JSONL (stdout and file
//! follow), Claude Code hooks → observed sessions + sub-agent tree, and
//! notifications.

#![cfg(windows)]

mod common;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use agentdock_lib::adapters::claude::parse_hook;
use agentdock_lib::adapters::shell::ShellKind;
use agentdock_lib::core::event_bus::BusMessage;
use agentdock_lib::core::notify::{NotificationManager, NotificationSettings};
use agentdock_lib::core::process::program_on_path;
use agentdock_lib::core::session::{SessionSnapshot, SessionSpec};
use agentdock_lib::core::state::SessionState;
use common::*;
use serde_json::json;

const T: Duration = Duration::from_secs(90);

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..")
}

fn fixture(name: &str) -> String {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join(name)
        .display()
        .to_string()
}

fn adapter_spec(command: &str, adapter: &str) -> SessionSpec {
    SessionSpec {
        adapter: Some(adapter.into()),
        ..ps(command)
    }
}

#[test]
fn codex_jsonl_session() {
    let h = harness();
    let s = h
        .mgr
        .create_session(adapter_spec(
            &format!(
                "Get-Content -Encoding UTF8 '{}'",
                fixture("codex-exec.jsonl")
            ),
            "codex_jsonl",
        ))
        .unwrap();
    assert_eq!(s.io_mode, "pipe", "adapter sessions default to pipes");
    assert_eq!(s.agent.as_deref(), Some("codex"));
    let done = wait_terminal(&h.mgr, &s.id, T);
    assert_eq!(done.state, SessionState::Completed);
    assert_eq!(done.tool_calls, 3, "{done:#?}");
    assert_eq!(done.plan.as_ref().map(|p| (p.done, p.total)), Some((1, 2)));
    assert_eq!(done.adapter_errors, 0);
    let tys: Vec<String> = h
        .storage
        .list_events(Some(&s.id), None, 100)
        .unwrap()
        .into_iter()
        .rev()
        .map(|e| e.event_type)
        .collect();
    for t in [
        "agent.started",
        "agent.tool.started",
        "agent.tool.completed",
        "agent.plan",
        "agent.message",
        "task.completed",
        "task.failed",
        "process.exited",
    ] {
        assert!(tys.contains(&t.to_string()), "{t} in {tys:?}");
    }
    assert!(
        done.progress.is_none(),
        "Codex reports no work progress => no percentage"
    );
}

fn py() -> Option<&'static str> {
    if program_on_path("py") {
        Some("py")
    } else {
        None
    }
}

/// TC-05 (scaled): 50-epoch training script, progress + loss updates, determinate progress.
#[test]
fn training_jsonl_stdout_50_epochs() {
    let Some(py) = py() else {
        eprintln!("SKIPPED: python launcher not found");
        return;
    };
    let h = harness();
    let script = root().join("src-tauri/tests/support/training_jsonl_writer.py");
    let s = h
        .mgr
        .create_session(adapter_spec(
            &format!("& {py} '{}' --epochs 50 --delay 0.04", script.display()),
            "training_jsonl",
        ))
        .unwrap();
    let mid = wait_for(&h.mgr, &s.id, T, |s| {
        s.progress.is_some_and(|p| p > 0.2 && p < 0.9)
    });
    assert_eq!(mid.state, SessionState::Running);
    let tr = mid.training.clone().expect("training info");
    assert_eq!(tr.total_epochs, Some(50.0));
    assert!(tr.loss.is_some() && tr.accuracy.is_some());
    assert!(
        tr.eta_secs.is_some(),
        "ETA estimate once enough points exist"
    );
    let done = wait_terminal(&h.mgr, &s.id, T);
    assert_eq!(done.state, SessionState::Completed);
    assert_eq!(done.progress, Some(1.0));
    assert_eq!(done.training.as_ref().unwrap().status, "completed");
    let hist = h.mgr.training_metrics(&s.id);
    assert_eq!(hist.len(), 50, "one metric point per epoch");
    assert!(
        hist.first().unwrap().loss.unwrap() > hist.last().unwrap().loss.unwrap(),
        "loss decreases"
    );
}

#[test]
fn training_failure_reported() {
    let Some(py) = py() else { return };
    let h = harness();
    let script = root().join("src-tauri/tests/support/training_jsonl_writer.py");
    let s = h
        .mgr
        .create_session(adapter_spec(
            &format!(
                "& {py} '{}' --epochs 20 --delay 0.01 --fail-at 5",
                script.display()
            ),
            "training_jsonl",
        ))
        .unwrap();
    let done = wait_terminal(&h.mgr, &s.id, T);
    assert_eq!(done.state, SessionState::Failed);
    assert!(
        done.state_reason.contains("training failed"),
        "{}",
        done.state_reason
    );
    assert_eq!(
        done.training.as_ref().unwrap().error.as_deref(),
        Some("CUDA out of memory (simulated)")
    );
}

/// Training log followed from a file (script output not parsed).
#[test]
fn training_jsonl_file_follow() {
    let h = harness();
    let dir = std::env::temp_dir().join(format!("agentdock-tail-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let log = dir.join("train.jsonl");
    std::fs::write(
        &log,
        "{\"type\":\"training.progress\",\"epoch\":99,\"total_epochs\":100}\n",
    )
    .unwrap(); // old content, must be skipped
    let cmd = format!(
        "1..4 | ForEach-Object {{ Add-Content -Encoding UTF8 -Path '{p}' -Value ('{{\"type\":\"training.progress\",\"epoch\":' + $_ + ',\"total_epochs\":4,\"loss\":' + (1.0/$_) + '}}'); Start-Sleep -Milliseconds 400 }}",
        p = log.display()
    );
    let s = h
        .mgr
        .create_session(SessionSpec {
            jsonl_file: Some(log.display().to_string()),
            ..ps(&cmd)
        })
        .unwrap();
    assert_eq!(s.adapter.as_deref(), Some("training_jsonl"));
    let done = wait_terminal(&h.mgr, &s.id, T);
    assert_eq!(done.state, SessionState::Completed);
    assert_eq!(done.progress, Some(1.0));
    assert_eq!(
        h.mgr.training_metrics(&s.id).len(),
        4,
        "pre-existing lines are not replayed"
    );
}

fn hook(h: &Harness, payload: serde_json::Value) {
    for ev in parse_hook(&payload, "test-host").unwrap() {
        h.mgr.dispatch(ev);
    }
}

fn snap(h: &Harness, id: &str) -> SessionSnapshot {
    h.mgr.snapshot(id).expect("observed session exists")
}

/// TC-03 (simulated payloads): Claude session lifecycle and sub-agent tree.
#[test]
fn claude_hooks_observed_session() {
    let h = harness();
    let sid = "11111111-2222-3333-4444-555555555555";
    let key = format!("claude-{sid}");
    hook(
        &h,
        json!({"hook_event_name":"SessionStart","session_id":sid,"cwd":"C:\\work\\demo","source":"startup"}),
    );
    let s = snap(&h, &key);
    assert_eq!(s.kind, "observed");
    assert_eq!(s.agent.as_deref(), Some("claude_code"));
    assert_eq!(s.name, "Claude Code · demo");
    assert_eq!(s.state, SessionState::WaitingInput);
    assert!(
        h.mgr.attach_output(&key, Box::new(|_| true)).is_err(),
        "observed sessions are read-only"
    );

    hook(
        &h,
        json!({"hook_event_name":"UserPromptSubmit","session_id":sid,"prompt":"refactor the parser"}),
    );
    assert_eq!(snap(&h, &key).state, SessionState::Running);
    hook(
        &h,
        json!({"hook_event_name":"PreToolUse","session_id":sid,"tool_name":"Bash","tool_input":{"command":"cargo test"}}),
    );
    assert_eq!(
        snap(&h, &key).last_activity.as_deref(),
        Some("Bash: cargo test")
    );
    hook(
        &h,
        json!({"hook_event_name":"SubagentStart","session_id":sid,"agent_id":"ag-1","agent_type":"Explore"}),
    );
    hook(
        &h,
        json!({"hook_event_name":"PreToolUse","session_id":sid,"agent_id":"ag-1","agent_type":"Explore","tool_name":"Grep","tool_input":{"pattern":"fn parse"}}),
    );
    hook(
        &h,
        json!({"hook_event_name":"PostToolUse","session_id":sid,"agent_id":"ag-1","agent_type":"Explore","tool_name":"Grep","tool_input":{"pattern":"fn parse"}}),
    );
    let s = snap(&h, &key);
    assert_eq!(s.subagents.len(), 1);
    assert_eq!(s.subagents[0].agent_type.as_deref(), Some("Explore"));
    assert_eq!(s.subagents[0].state, "RUNNING");
    assert_eq!(s.subagents[0].tool_calls, 1);
    hook(
        &h,
        json!({"hook_event_name":"Notification","session_id":sid,"notification_type":"permission_prompt","message":"Claude needs your permission to use Bash"}),
    );
    assert_eq!(snap(&h, &key).state, SessionState::WaitingApproval);
    hook(
        &h,
        json!({"hook_event_name":"PostToolUse","session_id":sid,"tool_name":"Bash","tool_input":{"command":"cargo test"}}),
    );
    assert_eq!(snap(&h, &key).state, SessionState::Running);
    hook(
        &h,
        json!({"hook_event_name":"SubagentStop","session_id":sid,"agent_id":"ag-1","agent_type":"Explore"}),
    );
    hook(&h, json!({"hook_event_name":"Stop","session_id":sid}));
    let s = snap(&h, &key);
    assert_eq!(s.subagents[0].state, "COMPLETED");
    assert_eq!(s.state, SessionState::WaitingInput);
    hook(
        &h,
        json!({"hook_event_name":"SessionEnd","session_id":sid,"reason":"prompt_input_exit"}),
    );
    let s = snap(&h, &key);
    assert_eq!(s.state, SessionState::Completed);
    assert!(!s.live);
    // Resume of the same Claude session starts a new lifecycle.
    hook(
        &h,
        json!({"hook_event_name":"SessionStart","session_id":sid,"source":"resume"}),
    );
    let s = snap(&h, &key);
    assert!(s.live);
    assert_eq!(s.state, SessionState::WaitingInput);
    // Everything persisted and the snapshot survives a restart (stored copy).
    assert!(h.storage.get_session(&key).unwrap().is_some());
    assert!(h.storage.list_events(Some(&key), None, 100).unwrap().len() >= 14);
}

fn notifier(h: &Harness, settings: NotificationSettings) -> Arc<NotificationManager> {
    let n = Arc::new(NotificationManager::new(
        h.storage.clone(),
        h.bus.clone(),
        settings,
    ));
    h.mgr.set_notifier(n.clone());
    n
}

#[test]
fn notifications_for_failure_completion_and_approval() {
    let h = harness();
    notifier(
        &h,
        NotificationSettings {
            completed: false,
            cooldown_secs: 30,
            ..Default::default()
        },
    );
    let mut rx = h.bus.subscribe();
    let ok = h.mgr.create_session(ps("Write-Output ok")).unwrap();
    let bad = h.mgr.create_session(ps("exit 3")).unwrap();
    wait_terminal(&h.mgr, &ok.id, T);
    wait_terminal(&h.mgr, &bad.id, T);
    let sid = "n-1";
    hook(
        &h,
        json!({"hook_event_name":"SessionStart","session_id":sid,"source":"startup"}),
    );
    hook(
        &h,
        json!({"hook_event_name":"UserPromptSubmit","session_id":sid,"prompt":"x"}),
    );
    hook(
        &h,
        json!({"hook_event_name":"Notification","session_id":sid,"message":"Claude needs your permission to use Bash"}),
    );
    hook(
        &h,
        json!({"hook_event_name":"PostToolUse","session_id":sid,"tool_name":"Bash"}),
    );
    hook(
        &h,
        json!({"hook_event_name":"Notification","session_id":sid,"message":"Claude needs your permission to use Edit"}),
    );
    std::thread::sleep(Duration::from_millis(200));
    let stored = h.storage.list_notifications(50).unwrap();
    let kinds: Vec<&str> = stored.iter().map(|n| n.kind.as_str()).collect();
    assert!(kinds.contains(&"failed"), "{kinds:?}");
    assert!(
        !kinds.contains(&"completed"),
        "disabled kind is not emitted: {kinds:?}"
    );
    assert_eq!(
        kinds.iter().filter(|k| **k == "waiting_approval").count(),
        1,
        "cooldown limits repeats: {kinds:?}"
    );
    assert!(
        !kinds.contains(&"waiting_input"),
        "a fresh session waiting for its first prompt is not notified"
    );
    let mut pushed = 0;
    while let Ok(m) = rx.try_recv() {
        if matches!(m, BusMessage::Notification(_)) {
            pushed += 1;
        }
    }
    assert_eq!(pushed, stored.len());
    assert_eq!(
        h.storage.mark_notifications_read(None).unwrap(),
        stored.len()
    );
}

#[test]
fn notifications_workspace_conflict_and_stall() {
    let h = harness();
    let n = notifier(
        &h,
        NotificationSettings {
            stall_after_secs: 30,
            ..Default::default()
        },
    );
    let dir = std::env::temp_dir().display().to_string();
    let shell = h
        .mgr
        .create_session(SessionSpec {
            cwd: Some(dir.clone()),
            ..ps("Start-Sleep -Seconds 4")
        })
        .unwrap();
    hook(
        &h,
        json!({"hook_event_name":"SessionStart","session_id":"c-1","cwd":dir,"source":"startup"}),
    );
    hook(
        &h,
        json!({"hook_event_name":"UserPromptSubmit","session_id":"c-1","prompt":"x"}),
    );
    let t0 = Instant::now();
    loop {
        let kinds: Vec<String> = h
            .storage
            .list_notifications(20)
            .unwrap()
            .into_iter()
            .map(|n| n.kind)
            .collect();
        if kinds.contains(&"workspace_conflict".to_string()) {
            break;
        }
        assert!(
            t0.elapsed() < Duration::from_secs(10),
            "conflict notification expected: {kinds:?}"
        );
        std::thread::sleep(Duration::from_millis(200));
    }
    // Stall: evaluate with a clock 60 s in the future.
    let snaps: Vec<SessionSnapshot> = h
        .mgr
        .list_sessions()
        .into_iter()
        .filter(|s| s.live)
        .collect();
    n.on_tick(
        &snaps,
        (chrono::Local::now() + chrono::Duration::seconds(60)).fixed_offset(),
    );
    let kinds: Vec<String> = h
        .storage
        .list_notifications(20)
        .unwrap()
        .into_iter()
        .map(|n| n.kind)
        .collect();
    assert!(kinds.contains(&"stalled".to_string()), "{kinds:?}");
    h.mgr.stop(&shell.id).ok();
    let _ = ShellKind::Powershell;
}
