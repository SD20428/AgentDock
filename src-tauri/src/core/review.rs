//! Session notes (written by the user) and result review (collected facts).
//!
//! Notes — goal, success criteria, verification command, memo, tags, archived —
//! are stored apart from the collected snapshot and are never mixed with it.
//! A stored verification command is only text: nothing here runs it.
//!
//! Review gathers what was actually collected for a session:
//! * Git state of its folder now, compared with the baseline taken when the
//!   session started (files already dirty then are not attributed to it; with
//!   no baseline everything is "current working-tree change");
//! * other sessions that worked in the same work tree at the same time;
//! * file-change and command events from the adapters (Codex exit codes,
//!   Claude Code tool reports) and, for a managed session started with a
//!   command, that process' own exit code;
//! * the verification status of the noted command: pass / fail / not run /
//!   unknown. A process exit code is never taken as "tests passed" unless the
//!   session's own command *is* the verification command.

use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::core::event::{types, AgentDockEvent};
use crate::core::session::SessionSnapshot;
use crate::security::mask_secrets;
use crate::storage::StorageManager;
use crate::workspace::git::{self, GitBaseline};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct SessionNotes {
    #[serde(default)]
    pub goal: String,
    #[serde(default)]
    pub success_criteria: String,
    /// Stored only; never executed by AgentDock.
    #[serde(default)]
    pub verify_command: String,
    #[serde(default)]
    pub memo: String,
    #[serde(default)]
    pub tags: Vec<String>,
    /// Hidden from the default session list (no process or data is touched).
    #[serde(default)]
    pub archived: bool,
    #[serde(default)]
    pub updated_at: String,
}

impl SessionNotes {
    pub fn validated(mut self) -> Result<Self, String> {
        let limit = |v: &str, n: usize, what: &str| {
            if v.chars().count() > n {
                Err(format!("{what}은(는) {n}자 이하여야 합니다"))
            } else {
                Ok(())
            }
        };
        self.goal = self.goal.trim().to_string();
        self.success_criteria = self.success_criteria.trim().to_string();
        self.verify_command = mask_secrets(self.verify_command.trim());
        limit(&self.goal, 500, "목적")?;
        limit(&self.success_criteria, 2000, "성공 조건")?;
        limit(&self.verify_command, 1000, "검증 명령")?;
        limit(&self.memo, 10_000, "메모")?;
        let mut tags: Vec<String> = Vec::new();
        for t in self
            .tags
            .iter()
            .map(|t| t.trim().trim_start_matches('#').to_string())
        {
            if t.is_empty() || tags.iter().any(|x| x.eq_ignore_ascii_case(&t)) {
                continue;
            }
            limit(&t, 40, "태그")?;
            tags.push(t);
        }
        if tags.len() > 20 {
            return Err("태그는 20개 이하여야 합니다".into());
        }
        self.tags = tags;
        self.updated_at = crate::core::event::now_rfc3339();
        Ok(self)
    }
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct CommandRun {
    pub event_id: Option<String>,
    /// Event time (or process end time for the session's own command).
    pub at: Option<String>,
    /// codex_jsonl | claude_hook | session_process
    pub source: String,
    pub command: String,
    /// The command text was clipped in the event (prefix only).
    pub truncated: bool,
    /// pass | fail | unknown
    pub status: String,
    pub exit_code: Option<i64>,
    /// Why this status (what the evidence is).
    pub evidence: String,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct FileEvent {
    pub event_id: String,
    pub at: String,
    pub path: String,
    pub kind: String,
    pub source: String,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct ReviewFile {
    pub status: String,
    pub path: String,
    /// after_start | before_start | unknown | no_baseline
    pub attribution: String,
    /// An adapter event of this session reported touching this file.
    pub reported_by_session: bool,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct SharedSession {
    pub id: String,
    pub name: String,
    pub live: bool,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Verification {
    pub command: Option<String>,
    /// pass | fail | not_run | unknown | not_set
    pub status: String,
    pub reason: String,
    pub matched: Option<CommandRun>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct SessionReview {
    pub session_id: String,
    pub cwd: Option<String>,
    pub state: String,
    pub live: bool,
    pub exit_code: Option<i64>,
    pub ended_at: Option<String>,
    pub toplevel: Option<String>,
    pub branch: Option<String>,
    /// Some(true) when the folder is a linked Git worktree.
    pub is_worktree: Option<bool>,
    pub git_error: Option<String>,
    pub baseline: Option<GitBaseline>,
    pub files: Vec<ReviewFile>,
    pub files_truncated: bool,
    pub commits_since_start: Vec<String>,
    pub shared_sessions: Vec<SharedSession>,
    pub file_events: Vec<FileEvent>,
    pub commands: Vec<CommandRun>,
    /// The session has a source that reports command executions.
    pub collects_commands: bool,
    pub verification: Verification,
    pub notes: SessionNotes,
}

fn norm_cmd(c: &str) -> String {
    c.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn str_of<'a>(p: &'a Value, k: &str) -> Option<&'a str> {
    p.get(k).and_then(Value::as_str)
}

/// Command executions reported by adapter events.
pub fn command_runs(events: &[AgentDockEvent]) -> Vec<CommandRun> {
    let mut out = Vec::new();
    for e in events
        .iter()
        .filter(|e| e.event_type == types::AGENT_TOOL_COMPLETED)
    {
        let p = &e.payload;
        let tool = str_of(p, "tool_name").unwrap_or("");
        let (command, truncated) = match str_of(p, "command") {
            Some(c) => (c.to_string(), c.ends_with('…')),
            None => {
                // Events recorded before `command` was added: the summary prefix.
                let s = str_of(p, "summary").unwrap_or("");
                match s
                    .strip_prefix("Bash: ")
                    .or_else(|| s.strip_prefix("command: "))
                {
                    Some(c) if tool == "Bash" || tool == "command_execution" => {
                        (c.to_string(), true)
                    }
                    _ => continue,
                }
            }
        };
        let exit = p.get("exit_code").and_then(Value::as_i64);
        let (status, evidence) = match (
            exit,
            p.get("success").and_then(Value::as_bool),
            str_of(p, "result_source"),
        ) {
            (Some(0), _, _) => (
                "pass",
                "종료 코드 0 (어댑터가 보고한 명령 종료 코드)".to_string(),
            ),
            (Some(c), _, _) => (
                "fail",
                format!("종료 코드 {c} (어댑터가 보고한 명령 종료 코드)"),
            ),
            (None, Some(true), Some("claude_hook")) => (
                "pass",
                "Claude Code가 도구 오류 없이 완료했다고 보고 (PostToolUse — 종료 코드는 미수집)"
                    .to_string(),
            ),
            (None, Some(false), Some("claude_hook")) => (
                "fail",
                "Claude Code가 도구 실패로 보고 (PostToolUseFailure)".to_string(),
            ),
            _ => (
                "unknown",
                "실행 결과(종료 코드)가 수집되지 않았습니다".to_string(),
            ),
        };
        out.push(CommandRun {
            event_id: Some(e.event_id.clone()),
            at: Some(e.timestamp.clone()),
            source: e.source.clone(),
            command,
            truncated,
            status: status.into(),
            exit_code: exit,
            evidence,
        });
    }
    out.sort_by(|a, b| a.at.cmp(&b.at));
    out
}

pub fn file_events(events: &[AgentDockEvent]) -> Vec<FileEvent> {
    let mut out = Vec::new();
    for e in events
        .iter()
        .filter(|e| e.event_type == types::AGENT_TOOL_COMPLETED)
    {
        for f in e
            .payload
            .get("files")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            if let Some(path) = f.get("path").and_then(Value::as_str) {
                out.push(FileEvent {
                    event_id: e.event_id.clone(),
                    at: e.timestamp.clone(),
                    path: path.to_string(),
                    kind: f
                        .get("kind")
                        .and_then(Value::as_str)
                        .unwrap_or("update")
                        .into(),
                    source: e.source.clone(),
                });
            }
        }
    }
    out.sort_by(|a, b| a.at.cmp(&b.at));
    out
}

/// Status of the noted verification command from collected runs only.
pub fn verification(
    notes: &SessionNotes,
    runs: &[CommandRun],
    collects: bool,
    live: bool,
) -> Verification {
    let cmd = notes.verify_command.trim();
    if cmd.is_empty() {
        return Verification {
            command: None,
            status: "not_set".into(),
            reason: "검증 명령이 메모에 없습니다".into(),
            matched: None,
        };
    }
    let want = norm_cmd(cmd);
    let matched = runs
        .iter()
        .rev()
        .find(|r| {
            let have = norm_cmd(&r.command);
            have.contains(&want) || (r.truncated && want.starts_with(have.trim_end_matches('…')))
        })
        .cloned();
    let (status, reason) = match &matched {
        Some(r) => (r.status.clone(), format!("수집된 실행과 일치 — {}", r.evidence)),
        None if collects && live => (
            "not_run".into(),
            "아직 수집된 실행 기록에 이 명령이 없습니다 (저장된 명령은 자동 실행되지 않음)".into(),
        ),
        None if collects => (
            "not_run".into(),
            "수집된 실행 기록에 이 명령이 없습니다 (저장된 명령은 자동 실행되지 않음)".into(),
        ),
        None => (
            "unknown".into(),
            "이 세션은 명령 실행 결과를 수집하지 않습니다 (대화형 터미널 입력은 명령 단위로 기록되지 않음)".into(),
        ),
    };
    Verification {
        command: Some(cmd.to_string()),
        status,
        reason,
        matched,
    }
}

fn overlaps(a: &SessionSnapshot, b: &SessionSnapshot) -> bool {
    let start = |s: &SessionSnapshot| s.started_at.clone().unwrap_or_else(|| s.created_at.clone());
    let end = |s: &SessionSnapshot| {
        if s.live {
            "9999".to_string()
        } else {
            s.ended_at.clone().unwrap_or_else(|| "9999".into())
        }
    };
    start(a) <= end(b) && start(b) <= end(a)
}

fn path_matches(event_path: &str, rel: &str, top: &str) -> bool {
    let e = event_path.replace('\\', "/");
    let r = rel.replace('\\', "/");
    e == r
        || e.ends_with(&format!("/{r}"))
        || git::same_path(&e, &format!("{}/{r}", top.replace('\\', "/")))
}

pub fn build(
    storage: &StorageManager,
    snap: &SessionSnapshot,
    all_sessions: &[SessionSnapshot],
) -> SessionReview {
    let notes = storage
        .get_notes(&snap.id)
        .ok()
        .flatten()
        .unwrap_or_default();
    let events = storage
        .list_events(Some(&snap.id), None, 2000)
        .unwrap_or_default();
    let mut runs = command_runs(&events);
    // A managed session started with a command: that process' exit code is the
    // result of exactly that command.
    if snap.kind == "managed" && snap.adapter.is_none() && !snap.live {
        if let (Some(c), Some(code)) = (&snap.command, snap.exit_code) {
            runs.push(CommandRun {
                event_id: None,
                at: snap.ended_at.clone(),
                source: "session_process".into(),
                command: c.clone(),
                truncated: false,
                status: if code == 0 { "pass" } else { "fail" }.into(),
                exit_code: Some(code),
                evidence: format!("이 세션 프로세스(명령 자체)의 종료 코드 {code}"),
            });
        }
    }
    let collects = !runs.is_empty()
        || matches!(snap.agent.as_deref(), Some("claude_code" | "codex"))
        || (snap.kind == "managed" && snap.command.is_some() && snap.adapter.is_none());
    let files_ev = file_events(&events);

    let mut review = SessionReview {
        session_id: snap.id.clone(),
        cwd: snap.cwd.clone(),
        state: snap.state.as_str().to_string(),
        live: snap.live,
        exit_code: snap.exit_code,
        ended_at: snap.ended_at.clone(),
        toplevel: None,
        branch: None,
        is_worktree: None,
        git_error: None,
        baseline: snap.git_baseline.clone(),
        files: vec![],
        files_truncated: false,
        commits_since_start: vec![],
        shared_sessions: vec![],
        file_events: files_ev,
        commands: runs.clone(),
        collects_commands: collects,
        verification: verification(&notes, &runs, collects, snap.live),
        notes,
    };

    let Some(cwd) = snap.cwd.as_deref().filter(|c| Path::new(c).is_dir()) else {
        review.git_error = Some(match &snap.cwd {
            Some(c) => format!("작업 폴더에 접근할 수 없습니다: {c}"),
            None => "작업 폴더가 기록되지 않았습니다".into(),
        });
        return review;
    };
    let Some(now) = git::baseline(Path::new(cwd)) else {
        review.git_error = Some("Git 작업 트리가 아니거나 git을 실행할 수 없습니다".into());
        return review;
    };
    review.toplevel = Some(now.toplevel.clone());
    review.branch = now.branch.clone();
    review.is_worktree = git::list_worktrees(Path::new(&now.toplevel), false)
        .ok()
        .and_then(|ws| {
            ws.into_iter()
                .find(|w| git::same_path(&w.path, &now.toplevel))
        })
        .map(|w| !w.is_main);
    let base = snap
        .git_baseline
        .as_ref()
        .filter(|b| git::same_path(&b.toplevel, &now.toplevel));
    match git::changes(Path::new(&now.toplevel), git::MAX_CHANGED_FILES) {
        Ok(ch) => {
            review.files_truncated = ch.truncated;
            review.files = ch
                .files
                .into_iter()
                .map(|f| {
                    let attribution = match base {
                        None => "no_baseline",
                        Some(b) if b.dirty.iter().any(|d| d == &f.path) => "before_start",
                        Some(b) if b.truncated => "unknown",
                        Some(_) => "after_start",
                    };
                    let reported = review
                        .file_events
                        .iter()
                        .any(|e| path_matches(&e.path, &f.path, &now.toplevel));
                    ReviewFile {
                        status: f.status,
                        attribution: attribution.into(),
                        reported_by_session: reported,
                        path: f.path,
                    }
                })
                .collect();
        }
        Err(e) => review.git_error = Some(e),
    }
    if let Some(head) = base.and_then(|b| b.head.as_deref()) {
        review.commits_since_start =
            git::commits_since(Path::new(&now.toplevel), head).unwrap_or_default();
    }
    review.shared_sessions = all_sessions
        .iter()
        .filter(|o| o.id != snap.id)
        .filter(|o| {
            o.cwd
                .as_deref()
                .is_some_and(|c| git::path_within(c, &now.toplevel))
        })
        .filter(|o| overlaps(snap, o))
        .map(|o| SharedSession {
            id: o.id.clone(),
            name: o.name.clone(),
            live: o.live,
        })
        .take(20)
        .collect();
    review
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::event::{sources, Confidence};
    use serde_json::json;

    fn ev(payload: Value) -> AgentDockEvent {
        AgentDockEvent::new(
            "h",
            None,
            "s",
            sources::CODEX_JSONL,
            types::AGENT_TOOL_COMPLETED,
            Confidence::Observed,
            payload,
        )
    }

    #[test]
    fn verification_statuses() {
        let runs = command_runs(&[
            ev(json!({"tool_name":"command_execution","command":"npm test","exit_code":1})),
            ev(
                json!({"tool_name":"Bash","command":"cargo test --all","success":true,"result_source":"claude_hook"}),
            ),
            ev(json!({"tool_name":"command_execution","command":"pytest -q"})),
            ev(json!({"tool_name":"Read","summary":"Read: a.rs"})),
        ]);
        assert_eq!(runs.len(), 3);
        let n = |c: &str| SessionNotes {
            verify_command: c.into(),
            ..Default::default()
        };
        assert_eq!(
            verification(&n("npm  test"), &runs, true, false).status,
            "fail"
        );
        assert_eq!(
            verification(&n("cargo test"), &runs, true, false).status,
            "pass"
        );
        assert_eq!(
            verification(&n("pytest -q"), &runs, true, false).status,
            "unknown",
            "no exit code collected"
        );
        assert_eq!(
            verification(&n("make check"), &runs, true, false).status,
            "not_run"
        );
        assert_eq!(
            verification(&n("make check"), &[], false, false).status,
            "unknown"
        );
        assert_eq!(verification(&n(""), &runs, true, false).status, "not_set");
    }

    #[test]
    fn notes_validation() {
        let n = SessionNotes {
            tags: vec![" #a ".into(), "A".into(), "".into(), "b".into()],
            verify_command: "pytest --token=abcdef123456".into(),
            ..Default::default()
        }
        .validated()
        .unwrap();
        assert_eq!(n.tags, vec!["a", "b"]);
        assert!(!n.verify_command.contains("abcdef123456"));
        assert!(SessionNotes {
            goal: "x".repeat(501),
            ..Default::default()
        }
        .validated()
        .is_err());
    }
}
