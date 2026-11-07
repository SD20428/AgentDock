//! R-06: resource limits of the supervisor RPC server (headless, in-process
//! server on 127.0.0.1): unauthenticated connections, oversized frames,
//! request floods and a client that stops reading terminal output.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use agentdock_lib::core::AppCore;
use agentdock_lib::rpc::server::{serve, ServerState, AUTH_TIMEOUT, MAX_FRAME_BYTES};
use agentdock_lib::rpc::DispatchEnv;
use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;

const TOKEN: &str = "test-token-0123456789abcdef0123456789abcdef";

struct Server {
    port: u16,
    state: Arc<ServerState>,
}

async fn server() -> Server {
    let base = std::env::temp_dir().join(format!("agentdock-rpc-{}", uuid::Uuid::new_v4()));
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
    tokio::spawn(serve(listener, state.clone()));
    Server { port, state }
}

async fn connect(port: u16, subscribe: bool) -> TcpStream {
    let mut s = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    let hello = json!({"auth": TOKEN, "client": "test", "subscribe": subscribe});
    s.write_all(format!("{hello}\n").as_bytes()).await.unwrap();
    s
}

/// One request on a fresh connection; fails the test if it takes longer than `limit`.
async fn ping_within(port: u16, limit: Duration) -> Value {
    let t0 = Instant::now();
    let s = connect(port, false).await;
    let (rd, mut wr) = s.into_split();
    wr.write_all(b"{\"id\":1,\"method\":\"ping\",\"params\":{}}\n")
        .await
        .unwrap();
    let mut lines = BufReader::new(rd).lines();
    let line = tokio::time::timeout(limit, lines.next_line())
        .await
        .expect("ping answered in time")
        .unwrap()
        .unwrap();
    assert!(t0.elapsed() <= limit);
    serde_json::from_str(&line).unwrap()
}

/// True when the peer closed the connection within `limit` (EOF or reset).
async fn closed_within(s: &mut TcpStream, limit: Duration) -> bool {
    let mut buf = vec![0u8; 64 * 1024];
    let t0 = Instant::now();
    while t0.elapsed() < limit {
        match tokio::time::timeout(limit, s.read(&mut buf)).await {
            Ok(Ok(0)) | Ok(Err(_)) => return true,
            Ok(Ok(_)) => continue,
            Err(_) => return false,
        }
    }
    false
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn unauthenticated_connection_times_out() {
    let srv = server().await;
    let mut idle = TcpStream::connect(("127.0.0.1", srv.port)).await.unwrap();
    let t0 = Instant::now();
    assert!(closed_within(&mut idle, AUTH_TIMEOUT + Duration::from_secs(3)).await);
    assert!(t0.elapsed() >= AUTH_TIMEOUT - Duration::from_millis(500));
    assert_eq!(
        srv.state.clients.load(std::sync::atomic::Ordering::SeqCst),
        0
    );
    // A partial hello without newline does not extend the deadline either.
    let mut partial = TcpStream::connect(("127.0.0.1", srv.port)).await.unwrap();
    partial.write_all(b"{\"auth\":\"").await.unwrap();
    assert!(closed_within(&mut partial, AUTH_TIMEOUT + Duration::from_secs(3)).await);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn oversized_frames_close_the_connection() {
    let srv = server().await;
    // Before authentication: a huge hello without newline.
    let mut pre = TcpStream::connect(("127.0.0.1", srv.port)).await.unwrap();
    let chunk = vec![b'a'; 256 * 1024];
    let _ = pre.write_all(&chunk).await;
    assert!(closed_within(&mut pre, Duration::from_secs(3)).await);

    // After authentication: a request frame larger than the limit, no newline.
    let mut s = connect(srv.port, false).await;
    let big = vec![b'b'; MAX_FRAME_BYTES + 1024];
    let (mut rd, mut wr) = s.split();
    let write = async {
        let _ = wr.write_all(&big).await;
    };
    let read = async {
        let mut out = Vec::new();
        let _ = tokio::time::timeout(Duration::from_secs(10), rd.read_to_end(&mut out)).await;
        out
    };
    let (_, out) = tokio::join!(write, read);
    let text = String::from_utf8_lossy(&out);
    assert!(text.contains("frame too large"), "{text}");

    // The server keeps serving others.
    let pong = ping_within(srv.port, Duration::from_secs(2)).await;
    assert!(pong["result"]["pid"].is_number());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn request_flood_keeps_other_clients_responsive() {
    let srv = server().await;
    const N: usize = 3000;
    let s = connect(srv.port, false).await;
    let (rd, mut wr) = s.into_split();
    // Flood without reading any response; the server stops reading this
    // connection once MAX_INFLIGHT requests and the queue are busy.
    let flood = tokio::spawn(async move {
        let mut batch = String::new();
        for id in 0..N {
            batch.push_str(&format!(
                "{{\"id\":{id},\"method\":\"ping\",\"params\":{{}}}}\n"
            ));
        }
        wr.write_all(batch.as_bytes()).await.unwrap();
        wr
    });
    tokio::time::sleep(Duration::from_millis(500)).await;
    for _ in 0..3 {
        let pong = ping_within(srv.port, Duration::from_secs(2)).await;
        assert!(pong["result"]["pid"].is_number());
    }
    // Every flooded request is answered once the client reads.
    let mut lines = BufReader::new(rd).lines();
    let mut ids = std::collections::HashSet::new();
    let t0 = Instant::now();
    while ids.len() < N {
        let line = tokio::time::timeout(Duration::from_secs(20), lines.next_line())
            .await
            .expect("responses keep coming")
            .unwrap()
            .unwrap();
        let v: Value = serde_json::from_str(&line).unwrap();
        ids.insert(v["id"].as_u64().unwrap());
        assert!(t0.elapsed() < Duration::from_secs(60));
    }
    drop(flood.await.unwrap());
}

/// A subscribed client attaches to a session with a lot of output and stops
/// reading: its output sink is dropped once the queue budget is reached (bounded
/// memory), others stay responsive, and the client later sees `output-overflow`.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn non_reading_client_is_bounded() {
    let srv = server().await;
    let core = srv.state.core.clone();
    let snap = core
        .sessions
        .create_session(
            serde_json::from_value(json!({
                "shell": {"type": "posix"},
                "io_mode": "pipe",
                "command": "head -c 400000000 /dev/zero | tr '\\0' 'x'; sleep 30"
            }))
            .unwrap(),
        )
        .unwrap();
    let id = snap.id.clone();

    let s = connect(srv.port, true).await;
    let (rd, mut wr) = s.into_split();
    wr.write_all(
        format!(
            "{}\n",
            json!({"id": 1, "method": "attach_output", "params": {"id": id, "key": "k1"}})
        )
        .as_bytes(),
    )
    .await
    .unwrap();
    // Never read: wait until the server drops the sink.
    let t0 = Instant::now();
    loop {
        tokio::time::sleep(Duration::from_millis(200)).await;
        if t0.elapsed() > Duration::from_secs(5) && core.sessions.attached_sinks(&id) == 0 {
            break;
        }
        assert!(
            t0.elapsed() < Duration::from_secs(120),
            "sink of a non-reading client was never dropped"
        );
    }
    let pong = ping_within(srv.port, Duration::from_secs(2)).await;
    assert!(pong["result"]["pid"].is_number());

    // Reading again: the client learns about the overflow (and can re-attach).
    let mut lines = BufReader::new(rd).lines();
    let t1 = Instant::now();
    let mut overflow = false;
    while !overflow && t1.elapsed() < Duration::from_secs(60) {
        let Ok(Ok(Some(line))) =
            tokio::time::timeout(Duration::from_secs(10), lines.next_line()).await
        else {
            break;
        };
        if line.contains("\"output-overflow\"") {
            overflow = true;
        }
    }
    assert!(overflow, "output-overflow notice delivered");
    let _ = core.sessions.stop(&id);
}
