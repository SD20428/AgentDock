//! Session restart (single and bulk) and session removal, on real POSIX shells.
//!
//! Covers: project scope isolation, running sessions only with an explicit
//! choice and only after their real end, no duplicate processes from one
//! source (resent batch, concurrent requests, already restarted), excluded
//! items with a reason, cancel, earlier-run sessions, removal notification.

#![cfg(unix)]

mod common;

use std::sync::Arc;
use std::time::{Duration, Instant};

use agentdock_lib::adapters::shell::ShellKind;
use agentdock_lib::core::event_bus::BusMessage;
use agentdock_lib::core::process::ProcessManager;
use agentdock_lib::core::session::{
    CoreSettings, RestartBatch, RestartTarget, SessionManager, ShellCheck,
};
use common::*;

const T: Duration = Duration::from_secs(20);

fn ok_shells() -> ShellCheck {
    Arc::new(|_| Ok(()))
}

fn shell_in(mgr: &SessionManager, project: Option<&str>, command: &str) -> String {
    let mut sp = spec(ShellKind::Posix, command);
    sp.project_id = project.map(str::to_string);
    sp.cwd = Some(std::env::temp_dir().display().to_string());
    mgr.create_session(sp).unwrap().id
}

fn setup() -> Harness {
    harness()
}

fn ended(h: &Harness, command: &str, project: Option<&str>) -> String {
    let id = shell_in(&h.mgr, project, command);
    wait_terminal(&h.mgr, &id, T);
    id
}

fn wait_batch(mgr: &SessionManager, id: &str) -> RestartBatch {
    let t0 = Instant::now();
    loop {
        let b = mgr.restart_batch(id).expect("batch exists");
        if b.done {
            return b;
        }
        assert!(t0.elapsed() < T * 2, "batch not done: {b:#?}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn target(id: &str, live: bool) -> RestartTarget {
    RestartTarget {
        id: id.to_string(),
        live,
    }
}

fn stop_all(h: &Harness) {
    for s in h.mgr.list_sessions() {
        if s.live {
            let _ = h.mgr.stop(&s.id);
            wait_terminal(&h.mgr, &s.id, T);
        }
    }
}

#[test]
fn project_restart_is_scoped_stops_first_and_keeps_settings() {
    let h = setup();
    let running = shell_in(&h.mgr, Some("p1"), "");
    let done = ended(&h, "printf 'once\\n'", Some("p1"));
    let other = shell_in(&h.mgr, Some("p2"), "");

    let plan = h.mgr.restart_plan(Some("p1"), &ok_shells());
    let ids: Vec<&str> = plan.items.iter().map(|i| i.id.as_str()).collect();
    assert!(ids.contains(&running.as_str()) && ids.contains(&done.as_str()));
    assert!(
        !ids.contains(&other.as_str()),
        "other project never in scope"
    );
    assert!(plan.items.iter().all(|i| i.blocked.is_none()), "{plan:#?}");

    let b = h
        .mgr
        .restart_sessions(
            "b1",
            Some("p1"),
            vec![
                target(&running, true),
                target(&done, false),
                target(&other, true),
            ],
            true,
            ok_shells(),
        )
        .unwrap();
    let foreign = b.items.iter().find(|i| i.source_id == other).unwrap();
    assert_eq!(foreign.status, "excluded", "{foreign:#?}");

    let b = wait_batch(&h.mgr, "b1");
    for src in [&running, &done] {
        let it = b.items.iter().find(|i| &i.source_id == src).unwrap();
        assert_eq!(it.status, "started", "{it:#?}");
        let new_id = it.new_id.clone().unwrap();
        let old = h.mgr.snapshot(src).unwrap();
        assert!(!old.live, "old process really ended before the new one");
        assert_eq!(old.restarted_to.as_deref(), Some(new_id.as_str()));
        let new = h.mgr.snapshot(&new_id).unwrap();
        assert_eq!(new.restarted_from.as_deref(), Some(src.as_str()));
        assert_eq!(new.project_id.as_deref(), Some("p1"));
        assert_eq!(new.cwd, old.cwd, "same working folder");
        assert_eq!(new.command, old.command, "same start command");
        assert_eq!(new.shell, old.shell);
        assert_eq!(new.name, old.name);
    }
    assert!(
        h.mgr.snapshot(&other).unwrap().live,
        "other project untouched"
    );

    // Resent request (lost response): same batch, nothing new started.
    let before = h.mgr.list_sessions().len();
    let again = h
        .mgr
        .restart_sessions(
            "b1",
            Some("p1"),
            vec![target(&done, false)],
            true,
            ok_shells(),
        )
        .unwrap();
    assert_eq!(again.items.len(), 3);
    assert_eq!(h.mgr.list_sessions().len(), before);

    // A source already restarted is not restarted again.
    let b2 = h
        .mgr
        .restart_sessions(
            "b2",
            Some("p1"),
            vec![target(&done, false)],
            true,
            ok_shells(),
        )
        .unwrap();
    assert_eq!(b2.items[0].status, "excluded");
    assert!(b2.items[0].reason.as_deref().unwrap().contains("이미"));
    assert!(h.mgr.restart_session(&done).is_err());
    assert_eq!(h.mgr.list_sessions().len(), before);
    stop_all(&h);
}

#[test]
fn running_sessions_need_an_explicit_choice() {
    let h = setup();
    let running = shell_in(&h.mgr, None, "");
    let b = h
        .mgr
        .restart_sessions("r1", None, vec![target(&running, true)], false, ok_shells())
        .unwrap();
    assert_eq!(b.items[0].status, "excluded");
    assert!(b.done);
    // Confirmed as ended but actually running: not stopped either.
    let b = h
        .mgr
        .restart_sessions("r2", None, vec![target(&running, false)], true, ok_shells())
        .unwrap();
    assert_eq!(b.items[0].status, "excluded");
    assert!(
        h.mgr.snapshot(&running).unwrap().live,
        "never stopped silently"
    );
    stop_all(&h);
}

#[test]
fn concurrent_restarts_of_one_source_start_one_process() {
    let h = setup();
    let src = ended(&h, "true", None);
    let before = h.mgr.list_sessions().len();
    let threads: Vec<_> = (0..8)
        .map(|n| {
            let mgr = h.mgr.clone();
            let src = src.clone();
            std::thread::spawn(move || {
                if n % 2 == 0 {
                    mgr.restart_session(&src).is_ok() as usize
                } else {
                    let b = mgr
                        .restart_sessions(
                            &format!("c{n}"),
                            None,
                            vec![target(&src, false)],
                            false,
                            Arc::new(|_| Ok(())),
                        )
                        .unwrap();
                    let b = if b.done { b } else { wait_batch(&mgr, &b.id) };
                    (b.items[0].status == "started") as usize
                }
            })
        })
        .collect();
    let started: usize = threads.into_iter().map(|t| t.join().unwrap()).sum();
    assert_eq!(started, 1, "exactly one new process from one source");
    assert_eq!(h.mgr.list_sessions().len(), before + 1);
    stop_all(&h);
}

#[test]
fn excluded_items_carry_a_reason_and_interactive_input_is_not_replayed() {
    let h = setup();
    let shell = shell_in(&h.mgr, None, "");
    h.mgr
        .write_input(&shell, "printf 'TYPED%s\\n' 1\r")
        .unwrap();
    std::thread::sleep(Duration::from_millis(500));
    h.mgr.stop(&shell).unwrap();
    wait_terminal(&h.mgr, &shell, T);
    let missing: ShellCheck = Arc::new(|_| Err("셸을 사용할 수 없습니다: test".into()));
    let plan = h.mgr.restart_plan(None, &missing);
    let it = plan.items.iter().find(|i| i.id == shell).unwrap();
    assert_eq!(it.block_kind, Some("shell_missing"));
    let b = h
        .mgr
        .restart_sessions("x1", None, vec![target(&shell, false)], false, missing)
        .unwrap();
    assert_eq!(b.items[0].status, "excluded");

    let b = h
        .mgr
        .restart_sessions("x2", None, vec![target(&shell, false)], false, ok_shells())
        .unwrap();
    let b = wait_batch(&h.mgr, &b.id);
    let new_id = b.items[0].new_id.clone().unwrap();
    std::thread::sleep(Duration::from_millis(800));
    let out = h.mgr.output_text(&new_id).unwrap_or_default();
    assert!(
        !out.contains("TYPED"),
        "earlier typed commands are never resent: {out}"
    );
    stop_all(&h);
}

#[test]
fn cancel_leaves_every_item_settled_and_visible() {
    let h = setup();
    let srcs: Vec<String> = (0..8).map(|_| ended(&h, "true", None)).collect();
    let b = h
        .mgr
        .restart_sessions(
            "k1",
            None,
            srcs.iter().map(|s| target(s, false)).collect(),
            false,
            ok_shells(),
        )
        .unwrap();
    h.mgr.cancel_restart_batch(&b.id).unwrap();
    let b = wait_batch(&h.mgr, &b.id);
    assert!(b.cancel_requested && b.settled(), "{b:#?}");
    for it in &b.items {
        match it.status {
            "started" => assert!(it.new_id.is_some()),
            "cancelled" => {
                assert!(it.new_id.is_none());
                assert!(h
                    .mgr
                    .snapshot(&it.source_id)
                    .unwrap()
                    .restarted_to
                    .is_none());
            }
            other => panic!("unexpected {other}: {it:#?}"),
        }
    }
    // Retrying only the cancelled ones never restarts a started one again.
    let rest: Vec<RestartTarget> = b
        .items
        .iter()
        .map(|i| target(&i.source_id, false))
        .collect();
    let started = b.items.iter().filter(|i| i.status == "started").count();
    let r = h
        .mgr
        .restart_sessions("k2", None, rest, false, ok_shells())
        .unwrap();
    let r = wait_batch(&h.mgr, &r.id);
    assert_eq!(
        r.items.iter().filter(|i| i.status == "excluded").count(),
        started
    );
    assert!(r
        .items
        .iter()
        .all(|i| i.status == "excluded" || i.status == "started"));
    stop_all(&h);
}

#[test]
fn earlier_run_sessions_are_listed_but_not_restartable() {
    let h = setup();
    let old = ended(&h, "true", Some("p1"));
    // "Supervisor restart": a new manager on the same database.
    let mgr2 = SessionManager::new(
        "test-host",
        h.bus.clone(),
        h.storage.clone(),
        ProcessManager::native(),
        CoreSettings::default(),
    );
    let plan = mgr2.restart_plan(Some("p1"), &ok_shells());
    let it = plan.items.iter().find(|i| i.id == old).unwrap();
    assert_eq!(it.block_kind, Some("no_spec"), "{it:#?}");
    let b = mgr2
        .restart_sessions(
            "e1",
            Some("p1"),
            vec![target(&old, false)],
            false,
            ok_shells(),
        )
        .unwrap();
    assert_eq!(b.items[0].status, "excluded");
}

#[test]
fn remove_is_announced_and_refuses_running_sessions() {
    let h = setup();
    let mut rx = h.bus.subscribe();
    let running = shell_in(&h.mgr, Some("p1"), "");
    assert!(
        h.mgr.remove_session(&running).is_err(),
        "running session protected"
    );
    assert!(h.mgr.snapshot(&running).unwrap().live);
    h.mgr.stop(&running).unwrap();
    wait_terminal(&h.mgr, &running, T);
    h.mgr.remove_session(&running).unwrap();
    assert!(h.mgr.snapshot(&running).is_none());
    assert!(
        !h.mgr.list_sessions().iter().any(|s| s.id == running),
        "gone after reload"
    );
    let t0 = Instant::now();
    let mut seen = false;
    while t0.elapsed() < T && !seen {
        match rx.try_recv() {
            Ok(BusMessage::SessionRemoved { id, project_id }) => {
                assert_eq!(id, running);
                assert_eq!(project_id.as_deref(), Some("p1"));
                seen = true;
            }
            Ok(_) => {}
            Err(_) => std::thread::sleep(Duration::from_millis(20)),
        }
    }
    assert!(seen, "removal pushed to every view");
}
