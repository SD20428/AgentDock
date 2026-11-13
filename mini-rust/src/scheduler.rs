//! 동시 실행 스케줄러.
//!
//! 대기열(status='queued')의 작업을 ID 순서대로 꺼내, 동시 실행 한도(기본 2) 안에서 실행한다.
//! 작업 하나마다 스레드 하나가 맡는다:
//!   worktree 만들기 → agentrun 으로 실행 → 로그 저장 → 결과 커밋 → 상태 기록
use std::collections::BTreeMap;
use std::panic::AssertUnwindSafe;
use std::path::Path;
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use rusqlite::types::Value as SqlValue;
use serde_json::Value;

use crate::db::{Database, RunFilter, Task, f, home_dir, task_label};
use crate::error::{Error, Result};
use crate::gitops;
use crate::overlap::josa;
use crate::runner::{build_command, child_env, is_agentrun_process, require_binary, run_agentrun};
use crate::util::{fmt_g, now};

pub const CANCEL_REQUESTED: &str = "취소 요청됨";

/// 화면에 알리는 일
#[derive(Debug, Clone, PartialEq)]
pub enum SchedEvent {
    /// (작업 ID, 새 상태)
    Status(i64, String),
    /// (작업 ID, stream, 줄)
    Log(i64, String, String),
    /// run_queued 가 끝남
    Finished,
}

pub type SchedCallback = Arc<dyn Fn(SchedEvent) + Send + Sync>;

struct Inner {
    db: Arc<Database>,
    parallel: usize,
    on_event: SchedCallback,
    /// 같은 저장소에 worktree 를 동시에 만들지 않는다
    git_lock: Mutex<()>,
    cond_lock: Mutex<()>,
    cond: Condvar,
}

#[derive(Clone)]
pub struct Scheduler {
    inner: Arc<Inner>,
}

impl Scheduler {
    pub fn new(db: Arc<Database>, parallel: usize, on_event: Option<SchedCallback>) -> Scheduler {
        Scheduler {
            inner: Arc::new(Inner {
                db,
                parallel: parallel.max(1),
                on_event: on_event.unwrap_or_else(|| Arc::new(|_| {})),
                git_lock: Mutex::new(()),
                cond_lock: Mutex::new(()),
                cond: Condvar::new(),
            }),
        }
    }

    /// 프로그램이 꺼져 'running' 으로 남은 작업을 'failed' 로 정리한다.
    pub fn recover_stale(&self) -> Result<Vec<i64>> {
        let db = &self.inner.db;
        let mut fixed = Vec::new();
        for t in db.list_tasks(None, Some("running"), RunFilter::Any)? {
            if is_agentrun_process(t.pid) {
                continue; // 다른 창(프로세스)에서 아직 실행 중
            }
            if t.pid.is_none() && t.started_at.is_some_and(|s| now() - s < 30.0) {
                continue; // 방금 시작해 worktree 를 만드는 중일 수 있다
            }
            db.update_task(
                t.id,
                vec![
                    f("status", "failed"),
                    f("reason", "앱 종료로 중단됨"),
                    f("pid", SqlValue::Null),
                    f("ended_at", now()),
                ],
            )?;
            fixed.push(t.id);
        }
        Ok(fixed)
    }

    /// 대기 중인 작업을 모두 실행하고 끝날 때까지 기다린다(실행 중 추가된 작업도 이어서 실행).
    ///
    /// run=Standalone 이면 단독 작업(task add 로 만든 것)만, Run(id) 면 그 전체 작업의 하위 작업만 실행한다.
    /// 관리 AI 흐름(pipeline)의 하위 작업은 병합까지 그 흐름이 맡으므로 일반 run 이 가져가지 않는다.
    pub fn run_queued(&self, project_id: Option<i64>, run: RunFilter) -> Result<()> {
        let res = self.run_queued_inner(project_id, run);
        self.inner.emit(SchedEvent::Finished);
        res
    }

    fn run_queued_inner(&self, project_id: Option<i64>, run: RunFilter) -> Result<()> {
        require_binary("agentrun")?; // 실행기가 없으면 아예 시작하지 않는다
        self.recover_stale()?;
        let db = &self.inner.db;
        let mut active: BTreeMap<i64, JoinHandle<()>> = BTreeMap::new();
        let mut guard = self.inner.cond_lock.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            active.retain(|_, h| !h.is_finished());
            let queued = db.list_tasks(project_id, Some("queued"), run)?;
            for t in &queued {
                if active.len() >= self.inner.parallel {
                    break;
                }
                if !db.claim_task(t.id)? {
                    continue;
                }
                let inner = Arc::clone(&self.inner);
                let id = t.id;
                let handle = std::thread::Builder::new()
                    .name(format!("task-{id}"))
                    .spawn(move || inner.worker(id))
                    .map_err(|e| Error::Io(e.to_string()))?;
                active.insert(id, handle);
            }
            if active.is_empty() && queued.is_empty() {
                break;
            }
            guard =
                self.inner.cond.wait_timeout(guard, Duration::from_millis(500)).unwrap_or_else(|e| e.into_inner()).0;
        }
        Ok(())
    }
}

impl Inner {
    /// 화면에 알린다. 화면 쪽 오류가 작업 기록을 망치지 않게 막는다.
    fn emit(&self, ev: SchedEvent) {
        let cb = &self.on_event;
        let _ = std::panic::catch_unwind(AssertUnwindSafe(|| cb(ev)));
    }

    fn worker(self: Arc<Self>, task_id: i64) {
        let res = std::panic::catch_unwind(AssertUnwindSafe(|| self.run_task(task_id)));
        let err = match res {
            Ok(Ok(())) => None,
            Ok(Err(e)) => Some(e.to_string()),
            Err(_) => Some("작업 스레드가 예기치 않게 끝났습니다".to_string()),
        };
        if let Some(msg) = err {
            // 예상 못 한 오류도 작업 실패로 기록한다
            self.log(task_id, "system", &format!("오류: {msg}"), None);
            self.finish(task_id, "failed", vec![f("reason", msg)]);
        }
        let _g = self.cond_lock.lock().unwrap_or_else(|e| e.into_inner());
        self.cond.notify_all();
    }

    fn log(&self, task_id: i64, stream: &str, line: &str, ts: Option<f64>) {
        let _ = self.db.add_log(task_id, stream, line, ts);
        self.emit(SchedEvent::Log(task_id, stream.into(), line.into()));
    }

    fn finish(&self, task_id: i64, status: &str, mut fields: crate::db::Fields) {
        fields.insert(0, f("ended_at", now()));
        fields.insert(0, f("pid", SqlValue::Null));
        fields.insert(0, f("status", status));
        let _ = self.db.update_task(task_id, fields);
        self.emit(SchedEvent::Status(task_id, status.into()));
    }

    fn cancel_requested(&self, task_id: i64) -> bool {
        matches!(self.db.get_task(task_id), Ok(Some(t)) if t.reason.as_deref() == Some(CANCEL_REQUESTED))
    }

    fn run_task(&self, task_id: i64) -> Result<()> {
        let task = self.db.get_task(task_id)?.ok_or_else(|| Error::Value(format!("작업이 없습니다: t{task_id}")))?;
        let project = self
            .db
            .get_project_by_id(task.project_id)?
            .ok_or_else(|| Error::Value(format!("프로젝트가 없습니다: {}", task.project_id)))?;
        let label = task_label(task_id);
        self.emit(SchedEvent::Status(task_id, "running".into()));

        let cmd = match build_command(&task.agent, &task.prompt_or_command) {
            Ok(c) => c,
            Err(e) => {
                self.log(task_id, "system", &e.to_string(), None);
                self.finish(task_id, "failed", vec![f("reason", e.to_string())]);
                return Ok(());
            }
        };

        let project_path = Path::new(&project.path);
        let (branch, wt) = {
            let _g = self.git_lock.lock().unwrap_or_else(|e| e.into_inner());
            gitops::create_worktree(project_path, &project.base_branch, task_id, &task.title)?
        };
        let wt_s = wt.to_string_lossy().into_owned();
        self.db.update_task(task_id, vec![f("branch", branch.clone()), f("worktree_path", wt_s.clone())])?;
        self.log(task_id, "system", &format!("worktree 준비: {wt_s} (브랜치 {branch})"), None);
        let task = Task { branch: Some(branch), worktree_path: Some(wt_s), ..task };

        if self.cancel_requested(task_id) {
            self.end_cancelled(&task, project_path, &wt, None);
            return Ok(());
        }

        let log_dir = home_dir().join("logs");
        std::fs::create_dir_all(&log_dir)?;

        let db = &self.db;
        let mut on_start = |pid: u32| {
            let _ = db.update_task(task_id, vec![f("pid", pid as i64)]);
            if self.cancel_requested(task_id) {
                // PID 저장 직전에 취소가 들어온 경우
                unsafe {
                    libc::kill(pid as i32, libc::SIGTERM);
                }
            }
        };
        let cmd_text = cmd.join(" ");
        let mut on_event = |ev: &Value| match ev.get("type").and_then(Value::as_str) {
            Some("out") => self.log(
                task_id,
                ev["stream"].as_str().unwrap_or("stdout"),
                ev["line"].as_str().unwrap_or(""),
                ev.get("ts").and_then(Value::as_f64),
            ),
            Some("start") => self.log(
                task_id,
                "system",
                &format!("실행 시작 (pid {}): {cmd_text}", ev["pid"].as_i64().unwrap_or(0)),
                None,
            ),
            Some("error") => {
                self.log(task_id, "system", &format!("실행 실패: {}", ev["message"].as_str().unwrap_or("")), None)
            }
            _ => {}
        };
        let result = run_agentrun(
            &cmd,
            &wt,
            task.timeout,
            &log_dir.join(format!("{label}.jsonl")),
            &child_env(&label),
            &mut on_event,
            &mut on_start,
        )?;
        self.db.update_task(task_id, vec![f("pid", SqlValue::Null)])?;
        let code = result.code;

        if result.cancelled || self.cancel_requested(task_id) {
            self.end_cancelled(&task, project_path, &wt, code);
            return Ok(());
        }

        let (status, reason): (&str, Option<String>) = if result.timed_out {
            ("failed", Some(format!("시간 초과({}초)", fmt_g(task.timeout))))
        } else if let Some(err) = &result.error {
            ("failed", Some(err.clone()))
        } else if code == Some(0) {
            ("done", None)
        } else if code.is_none() {
            (
                "failed",
                Some(format!("신호 {}(으)로 종료", result.signal.map(|s| s.to_string()).unwrap_or("None".into()))),
            )
        } else {
            ("failed", Some(format!("종료 코드 {}", code.unwrap())))
        };

        let suffix = if status == "done" { "" } else { " (실패)" };
        self.commit(task_id, &wt, &format!("mini: {}{suffix}", task.title))?;
        let done_msg = match &reason {
            None => "완료".to_string(),
            Some(r) => format!("실패: {r}"),
        };
        self.log(task_id, "system", &done_msg, None);
        self.finish(task_id, status, vec![f("exit_code", code), f("reason", reason)]);
        Ok(())
    }

    fn commit(&self, task_id: i64, wt: &Path, message: &str) -> Result<()> {
        let (committed, warnings) = gitops::commit_worktree(wt, message)?;
        for w in warnings {
            self.log(task_id, "system", &format!("경고: {w}"), None);
        }
        self.log(
            task_id,
            "system",
            if committed { "변경 사항을 커밋했습니다" } else { "변경된 파일이 없습니다" },
            None,
        );
        Ok(())
    }

    /// 취소: 하던 변경은 브랜치에 커밋해 남기고 worktree 는 지운다.
    fn end_cancelled(&self, task: &Task, project_path: &Path, wt: &Path, code: Option<i64>) {
        let task_id = task.id;
        let res = (|| -> Result<()> {
            self.commit(task_id, wt, &format!("mini: {} (취소됨)", task.title))?;
            let _g = self.git_lock.lock().unwrap_or_else(|e| e.into_inner());
            gitops::cleanup_task(project_path, task.worktree_path.as_deref(), task.branch.as_deref(), false)?;
            Ok(())
        })();
        match res {
            Ok(()) => self.log(task_id, "system", "취소됨: worktree 를 정리했습니다(브랜치는 남김)", None),
            Err(e) => self.log(task_id, "system", &format!("취소됨: worktree 정리 실패 — {e}"), None),
        }
        self.finish(task_id, "cancelled", vec![f("exit_code", code), f("reason", "사용자가 취소함")]);
    }
}

/// 작업을 취소한다. 다른 프로세스(예: 다른 터미널의 run)에서 실행 중이어도 동작한다.
pub fn cancel_task(db: &Database, task_id: i64) -> Result<String> {
    let label = task_label(task_id);
    let mut task = db.get_task(task_id)?.ok_or_else(|| Error::Value(format!("작업이 없습니다: {label}")))?;
    if task.status == "queued" {
        if db.cancel_if_queued(task_id)? {
            return Ok(format!("{label}: 대기 중이던 작업을 취소했습니다."));
        }
        task = db.get_task(task_id)?.ok_or_else(|| Error::Value(format!("작업이 없습니다: {label}")))?; // 그 사이 실행이 시작됐다
    }
    if task.status != "running" {
        return Err(Error::Value(format!(
            "{} 실행 중이 아니어서 취소할 수 없습니다 (상태: {}).",
            josa(&label, "은", "는"),
            task.status
        )));
    }
    if is_agentrun_process(task.pid) {
        db.update_task(task_id, vec![f("reason", CANCEL_REQUESTED)])?;
        unsafe {
            libc::kill(task.pid.unwrap() as i32, libc::SIGTERM); // agentrun 이 자식 프로세스 그룹 전체에 전달한다
        }
        return Ok(format!("{label}: 취소 신호를 보냈습니다."));
    }
    if task.pid.is_none() && task.started_at.is_some_and(|s| now() - s < 30.0) {
        db.update_task(task_id, vec![f("reason", CANCEL_REQUESTED)])?; // 작업 스레드가 시작 전에 확인한다
        return Ok(format!("{label}: 취소를 요청했습니다(실행 준비 중)."));
    }
    // 실행하던 프로그램이 이미 꺼져 있다 → 바로 취소로 정리
    db.update_task(
        task_id,
        vec![
            f("status", "cancelled"),
            f("reason", "사용자가 취소함(실행 프로세스 없음)"),
            f("pid", SqlValue::Null),
            f("ended_at", now()),
        ],
    )?;
    Ok(format!("{label}: 실행 프로세스가 없어 취소로 정리했습니다."))
}
