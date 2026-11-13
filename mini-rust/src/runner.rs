//! 에이전트 명령 만들기와 실행기(agentrun) 호출.
//!
//! 모든 작업은 반드시 agentrun 을 거쳐 실행된다. agentrun 이 빌드되지 않았으면 실행을 거부한다.
//! agentrun·overlap·agentdock 은 같은 폴더(cargo 의 target/release)에 함께 빌드된다.
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde_json::Value;

use crate::error::{Error, Result};
use crate::util::{fmt_g, is_executable, which};

/// 실행 파일 폴더. AGENTDOCK_MINI_BIN 이 있으면 그 폴더, 없으면 지금 실행 중인 파일의 폴더.
/// (cargo test 의 테스트 파일은 target/debug/deps 에 있으므로 그 위 폴더도 찾아본다.)
pub fn bin_dir() -> PathBuf {
    if let Ok(base) = std::env::var("AGENTDOCK_MINI_BIN")
        && !base.is_empty()
    {
        return PathBuf::from(base);
    }
    let here = std::env::current_exe()
        .ok()
        .and_then(|p| std::fs::canonicalize(p).ok())
        .and_then(|p| p.parent().map(Path::to_path_buf))
        .unwrap_or_else(|| PathBuf::from("."));
    if !here.join("agentrun").exists()
        && let Some(up) = here.parent().filter(|u| u.join("agentrun").exists())
    {
        return up.to_path_buf();
    }
    here
}

pub fn bin_path(name: &str) -> PathBuf {
    bin_dir().join(name)
}

pub fn require_binary(name: &str) -> Result<PathBuf> {
    let path = bin_path(name);
    if !is_executable(&path) {
        return Err(Error::Runner(format!(
            "{} 파일이 없습니다. 먼저 mini-rust 폴더에서 cargo build --release 를 실행하세요.",
            path.display()
        )));
    }
    Ok(path)
}

/// 실행기(agentrun, overlap)가 함께 빌드돼 있는지 확인한다(앱 첫 실행용).
pub fn ensure_built() -> Result<()> {
    for name in ["agentrun", "overlap"] {
        require_binary(name)?;
    }
    Ok(())
}

pub const REAL_AIS: &[&str] = &["claude", "codex"];

/// auto·task add·GUI 의 기본 AI. 실제 AI 를 우선한다.
///
/// AGENTDOCK_DEFAULT_AI(claude|codex|mock)가 있으면 그것, 없으면 설치된 claude → codex 순서.
/// 둘 다 없으면 None(부르는 쪽이 설치 안내를 보여 준다). mock 은 직접 고르거나 환경 변수로만 쓴다.
pub fn default_ai() -> Option<String> {
    if let Ok(env) = std::env::var("AGENTDOCK_DEFAULT_AI")
        && (REAL_AIS.contains(&env.as_str()) || env == "mock")
    {
        return Some(env);
    }
    REAL_AIS.iter().find(|n| which(n).is_some()).map(|s| s.to_string())
}

pub const NO_AI_MSG: &str = "claude 나 codex CLI 가 설치돼 있지 않습니다. 둘 중 하나를 설치하고 로그인한 뒤 다시 실행하세요. \
(AI 없이 시연만 하려면 --manager mock --agent mock)";

/// shlex.split 과 같은 규칙으로 명령을 나눈다(따옴표·역슬래시 처리).
pub fn shell_split(text: &str) -> Result<Vec<String>> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut in_word = false;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\'' => {
                in_word = true;
                loop {
                    match chars.next() {
                        Some('\'') => break,
                        Some(ch) => cur.push(ch),
                        None => return Err(Error::Runner("명령을 나눌 수 없습니다: No closing quotation".into())),
                    }
                }
            }
            '"' => {
                in_word = true;
                loop {
                    match chars.next() {
                        Some('"') => break,
                        Some('\\') => match chars.peek() {
                            Some(&n) if matches!(n, '\\' | '"' | '$' | '`' | '\n') => {
                                chars.next();
                                cur.push(n);
                            }
                            _ => cur.push('\\'),
                        },
                        Some(ch) => cur.push(ch),
                        None => return Err(Error::Runner("명령을 나눌 수 없습니다: No closing quotation".into())),
                    }
                }
            }
            '\\' => {
                in_word = true;
                match chars.next() {
                    Some(n) => cur.push(n),
                    None => return Err(Error::Runner("명령을 나눌 수 없습니다: No escaped character".into())),
                }
            }
            c if c.is_whitespace() => {
                if in_word {
                    out.push(std::mem::take(&mut cur));
                    in_word = false;
                }
            }
            c => {
                in_word = true;
                cur.push(c);
            }
        }
    }
    if in_word {
        out.push(cur);
    }
    Ok(out)
}

/// 작업 종류별 실행 명령(인자 배열)을 만든다.
pub fn build_command(agent: &str, text: &str) -> Result<Vec<String>> {
    match agent {
        "claude" => {
            if which("claude").is_none() {
                return Err(Error::Runner(
                    "claude CLI 가 설치돼 있지 않습니다. mock 에이전트로 시연할 수 있습니다.".into(),
                ));
            }
            Ok(vec!["claude".into(), "-p".into(), text.into(), "--permission-mode".into(), "acceptEdits".into()])
        }
        "codex" => {
            if which("codex").is_none() {
                return Err(Error::Runner(
                    "codex CLI 가 설치돼 있지 않습니다. mock 에이전트로 시연할 수 있습니다.".into(),
                ));
            }
            // 작업자는 worktree 안의 파일을 고쳐야 하므로 쓰기 가능한 샌드박스를 명시한다.
            Ok(vec!["codex".into(), "exec".into(), "--sandbox".into(), "workspace-write".into(), text.into()])
        }
        "shell" => {
            let cmd = shell_split(text)?;
            if cmd.is_empty() {
                return Err(Error::Runner("실행할 명령이 비어 있습니다.".into()));
            }
            Ok(cmd)
        }
        "mock" => {
            let exe = bin_path("agentdock");
            Ok(vec![exe.to_string_lossy().into_owned(), "mock-agent".into(), text.into()])
        }
        _ => Err(Error::Runner(format!("알 수 없는 에이전트: {agent}"))),
    }
}

/// 에이전트에게 넘길 환경변수(현재 환경 + 작업 ID).
pub fn child_env(task_label: &str) -> HashMap<String, String> {
    let mut env: HashMap<String, String> = std::env::vars().collect();
    env.insert("PYTHONUNBUFFERED".into(), "1".into());
    env.insert("AGENTDOCK_TASK_ID".into(), task_label.into());
    env
}

/// agentrun 이 내는 exit 이벤트(와 error 이벤트 메시지)
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ExitInfo {
    pub code: Option<i64>,
    pub signal: Option<i64>,
    pub timed_out: bool,
    pub cancelled: bool,
    pub duration: f64,
    pub error: Option<String>,
}

/// agentrun 으로 cmd 를 실행하고 끝날 때까지 이벤트를 읽는다.
///
/// on_event(event) : JSON 이벤트 하나마다 호출
/// on_start(pid)   : agentrun 프로세스가 시작되면 호출(취소용 PID 저장)
pub fn run_agentrun(
    cmd: &[String],
    cwd: &Path,
    timeout: f64,
    log_path: &Path,
    env: &HashMap<String, String>,
    on_event: &mut dyn FnMut(&Value),
    on_start: &mut dyn FnMut(u32),
) -> Result<ExitInfo> {
    let agentrun = require_binary("agentrun")?;
    let mut args: Vec<String> = vec![
        "--cwd".into(),
        cwd.to_string_lossy().into_owned(),
        "--log".into(),
        log_path.to_string_lossy().into_owned(),
    ];
    if timeout > 0.0 {
        args.push("--timeout".into());
        args.push(fmt_g(timeout));
    }
    args.push("--".into());
    args.extend(cmd.iter().cloned());

    let mut child = Command::new(&agentrun)
        .args(&args)
        .env_clear()
        .envs(env)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| Error::Runner(format!("agentrun 을 실행할 수 없습니다: {e}")))?;
    on_start(child.id());

    // stderr 는 따로 읽는다(파이프가 차서 멈추지 않게).
    let mut stderr_pipe = child.stderr.take().expect("stderr");
    let stderr_thread = std::thread::spawn(move || {
        let mut s = Vec::new();
        let _ = stderr_pipe.read_to_end(&mut s);
        String::from_utf8_lossy(&s).trim().to_string()
    });

    let mut result: Option<ExitInfo> = None;
    let mut error: Option<String> = None;
    let stdout = child.stdout.take().expect("stdout");
    let mut reader = BufReader::new(stdout);
    let mut raw = Vec::new();
    loop {
        raw.clear();
        match reader.read_until(b'\n', &mut raw) {
            Ok(0) | Err(_) => break,
            Ok(_) => {}
        }
        let line = String::from_utf8_lossy(&raw);
        let Ok(event) = serde_json::from_str::<Value>(line.trim_end()) else { continue };
        match event.get("type").and_then(Value::as_str) {
            Some("error") => error = event.get("message").and_then(Value::as_str).map(String::from),
            Some("exit") => {
                result = Some(ExitInfo {
                    code: event.get("code").and_then(Value::as_i64),
                    signal: event.get("signal").and_then(Value::as_i64),
                    timed_out: event.get("timed_out").and_then(Value::as_bool).unwrap_or(false),
                    cancelled: event.get("cancelled").and_then(Value::as_bool).unwrap_or(false),
                    duration: event.get("duration").and_then(Value::as_f64).unwrap_or(0.0),
                    error: None,
                })
            }
            _ => {}
        }
        on_event(&event);
    }
    let stderr = stderr_thread.join().unwrap_or_default();
    let status = child.wait()?;

    let mut result = match result {
        Some(r) => r,
        None => {
            // agentrun 자체가 비정상 종료
            let code = status.code().map(i64::from);
            if error.is_none() {
                error = Some(if stderr.is_empty() {
                    format!(
                        "agentrun 이 비정상 종료했습니다(코드 {})",
                        code.map(|c| c.to_string()).unwrap_or("-".into())
                    )
                } else {
                    stderr
                });
            }
            ExitInfo { code, ..Default::default() }
        }
    };
    result.error = error;
    Ok(result)
}

/// pid 가 지금 실행 중인 agentrun 인지 확인한다(PID 재사용 대비).
pub fn is_agentrun_process(pid: Option<i64>) -> bool {
    let Some(pid) = pid.filter(|p| *p > 0) else { return false };
    let Ok(cmdline) = std::fs::read(format!("/proc/{pid}/cmdline")) else { return false };
    let first = cmdline.split(|b| *b == 0).next().unwrap_or(&[]);
    first.ends_with(b"agentrun")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shlex_like_split() {
        assert_eq!(shell_split("pytest -q").unwrap(), vec!["pytest", "-q"]);
        assert_eq!(shell_split(r#"echo "a b" 'c d' e\ f"#).unwrap(), vec!["echo", "a b", "c d", "e f"]);
        assert_eq!(shell_split("  ").unwrap(), Vec::<String>::new());
        assert!(shell_split("echo 'oops").is_err());
    }

    #[test]
    fn unknown_agent() {
        assert!(build_command("nope", "x").is_err());
        assert!(build_command("shell", "   ").is_err());
    }
}
