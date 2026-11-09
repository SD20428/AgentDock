//! Restart of managed sessions as an explicit user action: one at a time
//! (`restart_session`) or several at once (`restart_sessions`, a *batch*).
//!
//! * A source is **claimed** while it is being restarted: a second request for
//!   the same source (double click, second window, single vs. bulk) is
//!   refused instead of starting a second process. After a successful restart
//!   the source records `restarted_to` and is never restarted again.
//! * The batch fixes its targets when it is created (ids + the running state
//!   the user confirmed); every item is checked again right before it runs.
//!   Sessions created later are never pulled in.
//! * A running target is restarted only if the user allowed stopping running
//!   sessions: the stop is requested, and a new process starts only after the
//!   old one has really ended. A stop that does not finish in time leaves the
//!   item `check` (no new process).
//! * Observed sessions, orchestrator-owned runs (project tasks, manager turns,
//!   AI support) and sessions from an earlier supervisor run (their request is
//!   not kept) are never restarted here.
//! * Batches live in the supervisor (they survive a GUI restart / reconnect);
//!   a supervisor restart loses them — new sessions still carry
//!   `restarted_from`, so the outcome can be reconciled from the session list.

use std::collections::{HashMap, VecDeque};

use super::*;

/// Processes started at the same time by one batch.
pub const RESTART_CONCURRENCY: usize = 3;
/// How long a stop may take before the item is left for the user to check.
pub const STOP_TIMEOUT: Duration = Duration::from_secs(15);
const MAX_BATCHES: usize = 20;

/// Whether a shell can be started on this machine (Err: why not).
pub type ShellCheck = Arc<dyn Fn(&ShellKind) -> Result<(), String> + Send + Sync>;

#[derive(Default)]
pub(super) struct RestartState {
    /// source session id → who restarts it ("single" or a batch id).
    claims: Mutex<HashMap<String, String>>,
    batches: Mutex<VecDeque<Arc<Mutex<RestartBatch>>>>,
}

/// Released when dropped (also on early returns and panics).
pub(super) struct Claim {
    inner: Weak<Inner>,
    id: String,
}

impl Drop for Claim {
    fn drop(&mut self) {
        if let Some(inner) = self.inner.upgrade() {
            inner.restart.claims.lock().unwrap().remove(&self.id);
        }
    }
}

/// One session in the scope of a restart, with why it cannot be restarted.
#[derive(Debug, Clone, Serialize)]
pub struct RestartCandidate {
    pub id: String,
    pub name: String,
    pub kind: String,
    pub project_id: Option<String>,
    pub shell_label: String,
    pub command: Option<String>,
    pub cwd: Option<String>,
    pub state: SessionState,
    pub live: bool,
    pub created_at: String,
    /// None: can be restarted.
    pub blocked: Option<String>,
    /// observed | orchestrated | no_spec | restarted | busy | cwd_missing | shell_missing
    pub block_kind: Option<&'static str>,
    pub restarted_to: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct RestartPlan {
    /// None = every session; Some = only that project's sessions.
    pub project_id: Option<String>,
    pub items: Vec<RestartCandidate>,
    /// Stored sessions of the scope that are not listed (older than the most
    /// recent ones). Only sessions started by the current supervisor run can
    /// be restarted, and all of those are always listed.
    pub omitted_history: u64,
}

#[derive(Debug, Clone, Deserialize)]
pub struct RestartTarget {
    pub id: String,
    /// Running state the user saw when confirming.
    #[serde(default)]
    pub live: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct RestartItem {
    pub source_id: String,
    pub name: String,
    pub project_id: Option<String>,
    /// The user confirmed it as running (it is stopped first).
    pub was_live: bool,
    /// pending | stopping | starting | started | failed | excluded | check | cancelled
    pub status: &'static str,
    pub reason: Option<String>,
    pub new_id: Option<String>,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct RestartBatch {
    pub id: String,
    pub project_id: Option<String>,
    pub created_at: String,
    pub allow_running: bool,
    pub cancel_requested: bool,
    pub done: bool,
    pub items: Vec<RestartItem>,
}

const OPEN: [&str; 3] = ["pending", "stopping", "starting"];

impl SessionManager {
    pub(super) fn restart_claimed(&self, id: &str) -> bool {
        self.inner.restart.claims.lock().unwrap().contains_key(id)
    }

    pub(super) fn claim_restart(&self, id: &str, by: &str) -> Result<Claim, String> {
        let mut c = self.inner.restart.claims.lock().unwrap();
        if c.contains_key(id) {
            return Err("이 세션은 이미 재실행 중입니다 (중복 실행 방지)".into());
        }
        c.insert(id.to_string(), by.to_string());
        Ok(Claim {
            inner: Arc::downgrade(&self.inner),
            id: id.to_string(),
        })
    }

    /// Why `e` cannot be restarted (None: it can). The running state is not
    /// checked here: running sessions are allowed by the caller's choice.
    pub(super) fn restart_block(
        &self,
        e: &Entry,
        shell_ok: Option<&ShellCheck>,
        own_claim: bool,
    ) -> Option<(&'static str, String)> {
        let m = e.meta.lock().unwrap().clone();
        if m.kind != "managed" {
            return Some((
                "observed",
                "외부 관찰 세션 — 외부 프로세스는 AgentDock이 종료하거나 다시 실행하지 않습니다"
                    .into(),
            ));
        }
        let spec = e.spec.lock().unwrap().clone();
        let Some(spec) = spec else {
            return Some((
                "no_spec",
                "원래 실행 설정이 없어 재실행할 수 없습니다".into(),
            ));
        };
        if spec.exec.is_some() || m.run_id.is_some() {
            return Some((
                "orchestrated",
                "프로젝트 AI 실행(관리 AI 턴·작업자·AI 지원) — 일반 셸로 복제하지 않습니다. 프로젝트 화면의 재시도를 사용하세요".into(),
            ));
        }
        if let Some(n) = &m.restarted_to {
            return Some((
                "restarted",
                format!("이미 새 세션({})으로 재실행되었습니다", short_id(n)),
            ));
        }
        if !own_claim && self.restart_claimed(&m.id) {
            return Some(("busy", "다른 재실행이 진행 중입니다".into()));
        }
        if !matches!(spec.shell, ShellKind::Wsl { .. }) {
            if let Some(c) = spec.cwd.as_deref().filter(|c| !c.trim().is_empty()) {
                if !std::path::Path::new(c).is_dir() {
                    return Some(("cwd_missing", format!("작업 폴더가 없습니다: {c}")));
                }
            }
        }
        if let Some(check) = shell_ok {
            if let Err(why) = check(&spec.shell) {
                return Some(("shell_missing", why));
            }
        }
        None
    }

    /// Sessions of the scope (every session, or one project's) and whether
    /// each can be restarted. Read-only.
    pub fn restart_plan(&self, project_id: Option<&str>, shell_ok: &ShellCheck) -> RestartPlan {
        let in_scope = |p: &Option<String>| project_id.is_none() || p.as_deref() == project_id;
        let mut items = Vec::new();
        let mut ids = std::collections::HashSet::new();
        for (id, e) in self.entries() {
            let snap = self.merged(&id, &e);
            if !in_scope(&snap.project_id) {
                continue;
            }
            ids.insert(id.clone());
            let block = self.restart_block(&e, Some(shell_ok), false);
            items.push(candidate(&snap, block));
        }
        let stored = self.inner.storage.list_sessions(500).unwrap_or_default();
        for snap in stored {
            if ids.contains(&snap.id) || !in_scope(&snap.project_id) {
                continue;
            }
            let block = if snap.kind != "managed" {
                (
                    "observed",
                    "외부 관찰 세션 — 외부 프로세스는 AgentDock이 종료하거나 다시 실행하지 않습니다"
                        .to_string(),
                )
            } else if snap.run_id.is_some() {
                (
                    "orchestrated",
                    "프로젝트 AI 실행 — 프로젝트 화면의 재시도를 사용하세요".to_string(),
                )
            } else if let Some(n) = &snap.restarted_to {
                (
                    "restarted",
                    format!("이미 새 세션({})으로 재실행되었습니다", short_id(n)),
                )
            } else {
                (
                    "no_spec",
                    "Supervisor 재시작 전 세션 — 원래 실행 설정이 남아 있지 않아 재실행할 수 없습니다"
                        .to_string(),
                )
            };
            ids.insert(snap.id.clone());
            items.push(candidate(&snap, Some(block)));
        }
        items.sort_by(|a, b| b.created_at.cmp(&a.created_at));
        let total = self.inner.storage.count_sessions(project_id).unwrap_or(0);
        RestartPlan {
            project_id: project_id.map(str::to_string),
            omitted_history: total.saturating_sub(items.len() as u64),
            items,
        }
    }

    /// Start a batch (idempotent on `batch_id`: a resent request returns the
    /// existing batch and starts nothing). Returns at once; progress is pushed
    /// as `restart-batch-updated` and can be read with `restart_batch`.
    pub fn restart_sessions(
        &self,
        batch_id: &str,
        project_id: Option<&str>,
        targets: Vec<RestartTarget>,
        allow_running: bool,
        shell_ok: ShellCheck,
    ) -> Result<RestartBatch, SessionError> {
        let batch_id = batch_id.trim();
        if batch_id.is_empty() || batch_id.len() > 100 {
            return Err(SessionError::InvalidRequest("invalid batch id".into()));
        }
        if targets.is_empty() {
            return Err(SessionError::InvalidRequest(
                "재실행할 세션을 선택하세요".into(),
            ));
        }
        if targets.len() > 200 {
            return Err(SessionError::InvalidRequest("too many sessions".into()));
        }
        let mut batches = self.inner.restart.batches.lock().unwrap();
        if let Some(b) = batches.iter().find(|b| b.lock().unwrap().id == batch_id) {
            return Ok(b.lock().unwrap().clone());
        }
        let now = now_rfc3339();
        let mut seen = std::collections::HashSet::new();
        let mut items = Vec::new();
        let mut claims: HashMap<usize, Claim> = HashMap::new();
        for t in targets {
            if !seen.insert(t.id.clone()) {
                continue;
            }
            let entry = self.get(&t.id).ok();
            let (name, pid) = match &entry {
                Some(e) => {
                    let m = e.meta.lock().unwrap();
                    (m.name.clone(), m.project_id.clone())
                }
                None => (t.id.clone(), None),
            };
            let mut item = RestartItem {
                source_id: t.id.clone(),
                name,
                project_id: pid.clone(),
                was_live: t.live,
                status: "pending",
                reason: None,
                new_id: None,
                updated_at: now.clone(),
            };
            let excluded = |item: &mut RestartItem, why: String| {
                item.status = "excluded";
                item.reason = Some(why);
            };
            match &entry {
                None => excluded(
                    &mut item,
                    "현재 Supervisor에 없는 세션입니다 (삭제되었거나 이전 실행의 기록)".into(),
                ),
                Some(_) if project_id.is_some() && pid.as_deref() != project_id => excluded(
                    &mut item,
                    "다른 프로젝트의 세션 — 이 프로젝트 재실행 범위가 아닙니다".into(),
                ),
                Some(e) => {
                    let running = !e.ended.load(Ordering::Acquire);
                    if running && !(allow_running && t.live) {
                        excluded(
                            &mut item,
                            "실행 중인 세션 — 중지 후 재실행을 확인하지 않았습니다".into(),
                        );
                    } else if let Some((_, why)) = self.restart_block(e, Some(&shell_ok), false) {
                        excluded(&mut item, why);
                    } else {
                        match self.claim_restart(&t.id, batch_id) {
                            Ok(c) => {
                                claims.insert(items.len(), c);
                            }
                            Err(why) => excluded(&mut item, why),
                        }
                    }
                }
            }
            items.push(item);
        }
        let batch = Arc::new(Mutex::new(RestartBatch {
            id: batch_id.to_string(),
            project_id: project_id.map(str::to_string),
            created_at: now,
            allow_running,
            cancel_requested: false,
            done: claims.is_empty(),
            items,
        }));
        batches.push_back(batch.clone());
        while batches.len() > MAX_BATCHES {
            // Drop the oldest finished batch (never one still running).
            match batches.iter().position(|b| b.lock().unwrap().done) {
                Some(i) => {
                    batches.remove(i);
                }
                None => break,
            }
        }
        drop(batches);
        let snapshot = batch.lock().unwrap().clone();
        self.publish_batch(&snapshot);
        if claims.is_empty() {
            return Ok(snapshot);
        }
        let queue: Arc<Mutex<VecDeque<(usize, Claim)>>> = {
            let mut v: Vec<_> = claims.into_iter().collect();
            v.sort_by_key(|(i, _)| *i);
            Arc::new(Mutex::new(v.into_iter().collect()))
        };
        let workers = Arc::new(AtomicU64::new(RESTART_CONCURRENCY as u64));
        for n in 0..RESTART_CONCURRENCY {
            let (mgr, batch, queue, shell_ok, workers) = (
                self.clone(),
                batch.clone(),
                queue.clone(),
                shell_ok.clone(),
                workers.clone(),
            );
            thread::Builder::new()
                .name(format!("agentdock-restart-{n}"))
                .spawn(move || {
                    loop {
                        let next = queue.lock().unwrap().pop_front();
                        let Some((i, claim)) = next else { break };
                        mgr.run_item(&batch, i, &shell_ok);
                        drop(claim);
                    }
                    if workers.fetch_sub(1, Ordering::AcqRel) == 1 {
                        let snap = {
                            let mut b = batch.lock().unwrap();
                            b.done = true;
                            b.clone()
                        };
                        mgr.publish_batch(&snap);
                    }
                })
                .map_err(|e| SessionError::Io(e.to_string()))?;
        }
        Ok(snapshot)
    }

    fn set_item(
        &self,
        batch: &Arc<Mutex<RestartBatch>>,
        i: usize,
        status: &'static str,
        reason: Option<String>,
        new_id: Option<String>,
    ) {
        let snap = {
            let mut b = batch.lock().unwrap();
            let it = &mut b.items[i];
            it.status = status;
            it.reason = reason;
            if new_id.is_some() {
                it.new_id = new_id;
            }
            it.updated_at = now_rfc3339();
            b.clone()
        };
        self.publish_batch(&snap);
    }

    /// One item: re-check, stop (if confirmed running) and wait for the real
    /// end, then start the new session. The caller holds the claim.
    fn run_item(&self, batch: &Arc<Mutex<RestartBatch>>, i: usize, shell_ok: &ShellCheck) {
        let (id, was_live, cancelled) = {
            let b = batch.lock().unwrap();
            (
                b.items[i].source_id.clone(),
                b.items[i].was_live,
                b.cancel_requested,
            )
        };
        if cancelled {
            return self.set_item(
                batch,
                i,
                "cancelled",
                Some("일괄 진행을 취소해 처리하지 않았습니다".into()),
                None,
            );
        }
        let Ok(e) = self.get(&id) else {
            return self.set_item(
                batch,
                i,
                "failed",
                Some("세션이 삭제되었습니다".into()),
                None,
            );
        };
        // Checked again under our claim (state may have changed since the plan).
        if let Some((_, why)) = self.restart_block(&e, Some(shell_ok), true) {
            return self.set_item(batch, i, "failed", Some(why), None);
        }
        if !e.ended.load(Ordering::Acquire) {
            if !was_live {
                return self.set_item(
                    batch,
                    i,
                    "failed",
                    Some(
                        "확인할 때 종료된 세션이었지만 지금 실행 중입니다 — 재실행하지 않았습니다"
                            .into(),
                    ),
                    None,
                );
            }
            self.set_item(batch, i, "stopping", None, None);
            match self.stop(&id) {
                Ok(()) | Err(SessionError::NotRunning) => {}
                Err(err) => {
                    return self.set_item(
                        batch,
                        i,
                        "check",
                        Some(format!(
                            "중지 요청 실패 — 새 프로세스를 만들지 않았습니다: {err}"
                        )),
                        None,
                    )
                }
            }
            let t0 = Instant::now();
            while !(e.ended.load(Ordering::Acquire) && e.killer.lock().unwrap().is_none()) {
                if t0.elapsed() > STOP_TIMEOUT {
                    return self.set_item(
                        batch,
                        i,
                        "check",
                        Some(format!(
                            "{}초 안에 종료가 확인되지 않았습니다 — 중복을 막기 위해 새 프로세스를 만들지 않았습니다. 세션을 확인하세요",
                            STOP_TIMEOUT.as_secs()
                        )),
                        None,
                    );
                }
                thread::sleep(Duration::from_millis(50));
            }
        }
        if batch.lock().unwrap().cancel_requested {
            let why = if was_live {
                "일괄 진행을 취소했습니다 — 기존 세션은 이미 중지되었고 새로 실행하지 않았습니다"
            } else {
                "일괄 진행을 취소해 처리하지 않았습니다"
            };
            return self.set_item(batch, i, "cancelled", Some(why.into()), None);
        }
        self.set_item(batch, i, "starting", None, None);
        match self.start_restarted(&id, &e) {
            Ok(n) => self.set_item(batch, i, "started", None, Some(n.id)),
            Err(err) => self.set_item(batch, i, "failed", Some(err.to_string()), None),
        }
    }

    fn publish_batch(&self, b: &RestartBatch) {
        if let Ok(v) = serde_json::to_value(b) {
            self.inner.bus.publish(BusMessage::Restart(v));
        }
    }

    pub fn restart_batch(&self, id: &str) -> Option<RestartBatch> {
        self.inner
            .restart
            .batches
            .lock()
            .unwrap()
            .iter()
            .map(|b| b.lock().unwrap().clone())
            .find(|b| b.id == id)
    }

    /// Batches of this supervisor run, newest first.
    pub fn restart_batches(&self) -> Vec<RestartBatch> {
        let mut v: Vec<RestartBatch> = self
            .inner
            .restart
            .batches
            .lock()
            .unwrap()
            .iter()
            .map(|b| b.lock().unwrap().clone())
            .collect();
        v.reverse();
        v
    }

    /// Stop handing out items that have not started; items already stopping or
    /// starting finish (their result stays visible).
    pub fn cancel_restart_batch(&self, id: &str) -> Result<RestartBatch, SessionError> {
        let b = self
            .inner
            .restart
            .batches
            .lock()
            .unwrap()
            .iter()
            .find(|b| b.lock().unwrap().id == id)
            .cloned()
            .ok_or_else(|| SessionError::NotFound(id.into()))?;
        let snap = {
            let mut g = b.lock().unwrap();
            g.cancel_requested = true;
            g.clone()
        };
        self.publish_batch(&snap);
        Ok(snap)
    }
}

impl RestartBatch {
    /// No item is waiting or in progress.
    pub fn settled(&self) -> bool {
        !self.items.iter().any(|i| OPEN.contains(&i.status))
    }
}

fn candidate(s: &SessionSnapshot, block: Option<(&'static str, String)>) -> RestartCandidate {
    RestartCandidate {
        id: s.id.clone(),
        name: s.name.clone(),
        kind: s.kind.clone(),
        project_id: s.project_id.clone(),
        shell_label: s.shell_label.clone(),
        command: s.command.clone(),
        cwd: s.cwd.clone(),
        state: s.state,
        live: s.live,
        created_at: s.created_at.clone(),
        block_kind: block.as_ref().map(|b| b.0),
        blocked: block.map(|b| b.1),
        restarted_to: s.restarted_to.clone(),
    }
}

fn short_id(id: &str) -> &str {
    &id[..id.len().min(8)]
}
