//! Event integrity through `SessionManager::dispatch` (headless, any OS):
//! secret masking on every storage path, ignored events without side effects,
//! and lifecycle rules for observed sessions (delayed start, resume, duplicates,
//! supervisor restart over the same database).

mod common;

use std::sync::Arc;

use agentdock_lib::adapters::{line_adapter, IngestContext};
use agentdock_lib::core::event::{sources, types, AgentDockEvent, Confidence};
use agentdock_lib::core::event_bus::EventBus;
use agentdock_lib::core::process::ProcessManager;
use agentdock_lib::core::session::{CoreSettings, SessionManager};
use agentdock_lib::core::state::{ApplyOutcome, SessionState};
use agentdock_lib::storage::StorageManager;
use common::*;
use serde_json::{json, Value};

const SECRETS: [&str; 5] = [
    "hunter2",
    "sk-proj-abcdefghijklmnopqrstuvwx",
    "plain-db-pass",
    "hf_rawtokenvalue",
    "abcdefghijklmnop.qrstu",
];

fn assert_clean(what: &str, text: &str) {
    for s in SECRETS {
        assert!(!text.contains(s), "{what} leaked {s:?}: {text}");
    }
}

fn ev_at(sid: &str, ty: &str, ts: &str, payload: Value) -> AgentDockEvent {
    let mut e = AgentDockEvent::new(
        "test-host",
        None,
        sid,
        sources::CLAUDE_HOOK,
        ty,
        Confidence::Observed,
        payload,
    );
    e.timestamp = ts.into();
    e
}

fn ts(sec: u32) -> String {
    format!("2026-11-06T10:00:{sec:02}.000000+09:00")
}

fn manager_on(storage: Arc<StorageManager>) -> SessionManager {
    SessionManager::new(
        "test-host",
        EventBus::new(4096),
        storage,
        ProcessManager::native(),
        CoreSettings::default(),
    )
}

#[test]
fn secrets_masked_on_every_event_path() {
    let h = harness();
    let mut rx = h.bus.subscribe();

    // 1. External ingest_event (Python prototype / RPC) with nested secrets.
    let ext = ev_at(
        "ext-1",
        types::AGENT_TOOL_STARTED,
        &ts(1),
        json!({
            "agent": "codex",
            "summary": "run: curl -H 'Authorization: Bearer abcdefghijklmnop.qrstu' api",
            "tool_input": {"env": {"OPENAI_API_KEY": "sk-proj-abcdefghijklmnopqrstuvwx"},
                           "args": ["--password", "x", {"password": "hunter2"}]},
            "exit_code": 0, "success": true, "ratio": 0.25, "note": null
        }),
    );
    assert!(matches!(
        h.mgr.ingest_event(ext.clone()).unwrap(),
        ApplyOutcome::Changed(_) | ApplyOutcome::NoChange
    ));

    // 2. Training JSONL record parsed by the real adapter (all extra keys are kept in the payload).
    let ad = line_adapter("training_jsonl").unwrap();
    let ctx = IngestContext {
        host_id: "test-host".into(),
        project_id: None,
        session_id: "train-1".into(),
    };
    for line in [
        r#"{"type":"training.started","total_epochs":2,"config":{"db_password":"plain-db-pass","hf_token":"hf_rawtokenvalue"}}"#,
        r#"{"type":"training.failed","epoch":1,"total_epochs":2,"error":"auth failed: password=hunter2"}"#,
    ] {
        for e in ad.parse_record(line, &ctx).unwrap() {
            h.mgr.ingest_event(e).unwrap();
        }
    }

    // SQLite query, JSONL export, session snapshots and bus messages carry no raw value.
    let listed = serde_json::to_string(&h.storage.list_events(None, None, 100).unwrap()).unwrap();
    assert_clean("list_events", &listed);
    let mut buf = Vec::new();
    let n = h.storage.export_events_jsonl(None, None, &mut buf).unwrap();
    assert_eq!(n, 3);
    let exported = String::from_utf8(buf).unwrap();
    assert_clean("export", &exported);
    for line in exported.lines() {
        AgentDockEvent::from_json(line)
            .unwrap()
            .validate()
            .expect("masked events still match the v1 schema");
    }
    for id in ["ext-1", "train-1"] {
        let snap = serde_json::to_string(&h.mgr.snapshot(id).unwrap()).unwrap();
        assert_clean("snapshot", &snap);
        let stored = serde_json::to_string(&h.storage.get_session(id).unwrap().unwrap()).unwrap();
        assert_clean("stored session", &stored);
    }
    let mut bus_text = String::new();
    while let Ok(m) = rx.try_recv() {
        bus_text.push_str(&serde_json::to_string(&m).unwrap());
    }
    assert!(!bus_text.is_empty());
    assert_clean("bus", &bus_text);

    // Numbers / booleans / null and the payload keys are preserved.
    let stored = h.storage.list_events(Some("ext-1"), None, 10).unwrap();
    let p = &stored[0].payload;
    assert_eq!(p["exit_code"], 0);
    assert_eq!(p["success"], true);
    assert_eq!(p["ratio"], 0.25);
    assert!(p["note"].is_null());
    assert_eq!(p["tool_input"]["args"][0], "--password");
    let train = h.mgr.snapshot("train-1").unwrap();
    assert_eq!(train.state, SessionState::Failed);
    assert_eq!(train.training.unwrap().total_epochs, Some(2.0));
}

#[test]
fn ignored_events_keep_latest_progress_and_metadata() {
    let h = harness();
    let sid = "tr-late";
    let t = |sec, ty: &str, p: Value| ev_at(sid, ty, &ts(sec), p);
    h.mgr.dispatch(t(
        1,
        types::TRAINING_STARTED,
        json!({"agent": "training", "total_epochs": 10}),
    ));
    h.mgr.dispatch(t(
        8,
        types::TRAINING_PROGRESS,
        json!({"epoch": 8, "total_epochs": 10, "progress": 0.8, "loss": 0.1}),
    ));
    // Past 20 % event delivered after the 80 % one.
    let out = h.mgr.dispatch(t(
        2,
        types::TRAINING_PROGRESS,
        json!({"epoch": 2, "total_epochs": 10, "progress": 0.2, "loss": 0.9}),
    ));
    assert!(matches!(out, ApplyOutcome::Ignored(_)), "{out:?}");
    let s = h.mgr.snapshot(sid).unwrap();
    assert_eq!(s.progress, Some(0.8));
    let tr = s.training.clone().unwrap();
    assert_eq!((tr.epoch, tr.loss), (Some(8.0), Some(0.1)));
    assert_eq!(s.last_event_at.as_deref(), Some(ts(8).as_str()));
    assert_eq!(
        h.mgr.training_metrics(sid).len(),
        1,
        "stale point not in history"
    );

    // Duplicate (same event id) is rejected before any side effect.
    let dup = t(
        9,
        types::TRAINING_PROGRESS,
        json!({"epoch": 9, "progress": 0.9}),
    );
    h.mgr.dispatch(dup.clone());
    assert_eq!(h.mgr.dispatch(dup), ApplyOutcome::Duplicate);
    assert_eq!(h.mgr.training_metrics(sid).len(), 2);

    // End, then events delivered after the end.
    h.mgr
        .dispatch(t(10, types::SESSION_COMPLETED, json!({"reason": "done"})));
    let ended = h.mgr.snapshot(sid).unwrap();
    assert_eq!(ended.state, SessionState::Completed);
    assert!(!ended.live);
    let late = h.mgr.dispatch(t(
        11,
        types::TRAINING_PROGRESS,
        json!({"epoch": 3, "progress": 0.3, "loss": 0.7}),
    ));
    assert!(matches!(late, ApplyOutcome::Ignored(_)));
    let late_exit = h
        .mgr
        .dispatch(t(12, types::PROCESS_EXITED, json!({"exit_code": 5})));
    assert!(matches!(late_exit, ApplyOutcome::Ignored(_)));
    let s = h.mgr.snapshot(sid).unwrap();
    assert_eq!(s.state, SessionState::Completed);
    assert_eq!(s.progress, Some(0.9));
    let tr = s.training.unwrap();
    assert_eq!(
        tr.status,
        ended.training.unwrap().status,
        "status not reset by late event"
    );
    assert_eq!(tr.epoch, Some(9.0));
    // First real exit after the reported end is recorded once (see state.rs); a
    // further exit report does not overwrite it.
    assert_eq!(s.exit_code, Some(5));
    h.mgr
        .dispatch(t(13, types::PROCESS_EXITED, json!({"exit_code": 0})));
    assert_eq!(h.mgr.snapshot(sid).unwrap().exit_code, Some(5));
    // Every event is still stored (ignored ≠ dropped).
    assert_eq!(h.storage.count_events(Some(sid)).unwrap(), 8);
}

#[test]
fn observed_restart_needs_a_newer_start() {
    let storage = Arc::new(StorageManager::open_in_memory().unwrap());
    let sid = "claude-resume";
    let mgr = manager_on(storage.clone());
    let a = |ty: &str| json!({"agent": "claude_code", "reason": ty});

    let start0 = ev_at(sid, types::SESSION_STARTED, &ts(0), a("startup"));
    mgr.dispatch(start0.clone());
    mgr.dispatch(ev_at(sid, types::TASK_STARTED, &ts(1), a("task")));
    mgr.dispatch(ev_at(sid, types::SESSION_COMPLETED, &ts(10), a("exit")));
    let s = mgr.snapshot(sid).unwrap();
    assert_eq!((s.state, s.live), (SessionState::Completed, false));
    let ended_at = s.ended_at.clone();

    // Exact duplicate of the original start.
    assert_eq!(mgr.dispatch(start0), ApplyOutcome::Duplicate);
    // A start created before the end, delivered late (different id): no revival.
    let out = mgr.dispatch(ev_at(sid, types::SESSION_STARTED, &ts(5), a("startup")));
    assert!(matches!(out, ApplyOutcome::Ignored(_)), "{out:?}");
    let s = mgr.snapshot(sid).unwrap();
    assert_eq!((s.state, s.live), (SessionState::Completed, false));
    assert_eq!(s.ended_at, ended_at);

    // A real resume after the end starts a new lifecycle.
    let resume = ev_at(sid, types::SESSION_STARTED, &ts(20), a("resume"));
    assert!(matches!(
        mgr.dispatch(resume.clone()),
        ApplyOutcome::Changed(_)
    ));
    let s = mgr.snapshot(sid).unwrap();
    assert_eq!((s.state, s.live), (SessionState::Starting, true));
    assert_eq!(s.ended_at, None);
    assert_eq!(s.started_at.as_deref(), Some(ts(20).as_str()));
    assert_eq!(mgr.dispatch(resume), ApplyOutcome::Duplicate);
    mgr.dispatch(ev_at(sid, types::TASK_STARTED, &ts(21), a("task")));
    assert_eq!(mgr.snapshot(sid).unwrap().state, SessionState::Running);

    // Late events of the previous lifecycle (incl. terminal ones and an old start) are ignored.
    for (sec, ty) in [
        (9, types::SESSION_COMPLETED),
        (8, types::PROCESS_EXITED),
        (15, types::SESSION_STARTED),
    ] {
        let out = mgr.dispatch(ev_at(sid, ty, &ts(sec), json!({"exit_code": 3})));
        assert!(matches!(out, ApplyOutcome::Ignored(_)), "{ty}: {out:?}");
    }
    let s = mgr.snapshot(sid).unwrap();
    assert_eq!(
        (s.state, s.live, s.exit_code),
        (SessionState::Running, true, None)
    );
    drop(mgr);

    // Supervisor restart: a new manager restores the session from the same database
    // and keeps the lifecycle floor.
    let mgr = manager_on(storage.clone());
    let out = mgr.dispatch(ev_at(sid, types::SESSION_COMPLETED, &ts(12), a("old")));
    assert!(matches!(out, ApplyOutcome::Ignored(_)), "{out:?}");
    let s = mgr.snapshot(sid).unwrap();
    assert!(s.live);
    assert!(!s.state.is_terminal());
    mgr.dispatch(ev_at(sid, types::SESSION_COMPLETED, &ts(30), a("exit")));
    let s = mgr.snapshot(sid).unwrap();
    assert_eq!((s.state, s.live), (SessionState::Completed, false));
    drop(mgr);

    // Restart again with the session ended: the stored end time still decides.
    let mgr = manager_on(storage);
    let out = mgr.dispatch(ev_at(sid, types::SESSION_STARTED, &ts(25), a("startup")));
    assert!(matches!(out, ApplyOutcome::Ignored(_)), "{out:?}");
    assert!(!mgr.snapshot(sid).unwrap().live);
    mgr.dispatch(ev_at(sid, types::SESSION_STARTED, &ts(40), a("resume")));
    let s = mgr.snapshot(sid).unwrap();
    assert_eq!((s.state, s.live), (SessionState::Starting, true));
}

/// Managed process whose training log reports failure before the process exits
/// with a non-zero code: state FAILED (from the log), exit code collected, no secret stored.
#[cfg(unix)]
#[test]
fn managed_training_failed_then_exit_code() {
    use agentdock_lib::adapters::shell::ShellKind;
    use agentdock_lib::core::session::SessionSpec;
    use std::time::Duration;

    let dir = std::env::temp_dir().join(format!("agentdock-integrity-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let log = dir.join("out.jsonl");
    std::fs::write(
        &log,
        "{\"type\":\"training.started\",\"total_epochs\":3,\"api_key\":\"hf_rawtokenvalue\"}\n\
         {\"type\":\"training.progress\",\"epoch\":1,\"total_epochs\":3}\n\
         {\"type\":\"training.failed\",\"error\":\"password=hunter2 rejected\"}\n",
    )
    .unwrap();
    let h = harness();
    let s = h
        .mgr
        .create_session(SessionSpec {
            adapter: Some("training_jsonl".into()),
            io_mode: Some("pipe".into()),
            ..spec(
                ShellKind::Posix,
                &format!("cat '{}'; exit 4", log.display()),
            )
        })
        .unwrap();
    let done = wait_terminal(&h.mgr, &s.id, Duration::from_secs(30));
    assert_eq!(done.state, SessionState::Failed);
    assert!(
        done.state_reason.contains("training failed"),
        "{}",
        done.state_reason
    );
    assert_eq!(done.exit_code, Some(4));
    assert_eq!(done.training.as_ref().unwrap().status, "failed");
    let listed =
        serde_json::to_string(&h.storage.list_events(Some(&s.id), None, 100).unwrap()).unwrap();
    assert_clean("managed events", &listed);
    assert!(listed.contains(types::PROCESS_EXITED));
    let _ = std::fs::remove_dir_all(dir);
}
