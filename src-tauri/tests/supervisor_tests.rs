//! Supervisor process tests: a real `agentdock --supervisor` process, clients
//! that disconnect/reconnect (GUI restart), the hook forwarder binary mode,
//! authentication and idle shutdown.

#![cfg(windows)]
#![allow(clippy::zombie_processes)]

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use agentdock_lib::paths::{read_runtime, RuntimeInfo};
use agentdock_lib::rpc::client::{no_push, RpcClient};
use agentdock_lib::rpc::{call_once, runtime_alive};
use serde_json::{json, Value};

const EXE: &str = env!("CARGO_BIN_EXE_agentdock");

fn temp_dir() -> PathBuf {
    let d = std::env::temp_dir().join(format!("agentdock-sup-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn start_supervisor(dir: &Path, idle_secs: u64) -> (std::process::Child, RuntimeInfo) {
    let child = Command::new(EXE)
        .args(["--supervisor", "--data-dir"])
        .arg(dir)
        .env("AGENTDOCK_SUPERVISOR_IDLE_SECS", idle_secs.to_string())
        .env(
            "AGENTDOCK_CLAUDE_SETTINGS",
            dir.join("claude-settings.json"),
        )
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let t0 = Instant::now();
    loop {
        if let Some((info, _)) = runtime_alive(dir) {
            return (child, info);
        }
        assert!(
            t0.elapsed() < Duration::from_secs(20),
            "supervisor did not start"
        );
        std::thread::sleep(Duration::from_millis(100));
    }
}

async fn wait_state(c: &RpcClient, id: &str, pred: impl Fn(&Value) -> bool) -> Value {
    let t0 = Instant::now();
    loop {
        let s = c.call("get_session", json!({"id": id})).await.unwrap();
        if pred(&s) {
            return s;
        }
        assert!(t0.elapsed() < Duration::from_secs(60), "timeout: {s}");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn gui_restart_keeps_sessions_running() {
    let dir = temp_dir();
    let (mut child, info) = start_supervisor(&dir, 2);

    // "GUI #1" starts a session, watches some output, then goes away.
    let gui1 = RpcClient::connect(info.port, &info.token, "gui", true, no_push())
        .await
        .unwrap();
    let s = gui1
        .call(
            "create_session",
            json!({"spec": {"shell": {"type": "powershell"}, "command": "Write-Output 'before-restart'; Start-Sleep -Seconds 4; Write-Output 'after-restart'"}}),
        )
        .await
        .unwrap();
    let id = s["id"].as_str().unwrap().to_string();
    wait_state(&gui1, &id, |s| s["last_activity"] == "before-restart").await;
    drop(gui1); // GUI closed — sessions must keep running in the supervisor
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(
        runtime_alive(&dir).is_some(),
        "supervisor survives GUI exit while a session runs"
    );

    // "GUI #2" reconnects, finds the session still running, re-attaches output.
    let got: Arc<Mutex<String>> = Arc::new(Mutex::new(String::new()));
    let updates: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(vec![]));
    let (g2, u2) = (got.clone(), updates.clone());
    let gui2 = RpcClient::connect(
        info.port,
        &info.token,
        "gui",
        true,
        Arc::new(move |ev, data| match ev {
            "output" => g2
                .lock()
                .unwrap()
                .push_str(data["chunk"].as_str().unwrap_or("")),
            "session-updated" => u2
                .lock()
                .unwrap()
                .push(data["state"].as_str().unwrap_or("").to_string()),
            _ => {}
        }),
    )
    .await
    .unwrap();
    let list = gui2.call("list_sessions", json!({})).await.unwrap();
    let mine = list
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["id"] == id)
        .unwrap()
        .clone();
    assert_eq!(mine["live"], true);
    assert!(matches!(
        mine["state"].as_str(),
        Some("RUNNING") | Some("IDLE")
    ));
    gui2.call("attach_output", json!({"id": id, "key": "k1"}))
        .await
        .unwrap();
    let done = wait_state(&gui2, &id, |s| s["live"] == false).await;
    assert_eq!(done["state"], "COMPLETED");
    tokio::time::sleep(Duration::from_millis(300)).await;
    let text = got.lock().unwrap().clone();
    assert!(
        text.contains("before-restart"),
        "scrollback replayed on re-attach"
    );
    assert!(
        text.contains("after-restart"),
        "live output streamed after re-attach"
    );
    assert!(
        updates.lock().unwrap().iter().any(|s| s == "COMPLETED"),
        "push updates delivered"
    );

    // Hook forwarder mode delivers Claude events into the supervisor.
    let payload = json!({"hook_event_name": "SessionStart", "session_id": "fwd-test", "cwd": "C:\\x\\proj", "source": "startup"});
    let mut hook = Command::new(EXE)
        .args(["hook", "claude"])
        .env("AGENTDOCK_DATA_DIR", &dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    hook.stdin
        .take()
        .unwrap()
        .write_all(payload.to_string().as_bytes())
        .unwrap();
    let out = hook.wait_with_output().unwrap();
    assert!(out.status.success(), "forwarder always exits 0");
    assert!(
        out.stdout.is_empty(),
        "forwarder prints nothing (must not influence Claude Code)"
    );
    let obs = gui2
        .call("get_session", json!({"id": "claude-fwd-test"}))
        .await
        .unwrap();
    assert_eq!(obs["kind"], "observed");
    assert_eq!(obs["state"], "WAITING_INPUT");

    // Forwarder with garbage input or no supervisor still exits 0 silently.
    let bad = Command::new(EXE)
        .args(["hook", "claude"])
        .env("AGENTDOCK_DATA_DIR", dir.join("nowhere"))
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(bad.status.success() && bad.stdout.is_empty());

    // Wrong token is rejected.
    let wrong = RuntimeInfo {
        token: "nope".into(),
        ..info.clone()
    };
    assert!(call_once(&wrong, "test", "ping", Value::Null, Duration::from_secs(2)).is_err());

    // Hooks install requires explicit consent and writes only the given settings file.
    let refused = gui2.call("claude_hooks_install", json!({})).await;
    assert!(refused.is_err());
    let ok = gui2
        .call("claude_hooks_install", json!({"consent": true}))
        .await
        .unwrap();
    assert_eq!(
        ok["status"]["installed_events"].as_array().unwrap().len(),
        10
    );
    let st = gui2
        .call("claude_hooks_uninstall", json!({}))
        .await
        .unwrap();
    assert_eq!(
        st["status"]["installed_events"].as_array().unwrap().len(),
        0
    );

    // Idle shutdown: no clients + no running sessions => exits, runtime file removed.
    // (the observed Claude session above is "active" for 10 minutes, so end it first)
    let end = json!({"hook_event_name": "SessionEnd", "session_id": "fwd-test", "reason": "other"});
    gui2.call("ingest_hook", json!({"source": "claude", "payload": end}))
        .await
        .unwrap();
    drop(gui2);
    let t0 = Instant::now();
    loop {
        if let Ok(Some(_)) = child.try_wait() {
            break;
        }
        assert!(
            t0.elapsed() < Duration::from_secs(20),
            "supervisor should exit when idle"
        );
        std::thread::sleep(Duration::from_millis(200));
    }
    assert!(read_runtime(&dir).is_none(), "runtime file cleaned up");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn shutdown_stops_sessions_and_single_instance() {
    let dir = temp_dir();
    let (mut child, info) = start_supervisor(&dir, 60);
    // A second supervisor for the same data dir exits immediately.
    let second = Command::new(EXE)
        .args(["--supervisor", "--data-dir"])
        .arg(&dir)
        .output()
        .unwrap();
    assert!(second.status.success());
    assert_eq!(
        read_runtime(&dir).unwrap().pid,
        info.pid,
        "first instance keeps running"
    );

    let c = RpcClient::connect(info.port, &info.token, "gui", false, no_push())
        .await
        .unwrap();
    let s = c
        .call("create_session", json!({"spec": {"shell": {"type": "powershell"}, "command": "Start-Sleep -Seconds 60"}}))
        .await
        .unwrap();
    let id = s["id"].as_str().unwrap().to_string();
    wait_state(&c, &id, |s| s["state"] == "RUNNING").await;
    assert!(
        c.call("shutdown", json!({"stop_sessions": false}))
            .await
            .is_err(),
        "refuses while sessions run"
    );
    c.call("shutdown", json!({"stop_sessions": true}))
        .await
        .unwrap();
    let t0 = Instant::now();
    while child.try_wait().unwrap().is_none() {
        assert!(t0.elapsed() < Duration::from_secs(20));
        std::thread::sleep(Duration::from_millis(100));
    }
    // The stop was recorded before exit.
    let storage = agentdock_lib::storage::StorageManager::open(&dir.join("agentdock.db")).unwrap();
    let stored = storage.get_session(&id).unwrap().unwrap();
    assert_eq!(stored.state.as_str(), "STOPPED");
}
