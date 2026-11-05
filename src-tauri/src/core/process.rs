//! ProcessManager + I/O abstraction.
//!
//! Two I/O modes:
//! * **PTY** (`NativePtyBackend`): ConPTY on Windows, POSIX PTY elsewhere
//!   (`portable-pty`). Interactive terminals.
//! * **Pipe** (`spawn_piped`): plain stdin/stdout/stderr pipes. Used for
//!   structured producers (Codex `exec --json`, training JSONL) because a
//!   pseudo console re-renders long lines and can corrupt JSON. stdout is
//!   delivered as whole lines so line adapters never see split records.
//!
//! Both modes deliver output as `OutputMsg` on a channel; everything above
//! this layer is OS and mode independent.

use std::io::{BufRead, BufReader, Read, Write};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::sync::Mutex;
use std::thread;

use portable_pty::{native_pty_system, ChildKiller, CommandBuilder, MasterPty, PtySize};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum ProcessError {
    #[error("failed to open pty: {0}")]
    Pty(String),
    #[error("failed to spawn '{program}': {message}")]
    Spawn { program: String, message: String },
    #[error("io error: {0}")]
    Io(String),
}

#[derive(Debug, Clone)]
pub struct SpawnRequest {
    pub program: String,
    pub args: Vec<String>,
    pub cwd: Option<PathBuf>,
    pub env: Vec<(String, String)>,
    pub cols: u16,
    pub rows: u16,
    /// Use plain pipes instead of a pseudo terminal.
    pub pipe: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stream {
    /// Terminal stream (PTY mode).
    Pty,
    /// stdout in pipe mode — always one complete line (incl. trailing newline) per message.
    Stdout,
    /// stderr in pipe mode — raw chunks.
    Stderr,
}

#[derive(Debug)]
pub struct OutputMsg {
    pub stream: Stream,
    pub data: Vec<u8>,
}

/// Owned handles of a spawned process.
pub struct PtyProcess {
    pub pid: Option<u32>,
    /// Disconnects when all output streams reached EOF.
    pub output: mpsc::Receiver<OutputMsg>,
    pub writer: Box<dyn Write + Send>,
    pub master: PtyMaster,
    pub child: Box<dyn ChildWaiter>,
    pub killer: Box<dyn Killer>,
}

pub trait ChildWaiter: Send {
    /// Blocks until the process exits. Returns the exit code if available.
    fn wait(&mut self) -> Result<Option<i64>, ProcessError>;
}

pub trait Killer: Send + Sync {
    fn kill(&self) -> Result<(), ProcessError>;
}

/// Master side of the PTY: resize + close. Closing the master makes the
/// reader return EOF (required on Windows/ConPTY after the child exits).
/// In pipe mode it is empty and both operations are no-ops.
pub struct PtyMaster {
    inner: Mutex<Option<Box<dyn MasterPty + Send>>>,
}

impl PtyMaster {
    pub fn none() -> Self {
        Self {
            inner: Mutex::new(None),
        }
    }

    pub fn resize(&self, cols: u16, rows: u16) -> Result<(), ProcessError> {
        let guard = self.inner.lock().unwrap();
        match guard.as_ref() {
            Some(m) => m
                .resize(PtySize {
                    rows,
                    cols,
                    pixel_width: 0,
                    pixel_height: 0,
                })
                .map_err(|e| ProcessError::Io(e.to_string())),
            None => Ok(()),
        }
    }

    pub fn close(&self) {
        self.inner.lock().unwrap().take();
    }
}

pub trait PtyBackend: Send + Sync {
    fn spawn(&self, req: &SpawnRequest) -> Result<PtyProcess, ProcessError>;
}

/// `portable-pty` backed implementation (ConPTY on Windows).
pub struct NativePtyBackend;

struct PortableChild(Box<dyn portable_pty::Child + Send + Sync>);

impl ChildWaiter for PortableChild {
    fn wait(&mut self) -> Result<Option<i64>, ProcessError> {
        let status = self.0.wait().map_err(|e| ProcessError::Io(e.to_string()))?;
        // Windows exit codes are DWORDs; interpret them as signed like the shell does.
        Ok(Some(status.exit_code() as i32 as i64))
    }
}

struct PortableKiller {
    pid: Option<u32>,
    inner: Mutex<Box<dyn ChildKiller + Send + Sync>>,
}

impl Killer for PortableKiller {
    fn kill(&self) -> Result<(), ProcessError> {
        if let Some(pid) = self.pid {
            kill_tree(pid);
        }
        // Fallback / non-Windows: kill the direct child. Errors after the tree
        // kill are expected (process already gone) and ignored.
        let _ = self.inner.lock().unwrap().kill();
        Ok(())
    }
}

/// Terminate a process and all of its descendants.
#[cfg(windows)]
pub fn kill_tree(pid: u32) {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let _ = Command::new("taskkill")
        .args(["/T", "/F", "/PID", &pid.to_string()])
        .creation_flags(CREATE_NO_WINDOW)
        .output();
}

#[cfg(not(windows))]
pub fn kill_tree(pid: u32) {
    let _ = Command::new("kill")
        .args(["-TERM", &format!("-{pid}")])
        .output();
    let _ = Command::new("kill")
        .args(["-TERM", &pid.to_string()])
        .output();
}

impl PtyBackend for NativePtyBackend {
    fn spawn(&self, req: &SpawnRequest) -> Result<PtyProcess, ProcessError> {
        let system = native_pty_system();
        let pair = system
            .openpty(PtySize {
                rows: req.rows,
                cols: req.cols,
                pixel_width: 0,
                pixel_height: 0,
            })
            .map_err(|e| ProcessError::Pty(e.to_string()))?;
        let mut cmd = CommandBuilder::new(&req.program);
        cmd.args(&req.args);
        if let Some(cwd) = &req.cwd {
            cmd.cwd(cwd);
        }
        for (k, v) in &req.env {
            cmd.env(k, v);
        }
        let child = pair
            .slave
            .spawn_command(cmd)
            .map_err(|e| ProcessError::Spawn {
                program: req.program.clone(),
                message: e.to_string(),
            })?;
        // The slave handle is only needed by the child.
        drop(pair.slave);
        let pid = child.process_id();
        let killer = child.clone_killer();
        let mut reader = pair
            .master
            .try_clone_reader()
            .map_err(|e| ProcessError::Pty(e.to_string()))?;
        let writer = pair
            .master
            .take_writer()
            .map_err(|e| ProcessError::Pty(e.to_string()))?;
        let (tx, rx) = mpsc::channel();
        thread::Builder::new()
            .name("pty-read".into())
            .spawn(move || {
                let mut buf = [0u8; 16 * 1024];
                loop {
                    match reader.read(&mut buf) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => {
                            if tx
                                .send(OutputMsg {
                                    stream: Stream::Pty,
                                    data: buf[..n].to_vec(),
                                })
                                .is_err()
                            {
                                break;
                            }
                        }
                    }
                }
            })
            .map_err(|e| ProcessError::Io(e.to_string()))?;
        Ok(PtyProcess {
            pid,
            output: rx,
            writer,
            master: PtyMaster {
                inner: Mutex::new(Some(pair.master)),
            },
            child: Box::new(PortableChild(child)),
            killer: Box::new(PortableKiller {
                pid,
                inner: Mutex::new(killer),
            }),
        })
    }
}

struct StdChild(std::process::Child);

impl ChildWaiter for StdChild {
    fn wait(&mut self) -> Result<Option<i64>, ProcessError> {
        let st = self.0.wait().map_err(|e| ProcessError::Io(e.to_string()))?;
        Ok(st.code().map(|c| c as i64))
    }
}

struct PidKiller(u32);

impl Killer for PidKiller {
    fn kill(&self) -> Result<(), ProcessError> {
        kill_tree(self.0);
        Ok(())
    }
}

/// Max bytes of a single stdout line before it is force-flushed.
const MAX_LINE: usize = 1024 * 1024;

/// Spawn with plain pipes (no pseudo terminal).
pub fn spawn_piped(req: &SpawnRequest) -> Result<PtyProcess, ProcessError> {
    let mut cmd = Command::new(&req.program);
    cmd.args(&req.args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(cwd) = &req.cwd {
        cmd.current_dir(cwd);
    }
    for (k, v) in &req.env {
        cmd.env(k, v);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    let mut child = cmd.spawn().map_err(|e| ProcessError::Spawn {
        program: req.program.clone(),
        message: e.to_string(),
    })?;
    let pid = child.id();
    let stdout = child.stdout.take().expect("piped stdout");
    let stderr = child.stderr.take().expect("piped stderr");
    let stdin = child.stdin.take().expect("piped stdin");
    let (tx, rx) = mpsc::channel();

    let tx_out = tx.clone();
    thread::Builder::new()
        .name("pipe-stdout".into())
        .spawn(move || {
            let mut r = BufReader::new(stdout);
            let mut line = Vec::new();
            loop {
                line.clear();
                // read_until with a cap: never buffer an unbounded line.
                let n = match (&mut r).take(MAX_LINE as u64).read_until(b'\n', &mut line) {
                    Ok(n) => n,
                    Err(_) => break,
                };
                if n == 0 {
                    break;
                }
                if tx_out
                    .send(OutputMsg {
                        stream: Stream::Stdout,
                        data: std::mem::take(&mut line),
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .map_err(|e| ProcessError::Io(e.to_string()))?;
    thread::Builder::new()
        .name("pipe-stderr".into())
        .spawn(move || {
            let mut r = stderr;
            let mut buf = [0u8; 8 * 1024];
            loop {
                match r.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        if tx
                            .send(OutputMsg {
                                stream: Stream::Stderr,
                                data: buf[..n].to_vec(),
                            })
                            .is_err()
                        {
                            break;
                        }
                    }
                }
            }
        })
        .map_err(|e| ProcessError::Io(e.to_string()))?;

    Ok(PtyProcess {
        pid: Some(pid),
        output: rx,
        writer: Box::new(stdin),
        master: PtyMaster::none(),
        child: Box::new(StdChild(child)),
        killer: Box::new(PidKiller(pid)),
    })
}

/// Thin façade so higher layers never touch the backend directly and the
/// backend can be swapped in tests.
pub struct ProcessManager {
    backend: Box<dyn PtyBackend>,
}

impl ProcessManager {
    pub fn new(backend: Box<dyn PtyBackend>) -> Self {
        Self { backend }
    }

    pub fn native() -> Self {
        Self::new(Box::new(NativePtyBackend))
    }

    pub fn spawn(&self, req: &SpawnRequest) -> Result<PtyProcess, ProcessError> {
        if req.pipe {
            spawn_piped(req)
        } else {
            self.backend.spawn(req)
        }
    }
}

/// Is an executable resolvable on PATH?
pub fn program_on_path(name: &str) -> bool {
    let Some(paths) = std::env::var_os("PATH") else {
        return false;
    };
    let exts: Vec<String> = if cfg!(windows) {
        std::env::var("PATHEXT")
            .unwrap_or_else(|_| ".EXE;.CMD;.BAT".into())
            .split(';')
            .map(|s| s.to_ascii_lowercase())
            .collect()
    } else {
        vec![String::new()]
    };
    std::env::split_paths(&paths).any(|dir| {
        exts.iter()
            .any(|ext| dir.join(format!("{name}{ext}")).is_file())
            || dir.join(name).is_file()
    })
}
