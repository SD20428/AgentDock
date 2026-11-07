//! GUI process: connection to the Session Supervisor + Tauri IPC commands.
//!
//! The GUI holds no session state. It (re)starts the supervisor when needed,
//! keeps one subscribed RPC connection, forwards pushes to the webview as
//! Tauri events and routes terminal output to per-panel Channels.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;

use serde::Serialize;
use serde_json::{json, Value};
use tauri::ipc::Channel;
use tauri::{AppHandle, Emitter, State};

use crate::rpc::client::{PushHandler, RpcClient};

#[derive(Debug, Clone, Serialize, Default)]
pub struct SupervisorStatus {
    pub connected: bool,
    pub pid: Option<u32>,
    pub port: Option<u16>,
    pub version: Option<String>,
    pub error: Option<String>,
    /// Number of successful (re)connections in this GUI run.
    pub connections: u32,
}

pub struct Gui {
    app: AppHandle,
    exe: PathBuf,
    data_dir: PathBuf,
    client: RwLock<Option<Arc<RpcClient>>>,
    channels: Mutex<HashMap<String, Channel<Value>>>,
    /// session id -> live (managed process alive or observed session open)
    live: Mutex<HashMap<String, bool>>,
    status: Mutex<SupervisorStatus>,
    quitting: AtomicBool,
    connections: AtomicU32,
}

impl Gui {
    pub fn new(app: AppHandle, data_dir: PathBuf) -> Arc<Self> {
        Arc::new(Self {
            app,
            exe: std::env::current_exe().unwrap_or_else(|_| PathBuf::from("agentdock")),
            data_dir,
            client: RwLock::new(None),
            channels: Mutex::new(HashMap::new()),
            live: Mutex::new(HashMap::new()),
            status: Mutex::new(SupervisorStatus::default()),
            quitting: AtomicBool::new(false),
            connections: AtomicU32::new(0),
        })
    }

    pub fn live_count(&self) -> usize {
        self.live.lock().unwrap().values().filter(|v| **v).count()
    }

    fn set_status(&self, f: impl FnOnce(&mut SupervisorStatus)) {
        let s = {
            let mut st = self.status.lock().unwrap();
            f(&mut st);
            st.clone()
        };
        let _ = self.app.emit("supervisor-status", s);
    }

    fn push_handler(self: &Arc<Self>) -> PushHandler {
        let gui = Arc::downgrade(self);
        Arc::new(move |event: &str, data: Value| {
            let Some(gui) = gui.upgrade() else { return };
            match event {
                "output" => {
                    let key = data.get("key").and_then(Value::as_str).unwrap_or_default();
                    let msg = json!({
                        "data": data.get("chunk").and_then(Value::as_str).unwrap_or_default(),
                        "replay": data.get("replay").and_then(Value::as_bool).unwrap_or(false),
                    });
                    let ch = gui.channels.lock().unwrap().get(key).cloned();
                    if let Some(ch) = ch {
                        if ch.send(msg).is_err() {
                            gui.channels.lock().unwrap().remove(key);
                        }
                    }
                }
                "session-updated" => {
                    if let (Some(id), Some(live)) = (
                        data.get("id").and_then(Value::as_str),
                        data.get("live").and_then(Value::as_bool),
                    ) {
                        gui.live.lock().unwrap().insert(id.to_string(), live);
                    }
                    let _ = gui.app.emit(event, data);
                }
                "notification" => {
                    if data.get("toast").and_then(Value::as_bool) == Some(true) {
                        use tauri_plugin_notification::NotificationExt;
                        let title = data
                            .get("title")
                            .and_then(Value::as_str)
                            .unwrap_or("AgentDock");
                        let body = data.get("body").and_then(Value::as_str).unwrap_or("");
                        let _ = gui
                            .app
                            .notification()
                            .builder()
                            .title(title)
                            .body(body)
                            .show();
                    }
                    let _ = gui.app.emit(event, data);
                }
                "__closed" => {}
                _ => {
                    let _ = gui.app.emit(event, data);
                }
            }
        })
    }

    /// Keep a connection to the supervisor; restart it if it disappears.
    pub fn start(self: &Arc<Self>) {
        let gui = self.clone();
        tauri::async_runtime::spawn(async move {
            loop {
                if gui.quitting.load(Ordering::SeqCst) {
                    break;
                }
                let (exe, dir) = (gui.exe.clone(), gui.data_dir.clone());
                let info = tauri::async_runtime::spawn_blocking(move || {
                    crate::supervisor::ensure_running(&exe, &dir, Duration::from_secs(20))
                })
                .await
                .map_err(|e| e.to_string())
                .and_then(|r| r);
                let info = match info {
                    Ok(i) => i,
                    Err(e) => {
                        gui.set_status(|s| {
                            s.connected = false;
                            s.error = Some(e);
                        });
                        tokio::time::sleep(Duration::from_secs(2)).await;
                        continue;
                    }
                };
                match RpcClient::connect(info.port, &info.token, "gui", true, gui.push_handler())
                    .await
                {
                    Ok(client) => {
                        let client = Arc::new(client);
                        *gui.client.write().unwrap() = Some(client.clone());
                        // Rebuild the live-session cache from the authoritative list.
                        if let Ok(list) = client.call("list_sessions", json!({})).await {
                            let mut live = gui.live.lock().unwrap();
                            live.clear();
                            for s in list.as_array().into_iter().flatten() {
                                if let (Some(id), Some(l)) = (
                                    s.get("id").and_then(Value::as_str),
                                    s.get("live").and_then(Value::as_bool),
                                ) {
                                    live.insert(id.into(), l);
                                }
                            }
                        }
                        let n = gui.connections.fetch_add(1, Ordering::SeqCst) + 1;
                        gui.set_status(|s| {
                            s.connected = true;
                            s.pid = Some(info.pid);
                            s.port = Some(info.port);
                            s.version = Some(info.version.clone());
                            s.error = None;
                            s.connections = n;
                        });
                        client.closed().await;
                        *gui.client.write().unwrap() = None;
                        // Output channels are re-attached by the webview after reconnect.
                        gui.channels.lock().unwrap().clear();
                        gui.set_status(|s| {
                            s.connected = false;
                            s.error = Some("supervisor connection lost; reconnecting".into());
                        });
                    }
                    Err(e) => gui.set_status(|s| {
                        s.connected = false;
                        s.error = Some(format!("connect failed: {e}"));
                    }),
                }
                tokio::time::sleep(Duration::from_millis(500)).await;
            }
        });
    }

    fn client(&self) -> Result<Arc<RpcClient>, String> {
        self.client
            .read()
            .unwrap()
            .clone()
            .ok_or_else(|| "Supervisor에 연결되지 않았습니다 (재연결 중)".to_string())
    }

    pub async fn call(&self, method: &str, params: Value) -> Result<Value, String> {
        self.client()?.call(method, params).await
    }

    pub fn begin_quit(&self) {
        self.quitting.store(true, Ordering::SeqCst);
    }
}

type G<'a> = State<'a, Arc<Gui>>;

/// Stop every session and the supervisor.
pub async fn shutdown_all(gui: &Gui) -> Result<(), String> {
    let client = gui.client.read().unwrap().clone();
    if let Some(c) = client {
        c.call("shutdown", json!({"stop_sessions": true})).await?;
    }
    Ok(())
}

/// Generic RPC passthrough for all stateless supervisor methods.
#[tauri::command]
pub async fn rpc(gui: G<'_>, method: String, params: Option<Value>) -> Result<Value, String> {
    if matches!(
        method.as_str(),
        "attach_output" | "detach_output" | "shutdown"
    ) {
        return Err(format!("'{method}' is not allowed through rpc"));
    }
    gui.call(&method, params.unwrap_or(json!({}))).await
}

/// Stream a session's output into a Channel as `{data, replay}` messages; the
/// first one (`replay: true`) is the scrollback. Returns the key to detach with.
#[tauri::command]
pub async fn attach_output(
    gui: G<'_>,
    id: String,
    channel: Channel<Value>,
) -> Result<String, String> {
    let key = uuid::Uuid::new_v4().to_string();
    gui.channels.lock().unwrap().insert(key.clone(), channel);
    match gui
        .call("attach_output", json!({"id": id, "key": key}))
        .await
    {
        Ok(_) => Ok(key),
        Err(e) => {
            gui.channels.lock().unwrap().remove(&key);
            Err(e)
        }
    }
}

#[tauri::command]
pub async fn detach_output(gui: G<'_>, key: String) -> Result<(), String> {
    gui.channels.lock().unwrap().remove(&key);
    let _ = gui.call("detach_output", json!({"key": key})).await;
    Ok(())
}

#[tauri::command]
pub fn supervisor_status(gui: G) -> SupervisorStatus {
    gui.status.lock().unwrap().clone()
}

/// mode = "gui": close only the GUI, sessions keep running in the supervisor.
/// mode = "all": stop all sessions and the supervisor, then exit.
#[tauri::command]
pub async fn quit_app(gui: G<'_>, mode: String) -> Result<(), String> {
    if mode == "all" {
        shutdown_all(&gui).await?;
    } else if mode != "gui" {
        return Err(format!("unknown mode '{mode}'"));
    }
    gui.begin_quit();
    gui.app.exit(0);
    Ok(())
}
