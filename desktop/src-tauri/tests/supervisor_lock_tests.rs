//! R-05: one supervisor per data directory, also when several start at the same
//! time (real `agentdock --supervisor` processes; headless, any OS).
//!
//! Distinct from `supervisor_tests::shutdown_stops_sessions_and_single_instance`
//! (Windows), which starts a second instance only after the first is running.

#![allow(clippy::zombie_processes)]

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use agentdock_lib::paths::{read_runtime, RuntimeInfo};
use agentdock_lib::rpc::{call_once, runtime_alive};
use serde_json::{json, Value};

const EXE: &str = env!("CARGO_BIN_EXE_agentdock");

fn temp_dir() -> PathBuf {
    let d = std::env::temp_dir().join(format!("agentdock-lock-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn spawn(dir: &Path) -> Child {
    Command::new(EXE)
        .args(["--supervisor", "--data-dir"])
        .arg(dir)
        .env("AGENTDOCK_SUPERVISOR_IDLE_SECS", "60")
        .env(
            "AGENTDOCK_CLAUDE_SETTINGS",
            dir.join("claude-settings.json"),
        )
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap()
}

fn wait_runtime(dir: &Path) -> RuntimeInfo {
    let t0 = Instant::now();
    loop {
        if let Some((info, _)) = runtime_alive(dir) {
            return info;
        }
        assert!(t0.elapsed() < Duration::from_secs(20), "no supervisor");
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// Wait until every child but the owner has exited; returns their stderr.
fn wait_losers(children: &mut [Child], owner_pid: u32) -> Vec<String> {
    let t0 = Instant::now();
    let mut out = vec![];
    for c in children.iter_mut().filter(|c| c.id() != owner_pid) {
        loop {
            if let Some(st) = c.try_wait().unwrap() {
                assert!(st.success(), "second instance exits cleanly: {st:?}");
                let mut s = String::new();
                use std::io::Read;
                c.stderr.take().unwrap().read_to_string(&mut s).unwrap();
                out.push(s);
                break;
            }
            assert!(
                t0.elapsed() < Duration::from_secs(20),
                "a second supervisor kept running"
            );
            std::thread::sleep(Duration::from_millis(50));
        }
    }
    out
}

fn call(info: &RuntimeInfo, method: &str, params: Value) -> Value {
    call_once(info, "test", method, params, Duration::from_secs(10))
        .unwrap_or_else(|e| panic!("{method}: {e}"))
}

fn long_running() -> Value {
    if cfg!(windows) {
        json!({"shell": {"type": "powershell"}, "command": "Start-Sleep -Seconds 60"})
    } else {
        json!({"shell": {"type": "posix"}, "command": "sleep 60"})
    }
}

fn shutdown(info: &RuntimeInfo, owner: &mut Child) {
    let _ = call_once(
        info,
        "test",
        "shutdown",
        json!({"stop_sessions": true}),
        Duration::from_secs(10),
    );
    let t0 = Instant::now();
    while owner.try_wait().unwrap().is_none() {
        if t0.elapsed() > Duration::from_secs(20) {
            let _ = owner.kill();
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

#[test]
fn concurrent_starts_leave_exactly_one_owner() {
    let dir = temp_dir();
    let mut children: Vec<Child> = (0..4).map(|_| spawn(&dir)).collect();
    let info = wait_runtime(&dir);
    assert!(children.iter().any(|c| c.id() == info.pid));
    let losers = wait_losers(&mut children, info.pid);
    assert_eq!(losers.len(), 3);
    for err in &losers {
        assert!(err.contains("already running"), "loser stderr: {err}");
    }
    // The runtime file still belongs to the owner, which still answers.
    assert_eq!(read_runtime(&dir).unwrap().pid, info.pid);
    assert_eq!(call(&info, "ping", json!({}))["pid"], info.pid);

    // Later starts while the owner runs a session: they never initialise a core,
    // so the session is not marked DISCONNECTED (ownership kept).
    let s = call(&info, "create_session", json!({"spec": long_running()}));
    let id = s["id"].as_str().unwrap().to_string();
    let t0 = Instant::now();
    while call(&info, "get_session", json!({"id": id}))["state"] != "RUNNING" {
        assert!(t0.elapsed() < Duration::from_secs(20));
        std::thread::sleep(Duration::from_millis(100));
    }
    let mut late: Vec<Child> = (0..3).map(|_| spawn(&dir)).collect();
    let late_losers = wait_losers(&mut late, info.pid);
    assert_eq!(late_losers.len(), 3);
    let sess = call(&info, "get_session", json!({"id": id}));
    assert_eq!(sess["state"], "RUNNING", "{sess}");
    assert_eq!(sess["live"], true);
    let storage = agentdock_lib::storage::StorageManager::open(&dir.join("agentdock.db")).unwrap();
    assert_eq!(
        storage.get_session(&id).unwrap().unwrap().state.as_str(),
        "RUNNING",
        "stored session not taken over by a later instance"
    );
    drop(storage);
    assert_eq!(read_runtime(&dir).unwrap().pid, info.pid);

    let mut owner = children.into_iter().find(|c| c.id() == info.pid).unwrap();
    shutdown(&info, &mut owner);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn killed_owner_leaves_no_stale_lock() {
    let dir = temp_dir();
    let mut first = spawn(&dir);
    let info = wait_runtime(&dir);
    assert_eq!(info.pid, first.id());
    // Crash: no cleanup, the runtime file stays behind.
    first.kill().unwrap();
    let _ = first.wait();
    assert!(read_runtime(&dir).is_some(), "stale runtime file left");
    let mut second = spawn(&dir);
    let t0 = Instant::now();
    let info2 = loop {
        if let Some((i, _)) = runtime_alive(&dir) {
            if i.pid == second.id() {
                break i;
            }
        }
        assert!(
            second.try_wait().unwrap().is_none(),
            "second supervisor gave up"
        );
        assert!(t0.elapsed() < Duration::from_secs(20));
        std::thread::sleep(Duration::from_millis(100));
    };
    assert_eq!(call(&info2, "ping", json!({}))["pid"], second.id());
    shutdown(&info2, &mut second);
    let _ = std::fs::remove_dir_all(dir);
}
