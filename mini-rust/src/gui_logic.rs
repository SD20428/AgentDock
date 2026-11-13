//! GUI 에서 쓰는, 화면(egui)과 무관한 판단과 문자열 만들기.
//!
//! 화면 라이브러리 없이 테스트할 수 있다. gui.rs 는 이 함수들의 결과를 위젯에 옮기기만 한다.
//! 자동 흐름(pipeline) 이벤트를 글로 바꾸는 pipeline_event_lines 는 CLI(auto)도 함께 쓴다.
use crate::actions::REPO_CREATED_MSG;
use crate::db::{Task, run_status_label, status_label, task_label};
use crate::overlap::{CheckResult, josa};
use crate::pipeline::PipelineEvent;

/// 상태별 글자색(RGB)
pub fn status_color(status: &str) -> [u8; 3] {
    match status {
        "queued" => [0x6b, 0x72, 0x80],    // 회색
        "running" => [0x25, 0x63, 0xeb],   // 파랑
        "done" => [0x16, 0xa3, 0x4a],      // 초록
        "failed" => [0xdc, 0x26, 0x26],    // 빨강
        "cancelled" => [0xd9, 0x77, 0x06], // 주황
        "merged" => [0x7c, 0x3a, 0xed],    // 보라
        "rejected" => [0x92, 0x40, 0x0e],  // 갈색
        "conflict" => [0xbe, 0x12, 0x3c],  // 진홍
        _ => [0x6b, 0x72, 0x80],
    }
}

/// 끝나서 diff 를 다시 읽을 상태
pub const FINISHED_STATUSES: &[&str] = &["done", "failed", "cancelled"];
/// 병합 확인 창에 보여 줄 파일 수
pub const MERGE_LIST_LIMIT: usize = 15;

/// 작업 표 한 줄: (ID, 제목, 에이전트, 상태, 브랜치)
pub fn task_row(task: &Task) -> [String; 5] {
    [
        task_label(task.id),
        task.title.clone(),
        task.agent.clone(),
        status_label(&task.status),
        task.branch.clone().unwrap_or_else(|| "-".into()),
    ]
}

/// 아래 상태 표시줄. busy: 이 창에서 시작한 실행 스레드가 살아 있는지.
/// idle: 실행 중이 아닐 때 보여 줄 글(마지막 전체 작업 결과 요약 등).
pub fn status_bar_text(tasks: &[Task], busy: bool, idle: &str) -> String {
    let running = tasks.iter().filter(|t| t.status == "running").count();
    if running > 0 || busy { format!("실행 중 {running}개") } else { idle.to_string() }
}

/// 로그 줄 색 태그: stderr(빨강), system(회색), 나머지는 기본색(None).
pub fn log_tag(stream: &str) -> Option<&'static str> {
    match stream {
        "stderr" => Some("stderr"),
        "system" => Some("system"),
        _ => None,
    }
}

pub fn diff_line_tag(line: &str) -> Option<&'static str> {
    if line.starts_with('+') && !line.starts_with("+++") {
        Some("add")
    } else if line.starts_with('-') && !line.starts_with("---") {
        Some("del")
    } else if line.starts_with("@@") {
        Some("hunk")
    } else {
        None
    }
}

/// diff 문자열 → [(줄, 태그), ...]. 비어 있으면 안내 문구 한 줄.
pub fn diff_chunks(diff: &str) -> Vec<(String, Option<&'static str>)> {
    let chunks: Vec<_> =
        crate::util::split_lines_keepends(diff).into_iter().map(|l| (l.to_string(), diff_line_tag(l))).collect();
    if chunks.is_empty() { vec![("변경된 파일이 없습니다.\n".into(), None)] } else { chunks }
}

/// check_project() 결과 → 겹침 경고 탭에 넣을 [(문자열, 태그), ...]
pub fn overlap_chunks(result: &CheckResult) -> Vec<(String, Option<&'static str>)> {
    let tasks = if result.tasks.is_empty() { "없음".to_string() } else { result.tasks.join(", ") };
    let mut chunks = vec![(
        format!(
            "검사한 작업: {tasks}\n변경 파일 {}개, 겹치는 파일 {}개\n\n",
            result.summary.files, result.summary.conflicts
        ),
        None,
    )];
    if result.warnings.is_empty() {
        chunks.push(("겹치는 파일이 없습니다. 어떤 순서로 병합해도 됩니다.\n".into(), None));
    }
    for w in &result.warnings {
        chunks.push((format!("⚠ {w}\n"), Some("warn")));
    }
    chunks
}

/// 병합할 수 없으면 그 이유(경고 문구), 할 수 있으면 None.
pub fn merge_block_reason(task: &Task) -> Option<String> {
    if task.status != "done" {
        return Some(format!("{} 완료 상태가 아닙니다.", josa(&task_label(task.id), "은", "는")));
    }
    None
}

/// 병합 승인 창 본문. 파일이 많으면 limit 개까지만 보여 준다.
pub fn merge_confirm_message(task: &Task, files: &[String], limit: usize) -> String {
    let mut listing: String = files.iter().take(limit).map(|f| format!("  {f}")).collect::<Vec<_>>().join("\n");
    if listing.is_empty() {
        listing = "  (변경 없음)".into();
    }
    if files.len() > limit {
        listing.push_str(&format!("\n  ... 외 {}개", files.len() - limit));
    }
    format!("{} {}\n\n변경 파일:\n{listing}\n\n원본 저장소에 병합할까요?", task_label(task.id), task.title)
}

/// 폴더 경로 → 프로젝트 이름 기본값(마지막 폴더 이름).
pub fn default_project_name(path: &str) -> String {
    path.trim_end_matches('/').rsplit('/').next().unwrap_or("").to_string()
}

/// 작업 추가 창 입력 확인. (제목, 프롬프트/명령, 시간 제한) 또는 Err(안내 문구).
pub fn parse_task_form(title: &str, text: &str, timeout_text: &str) -> Result<(String, String, f64), String> {
    let (title, text) = (title.trim(), text.trim());
    if title.is_empty() || text.is_empty() {
        return Err("제목과 프롬프트/명령을 입력하세요.".into());
    }
    let timeout: f64 = timeout_text.trim().parse().map_err(|_| "시간 제한은 숫자로 입력하세요.".to_string())?;
    Ok((title.into(), text.into(), timeout))
}

/// '동시 실행' 칸 값 → 1 이상의 정수 또는 Err(안내 문구).
pub fn parse_parallel(text: &str) -> Result<usize, String> {
    match text.trim().parse::<i64>() {
        Ok(v) if v >= 1 => Ok(v as usize),
        _ => Err("동시 실행 수는 1 이상의 정수로 입력하세요.".into()),
    }
}

/// 창을 닫을 때 '실행 중인 작업을 취소하고 종료할까요?'를 물어야 하는지.
///
/// 이 창에서 시작한 실행이 돌고 있을 때만 묻는다(다른 터미널의 실행은 건드리지 않는다).
pub fn close_needs_confirm(running_count: usize, run_busy: bool) -> bool {
    running_count > 0 && run_busy
}

// ---------- 자동 흐름(pipeline) 이벤트 ----------

fn log_mark(stream: &str) -> char {
    match stream {
        "stderr" => '!',
        "system" => '*',
        _ => ' ',
    }
}

pub fn log_line(task_id: i64, stream: &str, line: &str) -> String {
    format!("[{}]{} {line}", task_label(task_id), log_mark(stream))
}

fn files_text(files: &[String]) -> String {
    if files.is_empty() { "-".into() } else { files.join(", ") }
}

/// pipeline 이벤트 하나 → 화면에 보여 줄 줄 목록(보여 줄 것이 없으면 빈 목록).
pub fn pipeline_event_lines(ev: &PipelineEvent) -> Vec<String> {
    match ev {
        PipelineEvent::Project { name, path, base_branch, created_repo } => {
            let mut lines = Vec::new();
            if *created_repo {
                lines.push(format!("* {REPO_CREATED_MSG} ({path})"));
            }
            lines.push(format!("* 프로젝트를 등록했습니다: {name} ({path}, 기준 브랜치 {base_branch})"));
            lines
        }
        PipelineEvent::Plan { run_id, tasks } => {
            let mut lines =
                vec![format!("[관리 AI] 전체 작업을 하위 작업 {}개로 나눴습니다 (run {run_id})", tasks.len())];
            lines.extend(tasks.iter().map(|t| format!("  {} ({}) {}", task_label(t.id), t.agent, t.title)));
            lines
        }
        PipelineEvent::TaskStatus { task_id, status } => {
            vec![format!("[{}] 상태: {}", task_label(*task_id), status_label(status))]
        }
        PipelineEvent::Log { task_id, stream, line } => vec![log_line(*task_id, stream, line)],
        PipelineEvent::Review { task_id, approve, reason } => {
            let verdict = if *approve { "승인" } else { "거부" };
            let tail = if reason.is_empty() { String::new() } else { format!(" — {reason}") };
            vec![format!("[관리 AI] {} 검토: {verdict}{tail}", task_label(*task_id))]
        }
        PipelineEvent::Merge { task_id, merged, resolved_files, unresolved_files } => {
            let label = task_label(*task_id);
            if *merged {
                let extra = if resolved_files.is_empty() { "" } else { " (충돌을 관리 AI가 해결)" };
                vec![format!("[병합] {label} 병합했습니다{extra}")]
            } else if !unresolved_files.is_empty() {
                vec![format!(
                    "[병합] {label} 충돌을 해결하지 못했습니다: {} → 병합을 취소하고 원래 상태로 되돌렸습니다",
                    files_text(unresolved_files)
                )]
            } else {
                vec![format!("[병합] {label} 병합하지 못했습니다(원본은 그대로)")]
            }
        }
        PipelineEvent::ConflictResolved { task_id, files } => {
            vec![format!("[관리 AI] {} 충돌 부분만 골라 해결했습니다: {}", task_label(*task_id), files_text(files))]
        }
        PipelineEvent::NeedsUser { .. } => needs_user_message(ev).lines().map(|l| format!("! {l}")).collect(),
        PipelineEvent::Finished(s) => {
            let note = s.note.as_deref().filter(|n| !n.is_empty()).map(|n| format!(" ({n})")).unwrap_or_default();
            let mut lines =
                vec![String::new(), format!("run {} 결과: {}{note}", s.run_id, run_status_label(&s.status))];
            for r in &s.results {
                let detail = [&r.merge, &r.reason, &r.review]
                    .iter()
                    .find_map(|x| x.as_deref().filter(|v| !v.is_empty()))
                    .unwrap_or("");
                let tail = if detail.is_empty() { String::new() } else { format!("  — {detail}") };
                lines.push(format!("  {}  {}  {}{tail}", task_label(r.task_id), status_label(&r.status), r.title));
            }
            lines
        }
    }
}

/// 충돌을 해결하지 못해 사용자 확인이 필요할 때 알림 본문(작업 ID, 충돌 파일, 직접 해결 방법).
pub fn needs_user_message(ev: &PipelineEvent) -> String {
    let PipelineEvent::NeedsUser { task_id, title, branch, reason, how, .. } = ev else { return String::new() };
    let label = task_label(*task_id);
    format!(
        "사용자 확인 필요: {label} {title}\n이유: {reason}\n원본은 {label} 병합 전 상태 그대로이고, 브랜치 {branch} 는 남겨 두었습니다.\n직접 해결하려면: {how}  (충돌 파일을 고친 뒤 git add, git commit)"
    )
}

/// 자동 흐름이 끝났을 때 경고 창을 띄워야 하는지(완료가 아니면).
pub fn run_finished_is_alert(status: &str) -> bool {
    status != "done"
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pipeline::{RunSummary, TaskResult};

    fn task(id: i64, status: &str) -> Task {
        Task { id, title: "제목".into(), agent: "mock".into(), status: status.into(), ..Default::default() }
    }

    #[test]
    fn rows_and_status_bar() {
        assert_eq!(task_row(&task(3, "running")), ["t3", "제목", "mock", "실행 중", "-"].map(String::from));
        assert_eq!(status_bar_text(&[task(1, "running"), task(2, "done")], false, "준비"), "실행 중 1개");
        assert_eq!(status_bar_text(&[task(2, "done")], false, "준비"), "준비");
        assert_eq!(status_bar_text(&[], true, "준비"), "실행 중 0개");
    }

    #[test]
    fn diff_tags() {
        let c = diff_chunks("--- a\n+++ b\n@@ -1 +1 @@\n-x\n+y\n z\n");
        let tags: Vec<_> = c.iter().map(|(_, t)| *t).collect();
        assert_eq!(tags, vec![None, None, Some("hunk"), Some("del"), Some("add"), None]);
        assert_eq!(diff_chunks("")[0].0, "변경된 파일이 없습니다.\n");
    }

    #[test]
    fn forms() {
        assert!(parse_task_form(" ", "x", "1").is_err());
        assert!(parse_task_form("a", "b", "abc").is_err());
        assert_eq!(parse_task_form(" a ", " b ", "60").unwrap(), ("a".into(), "b".into(), 60.0));
        assert_eq!(parse_parallel("3").unwrap(), 3);
        assert!(parse_parallel("0").is_err());
        assert!(parse_parallel("x").is_err());
        assert_eq!(default_project_name("/tmp/demo-shop/"), "demo-shop");
        assert!(close_needs_confirm(1, true));
        assert!(!close_needs_confirm(1, false));
    }

    #[test]
    fn merge_messages() {
        assert_eq!(merge_block_reason(&task(1, "failed")).unwrap(), "t1은 완료 상태가 아닙니다.");
        assert!(merge_block_reason(&task(1, "done")).is_none());
        let files: Vec<String> = (0..20).map(|i| format!("f{i}")).collect();
        let msg = merge_confirm_message(&task(2, "done"), &files, 15);
        assert!(msg.contains("... 외 5개"));
        assert!(merge_confirm_message(&task(2, "done"), &[], 15).contains("(변경 없음)"));
    }

    #[test]
    fn pipeline_lines() {
        let ev = PipelineEvent::Merge {
            task_id: 2,
            merged: true,
            resolved_files: vec!["app.py".into()],
            unresolved_files: vec![],
        };
        assert_eq!(pipeline_event_lines(&ev), vec!["[병합] t2 병합했습니다 (충돌을 관리 AI가 해결)"]);
        let ev = PipelineEvent::NeedsUser {
            task_id: 3,
            title: "쿠폰".into(),
            branch: "mini/t3-x".into(),
            files: vec!["app.py".into()],
            reason: "충돌 해결 실패: app.py".into(),
            how: "git -C /p merge mini/t3-x".into(),
        };
        let lines = pipeline_event_lines(&ev);
        assert!(lines[0].starts_with("! 사용자 확인 필요: t3 쿠폰"));
        assert!(lines.iter().any(|l| l.contains("git -C /p merge mini/t3-x")));
        let ev = PipelineEvent::Finished(RunSummary {
            run_id: 1,
            status: "needs_user".into(),
            note: Some("병합됨 1개, 충돌 1개".into()),
            results: vec![TaskResult {
                task_id: 1,
                title: "a".into(),
                status: "merged".into(),
                review: Some("승인".into()),
                merge: Some("병합됨".into()),
                reason: None,
            }],
        });
        let lines = pipeline_event_lines(&ev);
        assert_eq!(lines[1], "run 1 결과: 사용자 확인 필요 (병합됨 1개, 충돌 1개)");
        assert_eq!(lines[2], "  t1  병합됨  a  — 병합됨");
    }
}
