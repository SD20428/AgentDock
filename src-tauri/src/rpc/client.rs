//! Async RPC client (used by the GUI and integration tests).

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;
use tokio::sync::{mpsc, oneshot, Notify};

use super::{Hello, Request};

type Pending = Arc<Mutex<HashMap<u64, oneshot::Sender<Result<Value, String>>>>>;
pub type PushHandler = Arc<dyn Fn(&str, Value) + Send + Sync>;

pub struct RpcClient {
    tx: mpsc::UnboundedSender<String>,
    pending: Pending,
    next: AtomicU64,
    closed: Arc<AtomicBool>,
    closed_notify: Arc<Notify>,
}

impl RpcClient {
    pub async fn connect(
        port: u16,
        token: &str,
        client: &str,
        subscribe: bool,
        on_push: PushHandler,
    ) -> std::io::Result<Self> {
        let stream = tokio::time::timeout(
            Duration::from_secs(3),
            TcpStream::connect(("127.0.0.1", port)),
        )
        .await
        .map_err(|_| std::io::Error::new(std::io::ErrorKind::TimedOut, "connect timeout"))??;
        let _ = stream.set_nodelay(true);
        let (rd, mut wr) = stream.into_split();
        let hello = serde_json::to_string(&Hello {
            auth: token.into(),
            client: client.into(),
            subscribe,
        })
        .unwrap();
        wr.write_all(format!("{hello}\n").as_bytes()).await?;

        let (tx, mut rx) = mpsc::unbounded_channel::<String>();
        let pending: Pending = Arc::new(Mutex::new(HashMap::new()));
        let closed = Arc::new(AtomicBool::new(false));
        let closed_notify = Arc::new(Notify::new());

        tokio::spawn(async move {
            while let Some(line) = rx.recv().await {
                if wr.write_all(line.as_bytes()).await.is_err()
                    || wr.write_all(b"\n").await.is_err()
                {
                    break;
                }
            }
        });

        let p2 = pending.clone();
        let c2 = closed.clone();
        let n2 = closed_notify.clone();
        tokio::spawn(async move {
            let mut lines = BufReader::new(rd).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                let Ok(v) = serde_json::from_str::<Value>(&line) else {
                    continue;
                };
                if let Some(id) = v.get("id").and_then(Value::as_u64) {
                    let r = match v.get("error").and_then(Value::as_str) {
                        Some(e) => Err(e.to_string()),
                        None => Ok(v.get("result").cloned().unwrap_or(Value::Null)),
                    };
                    if let Some(tx) = p2.lock().unwrap().remove(&id) {
                        let _ = tx.send(r);
                    }
                } else if let Some(ev) = v.get("event").and_then(Value::as_str) {
                    on_push(ev, v.get("data").cloned().unwrap_or(Value::Null));
                } else if v.get("error").is_some() {
                    break; // unauthorized
                }
            }
            c2.store(true, Ordering::SeqCst);
            for (_, tx) in p2.lock().unwrap().drain() {
                let _ = tx.send(Err("supervisor connection closed".into()));
            }
            n2.notify_waiters();
            on_push("__closed", Value::Null);
        });

        Ok(Self {
            tx,
            pending,
            next: AtomicU64::new(1),
            closed,
            closed_notify,
        })
    }

    pub fn is_closed(&self) -> bool {
        self.closed.load(Ordering::SeqCst)
    }

    /// Resolves when the connection is closed.
    pub async fn closed(&self) {
        let notified = self.closed_notify.notified();
        if self.is_closed() {
            return;
        }
        notified.await;
    }

    pub async fn call(&self, method: &str, params: Value) -> Result<Value, String> {
        if self.is_closed() {
            return Err("supervisor connection closed".into());
        }
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let (otx, orx) = oneshot::channel();
        self.pending.lock().unwrap().insert(id, otx);
        let req = serde_json::to_string(&Request {
            id,
            method: method.into(),
            params,
        })
        .unwrap();
        if self.tx.send(req).is_err() {
            self.pending.lock().unwrap().remove(&id);
            return Err("supervisor connection closed".into());
        }
        match tokio::time::timeout(Duration::from_secs(60), orx).await {
            Ok(Ok(r)) => r,
            Ok(Err(_)) => Err("supervisor connection closed".into()),
            Err(_) => {
                self.pending.lock().unwrap().remove(&id);
                Err(format!("supervisor did not answer '{method}' in time"))
            }
        }
    }
}

pub fn no_push() -> PushHandler {
    Arc::new(|_, _| {})
}

pub fn params(v: Value) -> Value {
    if v.is_null() {
        json!({})
    } else {
        v
    }
}
