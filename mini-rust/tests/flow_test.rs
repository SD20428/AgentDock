//! 실행·자동 흐름 테스트. 실제 agentrun 과 mock 작업자(agentdock mock-agent)를 쓴다.
mod common;

use std::path::Path;
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use agentdock_mini::actions::{add_project, merge_task, task_changes};
use agentdock_mini::db::{RunFilter, Task};
use agentdock_mini::error::{Error, Result};
use agentdock_mini::gitops;
use agentdock_mini::manager::{AiManager, ConflictContext, ManagerApi, PlannedTask, Review};
use agentdock_mini::overlap::check_project;
use agentdock_mini::pipeline::{self, PipelineEvent, RunOptions};
use agentdock_mini::scheduler::{Scheduler, cancel_task};
use common::{Env, git, read};

fn opts(parallel: usize) -> RunOptions {
    RunOptions { parallel, ..Default::default() }
}

fn collector() -> (Arc<Mutex<Vec<PipelineEvent>>>, pipeline::EventFn) {
    let events = Arc::new(Mutex::new(Vec::new()));
    let e2 = Arc::clone(&events);
    (events, Arc::new(move |ev| e2.lock().unwrap().push(ev)))
}

fn tasks_of(env: &Env, run_id: i64) -> Vec<Task> {
    env.db.list_tasks(None, None, RunFilter::Run(run_id)).unwrap()
}

// ---------------- 단독 작업: task add → run → diff → check → merge ----------------

#[test]
fn standalone_tasks_run_in_parallel_and_merge() {
    let env = Env::new();
    let folder = env.make_folder("solo", &[("app.py", "print('solo')\n")]);
    let (p, _) = add_project(&env.db, "solo", &folder.to_string_lossy(), true).unwrap();
    let t1 = env.db.add_task(p.id, "로그인", "mock", "app.py 에 로그인", 600.0, None, None).unwrap();
    let t2 = env.db.add_task(p.id, "결제", "mock", "app.py 에 결제", 600.0, None, None).unwrap();
    let t3 = env.db.add_task(p.id, "실패", "mock", "일부러 실패", 600.0, None, None).unwrap();
    let t4 = env.db.add_task(p.id, "명령", "shell", "sh -c 'echo hi > out.txt'", 600.0, None, None).unwrap();

    Scheduler::new(Arc::clone(&env.db), 4, None).run_queued(Some(p.id), RunFilter::Standalone).unwrap();
    let st = |id| env.db.get_task(id).unwrap().unwrap();
    assert_eq!(st(t1).status, "done");
    assert_eq!(st(t2).status, "done");
    assert_eq!(st(t3).status, "failed");
    assert_eq!(st(t3).reason.as_deref(), Some("종료 코드 1"));
    assert_eq!(st(t4).status, "done");
    assert_eq!(read(&folder.join("app.py")), "print('solo')\n"); // 원본은 실행 중 바뀌지 않는다
    let logs = env.db.get_logs(t1, 0).unwrap();
    assert!(logs.iter().any(|l| l.line.contains("[mock t") && l.stream == "stdout"));

    let (files, diff) = task_changes(&env.db, t1).unwrap();
    assert_eq!(files, vec!["app.py"]);
    assert!(diff.contains("로그인"));

    let check = check_project(&env.db, &p).unwrap();
    assert_eq!(check.conflicts.len(), 1);
    assert!(check.warnings[0].contains("app.py를 함께 수정했습니다"));

    let msg = merge_task(&env.db, t1).unwrap();
    assert!(msg.contains("병합했습니다") && msg.contains("정리했습니다"), "{msg}");
    assert!(read(&folder.join("app.py")).contains("로그인"));
    // 두 번째는 같은 줄을 고쳐 충돌 → 되돌림
    assert!(matches!(merge_task(&env.db, t2), Err(Error::MergeConflict(f)) if f == vec!["app.py"]));
    assert!(gitops::is_clean(&folder).unwrap());
    assert!(merge_task(&env.db, t3).is_err()); // 완료가 아니면 거부
}

#[test]
fn cancel_queued_and_running() {
    let env = Env::new();
    let folder = env.make_folder("cancel", &[("a.txt", "a\n")]);
    let (p, _) = add_project(&env.db, "cancel", &folder.to_string_lossy(), true).unwrap();
    let slow = env.db.add_task(p.id, "느림", "shell", "sleep 30", 600.0, None, None).unwrap();
    let queued = env.db.add_task(p.id, "대기", "shell", "true", 600.0, None, None).unwrap();
    assert!(cancel_task(&env.db, queued).unwrap().contains("대기 중이던"));

    let db = Arc::clone(&env.db);
    let pid = p.id;
    let th = std::thread::spawn(move || Scheduler::new(db, 1, None).run_queued(Some(pid), RunFilter::Standalone));
    let start = std::time::Instant::now();
    while env.db.get_task(slow).unwrap().unwrap().pid.is_none() {
        assert!(start.elapsed().as_secs() < 15, "작업이 시작되지 않음");
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    assert!(cancel_task(&env.db, slow).unwrap().contains("취소 신호"));
    th.join().unwrap().unwrap();
    assert!(start.elapsed().as_secs() < 15);
    let t = env.db.get_task(slow).unwrap().unwrap();
    assert_eq!(t.status, "cancelled");
    assert!(!Path::new(t.worktree_path.as_deref().unwrap()).exists()); // worktree 는 지움
    assert!(gitops::branch_exists(&folder, t.branch.as_deref().unwrap())); // 브랜치는 남김
    assert!(cancel_task(&env.db, slow).is_err());
}

// ---------------- 자동 흐름 ----------------

#[test]
fn auto_demo_prepares_repo_resolves_conflict_and_cleans_up() {
    let env = Env::new();
    let folder = env.make_folder("demo-shop", &[("app.py", "print('쇼핑몰')\n")]);
    let (events, on_event) = collector();
    let run_id = pipeline::run_goal(
        &env.db,
        &folder.to_string_lossy(),
        "app.py 에 로그인 추가, app.py 에 결제 추가, README.md 작성",
        &opts(3),
        &AiManager,
        Some(on_event),
        None,
    )
    .unwrap();
    let run = env.db.get_run(run_id).unwrap().unwrap();
    assert_eq!(run.status, "done", "{:?}", run.note);
    let tasks = tasks_of(&env, run_id);
    assert_eq!(tasks.len(), 3);
    assert!(tasks.iter().all(|t| t.status == "merged"));
    assert!(tasks[1].merge_note.as_deref().unwrap().contains("관리 AI가 충돌 해결: app.py"));

    let app = read(&folder.join("app.py"));
    assert!(app.starts_with("print('쇼핑몰')\n"));
    assert!(app.contains("로그인 추가") && app.contains("결제 추가"));
    assert!(!app.contains("<<<<<<<"));
    assert!(folder.join("README.md").exists());
    // 정리: worktree·브랜치 모두 없음
    assert!(!env.root().join("demo-shop.worktrees").exists());
    assert_eq!(git(&folder, &["branch", "--list", "mini/*"]).trim(), "");
    assert!(git(&folder, &["log", "--format=%B"]).contains("관리 AI가 충돌 해결: app.py"));

    let ev = events.lock().unwrap();
    assert!(matches!(&ev[0], PipelineEvent::Project { created_repo: true, .. }));
    assert!(
        ev.iter().any(
            |e| matches!(e, PipelineEvent::ConflictResolved { files, .. } if files == &vec!["app.py".to_string()])
        )
    );
    assert!(matches!(ev.last().unwrap(), PipelineEvent::Finished(s) if s.status == "done"));

    // 같은 폴더를 다시 주면 같은 프로젝트를 쓴다
    assert_eq!(env.db.list_projects().unwrap().len(), 1);
}

#[test]
fn unresolvable_conflict_needs_user_and_keeps_original() {
    let env = Env::new();
    let folder = env.make_folder("shop2", &[("app.py", "print('shop')\n")]);
    let (events, on_event) = collector();
    let run_id = pipeline::run_goal(
        &env.db,
        &folder.to_string_lossy(),
        "app.py 에 회원가입 추가, app.py 에 쿠폰 추가 해결불가",
        &opts(2),
        &AiManager,
        Some(on_event),
        None,
    )
    .unwrap();
    assert_eq!(env.db.get_run(run_id).unwrap().unwrap().status, "needs_user");
    let tasks = tasks_of(&env, run_id);
    assert_eq!(tasks[0].status, "merged");
    assert_eq!(tasks[1].status, "conflict");
    let app = read(&folder.join("app.py"));
    assert!(app.contains("회원가입") && !app.contains("쿠폰") && !app.contains("<<<<<<<"));
    assert!(gitops::is_clean(&folder).unwrap());
    let branch = tasks[1].branch.clone().unwrap();
    assert!(gitops::branch_exists(&folder, &branch)); // 직접 해결할 수 있게 브랜치는 남긴다
    assert!(!Path::new(tasks[1].worktree_path.as_deref().unwrap()).exists());
    let ev = events.lock().unwrap();
    let needs: Vec<_> = ev.iter().filter(|e| matches!(e, PipelineEvent::NeedsUser { .. })).collect();
    assert_eq!(needs.len(), 1);
    if let PipelineEvent::NeedsUser { how, files, .. } = needs[0] {
        assert!(how.contains(&format!("merge {branch}")));
        assert_eq!(files, &vec!["app.py".to_string()]);
    }
}

#[test]
fn rejected_and_failed_tasks_are_not_merged() {
    let env = Env::new();
    let folder = env.make_folder("shop3", &[("app.py", "x\n")]);
    let run_id = pipeline::run_goal(
        &env.db,
        &folder.to_string_lossy(),
        "a.txt 거부 시연, b.txt 실패 시연, c.txt 작성",
        &opts(3),
        &AiManager,
        None,
        None,
    )
    .unwrap();
    let tasks = tasks_of(&env, run_id);
    assert_eq!(tasks.iter().map(|t| t.status.as_str()).collect::<Vec<_>>(), vec!["rejected", "failed", "merged"]);
    assert_eq!(env.db.get_run(run_id).unwrap().unwrap().status, "needs_user");
    assert!(gitops::branch_exists(&folder, tasks[0].branch.as_deref().unwrap()));
    assert!(tasks[1].merge_note.as_deref().unwrap().starts_with("건너뜀"));
    assert!(!folder.join("a.txt").exists() && folder.join("c.txt").exists());
    assert!(!env.root().join("shop3.worktrees").exists());
}

#[test]
fn dirty_original_is_refused_before_planning() {
    let env = Env::new();
    let repo = env.make_repo("dirty", &[("app.py", "x\n")]);
    std::fs::write(repo.join("app.py"), "changed\n").unwrap();
    let r = pipeline::run_goal(&env.db, &repo.to_string_lossy(), "app.py 수정", &opts(1), &AiManager, None, None);
    assert!(matches!(r, Err(Error::Action(m)) if m.contains("커밋하지 않은")));
    assert!(env.db.list_runs(None).unwrap().is_empty());
}

/// 가짜 관리 AI: 분할 실패 또는 검토 실패를 낸다.
struct FailingManager {
    fail_plan: bool,
}

impl ManagerApi for FailingManager {
    fn plan_tasks(&self, _: &str, _: &Path, _: &str, worker: &str, _: usize) -> Result<Vec<PlannedTask>> {
        if self.fail_plan {
            return Err(Error::Manager("분할 실패".into()));
        }
        Ok(vec![PlannedTask { title: "a".into(), input: "a.txt 작성".into(), agent: worker.into() }])
    }
    fn review_task(&self, _: &Task, _: &str, _: &str) -> Result<Review> {
        Err(Error::Manager("검토 실패".into()))
    }
    fn resolve_conflict(&self, _: &str, _: &str, _: &ConflictContext, _: &str) -> Option<String> {
        None
    }
}

#[test]
fn manager_errors_mark_run_failed_and_keep_original() {
    let env = Env::new();
    let folder = env.make_folder("mgr", &[("app.py", "x\n")]);
    let key = folder.to_string_lossy().into_owned();
    let r = pipeline::run_goal(&env.db, &key, "목표", &opts(1), &FailingManager { fail_plan: true }, None, None);
    assert!(matches!(r, Err(Error::Manager(_))));
    let run = &env.db.list_runs(None).unwrap()[0];
    assert_eq!(run.status, "failed");
    assert!(run.note.as_deref().unwrap().starts_with("관리 AI 오류"));

    let before = gitops::head_commit(&folder).unwrap();
    let r = pipeline::run_goal(&env.db, &key, "목표", &opts(1), &FailingManager { fail_plan: false }, None, None);
    assert!(matches!(r, Err(Error::Manager(m)) if m == "검토 실패"));
    assert_eq!(gitops::head_commit(&folder).unwrap(), before);
    assert!(!env.root().join("mgr.worktrees").exists()); // worktree 는 정리, 브랜치는 남김
    assert_eq!(git(&folder, &["branch", "--list", "mini/*"]).lines().count(), 1);
}

#[test]
fn stop_cancels_tasks_and_skips_merge() {
    let env = Env::new();
    let folder = env.make_folder("stop", &[("app.py", "x\n")]);
    let stop = Arc::new(AtomicBool::new(false));
    let s2 = Arc::clone(&stop);
    let on_event: pipeline::EventFn = Arc::new(move |ev| {
        if matches!(ev, PipelineEvent::TaskStatus { ref status, .. } if status == "running") {
            s2.store(true, Ordering::SeqCst); // 실행이 시작되면 바로 중단
        }
    });
    let mut o = opts(2);
    o.worker_agent = "mock".into();
    let start = std::time::Instant::now();
    let r = pipeline::run_goal(
        &env.db,
        &folder.to_string_lossy(),
        "a.txt 작성, b.txt 작성",
        &o,
        &AiManager,
        Some(on_event),
        Some(stop),
    );
    assert!(matches!(r, Err(Error::Stopped(_))), "{r:?}");
    assert!(start.elapsed().as_secs() < 25);
    let run = &env.db.list_runs(None).unwrap()[0];
    assert_eq!(run.status, "failed");
    assert_eq!(run.note.as_deref(), Some("사용자가 중단함"));
    assert!(tasks_of(&env, run.id).iter().all(|t| t.status != "merged" && t.status != "running"));
    assert_eq!(read(&folder.join("app.py")), "x\n");
}

#[test]
fn plain_run_does_not_take_pipeline_tasks() {
    let env = Env::new();
    let folder = env.make_folder("plain", &[("a", "a")]);
    let (p, _) = add_project(&env.db, "plain", &folder.to_string_lossy(), true).unwrap();
    let run = env.db.add_run(p.id, "목표", "mock").unwrap();
    let t = env.db.add_task(p.id, "x", "mock", "x", 600.0, Some(run), Some(1)).unwrap();
    Scheduler::new(Arc::clone(&env.db), 2, None).run_queued(None, RunFilter::Standalone).unwrap();
    assert_eq!(env.db.get_task(t).unwrap().unwrap().status, "queued");
}

// ---------------- CLI (실행 파일) ----------------

fn cli(env: &Env, args: &[&str]) -> (i32, String, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_agentdock"))
        .args(args)
        .env("AGENTDOCK_MINI_HOME", env.root().join("home"))
        .output()
        .unwrap();
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

#[test]
fn cli_auto_runs_and_run_show() {
    let env = Env::new();
    let folder = env.make_folder("cli-shop", &[("app.py", "print('x')\n")]);
    let f = folder.to_string_lossy();
    let (code, out, err) =
        cli(&env, &["auto", &f, "app.py 에 로그인 추가, README.md 작성", "--manager", "mock", "--agent", "mock"]);
    assert_eq!(code, 0, "{out}\n{err}");
    assert!(out.contains("Git 저장소가 없어 새로 만들고 첫 커밋을 저장했습니다"));
    assert!(out.contains("[관리 AI] 전체 작업을 하위 작업 2개로 나눴습니다"));
    assert!(out.contains("run 1 결과: 완료"));

    let (code, out, _) = cli(&env, &["run-show", "1"]);
    assert_eq!(code, 0);
    assert!(out.contains("run 1  [완료]  프로젝트 cli-shop"));
    assert!(out.contains("병합됨"));
    let (_, out, _) = cli(&env, &["runs"]);
    assert!(out.contains("cli-shop") && out.contains("완료"));

    // 해결 불가 → 종료 코드 2, 알림은 stderr
    let (code, _, err) =
        cli(&env, &["auto", "cli-shop", "app.py 에 a, app.py 에 b 해결불가", "--manager", "mock", "--agent", "mock"]);
    assert_eq!(code, 2);
    assert!(err.contains("사용자 확인 필요"));
    let (code, _, err) = cli(&env, &["run-show", "99"]);
    assert_eq!(code, 1);
    assert!(err.contains("전체 작업(run)이 없습니다"));
}

#[test]
fn cli_project_task_run_merge() {
    let env = Env::new();
    let plain = env.make_folder("cli-plain", &[("a.txt", "a\n")]);
    let p = plain.to_string_lossy();
    let (code, _, err) = cli(&env, &["project", "add", "x", &p, "--no-init"]);
    assert_eq!(code, 1);
    assert!(err.contains("Git 저장소가 아닙니다"));
    let (code, out, _) = cli(&env, &["project", "add", "demo", &p]);
    assert_eq!(code, 0);
    assert!(out.contains("Git 저장소가 없어 새로 만들고"));
    let (_, out, _) = cli(&env, &["project", "list"]);
    assert!(out.contains("demo"));
    let (code, out, _) = cli(&env, &["task", "add", "demo", "메모", "--input", "notes.txt 작성"]);
    assert_eq!(code, 0);
    assert!(out.contains("t1 (mock) 메모")); // AGENTDOCK_DEFAULT_AI=mock
    let (code, out, _) = cli(&env, &["run", "demo"]);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("[t1] 상태: 완료"));
    let (_, out, _) = cli(&env, &["diff", "t1"]);
    assert!(out.contains("notes.txt"));
    let (_, out, _) = cli(&env, &["logs", "1"]);
    assert!(out.contains("[mock t1]"));
    let (_, out, _) = cli(&env, &["check", "demo"]);
    assert!(out.contains("겹치는 파일이 없습니다"));
    let (code, out, _) = cli(&env, &["merge", "t1"]);
    assert_eq!(code, 0);
    assert!(out.contains("t1을 main 브랜치에 병합했습니다"));
    assert!(plain.join("notes.txt").exists());
    let (_, out, _) = cli(&env, &["task", "list"]);
    assert!(out.contains("병합됨"));
    let (code, _, err) = cli(&env, &["cancel", "t1"]);
    assert_eq!(code, 1);
    assert!(err.contains("실행 중이 아니어서"));
}
