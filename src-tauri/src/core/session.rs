//! SessionManager: lifecycle of managed terminal sessions.
//!
//! Each managed session owns two OS threads (PTY reader + process waiter) that
//! are completely independent of the UI: output keeps being collected and
//! exits keep being detected even if the webview is hidden, busy or closed.
//! The UI only *attaches* output sinks while a terminal panel is visible.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex, RwLock, Weak};
use std::thread;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::json;
use thiserror::Error;

use crate::adapters::shell::{build_spawn, ShellKind};
use crate::core::event::{now_rfc3339, sources, types, AgentDockEvent, Confidence};
use crate::core::event_bus::{BusMessage, EventBus};
use crate::core::process::{Killer, ProcessManager, PtyMaster};
use crate::core::state::{ApplyOutcome, SessionState, StateEngine, Transition};
use crate::security::{mask_secrets, strip_ansi};
use crate::storage::StorageManager;

/// Default in-memory scrollback kept per session (bytes).
pub const DEFAULT_OUTPUT_BUFFER: usize = 512 * 1024;
/// Size of the masked output tail persisted when the user enables it.
pub const OUTPUT_TAIL_BYTES: usize = 16 * 1024;

const DSR_QUERY: &[u8] = b"\x1b[6n";

#[derive(Debug, Error)]
pub enum SessionError {
    #[error("{0}")]
    InvalidRequest(String),
    #[error("session not found: {0}")]
    NotFound(String),
    #[error("session is not running")]
    NotRunning,
    #[error("io: {0}")]
    Io(String),
}

#[derive(Debug, Clone, Deserialize)]
pub struct SessionSpec {
    pub name: Option<String>,
    pub shell: ShellKind,
    pub command: Option<String>,
    pub cwd: Option<String>,
    pub project_id: Option<String>,
    pub cols: Option<u16>,
    pub rows: Option<u16>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SessionSnapshot {
    pub id: String,
    pub name: String,
    /// "managed" (AgentDock owns the process) or "observed".
    pub kind: String,
    pub shell: ShellKind,
    pub shell_label: String,
    /// Masked command line (never the raw one).
    pub command: Option<String>,
    pub cwd: Option<String>,
    pub project_id: Option<String>,
    pub host_id: String,
    pub state: SessionState,
    pub confidence: Confidence,
    pub state_reason: String,
    pub pid: Option<u32>,
    pub created_at: String,
    pub started_at: Option<String>,
    pub ended_at: Option<String>,
    pub exit_code: Option<i64>,
    /// Last non-empty output line (ANSI stripped, masked, truncated).
    pub last_activity: Option<String>,
    pub last_output_at: Option<String>,
    /// Real progress in [0,1] only when an explicit source reports it.
    pub progress: Option<f64>,
    pub error: Option<String>,
    pub output_bytes: u64,
    /// True while this AgentDock instance manages the process.
    pub live: bool,
}

pub type OutputSink = Box<dyn Fn(String) -> bool + Send + Sync>;

struct OutputBuffer {
    data: String,
    max: usize,
    carry: Vec<u8>,
    sinks: HashMap<u64, OutputSink>,
    line_acc: String,
}

impl OutputBuffer {
    fn push(&mut self, text: &str) {
        self.data.push_str(text);
        if self.data.len() > self.max {
            let mut cut = self.data.len() - self.max;
            while !self.data.is_char_boundary(cut) {
                cut += 1;
            }
            self.data.drain(..cut);
        }
        self.sinks.retain(|_, sink| sink(text.to_string()));
    }

    /// Decode bytes incrementally, keeping incomplete UTF-8 sequences for the next chunk.
    fn decode(&mut self, bytes: &[u8]) -> String {
        self.carry.extend_from_slice(bytes);
        match std::str::from_utf8(&self.carry) {
            Ok(s) => {
                let s = s.to_string();
                self.carry.clear();
                s
            }
            Err(e) => {
                let valid = e.valid_up_to();
                let keep_tail = e.error_len().is_none() && self.carry.len() - valid < 4;
                let split = if keep_tail { valid } else { self.carry.len() };
                let out = String::from_utf8_lossy(&self.carry[..split]).into_owned();
                self.carry.drain(..split);
                out
            }
        }
    }

    /// Update the "recent activity" line from a chunk of output.
    fn last_line(&mut self, text: &str) -> Option<String> {
        self.line_acc.push_str(&strip_ansi(text));
        if self.line_acc.len() > 4096 {
            let mut cut = self.line_acc.len() - 2048;
            while !self.line_acc.is_char_boundary(cut) {
                cut += 1;
            }
            self.line_acc.drain(..cut);
        }
        let line = self
            .line_acc
            .lines()
            .rev()
            .map(str::trim)
            .find(|l| !l.is_empty())?
            .to_string();
        let masked = mask_secrets(&line);
        Some(masked.chars().take(160).collect())
    }
}

struct LiveSession {
    meta: Mutex<SessionSnapshot>,
    output: Mutex<OutputBuffer>,
    writer: Mutex<Option<Box<dyn Write + Send>>>,
    master: Mutex<Option<Arc<PtyMaster>>>,
    killer: Mutex<Option<Box<dyn Killer>>>,
    dirty: AtomicBool,
    idle: AtomicBool,
    last_output: Mutex<Instant>,
    total_bytes: AtomicU64,
}

#[derive(Debug, Clone)]
pub struct CoreSettings {
    pub idle_after: Duration,
    pub output_buffer_bytes: usize,
    pub persist_output_tail: bool,
}

impl Default for CoreSettings {
    fn default() -> Self {
        Self {
            idle_after: Duration::from_secs(10),
            output_buffer_bytes: DEFAULT_OUTPUT_BUFFER,
            persist_output_tail: false,
        }
    }
}

struct Inner {
    host_id: String,
    bus: EventBus,
    storage: Arc<StorageManager>,
    engine: Mutex<StateEngine>,
    procs: ProcessManager,
    sessions: RwLock<HashMap<String, Arc<LiveSession>>>,
    settings: RwLock<CoreSettings>,
    next_sink: AtomicU64,
}

#[derive(Clone)]
pub struct SessionManager {
    inner: Arc<Inner>,
}

impl SessionManager {
    pub fn new(
        host_id: &str,
        bus: EventBus,
        storage: Arc<StorageManager>,
        procs: ProcessManager,
        settings: CoreSettings,
    ) -> Self {
        let inner = Arc::new(Inner {
            host_id: host_id.to_string(),
            bus,
            storage,
            engine: Mutex::new(StateEngine::new()),
            procs,
            sessions: RwLock::new(HashMap::new()),
            settings: RwLock::new(settings),
            next_sink: AtomicU64::new(1),
        });
        Self::spawn_ticker(Arc::downgrade(&inner));
        Self { inner }
    }

    pub fn host_id(&self) -> &str {
        &self.inner.host_id
    }

    pub fn settings(&self) -> CoreSettings {
        self.inner.settings.read().unwrap().clone()
    }

    pub fn update_settings(&self, f: impl FnOnce(&mut CoreSettings)) {
        f(&mut self.inner.settings.write().unwrap());
    }

    /// Periodic work: flush throttled snapshot updates and infer idle state.
    fn spawn_ticker(weak: Weak<Inner>) {
        thread::Builder::new()
            .name("agentdock-session-ticker".into())
            .spawn(move || loop {
                thread::sleep(Duration::from_millis(500));
                let Some(inner) = weak.upgrade() else { break };
                let mgr = SessionManager { inner };
                mgr.tick();
            })
            .expect("spawn ticker thread");
    }

    fn tick(&self) {
        let idle_after = self.inner.settings.read().unwrap().idle_after;
        let sessions: Vec<(String, Arc<LiveSession>)> = self
            .inner
            .sessions
            .read()
            .unwrap()
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        for (id, s) in sessions {
            let silent_for = s.last_output.lock().unwrap().elapsed();
            if silent_for >= idle_after && !s.idle.load(Ordering::Relaxed) {
                let tr = self.inner.engine.lock().unwrap().infer_activity(
                    &id,
                    false,
                    &format!(
                        "no output for {}s (inferred; not necessarily waiting for input)",
                        idle_after.as_secs()
                    ),
                );
                if let Some(tr) = tr {
                    s.idle.store(true, Ordering::Relaxed);
                    self.on_transition(&tr);
                }
            }
            if s.dirty.swap(false, Ordering::AcqRel) {
                self.publish_snapshot(&id, &s, false);
            }
        }
    }

    fn get(&self, id: &str) -> Result<Arc<LiveSession>, SessionError> {
        self.inner
            .sessions
            .read()
            .unwrap()
            .get(id)
            .cloned()
            .ok_or_else(|| SessionError::NotFound(id.to_string()))
    }

    /// Merge state-engine data into the session metadata and publish it.
    fn publish_snapshot(&self, id: &str, s: &LiveSession, persist: bool) {
        let snap = self.merged(id, s);
        if persist {
            if let Err(e) = self.inner.storage.upsert_session(&snap) {
                eprintln!("[agentdock] failed to persist session {id}: {e}");
            }
        }
        self.inner.bus.publish(BusMessage::SessionUpdated(snap));
    }

    fn merged(&self, id: &str, s: &LiveSession) -> SessionSnapshot {
        {
            let mut meta = s.meta.lock().unwrap();
            if let Some(t) = self.inner.engine.lock().unwrap().get(id) {
                meta.state = t.state;
                meta.confidence = t.confidence;
                meta.state_reason = t.reason.clone();
                meta.exit_code = t.exit_code.or(meta.exit_code);
                meta.progress = t.progress;
            }
            meta.output_bytes = s.total_bytes.load(Ordering::Relaxed);
            meta.clone()
        }
    }

    fn on_transition(&self, tr: &Transition) {
        if let Err(e) = self.inner.storage.insert_transition(tr) {
            eprintln!("[agentdock] failed to persist transition: {e}");
        }
        self.inner.bus.publish(BusMessage::StateChanged(tr.clone()));
        if let Ok(s) = self.get(&tr.session_id) {
            s.idle.store(tr.to == SessionState::Idle, Ordering::Relaxed);
            self.publish_snapshot(&tr.session_id, &s, true);
        }
    }

    /// Single entry point for every event: persist -> state engine -> bus.
    pub fn dispatch(&self, ev: AgentDockEvent) -> ApplyOutcome {
        match self.inner.storage.insert_event(&ev) {
            Ok(false) => return ApplyOutcome::Duplicate,
            Ok(true) => {}
            Err(e) => eprintln!("[agentdock] failed to persist event {}: {e}", ev.event_id),
        }
        let outcome = self.inner.engine.lock().unwrap().apply(&ev);
        self.inner.bus.publish(BusMessage::Event(ev.clone()));
        match &outcome {
            ApplyOutcome::Changed(tr) => self.on_transition(tr),
            ApplyOutcome::NoChange => {
                if let Ok(s) = self.get(&ev.session_id) {
                    self.publish_snapshot(&ev.session_id, &s, true);
                }
            }
            _ => {}
        }
        outcome
    }

    /// Validate and dispatch an externally produced event (adapters, Python prototype).
    pub fn ingest_event(&self, ev: AgentDockEvent) -> Result<ApplyOutcome, String> {
        ev.validate().map_err(|e| e.to_string())?;
        Ok(self.dispatch(ev))
    }

    fn event(
        &self,
        s: &SessionSnapshot,
        ty: &str,
        conf: Confidence,
        payload: serde_json::Value,
    ) -> AgentDockEvent {
        AgentDockEvent::new(
            &self.inner.host_id,
            s.project_id.clone(),
            &s.id,
            sources::CORE,
            ty,
            conf,
            payload,
        )
    }

    /// Create and start a managed session.
    pub fn create_session(&self, spec: SessionSpec) -> Result<SessionSnapshot, SessionError> {
        let cols = spec.cols.unwrap_or(120);
        let rows = spec.rows.unwrap_or(30);
        let req = build_spawn(
            &spec.shell,
            spec.command.as_deref(),
            spec.cwd.as_deref(),
            cols,
            rows,
        )
        .map_err(SessionError::InvalidRequest)?;
        let name = spec
            .name
            .as_deref()
            .map(str::trim)
            .filter(|n| !n.is_empty())
            .map(|n| n.chars().take(80).collect::<String>());
        let command = spec
            .command
            .as_deref()
            .map(str::trim)
            .filter(|c| !c.is_empty())
            .map(mask_secrets);

        let id = uuid::Uuid::new_v4().to_string();
        let snap = SessionSnapshot {
            id: id.clone(),
            name: name.unwrap_or_else(|| {
                command
                    .as_deref()
                    .map(|c| c.chars().take(40).collect())
                    .unwrap_or_else(|| format!("{} (interactive)", spec.shell.label()))
            }),
            kind: "managed".into(),
            shell_label: spec.shell.label(),
            shell: spec.shell.clone(),
            command,
            cwd: spec.cwd.clone().filter(|c| !c.trim().is_empty()),
            project_id: spec.project_id.clone().filter(|p| !p.is_empty()),
            host_id: self.inner.host_id.clone(),
            state: SessionState::Created,
            confidence: Confidence::Observed,
            state_reason: "session created".into(),
            pid: None,
            created_at: now_rfc3339(),
            started_at: None,
            ended_at: None,
            exit_code: None,
            last_activity: None,
            last_output_at: None,
            progress: None,
            error: None,
            output_bytes: 0,
            live: true,
        };
        let max = self.inner.settings.read().unwrap().output_buffer_bytes;
        let live = Arc::new(LiveSession {
            meta: Mutex::new(snap.clone()),
            output: Mutex::new(OutputBuffer {
                data: String::new(),
                max,
                carry: Vec::new(),
                sinks: HashMap::new(),
                line_acc: String::new(),
            }),
            writer: Mutex::new(None),
            master: Mutex::new(None),
            killer: Mutex::new(None),
            dirty: AtomicBool::new(false),
            idle: AtomicBool::new(false),
            last_output: Mutex::new(Instant::now()),
            total_bytes: AtomicU64::new(0),
        });
        self.inner.engine.lock().unwrap().register(&id);
        self.inner
            .sessions
            .write()
            .unwrap()
            .insert(id.clone(), live.clone());
        self.publish_snapshot(&id, &live, true);

        self.dispatch(self.event(
            &snap,
            types::SESSION_STARTED,
            Confidence::Observed,
            json!({"shell": snap.shell_label, "command": snap.command, "cwd": snap.cwd, "managed": true}),
        ));

        let proc = match self.inner.procs.spawn(&req) {
            Ok(p) => p,
            Err(e) => {
                let msg = e.to_string();
                {
                    let mut m = live.meta.lock().unwrap();
                    m.error = Some(msg.clone());
                    m.live = false;
                    m.ended_at = Some(now_rfc3339());
                }
                self.dispatch(self.event(
                    &snap,
                    types::SESSION_FAILED,
                    Confidence::Observed,
                    json!({"error": msg}),
                ));
                return Ok(self.snapshot(&id).unwrap_or(snap));
            }
        };

        let started_at = Instant::now();
        let pid = proc.pid;
        {
            let mut m = live.meta.lock().unwrap();
            m.pid = pid;
            m.started_at = Some(now_rfc3339());
        }
        *live.last_output.lock().unwrap() = Instant::now();
        let master = Arc::new(proc.master);
        *live.master.lock().unwrap() = Some(master.clone());
        *live.writer.lock().unwrap() = Some(proc.writer);
        *live.killer.lock().unwrap() = Some(proc.killer);

        self.dispatch(self.event(
            &snap,
            types::PROCESS_STARTED,
            Confidence::Observed,
            json!({"pid": pid, "program": req.program}),
        ));

        // Reader thread: drains the PTY regardless of UI state.
        let (done_tx, done_rx) = mpsc::channel::<()>();
        {
            let mgr = self.clone();
            let live = live.clone();
            let mut reader = proc.reader;
            let id = id.clone();
            thread::Builder::new()
                .name(format!("pty-reader-{id}"))
                .spawn(move || {
                    let mut buf = [0u8; 16 * 1024];
                    loop {
                        match reader.read(&mut buf) {
                            Ok(0) | Err(_) => break,
                            Ok(n) => mgr.on_output(&id, &live, &buf[..n]),
                        }
                    }
                    let _ = done_tx.send(());
                })
                .map_err(|e| SessionError::Io(e.to_string()))?;
        }

        // Waiter thread: exit detection + exit code.
        {
            let mgr = self.clone();
            let live = live.clone();
            let mut child = proc.child;
            let id = id.clone();
            thread::Builder::new()
                .name(format!("pty-waiter-{id}"))
                .spawn(move || {
                    let code = child.wait().ok().flatten();
                    // Give ConPTY a moment to flush the final output, then close
                    // the master so the reader sees EOF.
                    thread::sleep(Duration::from_millis(250));
                    master.close();
                    let _ = done_rx.recv_timeout(Duration::from_secs(3));
                    mgr.on_exit(&id, &live, code, pid, started_at.elapsed());
                })
                .map_err(|e| SessionError::Io(e.to_string()))?;
        }

        Ok(self.snapshot(&id).unwrap_or(snap))
    }

    fn on_output(&self, id: &str, live: &LiveSession, bytes: &[u8]) {
        // ConPTY may ask for the cursor position on start-up and block until it
        // gets an answer. Answer it here so hidden sessions never stall, and keep
        // the query away from xterm.js so it is not answered twice.
        let mut cleaned: Vec<u8>;
        let bytes = if contains(bytes, DSR_QUERY) {
            if let Some(w) = live.writer.lock().unwrap().as_mut() {
                let _ = w.write_all(b"\x1b[1;1R");
                let _ = w.flush();
            }
            cleaned = Vec::with_capacity(bytes.len());
            let mut i = 0;
            while i < bytes.len() {
                if bytes[i..].starts_with(DSR_QUERY) {
                    i += DSR_QUERY.len();
                } else {
                    cleaned.push(bytes[i]);
                    i += 1;
                }
            }
            &cleaned[..]
        } else {
            bytes
        };
        live.total_bytes
            .fetch_add(bytes.len() as u64, Ordering::Relaxed);
        *live.last_output.lock().unwrap() = Instant::now();
        let line = {
            let mut out = live.output.lock().unwrap();
            let text = out.decode(bytes);
            if text.is_empty() {
                return;
            }
            out.push(&text);
            out.last_line(&text)
        };
        {
            let mut m = live.meta.lock().unwrap();
            if line.is_some() {
                m.last_activity = line;
            }
            m.last_output_at = Some(now_rfc3339());
        }
        live.dirty.store(true, Ordering::Release);
        if live.idle.load(Ordering::Relaxed) {
            let tr = self.inner.engine.lock().unwrap().infer_activity(
                id,
                true,
                "output activity resumed",
            );
            if let Some(tr) = tr {
                self.on_transition(&tr);
            }
        }
    }

    fn on_exit(
        &self,
        id: &str,
        live: &LiveSession,
        code: Option<i64>,
        pid: Option<u32>,
        elapsed: Duration,
    ) {
        {
            let mut out = live.output.lock().unwrap();
            if !out.carry.is_empty() {
                let rest = String::from_utf8_lossy(&std::mem::take(&mut out.carry)).into_owned();
                out.push(&rest);
            }
        }
        live.writer.lock().unwrap().take();
        live.killer.lock().unwrap().take();
        live.master.lock().unwrap().take();
        let snap = {
            let mut m = live.meta.lock().unwrap();
            m.ended_at = Some(now_rfc3339());
            m.live = false;
            m.exit_code = code;
            m.clone()
        };
        let stop_requested = self
            .inner
            .engine
            .lock()
            .unwrap()
            .get(id)
            .map(|t| t.stop_requested)
            .unwrap_or(false);
        self.dispatch(self.event(
            &snap,
            types::PROCESS_EXITED,
            if code.is_some() {
                Confidence::Observed
            } else {
                Confidence::Unknown
            },
            json!({"exit_code": code, "pid": pid, "duration_ms": elapsed.as_millis() as u64}),
        ));
        if stop_requested {
            self.dispatch(self.event(
                &snap,
                types::SESSION_STOPPED,
                Confidence::Observed,
                json!({"reason": "stopped by user", "exit_code": code}),
            ));
        } else if let Some(c) = code.filter(|c| *c != 0) {
            self.dispatch(self.event(
                &snap,
                types::SESSION_FAILED,
                Confidence::Observed,
                json!({"error": format!("exited with code {c}"), "exit_code": c}),
            ));
        }
        if self.inner.settings.read().unwrap().persist_output_tail {
            let data = live.output.lock().unwrap().data.clone();
            let plain = strip_ansi(&data);
            let mut start = plain.len().saturating_sub(OUTPUT_TAIL_BYTES);
            while !plain.is_char_boundary(start) {
                start += 1;
            }
            if let Err(e) = self
                .inner
                .storage
                .save_output_tail(id, &mask_secrets(&plain[start..]))
            {
                eprintln!("[agentdock] failed to save output tail: {e}");
            }
        }
        self.publish_snapshot(id, live, true);
    }

    pub fn snapshot(&self, id: &str) -> Option<SessionSnapshot> {
        let s = self.get(id).ok()?;
        Some(self.merged(id, &s))
    }

    /// Live sessions of this run plus sessions stored from previous runs.
    pub fn list_sessions(&self) -> Vec<SessionSnapshot> {
        let ids: Vec<String> = self
            .inner
            .sessions
            .read()
            .unwrap()
            .keys()
            .cloned()
            .collect();
        let mut out: Vec<SessionSnapshot> = ids.iter().filter_map(|id| self.snapshot(id)).collect();
        if let Ok(stored) = self.inner.storage.list_sessions(500) {
            for s in stored {
                if !ids.contains(&s.id) {
                    out.push(s);
                }
            }
        }
        out.sort_by(|a, b| b.created_at.cmp(&a.created_at));
        out
    }

    pub fn write_input(&self, id: &str, data: &str) -> Result<(), SessionError> {
        if data.len() > 64 * 1024 {
            return Err(SessionError::InvalidRequest("input too large".into()));
        }
        let s = self.get(id)?;
        let mut w = s.writer.lock().unwrap();
        let w = w.as_mut().ok_or(SessionError::NotRunning)?;
        w.write_all(data.as_bytes())
            .map_err(|e| SessionError::Io(e.to_string()))?;
        w.flush().map_err(|e| SessionError::Io(e.to_string()))
    }

    pub fn resize(&self, id: &str, cols: u16, rows: u16) -> Result<(), SessionError> {
        let s = self.get(id)?;
        let m = s
            .master
            .lock()
            .unwrap()
            .clone()
            .ok_or(SessionError::NotRunning)?;
        m.resize(cols.clamp(20, 500), rows.clamp(5, 300))
            .map_err(|e| SessionError::Io(e.to_string()))
    }

    pub fn stop(&self, id: &str) -> Result<(), SessionError> {
        let s = self.get(id)?;
        let killer = s.killer.lock().unwrap();
        let killer = killer.as_ref().ok_or(SessionError::NotRunning)?;
        self.inner.engine.lock().unwrap().mark_stop_requested(id);
        killer.kill().map_err(|e| SessionError::Io(e.to_string()))
    }

    pub fn stop_all(&self) {
        let ids: Vec<String> = self
            .inner
            .sessions
            .read()
            .unwrap()
            .keys()
            .cloned()
            .collect();
        for id in ids {
            let _ = self.stop(&id);
        }
    }

    pub fn running_count(&self) -> usize {
        self.inner
            .sessions
            .read()
            .unwrap()
            .values()
            .filter(|s| s.killer.lock().unwrap().is_some())
            .count()
    }

    /// (session_id, pid) of every live process; used by the ResourceMonitor.
    pub fn live_pids(&self) -> Vec<(String, u32)> {
        self.inner
            .sessions
            .read()
            .unwrap()
            .iter()
            .filter_map(|(id, s)| {
                let m = s.meta.lock().unwrap();
                if m.live {
                    m.pid.map(|p| (id.clone(), p))
                } else {
                    None
                }
            })
            .collect()
    }

    /// Attach an output sink. The current scrollback is delivered first,
    /// atomically, so no output is lost or duplicated between snapshot and stream.
    pub fn attach_output(&self, id: &str, sink: OutputSink) -> Result<u64, SessionError> {
        let s = self.get(id)?;
        let attach_id = self.inner.next_sink.fetch_add(1, Ordering::Relaxed);
        let mut out = s.output.lock().unwrap();
        if !out.data.is_empty() && !sink(out.data.clone()) {
            return Err(SessionError::Io("output sink closed".into()));
        }
        out.sinks.insert(attach_id, sink);
        Ok(attach_id)
    }

    pub fn detach_output(&self, id: &str, attach_id: u64) {
        if let Ok(s) = self.get(id) {
            s.output.lock().unwrap().sinks.remove(&attach_id);
        }
    }

    /// Current scrollback of a live session, or the persisted tail of an old one.
    pub fn output_text(&self, id: &str) -> Option<String> {
        if let Ok(s) = self.get(id) {
            return Some(s.output.lock().unwrap().data.clone());
        }
        self.inner.storage.get_output_tail(id).ok().flatten()
    }

    pub fn attached_sinks(&self, id: &str) -> usize {
        self.get(id)
            .map(|s| s.output.lock().unwrap().sinks.len())
            .unwrap_or(0)
    }

    /// Forget a finished session (events stay in history).
    pub fn remove_session(&self, id: &str) -> Result<(), SessionError> {
        if let Ok(s) = self.get(id) {
            if s.killer.lock().unwrap().is_some() {
                return Err(SessionError::InvalidRequest(
                    "cannot remove a running session".into(),
                ));
            }
            self.inner.sessions.write().unwrap().remove(id);
        }
        self.inner
            .storage
            .delete_session(id)
            .map_err(|e| SessionError::Io(e.to_string()))
    }
}

fn contains(hay: &[u8], needle: &[u8]) -> bool {
    hay.windows(needle.len()).any(|w| w == needle)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utf8_decode_across_chunks() {
        let mut b = OutputBuffer {
            data: String::new(),
            max: 1024,
            carry: vec![],
            sinks: HashMap::new(),
            line_acc: String::new(),
        };
        let bytes = "한글".as_bytes();
        let a = b.decode(&bytes[..2]);
        assert_eq!(a, "");
        let c = b.decode(&bytes[2..]);
        assert_eq!(c, "한글");
    }

    #[test]
    fn ring_buffer_bounded() {
        let mut b = OutputBuffer {
            data: String::new(),
            max: 10,
            carry: vec![],
            sinks: HashMap::new(),
            line_acc: String::new(),
        };
        b.push("0123456789abc");
        assert_eq!(b.data, "3456789abc");
        b.push("가나다");
        assert!(b.data.len() <= 10);
        assert!(b.data.ends_with("가나다"));
    }

    #[test]
    fn last_line_masked() {
        let mut b = OutputBuffer {
            data: String::new(),
            max: 10,
            carry: vec![],
            sinks: HashMap::new(),
            line_acc: String::new(),
        };
        assert_eq!(
            b.last_line("\x1b[32mstep 1\x1b[0m\r\n").as_deref(),
            Some("step 1")
        );
        assert_eq!(
            b.last_line("token=abc123\r\n\r\n").as_deref(),
            Some("token=***MASKED***")
        );
    }
}
