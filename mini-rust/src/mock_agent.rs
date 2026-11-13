//! 시연용 가짜 AI 에이전트.
//!
//! `agentdock mock-agent "<프롬프트>"`
//!
//!  - 1~3초 동안 진행 로그를 출력한다(AGENTDOCK_MOCK_DELAY 로 시간을 바꿀 수 있다).
//!  - 프롬프트에 파일 경로(예: notes.txt, src/app.py)가 있으면 그 파일 끝에 한 줄을 덧붙인다.
//!    경로가 없으면 mock_notes/<작업ID>.md 를 만든다.
//!  - 프롬프트에 '실패' 또는 'fail' 이 있으면 오류를 출력하고 종료 코드 1로 끝난다.
//!
//! 현재 폴더(= 작업의 worktree)만 고친다.
use std::io::Write;
use std::path::{Component, Path};
use std::sync::OnceLock;
use std::time::Duration;

use regex::Regex;

const STEPS: &[&str] =
    &["요청을 읽는 중", "프로젝트 파일을 살펴보는 중", "변경 내용을 작성하는 중", "결과를 검토하는 중"];

/// 경로 글자(앞에 이 글자가 붙어 있으면 경로의 시작이 아니다)
fn is_path_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '/' | '-')
}

fn path_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^[A-Za-z0-9_.-]+(?:/[A-Za-z0-9_.-]+)*\.[A-Za-z][A-Za-z0-9]*").unwrap())
}

/// 프롬프트에서 안전한 상대 경로만 골라낸다('..' 이 들어간 경로는 제외).
///
/// Python 버전의 (?<![A-Za-z0-9_./-]) 뒤돌아보기 대신, 경로 글자가 앞에 없는 위치에서만 맞춰 본다.
pub fn find_paths(prompt: &str) -> Vec<String> {
    let mut paths: Vec<String> = Vec::new();
    let mut prev: Option<char> = None;
    let mut skip_until = 0;
    for (i, c) in prompt.char_indices() {
        if i >= skip_until
            && !prev.is_some_and(is_path_char)
            && let Some(m) = path_re().find(&prompt[i..])
        {
            let p = m.as_str().to_string();
            skip_until = i + m.end();
            let bad = Path::new(&p).components().any(|c| matches!(c, Component::ParentDir));
            if !bad && !paths.contains(&p) {
                paths.push(p);
            }
        }
        prev = Some(c);
    }
    paths
}

/// 파일 종류별 주석 기호(덧붙인 줄이 그 언어의 문법을 깨지 않게)
fn comment_prefix(path: &Path) -> &'static str {
    match path.extension().and_then(|e| e.to_str()) {
        Some("py" | "sh") => "# ",
        Some("c" | "h" | "js" | "ts" | "java" | "rs") => "// ",
        Some("css") => "/* ",
        _ => "- ",
    }
}

fn random_delay() -> f64 {
    let nanos =
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.subsec_nanos()).unwrap_or(0);
    1.0 + (nanos % 2000) as f64 / 1000.0
}

/// mock 에이전트 본체. 종료 코드를 돌려준다.
pub fn main(args: &[String]) -> i32 {
    let prompt = args.join(" ").trim().to_string();
    let task = std::env::var("AGENTDOCK_TASK_ID").unwrap_or_else(|_| "t0".into());
    let delay =
        std::env::var("AGENTDOCK_MOCK_DELAY").ok().and_then(|s| s.parse::<f64>().ok()).unwrap_or_else(random_delay);
    let out = |s: String| {
        let mut o = std::io::stdout();
        let _ = writeln!(o, "{s}");
        let _ = o.flush();
    };
    let err = |s: String| {
        let mut e = std::io::stderr();
        let _ = writeln!(e, "{s}");
        let _ = e.flush();
    };

    out(format!("[mock {task}] 프롬프트: {prompt}"));
    for (i, step) in STEPS.iter().enumerate() {
        std::thread::sleep(Duration::from_secs_f64((delay / STEPS.len() as f64).max(0.0)));
        out(format!("[mock {task}] {}/{} {step}...", i + 1, STEPS.len()));
    }

    if prompt.contains("실패") || prompt.to_lowercase().contains("fail") {
        err(format!("[mock {task}] 오류: 요청에 따라 일부러 실패합니다"));
        return 1;
    }

    let mut targets = find_paths(&prompt);
    if targets.is_empty() {
        targets.push(format!("mock_notes/{task}.md"));
    }
    let root = match std::env::current_dir().and_then(std::fs::canonicalize) {
        Ok(r) => r,
        Err(e) => {
            err(format!("[mock {task}] 작업 폴더를 알 수 없습니다: {e}"));
            return 1;
        }
    };
    for rel in targets {
        let target = root.join(&rel);
        if let Some(parent) = target.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        // 심볼릭 링크 등으로 작업 폴더 밖을 가리키면 건너뛴다
        let real_parent = target.parent().and_then(|p| std::fs::canonicalize(p).ok());
        if !real_parent.is_some_and(|p| p.starts_with(&root)) {
            err(format!("[mock {task}] 작업 폴더 밖의 경로는 건너뜁니다: {rel}"));
            continue;
        }
        let existed = target.exists();
        let prefix = comment_prefix(&target);
        let suffix = if prefix == "/* " { " */" } else { "" };
        let res = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&target)
            .and_then(|mut f| writeln!(f, "{prefix}{task}: {prompt}{suffix}"));
        match res {
            Ok(()) => out(format!("[mock {task}] {}: {rel}", if existed { "수정" } else { "생성" })),
            Err(e) => {
                err(format!("[mock {task}] 쓰기 실패: {rel} ({e})"));
                return 1;
            }
        }
    }
    out(format!("[mock {task}] 완료"));
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_safe_relative_paths() {
        assert_eq!(find_paths("app.py 에 로그인 추가"), vec!["app.py"]);
        assert_eq!(find_paths("src/app.py 와 README.md 수정, src/app.py 다시"), vec!["src/app.py", "README.md"]);
        assert_eq!(find_paths("../etc/passwd.txt 고치기"), Vec::<String>::new());
        assert_eq!(find_paths("a/../b.txt"), Vec::<String>::new());
        assert_eq!(find_paths("app.py에 추가"), vec!["app.py"]);
        assert_eq!(find_paths("버전 1.2 올리기"), Vec::<String>::new());
        assert_eq!(find_paths("/abs/path.txt"), Vec::<String>::new());
    }
}
