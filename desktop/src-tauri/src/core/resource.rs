//! ResourceMonitor: real CPU / RAM measurements via `sysinfo`.
//!
//! System-wide numbers and per-session numbers are reported separately.
//! Per-session values are the sum over the session's process tree; they are
//! not expected to add up to the system total.

use std::collections::HashMap;
use std::sync::Mutex;

use serde::Serialize;
use sysinfo::{Pid, ProcessesToUpdate, System};

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct ProcessUsage {
    pub pid: u32,
    pub name: String,
    /// Share of the whole machine (0..=100), i.e. per-core usage / cpu_count.
    pub cpu_percent: f32,
    pub memory_bytes: u64,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct SessionUsage {
    pub session_id: String,
    pub root_pid: u32,
    pub process_count: usize,
    pub cpu_percent: f32,
    pub memory_bytes: u64,
    /// An AI CLI process found in the session's process tree (evidence for
    /// identifying what runs in a plain terminal).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ai_process: Option<AiProcess>,
    /// `wsl.exe` is part of the tree (the terminal entered WSL; processes
    /// inside the WSL VM are not visible from Windows).
    pub wsl: bool,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct AiProcess {
    /// claude_code | codex
    pub runtime: String,
    pub pid: u32,
    pub name: String,
}

/// What an executable / command line is, from its own name or package path
/// (never from window titles or output text).
pub fn classify_ai(name: &str, cmd: &[String]) -> Option<&'static str> {
    let n = name.to_ascii_lowercase();
    let n = n.trim_end_matches(".exe");
    match n {
        "claude" => return Some("claude_code"),
        "codex" => return Some("codex"),
        _ => {}
    }
    if matches!(n, "node" | "bun" | "deno") {
        let joined = cmd.join(" ").to_ascii_lowercase().replace('\\', "/");
        if joined.contains("@anthropic-ai/claude-code") || joined.contains("/claude-code/cli") {
            return Some("claude_code");
        }
        if joined.contains("@openai/codex") {
            return Some("codex");
        }
    }
    None
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct ResourceSample {
    pub timestamp: String,
    pub cpu_percent: f32,
    pub cpu_count: usize,
    pub memory_used_bytes: u64,
    pub memory_total_bytes: u64,
    /// AgentDock core process only (the WebView2 renderer runs in separate processes).
    pub app: Option<ProcessUsage>,
    pub sessions: Vec<SessionUsage>,
    pub top_processes: Vec<ProcessUsage>,
    pub warnings: Vec<String>,
}

pub struct ResourceMonitor {
    sys: Mutex<Option<System>>,
    pub init_error: Option<String>,
    pub cpu_warn_percent: f32,
    pub mem_warn_percent: f32,
}

impl Default for ResourceMonitor {
    fn default() -> Self {
        Self::new()
    }
}

impl ResourceMonitor {
    pub fn new() -> Self {
        match System::new() {
            Ok(mut sys) => {
                sys.refresh_cpu_usage();
                sys.refresh_memory();
                sys.refresh_processes(ProcessesToUpdate::All, true);
                Self {
                    sys: Mutex::new(Some(sys)),
                    init_error: None,
                    cpu_warn_percent: 90.0,
                    mem_warn_percent: 90.0,
                }
            }
            Err(e) => Self {
                sys: Mutex::new(None),
                init_error: Some(e.to_string()),
                cpu_warn_percent: 90.0,
                mem_warn_percent: 90.0,
            },
        }
    }

    pub fn host_name() -> Option<String> {
        System::host_name().ok()
    }

    /// Take one sample. Call periodically (CPU usage is a delta between refreshes).
    pub fn sample(&self, sessions: &[(String, u32)]) -> ResourceSample {
        let mut guard = self.sys.lock().unwrap();
        let Some(sys) = guard.as_mut() else {
            return ResourceSample {
                timestamp: crate::core::event::now_rfc3339(),
                cpu_percent: 0.0,
                cpu_count: 0,
                memory_used_bytes: 0,
                memory_total_bytes: 0,
                app: None,
                sessions: vec![],
                top_processes: vec![],
                warnings: vec![format!(
                    "resource monitoring unavailable: {}",
                    self.init_error.clone().unwrap_or_default()
                )],
            };
        };
        sys.refresh_cpu_usage();
        sys.refresh_memory();
        sys.refresh_processes(ProcessesToUpdate::All, true);

        let cpu_count = sys.cpus().len().max(1);
        let norm = |c: f32| (c / cpu_count as f32).clamp(0.0, 100.0);
        let usage = |pid: Pid| {
            sys.process(pid).map(|p| ProcessUsage {
                pid: pid.as_u32(),
                name: p.name().to_string_lossy().into_owned(),
                cpu_percent: norm(p.cpu_usage()),
                memory_bytes: p.memory(),
            })
        };

        let mut children: HashMap<Pid, Vec<Pid>> = HashMap::new();
        for (pid, p) in sys.processes() {
            if let Some(parent) = p.parent() {
                children.entry(parent).or_default().push(*pid);
            }
        }

        let session_usage: Vec<SessionUsage> = sessions
            .iter()
            .filter_map(|(sid, root)| {
                let root_pid = Pid::from_u32(*root);
                sys.process(root_pid)?;
                let mut stack = vec![root_pid];
                let mut seen = std::collections::HashSet::new();
                let (mut cpu, mut mem) = (0.0f32, 0u64);
                let mut ai_process: Option<AiProcess> = None;
                let mut wsl = false;
                while let Some(p) = stack.pop() {
                    if !seen.insert(p) {
                        continue;
                    }
                    if let Some(proc_) = sys.process(p) {
                        cpu += proc_.cpu_usage();
                        mem += proc_.memory();
                        let name = proc_.name().to_string_lossy().into_owned();
                        if name.eq_ignore_ascii_case("wsl.exe")
                            || name.eq_ignore_ascii_case("wslhost.exe")
                        {
                            wsl = true;
                        }
                        if ai_process.is_none() {
                            let cmd: Vec<String> = proc_
                                .cmd()
                                .iter()
                                .take(8)
                                .map(|a| a.to_string_lossy().into_owned())
                                .collect();
                            if let Some(rt) = classify_ai(&name, &cmd) {
                                ai_process = Some(AiProcess {
                                    runtime: rt.into(),
                                    pid: p.as_u32(),
                                    name,
                                });
                            }
                        }
                    }
                    if let Some(ch) = children.get(&p) {
                        stack.extend(ch.iter().copied());
                    }
                }
                Some(SessionUsage {
                    session_id: sid.clone(),
                    root_pid: *root,
                    process_count: seen.len(),
                    cpu_percent: norm(cpu),
                    memory_bytes: mem,
                    ai_process,
                    wsl,
                })
            })
            .collect();

        let mut top: Vec<ProcessUsage> = sys
            .processes()
            .keys()
            .filter_map(|pid| usage(*pid))
            .filter(|p| p.pid != 0)
            .collect();
        top.sort_by(|a, b| {
            b.cpu_percent
                .partial_cmp(&a.cpu_percent)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then(b.memory_bytes.cmp(&a.memory_bytes))
        });
        top.truncate(8);

        let cpu_percent = sys.global_cpu_usage();
        let (used, total) = (sys.used_memory(), sys.total_memory());
        let mut warnings = Vec::new();
        if cpu_percent >= self.cpu_warn_percent {
            warnings.push(format!(
                "CPU 사용률 {:.0}% (임계값 {:.0}%)",
                cpu_percent, self.cpu_warn_percent
            ));
        }
        if total > 0 && (used as f64 / total as f64 * 100.0) as f32 >= self.mem_warn_percent {
            warnings.push(format!(
                "RAM 사용률 {:.0}% (임계값 {:.0}%)",
                used as f64 / total as f64 * 100.0,
                self.mem_warn_percent
            ));
        }

        ResourceSample {
            timestamp: crate::core::event::now_rfc3339(),
            cpu_percent,
            cpu_count,
            memory_used_bytes: used,
            memory_total_bytes: total,
            app: usage(Pid::from_u32(std::process::id())),
            sessions: session_usage,
            top_processes: top,
            warnings,
        }
    }
}

#[cfg(test)]
mod ai_tests {
    use super::classify_ai;

    #[test]
    fn identifies_ai_cli_from_executable_and_package() {
        assert_eq!(classify_ai("claude", &[]), Some("claude_code"));
        assert_eq!(classify_ai("Codex.exe", &[]), Some("codex"));
        let c = |s: &str| s.split(' ').map(str::to_string).collect::<Vec<_>>();
        assert_eq!(
            classify_ai(
                "node.exe",
                &c(r"node C:\npm\node_modules\@anthropic-ai\claude-code\cli.js")
            ),
            Some("claude_code")
        );
        assert_eq!(
            classify_ai(
                "node",
                &c("node /usr/lib/node_modules/@openai/codex/bin/codex.js")
            ),
            Some("codex")
        );
        assert_eq!(
            classify_ai("node", &c("node server.js claude")),
            None,
            "a word in arguments is not evidence"
        );
        assert_eq!(classify_ai("bash", &c("bash -c claude")), None);
    }
}
