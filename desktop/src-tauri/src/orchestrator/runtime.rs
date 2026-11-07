//! Runtime launchers: turn a run (definition snapshot + prompt) into a direct
//! program launch (`ExecSpec`, structured arguments, no shell) for an
//! installed CLI, and describe what each runtime supports.
//!
//! * **Claude Code** (`claude -p --output-format stream-json`): definition via
//!   `--append-system-prompt-file`, prompt on stdin, AgentDock MCP server via
//!   `--mcp-config` (`--strict-mcp-config`: only the servers AgentDock lists),
//!   permissions via `--permission-mode` + `--allowedTools`, manager
//!   conversation continued with `--resume`. Verified end to end.
//! * **Codex** (`codex exec --json -`): definition prepended to the prompt
//!   (Codex has no system-prompt flag), MCP server via `-c mcp_servers.*`,
//!   sandbox via `-s`. No conversation resume here: every turn is a new run
//!   with the context handed over in the prompt.
//!
//! The runtime's *native* sub-agents (Claude Code Task tool, …) stay inside
//! that run; they are shown from its events, never as AgentDock tasks.

use std::path::{Path, PathBuf};

use serde::Serialize;
use serde_json::{json, Value};

use crate::core::session::ExecSpec;

#[derive(Debug, Clone, Serialize)]
pub struct RuntimeSupport {
    pub id: &'static str,
    pub label: &'static str,
    pub program: Option<String>,
    pub available: bool,
    /// Manager delegation (AgentDock MCP tools) is implemented for this runtime.
    pub delegation: bool,
    /// Conversation continuation between manager turns.
    pub resume: bool,
    /// The full manager → task → result → follow-up flow was verified with the real CLI.
    pub verified: bool,
    /// Where / with what `verified` was established (never "every OS / version").
    pub verified_scope: String,
    pub permission_modes: Vec<&'static str>,
    pub note: String,
}

/// Locate a CLI: `AGENTDOCK_<NAME>_BIN` override, else PATH (PATHEXT on Windows).
pub fn find_program(name: &str) -> Option<PathBuf> {
    let var = format!("AGENTDOCK_{}_BIN", name.to_ascii_uppercase());
    if let Some(p) = std::env::var_os(&var).filter(|v| !v.is_empty()) {
        let p = PathBuf::from(p);
        return p.is_file().then_some(p);
    }
    let exts: Vec<String> = if cfg!(windows) {
        std::env::var("PATHEXT")
            .unwrap_or_else(|_| ".EXE;.CMD;.BAT".into())
            .split(';')
            .filter(|e| !e.is_empty())
            .map(|e| e.to_ascii_lowercase())
            .collect()
    } else {
        vec![String::new()]
    };
    let path = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path) {
        for ext in &exts {
            let cand = dir.join(format!("{name}{ext}"));
            if cand.is_file() {
                return Some(cand);
            }
        }
    }
    // Native installers put Claude Code here without always updating PATH.
    if name == "claude" {
        if let Some(home) = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }) {
            let cand = PathBuf::from(home)
                .join(".local")
                .join("bin")
                .join(if cfg!(windows) {
                    "claude.exe"
                } else {
                    "claude"
                });
            if cand.is_file() {
                return Some(cand);
            }
        }
    }
    None
}

pub fn program_name(runtime: &str) -> Option<&'static str> {
    match runtime {
        "claude_code" => Some("claude"),
        "codex" => Some("codex"),
        _ => None,
    }
}

pub fn support(runtime: &str) -> RuntimeSupport {
    let program = program_name(runtime).and_then(find_program);
    let available = program.is_some();
    let program = program.map(|p| p.display().to_string());
    match runtime {
        "claude_code" => RuntimeSupport {
            id: "claude_code",
            label: "Claude Code",
            available,
            program,
            delegation: true,
            resume: true,
            verified: true,
            verified_scope: "Linux(WSL2) 헤드리스 Supervisor + Claude Code 2.1.x, 2026-11-07·08 (TEST_PLAN Round 7·8). Windows GUI·다른 버전은 미검증".into(),
            permission_modes: vec!["acceptEdits", "dontAsk", "plan", "bypassPermissions"],
            note: if available {
                "claude -p (stream-json) — 관리 AI 위임·결과 회수·후속 처리 검증됨. 대화는 --resume으로 이어집니다.".into()
            } else {
                "claude CLI를 찾을 수 없습니다 (PATH 또는 AGENTDOCK_CLAUDE_BIN). 설치·로그인 후 사용하세요.".into()
            },
        },
        "codex" => RuntimeSupport {
            id: "codex",
            label: "Codex",
            available,
            program,
            delegation: true,
            resume: false,
            verified: false,
            verified_scope: String::new(),
            permission_modes: vec!["workspace-write", "read-only"],
            note: if available {
                "codex exec --json — 실행·이벤트 수집·MCP 위임 연결 구현. 대화 재개 없이 매 턴 새 실행 + 컨텍스트 인계. 전체 위임 흐름은 미검증.".into()
            } else {
                "codex CLI를 찾을 수 없습니다 (PATH 또는 AGENTDOCK_CODEX_BIN).".into()
            },
        },
        _ => RuntimeSupport {
            id: "generic",
            label: "범용",
            available: false,
            program: None,
            delegation: false,
            resume: false,
            verified: false,
            verified_scope: String::new(),
            permission_modes: vec![],
            note: "실행 런타임이 아닙니다 — Claude Code 또는 Codex를 선택하세요 (범용 정의는 지침 텍스트로 변환되어 사용됩니다).".into(),
        },
    }
}

/// Adapt a library definition to a runtime: Claude Code sub-agent files keep
/// their body as system prompt and their `tools` / `model` front matter as
/// defaults; other formats are used as plain instructions.
pub fn convert_definition(format: &str, content: &str, runtime: &str) -> (String, Option<String>) {
    let (front, body) = split_front_matter(content);
    match (format, runtime) {
        ("claude_agent_md", "claude_code") => (body, Some("Claude Code 서브에이전트 본문을 시스템 프롬프트로 사용".into())),
        ("claude_agent_md", _) => (
            body,
            Some(format!(
                "Claude Code 서브에이전트 형식을 {runtime}용 지침으로 변환 (front matter {}개 항목은 적용되지 않음)",
                front.len()
            )),
        ),
        ("agents_md", "codex") => (content.to_string(), Some("AGENTS.md 지침을 작업 지침으로 전달".into())),
        ("agents_md", _) => (content.to_string(), Some("AGENTS.md 지침을 시스템 프롬프트로 전달".into())),
        _ => (content.to_string(), None),
    }
}

pub fn split_front_matter(text: &str) -> (Vec<(String, String)>, String) {
    let t = text.strip_prefix('\u{feff}').unwrap_or(text);
    let Some(rest) = t
        .strip_prefix("---\n")
        .or_else(|| t.strip_prefix("---\r\n"))
    else {
        return (vec![], text.to_string());
    };
    let Some(end) = rest.find("\n---") else {
        return (vec![], text.to_string());
    };
    let kv = rest[..end]
        .lines()
        .filter(|l| !l.starts_with([' ', '\t']))
        .filter_map(|l| {
            let (k, v) = l.split_once(':')?;
            Some((
                k.trim().to_string(),
                v.trim().trim_matches(['"', '\'']).to_string(),
            ))
        })
        .collect();
    let body = rest[end + 4..]
        .trim_start_matches(['-', '\r', '\n'])
        .to_string();
    (kv, body)
}

/// An MCP server to give a run (from a tool asset).
#[derive(Debug, Clone, PartialEq)]
pub struct McpServer {
    pub name: String,
    /// Server object in `mcpServers` JSON form (command/args/env or url).
    pub config: Value,
}

pub struct LaunchInput<'a> {
    pub runtime: &'a str,
    pub model: Option<&'a str>,
    pub permission_mode: &'a str,
    pub allowed_tools: &'a [String],
    /// Definition / role text (system prompt for Claude Code).
    pub system: &'a str,
    pub prompt: &'a str,
    pub cwd: &'a Path,
    pub run_id: &'a str,
    pub run_dir: &'a Path,
    pub exe: &'a Path,
    pub data_dir: &'a Path,
    pub extra_servers: &'a [McpServer],
    pub resume: Option<&'a str>,
    pub label: String,
    /// `agentdock mcp --role <r>` (None: the project work tools).
    pub mcp_role: Option<&'a str>,
    /// Claude Code built-in tools (`--tools`); Some("") disables them all.
    pub builtin_tools: Option<&'a str>,
}

pub struct Launch {
    pub exec: ExecSpec,
    pub adapter: &'static str,
}

fn agentdock_server(i: &LaunchInput) -> Value {
    let mut args = vec![
        "mcp".to_string(),
        "--data-dir".into(),
        i.data_dir.display().to_string(),
        "--run".into(),
        i.run_id.to_string(),
    ];
    if let Some(r) = i.mcp_role {
        args.extend(["--role".into(), r.to_string()]);
    }
    json!({
        "type": "stdio",
        "command": i.exe.display().to_string(),
        "args": args,
    })
}

fn write_private(path: &Path, text: &str) -> Result<(), String> {
    #[cfg(unix)]
    {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(path)
            .map_err(|e| e.to_string())?;
        f.write_all(text.as_bytes()).map_err(|e| e.to_string())
    }
    #[cfg(not(unix))]
    {
        std::fs::write(path, text).map_err(|e| e.to_string())
    }
}

pub fn write_run_file(dir: &Path, name: &str, text: &str) -> Result<PathBuf, String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("실행 폴더를 만들 수 없습니다: {e}"))?;
    let p = dir.join(name);
    write_private(&p, text)?;
    Ok(p)
}

fn valid_model(m: &str) -> Result<(), String> {
    if m.is_empty()
        || m.len() > 100
        || m.starts_with('-')
        || !m.chars().all(|c| {
            c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | ':' | '[' | ']' | '/')
        })
    {
        return Err(format!("모델 이름이 올바르지 않습니다: {m}"));
    }
    Ok(())
}

fn valid_tool_rule(t: &str) -> Result<(), String> {
    if t.is_empty() || t.len() > 200 || t.starts_with('-') || t.contains(['\n', '\r', '\0', ',']) {
        return Err(format!("허용 도구 규칙이 올바르지 않습니다: {t}"));
    }
    Ok(())
}

/// TOML basic string (JSON string escapes are valid TOML basic-string escapes).
fn toml_str(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_else(|_| "\"\"".into())
}

fn toml_value(v: &Value) -> Result<String, String> {
    Ok(match v {
        Value::String(s) => toml_str(s),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        Value::Array(a) => format!(
            "[{}]",
            a.iter()
                .map(toml_value)
                .collect::<Result<Vec<_>, _>>()?
                .join(", ")
        ),
        Value::Object(m) => format!(
            "{{{}}}",
            m.iter()
                .map(|(k, x)| Ok(format!("{} = {}", toml_str(k), toml_value(x)?)))
                .collect::<Result<Vec<_>, String>>()?
                .join(", ")
        ),
        Value::Null => return Err("null은 TOML로 변환할 수 없습니다".into()),
    })
}

fn server_key(name: &str) -> String {
    name.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

pub fn build(i: &LaunchInput) -> Result<Launch, String> {
    if let Some(m) = i.model.filter(|m| !m.is_empty()) {
        valid_model(m)?;
    }
    for t in i.allowed_tools {
        valid_tool_rule(t)?;
    }
    let program = program_name(i.runtime)
        .and_then(find_program)
        .ok_or_else(|| support(i.runtime).note)?;
    let env = vec![
        ("AGENTDOCK_RUN_ID".to_string(), i.run_id.to_string()),
        // `agentdock hook claude` stays quiet inside AgentDock-run sessions
        // (they report through their own stream; no duplicate observed session).
        ("AGENTDOCK_HOOK_SUPPRESS".to_string(), "1".to_string()),
    ];
    match i.runtime {
        "claude_code" => {
            let mut servers = serde_json::Map::new();
            servers.insert("agentdock".into(), agentdock_server(i));
            for s in i.extra_servers {
                let k = server_key(&s.name);
                if k == "agentdock" {
                    return Err("도구 이름 'agentdock'은 예약되어 있습니다".into());
                }
                servers.insert(k, s.config.clone());
            }
            let mcp = write_run_file(
                i.run_dir,
                "mcp.json",
                &serde_json::to_string_pretty(&json!({"mcpServers": servers})).unwrap(),
            )?;
            let sys = write_run_file(i.run_dir, "system.md", i.system)?;
            let mode = match i.permission_mode {
                "" => "acceptEdits",
                m @ ("acceptEdits" | "dontAsk" | "plan" | "bypassPermissions" | "auto") => m,
                other => return Err(format!("Claude Code 권한 모드가 아닙니다: {other}")),
            };
            let mut allowed: Vec<String> = i.allowed_tools.to_vec();
            allowed.push("mcp__agentdock".into());
            for s in i.extra_servers {
                allowed.push(format!("mcp__{}", server_key(&s.name)));
            }
            let mut args = vec![
                "-p".to_string(),
                "--output-format".into(),
                "stream-json".into(),
                "--verbose".into(),
                "--mcp-config".into(),
                mcp.display().to_string(),
                "--strict-mcp-config".into(),
                "--append-system-prompt-file".into(),
                sys.display().to_string(),
                "--permission-mode".into(),
                mode.into(),
                "--allowedTools".into(),
                allowed.join(","),
            ];
            if let Some(m) = i.model.filter(|m| !m.is_empty()) {
                args.extend(["--model".into(), m.to_string()]);
            }
            if let Some(t) = i.builtin_tools {
                // `--tools=<list>` keeps an empty list a single argument.
                args.push(format!("--tools={t}"));
            }
            if let Some(r) = i.resume {
                if !r.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') || r.len() > 100 {
                    return Err("invalid runtime session id".into());
                }
                args.extend(["--resume".into(), r.to_string()]);
            }
            Ok(Launch {
                exec: ExecSpec {
                    program: program.display().to_string(),
                    args,
                    env,
                    stdin: Some(i.prompt.to_string()),
                    agent: Some("claude_code".into()),
                    label: i.label.clone(),
                },
                adapter: "claude_stream",
            })
        }
        "codex" => {
            let sandbox = match i.permission_mode {
                "" | "acceptEdits" => "workspace-write",
                m @ ("workspace-write" | "read-only") => m,
                other => return Err(format!("Codex sandbox 모드가 아닙니다: {other}")),
            };
            let srv = agentdock_server(i);
            let mut args = vec![
                "exec".to_string(),
                "--json".into(),
                "--skip-git-repo-check".into(),
                "-C".into(),
                i.cwd.display().to_string(),
                "-s".into(),
                sandbox.into(),
                "-c".into(),
                format!(
                    "mcp_servers.agentdock.command={}",
                    toml_value(&srv["command"])?
                ),
                "-c".into(),
                format!("mcp_servers.agentdock.args={}", toml_value(&srv["args"])?),
            ];
            for s in i.extra_servers {
                let k = server_key(&s.name);
                for (field, v) in s.config.as_object().into_iter().flatten() {
                    if field == "type" {
                        continue;
                    }
                    args.push("-c".into());
                    args.push(format!("mcp_servers.{k}.{field}={}", toml_value(v)?));
                }
            }
            if let Some(m) = i.model.filter(|m| !m.is_empty()) {
                args.extend(["-m".into(), m.to_string()]);
            }
            args.push("-".into());
            let prompt = format!("{}\n\n---\n\n{}", i.system.trim(), i.prompt);
            Ok(Launch {
                exec: ExecSpec {
                    program: program.display().to_string(),
                    args,
                    env,
                    stdin: Some(prompt),
                    agent: Some("codex".into()),
                    label: i.label.clone(),
                },
                adapter: "codex_jsonl",
            })
        }
        other => Err(format!("실행할 수 없는 런타임입니다: {other}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn front_matter_conversion() {
        let md = "---\nname: rev\ndescription: d\ntools: Read, Grep\n---\nYou review code.\n";
        let (kv, body) = split_front_matter(md);
        assert_eq!(kv.len(), 3);
        assert_eq!(body.trim(), "You review code.");
        let (t, note) = convert_definition("claude_agent_md", md, "codex");
        assert_eq!(t.trim(), "You review code.");
        assert!(note.unwrap().contains("변환"));
        let (t, _) = convert_definition("markdown_prompt", "plain", "claude_code");
        assert_eq!(t, "plain");
    }

    #[test]
    fn toml_values() {
        assert_eq!(
            toml_value(&json!(["a", "b\\c"])).unwrap(),
            r#"["a", "b\\c"]"#
        );
        assert_eq!(toml_value(&json!({"K": "v"})).unwrap(), r#"{"K" = "v"}"#);
        assert!(valid_model("claude-sonnet-4-5").is_ok());
        assert!(valid_model("--evil").is_err());
        assert!(valid_tool_rule("Bash(git status:*)").is_ok());
        assert!(valid_tool_rule("Read,Write").is_err());
    }
}
