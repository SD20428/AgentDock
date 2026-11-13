//! 관리 AI: 작업 분할 · 변경 검토 · 충돌 부분 해결.
//!
//! ```text
//!     plan_tasks(goal, project_path, manager, worker_agent, max_tasks) -> [{title, input, agent}, ...]
//!     review_task(task, diff, manager)                                -> {approve, reason}
//!     resolve_conflict(path, text, context, manager)                  -> 해결한 전체 파일 내용 | None
//! ```
//!
//! 관리 AI 종류(manager)
//!   "mock"   : mock_manager::respond() — 오프라인 결정적 동작(시연·테스트용)
//!   "claude" : claude -p "<프롬프트>" --output-format text  (쓰기 권한을 주지 않는다)
//!   "codex"  : codex exec --sandbox read-only "<프롬프트>"
//!
//! 세 종류 모두 같은 경로를 거친다:
//!   프롬프트 만들기(입력 데이터는 JSON 으로 넣음) → AI 호출 → 응답에서 첫 JSON 찾기 → 형식 검사
//!   → 형식이 틀리면 한 번 더 요청 → 그래도 틀리면 Error::Manager.
//!
//! 관리 AI는 파일을 고치지 않고 답만 한다. 충돌 해결도 AI는 "블록 자리에 들어갈 코드"만 답하고,
//! 파일을 합치는 일은 이 모듈(apply_resolutions)이 한다.
//!
//! 테스트·시연용 환경 변수
//!   AGENTDOCK_MANAGER_CLAUDE / AGENTDOCK_MANAGER_CODEX : 실행 파일 경로(기본: PATH 에서 찾음)
//!   AGENTDOCK_MANAGER_TIMEOUT                           : AI 한 번 호출의 시간 제한(초, 기본 180)
use std::collections::HashSet;
use std::io::{Read, Write};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use regex::Regex;
use serde_json::{Value, json};

use crate::db::{AGENTS, Task};
use crate::error::{Error, Result};
use crate::mock_manager::{self, raw_decode};
use crate::util::{fmt_g, is_executable, split_lines_keepends, which};

pub const MANAGER_KINDS: &[&str] = &["mock", "claude", "codex"];

pub const DEFAULT_TIMEOUT: f64 = 180.0; // AI 한 번 호출의 시간 제한(초)
pub const FILE_LIST_LIMIT: usize = 200; // 분할 프롬프트에 넣는 프로젝트 파일 수
pub const DIFF_LIMIT: usize = 20_000; // 검토 프롬프트에 넣는 diff 글자 수
pub const CONFLICT_FILE_LIMIT: usize = 100_000; // 이보다 긴 파일은 AI에 보내지 않는다
pub const CONTEXT_LINES: usize = 10; // 충돌 블록 앞뒤로 함께 보내는 줄 수
pub const ARG_LIMIT: usize = 100_000; // 프롬프트가 이보다 크면(바이트) 명령 인자 대신 표준 입력으로 보낸다

pub const DATA_BEGIN: &str = "=== 입력 데이터 (JSON) ===";
pub const DATA_END: &str = "=== 입력 데이터 끝 ===";

// ---------------------------------------------------------------------------
// 프롬프트 (발표 자료에 그대로 인용할 수 있게 상수로 둔다)
// $이름 자리에 값이 들어간다. 입력 데이터는 JSON 으로 넣어 경계가 분명하다.
// ---------------------------------------------------------------------------

pub const PLAN_PROMPT: &str = "\
당신은 여러 AI 작업자를 지휘하는 관리 AI입니다. 파일은 고치지 말고 계획만 답하세요.

입력 데이터의 goal(전체 목표)을 하위 작업으로 나누세요.
하위 작업 하나는 AI 작업자 한 명이 자기 Git 브랜치와 worktree 에서 혼자 처리하고,
끝나면 메인 브랜치에 차례로 병합합니다.

규칙
1. 하위 작업들이 서로 다른 파일을 고치도록 나눕니다. 같은 파일을 두 작업이 고치면 병합할 때 충돌합니다.
2. 각 하위 작업은 다른 하위 작업의 결과 없이 혼자 완료하고 검증할 수 있어야 합니다.
3. 하위 작업은 최대 $max_tasks개입니다. 나눌 필요가 없으면 1개도 괜찮습니다.
4. input 에는 작업자에게 그대로 전달할 구체적인 지시를 쓰고, 고칠 파일 경로를 적습니다.
5. agent 는 $agents 중 하나입니다. 특별한 이유가 없으면 \"$worker_agent\" 를 씁니다.
6. files 는 프로젝트의 파일 목록입니다(최대 $file_limit개, file_count 가 전체 개수).

$data_begin
$data
$data_end

설명 없이 다음 형식의 JSON 하나만 출력하세요.
{\"tasks\": [{\"title\": \"짧은 제목\", \"input\": \"작업자에게 줄 구체적인 지시\", \"agent\": \"$worker_agent\"}]}
";

pub const REVIEW_PROMPT: &str = "\
당신은 코드 변경을 검토하는 관리 AI입니다. 파일은 고치지 말고 판정만 답하세요.

AI 작업자가 끝낸 하위 작업의 변경(diff)이 지시(title, input)에 맞는지 검토해
메인 브랜치에 병합해도 되는지 정하세요.

다음 중 하나라도 있으면 거부합니다.
1. 지시와 무관한 변경
2. 비밀 정보(비밀번호, API 키, 토큰, 개인 키 등)
3. 지시에 없는 대량 삭제
해당하지 않고 지시를 수행했다면 승인합니다. diff 가 잘렸으면(\"생략됨\") 보이는 부분으로 판단합니다.

$data_begin
$data
$data_end

설명 없이 다음 형식의 JSON 하나만 출력하세요.
{\"approve\": true 또는 false, \"reason\": \"한두 문장의 이유\"}
";

pub const RESOLVE_PROMPT: &str = "\
당신은 Git 병합 충돌을 해결하는 관리 AI입니다. 파일은 고치지 말고 답만 하세요.

입력 데이터는 파일 path 를 병합하다 생긴 충돌 블록 하나입니다.
- ours   : 기준 브랜치(base_branch)의 내용
- theirs : 작업 브랜치(branch)의 내용. 이 작업의 제목은 task_title, 지시는 task_input 입니다.
- base   : 두 브랜치의 공통 조상 내용(null 이면 없음)
- before, after : 충돌 블록 바로 앞뒤의 코드(참고용)

규칙
1. 두 변경의 의도를 모두 살린 코드만 출력합니다.
2. 충돌 블록 자리에 들어갈 내용만 씁니다. before 와 after 는 다시 쓰지 않습니다.
3. 충돌 표시(<<<<<<<, =======, >>>>>>>, |||||||)를 남기지 않습니다.
4. 두 변경이 모순돼 한쪽을 버려야 하거나 의도를 알 수 없으면 해결하지 말고 unresolvable 로 답합니다.

$data_begin
$data
$data_end

설명 없이 다음 두 형식 중 하나의 JSON 만 출력하세요.
{\"resolved\": \"충돌 블록 자리에 들어갈 코드\"}
{\"unresolvable\": \"해결할 수 없는 이유\"}
";

pub const RETRY_PROMPT: &str = "
[다시 요청] 이전 답변을 읽을 수 없었습니다: $error
설명이나 다른 글 없이, 위에서 지정한 형식의 JSON 하나만 출력하세요.
";

/// string.Template.substitute 와 같다: $이름(ASCII 영문·숫자·_)을 한 번에 바꾼다.
/// 넣은 값 안의 $ 는 다시 바꾸지 않는다.
pub fn substitute(template: &str, vars: &[(&str, &str)]) -> String {
    let mut out = String::with_capacity(template.len());
    let bytes = template.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'$' {
            let start = i + 1;
            let mut end = start;
            while end < bytes.len()
                && (bytes[end].is_ascii_alphanumeric() || bytes[end] == b'_')
                && !(end == start && bytes[end].is_ascii_digit())
            {
                end += 1;
            }
            let name = &template[start..end];
            if let Some((_, v)) = vars.iter().find(|(k, _)| *k == name) {
                out.push_str(v);
                i = end;
                continue;
            }
        }
        // 한 글자(UTF-8 여러 바이트일 수 있음)를 그대로 옮긴다
        let ch = template[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

/// json.dumps(data, ensure_ascii=False, indent=1)
fn dumps_indent1(data: &Value) -> String {
    let mut buf = Vec::new();
    let fmt = serde_json::ser::PrettyFormatter::with_indent(b" ");
    let mut ser = serde_json::Serializer::with_formatter(&mut buf, fmt);
    serde::Serialize::serialize(data, &mut ser).expect("JSON");
    String::from_utf8(buf).expect("UTF-8")
}

fn fill(template: &str, data: &Value, extra: &[(&str, &str)]) -> String {
    let d = dumps_indent1(data);
    let mut vars: Vec<(&str, &str)> = vec![("data", &d), ("data_begin", DATA_BEGIN), ("data_end", DATA_END)];
    vars.extend_from_slice(extra);
    substitute(template, &vars)
}

// ---------------------------------------------------------------------------
// AI 호출
// ---------------------------------------------------------------------------

/// 응답 형식이 틀림(다시 요청할 대상)
#[derive(Debug, Clone, PartialEq)]
pub struct FormatError(pub String);

fn timeout_secs() -> f64 {
    match std::env::var("AGENTDOCK_MANAGER_TIMEOUT").ok().and_then(|s| s.trim().parse::<f64>().ok()) {
        Some(v) if v > 0.0 => v,
        _ => DEFAULT_TIMEOUT,
    }
}

fn executable(kind: &str) -> Result<PathBuf> {
    let var = format!("AGENTDOCK_MANAGER_{}", kind.to_uppercase());
    let path = match std::env::var(&var) {
        Ok(p) if !p.is_empty() => Some(PathBuf::from(p)),
        _ => which(kind),
    };
    match path {
        Some(p) if is_executable(&p) => Ok(p),
        _ => {
            Err(Error::Manager(format!("{kind} 가 설치돼 있지 않습니다. 관리 AI를 mock 으로 바꿔 시연할 수 있습니다.")))
        }
    }
}

/// (명령 인자, 표준 입력) — 프롬프트가 크면 인자 길이 제한을 피해 표준 입력으로 보낸다.
pub fn cli_command(kind: &str, exe: &str, prompt: &str) -> (Vec<String>, Option<String>) {
    let use_stdin = prompt.len() > ARG_LIMIT;
    let v = |xs: &[&str]| xs.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    if kind == "claude" {
        // --permission-mode 를 주지 않는다: 비대화형(-p)에서 파일 쓰기는 승인받지 못해 실행되지 않는다.
        if use_stdin {
            return (v(&[exe, "-p", "--output-format", "text"]), Some(prompt.into()));
        }
        return (v(&[exe, "-p", prompt, "--output-format", "text"]), None);
    }
    // codex: 읽기 전용 샌드박스. "-" 는 프롬프트를 표준 입력에서 읽으라는 뜻.
    if use_stdin {
        return (v(&[exe, "exec", "--sandbox", "read-only", "-"]), Some(prompt.into()));
    }
    (v(&[exe, "exec", "--sandbox", "read-only", prompt]), None)
}

fn run_cli(kind: &str, prompt: &str, cwd: Option<&Path>) -> Result<String> {
    let exe = executable(kind)?;
    let (cmd, stdin_text) = cli_command(kind, &exe.to_string_lossy(), prompt);
    let limit = timeout_secs();
    let mut command = Command::new(&cmd[0]);
    command
        .args(&cmd[1..])
        .stdin(if stdin_text.is_some() { Stdio::piped() } else { Stdio::null() })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        // 새 프로세스 그룹으로 띄워, 시간 초과 때 CLI 가 만든 하위 프로세스까지 함께 끝낸다.
        .process_group(0);
    if let Some(dir) = cwd.filter(|d| d.is_dir()) {
        command.current_dir(dir);
    }
    let mut child = command.spawn().map_err(|e| Error::Manager(format!("{kind} 를 실행할 수 없습니다: {e}")))?;
    let pid = child.id() as i32;
    let started = Instant::now();

    if let (Some(text), Some(mut stdin)) = (stdin_text, child.stdin.take()) {
        std::thread::spawn(move || {
            let _ = stdin.write_all(text.as_bytes());
        });
    }
    let read_all = |mut r: Box<dyn Read + Send>| {
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = r.read_to_end(&mut buf);
            let _ = tx.send(String::from_utf8_lossy(&buf).into_owned());
        });
        rx
    };
    let out_rx = read_all(Box::new(child.stdout.take().expect("stdout")));
    let err_rx = read_all(Box::new(child.stderr.take().expect("stderr")));

    let kill_and_fail = |child: &mut std::process::Child| -> Error {
        unsafe {
            libc::killpg(pid, libc::SIGKILL);
        }
        let _ = child.wait();
        Error::Manager(format!("{kind} 응답 시간이 초과됐습니다({}초)", fmt_g(limit)))
    };
    let deadline = started + Duration::from_secs_f64(limit);
    let status = loop {
        if let Some(st) = child.try_wait()? {
            break st;
        }
        if Instant::now() >= deadline {
            return Err(kill_and_fail(&mut child));
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    let remaining =
        |deadline: Instant| deadline.saturating_duration_since(Instant::now()).max(Duration::from_millis(200));
    let out = match out_rx.recv_timeout(remaining(deadline)) {
        Ok(s) => s,
        Err(_) => return Err(kill_and_fail(&mut child)),
    };
    let err = err_rx.recv_timeout(remaining(deadline)).unwrap_or_default();
    if !status.success() {
        let src = if !err.trim().is_empty() { err.trim() } else { out.trim() };
        let chars: Vec<char> = src.chars().collect();
        let tail: String = chars[chars.len().saturating_sub(300)..].iter().collect();
        let code = status.code().map(|c| c.to_string()).unwrap_or_else(|| "신호".into());
        return Err(Error::Manager(format!("{kind} 실행 실패(종료 코드 {code}): {tail}")));
    }
    Ok(out)
}

/// 관리 AI에게 프롬프트를 보내고 답(텍스트)을 받는다.
fn ask(manager: &str, prompt: &str, cwd: Option<&Path>) -> Result<String> {
    if manager == "mock" {
        return Ok(mock_manager::respond(prompt));
    }
    run_cli(manager, prompt, cwd)
}

/// 답에서 JSON 을 찾아 validate 로 검사한다. 형식이 틀리면 한 번 더 요청한다.
fn ask_json<T>(
    asker: &mut dyn FnMut(&str) -> Result<String>,
    manager: &str,
    prompt: &str,
    validate: &dyn Fn(Value) -> std::result::Result<T, FormatError>,
) -> Result<T> {
    let mut current = prompt.to_string();
    let mut last = FormatError(String::new());
    for _ in 0..2 {
        let raw = asker(&current)?;
        match extract_json(&raw).and_then(validate) {
            Ok(v) => return Ok(v),
            Err(e) => {
                current = format!("{prompt}{}", substitute(RETRY_PROMPT, &[("error", &e.0)]));
                last = e;
            }
        }
    }
    Err(Error::Manager(format!("관리 AI({manager}) 응답 형식이 올바르지 않습니다: {}", last.0)))
}

fn check_manager(manager: &str) -> Result<()> {
    if !MANAGER_KINDS.contains(&manager) {
        return Err(Error::Manager(format!("알 수 없는 관리 AI: {manager} (가능: {})", MANAGER_KINDS.join(", "))));
    }
    Ok(())
}

/// 응답 안의 첫 JSON 객체 또는 배열을 찾아 돌려준다(앞뒤 설명문, ``` 코드 블록 허용).
pub fn extract_json(text: &str) -> std::result::Result<Value, FormatError> {
    if text.trim().is_empty() {
        return Err(FormatError("빈 응답".into()));
    }
    for (i, c) in text.char_indices() {
        if c != '[' && c != '{' {
            continue;
        }
        if let Some(v) = raw_decode(&text[i..])
            && (v.is_object() || v.is_array())
        {
            return Ok(v);
        }
    }
    Err(FormatError("응답에서 JSON 객체나 배열을 찾지 못했습니다".into()))
}

// ---------------------------------------------------------------------------
// 1) 작업 분할
// ---------------------------------------------------------------------------

/// 분할 결과 하위 작업 하나
#[derive(Debug, Clone, PartialEq)]
pub struct PlannedTask {
    pub title: String,
    pub input: String,
    pub agent: String,
}

/// (앞 FILE_LIST_LIMIT 개 파일, 전체 개수). Git 저장소면 git ls-files, 아니면 폴더를 훑는다.
pub fn project_files(project_path: &Path) -> (Vec<String>, usize) {
    if let Ok(out) = Command::new("git").arg("ls-files").current_dir(project_path).stdin(Stdio::null()).output()
        && out.status.success()
    {
        let text = String::from_utf8_lossy(&out.stdout);
        let files: Vec<String> = text.lines().filter(|l| !l.is_empty()).map(String::from).collect();
        let n = files.len();
        return (files.into_iter().take(FILE_LIST_LIMIT).collect(), n);
    }
    fn walk(root: &Path, dir: &Path, out: &mut Vec<String>) {
        let Ok(rd) = std::fs::read_dir(dir) else { return };
        let mut files = Vec::new();
        let mut dirs = Vec::new();
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            let is_dir = e.file_type().map(|t| t.is_dir()).unwrap_or(false);
            if is_dir {
                if name != ".git" {
                    dirs.push(name);
                }
            } else {
                files.push(name);
            }
        }
        files.sort();
        dirs.sort();
        for f in files {
            let p = dir.join(&f);
            out.push(p.strip_prefix(root).unwrap_or(&p).to_string_lossy().into_owned());
        }
        for d in dirs {
            walk(root, &dir.join(d), out);
        }
    }
    let mut files = Vec::new();
    if project_path.is_dir() {
        walk(project_path, project_path, &mut files);
    }
    let n = files.len();
    (files.into_iter().take(FILE_LIST_LIMIT).collect(), n)
}

/// 관리 AI가 고를 수 있는 작업자. shell 은 사용자가 직접 shell 을 고른 경우에만 허용한다
/// (관리 AI의 답이 그대로 쉘 명령으로 실행되는 것을 막는다).
pub fn allowed_agents(worker_agent: &str) -> Vec<&'static str> {
    AGENTS.iter().copied().filter(|a| *a != "shell" || worker_agent == "shell").collect()
}

/// 분할 결과 검증: 빈 값·중복 제목 제거, 허용되지 않은 agent 대체, 개수 자르기.
pub fn clean_plan(
    data: Value,
    worker_agent: &str,
    max_tasks: usize,
) -> std::result::Result<Vec<PlannedTask>, FormatError> {
    let list = match data {
        Value::Object(mut m) => m.remove("tasks").unwrap_or(Value::Null),
        other => other,
    };
    let Value::Array(items) = list else {
        return Err(FormatError("{\"tasks\": [...]} 형식이 아닙니다".into()));
    };
    let allowed = allowed_agents(worker_agent);
    let mut tasks = Vec::new();
    let mut seen = HashSet::new();
    for item in items {
        let Value::Object(item) = item else { continue };
        let title = item.get("title").and_then(Value::as_str).unwrap_or("").trim().to_string();
        let text = item.get("input").and_then(Value::as_str).unwrap_or("").trim().to_string();
        if title.is_empty() || text.is_empty() || seen.contains(&title) {
            continue;
        }
        let agent = match item.get("agent").and_then(Value::as_str) {
            Some(a) if allowed.contains(&a) => a.to_string(),
            _ => worker_agent.to_string(),
        };
        seen.insert(title.clone());
        tasks.push(PlannedTask { title, input: text, agent });
        if tasks.len() == max_tasks {
            break;
        }
    }
    Ok(tasks)
}

/// 전체 작업(goal)을 하위 작업으로 나눈다.
///
/// 반환: [PlannedTask, ...]  (1개 이상, max_tasks 이하). 실패하면 Error::Manager.
pub fn plan_tasks(
    goal: &str,
    project_path: &Path,
    manager: &str,
    worker_agent: &str,
    max_tasks: usize,
) -> Result<Vec<PlannedTask>> {
    let mut asker = |p: &str| ask(manager, p, Some(project_path));
    plan_tasks_with(&mut asker, goal, project_path, manager, worker_agent, max_tasks)
}

/// plan_tasks 의 본체. asker 로 AI 호출을 바꿔 끼울 수 있다(테스트용).
pub fn plan_tasks_with(
    asker: &mut dyn FnMut(&str) -> Result<String>,
    goal: &str,
    project_path: &Path,
    manager: &str,
    worker_agent: &str,
    max_tasks: usize,
) -> Result<Vec<PlannedTask>> {
    check_manager(manager)?;
    if !AGENTS.contains(&worker_agent) {
        return Err(Error::Manager(format!(
            "알 수 없는 작업자 에이전트: {worker_agent} (가능: {})",
            AGENTS.join(", ")
        )));
    }
    if goal.trim().is_empty() {
        return Err(Error::Manager("전체 작업 내용이 비어 있습니다".into()));
    }
    if max_tasks < 1 {
        return Err(Error::Manager("max_tasks 는 1 이상이어야 합니다".into()));
    }
    let (files, count) = project_files(project_path);
    let data = json!({"request": "plan", "goal": goal.trim(), "max_tasks": max_tasks,
                      "worker_agent": worker_agent, "file_count": count, "files": files});
    let agents = allowed_agents(worker_agent).join("|");
    let (mt, fl) = (max_tasks.to_string(), FILE_LIST_LIMIT.to_string());
    let prompt = fill(
        PLAN_PROMPT,
        &data,
        &[("max_tasks", &mt), ("agents", &agents), ("worker_agent", worker_agent), ("file_limit", &fl)],
    );
    let tasks = ask_json(asker, manager, &prompt, &|d| clean_plan(d, worker_agent, max_tasks))?;
    if tasks.is_empty() {
        return Err(Error::Manager("관리 AI가 유효한 하위 작업을 하나도 만들지 못했습니다".into()));
    }
    Ok(tasks)
}

// ---------------------------------------------------------------------------
// 2) 변경 검토
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
pub struct Review {
    pub approve: bool,
    pub reason: String,
}

pub fn clean_review(data: Value) -> std::result::Result<Review, FormatError> {
    let approve = data.get("approve").and_then(Value::as_bool);
    let (Value::Object(m), Some(approve)) = (&data, approve) else {
        return Err(FormatError("{\"approve\": true|false, \"reason\": \"...\"} 형식이 아닙니다".into()));
    };
    let reason = m.get("reason").and_then(Value::as_str).unwrap_or("").trim().to_string();
    let reason = if reason.is_empty() { (if approve { "승인" } else { "거부" }).to_string() } else { reason };
    Ok(Review { approve, reason })
}

/// diff 가 너무 길면 앞 DIFF_LIMIT 글자 + "생략됨"
pub fn shorten_diff(diff: &str) -> String {
    let n = diff.chars().count();
    if n <= DIFF_LIMIT {
        return diff.to_string();
    }
    let cut: String = diff.chars().take(DIFF_LIMIT).collect();
    format!("{cut}\n... (이하 {}자 생략됨)\n", n - DIFF_LIMIT)
}

/// 완료된 하위 작업의 변경을 검토한다. 실패하면 Error::Manager.
pub fn review_task(task: &Task, diff: &str, manager: &str) -> Result<Review> {
    let cwd = task.worktree_path.clone().map(PathBuf::from);
    let mut asker = |p: &str| ask(manager, p, cwd.as_deref());
    review_task_with(&mut asker, task, diff, manager)
}

pub fn review_task_with(
    asker: &mut dyn FnMut(&str) -> Result<String>,
    task: &Task,
    diff: &str,
    manager: &str,
) -> Result<Review> {
    check_manager(manager)?;
    // AI에 묻기 전에 규칙으로 바로 판정하는 경우
    if diff.trim().is_empty() {
        return Ok(Review { approve: false, reason: "변경 없음".into() });
    }
    if task.status != "done" {
        return Ok(Review {
            approve: false, reason: format!("완료(done) 상태가 아닌 작업입니다: {}", task.status)
        });
    }
    let data = json!({"request": "review", "title": task.title, "input": task.prompt_or_command,
                      "diff": shorten_diff(diff)});
    ask_json(asker, manager, &fill(REVIEW_PROMPT, &data, &[]), &clean_review)
}

// ---------------------------------------------------------------------------
// 3) 충돌 부분만 해결
// ---------------------------------------------------------------------------

/// split_conflicts 의 결과 조각.
///
/// Text     : text 는 원문 그대로(충돌 블록 밖)
/// Conflict : ours/theirs(/base) 는 각 쪽 내용(줄바꿈 포함), text 는 표시 줄까지 포함한 원문
#[derive(Debug, Clone, PartialEq)]
pub enum Segment {
    Text(String),
    Conflict(ConflictBlock),
}

#[derive(Debug, Clone, PartialEq)]
pub struct ConflictBlock {
    pub text: String,
    pub ours: String,
    pub theirs: String,
    pub base: Option<String>,
    pub ours_label: String,
    pub theirs_label: String,
    /// 이 블록의 줄바꿈 문자(CRLF 파일이면 "\r\n")
    pub eol: String,
    /// 끝 표시(>>>>>>>) 줄이 파일 마지막이고 줄바꿈이 없음
    pub at_eof: bool,
}

impl Segment {
    pub fn text(&self) -> &str {
        match self {
            Segment::Text(t) => t,
            Segment::Conflict(c) => &c.text,
        }
    }
}

/// line 이 충돌 표시 mark(7글자)로 시작하는 표시 줄이면 표시 뒤의 이름(없으면 ""), 아니면 None.
fn marker<'a>(line: &'a str, mark: &str) -> Option<&'a str> {
    let rest = line.strip_prefix(mark)?;
    let body = rest.trim_end_matches(['\r', '\n']);
    if body.is_empty() {
        return Some("");
    }
    if mark != "=======" {
        return body.strip_prefix(' ');
    }
    None
}

/// 파일 내용을 일반 구간과 충돌 블록으로 나눈다. 표시가 짝이 맞지 않으면 None.
///
/// 지원 형식: 기본(<<<<<<< / ======= / >>>>>>>)과 diff3(||||||| base 구간 포함).
/// 일반 구간의 "=======" 한 줄(예: 마크다운 제목 밑줄)은 블록 밖이면 그냥 글로 본다.
pub fn split_conflicts(text: &str) -> Option<Vec<Segment>> {
    #[derive(PartialEq)]
    enum St {
        Plain,
        Ours,
        Base,
        Theirs,
    }
    let mut segments = Vec::new();
    let mut plain = String::new();
    let mut state = St::Plain;
    let mut raw = String::new();
    let (mut ours, mut theirs) = (String::new(), String::new());
    let mut base: Option<String> = None;
    let mut ours_label = String::new();
    let mut eol = "\n";

    for line in split_lines_keepends(text) {
        let start = marker(line, "<<<<<<<");
        let mid = marker(line, "=======");
        let bar = marker(line, "|||||||");
        let end = marker(line, ">>>>>>>");
        if state == St::Plain {
            if let Some(label) = start {
                if !plain.is_empty() {
                    segments.push(Segment::Text(std::mem::take(&mut plain)));
                }
                ours.clear();
                theirs.clear();
                base = None;
                ours_label = label.to_string();
                eol = if line.ends_with("\r\n") { "\r\n" } else { "\n" };
                raw = line.to_string();
                state = St::Ours;
            } else if end.is_some() || bar.is_some() {
                return None; // 시작 표시 없는 끝/기준 표시
            } else {
                plain.push_str(line);
            }
            continue;
        }
        raw.push_str(line);
        if start.is_some() {
            return None; // 블록 안에서 다시 시작(중첩)
        }
        match state {
            St::Ours => {
                if bar.is_some() {
                    base = Some(String::new());
                    state = St::Base;
                } else if mid.is_some() {
                    state = St::Theirs;
                } else if end.is_some() {
                    return None; // ======= 없이 끝남
                } else {
                    ours.push_str(line);
                }
            }
            St::Base => {
                if mid.is_some() {
                    state = St::Theirs;
                } else if bar.is_some() || end.is_some() {
                    return None;
                } else if let Some(b) = base.as_mut() {
                    b.push_str(line);
                }
            }
            St::Theirs => {
                if let Some(label) = end {
                    segments.push(Segment::Conflict(ConflictBlock {
                        text: std::mem::take(&mut raw),
                        ours: std::mem::take(&mut ours),
                        theirs: std::mem::take(&mut theirs),
                        base: base.take(),
                        ours_label: std::mem::take(&mut ours_label),
                        theirs_label: label.to_string(),
                        eol: eol.to_string(),
                        at_eof: !line.ends_with('\n'),
                    }));
                    state = St::Plain;
                } else if mid.is_some() || bar.is_some() {
                    return None;
                } else {
                    theirs.push_str(line);
                }
            }
            St::Plain => unreachable!(),
        }
    }
    if state != St::Plain {
        return None; // 끝 표시 없이 파일이 끝남
    }
    if !plain.is_empty() {
        segments.push(Segment::Text(plain));
    }
    Some(segments)
}

/// 해결 코드의 줄바꿈을 블록에 맞춘다(CRLF 파일, 마지막 줄 개행 없음).
fn fit_resolution(block: &ConflictBlock, resolved: &str) -> String {
    let mut body = resolved.replace("\r\n", "\n");
    if !body.is_empty() && !body.ends_with('\n') {
        body.push('\n');
    }
    if block.at_eof && body.ends_with('\n') {
        body.pop(); // 원래 파일 끝에 개행이 없었다
    }
    if block.eol == "\r\n" {
        body = body.replace('\n', "\r\n");
    }
    body
}

/// 일반 구간은 원문 그대로, 충돌 블록은 resolutions(블록 순서대로의 코드)로 바꿔 이어 붙인다.
pub fn apply_resolutions(segments: &[Segment], resolutions: &[String]) -> Result<String> {
    let blocks = segments.iter().filter(|s| matches!(s, Segment::Conflict(_))).count();
    if blocks != resolutions.len() {
        return Err(Error::Value(format!("충돌 블록 {blocks}개에 해결 코드 {}개", resolutions.len())));
    }
    let mut out = String::new();
    let mut it = resolutions.iter();
    for seg in segments {
        match seg {
            Segment::Text(t) => out.push_str(t),
            Segment::Conflict(c) => out.push_str(&fit_resolution(c, it.next().unwrap())),
        }
    }
    Ok(out)
}

fn marker_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?m)^(<<<<<<<|>>>>>>>|\|\|\|\|\|\|\|)( |\r?$)").unwrap())
}

fn mid_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?m)^=======\r?$").unwrap())
}

pub fn has_conflict_markers(text: &str, include_separator: bool) -> bool {
    marker_re().is_match(text) || (include_separator && mid_re().is_match(text))
}

fn context_lines(text: &str, last: bool) -> String {
    let lines = split_lines_keepends(text);
    if last {
        lines[lines.len().saturating_sub(CONTEXT_LINES)..].concat()
    } else {
        lines[..lines.len().min(CONTEXT_LINES)].concat()
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Resolution {
    Resolved(String),
    Unresolvable(String),
}

pub fn clean_resolution(data: Value) -> std::result::Result<Resolution, FormatError> {
    if let Value::Object(m) = &data {
        if let Some(Value::String(code)) = m.get("resolved") {
            if has_conflict_markers(code, true) {
                return Err(FormatError("해결 코드에 충돌 표시가 남아 있습니다".into()));
            }
            return Ok(Resolution::Resolved(code.clone()));
        }
        if let Some(v) = m.get("unresolvable") {
            let why = v.as_str().map(String::from).unwrap_or_else(|| v.to_string());
            return Ok(Resolution::Unresolvable(why));
        }
    }
    Err(FormatError("{\"resolved\": \"...\"} 또는 {\"unresolvable\": \"...\"} 형식이 아닙니다".into()))
}

/// resolve_conflict 에 넘기는 병합 정보
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ConflictContext {
    pub base_branch: String,
    pub branch: String,
    pub task_title: String,
    pub task_input: String,
}

/// 충돌 표시가 들어 있는 파일 내용 text 의 충돌 블록만 해결한 전체 내용을 돌려준다.
///
/// 충돌 블록마다 따로 AI에 묻고, 일반 구간은 AI에게 보내거나 다시 쓰게 하지 않는다.
/// 블록 하나라도 해결할 수 없거나, AI 호출이 실패하거나, 결과에 충돌 표시가 남으면 None
/// (부분 해결 금지). 오류를 내지 않는다.
pub fn resolve_conflict(path: &str, text: &str, context: &ConflictContext, manager: &str) -> Option<String> {
    let mut asker = |p: &str| ask(manager, p, None);
    resolve_conflict_with(&mut asker, path, text, context, manager)
}

pub fn resolve_conflict_with(
    asker: &mut dyn FnMut(&str) -> Result<String>,
    path: &str,
    text: &str,
    context: &ConflictContext,
    manager: &str,
) -> Option<String> {
    if !MANAGER_KINDS.contains(&manager) {
        return None;
    }
    if text.contains('\0') || text.chars().count() > CONFLICT_FILE_LIMIT {
        return None; // 바이너리이거나 너무 큰 파일은 AI에 보내지 않는다
    }
    let segments = split_conflicts(text)?;
    let mut resolutions = Vec::new();
    for (i, seg) in segments.iter().enumerate() {
        let Segment::Conflict(block) = seg else { continue };
        let before = match i.checked_sub(1).map(|j| &segments[j]) {
            Some(Segment::Text(t)) => t.as_str(),
            _ => "",
        };
        let after = match segments.get(i + 1) {
            Some(Segment::Text(t)) => t.as_str(),
            _ => "",
        };
        let data = json!({"request": "resolve", "path": path,
            "base_branch": context.base_branch, "branch": context.branch,
            "task_title": context.task_title, "task_input": context.task_input,
            "ours_label": block.ours_label, "theirs_label": block.theirs_label,
            "before": context_lines(before, true), "ours": block.ours,
            "base": block.base, "theirs": block.theirs, "after": context_lines(after, false)});
        match ask_json(asker, manager, &fill(RESOLVE_PROMPT, &data, &[]), &clean_resolution) {
            Ok(Resolution::Resolved(code)) => resolutions.push(code),
            _ => return None,
        }
    }
    let result = apply_resolutions(&segments, &resolutions).ok()?;
    if has_conflict_markers(&result, false) {
        return None;
    }
    Some(result)
}

// ---------------------------------------------------------------------------
// pipeline 이 쓰는 관리 AI 인터페이스(테스트는 가짜로 바꿔 끼운다)
// ---------------------------------------------------------------------------

pub trait ManagerApi: Send + Sync {
    fn plan_tasks(
        &self,
        goal: &str,
        project_path: &Path,
        manager: &str,
        worker_agent: &str,
        max_tasks: usize,
    ) -> Result<Vec<PlannedTask>>;
    fn review_task(&self, task: &Task, diff: &str, manager: &str) -> Result<Review>;
    fn resolve_conflict(&self, path: &str, text: &str, context: &ConflictContext, manager: &str) -> Option<String>;
}

/// 실제 관리 AI(mock/claude/codex)
pub struct AiManager;

impl ManagerApi for AiManager {
    fn plan_tasks(
        &self,
        goal: &str,
        project_path: &Path,
        manager: &str,
        worker_agent: &str,
        max_tasks: usize,
    ) -> Result<Vec<PlannedTask>> {
        plan_tasks(goal, project_path, manager, worker_agent, max_tasks)
    }
    fn review_task(&self, task: &Task, diff: &str, manager: &str) -> Result<Review> {
        review_task(task, diff, manager)
    }
    fn resolve_conflict(&self, path: &str, text: &str, context: &ConflictContext, manager: &str) -> Option<String> {
        resolve_conflict(path, text, context, manager)
    }
}
