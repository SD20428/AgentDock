//! Shell adapters: PowerShell, pwsh, CMD and WSL.
//!
//! Each adapter turns a user-level request (shell + optional command + cwd)
//! into a validated `SpawnRequest`. Only these known shells can be launched;
//! arbitrary executables are not accepted from the UI.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::core::process::{program_on_path, SpawnRequest};

pub const MAX_COMMAND_LEN: usize = 8 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ShellKind {
    /// Windows PowerShell 5.x (powershell.exe)
    #[default]
    Powershell,
    /// PowerShell 7+ (pwsh)
    Pwsh,
    /// Windows Command Prompt
    Cmd,
    /// A WSL distribution (default distribution when `distro` is None)
    Wsl { distro: Option<String> },
    /// POSIX shell on Linux/macOS hosts
    Posix,
    /// A program AgentDock does not start itself (observed sessions, e.g. Claude Code).
    External { label: String },
}

impl ShellKind {
    pub fn label(&self) -> String {
        match self {
            ShellKind::Powershell => "PowerShell".into(),
            ShellKind::Pwsh => "PowerShell 7".into(),
            ShellKind::Cmd => "CMD".into(),
            ShellKind::Wsl { distro: Some(d) } => format!("WSL · {d}"),
            ShellKind::Wsl { distro: None } => "WSL".into(),
            ShellKind::Posix => "Shell".into(),
            ShellKind::External { label } => label.clone(),
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct ShellOption {
    pub shell: ShellKind,
    pub label: String,
    pub available: bool,
    pub note: Option<String>,
}

fn validate_command(cmd: &str) -> Result<(), String> {
    if cmd.len() > MAX_COMMAND_LEN {
        return Err(format!("command is longer than {MAX_COMMAND_LEN} bytes"));
    }
    if cmd.contains('\0') {
        return Err("command must not contain NUL characters".into());
    }
    Ok(())
}

fn validate_distro(d: &str) -> Result<(), String> {
    if d.is_empty()
        || d.len() > 64
        || !d
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
    {
        return Err(format!("invalid WSL distribution name '{d}'"));
    }
    Ok(())
}

/// Build the spawn request for a shell session.
pub fn build_spawn(
    shell: &ShellKind,
    command: Option<&str>,
    cwd: Option<&str>,
    cols: u16,
    rows: u16,
    pipe: bool,
) -> Result<SpawnRequest, String> {
    let command = command.map(str::trim).filter(|c| !c.is_empty());
    if let Some(c) = command {
        validate_command(c)?;
    }
    let cwd = cwd.map(str::trim).filter(|c| !c.is_empty());

    let (program, args, host_cwd): (String, Vec<String>, Option<PathBuf>) = match shell {
        ShellKind::Powershell | ShellKind::Pwsh => {
            let program = if matches!(shell, ShellKind::Pwsh) {
                "pwsh.exe"
            } else {
                "powershell.exe"
            };
            let mut args = vec!["-NoLogo".to_string(), "-NoProfile".to_string()];
            if let Some(c) = command {
                args.push("-Command".into());
                // Pipes use the OEM code page by default; force UTF-8 output.
                args.push(if pipe {
                    format!("[Console]::OutputEncoding = [Text.Encoding]::UTF8; {c}")
                } else {
                    c.to_string()
                });
            }
            (program.into(), args, cwd.map(PathBuf::from))
        }
        ShellKind::Cmd => {
            let mut args = vec!["/D".to_string()];
            if let Some(c) = command {
                let c = if pipe {
                    format!("chcp 65001 >nul & {c}")
                } else {
                    c.to_string()
                };
                args.extend(["/S".into(), "/C".into(), c]);
            }
            ("cmd.exe".into(), args, cwd.map(PathBuf::from))
        }
        ShellKind::Wsl { distro } => {
            let mut args = Vec::new();
            if let Some(d) = distro {
                validate_distro(d)?;
                args.extend(["-d".to_string(), d.clone()]);
            }
            if let Some(dir) = cwd {
                // wsl.exe accepts both Windows and Linux paths for --cd.
                args.extend(["--cd".to_string(), dir.to_string()]);
            }
            if let Some(c) = command {
                args.extend(["-e".into(), "bash".into(), "-lc".into(), c.to_string()]);
            }
            ("wsl.exe".into(), args, None)
        }
        ShellKind::Posix => {
            let sh = std::env::var("SHELL").unwrap_or_else(|_| "/bin/sh".into());
            let mut args = Vec::new();
            if let Some(c) = command {
                args.extend(["-lc".to_string(), c.to_string()]);
            }
            (sh, args, cwd.map(PathBuf::from))
        }
        ShellKind::External { label } => {
            return Err(format!(
                "{label} sessions are observed, not started by AgentDock"
            ));
        }
    };

    if let Some(dir) = &host_cwd {
        if !dir.is_dir() {
            return Err(format!(
                "working directory does not exist: {}",
                dir.display()
            ));
        }
    }

    Ok(SpawnRequest {
        program,
        args,
        cwd: host_cwd,
        env: if pipe {
            vec![
                ("AGENTDOCK".into(), "1".into()),
                // Line-buffered, UTF-8 output from Python producers (training scripts).
                ("PYTHONUNBUFFERED".into(), "1".into()),
                ("PYTHONIOENCODING".into(), "utf-8".into()),
            ]
        } else {
            terminal_env(shell)
        },
        cols: cols.clamp(20, 500),
        rows: rows.clamp(5, 300),
        pipe,
    })
}

/// Environment of an interactive PTY session. The supervisor is usually started
/// from a desktop launcher without `TERM`: without it, POSIX shells and TUIs fall
/// back to a dumb terminal (no colours, `clear`/vim/less fail). The viewer is
/// xterm.js, so advertise xterm-256color + truecolor, and a UTF-8 locale when the
/// host has none (otherwise readline shows Korean input as escape sequences).
fn terminal_env(shell: &ShellKind) -> Vec<(String, String)> {
    let mut env = vec![("AGENTDOCK".to_string(), "1".to_string())];
    if matches!(shell, ShellKind::Posix) {
        env.push(("TERM".into(), "xterm-256color".into()));
        env.push(("COLORTERM".into(), "truecolor".into()));
        let has_locale = ["LC_ALL", "LC_CTYPE", "LANG"]
            .iter()
            .any(|k| std::env::var(k).is_ok_and(|v| !v.is_empty()));
        if !has_locale {
            env.push(("LANG".into(), "C.UTF-8".into()));
        }
    }
    env
}

/// Convert a Windows path to the path seen inside WSL (`C:\x\y` -> `/mnt/c/x/y`).
pub fn windows_to_wsl_path(p: &str) -> Option<String> {
    let bytes = p.as_bytes();
    if bytes.len() >= 2 && bytes[1] == b':' && bytes[0].is_ascii_alphabetic() {
        let drive = (bytes[0] as char).to_ascii_lowercase();
        let rest = p[2..].replace('\\', "/");
        let rest = rest.trim_end_matches('/');
        return Some(format!(
            "/mnt/{drive}{}",
            if rest.is_empty() { "" } else { rest }
        ));
    }
    None
}

/// Convert `/mnt/c/x` back to `C:\x`. Other Linux paths return None
/// (they live inside the distro file system).
pub fn wsl_to_windows_path(p: &str) -> Option<String> {
    let rest = p.strip_prefix("/mnt/")?;
    let mut it = rest.splitn(2, '/');
    let drive = it.next()?;
    if drive.len() != 1 || !drive.chars().all(|c| c.is_ascii_alphabetic()) {
        return None;
    }
    let tail = it.next().unwrap_or("").replace('/', "\\");
    Some(format!("{}:\\{}", drive.to_ascii_uppercase(), tail))
}

pub fn is_windows_path(p: &str) -> bool {
    windows_to_wsl_path(p).is_some() || p.starts_with("\\\\")
}

/// Shells that can be offered in the UI on this host.
pub fn available_shells(wsl_distros: &[String]) -> Vec<ShellOption> {
    let mut v = Vec::new();
    if cfg!(windows) {
        v.push(ShellOption {
            shell: ShellKind::Powershell,
            label: ShellKind::Powershell.label(),
            available: program_on_path("powershell"),
            note: None,
        });
        let pwsh = program_on_path("pwsh");
        v.push(ShellOption {
            shell: ShellKind::Pwsh,
            label: ShellKind::Pwsh.label(),
            available: pwsh,
            note: (!pwsh).then(|| "pwsh가 설치되어 있지 않습니다".into()),
        });
        v.push(ShellOption {
            shell: ShellKind::Cmd,
            label: ShellKind::Cmd.label(),
            available: program_on_path("cmd"),
            note: None,
        });
        for d in wsl_distros {
            let s = ShellKind::Wsl {
                distro: Some(d.clone()),
            };
            v.push(ShellOption {
                label: s.label(),
                shell: s,
                available: true,
                note: None,
            });
        }
    } else {
        v.push(ShellOption {
            shell: ShellKind::Posix,
            label: ShellKind::Posix.label(),
            available: true,
            note: None,
        });
    }
    v
}

pub fn path_exists(p: &str) -> bool {
    Path::new(p).exists()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn powershell_command() {
        let r = build_spawn(
            &ShellKind::Powershell,
            Some("Write-Output hi"),
            None,
            80,
            24,
            false,
        )
        .unwrap();
        assert_eq!(r.program, "powershell.exe");
        assert_eq!(
            r.args,
            vec!["-NoLogo", "-NoProfile", "-Command", "Write-Output hi"]
        );
        let r = build_spawn(&ShellKind::Powershell, Some("   "), None, 80, 24, false).unwrap();
        assert_eq!(
            r.args,
            vec!["-NoLogo", "-NoProfile"],
            "blank command => interactive"
        );
    }

    #[test]
    fn wsl_command() {
        let r = build_spawn(
            &ShellKind::Wsl {
                distro: Some("Ubuntu".into()),
            },
            Some("echo hi"),
            Some("/home/u"),
            80,
            24,
            false,
        )
        .unwrap();
        assert_eq!(r.program, "wsl.exe");
        assert_eq!(
            r.args,
            vec!["-d", "Ubuntu", "--cd", "/home/u", "-e", "bash", "-lc", "echo hi"]
        );
        assert!(r.cwd.is_none());
        assert!(build_spawn(
            &ShellKind::Wsl {
                distro: Some("bad name; rm".into())
            },
            None,
            None,
            80,
            24,
            false,
        )
        .is_err());
    }

    #[test]
    fn rejects_bad_input() {
        assert!(build_spawn(&ShellKind::Cmd, Some("a\0b"), None, 80, 24, false).is_err());
        let long = "x".repeat(MAX_COMMAND_LEN + 1);
        assert!(build_spawn(&ShellKind::Cmd, Some(&long), None, 80, 24, false).is_err());
        assert!(build_spawn(
            &ShellKind::Cmd,
            None,
            Some("Z:\\definitely\\missing\\dir"),
            80,
            24,
            false
        )
        .is_err());
    }

    #[test]
    fn posix_pty_advertises_terminal() {
        let r = build_spawn(&ShellKind::Posix, None, None, 80, 24, false).unwrap();
        assert!(r.args.is_empty(), "no command => interactive shell");
        assert!(r.env.contains(&("TERM".into(), "xterm-256color".into())));
        let r = build_spawn(&ShellKind::Posix, Some("true"), None, 80, 24, true).unwrap();
        assert!(
            !r.env.iter().any(|(k, _)| k == "TERM"),
            "pipes are not terminals"
        );
    }

    #[test]
    fn path_conversion() {
        assert_eq!(
            windows_to_wsl_path("C:\\Users\\me\\proj").as_deref(),
            Some("/mnt/c/Users/me/proj")
        );
        assert_eq!(windows_to_wsl_path("D:\\").as_deref(), Some("/mnt/d"));
        assert_eq!(windows_to_wsl_path("/home/me"), None);
        assert_eq!(
            wsl_to_windows_path("/mnt/c/Users/me").as_deref(),
            Some("C:\\Users\\me")
        );
        assert_eq!(wsl_to_windows_path("/home/me"), None);
        assert!(is_windows_path("C:\\x"));
        assert!(!is_windows_path("/usr/bin"));
    }
}
