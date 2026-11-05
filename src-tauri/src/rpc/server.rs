//! Supervisor-side RPC server (tokio).

use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{broadcast, mpsc, watch};

use super::{dispatch, DispatchEnv, Hello, Request};
use crate::core::event_bus::BusMessage;
use crate::core::AppCore;

/// Max queued output bytes per connection before output sinks are dropped
/// (the GUI then re-attaches and gets the scrollback again).
const OUTPUT_BUDGET: usize = 32 * 1024 * 1024;

pub struct ServerState {
    pub core: Arc<AppCore>,
    pub env: DispatchEnv,
    pub token: String,
    pub clients: AtomicUsize,
    pub shutdown: watch::Sender<bool>,
}

pub async fn serve(listener: TcpListener, state: Arc<ServerState>) {
    let mut stop = state.shutdown.subscribe();
    loop {
        tokio::select! {
            accepted = listener.accept() => {
                if let Ok((stream, _)) = accepted {
                    let st = state.clone();
                    tokio::spawn(async move { handle(stream, st).await });
                }
            }
            _ = stop.changed() => break,
        }
    }
}

fn bus_push(msg: &BusMessage) -> Option<Value> {
    Some(match msg {
        BusMessage::SessionUpdated(s) => json!({"event": "session-updated", "data": s}),
        BusMessage::StateChanged(t) => json!({"event": "state-changed", "data": t}),
        BusMessage::Event(e) => json!({"event": "agentdock-event", "data": e}),
        BusMessage::Resource(r) => json!({"event": "resource-sample", "data": r}),
        BusMessage::Notification(n) => json!({"event": "notification", "data": n}),
    })
}

/// Constant-time comparison for the auth token.
fn token_eq(a: &str, b: &str) -> bool {
    a.len() == b.len()
        && a.bytes()
            .zip(b.bytes())
            .fold(0u8, |acc, (x, y)| acc | (x ^ y))
            == 0
}

async fn handle(stream: TcpStream, st: Arc<ServerState>) {
    let _ = stream.set_nodelay(true);
    let (rd, mut wr) = stream.into_split();
    let mut lines = BufReader::new(rd).lines();
    let hello: Hello = match lines.next_line().await {
        Ok(Some(l)) => match serde_json::from_str(&l) {
            Ok(h) => h,
            Err(_) => return,
        },
        _ => return,
    };
    if !token_eq(&hello.auth, &st.token) {
        let _ = wr.write_all(b"{\"error\":\"unauthorized\"}\n").await;
        return;
    }
    st.clients.fetch_add(1, Ordering::SeqCst);

    let (tx, mut rx) = mpsc::unbounded_channel::<String>();
    let queued = Arc::new(AtomicUsize::new(0));
    let q2 = queued.clone();
    let writer = tokio::spawn(async move {
        while let Some(line) = rx.recv().await {
            q2.fetch_sub(
                line.len().min(q2.load(Ordering::Relaxed)),
                Ordering::Relaxed,
            );
            if wr.write_all(line.as_bytes()).await.is_err() || wr.write_all(b"\n").await.is_err() {
                break;
            }
        }
    });

    let bus_task = if hello.subscribe {
        let mut sub = st.core.bus.subscribe();
        let tx = tx.clone();
        Some(tokio::spawn(async move {
            loop {
                match sub.recv().await {
                    Ok(msg) => {
                        if let Some(v) = bus_push(&msg) {
                            if tx.send(v.to_string()).is_err() {
                                break;
                            }
                        }
                    }
                    Err(broadcast::error::RecvError::Lagged(_)) => {
                        // Snapshots are idempotent; ask the client to resync.
                        let _ = tx.send(json!({"event": "resync", "data": null}).to_string());
                    }
                    Err(broadcast::error::RecvError::Closed) => break,
                }
            }
        }))
    } else {
        None
    };

    let attaches: Arc<Mutex<HashMap<String, (String, u64)>>> = Arc::new(Mutex::new(HashMap::new()));
    let respond = |tx: &mpsc::UnboundedSender<String>, id: u64, r: Result<Value, String>| {
        let v = match r {
            Ok(v) => json!({"id": id, "result": v}),
            Err(e) => json!({"id": id, "error": e}),
        };
        let _ = tx.send(v.to_string());
    };

    while let Ok(Some(line)) = lines.next_line().await {
        let Ok(req) = serde_json::from_str::<Request>(&line) else {
            let _ = tx.send(json!({"error": "invalid request"}).to_string());
            continue;
        };
        let p = req.params.clone();
        match req.method.as_str() {
            "attach_output" => {
                // `key` is chosen by the client so output pushed before the
                // response arrives can already be routed.
                let r = (|| {
                    let id = p
                        .get("id")
                        .and_then(Value::as_str)
                        .ok_or("missing id")?
                        .to_string();
                    let key = p
                        .get("key")
                        .and_then(Value::as_str)
                        .ok_or("missing key")?
                        .to_string();
                    let tx2 = tx.clone();
                    let q = queued.clone();
                    let k2 = key.clone();
                    let attach_id = st
                        .core
                        .sessions
                        .attach_output(
                            &id,
                            Box::new(move |chunk| {
                                if q.load(Ordering::Relaxed) > OUTPUT_BUDGET {
                                    let _ = tx2.send(
                                        json!({"event": "output-overflow", "data": {"key": k2}})
                                            .to_string(),
                                    );
                                    return false;
                                }
                                let line =
                                    json!({"event": "output", "data": {"key": k2, "chunk": chunk}})
                                        .to_string();
                                q.fetch_add(line.len(), Ordering::Relaxed);
                                tx2.send(line).is_ok()
                            }),
                        )
                        .map_err(|e| e.to_string())?;
                    attaches.lock().unwrap().insert(key, (id, attach_id));
                    Ok::<Value, String>(json!({"attach_id": attach_id}))
                })();
                respond(&tx, req.id, r);
            }
            "detach_output" => {
                let key = p
                    .get("key")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string();
                if let Some((sid, aid)) = attaches.lock().unwrap().remove(&key) {
                    st.core.sessions.detach_output(&sid, aid);
                }
                respond(&tx, req.id, Ok(Value::Null));
            }
            "shutdown" => {
                let stop_sessions = p
                    .get("stop_sessions")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                if !stop_sessions && st.core.sessions.running_count() > 0 {
                    respond(
                        &tx,
                        req.id,
                        Err("실행 중인 세션이 있습니다 (stop_sessions=true 필요)".into()),
                    );
                    continue;
                }
                let core = st.core.clone();
                let _ = tokio::task::spawn_blocking(move || {
                    core.sessions.stop_all();
                    // Wait briefly for exits to be recorded.
                    for _ in 0..50 {
                        if core.sessions.running_count() == 0 {
                            break;
                        }
                        std::thread::sleep(std::time::Duration::from_millis(100));
                    }
                })
                .await;
                respond(&tx, req.id, Ok(json!({"stopping": true})));
                let _ = st.shutdown.send(true);
            }
            _ => {
                let st2 = st.clone();
                let tx2 = tx.clone();
                tokio::spawn(async move {
                    let method = req.method.clone();
                    let r = tokio::task::spawn_blocking(move || {
                        dispatch(&st2.core, &st2.env, &method, &p)
                    })
                    .await
                    .unwrap_or_else(|e| Err(format!("internal error: {e}")));
                    respond(&tx2, req.id, r);
                });
            }
        }
    }

    for (_, (sid, aid)) in attaches.lock().unwrap().drain() {
        st.core.sessions.detach_output(&sid, aid);
    }
    if let Some(t) = bus_task {
        t.abort();
    }
    drop(tx);
    let _ = writer.await;
    st.clients.fetch_sub(1, Ordering::SeqCst);
}
