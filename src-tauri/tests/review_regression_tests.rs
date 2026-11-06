//! Regression tests for the 2026-11-06 review (docs/REVIEW_STATUS_AND_ACTIONS_2026-11-06.md):
//!
//! * R-01 observed (Claude hook) events are attributed to the session's project
//!   for project queries, exports and log deletion — incl. external linked worktrees.
//! * R-02 events of a previous lifecycle never change current metadata.
//! * R-03 progress / state / stale floor survive closing and reopening a file DB.
//! * R-04 a DISCONNECTED observed session is reconnected (state + live + active
//!   count) by a new recent hook after a real AppCore restart — terminal sessions
//!   and stale or old events are not.
//!
//! Headless, any OS (Git is required only for the worktree case).

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::Duration;

use agentdock_lib::core::event::{now_rfc3339, sources, types, AgentDockEvent, Confidence};
use agentdock_lib::core::event_bus::EventBus;
use agentdock_lib::core::process::ProcessManager;
use agentdock_lib::core::session::{CoreSettings, SessionManager};
use agentdock_lib::core::state::{ApplyOutcome, SessionState};
use agentdock_lib::core::AppCore;
use agentdock_lib::rpc::{dispatch, DispatchEnv};
use agentdock_lib::storage::StorageManager;
use serde_json::{json, Value};

fn temp_dir(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("agentdock-{tag}-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&d).unwrap();
    d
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

fn git(dir: &Path, args: &[&str]) {
    let o = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .unwrap();
    assert!(
        o.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&o.stderr)
    );
}

struct Rpc {
    core: Arc<AppCore>,
    env: DispatchEnv,
}

impl Rpc {
    fn new(core: AppCore, base: &Path) -> Self {
        Rpc {
            core: Arc::new(core),
            env: DispatchEnv {
                exe: PathBuf::from("agentdock"),
                claude_settings: base.join("claude-settings.json"),
                data_dir: base.join("data"),
            },
        }
    }
    fn ok(&self, method: &str, params: Value) -> Value {
        dispatch(&self.core, &self.env, method, &params)
            .unwrap_or_else(|e| panic!("{method} {params}: {e}"))
    }
    fn hook(&self, payload: Value) -> Value {
        self.ok(
            "ingest_hook",
            json!({"source": "claude", "payload": payload}),
        )
    }
    fn project_events(&self, pid: &str) -> Vec<AgentDockEvent> {
        serde_json::from_value(self.ok("list_events", json!({"project_id": pid, "limit": 1000})))
            .unwrap()
    }
}

// ---------------------------------------------------------------- R-01

#[test]
fn r01_observed_events_follow_the_session_project() {
    let has_git = Command::new("git").arg("--version").output().is_ok();
    let base = temp_dir("r01");
    let rpc = Rpc::new(AppCore::new(None).unwrap(), &base);
    let st = rpc.core.storage.clone();

    let repo = base.join("app");
    let other = base.join("other");
    let loose = base.join("loose");
    for d in [&repo, &other, &loose] {
        std::fs::create_dir_all(d).unwrap();
    }
    let outside_wt = base.join("outside-wt");
    if has_git {
        git(&repo, &["init", "-q", "-b", "main"]);
        git(&repo, &["config", "user.email", "t@example.com"]);
        git(&repo, &["config", "user.name", "t"]);
        std::fs::write(repo.join("a.txt"), "a\n").unwrap();
        git(&repo, &["add", "."]);
        git(&repo, &["commit", "-q", "-m", "init"]);
        // External linked worktree: not below the project folder.
        git(
            &repo,
            &[
                "worktree",
                "add",
                "-q",
                "-b",
                "feat",
                outside_wt.to_str().unwrap(),
            ],
        );
    } else {
        eprintln!("git not found: external worktree case skipped");
    }
    let reg = |name: &str, path: &Path| {
        rpc.ok(
            "register_project",
            json!({"name": name, "path": path.display().to_string(), "environment": "windows"}),
        )["id"]
            .as_str()
            .unwrap()
            .to_string()
    };
    let app = reg("app", &repo);
    let oth = reg("other", &other);

    let start = |sid: &str, cwd: &Path| {
        rpc.hook(json!({"hook_event_name": "SessionStart", "session_id": sid,
                        "cwd": cwd.display().to_string(), "source": "startup"}));
        rpc.hook(json!({"hook_event_name": "PreToolUse", "session_id": sid,
                        "cwd": cwd.display().to_string(), "tool_name": "Bash",
                        "tool_input": {"command": "ls"}}));
    };
    start("main", &repo.join("src"));
    start("other", &other);
    start("loose", &loose);
    if has_git {
        start("wt", &outside_wt);
    }

    let snap = |sid: &str| {
        rpc.core
            .sessions
            .snapshot(&format!("claude-{sid}"))
            .unwrap()
    };
    assert_eq!(snap("main").project_id.as_deref(), Some(app.as_str()));
    assert_eq!(snap("other").project_id.as_deref(), Some(oth.as_str()));
    assert_eq!(snap("loose").project_id, None, "unregistered cwd");

    // Stored events carry the session's project (filled in before storage).
    let main_events = st.list_events(Some("claude-main"), None, 100).unwrap();
    assert!(main_events.len() >= 3);
    assert!(main_events
        .iter()
        .all(|e| e.project_id.as_deref() == Some(app.as_str())));
    assert!(st
        .list_events(Some("claude-loose"), None, 100)
        .unwrap()
        .iter()
        .all(|e| e.project_id.is_none()));

    // Explicit project_id wins over the session's project.
    let mut explicit = AgentDockEvent::new(
        "test-host",
        Some(oth.clone()),
        "claude-main",
        sources::CLAUDE_HOOK,
        "agent.message",
        Confidence::Observed,
        json!({"summary": "explicit"}),
    );
    explicit.timestamp = now_rfc3339();
    rpc.ok(
        "ingest_event",
        json!({"json": serde_json::to_string(&explicit).unwrap()}),
    );
    // Row written before attribution existed (project_id NULL) for a project session.
    let legacy = AgentDockEvent::new(
        "test-host",
        None,
        "claude-main",
        sources::CLAUDE_HOOK,
        "agent.message",
        Confidence::Observed,
        json!({"summary": "legacy"}),
    );
    st.insert_event(&legacy).unwrap();

    let app_events = rpc.project_events(&app);
    let ids = |v: &[AgentDockEvent]| v.iter().map(|e| e.event_id.clone()).collect::<Vec<_>>();
    assert!(
        ids(&app_events).contains(&legacy.event_id),
        "legacy null row"
    );
    assert!(!ids(&app_events).contains(&explicit.event_id));
    assert!(app_events
        .iter()
        .all(|e| e.session_id == "claude-main" || e.session_id == "claude-wt"));
    let oth_events = rpc.project_events(&oth);
    assert!(ids(&oth_events).contains(&explicit.event_id));
    assert!(oth_events.iter().all(|e| e.session_id != "claude-loose"));
    if has_git {
        assert_eq!(snap("wt").project_id.as_deref(), Some(app.as_str()));
        assert!(app_events.iter().any(|e| e.session_id == "claude-wt"));
    }

    // Export = query.
    let exported = rpc.ok("export_events", json!({"project_id": app}));
    let path = exported["path"]
        .as_str()
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(exported.as_str().expect("export returns a path")));
    let lines = std::fs::read_to_string(&path).unwrap();
    assert_eq!(lines.lines().count(), app_events.len());
    let _ = std::fs::remove_file(&path);

    // Project log deletion: same scope, other projects and unattributed kept.
    let other_before = rpc.project_events(&oth).len();
    let loose_before = st.count_events(Some("claude-loose")).unwrap();
    assert!(!st.list_transitions("claude-main").unwrap().is_empty());
    assert!(!st.list_transitions("claude-other").unwrap().is_empty());
    let deleted = rpc.ok("delete_events", json!({"project_id": app, "confirm": true}));
    assert_eq!(deleted.as_u64().unwrap() as usize, app_events.len());
    assert!(rpc.project_events(&app).is_empty());
    assert_eq!(rpc.project_events(&oth).len(), other_before);
    assert_eq!(st.count_events(Some("claude-loose")).unwrap(), loose_before);
    assert!(st.list_transitions("claude-main").unwrap().is_empty());
    assert!(!st.list_transitions("claude-other").unwrap().is_empty());
    assert!(!st.list_transitions("claude-loose").unwrap().is_empty());
    // The explicitly attributed event of another project survives.
    assert_eq!(
        st.list_events(Some("claude-main"), None, 100)
            .unwrap()
            .len(),
        1
    );

    drop(rpc);
    let _ = std::fs::remove_dir_all(base);
}

// ---------------------------------------------------------------- R-02

#[test]
fn r02_previous_lifecycle_events_do_not_touch_current_metadata() {
    let storage = Arc::new(StorageManager::open_in_memory().unwrap());
    let mgr = manager_on(storage.clone());
    let sid = "claude-lc";
    let a = |extra: Value| {
        let mut p = json!({"agent": "claude_code"});
        p.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        p
    };
    mgr.dispatch(ev_at(sid, types::SESSION_STARTED, &ts(1), a(json!({}))));
    mgr.dispatch(ev_at(
        sid,
        types::AGENT_SUBAGENT_STARTED,
        &ts(2),
        a(json!({"agent_id": "first"})),
    ));
    mgr.dispatch(ev_at(
        sid,
        types::AGENT_TOOL_COMPLETED,
        &ts(3),
        a(json!({"summary": "Bash: ls"})),
    ));
    mgr.dispatch(ev_at(sid, types::SESSION_COMPLETED, &ts(10), a(json!({}))));
    assert_eq!(mgr.snapshot(sid).unwrap().tool_calls, 1);

    // Resume: new lifecycle, per-run metadata starts empty.
    mgr.dispatch(ev_at(sid, types::SESSION_STARTED, &ts(20), a(json!({}))));
    let s = mgr.snapshot(sid).unwrap();
    assert_eq!((s.state, s.live), (SessionState::Starting, true));
    assert!(s.subagents.is_empty());
    assert_eq!(s.tool_calls, 0);
    let before = mgr.snapshot(sid).unwrap();

    // Late events of the previous lifecycle: sub-agent start/stop, tool completed, plan.
    for (sec, ty, p) in [
        (
            5,
            types::AGENT_SUBAGENT_STARTED,
            json!({"agent_id": "old-agent"}),
        ),
        (
            6,
            types::AGENT_TOOL_COMPLETED,
            json!({"summary": "old tool"}),
        ),
        (
            7,
            types::AGENT_TOOL_COMPLETED,
            json!({"agent_id": "first", "summary": "x"}),
        ),
        (
            8,
            types::AGENT_SUBAGENT_STOPPED,
            json!({"agent_id": "first"}),
        ),
        (9, "agent.plan", json!({"todo_done": 1, "todo_total": 4})),
    ] {
        let out = mgr.dispatch(ev_at(sid, ty, &ts(sec), a(p)));
        if !matches!(out, ApplyOutcome::NoChange) {
            assert!(matches!(out, ApplyOutcome::Ignored(_)), "{ty}: {out:?}");
        }
    }
    let after = mgr.snapshot(sid).unwrap();
    assert!(after.subagents.is_empty(), "{:?}", after.subagents);
    assert_eq!(after.tool_calls, 0);
    assert_eq!(after.plan, None);
    assert_eq!(after.last_activity, before.last_activity);
    assert_eq!(after.last_event_at, before.last_event_at);
    assert!(after.orphan_subagent_stops.is_empty());
    // ...but they are stored history.
    assert_eq!(storage.count_events(Some(sid)).unwrap(), 10);

    // Same lifecycle, out of order: stop before start, then a normal one.
    mgr.dispatch(ev_at(
        sid,
        types::AGENT_SUBAGENT_STARTED,
        &ts(22),
        a(json!({"agent_id": "cur"})),
    ));
    mgr.dispatch(ev_at(
        sid,
        types::AGENT_SUBAGENT_STOPPED,
        &ts(25),
        a(json!({"agent_id": "swapped"})),
    ));
    mgr.dispatch(ev_at(
        sid,
        types::AGENT_SUBAGENT_STARTED,
        &ts(23),
        a(json!({"agent_id": "swapped"})),
    ));
    let s = mgr.snapshot(sid).unwrap();
    let state_of = |s: &agentdock_lib::core::session::SessionSnapshot, id: &str| {
        s.subagents
            .iter()
            .find(|x| x.agent_id == id)
            .map(|x| x.state.clone())
    };
    assert_eq!(state_of(&s, "cur").as_deref(), Some("RUNNING"));
    assert_eq!(state_of(&s, "swapped").as_deref(), Some("COMPLETED"));
    // Same lifecycle, after the end: a late start (older timestamp) is not RUNNING.
    mgr.dispatch(ev_at(sid, types::SESSION_COMPLETED, &ts(30), a(json!({}))));
    mgr.dispatch(ev_at(
        sid,
        types::AGENT_SUBAGENT_STARTED,
        &ts(26),
        a(json!({"agent_id": "late"})),
    ));
    let s = mgr.snapshot(sid).unwrap();
    assert_eq!(state_of(&s, "late").as_deref(), Some("UNKNOWN"));
    assert_eq!(state_of(&s, "cur").as_deref(), Some("UNKNOWN"));
    assert!(s.subagents.iter().all(|x| x.state != "RUNNING"));
}

// ---------------------------------------------------------------- R-03

#[test]
fn r03_progress_and_state_survive_reopening_the_database() {
    let dir = temp_dir("r03");
    let db = dir.join("agentdock.db");
    let sid = "train-r03";
    {
        let storage = Arc::new(StorageManager::open(&db).unwrap());
        let mgr = manager_on(storage);
        mgr.dispatch(ev_at(
            sid,
            types::TRAINING_STARTED,
            &ts(1),
            json!({"agent": "training", "total_epochs": 10}),
        ));
        mgr.dispatch(ev_at(
            sid,
            types::TRAINING_PROGRESS,
            &ts(8),
            json!({"epoch": 8, "total_epochs": 10, "progress": 0.8}),
        ));
        mgr.dispatch(ev_at(sid, types::SESSION_COMPLETED, &ts(10), json!({})));
        assert_eq!(mgr.snapshot(sid).unwrap().progress, Some(0.8));
        // A running session too (stale floor check after reopening).
        mgr.dispatch(ev_at(
            "run-r03",
            types::TRAINING_PROGRESS,
            &ts(20),
            json!({"agent": "training", "progress": 0.5}),
        ));
    }
    // Real close + reopen of the file DB.
    let storage = Arc::new(StorageManager::open(&db).unwrap());
    let stored = storage.get_session(sid).unwrap().unwrap();
    assert_eq!(stored.progress, Some(0.8));
    assert!(stored.last_applied_event_at.is_some());
    let mgr = manager_on(storage.clone());

    // Informational, stale and duplicate events after the reopen.
    let info = ev_at(sid, "agent.message", &ts(11), json!({"message": "bye"}));
    mgr.dispatch(info.clone());
    assert_eq!(mgr.dispatch(info), ApplyOutcome::Duplicate);
    let out = mgr.dispatch(ev_at(
        sid,
        types::TRAINING_PROGRESS,
        &ts(3),
        json!({"progress": 0.3}),
    ));
    assert!(matches!(out, ApplyOutcome::Ignored(_)), "{out:?}");
    let s = mgr.snapshot(sid).unwrap();
    assert_eq!((s.state, s.progress), (SessionState::Completed, Some(0.8)));
    assert_eq!(s.training.unwrap().epoch, Some(8.0));

    // Running session: stale progress stays ignored, newer applies.
    let out = mgr.dispatch(ev_at(
        "run-r03",
        types::TRAINING_PROGRESS,
        &ts(15),
        json!({"progress": 0.1}),
    ));
    assert!(matches!(out, ApplyOutcome::Ignored(_)), "{out:?}");
    assert_eq!(mgr.snapshot("run-r03").unwrap().progress, Some(0.5));
    mgr.dispatch(ev_at(
        "run-r03",
        types::TRAINING_PROGRESS,
        &ts(25),
        json!({"progress": 0.6}),
    ));
    assert_eq!(mgr.snapshot("run-r03").unwrap().progress, Some(0.6));
    drop(mgr);
    drop(storage);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn r03_snapshot_without_new_fields_is_compatible() {
    let storage = Arc::new(StorageManager::open_in_memory().unwrap());
    let sid = "legacy-r03";
    {
        let mgr = manager_on(storage.clone());
        mgr.dispatch(ev_at(
            sid,
            types::TRAINING_PROGRESS,
            &ts(8),
            json!({"agent": "training", "progress": 0.4}),
        ));
    }
    // Rewrite the stored snapshot as an older build would have written it.
    let mut v = serde_json::to_value(storage.get_session(sid).unwrap().unwrap()).unwrap();
    let o = v.as_object_mut().unwrap();
    o.remove("last_applied_event_at");
    o.remove("orphan_subagent_stops");
    let old: agentdock_lib::core::session::SessionSnapshot = serde_json::from_value(v).unwrap();
    assert_eq!(old.last_applied_event_at, None);
    storage.upsert_session(&old).unwrap();

    let mgr = manager_on(storage);
    // Falls back to last_event_at as the stale floor.
    let out = mgr.dispatch(ev_at(
        sid,
        types::TRAINING_PROGRESS,
        &ts(2),
        json!({"progress": 0.1}),
    ));
    assert!(matches!(out, ApplyOutcome::Ignored(_)), "{out:?}");
    assert_eq!(mgr.snapshot(sid).unwrap().progress, Some(0.4));
}

// ---------------------------------------------------------------- R-04

#[test]
fn r04_observed_session_reconnects_after_appcore_restart() {
    let dir = temp_dir("r04");
    let db = dir.join("agentdock.db");
    let hook = |rpc: &Rpc, sid: &str, name: &str| {
        rpc.hook(
            json!({"hook_event_name": name, "session_id": sid, "cwd": "/tmp",
                        "tool_name": "Bash", "tool_input": {"command": "ls"}}),
        )
    };
    {
        let rpc = Rpc::new(AppCore::new(Some(&db)).unwrap(), &dir);
        hook(&rpc, "alive", "SessionStart");
        hook(&rpc, "alive", "PreToolUse");
        hook(&rpc, "ended", "SessionStart");
        hook(&rpc, "ended", "SessionEnd");
        let s = rpc.core.sessions.snapshot("claude-alive").unwrap();
        assert_eq!((s.state, s.live), (SessionState::Running, true));
    }
    // Supervisor restart: the running observed session becomes DISCONNECTED.
    let rpc = Rpc::new(AppCore::new(Some(&db)).unwrap(), &dir);
    let core = &rpc.core;
    let stored = core.storage.get_session("claude-alive").unwrap().unwrap();
    assert_eq!(
        (stored.state, stored.live),
        (SessionState::Disconnected, false)
    );
    assert_eq!(
        core.storage
            .get_session("claude-ended")
            .unwrap()
            .unwrap()
            .state,
        SessionState::Completed
    );

    // Stale event (older than the last applied one): no reconnection.
    let stale_ts =
        chrono::DateTime::parse_from_rfc3339(stored.last_applied_event_at.as_deref().unwrap())
            .unwrap()
            - chrono::Duration::seconds(30);
    let mut stale = AgentDockEvent::new(
        "h",
        None,
        "claude-alive",
        sources::CLAUDE_HOOK,
        types::AGENT_TOOL_STARTED,
        Confidence::Observed,
        json!({"agent": "claude_code"}),
    );
    stale.timestamp = stale_ts.to_rfc3339();
    assert!(matches!(
        core.sessions.dispatch(stale),
        ApplyOutcome::Ignored(_)
    ));
    let s = core.sessions.snapshot("claude-alive").unwrap();
    assert_eq!((s.state, s.live), (SessionState::Disconnected, false));
    assert_eq!(
        core.sessions
            .active_observed_count(Duration::from_secs(600)),
        0
    );

    // New, current hook: state, live and the active count recover together.
    hook(&rpc, "alive", "PreToolUse");
    let s = core.sessions.snapshot("claude-alive").unwrap();
    assert_eq!((s.state, s.live), (SessionState::Running, true));
    assert_eq!(s.ended_at, None);
    assert_eq!(
        core.sessions
            .active_observed_count(Duration::from_secs(600)),
        1
    );
    assert!(
        core.storage
            .get_session("claude-alive")
            .unwrap()
            .unwrap()
            .live
    );

    // Terminal session: not revived by a current activity hook.
    hook(&rpc, "ended", "PreToolUse");
    let s = core.sessions.snapshot("claude-ended").unwrap();
    assert_eq!((s.state, s.live), (SessionState::Completed, false));
    drop(rpc);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn r04_managed_session_is_not_reconnected() {
    // A managed session left DISCONNECTED by a restart has no process to re-attach:
    // events for it never mark it live again.
    let storage = Arc::new(StorageManager::open_in_memory().unwrap());
    let mut snap = {
        let mgr = manager_on(storage.clone());
        mgr.dispatch(ev_at(
            "obs",
            types::TASK_STARTED,
            &ts(1),
            json!({"agent": "codex"}),
        ));
        mgr.snapshot("obs").unwrap()
    };
    snap.id = "managed-1".into();
    snap.kind = "managed".into();
    storage.upsert_session(&snap).unwrap();
    storage.mark_orphans_disconnected().unwrap();
    let mgr = manager_on(storage);
    mgr.dispatch(ev_at("managed-1", types::TASK_PROGRESS, &ts(5), json!({})));
    assert!(!mgr.snapshot("managed-1").unwrap().live);
    // The observed one in the same situation is reconnected.
    mgr.dispatch(ev_at("obs", types::TASK_PROGRESS, &ts(5), json!({})));
    let s = mgr.snapshot("obs").unwrap();
    assert_eq!((s.state, s.live), (SessionState::Running, true));
}
