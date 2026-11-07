//! renew.md (2026-11-07): result review, notes, sub-agent context, evidence,
//! record pairing. Real Git repositories, real processes (POSIX shell).

#![cfg(unix)]

mod common;

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::Duration;

use agentdock_lib::adapters::claude::parse_hook;
use agentdock_lib::adapters::shell::ShellKind;
use agentdock_lib::core::event_bus::EventBus;
use agentdock_lib::core::process::ProcessManager;
use agentdock_lib::core::review::{self, SessionNotes};
use agentdock_lib::core::session::{CoreSettings, SessionManager};
use agentdock_lib::storage::StorageManager;
use agentdock_lib::workspace::git;
use common::*;
use serde_json::json;

const T: Duration = Duration::from_secs(20);

fn git_ok() -> bool {
    Command::new("git").arg("--version").output().is_ok()
}

fn sh(dir: &Path, cmd: &str) {
    let o = Command::new("sh")
        .arg("-c")
        .arg(cmd)
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(
        o.status.success(),
        "{cmd}: {}",
        String::from_utf8_lossy(&o.stderr)
    );
}

fn repo() -> PathBuf {
    let d = std::env::temp_dir().join(format!("agentdock-review-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&d).unwrap();
    sh(
        &d,
        "git init -q && git config user.email t@t && git config user.name t && printf 'a\\n' > tracked.txt && printf 'x\\n' > dirty.txt && git add . && git commit -qm init && printf 'pre-existing\\n' >> dirty.txt",
    );
    d
}

fn manager(storage: Arc<StorageManager>) -> SessionManager {
    SessionManager::new(
        "h",
        EventBus::new(1024),
        storage,
        ProcessManager::native(),
        CoreSettings::default(),
    )
}

#[test]
fn review_attributes_changes_against_the_start_baseline() {
    if !git_ok() {
        eprintln!("git not available; skipped");
        return;
    }
    let dir = repo();
    let storage = Arc::new(StorageManager::open_in_memory().unwrap());
    let mgr = manager(storage.clone());
    // Another session in the same work tree, overlapping in time.
    let mut other = spec(ShellKind::Posix, "sleep 1.5");
    other.cwd = Some(dir.join(".").display().to_string());
    let o = mgr.create_session(other).unwrap();

    let mut sp = spec(
        ShellKind::Posix,
        "printf 'new\\n' > created.txt && printf 'b\\n' >> tracked.txt && git add created.txt tracked.txt && git commit -qm work && printf 'later\\n' > after.txt",
    );
    sp.cwd = Some(dir.display().to_string());
    let s = mgr.create_session(sp).unwrap();
    let base = s.git_baseline.clone().expect("baseline captured at start");
    assert_eq!(
        base.dirty,
        vec!["dirty.txt"],
        "pre-existing change recorded"
    );
    assert!(base.head.is_some());
    let done = wait_terminal(&mgr, &s.id, T);

    let all = mgr.list_sessions();
    let r = review::build(&storage, &done, &all);
    assert!(r.git_error.is_none(), "{:?}", r.git_error);
    let attr = |p: &str| {
        r.files
            .iter()
            .find(|f| f.path == p)
            .map(|f| f.attribution.clone())
    };
    assert_eq!(
        attr("dirty.txt").as_deref(),
        Some("before_start"),
        "not credited to the session"
    );
    assert_eq!(attr("after.txt").as_deref(), Some("after_start"));
    assert_eq!(
        r.commits_since_start.len(),
        1,
        "commit made during the session"
    );
    assert!(r.commits_since_start[0].contains("work"));
    assert_eq!(r.is_worktree, Some(false));
    assert!(
        r.shared_sessions.iter().any(|x| x.id == o.id),
        "shared work tree flagged"
    );
    // Verification: nothing noted yet.
    assert_eq!(r.verification.status, "not_set");

    // Read-only diff: the index is not rewritten.
    let index = dir.join(".git").join("index");
    let before = std::fs::read(&index).unwrap();
    let mtime = std::fs::metadata(&index).unwrap().modified().unwrap();
    sh(&dir, "printf 'c\\n' >> tracked.txt");
    let d = git::diff_file(&dir, "tracked.txt").unwrap();
    assert_eq!(d.mode, "diff");
    assert!(d.text.contains("+c"));
    let u = git::diff_file(&dir, "after.txt").unwrap();
    assert_eq!(u.mode, "untracked");
    assert_eq!(u.text, "later\n");
    let _ = git::changes(&dir, 100).unwrap();
    assert_eq!(
        std::fs::read(&index).unwrap(),
        before,
        "diff/status never write the index"
    );
    assert_eq!(
        std::fs::metadata(&index).unwrap().modified().unwrap(),
        mtime
    );
    assert!(git::diff_file(&dir, "../etc/passwd").is_err());
    assert!(git::diff_file(&dir, "/etc/passwd").is_err());
    wait_terminal(&mgr, &o.id, T);
}

#[test]
fn verification_uses_collected_results_only_and_notes_never_run() {
    let dir = std::env::temp_dir().join(format!("agentdock-notes-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let db = dir.join("agentdock.db");
    let storage = Arc::new(StorageManager::open(&db).unwrap());
    let mgr = manager(storage.clone());

    // A plain interactive shell: commands typed there are not collected.
    let shell = mgr.create_session(spec(ShellKind::Posix, "")).unwrap();
    let marker = dir.join("must-not-exist");
    let notes = SessionNotes {
        goal: "fix tests".into(),
        success_criteria: "all green".into(),
        verify_command: format!("touch {}", marker.display()),
        memo: "memo".into(),
        tags: vec!["ci".into()],
        archived: true,
        ..Default::default()
    }
    .validated()
    .unwrap();
    storage.put_notes(&shell.id, &notes).unwrap();
    std::thread::sleep(Duration::from_millis(300));
    assert!(
        !marker.exists(),
        "a stored verification command is never executed"
    );
    let snap = mgr.snapshot(&shell.id).unwrap();
    let r = review::build(&storage, &snap, &mgr.list_sessions());
    assert_eq!(r.verification.status, "unknown", "{:?}", r.verification);
    mgr.stop(&shell.id).unwrap();
    let ended = wait_terminal(&mgr, &shell.id, T);
    let r = review::build(&storage, &ended, &mgr.list_sessions());
    assert_eq!(
        r.verification.status, "unknown",
        "exit code 0 of a shell is not a test result"
    );

    // A session whose own command is the verification command.
    let run = mgr
        .create_session(spec(ShellKind::Posix, "exit 3"))
        .unwrap();
    let done = wait_terminal(&mgr, &run.id, T);
    storage
        .put_notes(
            &run.id,
            &SessionNotes {
                verify_command: "exit 3".into(),
                ..Default::default()
            }
            .validated()
            .unwrap(),
        )
        .unwrap();
    let r = review::build(&storage, &done, &mgr.list_sessions());
    assert_eq!(r.verification.status, "fail");
    assert_eq!(
        r.verification.matched.as_ref().unwrap().source,
        "session_process"
    );

    // Notes survive a restart and are separate from the snapshot.
    drop(mgr);
    drop(storage);
    let storage = StorageManager::open(&db).unwrap();
    let n = storage.get_notes(&shell.id).unwrap().unwrap();
    assert_eq!(n.tags, vec!["ci"]);
    assert!(n.archived);
    assert_eq!(storage.all_notes().unwrap().len(), 2);
    storage.delete_session(&shell.id).unwrap();
    assert!(
        storage.get_notes(&shell.id).unwrap().is_none(),
        "removed with the session"
    );
}

#[test]
fn subagent_task_and_summary_only_from_events() {
    let h = harness();
    let hook = |v: serde_json::Value| {
        for ev in parse_hook(&v, "h").unwrap() {
            h.mgr.dispatch(ev);
        }
    };
    hook(
        json!({"hook_event_name":"SessionStart","session_id":"c1","cwd":"/tmp","source":"startup"}),
    );
    hook(
        json!({"hook_event_name":"SubagentStart","session_id":"c1","agent_id":"a1","agent_type":"Explore","prompt":"find the bug"}),
    );
    hook(
        json!({"hook_event_name":"SubagentStart","session_id":"c1","agent_id":"a2","agent_type":"Plan"}),
    );
    hook(
        json!({"hook_event_name":"SubagentStop","session_id":"c1","agent_id":"a1","last_assistant_message":"found it in a.rs"}),
    );
    let id = h
        .mgr
        .list_sessions()
        .into_iter()
        .find(|s| s.kind == "observed")
        .unwrap()
        .id;
    hook(json!({"hook_event_name":"SessionEnd","session_id":"c1","reason":"other"}));
    let s = h.mgr.snapshot(&id).unwrap();
    assert!(s.last_received_at.is_some());
    let a1 = s.subagents.iter().find(|x| x.agent_id == "a1").unwrap();
    assert_eq!(a1.task.as_deref(), Some("find the bug"));
    assert_eq!(a1.result_summary.as_deref(), Some("found it in a.rs"));
    assert_eq!(a1.state, "COMPLETED");
    let a2 = s.subagents.iter().find(|x| x.agent_id == "a2").unwrap();
    assert_eq!(a2.state, "UNKNOWN", "parent end is not the child's success");
    assert!(
        a2.result_summary.is_none() && a2.task.is_none(),
        "nothing invented"
    );
    assert!(
        h.mgr
            .list_sessions()
            .iter()
            .filter(|x| x.kind == "observed")
            .count()
            == 1,
        "no fake child sessions"
    );

    // Evidence: the stored event with its receive time.
    let tr = h.storage.list_transitions(&id).unwrap();
    let with_event = tr.iter().find_map(|t| t.event_id.clone()).unwrap();
    let (ev, received) = h.storage.event_with_received(&with_event).unwrap().unwrap();
    assert_eq!(ev.session_id, id);
    assert!(!received.is_empty());

    // Commands / files reported by hooks reach the review.
    hook(
        json!({"hook_event_name":"PostToolUse","session_id":"c2","cwd":"/tmp","tool_name":"Bash","tool_input":{"command":"cargo test"}}),
    );
    hook(
        json!({"hook_event_name":"PostToolUse","session_id":"c2","cwd":"/tmp","tool_name":"Edit","tool_input":{"file_path":"/tmp/x.rs"}}),
    );
    let c2 = h
        .mgr
        .list_sessions()
        .into_iter()
        .find(|s| s.id != id && s.kind == "observed")
        .unwrap();
    let r = review::build(&h.storage, &c2, &[]);
    assert_eq!(r.commands.len(), 1);
    assert_eq!(r.commands[0].command, "cargo test");
    assert_eq!(r.commands[0].status, "pass");
    assert!(r.commands[0].evidence.contains("Claude Code"));
    assert_eq!(r.file_events[0].path, "/tmp/x.rs");
}

#[test]
fn records_from_stdout_and_file_are_counted_once_but_repeats_are_kept() {
    let h = harness();
    let dir = std::env::temp_dir().join(format!("agentdock-pair-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let log = dir.join("t.jsonl");
    let rec = |e: u32| {
        format!("{{\\\"type\\\":\\\"training.progress\\\",\\\"epoch\\\":{e},\\\"total_epochs\\\":3,\\\"loss\\\":0.5}}")
    };
    // epoch 1 via tee (stdout + file), epoch 2 twice in the file only (a
    // legitimately repeated record), epoch 3 only on stdout.
    let script = format!(
        "printf '{r1}\\n' | tee -a {p}; sleep 0.4; printf '{r2}\\n{r2}\\n' >> {p}; sleep 0.4; printf '{r3}\\n'; sleep 0.6",
        r1 = rec(1),
        r2 = rec(2),
        r3 = rec(3),
        p = log.display()
    );
    let mut sp = spec(ShellKind::Posix, &script);
    sp.adapter = Some("training_jsonl".into());
    sp.log_file = Some(log.display().to_string());
    let s = h.mgr.create_session(sp).unwrap();
    wait_terminal(&h.mgr, &s.id, T);
    let epochs: Vec<Option<f64>> = h
        .mgr
        .training_metrics(&s.id)
        .into_iter()
        .map(|m| m.epoch)
        .collect();
    assert_eq!(
        epochs,
        vec![Some(1.0), Some(2.0), Some(2.0), Some(3.0)],
        "tee'd record once, repeats kept"
    );
}

#[test]
fn waiting_states_carry_the_reported_question() {
    let h = harness();
    let hook = |v: serde_json::Value| {
        for ev in parse_hook(&v, "h").unwrap() {
            h.mgr.dispatch(ev);
        }
    };
    hook(
        json!({"hook_event_name":"SessionStart","session_id":"q1","cwd":"/tmp","source":"startup"}),
    );
    hook(json!({"hook_event_name":"UserPromptSubmit","session_id":"q1","prompt":"do it"}));
    hook(
        json!({"hook_event_name":"Notification","session_id":"q1","notification_type":"permission_prompt","message":"Claude needs your permission to use Bash"}),
    );
    let s = h
        .mgr
        .list_sessions()
        .into_iter()
        .find(|s| s.kind == "observed")
        .unwrap();
    assert_eq!(s.state.as_str(), "WAITING_APPROVAL");
    assert_eq!(s.state_reason, "Claude needs your permission to use Bash");
    hook(json!({"hook_event_name":"Stop","session_id":"q1"}));
    let s = h.mgr.snapshot(&s.id).unwrap();
    assert_eq!(s.state.as_str(), "WAITING_INPUT");
    assert!(s.state_reason.contains("응답 완료"), "{}", s.state_reason);
}
