//! SessionManager: lifecycle of managed and observed sessions.
//!
//! * **Managed** sessions are started by AgentDock (PTY or pipe). Each owns
//!   reader + waiter OS threads that are independent of any UI: output keeps
//!   being collected and exits keep being detected while no viewer is attached.
//! * **Observed** sessions are created from external events (Claude Code hooks,
//!   ingested JSONL). Only what those events report is shown.
//!
//! Every event goes through `dispatch`: secret masking → SQLite (dedupe) →
//! state engine → metadata → bus/notifications.

use std::collections::HashMap;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex, RwLock, Weak};
use std::thread;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::json;
use thiserror::Error;

use crate::adapters::shell::{build_spawn, ShellKind};
use crate::adapters::tensorboard::TensorBoardFollower;
use crate::adapters::{line_adapter, IngestAdapter, IngestContext};
use crate::core::category;
use crate::core::event::{
    now_rfc3339, parse_timestamp, sources, types, AgentDockEvent, Confidence,
};
use crate::core::event_bus::{BusMessage, EventBus};
use crate::core::logbook::PairWindow;
use crate::core::logbook::{LogBook, LogLine};
use crate::core::meta::{
    self, MetaTarget, MetricPoint, OrphanStop, PlanInfo, SubagentInfo, TrainingInfo,
};
use crate::core::notify::NotificationManager;
use crate::core::process::{Killer, OutputMsg, ProcessManager, PtyMaster, Stream};
use crate::core::state::{
    ApplyOutcome, Freshness, RestoredState, SessionState, StateEngine, Transition,
};
use crate::security::{mask_json, mask_secrets, strip_ansi};
use crate::storage::StorageManager;
use crate::workspace::git::{self, GitBaseline};

/// Default in-memory scrollback kept per session (bytes).
pub const DEFAULT_OUTPUT_BUFFER: usize = 512 * 1024;
/// Size of the masked output tail persisted when the user enables it.
pub const OUTPUT_TAIL_BYTES: usize = 16 * 1024;
const MAX_PENDING_LINE: usize = 1024 * 1024;

/// Cursor position query (DSR 6). Answered by the attached xterm.js viewer, or
/// by the core while no viewer is attached (ConPTY blocks on it at start-up).
/// Never stored in the scrollback: a replay would make the viewer answer an old
/// query and type the answer into the shell.
const DSR_QUERY: &str = "\x1b[6n";
/// How long an attached viewer gets to answer a cursor query before the core does.
const DSR_GRACE: Duration = Duration::from_millis(500);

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

#[derive(Debug, Clone, Deserialize, Default)]
pub struct SessionSpec {
    pub name: Option<String>,
    pub shell: ShellKind,
    pub command: Option<String>,
    pub cwd: Option<String>,
    pub project_id: Option<String>,
    pub cols: Option<u16>,
    pub rows: Option<u16>,
    /// "pty" (default) or "pipe". Adapter sessions default to "pipe".
    #[serde(default)]
    pub io_mode: Option<String>,
    /// Adapter: codex_jsonl | training_jsonl | agentdock_jsonl (stdout lines),
    /// training_csv | training_tensorboard (log file; see `log_file`).
    #[serde(default)]
    pub adapter: Option<String>,
    /// JSONL file to follow while the session runs (new lines only).
    /// Kept for compatibility: same as `log_file` with `log_format: "jsonl"`.
    #[serde(default)]
    pub jsonl_file: Option<String>,
    /// Log file (or, for TensorBoard, a log directory) to follow while the
    /// session runs. Only data written after the start is read.
    #[serde(default)]
    pub log_file: Option<String>,
    /// jsonl | csv | tensorboard. Default: from the adapter, else from the path.
    #[serde(default)]
    pub log_format: Option<String>,
    /// terminal | ai | training | uncategorized. None: derived automatically.
    #[serde(default)]
    pub category: Option<String>,
    /// Direct program launch built by the supervisor itself (orchestrated
    /// agent runs). Never deserialized from a client request: the UI can only
    /// start the known shells.
    #[serde(skip)]
    pub exec: Option<ExecSpec>,
    /// Orchestrator run this session executes (shown in the session).
    #[serde(skip)]
    pub run_id: Option<String>,
}

/// Program + structured arguments (no shell string), see `SessionSpec::exec`.
#[derive(Debug, Clone, Default)]
pub struct ExecSpec {
    pub program: String,
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
    /// Written to stdin after the start; stdin is closed afterwards.
    pub stdin: Option<String>,
    /// Agent shown for the session (e.g. "claude_code", "codex").
    pub agent: Option<String>,
    pub label: String,
}

/// Format of a followed log file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogFormat {
    Jsonl,
    Csv,
    TensorBoard,
}

impl LogFormat {
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "jsonl" => Some(Self::Jsonl),
            "csv" => Some(Self::Csv),
            "tensorboard" => Some(Self::TensorBoard),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Jsonl => "jsonl",
            Self::Csv => "csv",
            Self::TensorBoard => "tensorboard",
        }
    }

    /// Guess from the path: `*.csv` → CSV, a directory or `*tfevents*` → TensorBoard.
    pub fn guess(path: &std::path::Path) -> Self {
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        if name.ends_with(".csv") {
            Self::Csv
        } else if path.is_dir() || name.contains("tfevents") {
            Self::TensorBoard
        } else {
            Self::Jsonl
        }
    }

    fn default_adapter(self) -> &'static str {
        match self {
            Self::Jsonl => "training_jsonl",
            Self::Csv => "training_csv",
            Self::TensorBoard => "training_tensorboard",
        }
    }
}

/// Spawn request of a direct program launch (`ExecSpec`). Always piped.
fn exec_spawn(
    x: &ExecSpec,
    cwd: Option<&str>,
    cols: u16,
    rows: u16,
) -> Result<crate::core::process::SpawnRequest, SessionError> {
    if x.program.trim().is_empty() || x.args.iter().any(|a| a.contains('\0')) {
        return Err(SessionError::InvalidRequest("invalid program".into()));
    }
    let cwd = cwd
        .map(str::trim)
        .filter(|c| !c.is_empty())
        .map(PathBuf::from);
    if let Some(d) = &cwd {
        if !d.is_dir() {
            return Err(SessionError::InvalidRequest(format!(
                "working directory does not exist: {}",
                d.display()
            )));
        }
    }
    let mut env = vec![
        ("AGENTDOCK".to_string(), "1".to_string()),
        ("PYTHONUNBUFFERED".into(), "1".into()),
        ("PYTHONIOENCODING".into(), "utf-8".into()),
    ];
    env.extend(x.env.iter().cloned());
    Ok(crate::core::process::SpawnRequest {
        program: x.program.clone(),
        args: x.args.clone(),
        cwd,
        env,
        cols,
        rows,
        pipe: true,
    })
}

/// Adapter id and followed log (path, format) resolved from a spec.
pub type ResolvedLog = (Option<String>, Option<(PathBuf, LogFormat)>);

/// Resolved (adapter, followed log) of a spec. Pure, so it can be unit tested.
pub fn resolve_log_spec(spec: &SessionSpec) -> Result<ResolvedLog, String> {
    let nonempty = |v: &Option<String>| {
        v.as_deref()
            .map(str::trim)
            .filter(|x| !x.is_empty())
            .map(str::to_string)
    };
    let adapter = nonempty(&spec.adapter);
    let log_file = nonempty(&spec.log_file);
    let jsonl_file = nonempty(&spec.jsonl_file);
    if log_file.is_some() && jsonl_file.is_some() {
        return Err("use either log_file or jsonl_file".into());
    }
    if let Some(a) = &adapter {
        if !ADAPTERS.contains(&a.as_str()) {
            return Err(format!("unknown adapter '{a}'"));
        }
    }
    let explicit = match nonempty(&spec.log_format) {
        Some(f) => Some(LogFormat::parse(&f).ok_or(format!("unknown log_format '{f}'"))?),
        None if jsonl_file.is_some() => Some(LogFormat::Jsonl),
        None => None,
    };
    let Some(path) = log_file.or(jsonl_file).map(PathBuf::from) else {
        if matches!(
            adapter.as_deref(),
            Some("training_tensorboard" | "training_csv")
        ) {
            return Err("이 어댑터에는 추적할 로그 파일/폴더(log_file)가 필요합니다".into());
        }
        if explicit.is_some() {
            return Err("log_format requires log_file".into());
        }
        return Ok((adapter, None));
    };
    if path.as_os_str().len() > 1024 {
        return Err("invalid log_file".into());
    }
    let format = explicit.unwrap_or_else(|| match adapter.as_deref() {
        Some("training_csv") => LogFormat::Csv,
        Some("training_tensorboard") => LogFormat::TensorBoard,
        Some(_) => LogFormat::Jsonl,
        None => LogFormat::guess(&path),
    });
    let adapter = adapter.unwrap_or_else(|| format.default_adapter().to_string());
    let ok = match format {
        LogFormat::Jsonl => !matches!(adapter.as_str(), "training_csv" | "training_tensorboard"),
        LogFormat::Csv => adapter == "training_csv",
        LogFormat::TensorBoard => adapter == "training_tensorboard",
    };
    if !ok {
        return Err(format!(
            "adapter '{adapter}' cannot read a {} log",
            format.as_str()
        ));
    }
    if path.is_dir() && format != LogFormat::TensorBoard {
        return Err("log_file is a directory (only TensorBoard accepts a log folder)".into());
    }
    Ok((Some(adapter), Some((path, format))))
}

/// Identity of the AI running in a session.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(default)]
pub struct AiIdentity {
    /// detecting | connected | unknown | ended
    pub status: String,
    /// claude_code | codex | None (not identified)
    pub runtime: Option<String>,
    /// adapter | hook | exec | process | manual
    pub evidence: String,
    pub detail: String,
    /// host | wsl (the terminal entered WSL)
    pub environment: Option<String>,
    pub pid: Option<u32>,
    /// Set by the user: automatic detection does not overwrite it.
    pub manual: bool,
    pub updated_at: String,
}

/// Seconds a session in the AI category stays "detecting" before "unknown".
const AI_DETECT_SECS: i64 = 30;

fn default_io_mode() -> String {
    "pty".into()
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SessionSnapshot {
    pub id: String,
    pub name: String,
    /// "managed" (AgentDock owns the process) or "observed" (external events only).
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
    /// Last activity (output line or event summary; ANSI stripped, masked).
    pub last_activity: Option<String>,
    pub last_output_at: Option<String>,
    /// Real progress in [0,1] only when an explicit source reports it.
    pub progress: Option<f64>,
    pub error: Option<String>,
    pub output_bytes: u64,
    /// Managed: process alive. Observed: no terminal event received yet.
    pub live: bool,
    #[serde(default)]
    pub agent: Option<String>,
    #[serde(default)]
    pub parent_session_id: Option<String>,
    #[serde(default)]
    pub subagents: Vec<SubagentInfo>,
    #[serde(default)]
    pub training: Option<TrainingInfo>,
    #[serde(default)]
    pub plan: Option<PlanInfo>,
    #[serde(default)]
    pub tool_calls: u64,
    #[serde(default)]
    pub last_event_at: Option<String>,
    #[serde(default = "default_io_mode")]
    pub io_mode: String,
    #[serde(default)]
    pub adapter: Option<String>,
    #[serde(default)]
    pub adapter_errors: u64,
    /// Observed sessions: start of the current lifecycle when it was resumed after
    /// ending. Events older than this belong to the previous lifecycle (kept across
    /// supervisor restarts through the stored snapshot).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lifecycle_started_at: Option<String>,
    /// Time of the last event the state engine applied (its stale-detection floor).
    /// Differs from `last_event_at` (latest metadata update): an older terminal
    /// event can still be applied without moving the floor back. Restored after a
    /// supervisor restart; snapshots without it fall back to `last_event_at`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_applied_event_at: Option<String>,
    /// What AI runs in this session, from evidence (adapter / hook / exec /
    /// process tree / user). Display only: never changes what can be controlled.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ai: Option<AiIdentity>,
    /// Sub-agent stops received before their start (bounded; internal).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub orphan_subagent_stops: Vec<OrphanStop>,
    /// Display category (see `core::category`). Empty in snapshots stored
    /// before categories existed; filled by `category::apply`.
    #[serde(default)]
    pub category: String,
    /// "auto" (derived) or "user" (chosen by the user, kept as is).
    #[serde(default)]
    pub category_source: String,
    /// When AgentDock last *received* an event for this session (the event's
    /// own time is `last_event_at`; process output time is `last_output_at`).
    #[serde(default)]
    pub last_received_at: Option<String>,
    /// Git state of the working folder when the session started (read-only
    /// reference for result review). None: not a Git work tree / not captured.
    #[serde(default)]
    pub git_baseline: Option<GitBaseline>,
    /// Orchestrator run (project task / manager turn) executed by this session.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_id: Option<String>,
    /// Ended session this one was restarted from (explicit restart).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub restarted_from: Option<String>,
    /// New session started from this one (explicit restart). Set once: the
    /// same source is never restarted twice (no duplicate processes).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub restarted_to: Option<String>,
}

pub type OutputSink = Box<dyn Fn(String) -> bool + Send + Sync>;

#[derive(Debug, Clone, Serialize)]
pub struct LogFileStatus {
    pub path: String,
    /// jsonl | csv | tensorboard
    pub format: &'static str,
    /// waiting | ok | missing | read_error
    pub status: &'static str,
    pub error: Option<String>,
}

/// Response of `session_log`.
#[derive(Debug, Clone, Serialize, Default)]
pub struct SessionLogView {
    /// The live log buffer exists (session started by this supervisor run).
    pub available: bool,
    pub live: bool,
    /// "pty" | "pipe" — where process output comes from.
    pub process_stream: Option<String>,
    /// Followed log file, when one is configured.
    pub file: Option<LogFileStatus>,
    pub lines: Vec<LogLine>,
    /// Unfinished line (e.g. progress bar redrawn with CR).
    pub partial: Option<String>,
    pub first_seq: u64,
    pub next_seq: u64,
    /// `after` was older than the oldest kept line: lines were evicted.
    pub gap: bool,
    pub dropped: u64,
    pub deduped: u64,
    /// memory | persisted_tail | none
    pub retention: &'static str,
    /// Persisted masked output tail (only when `available` is false).
    pub tail: Option<String>,
}

#[derive(Default)]
struct Utf8Decoder {
    carry: Vec<u8>,
}

impl Utf8Decoder {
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

    fn flush(&mut self) -> String {
        String::from_utf8_lossy(&std::mem::take(&mut self.carry)).into_owned()
    }
}

struct OutputBuffer {
    data: String,
    max: usize,
    out: Utf8Decoder,
    err: Utf8Decoder,
    sinks: HashMap<u64, OutputSink>,
    line_acc: String,
    /// Pending partial line for the line adapter (PTY mode).
    pending_line: String,
}

impl OutputBuffer {
    fn new(max: usize) -> Self {
        Self {
            data: String::new(),
            max,
            out: Utf8Decoder::default(),
            err: Utf8Decoder::default(),
            sinks: HashMap::new(),
            line_acc: String::new(),
            pending_line: String::new(),
        }
    }

    fn push(&mut self, text: &str) {
        self.push_split(text, text);
    }

    /// Append `stored` to the scrollback and send `live` to attached viewers
    /// (they differ only when terminal queries are kept out of the scrollback).
    fn push_split(&mut self, stored: &str, live: &str) {
        self.data.push_str(stored);
        if self.data.len() > self.max {
            let mut cut = self.data.len() - self.max;
            while !self.data.is_char_boundary(cut) {
                cut += 1;
            }
            self.data.drain(..cut);
        }
        if !live.is_empty() {
            self.sinks.retain(|_, sink| sink(live.to_string()));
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
        Some(mask_secrets(&line).chars().take(160).collect())
    }

    /// Split ANSI-stripped PTY text into complete lines for the line adapter.
    fn take_lines(&mut self, text: &str) -> Vec<String> {
        self.pending_line.push_str(&strip_ansi(text));
        let mut lines = Vec::new();
        while let Some(i) = self.pending_line.find('\n') {
            let l: String = self.pending_line.drain(..=i).collect();
            let l = l.trim_end_matches(['\r', '\n']);
            if !l.trim().is_empty() {
                lines.push(l.to_string());
            }
        }
        if self.pending_line.len() > MAX_PENDING_LINE {
            self.pending_line.clear();
        }
        lines
    }
}

#[derive(Default)]
struct FileTail {
    path: Option<PathBuf>,
    offset: u64,
    partial: String,
    /// Set for TensorBoard logs (binary records instead of lines).
    tensorboard: Option<TensorBoardFollower>,
    /// TensorBoard errors already counted in `adapter_errors`.
    tb_errors_seen: u64,
    /// The followed file is a CSV (rows are mapped onto its header).
    csv: bool,
    /// waiting (not created yet) | ok | missing (disappeared) | read_error
    status: &'static str,
    error: Option<String>,
    seen: bool,
    /// File identity (inode / creation time) and the first bytes already read:
    /// a replaced or rewritten file is detected even when it is not shorter.
    ident: Option<u64>,
    head: Vec<u8>,
}

const HEAD_BYTES: usize = 256;

fn file_ident(md: &std::fs::Metadata) -> Option<u64> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        Some(md.ino())
    }
    #[cfg(not(unix))]
    {
        md.created()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_nanos() as u64)
    }
}

struct Entry {
    meta: Mutex<SessionSnapshot>,
    /// Original request (raw command), kept in memory only so an ended session
    /// can be restarted explicitly by the user.
    spec: Mutex<Option<SessionSpec>>,
    output: Mutex<OutputBuffer>,
    writer: Mutex<Option<Box<dyn Write + Send>>>,
    master: Mutex<Option<Arc<PtyMaster>>>,
    killer: Mutex<Option<Box<dyn Killer>>>,
    /// Adapter for stdout lines.
    adapter: Option<Box<dyn IngestAdapter>>,
    /// Adapter for the followed log file when it differs from the stdout one
    /// (CSV: stdout lines must not be mistaken for the CSV header).
    file_adapter: Option<Box<dyn IngestAdapter>>,
    tail: Mutex<FileTail>,
    /// Line log for the Training view (process output + followed file).
    log: Mutex<LogBook>,
    /// Cursor queries forwarded to a viewer and not yet answered (generation).
    dsr_waiting: AtomicU64,
    dsr_seq: AtomicU64,
    /// Structured records seen from process output vs the followed file: the
    /// same record arriving from both is parsed once (not counted twice).
    records: Mutex<PairWindow>,
    metrics: Mutex<Vec<MetricPoint>>,
    dirty: AtomicBool,
    idle: AtomicBool,
    ended: AtomicBool,
    last_output: Mutex<Instant>,
    total_bytes: AtomicU64,
}

impl Entry {
    fn new(meta: SessionSnapshot, max: usize, adapter: Option<Box<dyn IngestAdapter>>) -> Self {
        Self::with_file_adapter(meta, max, adapter, None)
    }

    fn with_file_adapter(
        meta: SessionSnapshot,
        max: usize,
        adapter: Option<Box<dyn IngestAdapter>>,
        file_adapter: Option<Box<dyn IngestAdapter>>,
    ) -> Self {
        Self {
            meta: Mutex::new(meta),
            spec: Mutex::new(None),
            output: Mutex::new(OutputBuffer::new(max)),
            writer: Mutex::new(None),
            master: Mutex::new(None),
            killer: Mutex::new(None),
            adapter,
            file_adapter,
            tail: Mutex::new(FileTail::default()),
            log: Mutex::new(LogBook::default()),
            dsr_waiting: AtomicU64::new(0),
            dsr_seq: AtomicU64::new(0),
            records: Mutex::new(PairWindow::default()),
            metrics: Mutex::new(Vec::new()),
            dirty: AtomicBool::new(false),
            idle: AtomicBool::new(false),
            ended: AtomicBool::new(false),
            last_output: Mutex::new(Instant::now()),
            total_bytes: AtomicU64::new(0),
        }
    }

    fn is_managed(&self) -> bool {
        self.meta.lock().unwrap().kind == "managed"
    }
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

pub type ProjectResolver = Box<dyn Fn(&str) -> Option<String> + Send + Sync>;

struct Inner {
    host_id: String,
    bus: EventBus,
    storage: Arc<StorageManager>,
    engine: Mutex<StateEngine>,
    procs: ProcessManager,
    sessions: RwLock<HashMap<String, Arc<Entry>>>,
    settings: RwLock<CoreSettings>,
    next_sink: AtomicU64,
    notifier: RwLock<Option<Arc<NotificationManager>>>,
    resolver: RwLock<Option<ProjectResolver>>,
    ticks: AtomicU64,
    /// Sources being restarted (single or bulk) and the bulk batches.
    restart: restart::RestartState,
}

#[derive(Clone)]
pub struct SessionManager {
    inner: Arc<Inner>,
}

const ADAPTERS: [&str; 6] = [
    "codex_jsonl",
    "claude_stream",
    "training_jsonl",
    "agentdock_jsonl",
    "training_csv",
    "training_tensorboard",
];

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
            notifier: RwLock::new(None),
            resolver: RwLock::new(None),
            ticks: AtomicU64::new(0),
            restart: restart::RestartState::default(),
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

    pub fn set_notifier(&self, n: Arc<NotificationManager>) {
        *self.inner.notifier.write().unwrap() = Some(n);
    }

    /// Maps a working directory to a registered project (FR-09 project detection).
    pub fn set_project_resolver(&self, r: ProjectResolver) {
        *self.inner.resolver.write().unwrap() = Some(r);
    }

    fn notifier(&self) -> Option<Arc<NotificationManager>> {
        self.inner.notifier.read().unwrap().clone()
    }

    fn spawn_ticker(weak: Weak<Inner>) {
        thread::Builder::new()
            .name("agentdock-session-ticker".into())
            .spawn(move || loop {
                thread::sleep(Duration::from_millis(500));
                let Some(inner) = weak.upgrade() else { break };
                SessionManager { inner }.tick();
            })
            .expect("spawn ticker thread");
    }

    fn entries(&self) -> Vec<(String, Arc<Entry>)> {
        self.inner
            .sessions
            .read()
            .unwrap()
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect()
    }

    fn tick(&self) {
        let idle_after = self.inner.settings.read().unwrap().idle_after;
        for (id, s) in self.entries() {
            if s.killer.lock().unwrap().is_some() {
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
            }
            if s.dirty.swap(false, Ordering::AcqRel) {
                self.publish_snapshot(&id, &s, false);
            }
        }
        if self
            .inner
            .ticks
            .fetch_add(1, Ordering::Relaxed)
            .is_multiple_of(4)
        {
            if let Some(n) = self.notifier() {
                let snaps: Vec<SessionSnapshot> = self
                    .entries()
                    .iter()
                    .map(|(id, e)| self.merged(id, e))
                    .filter(|s| s.live)
                    .collect();
                n.on_tick(&snaps, chrono::Local::now().fixed_offset());
            }
        }
    }

    fn get(&self, id: &str) -> Result<Arc<Entry>, SessionError> {
        self.inner
            .sessions
            .read()
            .unwrap()
            .get(id)
            .cloned()
            .ok_or_else(|| SessionError::NotFound(id.to_string()))
    }

    fn publish_snapshot(&self, id: &str, s: &Entry, persist: bool) {
        let snap = self.merged(id, s);
        if persist {
            if let Err(e) = self.inner.storage.upsert_session(&snap) {
                eprintln!("[agentdock] failed to persist session {id}: {e}");
            }
        }
        self.inner.bus.publish(BusMessage::SessionUpdated(snap));
    }

    /// Merge state-engine data into the session metadata.
    fn merged(&self, id: &str, s: &Entry) -> SessionSnapshot {
        let mut meta = s.meta.lock().unwrap();
        if let Some(t) = self.inner.engine.lock().unwrap().get(id) {
            meta.state = t.state;
            meta.confidence = t.confidence;
            meta.state_reason = t.reason.clone();
            meta.exit_code = t.exit_code.or(meta.exit_code);
            meta.progress = t.progress;
            if let Some(at) = t.last_event_time() {
                meta.last_applied_event_at =
                    Some(at.to_rfc3339_opts(chrono::SecondsFormat::Micros, false));
            }
        }
        if meta.kind == "managed" {
            meta.output_bytes = s.total_bytes.load(Ordering::Relaxed);
        }
        // Structured evidence (stream adapter, orchestrated exec, hooks) names
        // the runtime directly; it wins over process guesses unless the user set it.
        if !meta.ai.as_ref().is_some_and(|a| a.manual) {
            if let Some(agent) = meta.agent.clone() {
                let evidence = match meta.adapter.as_deref() {
                    Some("claude_stream") | Some("codex_jsonl") => "adapter",
                    _ if meta.kind == "observed" => "hook",
                    _ => "exec",
                };
                let status = if meta.live { "connected" } else { "ended" };
                let same = meta.ai.as_ref().is_some_and(|a| {
                    a.runtime.as_deref() == Some(agent.as_str())
                        && a.status == status
                        && a.evidence == evidence
                });
                if !same {
                    let env = meta.ai.as_ref().and_then(|a| a.environment.clone());
                    meta.ai = Some(AiIdentity {
                        status: status.into(),
                        runtime: Some(agent),
                        evidence: evidence.into(),
                        detail: String::new(),
                        environment: env,
                        pid: None,
                        manual: false,
                        updated_at: now_rfc3339(),
                    });
                }
            }
        }
        category::apply(&mut meta);
        meta.clone()
    }

    /// Process-tree evidence from the resource monitor for a live managed
    /// session: an AI CLI found under it (or gone again), and whether the
    /// terminal entered WSL. Updates the identity per execution: a new CLI
    /// replaces the old one, an exited one becomes "ended". Never restarts,
    /// renames or duplicates the session.
    pub fn observe_ai(&self, id: &str, process: Option<(&str, u32, &str)>, wsl: bool) {
        let Ok(e) = self.get(id) else { return };
        let changed = {
            let mut m = e.meta.lock().unwrap();
            if !m.live || m.kind != "managed" || m.ai.as_ref().is_some_and(|a| a.manual) {
                return;
            }
            // Structured evidence is handled in `merged`.
            if m.agent.is_some() {
                false
            } else {
                let prev = m.ai.clone();
                let env = Some(if wsl { "wsl" } else { "host" }.to_string());
                let next: Option<AiIdentity> = match process {
                    Some((rt, pid, name)) => Some(AiIdentity {
                        status: "connected".into(),
                        runtime: Some(rt.into()),
                        evidence: "process".into(),
                        detail: format!("프로세스 {name} (pid {pid})"),
                        environment: env,
                        pid: Some(pid),
                        manual: false,
                        updated_at: now_rfc3339(),
                    }),
                    None => match prev.as_ref() {
                        Some(a) if a.evidence == "process" && a.status == "connected" => {
                            Some(AiIdentity {
                                status: "ended".into(),
                                detail: format!("{} 종료됨", a.detail),
                                updated_at: now_rfc3339(),
                                ..a.clone()
                            })
                        }
                        Some(a) if a.status == "ended" => Some(a.clone()),
                        _ if m.category == "ai" => {
                            let started = prev
                                .as_ref()
                                .filter(|a| a.status == "detecting")
                                .and_then(|a| {
                                    chrono::DateTime::parse_from_rfc3339(&a.updated_at).ok()
                                });
                            let old = started.is_some_and(|t| {
                                (chrono::Local::now().fixed_offset() - t).num_seconds()
                                    > AI_DETECT_SECS
                            });
                            match prev.as_ref() {
                                Some(a) if a.status == "unknown" => Some(a.clone()),
                                Some(a) if a.status == "detecting" && !old => Some(a.clone()),
                                Some(_) | None if started.is_none() => Some(AiIdentity {
                                    status: "detecting".into(),
                                    evidence: String::new(),
                                    detail: if wsl {
                                        "WSL 안의 프로세스는 Windows에서 보이지 않습니다 — 훅·구조화 이벤트가 오면 식별됩니다".into()
                                    } else {
                                        String::new()
                                    },
                                    environment: env,
                                    updated_at: now_rfc3339(),
                                    ..Default::default()
                                }),
                                _ => Some(AiIdentity {
                                    status: "unknown".into(),
                                    detail: "실행 근거(프로세스·훅·구조화 이벤트)를 찾지 못했습니다 — 터미널·로그 기능만 제공합니다".into(),
                                    environment: env,
                                    updated_at: now_rfc3339(),
                                    ..Default::default()
                                }),
                            }
                        }
                        _ => prev.clone(),
                    },
                };
                // Compare without the timestamp.
                let key = |a: &Option<AiIdentity>| {
                    a.as_ref().map(|x| {
                        (
                            x.status.clone(),
                            x.runtime.clone(),
                            x.pid,
                            x.environment.clone(),
                        )
                    })
                };
                if key(&next) != key(&prev) {
                    if next.as_ref().is_some_and(|a| a.status == "connected")
                        && m.category_source != category::SOURCE_USER
                    {
                        // A plain terminal running an AI CLI is an AI session.
                        m.category = "ai".into();
                    }
                    m.ai = next;
                    true
                } else {
                    false
                }
            }
        };
        if changed {
            self.publish_snapshot(id, &e, true);
        }
    }

    /// User correction (`runtime`: claude_code | codex | None = not an AI /
    /// unknown) or `retry`: forget the identity and detect again.
    pub fn set_ai_identity(
        &self,
        id: &str,
        runtime: Option<&str>,
        retry: bool,
    ) -> Result<SessionSnapshot, SessionError> {
        if let Some(r) = runtime {
            if !matches!(r, "claude_code" | "codex") {
                return Err(SessionError::InvalidRequest(format!(
                    "unknown runtime '{r}'"
                )));
            }
        }
        let set = |m: &mut SessionSnapshot| {
            m.ai = if retry {
                None
            } else {
                Some(AiIdentity {
                    status: if runtime.is_some() {
                        "connected"
                    } else {
                        "unknown"
                    }
                    .into(),
                    runtime: runtime.map(str::to_string),
                    evidence: "manual".into(),
                    detail: "사용자가 지정".into(),
                    environment: m.ai.as_ref().and_then(|a| a.environment.clone()),
                    pid: None,
                    manual: true,
                    updated_at: now_rfc3339(),
                })
            };
        };
        if let Ok(e) = self.get(id) {
            set(&mut e.meta.lock().unwrap());
            self.publish_snapshot(id, &e, true);
            return self
                .snapshot(id)
                .ok_or_else(|| SessionError::NotFound(id.into()));
        }
        let mut stored = self
            .inner
            .storage
            .get_session(id)
            .map_err(|e| SessionError::Io(e.to_string()))?
            .ok_or_else(|| SessionError::NotFound(id.into()))?;
        set(&mut stored);
        self.inner
            .storage
            .upsert_session(&stored)
            .map_err(|e| SessionError::Io(e.to_string()))?;
        self.inner
            .bus
            .publish(BusMessage::SessionUpdated(stored.clone()));
        Ok(stored)
    }

    fn on_transition(&self, tr: &Transition) {
        if let Err(e) = self.inner.storage.insert_transition(tr) {
            eprintln!("[agentdock] failed to persist transition: {e}");
        }
        self.inner.bus.publish(BusMessage::StateChanged(tr.clone()));
        if let Ok(s) = self.get(&tr.session_id) {
            s.idle.store(tr.to == SessionState::Idle, Ordering::Relaxed);
            self.publish_snapshot(&tr.session_id, &s, true);
            if let Some(n) = self.notifier() {
                n.on_transition(tr, &self.merged(&tr.session_id, &s));
            }
        }
    }

    /// Create (or revive from storage) an observed session for an external event.
    fn ensure_observed(&self, ev: &AgentDockEvent) -> Option<Arc<Entry>> {
        if ev.session_id == "system" {
            return None;
        }
        if let Ok(e) = self.get(&ev.session_id) {
            return Some(e);
        }
        let stored = self
            .inner
            .storage
            .get_session(&ev.session_id)
            .ok()
            .flatten();
        let agent = ev
            .payload
            .get("agent")
            .and_then(|v| v.as_str())
            .map(str::to_string);
        let cwd = ev
            .payload
            .get("cwd")
            .and_then(|v| v.as_str())
            .map(str::to_string);
        let label = match agent.as_deref() {
            Some("claude_code") => "Claude Code".to_string(),
            Some("codex") => "Codex".to_string(),
            Some("training") => "Training".to_string(),
            _ => ev.source.clone(),
        };
        let from_storage = stored.is_some();
        let mut snap = stored.unwrap_or_else(|| {
            let dir_name = cwd.as_deref().and_then(|c| {
                c.replace('\\', "/")
                    .trim_end_matches('/')
                    .rsplit('/')
                    .next()
                    .map(str::to_string)
            });
            let project_id = ev.project_id.clone().or_else(|| {
                cwd.as_deref().and_then(|c| {
                    self.inner
                        .resolver
                        .read()
                        .unwrap()
                        .as_ref()
                        .and_then(|r| r(c))
                })
            });
            SessionSnapshot {
                id: ev.session_id.clone(),
                name: match dir_name {
                    Some(d) if !d.is_empty() => format!("{label} · {d}"),
                    _ => label.clone(),
                },
                kind: "observed".into(),
                shell: ShellKind::External {
                    label: label.clone(),
                },
                shell_label: label.clone(),
                command: None,
                cwd: cwd.clone(),
                project_id,
                host_id: ev.host_id.clone(),
                state: SessionState::Unknown,
                confidence: Confidence::Unknown,
                state_reason: "observed session".into(),
                pid: None,
                created_at: ev.timestamp.clone(),
                started_at: Some(ev.timestamp.clone()),
                ended_at: None,
                exit_code: None,
                last_activity: None,
                last_output_at: None,
                progress: None,
                error: None,
                output_bytes: 0,
                live: true,
                agent: agent.clone(),
                parent_session_id: ev.parent_session_id.clone().filter(|p| p != &ev.session_id),
                subagents: vec![],
                training: None,
                plan: None,
                tool_calls: 0,
                last_event_at: None,
                io_mode: "none".into(),
                adapter: Some(ev.source.clone()),
                adapter_errors: 0,
                lifecycle_started_at: None,
                last_applied_event_at: None,
                ai: None,
                orphan_subagent_stops: vec![],
                category: String::new(),
                category_source: String::new(),
                last_received_at: None,
                git_baseline: None,
                run_id: None,
                restarted_from: None,
                restarted_to: None,
            }
        });
        if !from_storage && snap.git_baseline.is_none() {
            // Observed: the first event is the earliest point AgentDock can see.
            snap.git_baseline = snap
                .cwd
                .as_deref()
                .and_then(|c| git::baseline(std::path::Path::new(c)));
        }
        {
            let mut eng = self.inner.engine.lock().unwrap();
            if eng.get(&ev.session_id).is_none() {
                let lifecycle_start = snap
                    .lifecycle_started_at
                    .as_deref()
                    .and_then(parse_timestamp);
                if from_storage {
                    // Supervisor restart: continue exactly where the stored snapshot
                    // stopped (state, progress, stale floor, lifecycle floor).
                    eng.restore(
                        &ev.session_id,
                        RestoredState {
                            state: snap.state,
                            confidence: snap.confidence,
                            reason: snap.state_reason.clone(),
                            exit_code: snap.exit_code,
                            progress: snap.progress,
                            last_event_time: snap
                                .last_applied_event_at
                                .as_deref()
                                .or(snap.last_event_at.as_deref())
                                .and_then(parse_timestamp),
                            lifecycle_start,
                        },
                    );
                } else {
                    eng.register(&ev.session_id);
                    eng.set_lifecycle_start(&ev.session_id, lifecycle_start);
                }
            }
        }
        let entry = Arc::new(Entry::new(snap, 0, None));
        self.inner
            .sessions
            .write()
            .unwrap()
            .insert(ev.session_id.clone(), entry.clone());
        Some(entry)
    }

    /// A `session.started` for an ended observed session (e.g. Claude Code resume)
    /// begins a new lifecycle — but only when it is not older than the end. A start
    /// event created before the end and delivered late must not revive the session.
    fn restart_if_resumed(&self, ev: &AgentDockEvent, e: &Entry) {
        // Lock order elsewhere is meta -> engine (`merged`); never hold both here.
        let ended = e
            .meta
            .lock()
            .unwrap()
            .ended_at
            .as_deref()
            .and_then(parse_timestamp);
        let start = ev.parsed_time();
        let mut eng = self.inner.engine.lock().unwrap();
        if !eng
            .get(&ev.session_id)
            .is_some_and(|t| t.state.is_terminal())
        {
            return;
        }
        let newer = eng.freshness(ev) == Freshness::Current
            && match (start, ended) {
                (Some(s), Some(end)) => s >= end,
                // No comparable end time: an explicit start wins (previous behaviour).
                _ => true,
            };
        if !newer {
            return;
        }
        eng.restart(&ev.session_id, start, "session restarted");
        drop(eng);
        let mut m = e.meta.lock().unwrap();
        m.live = true;
        m.ended_at = None;
        m.started_at = Some(ev.timestamp.clone());
        m.lifecycle_started_at = start.map(|_| ev.timestamp.clone());
        // A new lifecycle is a new run: per-run metadata starts empty. Identity
        // (name, agent, cwd, project) is kept; history stays in the event log.
        m.exit_code = None;
        m.error = None;
        m.subagents.clear();
        m.orphan_subagent_stops.clear();
        m.plan = None;
        m.tool_calls = 0;
        m.training = None;
        drop(m);
        e.metrics.lock().unwrap().clear();
    }

    /// Project of an event that does not name one: the project of its session
    /// (in memory, else stored), or for a new session the registered project
    /// containing `payload.cwd`. An explicit `project_id` is never replaced, and an
    /// existing session's attribution is not re-resolved (event and session agree).
    fn attribute_project(&self, ev: &mut AgentDockEvent) {
        if ev.project_id.is_some() || ev.session_id == "system" {
            return;
        }
        if let Ok(e) = self.get(&ev.session_id) {
            ev.project_id = e.meta.lock().unwrap().project_id.clone();
            return;
        }
        if let Ok(Some(s)) = self.inner.storage.get_session(&ev.session_id) {
            ev.project_id = s.project_id;
            return;
        }
        let cwd = ev.payload.get("cwd").and_then(|v| v.as_str());
        ev.project_id = cwd.and_then(|c| {
            self.inner
                .resolver
                .read()
                .unwrap()
                .as_ref()
                .and_then(|r| r(c))
        });
    }

    /// Single entry point for every event: mask -> persist -> state engine -> metadata -> bus.
    pub fn dispatch(&self, mut ev: AgentDockEvent) -> ApplyOutcome {
        // Secrets are removed before the event reaches storage, the bus, metadata
        // or notifications — for every source (core, adapters, ingest_event).
        mask_json(&mut ev.payload);
        // Decide the project before storing, so project queries, exports and log
        // deletion see the same attribution as the session snapshot.
        self.attribute_project(&mut ev);
        match self.inner.storage.insert_event(&ev) {
            Ok(false) => return ApplyOutcome::Duplicate,
            Ok(true) => {}
            Err(e) => eprintln!("[agentdock] failed to persist event {}: {e}", ev.event_id),
        }
        let entry = self.ensure_observed(&ev);
        let observed = entry.as_ref().is_some_and(|e| !e.is_managed());
        if let (true, Some(e)) = (observed, &entry) {
            if ev.event_type == types::SESSION_STARTED {
                self.restart_if_resumed(&ev, e);
            }
        }
        let (freshness, outcome, before, ended) = {
            let mut eng = self.inner.engine.lock().unwrap();
            let f = eng.freshness(&ev);
            let before = eng.get(&ev.session_id).map(|t| t.state);
            let out = eng.apply(&ev);
            let ended = eng
                .get(&ev.session_id)
                .is_some_and(|t| t.state.is_terminal());
            (f, out, before, ended)
        };
        // DISCONNECTED observed session (supervisor restarted while it ran): an
        // activity event newer than everything applied before proves it is still
        // reported, so state and `live` recover together (never RUNNING + !live).
        // Terminal sessions, stale events (older than the restored floor) and
        // managed sessions (their process cannot be re-attached) are not reconnected.
        let reconnected = observed
            && before == Some(SessionState::Disconnected)
            && freshness == Freshness::Current
            && matches!(&outcome, ApplyOutcome::Changed(tr)
                if !tr.to.is_terminal() && tr.to != SessionState::Disconnected);
        // Events of a previous lifecycle stay in the event log only.
        let entry_meta = entry
            .as_ref()
            .filter(|_| freshness != Freshness::PreviousLifecycle);
        if let Some(e) = entry_meta {
            let ignored = matches!(outcome, ApplyOutcome::Ignored(_));
            let terminal = meta::is_terminal_event(&ev.event_type);
            // Only events the engine accepted as current update "latest value" metadata.
            // Terminal reports that arrive right after the state already ended
            // (process.exited → session.stopped) still describe the current end.
            let latest = match freshness {
                Freshness::PreviousLifecycle => false, // filtered out above
                Freshness::Stale => terminal && !ignored,
                Freshness::Current => !ignored || terminal,
            };
            let mut m = e.meta.lock().unwrap();
            let mut hist = e.metrics.lock().unwrap();
            let m = &mut *m;
            m.last_received_at = Some(now_rfc3339());
            meta::apply(
                MetaTarget {
                    agent: &mut m.agent,
                    cwd: &mut m.cwd,
                    last_activity: &mut m.last_activity,
                    last_event_at: &mut m.last_event_at,
                    subagents: &mut m.subagents,
                    training: &mut m.training,
                    plan: &mut m.plan,
                    tool_calls: &mut m.tool_calls,
                    orphan_stops: &mut m.orphan_subagent_stops,
                },
                &ev,
                &mut hist,
                latest,
                ended,
            );
            if observed && terminal && latest {
                m.live = false;
                m.ended_at = Some(ev.timestamp.clone());
            }
            if reconnected {
                m.live = true;
                m.ended_at = None;
            }
        }
        self.inner.bus.publish(BusMessage::Event(ev.clone()));
        match &outcome {
            ApplyOutcome::Changed(tr) => self.on_transition(tr),
            ApplyOutcome::NoChange | ApplyOutcome::Ignored(_) => {
                if let Some(e) = &entry {
                    self.publish_snapshot(&ev.session_id, e, true);
                }
            }
            ApplyOutcome::Duplicate => {}
        }
        if ev.event_type == types::RESOURCE_WARNING {
            if let (Some(n), Some(w)) = (
                self.notifier(),
                ev.payload.get("warnings").and_then(|w| w.as_array()),
            ) {
                let ws: Vec<String> = w
                    .iter()
                    .filter_map(|x| x.as_str().map(str::to_string))
                    .collect();
                n.on_resource_warning(&ws);
            }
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
        self.create_session_from(spec, None)
    }

    /// `create_session`, recording the session it was restarted from.
    fn create_session_from(
        &self,
        spec: SessionSpec,
        restarted_from: Option<&str>,
    ) -> Result<SessionSnapshot, SessionError> {
        let cols = spec.cols.unwrap_or(120);
        let rows = spec.rows.unwrap_or(30);
        let (adapter_id, log) = resolve_log_spec(&spec).map_err(SessionError::InvalidRequest)?;
        let io_mode = match spec.io_mode.as_deref().filter(|m| !m.is_empty()) {
            _ if spec.exec.is_some() => "pipe",
            Some("pty") => "pty",
            Some("pipe") => "pipe",
            Some(other) => {
                return Err(SessionError::InvalidRequest(format!(
                    "unknown io_mode '{other}'"
                )))
            }
            None if adapter_id.is_some() => "pipe",
            None => "pty",
        };
        let req = match &spec.exec {
            Some(x) => exec_spawn(x, spec.cwd.as_deref(), cols, rows)?,
            None => build_spawn(
                &spec.shell,
                spec.command.as_deref(),
                spec.cwd.as_deref(),
                cols,
                rows,
                io_mode == "pipe",
            )
            .map_err(SessionError::InvalidRequest)?,
        };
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
        let agent = match adapter_id.as_deref() {
            _ if spec.exec.as_ref().is_some_and(|x| x.agent.is_some()) => {
                spec.exec.as_ref().and_then(|x| x.agent.clone())
            }
            Some("codex_jsonl") => Some("codex".to_string()),
            Some("claude_stream") => Some("claude_code".to_string()),
            Some("training_jsonl" | "training_csv" | "training_tensorboard") => {
                Some("training".to_string())
            }
            _ => None,
        };
        let user_category = match spec
            .category
            .as_deref()
            .map(str::trim)
            .filter(|c| !c.is_empty())
        {
            Some(c) => Some(category::validate(c).map_err(SessionError::InvalidRequest)?),
            None => None,
        };
        let mut snap = SessionSnapshot {
            id: id.clone(),
            name: name.unwrap_or_else(|| {
                command
                    .as_deref()
                    .map(|c| c.chars().take(40).collect())
                    .unwrap_or_else(|| format!("{} (interactive)", spec.shell.label()))
            }),
            kind: "managed".into(),
            shell_label: match &spec.exec {
                Some(x) => x.label.clone(),
                None => spec.shell.label(),
            },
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
            agent,
            parent_session_id: None,
            subagents: vec![],
            training: None,
            plan: None,
            tool_calls: 0,
            last_event_at: None,
            io_mode: io_mode.into(),
            adapter: adapter_id.clone(),
            adapter_errors: 0,
            lifecycle_started_at: None,
            last_applied_event_at: None,
            ai: None,
            orphan_subagent_stops: vec![],
            category: String::new(),
            category_source: String::new(),
            last_received_at: None,
            git_baseline: None,
            run_id: spec.run_id.clone(),
            restarted_from: restarted_from.map(str::to_string),
            restarted_to: None,
        };
        if let Some(c) = user_category {
            snap.category = c.into();
            snap.category_source = category::SOURCE_USER.into();
        }
        category::apply(&mut snap);
        // Reference point for result review, taken before the process starts.
        // WSL folders are not reachable as host paths here.
        if !matches!(spec.shell, ShellKind::Wsl { .. }) {
            snap.git_baseline = snap
                .cwd
                .as_deref()
                .and_then(|c| git::baseline(std::path::Path::new(c)));
        }
        let max = self.inner.settings.read().unwrap().output_buffer_bytes;
        // CSV and TensorBoard logs are read from the file only; stdout stays a
        // plain terminal stream. JSONL is parsed from both (non-JSON lines are ignored).
        let (stdout_adapter, file_adapter) = match log.as_ref().map(|l| l.1) {
            Some(LogFormat::Csv) => (None, adapter_id.as_deref().and_then(line_adapter)),
            Some(LogFormat::TensorBoard) => (None, None),
            _ => (adapter_id.as_deref().and_then(line_adapter), None),
        };
        let live = Arc::new(Entry::with_file_adapter(
            snap.clone(),
            max,
            stdout_adapter,
            file_adapter,
        ));
        *live.spec.lock().unwrap() = Some(spec.clone());
        if let Some((f, format)) = &log {
            let mut t = live.tail.lock().unwrap();
            t.path = Some(f.clone());
            t.csv = *format == LogFormat::Csv;
            t.status = if f.exists() { "ok" } else { "waiting" };
            t.seen = f.exists();
            if *format == LogFormat::TensorBoard {
                t.tensorboard = Some(TensorBoardFollower::new(f));
            } else {
                // Follow only lines written after the session starts.
                t.offset = std::fs::metadata(f).map(|m| m.len()).unwrap_or(0);
                if let Ok(mut file) = std::fs::File::open(f) {
                    t.ident = file.metadata().ok().as_ref().and_then(file_ident);
                    let mut head = Vec::new();
                    let _ = (&mut file)
                        .take(t.offset.min(HEAD_BYTES as u64))
                        .read_to_end(&mut head);
                    t.head = head;
                }
                if *format == LogFormat::Csv && t.offset > 0 {
                    // An existing CSV keeps its header: read it so new rows can be mapped.
                    if let (Some(a), Some(h)) = (&live.file_adapter, read_first_line(f)) {
                        let ctx = IngestContext {
                            host_id: self.inner.host_id.clone(),
                            project_id: None,
                            session_id: id.clone(),
                        };
                        let _ = a.parse_record(&h, &ctx);
                    }
                }
            }
        }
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
            json!({"shell": snap.shell_label, "command": snap.command, "cwd": snap.cwd, "managed": true, "io_mode": io_mode, "adapter": adapter_id, "log_format": log.as_ref().map(|l| l.1.as_str())}),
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
                live.ended.store(true, Ordering::Release);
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
        match spec.exec.as_ref().and_then(|x| x.stdin.clone()) {
            // One-shot prompt: written on its own thread (a large prompt must not
            // block the caller on a full pipe), then stdin is closed (EOF).
            Some(text) => {
                let mut w = proc.writer;
                let _ = thread::Builder::new()
                    .name(format!("session-stdin-{id}"))
                    .spawn(move || {
                        let _ = w.write_all(text.as_bytes());
                        let _ = w.flush();
                    });
            }
            None => *live.writer.lock().unwrap() = Some(proc.writer),
        }
        *live.killer.lock().unwrap() = Some(proc.killer);

        self.dispatch(self.event(
            &snap,
            types::PROCESS_STARTED,
            Confidence::Observed,
            json!({"pid": pid, "program": req.program}),
        ));

        // Reader thread: drains output regardless of UI state.
        let (done_tx, done_rx) = mpsc::channel::<()>();
        {
            let mgr = self.clone();
            let live = live.clone();
            let output = proc.output;
            let id = id.clone();
            thread::Builder::new()
                .name(format!("session-reader-{id}"))
                .spawn(move || {
                    while let Ok(msg) = output.recv() {
                        mgr.on_output(&id, &live, msg);
                    }
                    let _ = done_tx.send(());
                })
                .map_err(|e| SessionError::Io(e.to_string()))?;
        }

        // File follower for the log file.
        if log.is_some() {
            let mgr = self.clone();
            let live = live.clone();
            let id = id.clone();
            thread::Builder::new()
                .name(format!("session-tail-{id}"))
                .spawn(move || {
                    while !live.ended.load(Ordering::Acquire) {
                        mgr.drain_tail(&id, &live, false);
                        thread::sleep(Duration::from_millis(300));
                    }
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
                .name(format!("session-waiter-{id}"))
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

    fn ingest_ctx(&self, id: &str, live: &Entry) -> IngestContext {
        IngestContext {
            host_id: self.inner.host_id.clone(),
            project_id: live.meta.lock().unwrap().project_id.clone(),
            session_id: id.to_string(),
        }
    }

    fn feed_lines(&self, id: &str, live: &Entry, lines: Vec<String>) {
        let Some(adapter) = &live.adapter else { return };
        self.feed_lines_with(id, live, adapter.as_ref(), lines);
    }

    fn feed_lines_with(
        &self,
        id: &str,
        live: &Entry,
        adapter: &dyn IngestAdapter,
        lines: Vec<String>,
    ) {
        if lines.is_empty() {
            return;
        }
        let ctx = self.ingest_ctx(id, live);
        for line in lines {
            match adapter.parse_record(&line, &ctx) {
                Ok(evs) => {
                    for ev in evs {
                        self.dispatch(ev);
                    }
                }
                Err(_) => {
                    // Malformed record: counted, never fatal.
                    live.meta.lock().unwrap().adapter_errors += 1;
                    live.dirty.store(true, Ordering::Release);
                }
            }
        }
    }

    /// TensorBoard logs: read new records, dispatch one event per completed step.
    /// Returns false when the session does not follow a TensorBoard log.
    fn drain_tensorboard(&self, id: &str, live: &Entry, last: bool) -> bool {
        let (payloads, new_errors) = {
            let mut t = live.tail.lock().unwrap();
            let seen = t.tb_errors_seen;
            let Some(tb) = t.tensorboard.as_mut() else {
                return false;
            };
            let payloads = if last { tb.finish() } else { tb.poll() };
            let errors = tb.errors;
            t.tb_errors_seen = errors;
            (payloads, errors.saturating_sub(seen))
        };
        if new_errors > 0 {
            live.meta.lock().unwrap().adapter_errors += new_errors;
            live.dirty.store(true, Ordering::Release);
        }
        {
            let mut t = live.tail.lock().unwrap();
            let exists = t.path.as_ref().is_some_and(|p| p.exists());
            t.status = match (exists, t.seen) {
                (true, _) => "ok",
                (false, true) => "missing",
                (false, false) => "waiting",
            };
            t.seen |= exists;
            t.error = (t.tb_errors_seen > 0)
                .then(|| format!("TensorBoard 레코드 오류 {}건", t.tb_errors_seen));
        }
        if !payloads.is_empty() {
            let mut log = live.log.lock().unwrap();
            for p in &payloads {
                log.push_metrics(p);
            }
        }
        let ctx = self.ingest_ctx(id, live);
        for p in payloads {
            self.dispatch(AgentDockEvent::new(
                &ctx.host_id,
                ctx.project_id.clone(),
                &ctx.session_id,
                sources::TENSORBOARD,
                types::TRAINING_PROGRESS,
                Confidence::Observed,
                serde_json::Value::Object(p),
            ));
        }
        true
    }

    /// Read new data from the followed log file. `last` = final read at exit.
    fn drain_tail(&self, id: &str, live: &Entry, last: bool) {
        if self.drain_tensorboard(id, live, last) {
            return;
        }
        let file_adapter = live.file_adapter.as_deref().or(live.adapter.as_deref());
        let lines = {
            let mut t = live.tail.lock().unwrap();
            let Some(path) = t.path.clone() else { return };
            let mut f = match std::fs::File::open(&path) {
                Ok(f) => f,
                Err(e) => {
                    let (status, msg) = if e.kind() == std::io::ErrorKind::NotFound {
                        (if t.seen { "missing" } else { "waiting" }, None)
                    } else {
                        ("read_error", Some(e.to_string()))
                    };
                    if status != t.status || msg != t.error {
                        if status == "missing" {
                            live.log.lock().unwrap().notice(
                                "file",
                                "로그 파일이 사라졌습니다 (다시 생기면 이어서 읽습니다)",
                            );
                        }
                        t.status = status;
                        t.error = msg;
                        live.dirty.store(true, Ordering::Release);
                    }
                    return;
                }
            };
            if !t.seen && t.offset > 0 {
                t.offset = 0;
            }
            t.seen = true;
            let md = f.metadata().ok();
            let len = md.as_ref().map(|m| m.len()).unwrap_or(0);
            let ident = md.as_ref().and_then(file_ident);
            let replaced = t.offset > 0
                && ((t.ident.is_some() && ident != t.ident) || {
                    // Same identity (rewritten in place): compare the start.
                    let mut cur = vec![0u8; t.head.len()];
                    !t.head.is_empty()
                        && (f.seek(SeekFrom::Start(0)).is_err()
                            || f.read_exact(&mut cur).is_err()
                            || cur != t.head)
                });
            t.ident = ident;
            if len < t.offset || replaced || t.status == "missing" {
                // Truncated / replaced: start over (a CSV header is read again).
                t.offset = 0;
                t.partial.clear();
                t.head.clear();
                if let Some(a) = file_adapter {
                    a.reset();
                }
                live.log
                    .lock()
                    .unwrap()
                    .file_reset(if t.status == "missing" {
                        "로그 파일이 다시 생성되어 처음부터 읽습니다"
                    } else {
                        "로그 파일이 잘리거나 교체되어 처음부터 다시 읽습니다"
                    });
            }
            t.status = "ok";
            t.error = None;
            if len == t.offset || f.seek(SeekFrom::Start(t.offset)).is_err() {
                return;
            }
            let mut buf = Vec::new();
            if let Err(e) = (&mut f).take(4 * 1024 * 1024).read_to_end(&mut buf) {
                t.status = "read_error";
                t.error = Some(e.to_string());
                return;
            }
            if (t.head.len() as u64) == t.offset.min(HEAD_BYTES as u64) && t.head.len() < HEAD_BYTES
            {
                let need = HEAD_BYTES - t.head.len();
                t.head.extend_from_slice(&buf[..need.min(buf.len())]);
            }
            t.offset += buf.len() as u64;
            t.partial.push_str(&String::from_utf8_lossy(&buf));
            let mut lines = Vec::new();
            while let Some(i) = t.partial.find('\n') {
                let l: String = t.partial.drain(..=i).collect();
                lines.push(l.trim_end().to_string());
            }
            if t.partial.len() > MAX_PENDING_LINE {
                t.partial.clear();
            }
            let mut log = live.log.lock().unwrap();
            for l in &lines {
                log.push_file_line(l, t.csv);
            }
            lines
        };
        let lines = {
            let mut pw = live.records.lock().unwrap();
            lines.into_iter().filter(|l| pw.accept(false, l)).collect()
        };
        if let Some(a) = file_adapter {
            self.feed_lines_with(id, live, a, lines);
        }
    }

    fn on_output(&self, id: &str, live: &Arc<Entry>, msg: OutputMsg) {
        let OutputMsg { stream, data } = msg;
        live.total_bytes
            .fetch_add(data.len() as u64, Ordering::Relaxed);
        *live.last_output.lock().unwrap() = Instant::now();
        let bytes: &[u8] = &data;
        let (line, adapter_lines) = {
            let mut out = live.output.lock().unwrap();
            let text = match stream {
                Stream::Stderr => out.err.decode(bytes),
                _ => out.out.decode(bytes),
            };
            if text.is_empty() {
                return;
            }
            let adapter_lines = match stream {
                _ if live.adapter.is_none() => vec![],
                Stream::Pty => out.take_lines(&text),
                Stream::Stdout => vec![text.trim_end_matches(['\r', '\n']).to_string()],
                Stream::Stderr => vec![],
            };
            // Pipes carry bare '\n'; the terminal view needs CRLF.
            let display = if stream == Stream::Pty {
                text.clone()
            } else {
                text.replace("\r\n", "\n").replace('\n', "\r\n")
            };
            if stream == Stream::Pty && display.contains(DSR_QUERY) {
                let stored = display.replace(DSR_QUERY, "");
                if out.sinks.is_empty() {
                    // No viewer: answer here so a hidden session never stalls
                    // (ConPTY waits for it on start-up). The position is unknown
                    // without a screen model; the top-left corner is the
                    // conventional fallback.
                    if let Some(w) = live.writer.lock().unwrap().as_mut() {
                        for _ in 0..display.matches(DSR_QUERY).count() {
                            let _ = w.write_all(b"\x1b[1;1R");
                        }
                        let _ = w.flush();
                    }
                    out.push_split(&stored, "");
                } else {
                    // The viewer has the real screen state and answers itself.
                    // If no answer arrives (a viewer that is not a terminal, or
                    // one that is not processing output), the core answers
                    // after a short grace period so the program never stalls.
                    out.push_split(&stored, &display);
                    let gen = live.dsr_seq.fetch_add(1, Ordering::AcqRel) + 1;
                    live.dsr_waiting.store(gen, Ordering::Release);
                    let weak = Arc::downgrade(live);
                    let n = display.matches(DSR_QUERY).count();
                    let _ = thread::Builder::new()
                        .name("dsr-fallback".into())
                        .spawn(move || {
                            thread::sleep(DSR_GRACE);
                            let Some(e) = weak.upgrade() else { return };
                            if e.dsr_waiting
                                .compare_exchange(gen, 0, Ordering::AcqRel, Ordering::Acquire)
                                .is_ok()
                            {
                                if let Some(w) = e.writer.lock().unwrap().as_mut() {
                                    for _ in 0..n {
                                        let _ = w.write_all(b"\x1b[1;1R");
                                    }
                                    let _ = w.flush();
                                }
                            }
                        });
                }
            } else {
                out.push(&display);
            }
            // With an adapter, activity comes from structured events instead of raw JSON lines.
            let line = if live.adapter.is_some() && stream != Stream::Stderr {
                None
            } else {
                out.last_line(&text)
            };
            {
                let mut log = live.log.lock().unwrap();
                match stream {
                    Stream::Pty => log.push_terminal(&text.replace(DSR_QUERY, "")),
                    Stream::Stdout => log.push_stdout_line(&text),
                    Stream::Stderr => log.push_stderr(&text),
                }
            }
            (line, adapter_lines)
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
        let adapter_lines = {
            let mut pw = live.records.lock().unwrap();
            adapter_lines
                .into_iter()
                .filter(|l| pw.accept(true, l))
                .collect()
        };
        self.feed_lines(id, live, adapter_lines);
    }

    fn on_exit(
        &self,
        id: &str,
        live: &Entry,
        code: Option<i64>,
        pid: Option<u32>,
        elapsed: Duration,
    ) {
        let rest = {
            let mut out = live.output.lock().unwrap();
            let a = out.out.flush();
            let b = out.err.flush();
            let rest = a + &b;
            if !rest.is_empty() {
                out.push(&rest);
            }
            // A trailing PTY line without newline still counts for the adapter.
            std::mem::take(&mut out.pending_line)
        };
        if live.adapter.is_some() && !rest.trim().is_empty() {
            self.feed_lines(id, live, vec![rest]);
        }
        // Final read of the followed file before the exit is recorded.
        self.drain_tail(id, live, true);
        live.log.lock().unwrap().flush();
        live.ended.store(true, Ordering::Release);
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

    /// In-memory sessions plus sessions stored from previous runs.
    pub fn list_sessions(&self) -> Vec<SessionSnapshot> {
        let entries = self.entries();
        let ids: Vec<&String> = entries.iter().map(|(id, _)| id).collect();
        let mut out: Vec<SessionSnapshot> =
            entries.iter().map(|(id, e)| self.merged(id, e)).collect();
        if let Ok(stored) = self.inner.storage.list_sessions(500) {
            for s in stored {
                if !ids.contains(&&s.id) {
                    out.push(s);
                }
            }
        }
        out.sort_by(|a, b| b.created_at.cmp(&a.created_at));
        out
    }

    pub fn training_metrics(&self, id: &str) -> Vec<MetricPoint> {
        self.get(id)
            .map(|e| e.metrics.lock().unwrap().clone())
            .unwrap_or_default()
    }

    pub fn write_input(&self, id: &str, data: &str) -> Result<(), SessionError> {
        if data.len() > 64 * 1024 {
            return Err(SessionError::InvalidRequest("input too large".into()));
        }
        let s = self.get(id)?;
        if data.starts_with("\x1b[") && data.contains('R') {
            // A cursor position report from the viewer: the query is answered.
            s.dsr_waiting.store(0, Ordering::Release);
        }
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

    /// Start a new session from the request of an ended one (explicit user
    /// action). The ended session stays in the list as history and records
    /// the new one; a source already restarted (or being restarted) is refused,
    /// so double clicks or two windows never start two processes from it.
    pub fn restart_session(&self, id: &str) -> Result<SessionSnapshot, SessionError> {
        let s = self.get(id)?;
        if !s.ended.load(Ordering::Acquire) || s.killer.lock().unwrap().is_some() {
            if s.is_managed() {
                return Err(SessionError::InvalidRequest(
                    "session is still running".into(),
                ));
            }
        }
        if let Some((_, why)) = self.restart_block(&s, None, false) {
            return Err(SessionError::InvalidRequest(why));
        }
        let _claim = self
            .claim_restart(id, "single")
            .map_err(SessionError::InvalidRequest)?;
        self.start_restarted(id, &s)
    }

    /// New session from `s`'s stored request; records the link both ways.
    /// The caller holds the restart claim of `id`.
    fn start_restarted(&self, id: &str, s: &Entry) -> Result<SessionSnapshot, SessionError> {
        // Checked under the claim: a restart that finished just before ours wins.
        if let Some(n) = s.meta.lock().unwrap().restarted_to.clone() {
            return Err(SessionError::InvalidRequest(format!(
                "이미 새 세션({})으로 재실행되었습니다",
                &n[..n.len().min(8)]
            )));
        }
        let mut spec = s.spec.lock().unwrap().clone().ok_or_else(|| {
            SessionError::InvalidRequest("original request is not available".into())
        })?;
        {
            let m = s.meta.lock().unwrap();
            spec.name = Some(m.name.clone());
            spec.category =
                (m.category_source == category::SOURCE_USER).then(|| m.category.clone());
        }
        let snap = self.create_session_from(spec, Some(id))?;
        s.meta.lock().unwrap().restarted_to = Some(snap.id.clone());
        self.publish_snapshot(id, s, true);
        Ok(snap)
    }

    /// Change (or with `None` reset to automatic) the display category. Only
    /// metadata changes: the process, command and adapter are untouched.
    /// Works for sessions in memory and for stored ones from earlier runs.
    pub fn set_category(
        &self,
        id: &str,
        category: Option<&str>,
    ) -> Result<SessionSnapshot, SessionError> {
        let chosen = match category.map(str::trim).filter(|c| !c.is_empty()) {
            Some(c) => Some(category::validate(c).map_err(SessionError::InvalidRequest)?),
            None => None,
        };
        let set = |m: &mut SessionSnapshot| {
            match chosen {
                Some(c) => {
                    m.category = c.into();
                    m.category_source = category::SOURCE_USER.into();
                }
                None => {
                    m.category_source = category::SOURCE_AUTO.into();
                }
            }
            category::apply(m);
        };
        if let Ok(e) = self.get(id) {
            set(&mut e.meta.lock().unwrap());
            self.publish_snapshot(id, &e, true);
            return self
                .snapshot(id)
                .ok_or_else(|| SessionError::NotFound(id.into()));
        }
        let mut stored = self
            .inner
            .storage
            .get_session(id)
            .map_err(|e| SessionError::Io(e.to_string()))?
            .ok_or_else(|| SessionError::NotFound(id.into()))?;
        set(&mut stored);
        self.inner
            .storage
            .upsert_session(&stored)
            .map_err(|e| SessionError::Io(e.to_string()))?;
        self.inner
            .bus
            .publish(BusMessage::SessionUpdated(stored.clone()));
        Ok(stored)
    }

    /// Lines of the session's log (Training view) with `seq >= after`.
    pub fn session_log(&self, id: &str, after: u64, limit: usize) -> SessionLogView {
        let e = match self.get(id) {
            Ok(e) if e.is_managed() => e,
            _ => {
                // Not in memory (earlier supervisor run) or observed: only what was
                // actually persisted can be shown.
                let tail = self.inner.storage.get_output_tail(id).ok().flatten();
                return SessionLogView {
                    available: false,
                    retention: if tail.is_some() {
                        "persisted_tail"
                    } else {
                        "none"
                    },
                    tail,
                    ..Default::default()
                };
            }
        };
        let (process, live) = {
            let m = e.meta.lock().unwrap();
            (m.io_mode.clone(), m.live)
        };
        let file = {
            let t = e.tail.lock().unwrap();
            t.path.as_ref().map(|p| LogFileStatus {
                path: p.display().to_string(),
                format: if t.tensorboard.is_some() {
                    "tensorboard"
                } else if t.csv {
                    "csv"
                } else {
                    "jsonl"
                },
                status: if t.status.is_empty() {
                    "waiting"
                } else {
                    t.status
                },
                error: t.error.clone(),
            })
        };
        let log = e.log.lock().unwrap();
        let first = log.first_seq();
        SessionLogView {
            available: true,
            live,
            process_stream: Some(process),
            file,
            lines: log.since(after, limit.clamp(1, 5000)),
            partial: log.partial(),
            first_seq: first,
            next_seq: log.next_seq(),
            gap: after < first,
            dropped: log.dropped,
            deduped: log.deduped,
            retention: "memory",
            tail: None,
        }
    }

    pub fn stop_all(&self) {
        for (id, _) in self.entries() {
            let _ = self.stop(&id);
        }
    }

    /// Managed sessions whose process is alive.
    pub fn running_count(&self) -> usize {
        self.inner
            .sessions
            .read()
            .unwrap()
            .values()
            .filter(|s| s.killer.lock().unwrap().is_some())
            .count()
    }

    /// Observed sessions that received an event within `within`.
    pub fn active_observed_count(&self, within: Duration) -> usize {
        let now = chrono::Local::now().fixed_offset();
        self.entries()
            .iter()
            .filter(|(_, e)| {
                let m = e.meta.lock().unwrap();
                m.kind == "observed"
                    && m.live
                    && m.last_event_at
                        .as_deref()
                        .and_then(|t| chrono::DateTime::parse_from_rfc3339(t).ok())
                        .is_some_and(|t| (now - t).num_seconds() < within.as_secs() as i64)
            })
            .count()
    }

    /// (session_id, pid) of every live managed process; used by the ResourceMonitor.
    pub fn live_pids(&self) -> Vec<(String, u32)> {
        self.entries()
            .into_iter()
            .filter_map(|(id, s)| {
                let m = s.meta.lock().unwrap();
                if m.live && m.kind == "managed" {
                    m.pid.map(|p| (id.clone(), p))
                } else {
                    None
                }
            })
            .collect()
    }

    /// Attach an output sink. The first call of the sink is always the current
    /// scrollback (possibly empty) — the replay — delivered atomically with the
    /// registration, so no output is lost or duplicated between snapshot and
    /// stream. Every later call is live output.
    pub fn attach_output(&self, id: &str, sink: OutputSink) -> Result<u64, SessionError> {
        let s = self.get(id)?;
        if !s.is_managed() {
            return Err(SessionError::InvalidRequest(
                "observed session has no terminal output (read-only)".into(),
            ));
        }
        let attach_id = self.inner.next_sink.fetch_add(1, Ordering::Relaxed);
        let mut out = s.output.lock().unwrap();
        if !sink(out.data.clone()) {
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
            if s.is_managed() {
                return Some(s.output.lock().unwrap().data.clone());
            }
        }
        self.inner.storage.get_output_tail(id).ok().flatten()
    }

    pub fn attached_sinks(&self, id: &str) -> usize {
        self.get(id)
            .map(|s| s.output.lock().unwrap().sinks.len())
            .unwrap_or(0)
    }

    /// Forget a finished session (events, transitions and project run history
    /// stay). Every connected view is told so it drops the session.
    pub fn remove_session(&self, id: &str) -> Result<(), SessionError> {
        let mut project_id = None;
        if let Ok(s) = self.get(id) {
            if s.killer.lock().unwrap().is_some() {
                return Err(SessionError::InvalidRequest(
                    "cannot remove a running session".into(),
                ));
            }
            if self.restart_claimed(id) {
                return Err(SessionError::InvalidRequest(
                    "재실행이 진행 중인 세션은 삭제할 수 없습니다. 재실행이 끝난 뒤 다시 시도하세요".into(),
                ));
            }
            project_id = s.meta.lock().unwrap().project_id.clone();
            self.inner.sessions.write().unwrap().remove(id);
        } else if let Ok(Some(stored)) = self.inner.storage.get_session(id) {
            project_id = stored.project_id;
        }
        self.inner
            .storage
            .delete_session(id)
            .map_err(|e| SessionError::Io(e.to_string()))?;
        self.inner.bus.publish(BusMessage::SessionRemoved {
            id: id.to_string(),
            project_id,
        });
        Ok(())
    }
}

#[path = "session_restart.rs"]
mod restart;
pub use restart::{
    RestartBatch, RestartCandidate, RestartItem, RestartPlan, RestartTarget, ShellCheck,
};

/// First line of a file (at most 64 KB), without the line break.
fn read_first_line(path: &std::path::Path) -> Option<String> {
    let mut buf = Vec::new();
    std::fs::File::open(path)
        .ok()?
        .take(64 * 1024)
        .read_to_end(&mut buf)
        .ok()?;
    let text = String::from_utf8_lossy(&buf);
    let line = text.lines().next()?.trim().to_string();
    (!line.is_empty()).then_some(line)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utf8_decode_across_chunks() {
        let mut d = Utf8Decoder::default();
        let bytes = "한글".as_bytes();
        assert_eq!(d.decode(&bytes[..2]), "");
        assert_eq!(d.decode(&bytes[2..]), "한글");
    }

    #[test]
    fn ring_buffer_bounded() {
        let mut b = OutputBuffer::new(10);
        b.push("0123456789abc");
        assert_eq!(b.data, "3456789abc");
        b.push("가나다");
        assert!(b.data.len() <= 10);
        assert!(b.data.ends_with("가나다"));
    }

    #[test]
    fn last_line_masked() {
        let mut b = OutputBuffer::new(10);
        assert_eq!(
            b.last_line("\x1b[32mstep 1\x1b[0m\r\n").as_deref(),
            Some("step 1")
        );
        assert_eq!(
            b.last_line("token=abc123\r\n\r\n").as_deref(),
            Some("token=***MASKED***")
        );
    }

    #[test]
    fn split_push_keeps_queries_out_of_scrollback() {
        let mut b = OutputBuffer::new(1024);
        let seen = Arc::new(Mutex::new(String::new()));
        let s2 = seen.clone();
        b.sinks.insert(
            1,
            Box::new(move |c| {
                s2.lock().unwrap().push_str(&c);
                true
            }),
        );
        b.push_split("a", "a\x1b[6n");
        b.push_split("b", "");
        assert_eq!(b.data, "ab");
        assert_eq!(*seen.lock().unwrap(), "a\x1b[6n");
    }

    #[test]
    fn pty_lines_split() {
        let mut b = OutputBuffer::new(1024);
        assert!(b.take_lines("{\"a\":").is_empty());
        assert_eq!(
            b.take_lines("1}\r\n{\"b\":2}\r\npart"),
            vec!["{\"a\":1}", "{\"b\":2}"]
        );
        assert_eq!(b.pending_line, "part");
    }
}
