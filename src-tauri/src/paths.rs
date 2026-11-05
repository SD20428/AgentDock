//! Data directory and supervisor runtime file.
//!
//! The data dir matches Tauri's `app_data_dir()` for identifier
//! `dev.agentdock.app` so the GUI and the supervisor agree without Tauri.
//! `AGENTDOCK_DATA_DIR` overrides it (tests, portable use).

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

pub const APP_IDENTIFIER: &str = "dev.agentdock.app";
pub const RUNTIME_FILE: &str = "supervisor.json";
pub const DB_FILE: &str = "agentdock.db";

pub fn data_dir() -> PathBuf {
    if let Some(d) = std::env::var_os("AGENTDOCK_DATA_DIR") {
        return PathBuf::from(d);
    }
    let base = if cfg!(windows) {
        std::env::var_os("APPDATA").map(PathBuf::from)
    } else if cfg!(target_os = "macos") {
        std::env::var_os("HOME").map(|h| PathBuf::from(h).join("Library/Application Support"))
    } else {
        std::env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))
    };
    base.unwrap_or_else(std::env::temp_dir).join(APP_IDENTIFIER)
}

/// Connection info published by a running supervisor.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RuntimeInfo {
    pub pid: u32,
    pub port: u16,
    pub token: String,
    pub version: String,
    pub started_at: String,
}

pub fn runtime_path(dir: &Path) -> PathBuf {
    dir.join(RUNTIME_FILE)
}

pub fn read_runtime(dir: &Path) -> Option<RuntimeInfo> {
    let text = std::fs::read_to_string(runtime_path(dir)).ok()?;
    serde_json::from_str(&text).ok()
}

/// Atomic write (temp file + rename).
pub fn write_runtime(dir: &Path, info: &RuntimeInfo) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    let tmp = dir.join(format!("{RUNTIME_FILE}.{}.tmp", std::process::id()));
    std::fs::write(&tmp, serde_json::to_vec_pretty(info).expect("serializable"))?;
    std::fs::rename(&tmp, runtime_path(dir))
}

/// Remove the runtime file only if it still belongs to `pid`.
pub fn clear_runtime(dir: &Path, pid: u32) {
    if read_runtime(dir).is_some_and(|r| r.pid == pid) {
        let _ = std::fs::remove_file(runtime_path(dir));
    }
}
