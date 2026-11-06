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
/// Held (OS file lock) by the one supervisor that owns a data directory.
pub const LOCK_FILE: &str = "supervisor.lock";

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

/// Create the AgentDock data directory if needed and, on Unix, restrict it to
/// the owner (0700). Missing parent directories are created with the default
/// mode and existing parents are never changed; only `dir` itself (AgentDock's
/// own folder) is created / re-moded as 0700. No-op for permissions on Windows,
/// where the folder lives in the user's own %APPDATA%.
pub fn ensure_private_dir(dir: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
        if let Some(parent) = dir.parent().filter(|p| !p.as_os_str().is_empty()) {
            std::fs::create_dir_all(parent)?;
        }
        match std::fs::DirBuilder::new().mode(0o700).create(dir) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists && dir.is_dir() => {}
            Err(e) => return Err(e),
        }
        // Created with 0700 & !umask, or pre-existing with a wider mode: set exactly 0700.
        if std::fs::metadata(dir)?.permissions().mode() & 0o777 != 0o700 {
            std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
        }
        Ok(())
    }
    #[cfg(not(unix))]
    {
        std::fs::create_dir_all(dir)
    }
}

/// Create a new, not yet existing temp file next to the runtime file. On Unix it
/// is created with mode 0600 (`O_CREAT|O_EXCL`), so the token is never readable
/// by others, not even between creation and the write.
fn create_runtime_tmp(dir: &Path) -> std::io::Result<(PathBuf, std::fs::File)> {
    use std::sync::atomic::{AtomicU32, Ordering};
    static SEQ: AtomicU32 = AtomicU32::new(0);
    loop {
        let tmp = dir.join(format!(
            "{RUNTIME_FILE}.{}.{}.tmp",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        match opts.open(&tmp) {
            Ok(f) => return Ok((tmp, f)),
            // Left over by a crashed process with a reused pid: pick another name.
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
}

/// Atomic write (temp file + rename). On Unix the data directory is 0700 and the
/// temp file — and therefore `supervisor.json`, which the rename replaces with the
/// temp file's inode — is 0600 from the moment it is created. A pre-existing
/// `supervisor.json` with a wider mode is replaced, not modified.
pub fn write_runtime(dir: &Path, info: &RuntimeInfo) -> std::io::Result<()> {
    use std::io::Write;
    ensure_private_dir(dir)?;
    let (tmp, mut f) = create_runtime_tmp(dir)?;
    let result = (|| {
        #[cfg(unix)]
        {
            // umask can only remove bits; make sure it is exactly 0600.
            use std::os::unix::fs::PermissionsExt;
            f.set_permissions(std::fs::Permissions::from_mode(0o600))?;
        }
        f.write_all(&serde_json::to_vec_pretty(info).expect("serializable"))?;
        f.sync_all()?;
        drop(f);
        std::fs::rename(&tmp, runtime_path(dir))
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

/// Exclusive ownership of a data directory by one supervisor process.
///
/// An OS file lock (`flock` on Unix, `LockFileEx` on Windows) on
/// `supervisor.lock`, held for the lifetime of the returned value. The OS
/// releases it when the process ends — also on a crash or kill — so a lock
/// is never stale; the file itself may stay on disk and is simply reused.
pub struct InstanceLock {
    _file: std::fs::File,
}

/// Try to become the owner of `dir` (which must exist). `Ok(None)` = another
/// process holds it.
pub fn try_lock_instance(dir: &Path) -> std::io::Result<Option<InstanceLock>> {
    let mut opts = std::fs::OpenOptions::new();
    opts.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let file = opts.open(dir.join(LOCK_FILE))?;
    match file.try_lock() {
        Ok(()) => Ok(Some(InstanceLock { _file: file })),
        Err(std::fs::TryLockError::WouldBlock) => Ok(None),
        Err(std::fs::TryLockError::Error(e)) => Err(e),
    }
}

/// Remove the runtime file only if it still belongs to `pid`.
pub fn clear_runtime(dir: &Path, pid: u32) {
    if read_runtime(dir).is_some_and(|r| r.pid == pid) {
        let _ = std::fs::remove_file(runtime_path(dir));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info(pid: u32) -> RuntimeInfo {
        RuntimeInfo {
            pid,
            port: 4242,
            token: "a".repeat(64),
            version: "test".into(),
            started_at: "2026-11-06T00:00:00Z".into(),
        }
    }

    fn tmp_base() -> PathBuf {
        let d = std::env::temp_dir().join(format!("agentdock-paths-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn leftovers(dir: &Path) -> Vec<String> {
        std::fs::read_dir(dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.ends_with(".tmp"))
            .collect()
    }

    #[test]
    fn instance_lock_is_exclusive_and_released_on_drop() {
        let dir = tmp_base();
        let first = try_lock_instance(&dir).unwrap();
        assert!(first.is_some());
        // A second open file description (as another process would use) is refused.
        assert!(try_lock_instance(&dir).unwrap().is_none());
        drop(first);
        assert!(
            try_lock_instance(&dir).unwrap().is_some(),
            "released on drop"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn write_and_replace_runtime_file() {
        let base = tmp_base();
        let dir = base.join("new").join(APP_IDENTIFIER);
        write_runtime(&dir, &info(1)).unwrap();
        assert_eq!(read_runtime(&dir), Some(info(1)));
        write_runtime(&dir, &info(2)).unwrap();
        assert_eq!(read_runtime(&dir), Some(info(2)));
        assert!(leftovers(&dir).is_empty());
        clear_runtime(&dir, 1); // not ours: kept
        assert!(read_runtime(&dir).is_some());
        clear_runtime(&dir, 2);
        assert!(read_runtime(&dir).is_none());
        let _ = std::fs::remove_dir_all(base);
    }

    #[cfg(unix)]
    #[test]
    fn unix_runtime_permissions() {
        use std::os::unix::fs::PermissionsExt;
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        let base = tmp_base();
        std::fs::set_permissions(&base, std::fs::Permissions::from_mode(0o755)).unwrap();

        // Fresh directory (with a missing intermediate parent).
        let parent = base.join("share");
        let dir = parent.join(APP_IDENTIFIER);
        write_runtime(&dir, &info(1)).unwrap();
        assert_eq!(mode(&dir), 0o700);
        assert_eq!(mode(&runtime_path(&dir)), 0o600);
        assert_eq!(mode(&base), 0o755, "existing parent untouched");

        // Existing, too open directory and runtime file from an older version.
        let old = base.join("old");
        std::fs::create_dir(&old).unwrap();
        std::fs::set_permissions(&old, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::write(runtime_path(&old), "{}").unwrap();
        std::fs::set_permissions(runtime_path(&old), std::fs::Permissions::from_mode(0o644))
            .unwrap();
        // A stale temp file with our pid/sequence name must not be reused or block us.
        std::fs::write(
            old.join(format!("{RUNTIME_FILE}.{}.0.tmp", std::process::id())),
            "x",
        )
        .unwrap();
        write_runtime(&old, &info(3)).unwrap();
        assert_eq!(mode(&old), 0o700);
        assert_eq!(mode(&runtime_path(&old)), 0o600);
        assert_eq!(read_runtime(&old), Some(info(3)));
        assert_eq!(mode(&base), 0o755);

        // Temp file is 0600 from creation.
        let (tmp, f) = create_runtime_tmp(&old).unwrap();
        let m = f.metadata().unwrap().permissions().mode();
        assert_eq!(m & 0o077, 0, "no group/other bits at creation: {m:o}");
        drop(f);
        std::fs::remove_file(tmp).unwrap();

        // A non-directory at the data dir path is an error, not silently replaced.
        let file = base.join("file");
        std::fs::write(&file, "x").unwrap();
        assert!(write_runtime(&file, &info(4)).is_err());
        let _ = std::fs::remove_dir_all(base);
    }
}
