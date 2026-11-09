//! The in-app terminal over the real supervisor RPC (the path the GUI uses):
//! interactive shell → attach (replay flag) → input → live output → re-attach
//! → stop → explicit restart. POSIX PTY only; ConPTY is covered on Windows.

#![cfg(unix)]

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use agentdock_lib::core::AppCore;
use agentdock_lib::rpc::client::RpcClient;
use agentdock_lib::rpc::server::{serve, ServerState};
use agentdock_lib::rpc::DispatchEnv;
use serde_json::{json, Value};

const TOKEN: &str = "terminal-token-0123456789abcdef0123456789abcd";

type Pushes = Arc<Mutex<Vec<(String, String, bool)>>>; // (key, chunk, replay)

async fn client() -> (RpcClient, Pushes) {
    let base = std::env::temp_dir().join(format!("agentdock-term-{}", uuid::Uuid::new_v4()));
    let (shutdown, _) = tokio::sync::watch::channel(false);
    let state = Arc::new(ServerState {
        core: Arc::new(AppCore::new(None).unwrap()),
        env: DispatchEnv {
            exe: PathBuf::from("agentdock"),
            claude_settings: base.join("claude-settings.json"),
            data_dir: base.join("data"),
        },
        token: TOKEN.into(),
        clients: Default::default(),
        shutdown,
    });
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(serve(listener, state));
    let pushes: Pushes = Default::default();
    let p2 = pushes.clone();
    let c = RpcClient::connect(
        port,
        TOKEN,
        "gui",
        true,
        Arc::new(move |event: &str, data: Value| {
            if event == "output" {
                p2.lock().unwrap().push((
                    data["key"].as_str().unwrap_or_default().into(),
                    data["chunk"].as_str().unwrap_or_default().into(),
                    data["replay"].as_bool().expect("replay flag present"),
                ));
            }
        }),
    )
    .await
    .unwrap();
    (c, pushes)
}

fn text_of(p: &Pushes, key: &str, replay: bool) -> String {
    p.lock()
        .unwrap()
        .iter()
        .filter(|(k, _, r)| k == key && *r == replay)
        .map(|(_, c, _)| c.as_str())
        .collect()
}

async fn wait_live(p: &Pushes, key: &str, needle: &str) {
    let t0 = Instant::now();
    while !text_of(p, key, false).contains(needle) {
        assert!(
            t0.elapsed() < Duration::from_secs(20),
            "timeout waiting for {needle:?}: {:?}",
            text_of(p, key, false)
        );
        tokio::time::sleep(Duration::from_millis(30)).await;
    }
}

async fn session_live(c: &RpcClient, id: &str) -> bool {
    c.call("get_session", json!({"id": id})).await.unwrap()["live"]
        .as_bool()
        .unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn terminal_over_rpc() {
    let (c, pushes) = client().await;
    let dir = std::env::temp_dir();
    let s = c
        .call(
            "create_session",
            json!({"spec": {"shell": {"type": "posix"}, "cwd": dir, "cols": 100, "rows": 30}}),
        )
        .await
        .unwrap();
    let id = s["id"].as_str().unwrap().to_string();
    assert_eq!(s["io_mode"], "pty");
    assert!(s["command"].is_null());

    c.call("attach_output", json!({"id": id, "key": "k1"}))
        .await
        .unwrap();
    {
        let p = pushes.lock().unwrap();
        let first = p.iter().find(|(k, _, _)| k == "k1").expect("replay pushed");
        assert!(first.2, "first message is the replay (even when empty)");
        assert_eq!(p.iter().filter(|(k, _, r)| k == "k1" && *r).count(), 1);
    }
    // Keystrokes one by one, in order (as the GUI's input queue sends them).
    for ch in "cd / && printf '%s=%s\\n' P \"$PWD\"\r".chars() {
        c.call("write_input", json!({"id": id, "data": ch.to_string()}))
            .await
            .unwrap();
    }
    wait_live(&pushes, "k1", "P=/\r\n").await;
    c.call("resize_session", json!({"id": id, "cols": 90, "rows": 25}))
        .await
        .unwrap();
    c.call(
        "write_input",
        json!({"id": id, "data": "printf '%s=%s\\n' S \"$(stty size)\"\r"}),
    )
    .await
    .unwrap();
    wait_live(&pushes, "k1", "S=25 90").await;

    // Panel hidden and shown again: one replay with the history, no duplicates.
    c.call("detach_output", json!({"key": "k1"})).await.unwrap();
    c.call("attach_output", json!({"id": id, "key": "k2"}))
        .await
        .unwrap();
    let replay = text_of(&pushes, "k2", true);
    assert_eq!(replay.matches("P=/\r\n").count(), 1, "{replay}");
    c.call(
        "write_input",
        json!({"id": id, "data": "printf '%s=%s\\n' Q \"$PWD\"\r"}),
    )
    .await
    .unwrap();
    wait_live(&pushes, "k2", "Q=/\r\n").await;
    assert!(
        !text_of(&pushes, "k1", false).contains("Q=/"),
        "detached view gets nothing"
    );

    // Explicit stop: process ends, input refused, restart is a new session.
    assert!(c.call("restart_session", json!({"id": id})).await.is_err());
    c.call("stop_session", json!({"id": id})).await.unwrap();
    let t0 = Instant::now();
    while session_live(&c, &id).await {
        assert!(t0.elapsed() < Duration::from_secs(20));
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(c
        .call("write_input", json!({"id": id, "data": "x"}))
        .await
        .is_err());
    let n = c.call("restart_session", json!({"id": id})).await.unwrap();
    let nid = n["id"].as_str().unwrap().to_string();
    assert_ne!(nid, id);
    assert!(n["live"].as_bool().unwrap());
    c.call("attach_output", json!({"id": nid, "key": "k3"}))
        .await
        .unwrap();
    c.call(
        "write_input",
        json!({"id": nid, "data": "printf '%s=%s\\n' R \"$PWD\"\r"}),
    )
    .await
    .unwrap();
    wait_live(
        &pushes,
        "k3",
        &format!("R={}", dir.to_str().unwrap().trim_end_matches('/')),
    )
    .await;
    c.call("stop_session", json!({"id": nid})).await.unwrap();
}

/// New routes with exactly the parameters the frontend (`src/services/api.ts`) sends.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn library_routes_over_rpc() {
    let (c, _) = client().await;
    // Session category: create with explicit category, change, reset.
    let s = c
        .call(
            "create_session",
            json!({"spec": {"shell": {"type": "posix"}, "command": "printf 'L1\\n'; sleep 0.3", "category": "training"}}),
        )
        .await
        .unwrap();
    let id = s["id"].as_str().unwrap().to_string();
    assert_eq!(s["category"], "training");
    assert_eq!(s["category_source"], "user");
    let r = c
        .call("set_session_category", json!({"id": id, "category": "ai"}))
        .await
        .unwrap();
    assert_eq!(r["category"], "ai");
    let r = c
        .call("set_session_category", json!({"id": id, "category": null}))
        .await
        .unwrap();
    assert_eq!(
        (r["category"].as_str(), r["category_source"].as_str()),
        (Some("terminal"), Some("auto"))
    );
    assert!(c
        .call(
            "set_session_category",
            json!({"id": id, "category": "nope"})
        )
        .await
        .is_err());

    // Log polling.
    let t0 = Instant::now();
    loop {
        let v = c
            .call("session_log", json!({"id": id, "after": 0, "limit": 2000}))
            .await
            .unwrap();
        if v["lines"]
            .as_array()
            .unwrap()
            .iter()
            .any(|l| l["text"] == "L1")
        {
            assert_eq!(v["retention"], "memory");
            break;
        }
        assert!(t0.elapsed() < Duration::from_secs(10), "{v}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    // Assets.
    let a = c
        .call(
            "create_asset",
            json!({"asset": {"kind": "agent", "name": "rpc-agent", "description": "", "runtime": "generic", "content": "Do things.", "project_id": ""}}),
        )
        .await
        .unwrap();
    let aid = a["id"].as_str().unwrap().to_string();
    assert_eq!(a["source_status"], "manual");
    let list = c
        .call("list_assets", json!({"query": null, "kind": null}))
        .await
        .unwrap();
    assert_eq!(list.as_array().unwrap().len(), 1);
    let none = c
        .call("list_assets", json!({"query": "zzz", "kind": "tool"}))
        .await
        .unwrap();
    assert!(none.as_array().unwrap().is_empty());
    c.call(
        "update_asset",
        json!({"id": aid, "asset": {"description": "d"}}),
    )
    .await
    .unwrap();
    let dir = std::env::temp_dir().join(format!("agentdock-rpc-asset-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let f = dir.join("helper.md");
    std::fs::write(&f, "# Helper\nHelp.\n").unwrap();
    let out = c
        .call(
            "import_assets",
            json!({"path": f, "mode": "reference", "project_id": null}),
        )
        .await
        .unwrap();
    assert_eq!(out[0]["action"], "created");
    let scan = c
        .call("scan_asset_sources", json!({"project_id": null}))
        .await
        .unwrap();
    assert!(scan.is_array());
    assert_eq!(
        c.call("delete_asset", json!({"id": aid})).await.unwrap(),
        json!(true)
    );
}

/// Bulk restart and removal routes with the parameters the frontend sends.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn restart_and_remove_routes_over_rpc() {
    let (c, _) = client().await;
    let s = c
        .call(
            "create_session",
            json!({"spec": {"shell": {"type": "posix"}, "command": "true", "project_id": "rp"}}),
        )
        .await
        .unwrap();
    let id = s["id"].as_str().unwrap().to_string();
    let t0 = Instant::now();
    while session_live(&c, &id).await {
        assert!(t0.elapsed() < Duration::from_secs(20));
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let plan = c
        .call("restart_plan", json!({"project_id": "rp"}))
        .await
        .unwrap();
    let item = plan["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["id"] == id.as_str())
        .unwrap()
        .clone();
    assert!(item["blocked"].is_null(), "{item}");
    let b = c
        .call(
            "restart_sessions",
            json!({"batch_id": "rpc-1", "project_id": "rp", "targets": [{"id": id, "live": false}], "allow_running": false}),
        )
        .await
        .unwrap();
    assert_eq!(b["id"], "rpc-1");
    let t0 = Instant::now();
    let done = loop {
        let b = c
            .call("restart_batch", json!({"batch_id": "rpc-1"}))
            .await
            .unwrap();
        if b["done"].as_bool().unwrap() {
            break b;
        }
        assert!(t0.elapsed() < Duration::from_secs(20));
        tokio::time::sleep(Duration::from_millis(50)).await;
    };
    assert_eq!(done["items"][0]["status"], "started", "{done}");
    let list = c.call("restart_batches", json!({})).await.unwrap();
    assert_eq!(list[0]["id"], "rpc-1");
    let nid = done["items"][0]["new_id"].as_str().unwrap().to_string();
    c.call("stop_session", json!({"id": nid})).await.unwrap();
    c.call("remove_session", json!({"id": id})).await.unwrap();
    assert!(c
        .call("get_session", json!({"id": id}))
        .await
        .unwrap()
        .is_null());
}
