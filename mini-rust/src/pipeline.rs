//! 전체 자동 흐름: 사용자가 입력한 전체 작업 1건(run)을 끝까지 처리한다.
//!
//!   1. 저장소 자동 준비      프로젝트가 없으면 경로로 등록하고 Git 저장소·첫 커밋을 자동으로 만든다
//!   2. 관리 AI 분할          ManagerApi::plan_tasks() → 하위 작업(tasks, merge_order = 받은 순서)
//!   3. 병렬 실행             Scheduler::run_queued(Run(id)) — 작업마다 브랜치·worktree, agentrun 이 감시
//!   4. 검토                  ManagerApi::review_task() — 거부되면 rejected(브랜치는 남김)
//!   5. 순차 병합·충돌 해결   merge_order 순서로 gitops::merge_with_resolver(), 충돌은 resolve_conflict().
//!      해결 못 하면 conflict + 사용자 알림, 원본은 그 작업 병합 전 상태 그대로
//!   6. 정리                  병합된 작업은 worktree·브랜치 삭제, 나머지는 worktree 만 삭제
//!
//! 진행 상황은 on_event(PipelineEvent) 로 알린다.
use std::collections::BTreeMap;
use std::panic::AssertUnwindSafe;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use crate::actions::{add_project, cleanup, unique_project_name};
use crate::db::{Database, Project, RunFilter, Task, expand_tilde, f, status_label, task_label};
use crate::error::{Error, Result};
use crate::gitops;
use crate::manager::{ConflictContext, ManagerApi};
use crate::scheduler::{SchedEvent, Scheduler, cancel_task};
use crate::util::now;

pub const MANAGER_CHOICES: &[&str] = &["mock", "claude", "codex"];
pub const WORKER_CHOICES: &[&str] = &["mock", "claude", "codex"];
/// 중단할 때 작업 스레드가 정리를 마치기를 기다리는 최대 시간(초)
pub const STOP_WAIT: f64 = 20.0;

#[derive(Debug, Clone, PartialEq)]
pub struct PlanTaskInfo {
    pub id: i64,
    pub title: String,
    pub agent: String,
    pub input: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TaskResult {
    pub task_id: i64,
    pub title: String,
    pub status: String,
    pub review: Option<String>,
    pub merge: Option<String>,
    pub reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RunSummary {
    pub run_id: i64,
    pub status: String,
    pub note: Option<String>,
    pub results: Vec<TaskResult>,
}

/// 자동 흐름의 진행 상황
#[derive(Debug, Clone, PartialEq)]
pub enum PipelineEvent {
    Project { name: String, path: String, base_branch: String, created_repo: bool },
    Plan { run_id: i64, tasks: Vec<PlanTaskInfo> },
    TaskStatus { task_id: i64, status: String },
    Log { task_id: i64, stream: String, line: String },
    Review { task_id: i64, approve: bool, reason: String },
    Merge { task_id: i64, merged: bool, resolved_files: Vec<String>, unresolved_files: Vec<String> },
    ConflictResolved { task_id: i64, files: Vec<String> },
    NeedsUser { task_id: i64, title: String, branch: String, files: Vec<String>, reason: String, how: String },
    Finished(RunSummary),
}

pub type EventFn = Arc<dyn Fn(PipelineEvent) + Send + Sync>;

/// 화면 쪽 오류(패닉)가 흐름을 망치지 않게 감싼다.
fn emitter(on_event: Option<EventFn>) -> impl Fn(PipelineEvent) + Clone {
    move |ev| {
        if let Some(cb) = &on_event {
            let _ = std::panic::catch_unwind(AssertUnwindSafe(|| cb(ev)));
        }
    }
}

/// run_goal 설정
#[derive(Debug, Clone)]
pub struct RunOptions {
    pub manager: String,
    pub worker_agent: String,
    pub parallel: usize,
    pub max_tasks: usize,
    pub timeout: f64,
}

impl Default for RunOptions {
    fn default() -> Self {
        RunOptions { manager: "mock".into(), worker_agent: "mock".into(), parallel: 2, max_tasks: 5, timeout: 600.0 }
    }
}

/// 등록된 프로젝트 이름/ID, 또는 폴더 경로. 경로면 등록하고 저장소를 자동 준비한다.
pub fn resolve_project(db: &Database, project_key: &str, emit: &dyn Fn(PipelineEvent)) -> Result<Project> {
    if let Some(p) = db.get_project(project_key)? {
        return Ok(p);
    }
    let path = expand_tilde(project_key);
    if !path.is_dir() {
        return Err(Error::Action(format!("등록된 프로젝트도 아니고 폴더도 아닙니다: {project_key}")));
    }
    let path = std::fs::canonicalize(&path)?;
    for p in db.list_projects()? {
        // 같은 폴더가 다른 이름으로 이미 등록돼 있으면 그것을 쓴다
        if p.path == path {
            return Ok(p);
        }
    }
    let name = path.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let (project, created) = add_project(db, &unique_project_name(db, &name)?, &path.to_string_lossy(), true)?;
    emit(PipelineEvent::Project {
        name: project.name.clone(),
        path: project.path.clone(),
        base_branch: project.base_branch.clone(),
        created_repo: created,
    });
    Ok(project)
}

/// 병합할 수 있는 상태인지 미리 확인한다(AI 시간을 쓰기 전에).
pub fn check_original(project: &Project) -> Result<()> {
    let path = Path::new(&project.path);
    let base = &project.base_branch;
    if gitops::current_branch(path)? != *base {
        return Err(Error::Action(format!(
            "원본 저장소가 기준 브랜치({base})에 있지 않습니다. 먼저 git switch {base} 를 실행하세요."
        )));
    }
    if !gitops::is_clean(path)? {
        return Err(Error::Action(
            "원본 저장소에 커밋하지 않은 변경이 있습니다. 먼저 커밋하거나 정리한 뒤 실행하세요.".into(),
        ));
    }
    Ok(())
}

fn stopped(stop: &Option<Arc<AtomicBool>>) -> bool {
    stop.as_ref().is_some_and(|s| s.load(Ordering::SeqCst))
}

/// 전체 작업 하나를 1~6단계로 처리하고 run_id 를 돌려준다.
///
/// stop: 설정되면(Ctrl+C, GUI 중단) 실행 중인 작업을 취소하고 병합하지 않는다 → Error::Stopped.
/// 관리 AI 오류(Error::Manager)는 run 을 failed 로 기록한 뒤 그대로 올린다.
pub fn run_goal(
    db: &Arc<Database>,
    project_key: &str,
    goal: &str,
    opts: &RunOptions,
    api: &dyn ManagerApi,
    on_event: Option<EventFn>,
    stop: Option<Arc<AtomicBool>>,
) -> Result<i64> {
    let emit = emitter(on_event.clone());
    let goal = goal.trim();
    if goal.is_empty() {
        return Err(Error::Action("전체 작업 내용이 비어 있습니다.".into()));
    }
    let project = resolve_project(db, project_key, &emit)?;
    check_original(&project)?;

    let run_id = db.add_run(project.id, goal, &opts.manager)?;
    let res = (|| -> Result<()> {
        // 2. 분할
        let plan = api.plan_tasks(goal, Path::new(&project.path), &opts.manager, &opts.worker_agent, opts.max_tasks)?;
        let mut infos = Vec::new();
        for (i, t) in plan.iter().enumerate() {
            let tid =
                db.add_task(project.id, &t.title, &t.agent, &t.input, opts.timeout, Some(run_id), Some(i as i64 + 1))?;
            infos.push(PlanTaskInfo {
                id: tid,
                title: t.title.clone(),
                agent: t.agent.clone(),
                input: t.input.clone(),
            });
        }
        emit(PipelineEvent::Plan { run_id, tasks: infos });
        if stopped(&stop) {
            return Err(Error::Stopped(String::new()));
        }

        // 3. 병렬 실행
        db.update_run(run_id, vec![f("status", "running")])?;
        execute(db, run_id, opts.parallel, emit.clone(), &stop)?;

        // 4~6. 검토 → 순차 병합 → 정리
        merge_run(db, run_id, &opts.manager, api, on_event.clone(), stop.clone())?;
        Ok(())
    })();
    match res {
        Ok(()) => {
            emit(PipelineEvent::Finished(summary(db, run_id)?));
            Ok(run_id)
        }
        Err(Error::Stopped(_)) => {
            abort(db, run_id, "사용자가 중단함", &emit);
            Err(Error::Stopped(format!(
                "run {run_id}을 중단했습니다. 실행 중이던 작업은 취소했고 남은 작업은 병합하지 않았습니다."
            )))
        }
        Err(e) => {
            let kind = if matches!(e, Error::Manager(_)) { "관리 AI 오류" } else { "오류" };
            abort(db, run_id, &format!("{kind}: {e}"), &emit);
            Err(e)
        }
    }
}

/// 끝난 하위 작업들을 검토하고 merge_order 순서대로 병합·정리한다. run 의 최종 상태를 돌려준다.
pub fn merge_run(
    db: &Database,
    run_id: i64,
    manager: &str,
    api: &dyn ManagerApi,
    on_event: Option<EventFn>,
    stop: Option<Arc<AtomicBool>>,
) -> Result<String> {
    let emit = emitter(on_event);
    let run = db.get_run(run_id)?.ok_or_else(|| Error::Action(format!("전체 작업(run)이 없습니다: {run_id}")))?;
    let project = db
        .get_project_by_id(run.project_id)?
        .ok_or_else(|| Error::Action(format!("프로젝트가 없습니다: {}", run.project_id)))?;
    let path = Path::new(&project.path);

    // 4. 검토 (병합 전에 모두 검토하므로 관리 AI 오류가 나도 원본은 아직 그대로다)
    db.update_run(run_id, vec![f("status", "reviewing")])?;
    let mut approved = Vec::new();
    for task in db.list_tasks(None, None, RunFilter::Run(run_id))? {
        if task.status != "done" {
            // 실패·취소: 건너뛰고 worktree 만 정리(브랜치는 남김)
            db.update_task(task.id, vec![f("merge_note", format!("건너뜀({})", task.status))])?;
            cleanup(db, task.id, false);
            continue;
        }
        let diff = gitops::diff_text(path, &project.base_branch, task.branch.as_deref().unwrap_or(""))?;
        let review = api.review_task(&task, &diff, manager)?;
        let note = format!(
            "{}{}",
            if review.approve { "승인" } else { "거부" },
            if review.reason.is_empty() { String::new() } else { format!(": {}", review.reason) }
        );
        db.update_task(task.id, vec![f("review_note", note)])?;
        emit(PipelineEvent::Review { task_id: task.id, approve: review.approve, reason: review.reason.clone() });
        if review.approve {
            approved.push(task);
        } else {
            db.update_task(
                task.id,
                vec![f("status", "rejected"), f("reason", format!("검토 거부: {}", review.reason))],
            )?;
            emit(PipelineEvent::TaskStatus { task_id: task.id, status: "rejected".into() });
            cleanup(db, task.id, false);
        }
        if stopped(&stop) {
            return Err(Error::Stopped(String::new()));
        }
    }

    // 5. 순차 병합 + 충돌 해결, 6. 정리
    db.update_run(run_id, vec![f("status", "merging")])?;
    for task in &approved {
        if stopped(&stop) {
            return Err(Error::Stopped(String::new()));
        }
        merge_one(db, &project, task, manager, api, &emit)?;
    }

    let tasks = db.list_tasks(None, None, RunFilter::Run(run_id))?;
    let status = if !tasks.is_empty() && tasks.iter().all(|t| t.status == "merged") { "done" } else { "needs_user" };
    db.update_run(run_id, vec![f("status", status), f("ended_at", now()), f("note", note_of(&tasks))])?;
    Ok(status.to_string())
}

fn merge_one(
    db: &Database,
    project: &Project,
    task: &Task,
    manager: &str,
    api: &dyn ManagerApi,
    emit: &dyn Fn(PipelineEvent),
) -> Result<()> {
    let (tid, label) = (task.id, task_label(task.id));
    let branch = task.branch.clone().unwrap_or_default();
    let path = Path::new(&project.path);
    let base = &project.base_branch;
    let context = ConflictContext {
        base_branch: base.clone(),
        branch: branch.clone(),
        task_title: task.title.clone(),
        task_input: task.prompt_or_command.clone(),
    };
    let mut resolver = |rel: &str, text: &str| Ok(api.resolve_conflict(rel, text, &context, manager));

    let (result, error) = match gitops::merge_with_resolver(
        path,
        base,
        &branch,
        &format!("mini: {label} {} 병합", task.title),
        &mut resolver,
    ) {
        Ok(r) => (r, None),
        // 원본이 그 사이 바뀌는 등 병합 자체를 못 함(원본은 그대로)
        Err(e @ Error::Git(_)) => (gitops::MergeResult::default(), Some(e.to_string())),
        Err(e) => return Err(e),
    };
    if result.merged && !result.resolved_files.is_empty() {
        emit(PipelineEvent::ConflictResolved { task_id: tid, files: result.resolved_files.clone() });
    }
    emit(PipelineEvent::Merge {
        task_id: tid,
        merged: result.merged,
        resolved_files: result.resolved_files.clone(),
        unresolved_files: result.unresolved_files.clone(),
    });

    if result.merged {
        let note = if result.resolved_files.is_empty() {
            "병합됨".to_string()
        } else {
            format!("병합됨 (관리 AI가 충돌 해결: {})", result.resolved_files.join(", "))
        };
        db.update_task(tid, vec![f("status", "merged"), f("merge_note", note.clone())])?;
        let cleaned = cleanup(db, tid, true);
        db.update_task(tid, vec![f("merge_note", format!("{note} · {cleaned}"))])?;
        emit(PipelineEvent::TaskStatus { task_id: tid, status: "merged".into() });
        return Ok(());
    }

    let files = result.unresolved_files;
    let reason = error.unwrap_or_else(|| format!("충돌 해결 실패: {}", files.join(", ")));
    db.update_task(tid, vec![f("status", "conflict"), f("reason", reason.clone()), f("merge_note", reason.clone())])?;
    cleanup(db, tid, false);
    emit(PipelineEvent::TaskStatus { task_id: tid, status: "conflict".into() });
    emit(PipelineEvent::NeedsUser {
        task_id: tid,
        title: task.title.clone(),
        branch: branch.clone(),
        files,
        reason,
        how: format!("git -C {} merge {branch}", project.path),
    });
    Ok(())
}

pub fn summary(db: &Database, run_id: i64) -> Result<RunSummary> {
    let run = db.get_run(run_id)?.ok_or_else(|| Error::Action(format!("전체 작업(run)이 없습니다: {run_id}")))?;
    let results = db
        .list_tasks(None, None, RunFilter::Run(run_id))?
        .into_iter()
        .map(|t| TaskResult {
            task_id: t.id,
            title: t.title,
            status: t.status,
            review: t.review_note,
            merge: t.merge_note,
            reason: t.reason,
        })
        .collect();
    Ok(RunSummary { run_id, status: run.status, note: run.note, results })
}

// ---------- 내부 ----------

/// 이 run 의 하위 작업을 병렬로 실행하고 모두 끝날 때까지 기다린다.
fn execute(
    db: &Arc<Database>,
    run_id: i64,
    parallel: usize,
    emit: impl Fn(PipelineEvent) + Clone + Send + Sync + 'static,
    stop: &Option<Arc<AtomicBool>>,
) -> Result<()> {
    let on_sched: crate::scheduler::SchedCallback = Arc::new(move |ev| match ev {
        SchedEvent::Status(task_id, status) => emit(PipelineEvent::TaskStatus { task_id, status }),
        SchedEvent::Log(task_id, stream, line) => emit(PipelineEvent::Log { task_id, stream, line }),
        SchedEvent::Finished => {}
    });
    let sched = Scheduler::new(Arc::clone(db), parallel, Some(on_sched));
    let worker = std::thread::Builder::new()
        .name(format!("run-{run_id}"))
        .spawn(move || sched.run_queued(None, RunFilter::Run(run_id)))
        .map_err(|e| Error::Io(e.to_string()))?;
    while !worker.is_finished() {
        std::thread::sleep(Duration::from_millis(200));
        if stopped(stop) {
            return Err(Error::Stopped(String::new()));
        }
    }
    match worker.join() {
        Ok(r) => r, // 예: agentrun 이 빌드되지 않음
        Err(_) => Err(Error::Runner("실행 스레드가 예기치 않게 끝났습니다".into())),
    }
}

/// 중단·오류: 실행 중인 작업을 취소하고, 남은 worktree 를 정리(브랜치는 남김)한 뒤 run 을 failed 로.
fn abort(db: &Database, run_id: i64, note: &str, emit: &dyn Fn(PipelineEvent)) {
    let list = || db.list_tasks(None, None, RunFilter::Run(run_id)).unwrap_or_default();
    for t in list() {
        if t.status == "queued" || t.status == "running" {
            let _ = cancel_task(db, t.id);
        }
    }
    let end = Instant::now() + Duration::from_secs_f64(STOP_WAIT);
    while Instant::now() < end && list().iter().any(|t| t.status == "queued" || t.status == "running") {
        std::thread::sleep(Duration::from_millis(100));
    }
    for t in list() {
        if t.status != "merged" && t.worktree_path.as_deref().is_some_and(|w| Path::new(w).exists()) {
            cleanup(db, t.id, false);
        }
    }
    let _ = db.update_run(run_id, vec![f("status", "failed"), f("ended_at", now()), f("note", note.to_string())]);
    if let Ok(s) = summary(db, run_id) {
        emit(PipelineEvent::Finished(s));
    }
}

/// 상태별 개수 요약: "병합됨 2개, 충돌 1개"
fn note_of(tasks: &[Task]) -> String {
    let mut order: Vec<String> = Vec::new();
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    for t in tasks {
        if !counts.contains_key(&t.status) {
            order.push(t.status.clone());
        }
        *counts.entry(t.status.clone()).or_default() += 1;
    }
    order.iter().map(|s| format!("{} {}개", status_label(s), counts[s])).collect::<Vec<_>>().join(", ")
}
