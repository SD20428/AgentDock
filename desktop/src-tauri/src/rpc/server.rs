//! Supervisor-side RPC server (tokio).
//!
//! Resource limits per connection (R-06 of the 2026-11-06 review):
//! * the `Hello` must arrive within [`AUTH_TIMEOUT`] and be at most
//!   [`MAX_HELLO_BYTES`]; any later frame at most [`MAX_FRAME_BYTES`] — a longer
//!   frame (with or without newline) closes the connection;
//! * outgoing messages go through a bounded queue whose byte size is counted
//!   exactly for every message (responses, bus pushes and output alike);
//! * terminal output is dropped above [`OUTPUT_BUDGET`] queued bytes (the client
//!   gets `output-overflow` and re-attaches to get the scrollback again), bus
//!   pushes above [`PUSH_BUDGET`] (the client gets `resync` once there is room);
//! * at most [`MAX_INFLIGHT`] requests run at once; further requests are not read
//!   until one finishes (backpressure instead of unbounded tasks).

use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{json, Value};
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{broadcast, mpsc, watch, Semaphore};

use super::{dispatch, DispatchEnv, Hello, Request};
use crate::core::event_bus::BusMessage;
use crate::core::AppCore;

/// Max queued bytes per connection before output sinks are dropped.
pub const OUTPUT_BUDGET: usize = 32 * 1024 * 1024;
/// Max queued bytes per connection before bus pushes are skipped (→ resync).
pub const PUSH_BUDGET: usize = 16 * 1024 * 1024;
/// Time an unauthenticated connection may take to send its `Hello`.
pub const AUTH_TIMEOUT: Duration = Duration::from_secs(5);
pub const MAX_HELLO_BYTES: usize = 64 * 1024;
/// Largest request frame (hook payloads, ingested events, input ≤ 64 KB…).
pub const MAX_FRAME_BYTES: usize = 8 * 1024 * 1024;
/// Concurrent requests per connection.
pub const MAX_INFLIGHT: usize = 32;
/// Outgoing queue length (messages). The last [`QUEUE_RESERVE`] slots are kept
/// for responses and control messages (overflow / resync).
const QUEUE_MESSAGES: usize = 16 * 1024;
const QUEUE_RESERVE: usize = 1024;

/// Bounded outgoing queue of one connection with exact byte accounting: every
/// message adds its length when queued and the writer subtracts the same length
/// once it is written.
#[derive(Clone)]
pub struct Outbox {
    tx: mpsc::Sender<String>,
    queued: Arc<AtomicUsize>,
}

impl Outbox {
    pub fn new(capacity: usize) -> (Self, mpsc::Receiver<String>) {
        let (tx, rx) = mpsc::channel(capacity);
        (
            Self {
                tx,
                queued: Arc::new(AtomicUsize::new(0)),
            },
            rx,
        )
    }

    /// Bytes queued and not yet written.
    pub fn queued(&self) -> usize {
        self.queued.load(Ordering::Acquire)
    }

    /// Free queue slots.
    pub fn room(&self) -> usize {
        self.tx.capacity()
    }

    /// Non-blocking push (for synchronous callers such as output sinks).
    pub fn try_push(&self, line: String) -> bool {
        let n = line.len();
        self.queued.fetch_add(n, Ordering::AcqRel);
        if self.tx.try_send(line).is_err() {
            self.queued.fetch_sub(n, Ordering::AcqRel);
            return false;
        }
        true
    }

    /// Push, waiting for a free slot (backpressure).
    pub async fn push(&self, line: String) -> bool {
        let n = line.len();
        self.queued.fetch_add(n, Ordering::AcqRel);
        if self.tx.send(line).await.is_err() {
            self.queued.fetch_sub(n, Ordering::AcqRel);
            return false;
        }
        true
    }

    /// Byte counter for the writer, which subtracts each line's length after
    /// taking it from the queue. (The writer must not hold a sender, or the
    /// queue would never close.)
    pub fn counter(&self) -> Arc<AtomicUsize> {
        self.queued.clone()
    }

    /// Room for a best-effort message (output / bus push) without using the
    /// slots reserved for responses and control messages.
    fn has_room_for(&self, budget: usize) -> bool {
        self.queued() <= budget && self.room() > QUEUE_RESERVE
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum FrameError {
    TooLong,
    Io(std::io::ErrorKind),
}

/// Read one newline-terminated frame of at most `max` bytes (without the line
/// break). `Ok(None)` = clean EOF. Stops reading as soon as the limit is
/// exceeded, so a peer that never sends a newline cannot grow the buffer.
pub async fn read_frame<R: AsyncBufRead + Unpin>(
    r: &mut R,
    max: usize,
) -> Result<Option<Vec<u8>>, FrameError> {
    let mut buf = Vec::new();
    loop {
        let avail = r.fill_buf().await.map_err(|e| FrameError::Io(e.kind()))?;
        if avail.is_empty() {
            // EOF: a final line without newline still counts (like `lines()`).
            return Ok((!buf.is_empty()).then_some(buf));
        }
        match avail.iter().position(|b| *b == b'\n') {
            Some(i) => {
                if buf.len() + i > max {
                    return Err(FrameError::TooLong);
                }
                buf.extend_from_slice(&avail[..i]);
                r.consume(i + 1);
                if buf.last() == Some(&b'\r') {
                    buf.pop();
                }
                return Ok(Some(buf));
            }
            None => {
                let n = avail.len();
                if buf.len() + n > max {
                    return Err(FrameError::TooLong);
                }
                buf.extend_from_slice(avail);
                r.consume(n);
            }
        }
    }
}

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
        BusMessage::Orchestration(v) => json!({"event": "orchestration-updated", "data": v}),
        BusMessage::SessionRemoved { id, project_id } => {
            json!({"event": "session-removed", "data": {"id": id, "project_id": project_id}})
        }
        BusMessage::Restart(v) => json!({"event": "restart-batch-updated", "data": v}),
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
    let mut rd = BufReader::new(rd);
    let hello: Hello =
        match tokio::time::timeout(AUTH_TIMEOUT, read_frame(&mut rd, MAX_HELLO_BYTES)).await {
            Ok(Ok(Some(l))) => match serde_json::from_slice(&l) {
                Ok(h) => h,
                Err(_) => return,
            },
            // Timeout, oversized hello, EOF or I/O error: close without a word.
            _ => return,
        };
    if !token_eq(&hello.auth, &st.token) {
        let _ = wr.write_all(b"{\"error\":\"unauthorized\"}\n").await;
        return;
    }
    st.clients.fetch_add(1, Ordering::SeqCst);

    let (outbox, mut rx) = Outbox::new(QUEUE_MESSAGES);
    let queued = outbox.counter();
    let mut writer = tokio::spawn(async move {
        while let Some(line) = rx.recv().await {
            let ok =
                wr.write_all(line.as_bytes()).await.is_ok() && wr.write_all(b"\n").await.is_ok();
            queued.fetch_sub(line.len(), Ordering::AcqRel);
            if !ok {
                break;
            }
        }
    });

    let bus_task = if hello.subscribe {
        let mut sub = st.core.bus.subscribe();
        let ob = outbox.clone();
        Some(tokio::spawn(async move {
            let resync = || json!({"event": "resync", "data": null}).to_string();
            // Snapshots are idempotent: pushes skipped for a slow client are
            // replaced by one `resync` as soon as there is room again.
            let mut need_resync = false;
            loop {
                match sub.recv().await {
                    Ok(msg) => {
                        if !ob.has_room_for(PUSH_BUDGET) {
                            need_resync = true;
                            continue;
                        }
                        if need_resync {
                            if !ob.push(resync()).await {
                                break;
                            }
                            need_resync = false;
                        }
                        if let Some(v) = bus_push(&msg) {
                            if !ob.push(v.to_string()).await {
                                break;
                            }
                        }
                    }
                    Err(broadcast::error::RecvError::Lagged(_)) => {
                        need_resync = true;
                        if ob.has_room_for(PUSH_BUDGET) {
                            if !ob.push(resync()).await {
                                break;
                            }
                            need_resync = false;
                        }
                    }
                    Err(broadcast::error::RecvError::Closed) => break,
                }
            }
        }))
    } else {
        None
    };

    let attaches: Arc<Mutex<HashMap<String, (String, u64)>>> = Arc::new(Mutex::new(HashMap::new()));
    let reply = |id: u64, r: Result<Value, String>| {
        match r {
            Ok(v) => json!({"id": id, "result": v}),
            Err(e) => json!({"id": id, "error": e}),
        }
        .to_string()
    };
    let inflight = Arc::new(Semaphore::new(MAX_INFLIGHT));

    loop {
        let line = match read_frame(&mut rd, MAX_FRAME_BYTES).await {
            Ok(Some(l)) => l,
            Ok(None) | Err(FrameError::Io(_)) => break,
            Err(FrameError::TooLong) => {
                // The stream cannot be resynchronised reliably: report and close.
                let _ = outbox
                    .push(
                        json!({"error": "frame too large", "max_bytes": MAX_FRAME_BYTES})
                            .to_string(),
                    )
                    .await;
                break;
            }
        };
        let Ok(req) = serde_json::from_slice::<Request>(&line) else {
            if !outbox
                .push(json!({"error": "invalid request"}).to_string())
                .await
            {
                break;
            }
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
                    let ob = outbox.clone();
                    let k2 = key.clone();
                    // The first sink call is the scrollback replay; the viewer
                    // resets its screen for it and ignores the terminal's
                    // answers to queries contained in old output.
                    let first = std::sync::atomic::AtomicBool::new(true);
                    let attach_id = st
                        .core
                        .sessions
                        .attach_output(
                            &id,
                            Box::new(move |chunk| {
                                let replay = first.swap(false, Ordering::Relaxed);
                                let line = json!({"event": "output", "data": {"key": k2, "chunk": chunk, "replay": replay}})
                                    .to_string();
                                if ob.has_room_for(OUTPUT_BUDGET) && ob.try_push(line) {
                                    return true;
                                }
                                // Slow consumer: drop this sink (uses a reserved slot).
                                let _ = ob.try_push(
                                    json!({"event": "output-overflow", "data": {"key": k2}})
                                        .to_string(),
                                );
                                false
                            }),
                        )
                        .map_err(|e| e.to_string())?;
                    attaches.lock().unwrap().insert(key, (id, attach_id));
                    Ok::<Value, String>(json!({"attach_id": attach_id}))
                })();
                if !outbox.push(reply(req.id, r)).await {
                    break;
                }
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
                if !outbox.push(reply(req.id, Ok(Value::Null))).await {
                    break;
                }
            }
            "shutdown" => {
                let stop_sessions = p
                    .get("stop_sessions")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                if !stop_sessions && st.core.sessions.running_count() > 0 {
                    let r = Err("실행 중인 세션이 있습니다 (stop_sessions=true 필요)".into());
                    if !outbox.push(reply(req.id, r)).await {
                        break;
                    }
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
                let _ = outbox
                    .push(reply(req.id, Ok(json!({"stopping": true}))))
                    .await;
                let _ = st.shutdown.send(true);
            }
            _ => {
                // Backpressure: with MAX_INFLIGHT requests running, stop reading.
                let Ok(permit) = inflight.clone().acquire_owned().await else {
                    break;
                };
                let st2 = st.clone();
                let ob = outbox.clone();
                tokio::spawn(async move {
                    let method = req.method.clone();
                    let r = tokio::task::spawn_blocking(move || {
                        dispatch(&st2.core, &st2.env, &method, &p)
                    })
                    .await
                    .unwrap_or_else(|e| Err(format!("internal error: {e}")));
                    let _ = ob.push(reply(req.id, r)).await;
                    drop(permit);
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
    drop(outbox);
    // Flush what is queued, but a peer that stopped reading cannot keep the
    // connection (and the supervisor's client count) alive forever.
    if tokio::time::timeout(Duration::from_secs(5), &mut writer)
        .await
        .is_err()
    {
        writer.abort();
    }
    st.clients.fetch_sub(1, Ordering::SeqCst);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn outbox_counts_every_message_exactly() {
        let (ob, mut rx) = Outbox::new(8);
        let counter = ob.counter();
        // Mixed stream: response, bus push, output chunk.
        let lines = [
            "{\"id\":1,\"result\":null}".to_string(),
            "{\"event\":\"session-updated\"}".to_string(),
            "x".repeat(1000),
        ];
        assert!(ob.push(lines[0].clone()).await);
        assert!(ob.try_push(lines[1].clone()));
        assert!(ob.try_push(lines[2].clone()));
        assert_eq!(ob.queued(), lines.iter().map(String::len).sum::<usize>());
        // The writer subtracts exactly what it takes.
        while let Ok(line) = rx.try_recv() {
            counter.fetch_sub(line.len(), Ordering::AcqRel);
        }
        assert_eq!(ob.queued(), 0);
        // A full queue: the failed push leaves the count unchanged.
        for _ in 0..8 {
            assert!(ob.try_push("y".into()));
        }
        assert!(!ob.try_push("z".repeat(500)));
        assert_eq!(ob.queued(), 8);
        // Closed queue: nothing counted.
        drop(rx);
        assert!(!ob.push("w".repeat(10)).await);
        assert_eq!(ob.queued(), 8);
    }

    #[tokio::test]
    async fn frames_are_bounded() {
        let data: &[u8] = b"short\r\nsecond\n0123456789abcdef\nlast";
        let mut r = BufReader::with_capacity(4, data);
        assert_eq!(read_frame(&mut r, 10).await, Ok(Some(b"short".to_vec())));
        assert_eq!(read_frame(&mut r, 10).await, Ok(Some(b"second".to_vec())));
        assert_eq!(read_frame(&mut r, 10).await, Err(FrameError::TooLong));
        let mut r = BufReader::new(&b"last"[..]);
        assert_eq!(read_frame(&mut r, 10).await, Ok(Some(b"last".to_vec())));
        assert_eq!(read_frame(&mut r, 10).await, Ok(None));
        // No newline at all: stops at the limit instead of buffering everything.
        let big = vec![b'a'; 1 << 20];
        let mut r = BufReader::new(&big[..]);
        assert_eq!(read_frame(&mut r, 1024).await, Err(FrameError::TooLong));
    }
}
