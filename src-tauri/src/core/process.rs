//! ProcessManager + PTY abstraction.
//!
//! `PtyBackend` hides the OS specific pseudo terminal (ConPTY on Windows,
//! POSIX PTY on Linux/macOS — both provided by `portable-pty`). Everything
//! above this layer is OS independent.

use std::io::{Read, Write};
use std::path::PathBuf;
use std::process::Command;
use std::sync::Mutex;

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
}

/// Owned handles of a process running inside a PTY.
pub struct PtyProcess {
    pub pid: Option<u32>,
    pub reader: Box<dyn Read + Send>,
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
pub struct PtyMaster {
    inner: Mutex<Option<Box<dyn MasterPty + Send>>>,
}

impl PtyMaster {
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
fn kill_tree(pid: u32) {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let _ = Command::new("taskkill")
        .args(["/T", "/F", "/PID", &pid.to_string()])
        .creation_flags(CREATE_NO_WINDOW)
        .output();
}

#[cfg(not(windows))]
fn kill_tree(pid: u32) {
    // Children inherit the PTY session; signalling the process group covers them.
    let _ = Command::new("kill")
        .args(["-TERM", &format!("-{pid}")])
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
        let reader = pair
            .master
            .try_clone_reader()
            .map_err(|e| ProcessError::Pty(e.to_string()))?;
        let writer = pair
            .master
            .take_writer()
            .map_err(|e| ProcessError::Pty(e.to_string()))?;
        Ok(PtyProcess {
            pid,
            reader,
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
        self.backend.spawn(req)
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
        exts.iter().any(|ext| {
            let p = dir.join(format!("{name}{ext}"));
            p.is_file()
        }) || dir.join(name).is_file()
    })
}
