//! Folder / file browsing for path fields (read-only): list a folder, check a
//! path, search below a folder (bounded), on the host or inside a WSL distro.
//!
//! A location is `{env, distro, path}`: `host` paths are native paths; `wsl`
//! paths are Linux paths of that distro. On Windows a WSL path is read through
//! `\\wsl.localhost\<distro>\…` (the distro must exist; nothing is started or
//! installed by browsing beyond what Windows does for that share); on Linux
//! the app runs inside the distro, so the path is used directly. Results keep
//! the location's own convention so the caller stores environment + distro +
//! path, never a converted string. Nothing is executed, written or installed.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(default)]
pub struct Loc {
    /// host | wsl
    pub env: String,
    pub distro: Option<String>,
    pub path: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct Entry {
    pub name: String,
    pub path: String,
    /// dir | file | symlink_dir | symlink_file | other
    pub kind: String,
    pub size: Option<u64>,
    pub hidden: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct Listing {
    pub loc: Loc,
    pub parent: Option<String>,
    pub entries: Vec<Entry>,
    pub truncated: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct PathCheck {
    pub loc: Loc,
    pub exists: bool,
    /// dir | file | none
    pub kind: String,
    pub readable: bool,
    pub symlink: bool,
    pub git_root: Option<String>,
    /// not_found | permission_denied | invalid | None
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct SearchResult {
    pub loc: Loc,
    pub query: String,
    pub results: Vec<Entry>,
    pub scanned: u64,
    pub truncated: bool,
    /// results | entries | time | None (complete)
    pub stopped_by: Option<String>,
    pub skipped_dirs: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Root {
    pub label: String,
    pub path: String,
}

const MAX_LIST: usize = 3000;
const SKIP_DIRS: [&str; 5] = [".git", "node_modules", "target", ".venv", "__pycache__"];

fn valid_distro(d: &str) -> bool {
    !d.is_empty()
        && d.len() <= 64
        && d.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

fn is_wsl(loc: &Loc) -> bool {
    loc.env == "wsl"
}

/// Native path to read `loc` on this computer.
pub fn native(loc: &Loc) -> Result<PathBuf, String> {
    let p = loc.path.trim();
    if p.is_empty() || p.contains('\0') {
        return Err("경로가 비어 있습니다".into());
    }
    match loc.env.as_str() {
        "host" | "windows" | "" => Ok(PathBuf::from(p)),
        "wsl" => {
            if !p.starts_with('/') {
                return Err("WSL 경로는 /로 시작해야 합니다".into());
            }
            if cfg!(windows) {
                let d = loc.distro.as_deref().unwrap_or("");
                if !valid_distro(d) {
                    return Err("WSL 배포판을 선택하세요".into());
                }
                Ok(PathBuf::from(format!(
                    r"\\wsl.localhost\{d}{}",
                    p.replace('/', "\\")
                )))
            } else {
                Ok(PathBuf::from(p))
            }
        }
        other => Err(format!("알 수 없는 환경: {other}")),
    }
}

fn join(loc: &Loc, name: &str) -> String {
    if is_wsl(loc) || !cfg!(windows) {
        format!("{}/{}", loc.path.trim_end_matches('/'), name)
    } else {
        Path::new(&loc.path).join(name).display().to_string()
    }
}

fn parent(loc: &Loc) -> Option<String> {
    if is_wsl(loc) || !cfg!(windows) {
        let t = loc.path.trim_end_matches('/');
        if t.is_empty() {
            return None;
        }
        let i = t.rfind('/')?;
        Some(if i == 0 {
            "/".into()
        } else {
            t[..i].to_string()
        })
    } else {
        Path::new(&loc.path)
            .parent()
            .map(|p| p.display().to_string())
            .filter(|p| !p.is_empty())
    }
}

fn io_code(e: &std::io::Error) -> &'static str {
    match e.kind() {
        std::io::ErrorKind::NotFound => "not_found",
        std::io::ErrorKind::PermissionDenied => "permission_denied",
        _ => "io_error",
    }
}

fn io_msg(e: &std::io::Error) -> String {
    match io_code(e) {
        "not_found" => "경로가 없습니다".into(),
        "permission_denied" => "접근 권한이 없습니다".into(),
        _ => format!("읽을 수 없습니다: {e}"),
    }
}

fn entry(loc: &Loc, de: &std::fs::DirEntry) -> Option<Entry> {
    let name = de.file_name().to_string_lossy().into_owned();
    let lmeta = de.path().symlink_metadata().ok()?;
    let (kind, size) = if lmeta.file_type().is_symlink() {
        match std::fs::metadata(de.path()) {
            Ok(m) if m.is_dir() => ("symlink_dir", None),
            Ok(m) => ("symlink_file", Some(m.len())),
            Err(_) => ("other", None),
        }
    } else if lmeta.is_dir() {
        ("dir", None)
    } else if lmeta.is_file() {
        ("file", Some(lmeta.len()))
    } else {
        ("other", None)
    };
    Some(Entry {
        hidden: name.starts_with('.'),
        path: join(loc, &name),
        name,
        kind: kind.into(),
        size,
    })
}

/// Folder contents (folders first). `files: false` lists folders only;
/// `exts` (lowercase, without dot) limits the files shown.
pub fn list(loc: &Loc, files: bool, exts: &[String]) -> Result<Listing, String> {
    let dir = native(loc)?;
    let rd = std::fs::read_dir(&dir).map_err(|e| io_msg(&e))?;
    let mut entries = vec![];
    let mut truncated = false;
    for de in rd.flatten() {
        if entries.len() >= MAX_LIST {
            truncated = true;
            break;
        }
        let Some(e) = entry(loc, &de) else { continue };
        let is_dir = e.kind == "dir" || e.kind == "symlink_dir";
        if !is_dir {
            if !files {
                continue;
            }
            if !exts.is_empty() {
                let ext = Path::new(&e.name)
                    .extension()
                    .map(|x| x.to_string_lossy().to_lowercase())
                    .unwrap_or_default();
                if !exts.contains(&ext) {
                    continue;
                }
            }
        }
        entries.push(e);
    }
    entries.sort_by(|a, b| {
        let da = a.kind.ends_with("dir");
        let db = b.kind.ends_with("dir");
        db.cmp(&da)
            .then(a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    Ok(Listing {
        parent: parent(loc),
        loc: loc.clone(),
        entries,
        truncated,
    })
}

/// Exists / kind / readable / Git, in the location's own environment.
pub fn check(loc: &Loc) -> PathCheck {
    let mut out = PathCheck {
        loc: loc.clone(),
        exists: false,
        kind: "none".into(),
        readable: false,
        symlink: false,
        git_root: None,
        error: None,
    };
    let p = match native(loc) {
        Ok(p) => p,
        Err(e) => {
            out.error = Some(format!("invalid: {e}"));
            return out;
        }
    };
    match std::fs::symlink_metadata(&p) {
        Ok(m) => out.symlink = m.file_type().is_symlink(),
        Err(e) => {
            out.error = Some(io_code(&e).into());
            return out;
        }
    }
    match std::fs::metadata(&p) {
        Ok(m) => {
            out.exists = true;
            out.kind = if m.is_dir() { "dir" } else { "file" }.into();
            out.readable = if m.is_dir() {
                std::fs::read_dir(&p).is_ok()
            } else {
                std::fs::File::open(&p).is_ok()
            };
            if !out.readable {
                out.error = Some("permission_denied".into());
            }
        }
        Err(e) => {
            out.error = Some(io_code(&e).into());
            return out;
        }
    }
    if out.kind == "dir" && out.readable {
        // Git is asked on the same path the location names (WSL share on Windows).
        if let Ok(top) = super::git::toplevel(&p) {
            out.git_root = Some(top.display().to_string());
        }
    }
    out
}

/// Names containing `query` (case-insensitive) below `loc`, breadth-first,
/// bounded by results, scanned entries, depth and time. Never the whole disk
/// by default: the start is the folder the user is in.
pub fn search(
    loc: &Loc,
    query: &str,
    files: bool,
    max_results: usize,
    max_secs: u64,
) -> Result<SearchResult, String> {
    let q = query.trim().to_lowercase();
    if q.chars().count() < 2 {
        return Err("검색어는 2자 이상입니다".into());
    }
    let max_results = max_results.clamp(1, 500);
    let deadline = Instant::now() + Duration::from_secs(max_secs.clamp(1, 20));
    const MAX_ENTRIES: u64 = 50_000;
    const MAX_DEPTH: usize = 12;
    let mut out = SearchResult {
        loc: loc.clone(),
        query: query.to_string(),
        results: vec![],
        scanned: 0,
        truncated: false,
        stopped_by: None,
        skipped_dirs: SKIP_DIRS.iter().map(|s| s.to_string()).collect(),
    };
    native(loc)?;
    let mut queue: std::collections::VecDeque<(Loc, usize)> = [(loc.clone(), 0)].into();
    while let Some((dir, depth)) = queue.pop_front() {
        let Ok(rd) = std::fs::read_dir(native(&dir)?) else {
            continue;
        };
        for de in rd.flatten() {
            out.scanned += 1;
            if out.scanned >= MAX_ENTRIES {
                out.stopped_by = Some("entries".into());
            } else if Instant::now() > deadline {
                out.stopped_by = Some("time".into());
            }
            if out.stopped_by.is_some() {
                out.truncated = true;
                return Ok(out);
            }
            let Some(e) = entry(&dir, &de) else { continue };
            let is_dir = e.kind == "dir";
            if (files || is_dir || e.kind == "symlink_dir") && e.name.to_lowercase().contains(&q) {
                out.results.push(e.clone());
                if out.results.len() >= max_results {
                    out.truncated = true;
                    out.stopped_by = Some("results".into());
                    return Ok(out);
                }
            }
            // Symlinked folders are not followed (cycles, other disks).
            if is_dir && depth < MAX_DEPTH && !SKIP_DIRS.contains(&e.name.as_str()) {
                queue.push_back((
                    Loc {
                        env: dir.env.clone(),
                        distro: dir.distro.clone(),
                        path: e.path.clone(),
                    },
                    depth + 1,
                ));
            }
        }
    }
    Ok(out)
}

/// Starting points for the environment.
pub fn roots(env: &str, distro: Option<&str>) -> Vec<Root> {
    let mut out = vec![];
    if env == "wsl" {
        out.push(Root {
            label: format!("{} /", distro.unwrap_or("WSL")),
            path: "/".into(),
        });
        out.push(Root {
            label: "/home".into(),
            path: "/home".into(),
        });
        out.push(Root {
            label: "/mnt (Windows 드라이브)".into(),
            path: "/mnt".into(),
        });
        return out;
    }
    if cfg!(windows) {
        if let Some(h) = std::env::var_os("USERPROFILE") {
            out.push(Root {
                label: "내 폴더".into(),
                path: PathBuf::from(h).display().to_string(),
            });
        }
        for c in b'A'..=b'Z' {
            let d = format!("{}:\\", c as char);
            if Path::new(&d).exists() {
                out.push(Root {
                    label: format!("{}: 드라이브", c as char),
                    path: d,
                });
            }
        }
    } else {
        if let Some(h) = std::env::var_os("HOME") {
            out.push(Root {
                label: "내 폴더".into(),
                path: PathBuf::from(h).display().to_string(),
            });
        }
        out.push(Root {
            label: "/".into(),
            path: "/".into(),
        });
    }
    out
}

/// Recently used and favourite locations (`settings['paths']`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(default)]
pub struct SavedPaths {
    pub recent: Vec<SavedPath>,
    pub favorites: Vec<SavedPath>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(default)]
pub struct SavedPath {
    pub loc: Loc,
    /// dir | file
    pub kind: String,
    pub at: String,
}

impl SavedPaths {
    pub fn touch(&mut self, loc: Loc, kind: &str) {
        self.recent.retain(|p| p.loc != loc);
        self.recent.insert(
            0,
            SavedPath {
                loc,
                kind: kind.into(),
                at: crate::core::event::now_rfc3339(),
            },
        );
        self.recent.truncate(20);
    }

    pub fn favorite(&mut self, loc: Loc, kind: &str, on: bool) {
        self.favorites.retain(|p| p.loc != loc);
        if on {
            self.favorites.push(SavedPath {
                loc,
                kind: kind.into(),
                at: crate::core::event::now_rfc3339(),
            });
            self.favorites.truncate(50);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn list_check_search_and_saved() {
        let base = std::env::temp_dir().join(format!("agentdock-fs-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(base.join("한글 폴더/sub")).unwrap();
        std::fs::write(base.join("한글 폴더/sub/train.log"), "x").unwrap();
        std::fs::write(base.join("a.md"), "x").unwrap();
        let loc = Loc {
            env: "host".into(),
            distro: None,
            path: base.display().to_string(),
        };
        let l = list(&loc, true, &[]).unwrap();
        assert_eq!(l.entries[0].kind, "dir", "folders first");
        assert!(l.entries.iter().any(|e| e.name == "a.md"));
        assert!(list(&loc, false, &[])
            .unwrap()
            .entries
            .iter()
            .all(|e| e.kind == "dir"));
        assert!(list(&loc, true, &["log".into()])
            .unwrap()
            .entries
            .iter()
            .all(|e| e.kind == "dir"));
        let c = check(&loc);
        assert!(c.exists && c.readable && c.kind == "dir");
        let missing = Loc {
            path: base.join("nope").display().to_string(),
            ..loc.clone()
        };
        assert_eq!(check(&missing).error.as_deref(), Some("not_found"));
        assert!(list(&missing, true, &[]).is_err());
        let s = search(&loc, "train", true, 10, 5).unwrap();
        assert_eq!(s.results.len(), 1);
        assert!(s.results[0].path.ends_with("train.log"));
        assert!(search(&loc, "x", true, 10, 5).is_err(), "query too short");
        let mut sp = SavedPaths::default();
        sp.touch(loc.clone(), "dir");
        sp.touch(loc.clone(), "dir");
        assert_eq!(sp.recent.len(), 1);
        sp.favorite(loc.clone(), "dir", true);
        sp.favorite(loc, "dir", false);
        assert!(sp.favorites.is_empty());
        let w = Loc {
            env: "wsl".into(),
            distro: Some("Ubuntu".into()),
            path: "/home/me".into(),
        };
        assert_eq!(parent(&w).as_deref(), Some("/home"));
        assert_eq!(join(&w, "x"), "/home/me/x");
        assert!(native(&Loc {
            env: "wsl".into(),
            distro: Some("Ubuntu".into()),
            path: "rel".into()
        })
        .is_err());
        std::fs::remove_dir_all(&base).ok();
    }
}
