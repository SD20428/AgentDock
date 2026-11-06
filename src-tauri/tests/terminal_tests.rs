//! Interactive terminal sessions on a real POSIX PTY (Linux/macOS).
//!
//! These drive the same path as the in-app terminal: an interactive shell
//! (no command) in a PTY, keystrokes through `write_input`, output through an
//! attached sink. Windows (ConPTY) has its own suite in `session_tests.rs`.

#![cfg(unix)]

mod common;

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use agentdock_lib::adapters::shell::ShellKind;
use agentdock_lib::core::session::SessionManager;
use common::*;

const T: Duration = Duration::from_secs(20);

struct Viewer {
    replays: Arc<Mutex<Vec<String>>>,
    live: Arc<Mutex<String>>,
    attach_id: u64,
}

/// Attach like the GUI does: the first sink call is the replay, later calls are live.
fn attach(mgr: &SessionManager, id: &str) -> Viewer {
    let replays = Arc::new(Mutex::new(Vec::new()));
    let live = Arc::new(Mutex::new(String::new()));
    let (r2, l2) = (replays.clone(), live.clone());
    let first = std::sync::atomic::AtomicBool::new(true);
    let attach_id = mgr
        .attach_output(
            id,
            Box::new(move |c| {
                if first.swap(false, std::sync::atomic::Ordering::Relaxed) {
                    r2.lock().unwrap().push(c);
                } else {
                    l2.lock().unwrap().push_str(&c);
                }
                true
            }),
        )
        .unwrap();
    Viewer {
        replays,
        live,
        attach_id,
    }
}

fn wait_text(buf: &Arc<Mutex<String>>, needle: &str) -> String {
    let t0 = Instant::now();
    loop {
        let s = buf.lock().unwrap().clone();
        if s.contains(needle) {
            return s;
        }
        if t0.elapsed() > T {
            panic!("timeout waiting for {needle:?}; output:\n{s}");
        }
        std::thread::sleep(Duration::from_millis(30));
    }
}

fn interactive(mgr: &SessionManager, cwd: Option<&str>) -> String {
    let mut sp = spec(ShellKind::Posix, "");
    sp.cwd = cwd.map(str::to_string);
    let s = mgr.create_session(sp).unwrap();
    assert!(s.live, "{s:#?}");
    assert!(s.command.is_none(), "interactive shell, no command");
    s.id
}

/// Type a command and wait for its marker output (computed by the shell, so
/// the echo of the typed line never matches).
fn run(mgr: &SessionManager, id: &str, v: &Viewer, cmd: &str, marker: &str) -> String {
    mgr.write_input(id, &format!("{cmd}\r")).unwrap();
    let out = wait_text(&v.live, marker);
    out[out.find(marker).unwrap()..].to_string()
}

#[test]
fn shell_state_persists_between_commands() {
    let h = harness();
    let dir = std::env::temp_dir();
    let id = interactive(&h.mgr, Some(dir.to_str().unwrap()));
    let v = attach(&h.mgr, &id);
    assert_eq!(v.replays.lock().unwrap().len(), 1, "replay delivered first");

    let first = run(&h.mgr, &id, &v, "printf 'P1=%s:%s\\n' A \"$PWD\"", "P1=A:");
    assert!(
        first.contains(dir.to_str().unwrap().trim_end_matches('/')),
        "{first}"
    );
    run(&h.mgr, &id, &v, "cd / && printf 'CD=%s\\n' ok", "CD=ok");
    let second = run(&h.mgr, &id, &v, "printf 'P2=%s:%s\\n' B \"$PWD\"", "P2=B:");
    assert!(
        second.starts_with("P2=B:/\r\n") || second.starts_with("P2=B:/\n"),
        "same shell keeps cwd: {second:?}"
    );
    // Variables survive too: one process, not one per command.
    run(&h.mgr, &id, &v, "X_DOCK=kept", "");
    run(
        &h.mgr,
        &id,
        &v,
        "printf 'VAR=%s%s\\n' \"$X_DOCK\" .",
        "VAR=kept.",
    );
    // The shell sees a real terminal.
    run(
        &h.mgr,
        &id,
        &v,
        "test -t 0 && printf 'TTY=%s\\n' \"$TERM\"",
        "TTY=xterm-256color",
    );
    h.mgr.stop(&id).unwrap();
    wait_terminal(&h.mgr, &id, T);
}

#[test]
fn ctrl_c_interrupts_and_shell_survives() {
    let h = harness();
    let id = interactive(&h.mgr, None);
    let v = attach(&h.mgr, &id);
    run(&h.mgr, &id, &v, "printf 'READY%s\\n' 1", "READY1");
    h.mgr
        .write_input(&id, "sleep 30; printf 'SLEPT%s\\n' 1\r")
        .unwrap();
    std::thread::sleep(Duration::from_millis(400));
    let t0 = Instant::now();
    h.mgr.write_input(&id, "\x03").unwrap(); // Ctrl+C
    run(&h.mgr, &id, &v, "printf 'AFTER%s\\n' 1", "AFTER1");
    assert!(
        t0.elapsed() < Duration::from_secs(10),
        "sleep was interrupted"
    );
    assert!(!v.live.lock().unwrap().contains("SLEPT1"));
    assert!(
        h.mgr.snapshot(&id).unwrap().live,
        "the shell itself is still running"
    );

    // Ctrl+D on an empty prompt ends the shell; the exit is recorded.
    h.mgr.write_input(&id, "\x04").unwrap();
    let done = wait_terminal(&h.mgr, &id, T);
    assert_eq!(done.exit_code, Some(0), "{done:#?}");
    assert!(
        h.mgr.write_input(&id, "x").is_err(),
        "ended session is read-only"
    );
}

#[test]
fn korean_and_ansi_round_trip() {
    let h = harness();
    let id = interactive(&h.mgr, None);
    let v = attach(&h.mgr, &id);
    // Korean typed as input and produced by the shell.
    let out = run(&h.mgr, &id, &v, "printf '%s=%s\\n' KO '한글 출력'", "KO=");
    assert!(out.starts_with("KO=한글 출력"), "{out:?}");
    let out = run(
        &h.mgr,
        &id,
        &v,
        "printf '%s=\\033[31m%s\\033[0m\\n' C red",
        "C=",
    );
    assert!(
        out.starts_with("C=\x1b[31mred\x1b[0m"),
        "ANSI passed through: {out:?}"
    );
    h.mgr.stop(&id).unwrap();
    wait_terminal(&h.mgr, &id, T);
}

#[test]
fn resize_reaches_the_pty() {
    let h = harness();
    let id = interactive(&h.mgr, None);
    let v = attach(&h.mgr, &id);
    run(&h.mgr, &id, &v, "printf 'R0%s\\n' 0", "R00");
    h.mgr.resize(&id, 101, 33).unwrap();
    let out = run(
        &h.mgr,
        &id,
        &v,
        "printf '%s=%s\\n' SIZE \"$(stty size)\"",
        "SIZE=",
    );
    assert!(out.starts_with("SIZE=33 101"), "{out:?}");
    h.mgr.stop(&id).unwrap();
    wait_terminal(&h.mgr, &id, T);
}

#[test]
fn reattach_replays_once_without_duplicates() {
    let h = harness();
    let id = interactive(&h.mgr, None);
    let v1 = attach(&h.mgr, &id);
    run(&h.mgr, &id, &v1, "printf 'ONE%s\\n' 1", "ONE1");
    h.mgr.detach_output(&id, v1.attach_id); // panel hidden / page left
    assert_eq!(h.mgr.attached_sinks(&id), 0);
    h.mgr.write_input(&id, "printf 'TWO%s\\n' 2\r").unwrap();
    let t0 = Instant::now();
    while !h.mgr.output_text(&id).unwrap().contains("TWO2") {
        assert!(t0.elapsed() < T, "core keeps collecting while hidden");
        std::thread::sleep(Duration::from_millis(30));
    }
    assert!(!v1.live.lock().unwrap().contains("TWO2"));

    let v2 = attach(&h.mgr, &id);
    let replay = v2.replays.lock().unwrap()[0].clone();
    assert_eq!(replay.matches("ONE1").count(), 1, "{replay}");
    assert_eq!(replay.matches("TWO2").count(), 1, "{replay}");
    run(&h.mgr, &id, &v2, "printf 'THREE%s\\n' 3", "THREE3");
    assert!(
        !v2.live.lock().unwrap().contains("TWO2"),
        "live stream does not repeat the replay"
    );
    assert_eq!(h.mgr.attached_sinks(&id), 1, "no sink accumulation");
    h.mgr.stop(&id).unwrap();
    wait_terminal(&h.mgr, &id, T);
}

#[test]
fn cursor_query_goes_to_viewer_and_never_into_scrollback() {
    let h = harness();
    let id = interactive(&h.mgr, None);
    let v = attach(&h.mgr, &id);
    run(&h.mgr, &id, &v, "printf 'Q0%s\\n' 0", "Q00");
    // A TUI asks for the cursor position; the viewer (xterm.js) answers.
    h.mgr
        .write_input(&id, "printf '\\033[6n'; printf 'QDONE%s\\n' 1\r")
        .unwrap();
    let out = wait_text(&v.live, "QDONE1");
    assert!(
        out.contains("\x1b[6n"),
        "query forwarded to the attached viewer"
    );
    assert!(
        !h.mgr.output_text(&id).unwrap().contains("\x1b[6n"),
        "not replayed later"
    );
    h.mgr.stop(&id).unwrap();
    wait_terminal(&h.mgr, &id, T);
}

#[test]
fn hidden_session_answers_cursor_query() {
    let h = harness();
    // No viewer attached at all: the program's query is answered by the core.
    let s = h
        .mgr
        .create_session(spec(
            ShellKind::Posix,
            "stty -echo raw; printf '\\033[6n'; ans=$(dd bs=1 count=6 2>/dev/null); stty sane; printf 'GOT=%s\\n' \"$(printf %s \"$ans\" | tr -d '\\033')\"",
        ))
        .unwrap();
    let done = wait_terminal(&h.mgr, &s.id, T);
    let out = h.mgr.output_text(&s.id).unwrap();
    assert!(out.contains("GOT=[1;1R"), "{out:?} {done:#?}");
    assert!(!out.contains("\x1b[6n"));
}

#[test]
fn sessions_do_not_mix_io() {
    let h = harness();
    let a = interactive(&h.mgr, None);
    let b = interactive(&h.mgr, None);
    let va = attach(&h.mgr, &a);
    let vb = attach(&h.mgr, &b);
    run(&h.mgr, &a, &va, "printf 'AAA%s\\n' 1", "AAA1");
    run(&h.mgr, &b, &vb, "printf 'BBB%s\\n' 2", "BBB2");
    assert!(!va.live.lock().unwrap().contains("BBB"));
    assert!(!vb.live.lock().unwrap().contains("AAA"));
    for id in [&a, &b] {
        h.mgr.stop(id).unwrap();
        wait_terminal(&h.mgr, id, T);
    }
}

#[test]
fn explicit_stop_cleans_up_and_restart_is_explicit() {
    let h = harness();
    let dir = std::env::temp_dir();
    let id = interactive(&h.mgr, Some(dir.to_str().unwrap()));
    let v = attach(&h.mgr, &id);
    run(&h.mgr, &id, &v, "printf 'UP%s\\n' 1", "UP1");
    assert!(
        h.mgr.restart_session(&id).is_err(),
        "running session is not restarted"
    );
    let pid = h.mgr.snapshot(&id).unwrap().pid.unwrap();

    h.mgr.stop(&id).unwrap();
    let done = wait_terminal(&h.mgr, &id, T);
    assert!(!done.live);
    assert!(done.ended_at.is_some());
    assert_eq!(h.mgr.running_count(), 0, "killer released");
    assert!(h.mgr.write_input(&id, "x").is_err());
    assert!(h.mgr.resize(&id, 80, 24).is_err(), "PTY master released");
    let t0 = Instant::now();
    while std::path::Path::new(&format!("/proc/{pid}")).exists() && t0.elapsed() < T {
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(
        !std::path::Path::new(&format!("/proc/{pid}")).exists() || cfg!(not(target_os = "linux")),
        "shell process gone"
    );

    let again = h.mgr.restart_session(&id).unwrap();
    assert_ne!(again.id, id, "restart creates a new session");
    assert!(again.live);
    assert_eq!(again.cwd, done.cwd, "same working folder");
    assert_eq!(again.name, done.name);
    assert!(
        h.mgr.snapshot(&id).is_some(),
        "ended session kept as history"
    );
    let v2 = attach(&h.mgr, &again.id);
    run(&h.mgr, &again.id, &v2, "printf 'RE%s\\n' 1", "RE1");
    h.mgr.stop(&again.id).unwrap();
    wait_terminal(&h.mgr, &again.id, T);
}

#[test]
fn spawn_failure_is_reported() {
    let h = harness();
    let mut sp = spec(ShellKind::Posix, "");
    sp.cwd = Some("/definitely/missing/agentdock-dir".into());
    let err = h.mgr.create_session(sp).unwrap_err().to_string();
    assert!(err.contains("working directory does not exist"), "{err}");
}

#[test]
fn viewer_that_does_not_answer_cursor_query_does_not_stall() {
    // Regression (Windows CI t2b): a sink that is not a terminal never answers
    // the cursor query; the core answers after a grace period.
    let h = harness();
    let id = interactive(&h.mgr, None);
    let v = attach(&h.mgr, &id);
    run(&h.mgr, &id, &v, "printf 'S%s\\n' 0", "S0");
    h.mgr
        .write_input(
            &id,
            "stty -echo raw; printf '\\033[6n'; ans=$(dd bs=1 count=6 2>/dev/null); stty sane; printf '%s=%s\\n' GOT \"$(printf %s \"$ans\" | tr -d '\\033')\"\r",
        )
        .unwrap();
    let out = wait_text(&v.live, "GOT=");
    assert!(out.contains("GOT=[1;1R"), "{out:?}");
    h.mgr.stop(&id).unwrap();
    wait_terminal(&h.mgr, &id, T);
}
