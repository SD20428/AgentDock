//! HTTPS listener and router of the remote API (`/v1/...`, JSON).
//!
//! Limits: 64 concurrent connections, 10 s TLS handshake, 15 s to read the
//! request head, 64 KiB request bodies, per-device read / write rates and a
//! per-address pairing rate (see `Remote`). Handlers that touch the database
//! run on the blocking pool; the long poll waits on the feed asynchronously.

use std::collections::HashMap;
use std::convert::Infallible;
use std::sync::Arc;
use std::time::Duration;

use http_body_util::{BodyExt, Full, Limited};
use hyper::body::{Bytes, Incoming};
use hyper::{Method, Request, Response};
use hyper_util::rt::{TokioIo, TokioTimer};
use serde_json::{json, Value};
use tokio::sync::{watch, Semaphore};

use super::{err, ok, Caller, Remote, Resp};

const MAX_BODY: usize = 64 * 1024;
const MAX_CONNECTIONS: usize = 64;
const LONG_POLL_MAX: u64 = 25;

pub async fn serve(
    listener: tokio::net::TcpListener,
    tls: Arc<rustls::ServerConfig>,
    remote: Arc<Remote>,
    mut stop: watch::Receiver<bool>,
) {
    let acceptor = tokio_rustls::TlsAcceptor::from(tls);
    let slots = Arc::new(Semaphore::new(MAX_CONNECTIONS));
    loop {
        let (tcp, peer) = tokio::select! {
            r = listener.accept() => match r {
                Ok(x) => x,
                Err(_) => {
                    tokio::time::sleep(Duration::from_millis(100)).await;
                    continue;
                }
            },
            _ = stop.changed() => break,
        };
        let Ok(permit) = slots.clone().try_acquire_owned() else {
            drop(tcp); // over the connection limit
            continue;
        };
        let acceptor = acceptor.clone();
        let remote = remote.clone();
        let mut stop_c = stop.clone();
        tokio::spawn(async move {
            let _permit = permit;
            let _ = tcp.set_nodelay(true);
            let tls =
                match tokio::time::timeout(Duration::from_secs(10), acceptor.accept(tcp)).await {
                    Ok(Ok(s)) => s,
                    _ => return,
                };
            let ip = peer.ip().to_string();
            let svc = hyper::service::service_fn(move |req: Request<Incoming>| {
                let remote = remote.clone();
                let ip = ip.clone();
                async move { Ok::<_, Infallible>(handle(remote, req, ip).await) }
            });
            let mut b = hyper::server::conn::http1::Builder::new();
            b.timer(TokioTimer::new())
                .header_read_timeout(Duration::from_secs(15))
                .keep_alive(true);
            let conn = b.serve_connection(TokioIo::new(tls), svc);
            tokio::pin!(conn);
            tokio::select! {
                _ = conn.as_mut() => {}
                _ = stop_c.changed() => {
                    // Remote turned off: drop the connection now.
                }
            }
        });
    }
}

fn respond(r: Resp) -> Response<Full<Bytes>> {
    let body = serde_json::to_vec(&r.body).unwrap_or_default();
    Response::builder()
        .status(r.status)
        .header("content-type", "application/json; charset=utf-8")
        .header("cache-control", "no-store")
        .header("x-content-type-options", "nosniff")
        .header("agentdock-api", super::model::API_VERSION.to_string())
        .body(Full::new(Bytes::from(body)))
        .unwrap_or_else(|_| Response::new(Full::new(Bytes::from_static(b"{}"))))
}

fn query(q: Option<&str>) -> HashMap<String, String> {
    q.unwrap_or("")
        .split('&')
        .filter_map(|kv| {
            let (k, v) = kv.split_once('=').unwrap_or((kv, ""));
            (!k.is_empty()).then(|| (k.to_string(), pct_decode(v)))
        })
        .collect()
}

fn pct_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'+' => out.push(b' '),
            b'%' if i + 2 < b.len() => {
                match u8::from_str_radix(std::str::from_utf8(&b[i + 1..i + 3]).unwrap_or("zz"), 16)
                {
                    Ok(x) => {
                        out.push(x);
                        i += 2;
                    }
                    Err(_) => out.push(b'%'),
                }
            }
            c => out.push(c),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Path segment ids: no separators or odd characters.
fn id_ok(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 100
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

async fn blocking<F: FnOnce() -> Resp + Send + 'static>(f: F) -> Resp {
    tokio::task::spawn_blocking(f)
        .await
        .unwrap_or_else(|_| err(500, "internal", "처리 중 오류"))
}

async fn handle(remote: Arc<Remote>, req: Request<Incoming>, ip: String) -> Response<Full<Bytes>> {
    let method = req.method().clone();
    let path = req.uri().path().to_string();
    let q = query(req.uri().query());
    let auth = req
        .headers()
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    let is_json = req
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.starts_with("application/json"));
    let bytes = match Limited::new(req.into_body(), MAX_BODY).collect().await {
        Ok(c) => c.to_bytes(),
        Err(_) => {
            return respond(err(
                413,
                "payload_too_large",
                "요청 본문은 64 KiB까지입니다",
            ))
        }
    };
    let body: Value = if method == Method::POST {
        if !is_json {
            return respond(err(
                415,
                "bad_request",
                "Content-Type: application/json이 필요합니다",
            ));
        }
        match serde_json::from_slice(&bytes) {
            Ok(v @ Value::Object(_)) => v,
            _ => return respond(err(400, "bad_request", "JSON 객체 본문이 필요합니다")),
        }
    } else {
        Value::Null
    };
    let segs: Vec<String> = path
        .trim_matches('/')
        .split('/')
        .map(str::to_string)
        .collect();
    let seg: Vec<&str> = segs.iter().map(String::as_str).collect();

    // Unauthenticated.
    match (&method, seg.as_slice()) {
        (&Method::GET, ["v1", "hello"]) => {
            return respond(ok(json!({
                "app": "agentdock",
                "api_versions": [super::model::API_VERSION],
                "pairing": "POST /v1/pair {code, device_name, platform}",
            })))
        }
        (&Method::POST, ["v1", "pair"]) => {
            let r = remote.clone();
            return respond(blocking(move || r.pair(&body, &ip)).await);
        }
        _ => {}
    }
    if seg.first() != Some(&"v1") {
        return respond(err(404, "not_found", "알 수 없는 경로입니다"));
    }
    for s in seg.iter().skip(2).step_by(2) {
        if !id_ok(s) {
            return respond(err(404, "not_found", "알 수 없는 경로입니다"));
        }
    }

    // Authenticated.
    let r = remote.clone();
    let ip2 = ip.clone();
    let write = method == Method::POST;
    let caller: Result<Caller, Resp> = tokio::task::spawn_blocking(move || {
        let c = r.authenticate(auth.as_deref(), &ip2)?;
        r.rate(&c, write)?;
        Ok(c)
    })
    .await
    .unwrap_or_else(|_| Err(err(500, "internal", "처리 중 오류")));
    let c = match caller {
        Ok(c) => c,
        Err(e) => return respond(e),
    };

    // Long poll: wait for feed items (or the timeout) without a thread.
    if method == Method::GET && seg.as_slice() == ["v1", "events"] {
        let wait = q
            .get("wait")
            .and_then(|w| w.parse::<u64>().ok())
            .unwrap_or(LONG_POLL_MAX)
            .min(LONG_POLL_MAX);
        let cursor = q.get("cursor").cloned();
        let deadline = tokio::time::Instant::now() + Duration::from_secs(wait);
        loop {
            let notified = remote.feed.notify.notified();
            if let Some(resp) = remote.feed_since(&c, cursor.as_deref()) {
                return respond(resp);
            }
            if tokio::time::timeout_at(deadline, notified).await.is_err() {
                // Revoked while waiting → no more data for this device.
                let (r, id) = (remote.clone(), c.device.id.clone());
                let alive = tokio::task::spawn_blocking(move || r.device_alive(&id))
                    .await
                    .unwrap_or(false);
                if !alive {
                    return respond(err(
                        401,
                        "device_revoked",
                        "이 기기의 연결 권한이 취소되었습니다",
                    ));
                }
                return respond(ok(json!({
                    "cursor": cursor.unwrap_or_default(),
                    "resync": false,
                    "items": [],
                })));
            }
        }
    }

    let r = remote.clone();
    let m = method.clone();
    let resp = blocking(move || {
        let s = segs.iter().map(String::as_str).collect::<Vec<_>>();
        match (&m, s.as_slice()) {
            (&Method::GET, ["v1", "status"]) => r.status(&c),
            (&Method::GET, ["v1", "projects", pid]) => {
                r.project(&c, pid, q.get("full").is_some_and(|v| v == "1"))
            }
            (&Method::GET, ["v1", "tasks", tid]) => r.task(&c, tid),
            (&Method::GET, ["v1", "runs", rid, "log"]) => r.run_log(&c, rid, &q),
            (&Method::GET, ["v1", "requests", id]) => r.request_status(&c, id),
            (&Method::POST, ["v1", "projects", pid, "messages"]) => r.send_goal(&c, pid, &body),
            (&Method::POST, ["v1", "projects", pid, "tasks"]) => r.create_task(&c, pid, &body),
            (&Method::POST, ["v1", "projects", pid, "manager", "stop"]) => {
                r.stop_manager(&c, pid, &body)
            }
            (&Method::POST, ["v1", "tasks", tid, "approve"]) => r.approve(&c, tid, &body),
            (&Method::POST, ["v1", "tasks", tid, "cancel"]) => r.cancel(&c, tid, &body),
            (&Method::POST, ["v1", "tasks", tid, "retry"]) => r.retry(&c, tid, &body),
            (&Method::POST, ["v1", "runs", rid, "answer"]) => r.answer(&c, rid, &body),
            _ => err(404, "not_found", "알 수 없는 경로입니다"),
        }
    })
    .await;
    respond(resp)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn query_and_ids() {
        let q = query(Some("cursor=ab.3&wait=5&x=%41%2B+b&bad=%zz"));
        assert_eq!(q["cursor"], "ab.3");
        assert_eq!(q["x"], "A+ b");
        assert_eq!(q["bad"], "%zz");
        assert!(id_ok("abc-123_x"));
        assert!(!id_ok("../etc"));
        assert!(!id_ok(""));
    }
}
