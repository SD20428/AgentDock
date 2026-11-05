//! Integration tests that start real processes through ConPTY / PTY.
//! Test numbers refer to the test plan in docs/TEST_PLAN.md.

#![cfg(windows)]

mod common;

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use agentdock_lib::adapters::shell::ShellKind;
use agentdock_lib::core::event::{types, Confidence};
use agentdock_lib::core::event_bus::BusMessage;
use agentdock_lib::core::process::program_on_path;
use agentdock_lib::core::session::CoreSettings;
use agentdock_lib::core::state::SessionState;
use agentdock_lib::workspace::WorkspaceManager;
use common::*;

const T: Duration = Duration::from_secs(60);

/// Test 1 — PowerShell execution: start, session id, output capture, exit detection.
#[test]
fn t1_powershell_execution() {
    let h = harness();
    let s = h
        .mgr
        .create_session(ps("Write-Output ('hello-' + 'agentdock')"))
        .unwrap();
    assert!(uuid_like(&s.id), "session id generated: {}", s.id);
    assert!(s.pid.is_some(), "pid recorded");
    assert!(s.started_at.is_some());

    let done = wait_terminal(&h.mgr, &s.id, T);
    assert_eq!(done.state, SessionState::Completed, "{done:#?}");
    assert_eq!(done.exit_code, Some(0));
    assert_eq!(done.confidence, Confidence::Observed);
    assert!(done.ended_at.is_some());
    let out = h.mgr.output_text(&s.id).unwrap();
    assert!(out.contains("hello-agentdock"), "output captured: {out:?}");
    assert_eq!(done.last_activity.as_deref(), Some("hello-agentdock"));

    let events: Vec<String> = h
        .storage
        .list_events(Some(&s.id), None, 100)
        .unwrap()
        .into_iter()
        .rev()
        .map(|e| e.event_type)
        .collect();
    assert_eq!(
        events,
        vec![
            types::SESSION_STARTED,
            types::PROCESS_STARTED,
            types::PROCESS_EXITED
        ],
        "event log"
    );
    let transitions: Vec<String> = h
        .storage
        .list_transitions(&s.id)
        .unwrap()
        .into_iter()
        .map(|t| t.to_state)
        .collect();
    assert_eq!(transitions, vec!["STARTING", "RUNNING", "COMPLETED"]);
}

/// Test 2 — hidden terminal monitoring: no output viewer attached at all,
/// state still progresses RUNNING -> COMPLETED and the dashboard receives updates.
#[test]
fn t2_hidden_terminal_monitoring() {
    let h = harness();
    let mut rx = h.bus.subscribe();
    let s = h
        .mgr
        .create_session(ps(
            "Write-Output 'phase-1'; Start-Sleep -Seconds 2; Write-Output 'phase-2-done'",
        ))
        .unwrap();
    assert_eq!(h.mgr.attached_sinks(&s.id), 0, "no terminal panel attached");

    let running = wait_for(&h.mgr, &s.id, T, |s| {
        s.state == SessionState::Running && s.last_activity.as_deref() == Some("phase-1")
    });
    assert!(running.live);
    let done = wait_terminal(&h.mgr, &s.id, T);
    assert_eq!(done.state, SessionState::Completed);
    assert_eq!(done.last_activity.as_deref(), Some("phase-2-done"));

    // The UI bridge would have received snapshot updates including the final state.
    let mut saw_running = false;
    let mut saw_completed = false;
    while let Ok(msg) = rx.try_recv() {
        if let BusMessage::SessionUpdated(snap) = msg {
            if snap.id == s.id {
                saw_running |= snap.state == SessionState::Running;
                saw_completed |= snap.state == SessionState::Completed;
            }
        }
    }
    assert!(saw_running && saw_completed, "dashboard updates published");
}

/// Test 2b — the terminal panel is opened and then hidden mid-run; the process
/// keeps running and output collection continues.
#[test]
fn t2b_hide_panel_keeps_collecting() {
    let h = harness();
    let s = h
        .mgr
        .create_session(ps(
            "Write-Output 'before-hide'; Start-Sleep -Milliseconds 1500; Write-Output 'after-hide'",
        ))
        .unwrap();
    let seen = Arc::new(Mutex::new(String::new()));
    let seen2 = seen.clone();
    let attach = h
        .mgr
        .attach_output(
            &s.id,
            Box::new(move |c| {
                seen2.lock().unwrap().push_str(&c);
                true
            }),
        )
        .unwrap();
    wait_for(&h.mgr, &s.id, T, |s| {
        s.last_activity.as_deref() == Some("before-hide")
    });
    h.mgr.detach_output(&s.id, attach); // panel hidden
    assert_eq!(h.mgr.attached_sinks(&s.id), 0);
    let done = wait_terminal(&h.mgr, &s.id, T);
    assert_eq!(done.state, SessionState::Completed);
    assert!(seen.lock().unwrap().contains("before-hide"));
    assert!(
        !seen.lock().unwrap().contains("after-hide"),
        "hidden panel receives nothing"
    );
    assert!(
        h.mgr.output_text(&s.id).unwrap().contains("after-hide"),
        "but core kept collecting"
    );

    // Re-opening the panel replays the scrollback.
    let replay = Arc::new(Mutex::new(String::new()));
    let r2 = replay.clone();
    h.mgr
        .attach_output(
            &s.id,
            Box::new(move |c| {
                r2.lock().unwrap().push_str(&c);
                true
            }),
        )
        .unwrap();
    assert!(replay.lock().unwrap().contains("after-hide"));
}

/// Test 3 — multiple concurrent sessions are independent (state + logs).
#[test]
fn t3_multiple_sessions() {
    let h = harness();
    let specs = vec![
        (
            ps("Write-Output 'marker-A'; Start-Sleep -Milliseconds 800"),
            0,
            "marker-A",
        ),
        (ps("Write-Output 'marker-B'; exit 4"), 4, "marker-B"),
        (
            ps("Write-Output 'marker-C'; Start-Sleep -Milliseconds 300"),
            0,
            "marker-C",
        ),
        (spec(ShellKind::Cmd, "echo marker-D"), 0, "marker-D"),
        (
            spec(ShellKind::Cmd, "echo marker-E & exit /b 5"),
            5,
            "marker-E",
        ),
    ];
    let ids: Vec<(String, i64, &str)> = specs
        .into_iter()
        .map(|(sp, code, m)| (h.mgr.create_session(sp).unwrap().id, code, m))
        .collect();
    assert_eq!(h.mgr.live_pids().len() + finished(&h, &ids), 5);
    let all_markers = ["marker-A", "marker-B", "marker-C", "marker-D", "marker-E"];
    for (id, code, marker) in &ids {
        let done = wait_terminal(&h.mgr, id, T);
        assert_eq!(done.exit_code, Some(*code), "{marker}");
        let expected = if *code == 0 {
            SessionState::Completed
        } else {
            SessionState::Failed
        };
        assert_eq!(done.state, expected, "{marker}");
        let out = h.mgr.output_text(id).unwrap();
        assert!(out.contains(marker), "{marker} in own log");
        for other in all_markers.iter().filter(|m| *m != marker) {
            assert!(!out.contains(other), "{other} leaked into log of {marker}");
        }
    }
    let unique: std::collections::HashSet<_> = ids.iter().map(|(id, _, _)| id.clone()).collect();
    assert_eq!(unique.len(), 5);
}

fn finished(h: &Harness, ids: &[(String, i64, &str)]) -> usize {
    ids.iter()
        .filter(|(id, _, _)| !h.mgr.snapshot(id).unwrap().live)
        .count()
}

/// Test 4 — abnormal exits are detected with their exit code and FAILED state.
#[test]
fn t4_process_failure() {
    let h = harness();
    let a = h
        .mgr
        .create_session(ps("Write-Output 'about to fail'; exit 7"))
        .unwrap();
    let b = h.mgr.create_session(ps("throw 'boom'")).unwrap();
    let c = h
        .mgr
        .create_session(spec(ShellKind::Cmd, "exit /b 3"))
        .unwrap();

    let a = wait_terminal(&h.mgr, &a.id, T);
    assert_eq!((a.state, a.exit_code), (SessionState::Failed, Some(7)));
    assert_eq!(a.state_reason, "exited with code 7");
    let b = wait_terminal(&h.mgr, &b.id, T);
    assert_eq!(b.state, SessionState::Failed);
    assert_eq!(b.exit_code, Some(1));
    let c = wait_terminal(&h.mgr, &c.id, T);
    assert_eq!((c.state, c.exit_code), (SessionState::Failed, Some(3)));

    let evs: Vec<String> = h
        .storage
        .list_events(Some(&a.id), None, 10)
        .unwrap()
        .into_iter()
        .map(|e| e.event_type)
        .collect();
    assert!(evs.contains(&types::SESSION_FAILED.to_string()));
    let exited = h
        .storage
        .list_events(Some(&a.id), None, 10)
        .unwrap()
        .into_iter()
        .find(|e| e.event_type == types::PROCESS_EXITED)
        .unwrap();
    assert_eq!(exited.payload["exit_code"], 7);
}

/// User stop -> STOPPED (not FAILED), whole process tree terminated.
#[test]
fn t4b_user_stop() {
    let h = harness();
    let s = h
        .mgr
        .create_session(ps("Write-Output 'long'; Start-Sleep -Seconds 60"))
        .unwrap();
    wait_for(&h.mgr, &s.id, T, |s| {
        s.last_activity.as_deref() == Some("long")
    });
    let t0 = Instant::now();
    h.mgr.stop(&s.id).unwrap();
    let done = wait_terminal(&h.mgr, &s.id, Duration::from_secs(20));
    assert_eq!(done.state, SessionState::Stopped);
    assert!(t0.elapsed() < Duration::from_secs(15));
    assert!(
        h.mgr.stop(&s.id).is_err(),
        "stopping a finished session is rejected"
    );
}

/// Spawn failure is reported as FAILED with an error message (never a crash).
#[test]
fn t4c_spawn_failure_and_validation() {
    let h = harness();
    let mut bad = ps("Write-Output x");
    bad.cwd = Some("Z:\\agentdock\\missing\\dir".into());
    assert!(
        h.mgr.create_session(bad).is_err(),
        "invalid cwd rejected before spawn"
    );
    if !program_on_path("pwsh") {
        let s = h
            .mgr
            .create_session(spec(ShellKind::Pwsh, "Write-Output x"))
            .unwrap();
        let s = wait_terminal(&h.mgr, &s.id, T);
        assert_eq!(s.state, SessionState::Failed);
        assert!(s.error.is_some());
    }
}

/// Interactive managed session: input + resize through the PTY.
#[test]
fn interactive_input_and_resize() {
    let h = harness();
    let s = h.mgr.create_session(ps("")).unwrap();
    wait_for(&h.mgr, &s.id, T, |s| s.output_bytes > 0);
    h.mgr.resize(&s.id, 100, 40).unwrap();
    h.mgr
        .write_input(&s.id, "Write-Output ('in' + 'put-ok')\r")
        .unwrap();
    let t0 = Instant::now();
    while !h.mgr.output_text(&s.id).unwrap().contains("input-ok") {
        assert!(
            t0.elapsed() < T,
            "input echo not seen: {:?}",
            h.mgr.output_text(&s.id)
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    h.mgr.write_input(&s.id, "exit 0\r").unwrap();
    let done = wait_terminal(&h.mgr, &s.id, T);
    assert_eq!(done.state, SessionState::Completed);
    assert!(h.mgr.output_text(&s.id).unwrap().contains("input-ok"));
    assert!(
        h.mgr.write_input(&s.id, "x").is_err(),
        "input after exit rejected"
    );
}

/// No output for a while => IDLE (inferred), never WAITING_INPUT.
#[test]
fn idle_inference() {
    let h = harness_with(CoreSettings {
        idle_after: Duration::from_secs(1),
        ..CoreSettings::default()
    });
    let s = h
        .mgr
        .create_session(ps(
            "Write-Output 'go'; Start-Sleep -Seconds 4; Write-Output 'back'",
        ))
        .unwrap();
    let idle = wait_for(&h.mgr, &s.id, T, |s| s.state == SessionState::Idle);
    assert_eq!(idle.confidence, Confidence::Inferred);
    let back = wait_for(&h.mgr, &s.id, T, |s| s.state != SessionState::Idle);
    assert!(matches!(
        back.state,
        SessionState::Running | SessionState::Completed
    ));
    let done = wait_terminal(&h.mgr, &s.id, T);
    assert_eq!(done.state, SessionState::Completed);
    let states: Vec<String> = h
        .storage
        .list_transitions(&s.id)
        .unwrap()
        .into_iter()
        .map(|t| t.to_state)
        .collect();
    assert!(!states.iter().any(|s| s.starts_with("WAITING")));
}

/// Test 7 — stability: heavy output in several sessions while the "UI" keeps
/// querying, attaching and detaching concurrently.
#[test]
fn t7_stability_under_load() {
    let h = harness();
    let ids: Vec<String> = (0..5)
        .map(|i| {
            h.mgr
                .create_session(ps(&format!("1..4000 | ForEach-Object {{ \"s{i} line $_ ................................................\" }}; Write-Output 'end-{i}'")))
                .unwrap()
                .id
        })
        .collect();

    let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let queries = Arc::new(AtomicUsize::new(0));
    let mut ui = Vec::new();
    for _ in 0..3 {
        let mgr = h.mgr.clone();
        let ids = ids.clone();
        let stop = stop.clone();
        let queries = queries.clone();
        ui.push(std::thread::spawn(move || {
            while !stop.load(Ordering::Relaxed) {
                let _ = mgr.list_sessions();
                for id in &ids {
                    let a = mgr.attach_output(id, Box::new(|_| true)).unwrap();
                    let _ = mgr.snapshot(id);
                    mgr.detach_output(id, a);
                }
                queries.fetch_add(1, Ordering::Relaxed);
            }
        }));
    }
    for (i, id) in ids.iter().enumerate() {
        let done = wait_terminal(&h.mgr, id, Duration::from_secs(120));
        assert_eq!(done.state, SessionState::Completed);
        assert_eq!(
            done.last_activity.as_deref(),
            Some(format!("end-{i}").as_str())
        );
        assert!(done.output_bytes > 4000 * 50, "bytes {}", done.output_bytes);
    }
    stop.store(true, Ordering::Relaxed);
    for t in ui {
        t.join().expect("ui thread did not panic");
    }
    assert!(
        queries.load(Ordering::Relaxed) > 5,
        "UI queries kept being served"
    );
}

/// WSL session (Phase 2). Skipped when WSL or a distro is not installed.
#[test]
fn wsl_session_if_available() {
    let st = WorkspaceManager::detect_wsl();
    let Some(distro) = st.default_distro.clone() else {
        eprintln!("SKIPPED: WSL not available: {:?}", st.error);
        return;
    };
    let h = harness();
    let s = h
        .mgr
        .create_session(spec(
            ShellKind::Wsl {
                distro: Some(distro),
            },
            "echo wsl-$((40+2)); exit 3",
        ))
        .unwrap();
    let done = wait_terminal(&h.mgr, &s.id, Duration::from_secs(120));
    let out = h.mgr.output_text(&s.id).unwrap();
    assert!(out.contains("wsl-42"), "output: {out:?}");
    assert_eq!(
        (done.state, done.exit_code),
        (SessionState::Failed, Some(3))
    );
}

fn uuid_like(s: &str) -> bool {
    s.len() == 36 && s.chars().filter(|c| *c == '-').count() == 4
}
