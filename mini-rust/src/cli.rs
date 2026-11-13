//! CLI:  agentdock <명령> ...
//!
//! ```text
//!     auto <프로젝트|경로> "<전체 작업>" [--manager mock|claude|codex] [--agent mock|claude|codex]
//!          [--parallel 2] [--max-tasks 5] [--timeout 600]
//!     runs [<프로젝트>]
//!     run-show <runID>
//!     project add <이름> <경로> [--no-init]
//!     project list
//!     task add <프로젝트> "<제목>" --agent mock|shell|claude|codex --input "<프롬프트 또는 명령>" [--timeout 초]
//!     task list [<프로젝트>]
//!     run [<프로젝트>] [--parallel 2]
//!     logs <작업ID> [--follow]
//!     diff <작업ID>
//!     check <프로젝트>
//!     merge <작업ID>
//!     cancel <작업ID>
//!     gui
//! ```
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use clap::{Args, Parser, Subcommand};
use unicode_width::UnicodeWidthStr;

use crate::actions::{REPO_CREATED_MSG, add_project, merge_task, task_changes};
use crate::db::{
    AGENTS, DEFAULT_TIMEOUT, Database, Project, RunFilter, parse_task_id, run_status_label, status_label, task_label,
};
use crate::error::{Error, Result};
use crate::gui_logic::pipeline_event_lines;
use crate::manager::AiManager;
use crate::overlap::check_project;
use crate::pipeline::{self, PipelineEvent, RunOptions};
use crate::runner::{NO_AI_MSG, default_ai};
use crate::scheduler::{SchedEvent, Scheduler, cancel_task};

#[derive(Parser)]
#[command(
    name = "agentdock",
    version,
    about = "AgentDock Mini — AI 에이전트 작업을 worktree 로 나눠 동시에 실행합니다."
)]
struct Cli {
    #[command(subcommand)]
    command: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// 전체 작업을 관리 AI 로 나눠 실행·검토·병합·정리까지 자동으로
    Auto(AutoArgs),
    /// 전체 작업 목록
    Runs { project: Option<String> },
    /// 전체 작업의 하위 작업·검토·병합 결과
    #[command(name = "run-show")]
    RunShow { run: String },
    /// 프로젝트 관리
    #[command(subcommand)]
    Project(ProjectCmd),
    /// 작업 관리
    #[command(subcommand)]
    Task(TaskCmd),
    /// 대기 중인 작업 실행
    Run {
        project: Option<String>,
        /// 동시 실행 한도(기본 2)
        #[arg(long, default_value_t = 2)]
        parallel: usize,
    },
    /// 작업 로그 보기
    Logs {
        task: String,
        /// 끝날 때까지 계속 보기
        #[arg(long, short = 'f')]
        follow: bool,
    },
    /// 변경 파일과 diff 보기
    Diff { task: String },
    /// 작업 간 변경 파일 겹침 검사
    Check { project: String },
    /// 승인 후 원본에 병합
    Merge { task: String },
    /// 작업 취소
    Cancel { task: String },
    /// 화면 열기
    Gui,
}

#[derive(Args)]
struct AutoArgs {
    /// 등록된 프로젝트 이름, 또는 폴더 경로(자동 등록·저장소 준비)
    project: String,
    /// 전체 작업 내용
    goal: String,
    /// 관리 AI(기본: 설치된 claude, 없으면 codex)
    #[arg(long, value_parser = ["mock", "claude", "codex"])]
    manager: Option<String>,
    /// 작업 AI(기본: 설치된 claude, 없으면 codex)
    #[arg(long, value_parser = ["mock", "claude", "codex"])]
    agent: Option<String>,
    /// 동시 실행 한도(기본 2)
    #[arg(long, default_value_t = 2)]
    parallel: usize,
    /// 하위 작업 최대 개수(기본 5)
    #[arg(long = "max-tasks", default_value_t = 5)]
    max_tasks: usize,
    /// 하위 작업 시간 제한(초, 기본 600)
    #[arg(long, default_value_t = DEFAULT_TIMEOUT)]
    timeout: f64,
}

#[derive(Subcommand)]
enum ProjectCmd {
    /// 프로젝트 등록
    Add {
        name: String,
        path: String,
        /// (예전 옵션, 지금은 기본 동작이라 무시됨)
        #[arg(long)]
        init: bool,
        /// Git 저장소가 아니면 자동으로 만들지 않고 거부한다(기본은 git init 과 첫 커밋을 자동으로)
        #[arg(long = "no-init")]
        no_init: bool,
    },
    /// 프로젝트 목록
    List,
}

#[derive(Subcommand)]
enum TaskCmd {
    /// 작업 추가
    Add {
        project: String,
        title: String,
        /// 기본: 설치된 claude, 없으면 codex
        #[arg(long, value_parser = clap::builder::PossibleValuesParser::new(AGENTS))]
        agent: Option<String>,
        /// 프롬프트(AI) 또는 명령(shell)
        #[arg(long)]
        input: String,
        /// 시간 제한(초, 기본 600)
        #[arg(long, default_value_t = DEFAULT_TIMEOUT)]
        timeout: f64,
    },
    /// 작업 목록
    List { project: Option<String> },
}

// ---------- 출력 도구 ----------

/// 터미널에서 차지하는 칸 수(한글은 2칸).
pub fn width(text: &str) -> usize {
    UnicodeWidthStr::width(text)
}

pub fn format_table(headers: &[&str], rows: &[Vec<String>]) -> Vec<String> {
    let n = headers.len();
    let mut widths: Vec<usize> = headers.iter().map(|h| width(h)).collect();
    for r in rows {
        for (i, c) in r.iter().enumerate().take(n) {
            widths[i] = widths[i].max(width(c));
        }
    }
    let mut all: Vec<Vec<String>> = vec![headers.iter().map(|s| s.to_string()).collect()];
    all.push(widths.iter().map(|w| "-".repeat(*w)).collect());
    all.extend(rows.iter().cloned());
    all.iter()
        .map(|r| {
            r.iter()
                .zip(&widths)
                .map(|(c, w)| format!("{c}{}", " ".repeat(w.saturating_sub(width(c)))))
                .collect::<Vec<_>>()
                .join("  ")
                .trim_end()
                .to_string()
        })
        .collect()
}

fn print_table(headers: &[&str], rows: &[Vec<String>]) {
    for line in format_table(headers, rows) {
        println!("{line}");
    }
}

fn need_project(db: &Database, key: &str) -> Result<Project> {
    db.get_project(key)?
        .ok_or_else(|| Error::Action(format!("프로젝트가 없습니다: {key} (project list 로 확인하세요)")))
}

fn fmt_time(ts: Option<f64>) -> String {
    match ts {
        Some(t) if t > 0.0 => chrono::DateTime::from_timestamp(t as i64, 0)
            .map(|d| d.with_timezone(&chrono::Local).format("%H:%M:%S").to_string())
            .unwrap_or_else(|| "-".into()),
        _ => "-".into(),
    }
}

fn log_mark(stream: &str) -> char {
    match stream {
        "stderr" => '!',
        "system" => '*',
        _ => ' ',
    }
}

// ---------- Ctrl+C ----------

static INTERRUPTED: AtomicBool = AtomicBool::new(false);

extern "C" fn on_sigint(_: libc::c_int) {
    INTERRUPTED.store(true, Ordering::SeqCst);
}

/// Ctrl+C 를 받으면 돌려준 플래그가 켜진다(프로그램은 바로 끝나지 않고 정리할 기회를 얻는다).
fn install_ctrl_c() -> Arc<AtomicBool> {
    INTERRUPTED.store(false, Ordering::SeqCst);
    unsafe {
        libc::signal(libc::SIGINT, on_sigint as *const () as libc::sighandler_t);
    }
    let flag = Arc::new(AtomicBool::new(false));
    let f2 = Arc::clone(&flag);
    std::thread::spawn(move || {
        loop {
            if INTERRUPTED.load(Ordering::SeqCst) {
                f2.store(true, Ordering::SeqCst);
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    });
    flag
}

// ---------- 명령 ----------

fn cmd_project_add(db: &Database, name: &str, path: &str, no_init: bool) -> Result<i32> {
    let (p, created) = add_project(db, name, path, !no_init)?;
    if created {
        println!("{REPO_CREATED_MSG}");
    }
    println!("프로젝트를 등록했습니다: {} ({}, 기준 브랜치 {})", p.name, p.path, p.base_branch);
    Ok(0)
}

fn cmd_project_list(db: &Database) -> Result<i32> {
    let rows: Vec<Vec<String>> =
        db.list_projects()?.into_iter().map(|p| vec![p.id.to_string(), p.name, p.base_branch, p.path]).collect();
    if rows.is_empty() {
        println!("등록된 프로젝트가 없습니다. project add 로 추가하세요.");
    } else {
        print_table(&["ID", "이름", "기준 브랜치", "경로"], &rows);
    }
    Ok(0)
}

fn cmd_task_add(
    db: &Database,
    project: &str,
    title: &str,
    agent: Option<String>,
    input: &str,
    timeout: f64,
) -> Result<i32> {
    let project = need_project(db, project)?;
    let agent = agent
        .or_else(default_ai)
        .ok_or_else(|| Error::Action(NO_AI_MSG.replace("--manager mock --agent mock", "--agent mock")))?;
    let tid = db.add_task(project.id, title, &agent, input, timeout, None, None)?;
    println!("작업을 추가했습니다: {} ({agent}) {title}", task_label(tid));
    Ok(0)
}

fn cmd_task_list(db: &Database, project: Option<String>) -> Result<i32> {
    let pid = match project {
        Some(p) => Some(need_project(db, &p)?.id),
        None => None,
    };
    let rows: Vec<Vec<String>> = db
        .list_tasks(pid, None, RunFilter::Any)?
        .into_iter()
        .map(|t| {
            vec![
                task_label(t.id),
                status_label(&t.status),
                t.agent,
                t.title,
                t.branch.unwrap_or_else(|| "-".into()),
                t.reason.unwrap_or_default(),
            ]
        })
        .collect();
    if rows.is_empty() {
        println!("작업이 없습니다. task add 로 추가하세요.");
    } else {
        print_table(&["ID", "상태", "에이전트", "제목", "브랜치", "비고"], &rows);
    }
    Ok(0)
}

fn cmd_run(db: &Arc<Database>, project: Option<String>, parallel: usize) -> Result<i32> {
    let pid = match project {
        Some(p) => Some(need_project(db, &p)?.id),
        None => None,
    };
    let out_lock = Arc::new(Mutex::new(()));
    let ol = Arc::clone(&out_lock);
    let on_event: crate::scheduler::SchedCallback = Arc::new(move |ev| {
        let _g = ol.lock();
        match ev {
            SchedEvent::Log(tid, stream, line) => println!("[{}]{} {line}", task_label(tid), log_mark(&stream)),
            SchedEvent::Status(tid, status) => println!("[{}] 상태: {}", task_label(tid), status_label(&status)),
            SchedEvent::Finished => {}
        }
    });
    let sched = Scheduler::new(Arc::clone(db), parallel, Some(on_event));
    for tid in sched.recover_stale()? {
        println!("{}: 이전 실행이 비정상 종료돼 '실패'로 정리했습니다.", task_label(tid));
    }
    let queued = db.list_tasks(pid, Some("queued"), RunFilter::Standalone)?;
    if queued.is_empty() {
        println!("대기 중인 작업이 없습니다.");
        return Ok(0);
    }
    println!("작업 {}개를 동시에 최대 {parallel}개씩 실행합니다. (Ctrl+C: 실행 중인 작업 취소)", queued.len());
    let stop = install_ctrl_c();
    let s2 = sched.clone();
    let worker = std::thread::spawn(move || s2.run_queued(pid, RunFilter::Standalone));
    let mut interrupted = false;
    while !worker.is_finished() {
        std::thread::sleep(Duration::from_millis(200));
        if stop.load(Ordering::SeqCst) && !interrupted {
            interrupted = true;
            println!("\n취소합니다...");
            let mut targets = db.list_tasks(pid, Some("queued"), RunFilter::Standalone)?;
            targets.extend(db.list_tasks(pid, Some("running"), RunFilter::Standalone)?);
            for t in targets {
                let _ = cancel_task(db, t.id);
            }
            // 최대 15초 기다린다
            for _ in 0..75 {
                if worker.is_finished() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(200));
            }
            break;
        }
    }
    if worker.is_finished()
        && let Ok(Err(e)) = worker.join()
    {
        return Err(e);
    }
    println!();
    let mut rows = Vec::new();
    for t in &queued {
        if let Some(t) = db.get_task(t.id)? {
            rows.push(vec![task_label(t.id), status_label(&t.status), t.title, t.reason.unwrap_or_default()]);
        }
    }
    print_table(&["ID", "상태", "제목", "비고"], &rows);
    Ok(if interrupted { 130 } else { 0 })
}

fn cmd_logs(db: &Database, task: &str, follow: bool) -> Result<i32> {
    let tid = parse_task_id(task)?;
    if db.get_task(tid)?.is_none() {
        return Err(Error::Action(format!("작업이 없습니다: {}", task_label(tid))));
    }
    let mut last = 0;
    loop {
        // 상태를 먼저 확인해야 끝나는 순간 들어온 마지막 로그까지 출력된다.
        let finished =
            !follow || db.get_task(tid)?.map(|t| t.status != "queued" && t.status != "running").unwrap_or(true);
        for row in db.get_logs(tid, last)? {
            println!("{}{} {}", fmt_time(Some(row.ts)), log_mark(&row.stream), row.line);
            last = row.seq;
        }
        if finished {
            break;
        }
        std::thread::sleep(Duration::from_millis(500));
    }
    Ok(0)
}

fn cmd_diff(db: &Database, task: &str) -> Result<i32> {
    let tid = parse_task_id(task)?;
    let (files, diff) = task_changes(db, tid)?;
    if files.is_empty() {
        println!("{}: 변경된 파일이 없습니다.", task_label(tid));
        return Ok(0);
    }
    println!("{} 변경 파일 {}개:", task_label(tid), files.len());
    for f in &files {
        println!("  {f}");
    }
    println!();
    print!("{diff}");
    Ok(0)
}

fn cmd_check(db: &Database, project: &str) -> Result<i32> {
    let project = need_project(db, project)?;
    let r = check_project(db, &project)?;
    let tasks = if r.tasks.is_empty() { "없음".to_string() } else { r.tasks.join(", ") };
    println!("검사한 작업: {tasks} / 변경 파일 {}개 / 겹침 {}개", r.summary.files, r.summary.conflicts);
    if r.warnings.is_empty() {
        println!("겹치는 파일이 없습니다. 어떤 순서로 병합해도 됩니다.");
    }
    for w in &r.warnings {
        println!("경고: {w}");
    }
    Ok(0)
}

fn cmd_merge(db: &Database, task: &str) -> Result<i32> {
    let tid = parse_task_id(task)?;
    match merge_task(db, tid) {
        Ok(msg) => {
            println!("{msg}");
            Ok(0)
        }
        Err(e @ Error::MergeConflict(_)) => {
            eprintln!("{e}");
            Ok(1)
        }
        Err(e) => Err(e),
    }
}

fn cmd_auto(db: &Arc<Database>, a: AutoArgs) -> Result<i32> {
    let out_lock = Arc::new(Mutex::new(()));
    let on_event: pipeline::EventFn = Arc::new(move |ev: PipelineEvent| {
        let _g = out_lock.lock();
        let to_err = matches!(ev, PipelineEvent::NeedsUser { .. });
        for line in pipeline_event_lines(&ev) {
            if to_err {
                eprintln!("{line}");
            } else {
                println!("{line}");
            }
        }
    });
    let manager = a.manager.or_else(default_ai);
    let agent = a.agent.or_else(default_ai);
    let (Some(manager), Some(agent)) = (manager, agent) else { return Err(Error::Action(NO_AI_MSG.into())) };
    println!("* 관리 AI: {manager}, 작업 AI: {agent}");
    let opts =
        RunOptions { manager, worker_agent: agent, parallel: a.parallel, max_tasks: a.max_tasks, timeout: a.timeout };
    let stop = install_ctrl_c();
    match pipeline::run_goal(db, &a.project, &a.goal, &opts, &AiManager, Some(on_event), Some(stop)) {
        Ok(run_id) => {
            let done = db.get_run(run_id)?.is_some_and(|r| r.status == "done");
            Ok(if done { 0 } else { 2 })
        }
        Err(Error::Stopped(msg)) => {
            eprintln!("\n{msg}");
            Ok(130)
        }
        Err(Error::Manager(msg)) => Err(Error::Action(format!("관리 AI 오류: {msg}"))),
        Err(e) => Err(e),
    }
}

fn cmd_runs(db: &Database, project: Option<String>) -> Result<i32> {
    let pid = match project {
        Some(p) => Some(need_project(db, &p)?.id),
        None => None,
    };
    let names: std::collections::HashMap<i64, String> =
        db.list_projects()?.into_iter().map(|p| (p.id, p.name)).collect();
    let rows: Vec<Vec<String>> = db
        .list_runs(pid)?
        .into_iter()
        .map(|r| {
            vec![
                r.id.to_string(),
                names.get(&r.project_id).cloned().unwrap_or_else(|| "?".into()),
                run_status_label(&r.status),
                fmt_time(Some(r.created_at)),
                r.goal,
                r.note.unwrap_or_default(),
            ]
        })
        .collect();
    if rows.is_empty() {
        println!("전체 작업이 없습니다. auto 로 시작하세요.");
    } else {
        print_table(&["run", "프로젝트", "상태", "시작", "전체 작업", "결과"], &rows);
    }
    Ok(0)
}

fn cmd_run_show(db: &Database, run: &str) -> Result<i32> {
    let lower = run.to_lowercase();
    let text = lower.trim_start_matches('r');
    let not_found = || Error::Action(format!("전체 작업(run)이 없습니다: {run} (runs 로 확인하세요)"));
    let id: i64 = text.parse().map_err(|_| not_found())?;
    let run = db.get_run(id)?.ok_or_else(not_found)?;
    let pname = db.get_project_by_id(run.project_id)?.map(|p| p.name).unwrap_or_else(|| "?".into());
    println!("run {}  [{}]  프로젝트 {pname}  관리 AI {}", run.id, run_status_label(&run.status), run.manager);
    println!("전체 작업: {}", run.goal);
    if let Some(note) = run.note.as_deref().filter(|n| !n.is_empty()) {
        println!("결과: {note}");
    }
    let tasks = db.list_tasks(None, None, RunFilter::Run(run.id))?;
    if tasks.is_empty() {
        println!("하위 작업이 없습니다.");
        return Ok(0);
    }
    println!();
    let dash = |v: Option<String>| v.filter(|s| !s.is_empty()).unwrap_or_else(|| "-".into());
    let rows: Vec<Vec<String>> = tasks
        .into_iter()
        .map(|t| {
            vec![
                t.merge_order.map(|o| o.to_string()).unwrap_or_else(|| "-".into()),
                task_label(t.id),
                status_label(&t.status),
                t.title,
                dash(t.branch),
                dash(t.review_note),
                dash(t.merge_note.filter(|s| !s.is_empty()).or(t.reason)),
            ]
        })
        .collect();
    print_table(&["순서", "ID", "상태", "제목", "브랜치", "검토", "병합·충돌"], &rows);
    Ok(0)
}

#[cfg(feature = "gui")]
fn cmd_gui(db: Arc<Database>) -> Result<i32> {
    crate::gui::main(db)?;
    Ok(0)
}

#[cfg(not(feature = "gui"))]
fn cmd_gui(_db: Arc<Database>) -> Result<i32> {
    Err(Error::Action("화면 없이(--no-default-features) 빌드했습니다. cargo build --release 로 다시 빌드하세요. CLI 는 그대로 쓸 수 있습니다.".into()))
}

/// CLI 본체. 종료 코드를 돌려준다.
pub fn main(mut args: Vec<String>) -> i32 {
    if args.is_empty() {
        // 인자 없이 실행하면(앱 아이콘·agentdock) 화면을 연다
        args.push("gui".into());
    }
    let mut full = vec!["agentdock".to_string()];
    full.extend(args);
    let cli = match Cli::try_parse_from(full) {
        Ok(c) => c,
        Err(e) => {
            let _ = e.print();
            return if e.use_stderr() { 2 } else { 0 };
        }
    };
    let db = match Database::open_default() {
        Ok(d) => Arc::new(d),
        Err(e) => {
            eprintln!("오류: {e}");
            return 1;
        }
    };
    let res = match cli.command {
        Cmd::Auto(a) => cmd_auto(&db, a),
        Cmd::Runs { project } => cmd_runs(&db, project),
        Cmd::RunShow { run } => cmd_run_show(&db, &run),
        Cmd::Project(ProjectCmd::Add { name, path, init: _, no_init }) => cmd_project_add(&db, &name, &path, no_init),
        Cmd::Project(ProjectCmd::List) => cmd_project_list(&db),
        Cmd::Task(TaskCmd::Add { project, title, agent, input, timeout }) => {
            cmd_task_add(&db, &project, &title, agent, &input, timeout)
        }
        Cmd::Task(TaskCmd::List { project }) => cmd_task_list(&db, project),
        Cmd::Run { project, parallel } => cmd_run(&db, project, parallel),
        Cmd::Logs { task, follow } => cmd_logs(&db, &task, follow),
        Cmd::Diff { task } => cmd_diff(&db, &task),
        Cmd::Check { project } => cmd_check(&db, &project),
        Cmd::Merge { task } => cmd_merge(&db, &task),
        Cmd::Cancel { task } => parse_task_id(&task).and_then(|t| cancel_task(&db, t)).map(|m| {
            println!("{m}");
            0
        }),
        Cmd::Gui => cmd_gui(Arc::clone(&db)),
    };
    match res {
        Ok(code) => code,
        Err(e) => {
            eprintln!("오류: {e}");
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn table_aligns_korean() {
        let lines = format_table(&["ID", "이름"], &[vec!["1".into(), "데모".into()], vec!["22".into(), "x".into()]]);
        assert_eq!(lines[0], "ID  이름");
        assert_eq!(lines[1], "--  ----");
        assert_eq!(lines[2], "1   데모");
        assert_eq!(lines[3], "22  x");
    }
}
