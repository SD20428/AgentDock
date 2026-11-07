//! Session Supervisor: a GUI-independent background process that owns the
//! Rust core (sessions, PTYs, SQLite, hook receiver). The GUI connects over
//! local RPC and can be closed and reopened while sessions keep running.
//!
//! Lifetime: exits after being idle (no client connected, no running managed
//! session and no observed session active in the last 10 minutes) for
//! `AGENTDOCK_SUPERVISOR_IDLE_SECS` (default 60) seconds, or on `shutdown`.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::adapters::claude_install::default_settings_path;
use crate::core::AppCore;
use crate::paths::{self, RuntimeInfo};
use crate::rpc::server::{serve, ServerState};
use crate::rpc::{runtime_alive, DispatchEnv};

fn idle_limit() -> Duration {
    let secs = std::env::var("AGENTDOCK_SUPERVISOR_IDLE_SECS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(60u64);
    Duration::from_secs(secs.max(1))
}

/// Run the supervisor in the current process. Returns the exit code.
pub fn run(data_dir: PathBuf) -> i32 {
    // Owner-only data folder (Unix 0700) before the lock, the DB and the token
    // file are created in it.
    if let Err(e) = paths::ensure_private_dir(&data_dir) {
        eprintln!("[agentdock] data dir: {e}");
        return 1;
    }
    // Ownership of the data directory is taken before the core (and with it the
    // DB, orphan marking and the hook receiver) is initialised, and held until
    // this function returns.
    let _lock = match acquire_ownership(&data_dir) {
        Ok(Some(l)) => l,
        Ok(None) => {
            eprintln!("[agentdock] supervisor already running");
            return 0;
        }
        Err(e) => {
            eprintln!("[agentdock] cannot lock data dir: {e}");
            return 1;
        }
    };
    // A supervisor of an older build (without the lock) may still be serving.
    if runtime_alive(&data_dir).is_some() {
        eprintln!("[agentdock] supervisor already running");
        return 0;
    }
    let rt = match tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(e) => {
            eprintln!("[agentdock] runtime: {e}");
            return 1;
        }
    };
    rt.block_on(async move {
        let core = match AppCore::new(Some(&data_dir.join(paths::DB_FILE))) {
            Ok(c) => Arc::new(c),
            Err(e) => {
                eprintln!("[agentdock] core init failed: {e}");
                return 1;
            }
        };
        core.start_resource_loop(Duration::from_secs(2));
        let orch_env = crate::orchestrator::OrchEnv {
            exe: std::env::current_exe().unwrap_or_else(|_| PathBuf::from("agentdock")),
            data_dir: data_dir.clone(),
        };
        core.orchestrator.start(orch_env.clone());
        // AI support: own thread, never blocks the orchestrator or sessions.
        core.support.start(orch_env);
        // Phone connection (only listens when enabled in the settings).
        core.remote.start(data_dir.clone());
        let listener = match tokio::net::TcpListener::bind(("127.0.0.1", 0)).await {
            Ok(l) => l,
            Err(e) => {
                eprintln!("[agentdock] bind failed: {e}");
                return 1;
            }
        };
        let port = listener.local_addr().map(|a| a.port()).unwrap_or(0);
        let token = format!(
            "{}{}",
            uuid::Uuid::new_v4().simple(),
            uuid::Uuid::new_v4().simple()
        );
        let (shutdown, mut stop_rx) = tokio::sync::watch::channel(false);
        let exe = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("agentdock"));
        let claude_settings = std::env::var_os("AGENTDOCK_CLAUDE_SETTINGS")
            .map(PathBuf::from)
            .unwrap_or_else(default_settings_path);
        let state = Arc::new(ServerState {
            core: core.clone(),
            env: DispatchEnv {
                exe,
                claude_settings,
                data_dir: data_dir.clone(),
            },
            token: token.clone(),
            clients: Default::default(),
            shutdown,
        });
        let info = RuntimeInfo {
            pid: std::process::id(),
            port,
            token,
            version: env!("CARGO_PKG_VERSION").into(),
            started_at: crate::core::event::now_rfc3339(),
        };
        if let Err(e) = paths::write_runtime(&data_dir, &info) {
            eprintln!("[agentdock] cannot write runtime file: {e}");
            return 1;
        }
        tokio::spawn(serve(listener, state.clone()));

        let limit = idle_limit();
        let mut idle_since: Option<Instant> = None;
        loop {
            tokio::select! {
                _ = tokio::time::sleep(Duration::from_millis(500)) => {}
                _ = stop_rx.changed() => break,
            }
            let busy = state.clients.load(Ordering::SeqCst) > 0
                || core.sessions.running_count() > 0
                // A phone must be able to reach the computer while remote is on.
                || core.remote.is_running()
                || core
                    .sessions
                    .active_observed_count(Duration::from_secs(600))
                    > 0;
            if busy {
                idle_since = None;
            } else if idle_since.get_or_insert_with(Instant::now).elapsed() >= limit {
                break;
            }
        }
        core.remote.shutdown();
        core.sessions.stop_all();
        paths::clear_runtime(&data_dir, std::process::id());
        0
    })
}

/// Take the data-directory lock. While another process holds it, wait up to a
/// few seconds: the holder may be a supervisor that is just shutting down (it
/// clears its runtime file before the process ends) — e.g. when an outdated one
/// is replaced. Gives up as soon as a live supervisor answers.
fn acquire_ownership(data_dir: &Path) -> std::io::Result<Option<paths::InstanceLock>> {
    let t0 = Instant::now();
    loop {
        if let Some(l) = paths::try_lock_instance(data_dir)? {
            return Ok(Some(l));
        }
        if runtime_alive(data_dir).is_some() || t0.elapsed() >= Duration::from_secs(5) {
            return Ok(None);
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// Start a supervisor for `data_dir` unless one is already running, and
/// return its connection info. A supervisor of a different version without
/// running sessions is replaced.
pub fn ensure_running(
    exe: &Path,
    data_dir: &Path,
    timeout: Duration,
) -> Result<RuntimeInfo, String> {
    if let Some((info, pong)) = runtime_alive(data_dir) {
        let same_version =
            pong.get("version").and_then(|v| v.as_str()) == Some(env!("CARGO_PKG_VERSION"));
        let running = pong
            .get("running_sessions")
            .and_then(|v| v.as_u64())
            .unwrap_or(0);
        if same_version || running > 0 {
            return Ok(info);
        }
        let _ = crate::rpc::call_once(
            &info,
            "gui",
            "shutdown",
            serde_json::json!({"stop_sessions": false}),
            Duration::from_secs(5),
        );
        let t0 = Instant::now();
        while runtime_alive(data_dir).is_some() && t0.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(100));
        }
    }
    spawn_detached(exe, data_dir)?;
    let t0 = Instant::now();
    while t0.elapsed() < timeout {
        if let Some((info, _)) = runtime_alive(data_dir) {
            return Ok(info);
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    Err("supervisor did not start in time".into())
}

fn spawn_detached(exe: &Path, data_dir: &Path) -> Result<(), String> {
    let mut cmd = Command::new(exe);
    cmd.arg("--supervisor")
        .arg("--data-dir")
        .arg(data_dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        const CREATE_BREAKAWAY_FROM_JOB: u32 = 0x0100_0000;
        // Leave the GUI's job object (if allowed) so closing the GUI does not kill sessions.
        cmd.creation_flags(CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP | CREATE_BREAKAWAY_FROM_JOB);
        if cmd.spawn().is_ok() {
            return Ok(());
        }
        cmd.creation_flags(CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP);
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    cmd.spawn()
        .map(|_| ())
        .map_err(|e| format!("cannot start supervisor: {e}"))
}
