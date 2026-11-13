//! 화면(egui):  agentdock gui
//!
//! ```text
//!  ┌ 프로젝트 ┐┌──── 작업 표 ────┐┌ 로그 | 변경 | 겹침 | 전체 작업 ┐
//!  │ 목록     ││ ID 제목 ... 상태 ││                               │
//!  │ [추가]   ││                 ││                               │
//!  └──────────┘└─────────────────┘└───────────────────────────────┘
//!   전체 작업: [..............]  관리 AI:[claude] 작업 AI:[claude] [관리 AI로 실행] [중단]
//!   [작업 추가] [실행] [취소] [병합]   동시 실행: [2]
//! ```
//!
//! 화면이 멈추지 않도록 오래 걸리는 일(실행, 병합, 겹침 검사)은 백그라운드 스레드에서 하고,
//! 그 결과는 채널(mpsc)에 넣은 뒤 화면 스레드가 그릴 때마다 꺼내 반영한다(Python 버전의 queue + after 와 같다).
//! 위젯은 화면 스레드에서만 만진다. 화면과 무관한 판단·문자열 만들기는 gui_logic.rs 에 있다.
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use eframe::egui::{self, Color32, RichText};

use crate::actions::{REPO_CREATED_MSG, add_project, merge_task, task_changes};
use crate::db::{AGENTS, DEFAULT_TIMEOUT, Database, Project, RunFilter, Task};
use crate::error::{Error, Result};
use crate::gui_logic::*;
use crate::manager::AiManager;
use crate::overlap::{CheckResult, check_project};
use crate::pipeline::{self, PipelineEvent, RunOptions};
use crate::runner::{NO_AI_MSG, default_ai, ensure_built};
use crate::scheduler::{SchedEvent, Scheduler, cancel_task};
use crate::util::which;

/// DB 다시 읽기 주기(다른 터미널에서 바뀐 상태 반영)
const REFRESH: Duration = Duration::from_millis(1000);
/// 백그라운드 이벤트 확인 주기
const POLL: Duration = Duration::from_millis(150);

/// 백그라운드 스레드 → 화면
enum UiEvent {
    Sched(SchedEvent),
    Pipeline(PipelineEvent),
    Error(String),
    Info(String),
    Overlap(CheckResult),
    Merged,
    /// 폴더 고르기 창(zenity/kdialog)의 결과: (어디에 쓸지, 경로)
    Folder(FolderTarget, String),
}

#[derive(Clone, Copy, PartialEq)]
enum FolderTarget {
    AddProject,
    Auto,
}

#[derive(Clone, Copy, PartialEq)]
enum Tab {
    Log,
    Diff,
    Overlap,
    Auto,
}

enum Dialog {
    Message { title: String, body: String, kind: MsgKind },
    ConfirmMerge { task_id: i64, body: String },
    ConfirmClose { body: String, stage: CloseStage },
    AddProject { path: String, name: String, error: String },
    AutoFolder { path: String, error: String },
    AddTask { project: Project, title: String, agent: String, input: String, timeout: String, error: String },
}

#[derive(Clone, Copy, PartialEq)]
enum MsgKind {
    Info,
    Warn,
    Error,
}

#[derive(Clone, Copy, PartialEq)]
enum CloseStage {
    Auto,
    Run,
}

/// 대화 상자 버튼을 누른 뒤 할 일
type AfterDialog = Box<dyn FnOnce(&mut App, &egui::Context)>;

/// 화면을 그리는 동안 모은 할 일(그린 뒤에 처리한다)
enum Action {
    SelectProject(i64),
    SelectTask(i64),
    AddProject,
    AddTask,
    Run,
    Cancel,
    Merge,
    Check,
    Auto,
    AutoStop,
    RefreshDiff,
}

pub struct App {
    db: Arc<Database>,
    tx: Sender<UiEvent>,
    rx: Receiver<UiEvent>,
    ctx: egui::Context,
    projects: Vec<Project>,
    selected_project: Option<i64>,
    tasks: Vec<Task>,
    selected_task: Option<i64>,
    tab: Tab,
    /// 오른쪽에 보여 주는 작업
    shown_task: Option<i64>,
    shown_seq: i64,
    logs: Vec<(String, Option<&'static str>)>,
    diff_files: Vec<String>,
    diff: Vec<(String, Option<&'static str>)>,
    overlap: Vec<(String, Option<&'static str>)>,
    auto_lines: Vec<(String, bool)>,
    goal: String,
    manager: String,
    worker: String,
    parallel: String,
    status: String,
    idle_text: String,
    run_thread: Option<JoinHandle<()>>,
    auto_thread: Option<JoinHandle<()>>,
    auto_stop: Arc<AtomicBool>,
    dialogs: Vec<Dialog>,
    last_refresh: Instant,
    allow_close: bool,
}

fn color(rgb: [u8; 3]) -> Color32 {
    Color32::from_rgb(rgb[0], rgb[1], rgb[2])
}

fn tag_color(tag: Option<&str>) -> Option<Color32> {
    match tag {
        Some("stderr") | Some("del") => Some(color([0xdc, 0x26, 0x26])),
        Some("system") => Some(color([0x6b, 0x72, 0x80])),
        Some("add") => Some(color([0x16, 0xa3, 0x4a])),
        Some("hunk") => Some(color([0x25, 0x63, 0xeb])),
        Some("warn") => Some(color([0xd9, 0x77, 0x06])),
        _ => None,
    }
}

/// 설치된 폴더 고르기 창(zenity → kdialog). 없으면 None(경로를 직접 입력한다).
fn folder_picker() -> Option<Vec<String>> {
    if which("zenity").is_some() {
        return Some(vec![
            "zenity".into(),
            "--file-selection".into(),
            "--directory".into(),
            "--title=프로젝트 폴더 선택".into(),
        ]);
    }
    if which("kdialog").is_some() {
        return Some(vec!["kdialog".into(), "--getexistingdirectory".into(), ".".into()]);
    }
    None
}

/// 한글이 보이도록 시스템 글꼴을 더한다(egui 기본 글꼴에는 한글이 없다).
fn install_korean_font(ctx: &egui::Context) {
    let mut candidates: Vec<String> = vec![
        "/usr/share/fonts/truetype/nanum/NanumGothic.ttf".into(),
        "/usr/share/fonts/truetype/nanum/NanumBarunGothic.ttf".into(),
        "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc".into(),
        "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc".into(),
        "/usr/share/fonts/truetype/noto/NotoSansKR-Regular.ttf".into(),
        "/usr/share/fonts/google-noto-cjk/NotoSansCJK-Regular.ttc".into(),
        "/mnt/c/Windows/Fonts/malgun.ttf".into(),
    ];
    if let Ok(out) = std::process::Command::new("fc-match").args(["-f", "%{file}", ":lang=ko"]).output() {
        let p = String::from_utf8_lossy(&out.stdout).trim().to_string();
        if !p.is_empty() {
            candidates.push(p);
        }
    }
    let mono_candidates = [
        "/usr/share/fonts/truetype/nanum/D2Coding-Ver1.3.2-20180524-ligature.ttf",
        "/usr/share/fonts/truetype/nanum/NanumGothicCoding.ttf",
    ];
    let mut fonts = egui::FontDefinitions::default();
    let mut added = false;
    if let Some(bytes) = candidates.iter().find_map(|p| std::fs::read(p).ok()) {
        fonts.font_data.insert("korean".into(), Arc::new(egui::FontData::from_owned(bytes)));
        fonts.families.entry(egui::FontFamily::Proportional).or_default().insert(0, "korean".into());
        fonts.families.entry(egui::FontFamily::Monospace).or_default().push("korean".into());
        added = true;
    }
    if let Some(bytes) = mono_candidates.iter().find_map(|p| std::fs::read(p).ok()) {
        fonts.font_data.insert("korean_mono".into(), Arc::new(egui::FontData::from_owned(bytes)));
        let mono = fonts.families.entry(egui::FontFamily::Monospace).or_default();
        let at = mono.len().saturating_sub(if added { 1 } else { 0 });
        mono.insert(at, "korean_mono".into());
    }
    ctx.set_fonts(fonts);
}

impl App {
    fn new(cc: &eframe::CreationContext<'_>, db: Arc<Database>) -> App {
        install_korean_font(&cc.egui_ctx);
        let (tx, rx) = channel();
        let ai = default_ai().unwrap_or_else(|| "claude".into());
        let mut app = App {
            db: Arc::clone(&db),
            tx,
            rx,
            ctx: cc.egui_ctx.clone(),
            projects: vec![],
            selected_project: None,
            tasks: vec![],
            selected_task: None,
            tab: Tab::Log,
            shown_task: None,
            shown_seq: 0,
            logs: vec![],
            diff_files: vec![],
            diff: vec![],
            overlap: vec![],
            auto_lines: vec![],
            goal: String::new(),
            // 실제 AI(설치된 claude, 없으면 codex)가 기본. 없으면 claude 로 두어 실행 때 설치 안내가 나오게 한다.
            manager: ai.clone(),
            worker: ai,
            parallel: "2".into(),
            status: "준비".into(),
            idle_text: "준비".into(),
            run_thread: None,
            auto_thread: None,
            auto_stop: Arc::new(AtomicBool::new(false)),
            dialogs: vec![],
            last_refresh: Instant::now(),
            allow_close: false,
        };
        let _ = Scheduler::new(db, 1, None).recover_stale(); // 지난번에 비정상 종료된 작업 정리
        if let Err(e) = ensure_built() {
            app.message("AgentDock Mini", &e.to_string(), MsgKind::Error);
        }
        if default_ai().is_none() {
            app.message(
                "AgentDock Mini",
                &NO_AI_MSG.replace("--manager mock --agent mock", "관리 AI·작업 AI 를 mock 으로 바꾸세요"),
                MsgKind::Warn,
            );
        }
        app.refresh_projects(None);
        app
    }

    fn message(&mut self, title: &str, body: &str, kind: MsgKind) {
        self.dialogs.push(Dialog::Message { title: title.into(), body: body.into(), kind });
    }

    // ---------- 데이터 읽기 ----------

    fn selected_project(&self) -> Option<&Project> {
        self.selected_project.and_then(|id| self.projects.iter().find(|p| p.id == id))
    }

    fn refresh_projects(&mut self, select: Option<i64>) {
        self.projects = self.db.list_projects().unwrap_or_default();
        if let Some(id) = select {
            self.selected_project = Some(id);
        }
        if self.selected_project().is_none() {
            self.selected_project = self.projects.first().map(|p| p.id);
        }
        self.refresh_tasks();
    }

    fn refresh_tasks(&mut self) {
        self.tasks = match self.selected_project {
            Some(pid) => self.db.list_tasks(Some(pid), None, RunFilter::Any).unwrap_or_default(),
            None => vec![],
        };
        if let Some(sel) = self.selected_task
            && !self.tasks.iter().any(|t| t.id == sel)
        {
            self.selected_task = None;
            self.show_task(None);
        }
        self.status = status_bar_text(&self.tasks, self.run_busy(), &self.idle_text);
    }

    fn run_busy(&self) -> bool {
        [&self.run_thread, &self.auto_thread].iter().any(|t| t.as_ref().is_some_and(|h| !h.is_finished()))
    }

    fn auto_busy(&self) -> bool {
        self.auto_thread.as_ref().is_some_and(|h| !h.is_finished())
    }

    /// 오른쪽 탭에 작업의 로그와 변경을 보여 준다.
    fn show_task(&mut self, task_id: Option<i64>) {
        if task_id != self.shown_task {
            self.shown_task = task_id;
            self.shown_seq = 0;
            self.logs.clear();
            self.show_diff();
        }
        self.append_new_logs();
    }

    fn append_new_logs(&mut self) {
        let Some(tid) = self.shown_task else { return };
        for r in self.db.get_logs(tid, self.shown_seq).unwrap_or_default() {
            self.logs.push((r.line, log_tag(&r.stream)));
            self.shown_seq = r.seq;
        }
    }

    fn show_diff(&mut self) {
        self.diff_files.clear();
        self.diff.clear();
        let Some(tid) = self.shown_task else { return };
        match task_changes(&self.db, tid) {
            Ok((files, diff)) => {
                self.diff_files = files;
                self.diff = diff_chunks(&diff);
            }
            Err(e) => self.diff = vec![(e.to_string(), None)],
        }
    }

    // ---------- 백그라운드 → 화면 ----------

    fn background(&self, work: impl FnOnce(&Sender<UiEvent>) -> Result<()> + Send + 'static) -> JoinHandle<()> {
        let tx = self.tx.clone();
        let ctx = self.ctx.clone();
        std::thread::spawn(move || {
            let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| work(&tx)));
            match res {
                Ok(Ok(())) => {}
                Ok(Err(e)) if e.is_user_error() => {
                    let _ = tx.send(UiEvent::Error(e.to_string()));
                }
                Ok(Err(e)) => {
                    let _ = tx.send(UiEvent::Error(format!("예상하지 못한 오류: {e}")));
                }
                Err(_) => {
                    let _ = tx.send(UiEvent::Error("예상하지 못한 오류로 작업 스레드가 끝났습니다".into()));
                }
            }
            ctx.request_repaint();
        })
    }

    fn drain_events(&mut self) {
        let mut changed = false;
        let mut logs_pending = false;
        while let Ok(ev) = self.rx.try_recv() {
            match ev {
                UiEvent::Sched(SchedEvent::Log(tid, _, _)) => logs_pending |= Some(tid) == self.shown_task,
                UiEvent::Sched(SchedEvent::Status(tid, status)) => {
                    changed = true;
                    if Some(tid) == self.shown_task && FINISHED_STATUSES.contains(&status.as_str()) {
                        self.show_diff();
                    }
                }
                UiEvent::Sched(SchedEvent::Finished) => changed = true,
                UiEvent::Error(m) => self.message("AgentDock Mini", &m, MsgKind::Error),
                UiEvent::Info(m) => self.message("AgentDock Mini", &m, MsgKind::Info),
                UiEvent::Overlap(r) => self.overlap = overlap_chunks(&r),
                UiEvent::Merged => {
                    changed = true;
                    self.show_diff();
                }
                UiEvent::Pipeline(ev) => {
                    let (c, l) = self.show_pipeline_event(ev);
                    changed |= c;
                    logs_pending |= l;
                }
                UiEvent::Folder(target, path) => match self.dialogs.last_mut() {
                    Some(Dialog::AddProject { path: p, name, .. }) if target == FolderTarget::AddProject => {
                        *name = default_project_name(&path);
                        *p = path;
                    }
                    Some(Dialog::AutoFolder { path: p, .. }) if target == FolderTarget::Auto => *p = path,
                    _ => {}
                },
            }
        }
        if logs_pending {
            self.append_new_logs();
        }
        if changed {
            self.refresh_tasks();
        }
    }

    /// 자동 흐름 이벤트를 '전체 작업' 탭에 쓰고, 필요하면 알림 창을 띄운다. (작업 표를 새로 그릴지, 로그를 읽을지)
    fn show_pipeline_event(&mut self, ev: PipelineEvent) -> (bool, bool) {
        if let PipelineEvent::Log { task_id, .. } = &ev {
            // 하위 작업 로그는 작업을 선택하면 로그 탭에서 본다
            return (false, Some(*task_id) == self.shown_task);
        }
        let lines = pipeline_event_lines(&ev);
        let warn = matches!(ev, PipelineEvent::NeedsUser { .. });
        self.auto_lines.extend(lines.iter().map(|l| (l.clone(), warn)));
        match &ev {
            PipelineEvent::Project { .. } => self.refresh_projects(None),
            PipelineEvent::NeedsUser { .. } => {
                self.message("사용자 확인 필요", &needs_user_message(&ev), MsgKind::Warn)
            }
            PipelineEvent::Finished(s) => {
                // 다음 실행 전까지 상태 표시줄에 보인다
                self.idle_text = lines.get(1).map(|l| l.trim().to_string()).unwrap_or_else(|| "자동 흐름 끝".into());
                self.status = self.idle_text.clone();
                if run_finished_is_alert(&s.status) && s.status == "failed" {
                    self.message("전체 작업", lines.join("\n").trim(), MsgKind::Warn);
                }
            }
            PipelineEvent::Merge { task_id, .. } | PipelineEvent::TaskStatus { task_id, .. }
                if Some(*task_id) == self.shown_task =>
            {
                self.show_diff();
            }
            _ => {}
        }
        let changed = matches!(
            ev,
            PipelineEvent::Plan { .. }
                | PipelineEvent::TaskStatus { .. }
                | PipelineEvent::Merge { .. }
                | PipelineEvent::Finished(_)
        );
        (changed, false)
    }

    // ---------- 버튼 ----------

    fn on_auto(&mut self, key: Option<String>) {
        if self.auto_busy() {
            self.message(
                "관리 AI로 실행",
                "이미 전체 작업을 처리하고 있습니다. 끝난 뒤 다시 실행하세요.",
                MsgKind::Info,
            );
            return;
        }
        let goal = self.goal.trim().to_string();
        if goal.is_empty() {
            self.message("관리 AI로 실행", "전체 작업 내용을 입력하세요.", MsgKind::Warn);
            return;
        }
        let parallel = match parse_parallel(&self.parallel) {
            Ok(p) => p,
            Err(e) => return self.message("관리 AI로 실행", &e, MsgKind::Warn),
        };
        let key = match key.or_else(|| self.selected_project().map(|p| p.name.clone())) {
            Some(k) => k,
            None => {
                // 프로젝트가 없으면 폴더를 고른다
                self.dialogs.push(Dialog::AutoFolder { path: String::new(), error: String::new() });
                return;
            }
        };
        self.auto_stop = Arc::new(AtomicBool::new(false));
        self.tab = Tab::Auto;
        self.auto_lines = vec![(format!("전체 작업: {goal}"), false)];
        let tx = self.tx.clone();
        let ctx = self.ctx.clone();
        let on_event: pipeline::EventFn = Arc::new(move |ev| {
            let _ = tx.send(UiEvent::Pipeline(ev));
            ctx.request_repaint();
        });
        let opts = RunOptions {
            manager: self.manager.clone(),
            worker_agent: self.worker.clone(),
            parallel,
            ..Default::default()
        };
        let db = Arc::clone(&self.db);
        let stop = Arc::clone(&self.auto_stop);
        self.auto_thread = Some(self.background(move |_| {
            match pipeline::run_goal(&db, &key, &goal, &opts, &AiManager, Some(on_event), Some(stop)) {
                Ok(_) => Ok(()),
                Err(Error::Manager(m)) => Err(Error::Action(format!("관리 AI 오류: {m}"))),
                Err(e) => Err(e),
            }
        }));
        self.status = "관리 AI 실행 시작".into();
    }

    fn on_auto_stop(&mut self) {
        if self.auto_busy() {
            self.auto_stop.store(true, Ordering::SeqCst);
            self.status = "중단하는 중...".into();
        }
    }

    fn on_run(&mut self) {
        if self.run_thread.as_ref().is_some_and(|h| !h.is_finished()) {
            self.message("실행", "이미 실행 중입니다. 새로 추가한 작업은 자동으로 이어서 실행됩니다.", MsgKind::Info);
            return;
        }
        let parallel = match parse_parallel(&self.parallel) {
            Ok(p) => p,
            Err(e) => return self.message("실행", &e, MsgKind::Warn),
        };
        let tx = self.tx.clone();
        let ctx = self.ctx.clone();
        let cb: crate::scheduler::SchedCallback = Arc::new(move |ev| {
            let _ = tx.send(UiEvent::Sched(ev));
            ctx.request_repaint();
        });
        let sched = Scheduler::new(Arc::clone(&self.db), parallel, Some(cb));
        let pid = self.selected_project;
        self.run_thread = Some(self.background(move |_| sched.run_queued(pid, RunFilter::Standalone)));
        self.status = "실행 시작".into();
    }

    fn on_cancel(&mut self) {
        let Some(tid) = self.selected_task else { return };
        match cancel_task(&self.db, tid) {
            Ok(m) => self.status = m,
            Err(e) => self.message("취소", &e.to_string(), MsgKind::Warn),
        }
        self.refresh_tasks();
    }

    fn on_merge(&mut self) {
        let Some(tid) = self.selected_task else { return };
        let Ok(Some(task)) = self.db.get_task(tid) else {
            self.refresh_tasks(); // 그 사이 다른 곳에서 지워졌다
            return;
        };
        if let Some(reason) = merge_block_reason(&task) {
            return self.message("병합", &reason, MsgKind::Warn);
        }
        match task_changes(&self.db, tid) {
            Ok((files, _)) => {
                let body = merge_confirm_message(&task, &files, MERGE_LIST_LIMIT);
                self.dialogs.push(Dialog::ConfirmMerge { task_id: tid, body });
            }
            Err(e) => self.message("병합", &e.to_string(), MsgKind::Error),
        }
    }

    fn do_merge(&mut self, tid: i64) {
        let db = Arc::clone(&self.db);
        self.background(move |tx| {
            match merge_task(&db, tid) {
                Ok(m) => {
                    let _ = tx.send(UiEvent::Info(m));
                }
                Err(e @ Error::MergeConflict(_)) => {
                    let _ = tx.send(UiEvent::Error(e.to_string()));
                }
                Err(e) => {
                    let _ = tx.send(UiEvent::Merged);
                    return Err(e);
                }
            }
            let _ = tx.send(UiEvent::Merged);
            Ok(())
        });
    }

    fn on_check(&mut self) {
        let Some(project) = self.selected_project().cloned() else { return };
        self.overlap = vec![("검사 중...\n".into(), None)];
        self.tab = Tab::Overlap;
        let db = Arc::clone(&self.db);
        self.background(move |tx| {
            let r = check_project(&db, &project)?;
            let _ = tx.send(UiEvent::Overlap(r));
            Ok(())
        });
    }

    fn browse(&self, target: FolderTarget) {
        let Some(cmd) = folder_picker() else { return };
        let tx = self.tx.clone();
        let ctx = self.ctx.clone();
        std::thread::spawn(move || {
            if let Ok(out) = std::process::Command::new(&cmd[0]).args(&cmd[1..]).output() {
                let p = String::from_utf8_lossy(&out.stdout).trim().to_string();
                if out.status.success() && !p.is_empty() {
                    let _ = tx.send(UiEvent::Folder(target, p));
                    ctx.request_repaint();
                }
            }
        });
    }

    /// 창 닫기 요청: 진행 중인 일이 있으면 물어본다.
    fn on_close_requested(&mut self, ctx: &egui::Context) {
        if self.allow_close {
            return;
        }
        if self.dialogs.iter().any(|d| matches!(d, Dialog::ConfirmClose { .. })) {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            return;
        }
        if self.auto_busy() {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.dialogs.push(Dialog::ConfirmClose {
                body: "관리 AI 자동 흐름이 진행 중입니다. 중단하고 종료할까요?\n(실행 중인 하위 작업은 취소되고, 남은 작업은 병합하지 않습니다)".into(),
                stage: CloseStage::Auto,
            });
            return;
        }
        if let Some(body) = self.run_close_question() {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.dialogs.push(Dialog::ConfirmClose { body, stage: CloseStage::Run });
        }
    }

    fn run_close_question(&self) -> Option<String> {
        let running = self.db.list_tasks(None, Some("running"), RunFilter::Any).unwrap_or_default().len();
        let run_busy = self.run_thread.as_ref().is_some_and(|h| !h.is_finished());
        close_needs_confirm(running, run_busy).then(|| format!("실행 중인 작업 {running}개를 취소하고 종료할까요?"))
    }

    fn confirm_close(&mut self, ctx: &egui::Context, stage: CloseStage) {
        if stage == CloseStage::Auto {
            self.auto_stop.store(true, Ordering::SeqCst);
            if let Some(h) = self.auto_thread.take() {
                let end = Instant::now() + Duration::from_secs_f64(pipeline::STOP_WAIT + 5.0);
                while !h.is_finished() && Instant::now() < end {
                    std::thread::sleep(Duration::from_millis(100));
                }
            }
            if let Some(body) = self.run_close_question() {
                self.dialogs.push(Dialog::ConfirmClose { body, stage: CloseStage::Run });
                return;
            }
        } else {
            for t in self.db.list_tasks(None, Some("running"), RunFilter::Any).unwrap_or_default() {
                let _ = cancel_task(&self.db, t.id);
            }
            for t in self.db.list_tasks(None, Some("queued"), RunFilter::Any).unwrap_or_default() {
                let _ = self.db.cancel_if_queued(t.id);
            }
            if let Some(h) = self.run_thread.take() {
                let end = Instant::now() + Duration::from_secs(10);
                while !h.is_finished() && Instant::now() < end {
                    std::thread::sleep(Duration::from_millis(100));
                }
            }
        }
        self.allow_close = true;
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }

    // ---------- 그리기 ----------

    fn draw_text_lines(ui: &mut egui::Ui, id: &str, lines: &[(String, Option<&'static str>)], stick: bool) {
        let row_h = ui.text_style_height(&egui::TextStyle::Monospace);
        egui::ScrollArea::both().id_salt(id).auto_shrink([false, false]).stick_to_bottom(stick).show_rows(
            ui,
            row_h,
            lines.len(),
            |ui, range| {
                for (text, tag) in &lines[range] {
                    let mut rt = RichText::new(text.trim_end_matches(['\n', '\r'])).monospace();
                    if let Some(c) = tag_color(*tag) {
                        rt = rt.color(c);
                    }
                    ui.label(rt);
                }
            },
        );
    }

    fn draw_main(&mut self, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
        // 아래: 버튼과 상태 표시줄
        egui::Panel::bottom("buttons").show(ui, |ui| {
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                if ui.button("작업 추가").clicked() {
                    actions.push(Action::AddTask);
                }
                if ui.button("실행").clicked() {
                    actions.push(Action::Run);
                }
                if ui.button("취소").clicked() {
                    actions.push(Action::Cancel);
                }
                if ui.button("병합").clicked() {
                    actions.push(Action::Merge);
                }
                ui.add_space(12.0);
                ui.label("동시 실행:");
                ui.add(egui::TextEdit::singleline(&mut self.parallel).desired_width(32.0));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(&self.status);
                });
            });
            ui.add_space(4.0);
        });
        // 그 위: 전체 작업 → 관리 AI 로 실행
        egui::Panel::bottom("auto").show(ui, |ui| {
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.label("전체 작업:");
                let w = (ui.available_width() - 420.0).max(160.0);
                ui.add(
                    egui::TextEdit::singleline(&mut self.goal)
                        .desired_width(w)
                        .hint_text("예: app.py 에 로그인 추가, README.md 작성"),
                );
                for (label, id, var, choices) in [
                    ("관리 AI:", "mgr", &mut self.manager, pipeline::MANAGER_CHOICES),
                    ("작업 AI:", "wrk", &mut self.worker, pipeline::WORKER_CHOICES),
                ] {
                    ui.label(label);
                    egui::ComboBox::from_id_salt(id).selected_text(var.as_str()).width(70.0).show_ui(ui, |ui| {
                        for c in choices {
                            ui.selectable_value(var, c.to_string(), *c);
                        }
                    });
                }
                if ui.button("관리 AI로 실행").clicked() {
                    actions.push(Action::Auto);
                }
                if ui.button("중단").clicked() {
                    actions.push(Action::AutoStop);
                }
            });
            ui.add_space(2.0);
        });

        // 왼쪽: 프로젝트
        egui::Panel::left("projects").resizable(true).default_size(180.0).show(ui, |ui| {
            ui.label(RichText::new("프로젝트").strong());
            if ui.button("프로젝트 추가").clicked() {
                actions.push(Action::AddProject);
            }
            ui.separator();
            egui::ScrollArea::vertical().id_salt("plist").auto_shrink([false, false]).show(ui, |ui| {
                for p in &self.projects {
                    if ui
                        .selectable_label(Some(p.id) == self.selected_project, &p.name)
                        .on_hover_text(&p.path)
                        .clicked()
                    {
                        actions.push(Action::SelectProject(p.id));
                    }
                }
            });
        });

        // 오른쪽: 탭
        egui::Panel::right("tabs").resizable(true).default_size(460.0).show(ui, |ui| {
            ui.horizontal(|ui| {
                for (t, label) in [
                    (Tab::Log, "로그"),
                    (Tab::Diff, "변경 파일·diff"),
                    (Tab::Overlap, "겹침 경고"),
                    (Tab::Auto, "전체 작업"),
                ] {
                    ui.selectable_value(&mut self.tab, t, label);
                }
            });
            ui.separator();
            match self.tab {
                Tab::Log => Self::draw_text_lines(ui, "log", &self.logs, true),
                Tab::Diff => {
                    if ui.button("변경 다시 읽기").clicked() {
                        actions.push(Action::RefreshDiff);
                    }
                    egui::ScrollArea::vertical().id_salt("dfiles").max_height(90.0).show(ui, |ui| {
                        for f in &self.diff_files {
                            ui.label(RichText::new(f).monospace());
                        }
                    });
                    ui.separator();
                    Self::draw_text_lines(ui, "diff", &self.diff, false);
                }
                Tab::Overlap => {
                    if ui.button("겹침 검사").clicked() {
                        actions.push(Action::Check);
                    }
                    Self::draw_text_lines(ui, "overlap", &self.overlap, false);
                }
                Tab::Auto => {
                    let lines: Vec<(String, Option<&'static str>)> = self
                        .auto_lines
                        .iter()
                        .map(|(l, w)| (l.clone(), if *w { Some("stderr") } else { None }))
                        .collect();
                    Self::draw_text_lines(ui, "auto", &lines, true);
                }
            }
        });

        // 가운데: 작업 표
        egui::CentralPanel::default().show(ui, |ui| {
            ui.label(RichText::new("작업").strong());
            egui::ScrollArea::both().id_salt("tasks").auto_shrink([false, false]).show(ui, |ui| {
                egui::Grid::new("task_grid").striped(true).num_columns(5).spacing([12.0, 4.0]).show(ui, |ui| {
                    for h in ["ID", "제목", "에이전트", "상태", "브랜치"] {
                        ui.label(RichText::new(h).strong());
                    }
                    ui.end_row();
                    for t in &self.tasks {
                        let row = task_row(t);
                        let selected = Some(t.id) == self.selected_task;
                        let c = color(status_color(&t.status));
                        let mut clicked = ui.selectable_label(selected, RichText::new(&row[0]).color(c)).clicked();
                        clicked |= ui.selectable_label(selected, &row[1]).clicked();
                        clicked |= ui.selectable_label(selected, &row[2]).clicked();
                        clicked |= ui.selectable_label(selected, RichText::new(&row[3]).color(c)).clicked();
                        clicked |= ui.selectable_label(selected, &row[4]).clicked();
                        if clicked {
                            actions.push(Action::SelectTask(t.id));
                        }
                        ui.end_row();
                    }
                });
            });
        });
    }

    /// 대화 상자는 한 번에 하나(맨 마지막 것)만 보여 준다.
    fn draw_dialog(&mut self, ctx: &egui::Context) {
        let Some(dialog) = self.dialogs.last_mut() else { return };
        let mut close = false;
        let mut after: Option<AfterDialog> = None;
        let picker = folder_picker().is_some();
        egui::Modal::new(egui::Id::unique("dialog")).show(ctx, |ui| {
            ui.set_max_width(520.0);
            match dialog {
                Dialog::Message { title, body, kind } => {
                    let icon = match kind {
                        MsgKind::Info => "ℹ",
                        MsgKind::Warn => "⚠",
                        MsgKind::Error => "✖",
                    };
                    ui.heading(format!("{icon} {title}"));
                    ui.add_space(6.0);
                    ui.label(body.as_str());
                    ui.add_space(8.0);
                    if ui.button("확인").clicked() {
                        close = true;
                    }
                }
                Dialog::ConfirmMerge { task_id, body } => {
                    ui.heading("병합 승인");
                    ui.add_space(6.0);
                    ui.label(RichText::new(body.as_str()).monospace());
                    ui.horizontal(|ui| {
                        if ui.button("예").clicked() {
                            let tid = *task_id;
                            after = Some(Box::new(move |app, _| app.do_merge(tid)));
                            close = true;
                        }
                        if ui.button("아니요").clicked() {
                            close = true;
                        }
                    });
                }
                Dialog::ConfirmClose { body, stage } => {
                    ui.heading("종료");
                    ui.label(body.as_str());
                    ui.horizontal(|ui| {
                        if ui.button("예").clicked() {
                            let st = *stage;
                            after = Some(Box::new(move |app, ctx| app.confirm_close(ctx, st)));
                            close = true;
                        }
                        if ui.button("아니요").clicked() {
                            close = true;
                        }
                    });
                }
                Dialog::AddProject { path, name, error } => {
                    ui.heading("프로젝트 추가");
                    ui.horizontal(|ui| {
                        ui.label("폴더:");
                        let r = ui.add(egui::TextEdit::singleline(path).desired_width(320.0).hint_text("/home/me/my-project"));
                        if r.changed() {
                            *name = default_project_name(path);
                        }
                        if picker && ui.button("찾기…").clicked() {
                            after = Some(Box::new(|app, _| app.browse(FolderTarget::AddProject)));
                        }
                    });
                    ui.horizontal(|ui| {
                        ui.label("이름:");
                        ui.add(egui::TextEdit::singleline(name).desired_width(200.0));
                    });
                    ui.label(RichText::new("Git 저장소가 아니면 자동으로 git init 과 첫 커밋을 만듭니다.").color(color([0x6b, 0x72, 0x80])));
                    if !error.is_empty() {
                        ui.colored_label(color([0xdc, 0x26, 0x26]), error.as_str());
                    }
                    ui.horizontal(|ui| {
                        if ui.button("추가").clicked() {
                            let (p, n) = (path.trim().to_string(), name.trim().to_string());
                            after = Some(Box::new(move |app, _| app.submit_project(&p, &n)));
                        }
                        if ui.button("닫기").clicked() {
                            close = true;
                        }
                    });
                }
                Dialog::AutoFolder { path, error } => {
                    ui.heading("프로젝트 폴더 선택");
                    ui.label("관리 AI 로 실행할 프로젝트 폴더를 고르세요.");
                    ui.horizontal(|ui| {
                        ui.add(egui::TextEdit::singleline(path).desired_width(360.0));
                        if picker && ui.button("찾기…").clicked() {
                            after = Some(Box::new(|app, _| app.browse(FolderTarget::Auto)));
                        }
                    });
                    if !error.is_empty() {
                        ui.colored_label(color([0xdc, 0x26, 0x26]), error.as_str());
                    }
                    ui.horizontal(|ui| {
                        if ui.button("실행").clicked() {
                            if Path::new(path.trim()).is_dir() {
                                let p = path.trim().to_string();
                                after = Some(Box::new(move |app, _| app.on_auto(Some(p))));
                                close = true;
                            } else {
                                *error = "폴더가 없습니다.".into();
                            }
                        }
                        if ui.button("닫기").clicked() {
                            close = true;
                        }
                    });
                }
                Dialog::AddTask { project, title, agent, input, timeout, error } => {
                    ui.heading(format!("작업 추가 — {}", project.name));
                    egui::Grid::new("task_form").num_columns(2).spacing([8.0, 6.0]).show(ui, |ui| {
                        ui.label("제목");
                        ui.add(egui::TextEdit::singleline(title).desired_width(360.0));
                        ui.end_row();
                        ui.label("에이전트");
                        egui::ComboBox::from_id_salt("agent").selected_text(agent.as_str()).show_ui(ui, |ui| {
                            for a in AGENTS {
                                ui.selectable_value(agent, a.to_string(), *a);
                            }
                        });
                        ui.end_row();
                        ui.label("프롬프트/명령");
                        ui.add(egui::TextEdit::multiline(input).desired_rows(5).desired_width(360.0));
                        ui.end_row();
                        ui.label("시간 제한(초)");
                        ui.add(egui::TextEdit::singleline(timeout).desired_width(80.0));
                        ui.end_row();
                    });
                    ui.label(
                        RichText::new("claude·codex: 프롬프트대로 AI가 작업 폴더의 파일을 고칩니다. shell: 명령을 그대로 실행합니다. mock: 시연용 가짜 AI.")
                            .color(color([0x6b, 0x72, 0x80])),
                    );
                    if !error.is_empty() {
                        ui.colored_label(color([0xdc, 0x26, 0x26]), error.as_str());
                    }
                    ui.horizontal(|ui| {
                        if ui.button("추가").clicked() {
                            match parse_task_form(title, input, timeout) {
                                Ok((t, i, to)) => {
                                    let (pid, a) = (project.id, agent.clone());
                                    after = Some(Box::new(move |app, _| app.submit_task(pid, &t, &a, &i, to)));
                                }
                                Err(e) => *error = e,
                            }
                        }
                        if ui.button("닫기").clicked() {
                            close = true;
                        }
                    });
                }
            }
        });
        if close {
            self.dialogs.pop();
        }
        if let Some(f) = after {
            f(self, ctx);
        }
    }

    fn submit_project(&mut self, path: &str, name: &str) {
        let set_err = |app: &mut App, e: String| {
            if let Some(Dialog::AddProject { error, .. }) = app.dialogs.last_mut() {
                *error = e;
            }
        };
        if path.is_empty() || name.is_empty() {
            return set_err(self, "폴더와 이름을 입력하세요.".into());
        }
        match add_project(&self.db, name, path, true) {
            Ok((p, created)) => {
                self.dialogs.pop();
                self.refresh_projects(Some(p.id));
                if created {
                    self.message("프로젝트 추가", &format!("{REPO_CREATED_MSG}.\n{}", p.path), MsgKind::Info);
                }
            }
            Err(e) => set_err(self, e.to_string()),
        }
    }

    fn submit_task(&mut self, project_id: i64, title: &str, agent: &str, input: &str, timeout: f64) {
        match self.db.add_task(project_id, title, agent, input, timeout, None, None) {
            Ok(tid) => {
                self.dialogs.pop();
                self.refresh_tasks();
                self.selected_task = Some(tid);
                self.show_task(Some(tid));
            }
            Err(e) => {
                if let Some(Dialog::AddTask { error, .. }) = self.dialogs.last_mut() {
                    *error = e.to_string();
                }
            }
        }
    }

    fn handle(&mut self, action: Action) {
        match action {
            Action::SelectProject(id) => {
                self.selected_project = Some(id);
                self.refresh_tasks();
            }
            Action::SelectTask(id) => {
                self.selected_task = Some(id);
                self.show_task(Some(id));
            }
            Action::AddProject => {
                self.dialogs.push(Dialog::AddProject { path: String::new(), name: String::new(), error: String::new() })
            }
            Action::AddTask => match self.selected_project().cloned() {
                Some(project) => self.dialogs.push(Dialog::AddTask {
                    project,
                    title: String::new(),
                    agent: default_ai().unwrap_or_else(|| "claude".into()),
                    input: String::new(),
                    timeout: crate::util::fmt_g(DEFAULT_TIMEOUT),
                    error: String::new(),
                }),
                None => self.message("작업 추가", "먼저 프로젝트를 추가하고 선택하세요.", MsgKind::Info),
            },
            Action::Run => self.on_run(),
            Action::Cancel => self.on_cancel(),
            Action::Merge => self.on_merge(),
            Action::Check => self.on_check(),
            Action::Auto => self.on_auto(None),
            Action::AutoStop => self.on_auto_stop(),
            Action::RefreshDiff => self.show_diff(),
        }
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        // 처리 중 문제가 있어도 다음 갱신은 반드시 예약한다(화면 갱신이 멈추지 않게).
        ctx.request_repaint_after(POLL);
        self.drain_events();
        if self.last_refresh.elapsed() >= REFRESH {
            self.last_refresh = Instant::now();
            self.refresh_tasks();
            self.append_new_logs();
        }
        if ctx.input(|i| i.viewport().close_requested()) {
            self.on_close_requested(&ctx);
        }
        let mut actions = Vec::new();
        self.draw_main(ui, &mut actions);
        for a in actions {
            if self.dialogs.is_empty() {
                self.handle(a);
            }
        }
        self.draw_dialog(&ctx);
    }
}

/// 화면을 연다. 창을 닫을 때까지 돌아오지 않는다.
pub fn main(db: Arc<Database>) -> Result<()> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("AgentDock Mini")
            .with_inner_size([1200.0, 680.0])
            .with_min_inner_size([900.0, 500.0])
            .with_app_id("agentdock-mini"), // 바로가기(StartupWMClass)와 창을 묶는 이름
        ..Default::default()
    };
    eframe::run_native("AgentDock Mini", options, Box::new(move |cc| Ok(Box::new(App::new(cc, db))))).map_err(|e| {
        Error::Action(format!("창을 열 수 없습니다({e}). WSL 에서는 WSLg(Windows 11) 또는 X 서버가 필요합니다."))
    })?;
    Ok(())
}
