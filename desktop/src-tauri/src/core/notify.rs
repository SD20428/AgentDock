//! NotificationManager (PRD FR-10).
//!
//! Turns state transitions and periodic checks into user notifications.
//! Every kind can be disabled; repeats are limited by a per (kind, session)
//! cooldown. Notifications are stored in SQLite so a GUI that connects later
//! still sees them; the GUI shows OS toasts when `toast` is set.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use super::event_bus::{BusMessage, EventBus};
use super::session::SessionSnapshot;
use super::state::{SessionState, Transition};
use crate::storage::StorageManager;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct NotificationSettings {
    pub completed: bool,
    pub failed: bool,
    pub waiting_approval: bool,
    pub waiting_input: bool,
    pub stalled: bool,
    pub resource: bool,
    pub disconnected: bool,
    pub workspace_conflict: bool,
    /// Show Windows/OS toasts in addition to the in-app list.
    pub os_toast: bool,
    /// An agent session RUNNING without any event for this long is reported.
    pub stall_after_secs: u64,
    /// Minimum interval between two notifications of the same kind for the same session.
    pub cooldown_secs: u64,
}

impl Default for NotificationSettings {
    fn default() -> Self {
        Self {
            completed: true,
            failed: true,
            waiting_approval: true,
            waiting_input: true,
            stalled: true,
            resource: true,
            disconnected: true,
            workspace_conflict: true,
            os_toast: true,
            stall_after_secs: 300,
            cooldown_secs: 30,
        }
    }
}

impl NotificationSettings {
    pub fn enabled(&self, kind: &str) -> bool {
        match kind {
            "completed" => self.completed,
            "failed" => self.failed,
            "waiting_approval" => self.waiting_approval,
            "waiting_input" => self.waiting_input,
            "stalled" => self.stalled,
            "resource" => self.resource,
            "disconnected" => self.disconnected,
            "workspace_conflict" => self.workspace_conflict,
            _ => true,
        }
    }

    pub fn validated(mut self) -> Self {
        self.stall_after_secs = self.stall_after_secs.clamp(30, 86_400);
        self.cooldown_secs = self.cooldown_secs.clamp(0, 3600);
        self
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Notification {
    pub id: String,
    pub kind: String,
    pub title: String,
    pub body: String,
    pub session_id: Option<String>,
    pub created_at: String,
    pub read: bool,
    /// The GUI should also show an OS toast.
    pub toast: bool,
}

pub struct NotificationManager {
    storage: Arc<StorageManager>,
    bus: EventBus,
    settings: RwLock<NotificationSettings>,
    last: Mutex<HashMap<(String, String), Instant>>,
    stalled: Mutex<HashSet<String>>,
    conflicts: Mutex<HashSet<String>>,
}

fn norm_path(p: &str) -> String {
    p.trim()
        .replace('\\', "/")
        .trim_end_matches('/')
        .to_lowercase()
}

impl NotificationManager {
    pub fn new(
        storage: Arc<StorageManager>,
        bus: EventBus,
        settings: NotificationSettings,
    ) -> Self {
        Self {
            storage,
            bus,
            settings: RwLock::new(settings),
            last: Mutex::new(HashMap::new()),
            stalled: Mutex::new(HashSet::new()),
            conflicts: Mutex::new(HashSet::new()),
        }
    }

    pub fn set_settings(&self, s: NotificationSettings) {
        *self.settings.write().unwrap() = s;
    }

    pub fn settings(&self) -> NotificationSettings {
        self.settings.read().unwrap().clone()
    }

    /// Create a notification if the kind is enabled and not in cooldown.
    pub fn emit(
        &self,
        kind: &str,
        title: String,
        body: String,
        session_id: Option<&str>,
    ) -> Option<Notification> {
        let st = self.settings();
        if !st.enabled(kind) {
            return None;
        }
        let key = (kind.to_string(), session_id.unwrap_or("").to_string());
        {
            let mut last = self.last.lock().unwrap();
            if let Some(t) = last.get(&key) {
                if t.elapsed() < Duration::from_secs(st.cooldown_secs) {
                    return None;
                }
            }
            last.insert(key, Instant::now());
        }
        let n = Notification {
            id: uuid::Uuid::new_v4().to_string(),
            kind: kind.to_string(),
            title,
            body,
            session_id: session_id.map(str::to_string),
            created_at: crate::core::event::now_rfc3339(),
            read: false,
            toast: st.os_toast,
        };
        if let Err(e) = self.storage.insert_notification(&n) {
            eprintln!("[agentdock] failed to store notification: {e}");
        }
        self.bus.publish(BusMessage::Notification(n.clone()));
        Some(n)
    }

    pub fn on_transition(&self, tr: &Transition, s: &SessionSnapshot) {
        let who = if s.agent.is_some() {
            format!("{} ({})", s.name, s.shell_label)
        } else {
            s.name.clone()
        };
        let sid = Some(s.id.as_str());
        match tr.to {
            SessionState::Completed => {
                self.emit(
                    "completed",
                    "작업 완료".into(),
                    format!("{who} — {}", tr.reason),
                    sid,
                );
            }
            SessionState::Failed => {
                self.emit(
                    "failed",
                    "작업 실패".into(),
                    format!("{who} — {}", tr.reason),
                    sid,
                );
            }
            SessionState::WaitingApproval => {
                self.emit(
                    "waiting_approval",
                    "사용자 승인 필요".into(),
                    format!(
                        "{who} — {}",
                        s.last_activity.clone().unwrap_or_else(|| tr.reason.clone())
                    ),
                    sid,
                );
            }
            // Only a running session that starts waiting is news; a freshly
            // started one waiting for its first prompt is not.
            SessionState::WaitingInput
                if matches!(tr.from, SessionState::Running | SessionState::Idle) =>
            {
                // "Stop" hook: the turn finished and the agent waits for the
                // next prompt — a completion, not a question asked mid-task.
                let title = if tr.reason.contains("응답 완료") {
                    "응답 완료 — 다음 입력 대기"
                } else {
                    "입력 대기"
                };
                self.emit(
                    "waiting_input",
                    title.into(),
                    format!("{who} — {}", tr.reason),
                    sid,
                );
            }
            SessionState::Disconnected => {
                self.emit(
                    "disconnected",
                    "모니터링 연결 끊김".into(),
                    format!("{who} — {}", tr.reason),
                    sid,
                );
            }
            _ => {}
        }
    }

    pub fn on_resource_warning(&self, warnings: &[String]) {
        if !warnings.is_empty() {
            self.emit(
                "resource",
                "자원 사용량 경고".into(),
                warnings.join(" / "),
                None,
            );
        }
    }

    /// Periodic checks: stalled agent sessions and shared working directories.
    pub fn on_tick(
        &self,
        sessions: &[SessionSnapshot],
        now: chrono::DateTime<chrono::FixedOffset>,
    ) {
        let st = self.settings();
        let mut stalled = self.stalled.lock().unwrap();
        for s in sessions.iter().filter(|s| s.live && s.agent.is_some()) {
            let last = s
                .last_event_at
                .iter()
                .chain(s.last_output_at.iter())
                .filter_map(|t| chrono::DateTime::parse_from_rfc3339(t).ok())
                .max();
            let silent = last.map(|t| (now - t).num_seconds()).unwrap_or(0);
            if s.state == SessionState::Running && silent >= st.stall_after_secs as i64 {
                if stalled.insert(s.id.clone()) {
                    drop(stalled);
                    self.emit(
                        "stalled",
                        "이벤트 수신 중단".into(),
                        format!("{} — {}초 동안 이벤트 없음 (실행 중 상태)", s.name, silent),
                        Some(&s.id),
                    );
                    stalled = self.stalled.lock().unwrap();
                }
            } else {
                stalled.remove(&s.id);
            }
        }
        drop(stalled);

        let mut by_dir: HashMap<String, Vec<&SessionSnapshot>> = HashMap::new();
        for s in sessions.iter().filter(|s| s.live) {
            if let Some(c) = s.cwd.as_deref().filter(|c| !c.trim().is_empty()) {
                by_dir.entry(norm_path(c)).or_default().push(s);
            }
        }
        let mut seen = self.conflicts.lock().unwrap();
        let mut current = HashSet::new();
        for (dir, list) in by_dir {
            if list.len() >= 2 && list.iter().any(|s| s.agent.is_some()) {
                let mut ids: Vec<&str> = list.iter().map(|s| s.id.as_str()).collect();
                ids.sort();
                let sig = format!("{dir}|{}", ids.join(","));
                current.insert(sig.clone());
                if seen.insert(sig) {
                    let names: Vec<String> = list.iter().map(|s| s.name.clone()).collect();
                    self.emit(
                        "workspace_conflict",
                        "동일 작업 폴더 경고".into(),
                        format!(
                            "{}개 세션이 같은 폴더에서 실행 중: {} ({})",
                            list.len(),
                            dir,
                            names.join(", ")
                        ),
                        list.iter()
                            .find(|s| s.agent.is_some())
                            .map(|s| s.id.as_str()),
                    );
                }
            }
        }
        seen.retain(|s| current.contains(s));
    }
}
