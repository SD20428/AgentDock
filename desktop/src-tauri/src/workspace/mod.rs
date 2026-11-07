//! WorkspaceManager: projects, WSL environment detection, Git info and
//! worktrees (see `git` for the exact, non-destructive Git operations).
//!
//! Unregistering a project never deletes anything on disk.

pub mod fs_browse;
pub mod git;
pub mod git_ops;

use std::path::Path;
use std::process::Command;
use std::sync::Arc;

use serde::Serialize;

use crate::adapters::shell::{is_windows_path, windows_to_wsl_path};

/// A path the host can open directly (Windows path on Windows, absolute POSIX
/// path elsewhere). WSL-internal paths (`/home/...` on Windows) are not.
pub fn is_host_path(p: &str) -> bool {
    if cfg!(windows) {
        is_windows_path(p)
    } else {
        p.starts_with('/')
    }
}
use crate::storage::{Project, StorageManager};

/// Command that does not flash a console window on Windows.
pub fn hidden_command(program: &str) -> Command {
    #[allow(unused_mut)]
    let mut c = Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    c
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct WslStatus {
    pub installed: bool,
    pub distros: Vec<String>,
    pub default_distro: Option<String>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct GitInfo {
    pub branch: Option<String>,
    pub changed_files: usize,
    pub is_linked_worktree: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct ProjectInfo {
    #[serde(flatten)]
    pub project: Project,
    pub path_exists: Option<bool>,
    pub wsl_path: Option<String>,
    pub git: Option<GitInfo>,
}

/// Decode `wsl.exe` output, which is UTF-16LE unless WSL_UTF8=1 is honoured.
pub fn decode_wsl_output(bytes: &[u8]) -> String {
    let looks_utf16 = bytes.len() >= 2
        && bytes.iter().skip(1).step_by(2).filter(|b| **b == 0).count() * 2 >= bytes.len() / 2;
    let s = if looks_utf16 {
        let units: Vec<u16> = bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| u16::from_le_bytes(*c))
            .collect();
        String::from_utf16_lossy(&units)
    } else {
        String::from_utf8_lossy(bytes).into_owned()
    };
    s.replace(['\u{feff}', '\0'], "")
}

pub fn parse_distro_list(text: &str) -> Vec<String> {
    text.lines()
        .map(|l| l.trim())
        .filter(|l| !l.is_empty())
        .map(|l| l.to_string())
        .collect()
}

pub struct WorkspaceManager {
    storage: Arc<StorageManager>,
}

impl WorkspaceManager {
    pub fn new(storage: Arc<StorageManager>) -> Self {
        Self { storage }
    }

    pub fn detect_wsl() -> WslStatus {
        if !cfg!(windows) {
            return WslStatus {
                installed: false,
                distros: vec![],
                default_distro: None,
                error: Some("WSL is only available on Windows".into()),
            };
        }
        if !crate::core::process::program_on_path("wsl") {
            return WslStatus {
                installed: false,
                distros: vec![],
                default_distro: None,
                error: Some("wsl.exe를 찾을 수 없습니다 (WSL 미설치)".into()),
            };
        }
        let out = hidden_command("wsl.exe")
            .env("WSL_UTF8", "1")
            .args(["--list", "--quiet"])
            .output();
        match out {
            Err(e) => WslStatus {
                installed: false,
                distros: vec![],
                default_distro: None,
                error: Some(e.to_string()),
            },
            Ok(o) if !o.status.success() => WslStatus {
                installed: true,
                distros: vec![],
                default_distro: None,
                error: Some(
                    decode_wsl_output(&o.stdout)
                        .trim()
                        .chars()
                        .take(300)
                        .collect(),
                ),
            },
            Ok(o) => {
                let distros = parse_distro_list(&decode_wsl_output(&o.stdout));
                // `wsl --list --quiet` prints the default distribution first.
                WslStatus {
                    installed: true,
                    default_distro: distros.first().cloned(),
                    distros,
                    error: None,
                }
            }
        }
    }

    pub fn git_info(path: &str) -> Option<GitInfo> {
        if !Path::new(path).is_dir() {
            return None;
        }
        let run = |args: &[&str]| -> Option<String> {
            let o = hidden_command("git")
                .arg("-C")
                .arg(path)
                .args(args)
                .output()
                .ok()?;
            o.status
                .success()
                .then(|| String::from_utf8_lossy(&o.stdout).trim().to_string())
        };
        let git_dir = run(&["rev-parse", "--git-dir"])?;
        let common = run(&["rev-parse", "--git-common-dir"]).unwrap_or_else(|| git_dir.clone());
        let branch = run(&["rev-parse", "--abbrev-ref", "HEAD"]);
        let changed = run(&["status", "--porcelain"])
            .map(|s| s.lines().filter(|l| !l.trim().is_empty()).count())
            .unwrap_or(0);
        Some(GitInfo {
            branch,
            changed_files: changed,
            is_linked_worktree: git_dir != common,
        })
    }

    pub fn register(
        &self,
        name: &str,
        path: &str,
        environment: &str,
        wsl_distro: Option<String>,
    ) -> Result<Project, String> {
        let name = name.trim();
        let path = path.trim();
        if name.is_empty() || name.len() > 80 {
            return Err("프로젝트 이름은 1~80자여야 합니다".into());
        }
        if path.is_empty() || path.len() > 1024 {
            return Err("프로젝트 경로가 올바르지 않습니다".into());
        }
        match environment {
            "windows" => {
                if !Path::new(path).is_dir() {
                    return Err(format!("폴더가 존재하지 않습니다: {path}"));
                }
            }
            "wsl" => {
                if is_windows_path(path) && !Path::new(path).is_dir() {
                    return Err(format!("폴더가 존재하지 않습니다: {path}"));
                }
                if !is_windows_path(path) && !path.starts_with('/') {
                    return Err("WSL 경로는 /로 시작해야 합니다".into());
                }
            }
            other => return Err(format!("unknown environment '{other}'")),
        }
        if self
            .storage
            .list_projects()
            .map_err(|e| e.to_string())?
            .iter()
            .any(|p| p.path.eq_ignore_ascii_case(path) && p.environment == environment)
        {
            return Err("이미 등록된 프로젝트 경로입니다".into());
        }
        let p = Project {
            id: uuid::Uuid::new_v4().to_string(),
            name: name.to_string(),
            path: path.to_string(),
            environment: environment.to_string(),
            wsl_distro: if environment == "wsl" {
                wsl_distro.filter(|d| !d.is_empty())
            } else {
                None
            },
            created_at: crate::core::event::now_rfc3339(),
            config: Default::default(),
        };
        self.storage.insert_project(&p).map_err(|e| e.to_string())?;
        Ok(p)
    }

    pub fn list(&self, with_git: bool) -> Result<Vec<ProjectInfo>, String> {
        let projects = self.storage.list_projects().map_err(|e| e.to_string())?;
        Ok(projects
            .into_iter()
            .map(|p| {
                let host_path = is_host_path(&p.path);
                ProjectInfo {
                    path_exists: host_path.then(|| Path::new(&p.path).is_dir()),
                    wsl_path: if p.environment == "wsl" {
                        windows_to_wsl_path(&p.path).or_else(|| Some(p.path.clone()))
                    } else {
                        None
                    },
                    git: if with_git && host_path {
                        Self::git_info(&p.path)
                    } else {
                        None
                    },
                    project: p,
                }
            })
            .collect())
    }

    pub fn get(&self, id: &str) -> Option<Project> {
        self.storage
            .list_projects()
            .ok()?
            .into_iter()
            .find(|p| p.id == id)
    }

    /// Project whose folder can be used for Git operations from this host.
    pub fn git_project(&self, id: &str) -> Result<Project, String> {
        let p = self.get(id).ok_or("프로젝트를 찾을 수 없습니다")?;
        if !is_host_path(&p.path) {
            return Err(
                "WSL 내부 경로 프로젝트의 Git/Worktree 기능은 아직 지원하지 않습니다 (Windows 경로로 등록하세요)"
                    .into(),
            );
        }
        if !Path::new(&p.path).is_dir() {
            return Err(format!("폴더가 존재하지 않습니다: {}", p.path));
        }
        Ok(p)
    }

    /// Unregister only. The folder on disk is never touched.
    pub fn unregister(&self, id: &str) -> Result<bool, String> {
        self.storage.delete_project(id).map_err(|e| e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decode_utf16_and_utf8() {
        let utf16: Vec<u8> = "Ubuntu\r\nDebian\r\n"
            .encode_utf16()
            .flat_map(|u| u.to_le_bytes())
            .collect();
        assert_eq!(
            parse_distro_list(&decode_wsl_output(&utf16)),
            vec!["Ubuntu", "Debian"]
        );
        assert_eq!(
            parse_distro_list(&decode_wsl_output(b"Ubuntu\n")),
            vec!["Ubuntu"]
        );
    }

    #[test]
    fn register_validates() {
        let storage = Arc::new(StorageManager::open_in_memory().unwrap());
        let w = WorkspaceManager::new(storage);
        let dir = std::env::temp_dir();
        let dir = dir.to_str().unwrap();
        let p = w.register("tmp", dir, "windows", None).unwrap();
        assert!(
            w.register("tmp2", dir, "windows", None).is_err(),
            "duplicate path"
        );
        assert!(w.register("x", "Z:\\nope\\nope", "windows", None).is_err());
        assert!(w.register("x", "relative/linux", "wsl", None).is_err());
        assert!(w
            .register("lin", "/home/me/p", "wsl", Some("Ubuntu".into()))
            .is_ok());
        assert_eq!(w.list(false).unwrap().len(), 2);
        assert!(w.unregister(&p.id).unwrap());
        assert!(
            Path::new(dir).is_dir(),
            "unregister must not delete the folder"
        );
    }
}
