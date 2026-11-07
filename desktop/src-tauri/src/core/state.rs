//! State Engine: converts events into a per-session state.
//!
//! Rules (see docs/ARCHITECTURE.md):
//! * Explicit events produce `observed` states; rule based guesses (idle) are `inferred`.
//! * A live process alone does not mean "the user's goal is progressing"; RUNNING only
//!   means the process was confirmed running.
//! * WAITING_INPUT / WAITING_APPROVAL are only set from explicit events, never from silence.
//! * Terminal states (COMPLETED / FAILED / STOPPED) are sticky.
//! * Duplicate events (same event_id) are ignored; stale non-terminal events
//!   (older than the last applied event) do not override newer state.
//! * An ignored event has no side effects: progress and exit code are only taken
//!   from events that are actually applied. Exception: the first `process.exited`
//!   after a reported terminal state (e.g. `training.failed`, then the process
//!   really exits) records the exit code without changing the state; a later exit
//!   event never overwrites a recorded code.
//! * After a restart (`restart`, observed sessions resumed), events older than the
//!   new lifecycle's start belong to the previous lifecycle and are ignored entirely,
//!   terminal ones included.

use std::collections::{HashMap, HashSet, VecDeque};

use chrono::{DateTime, FixedOffset};
use serde::{Deserialize, Serialize};

use super::event::{types, AgentDockEvent, Confidence};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Hash)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum SessionState {
    Created,
    Starting,
    Running,
    Idle,
    WaitingInput,
    WaitingApproval,
    Completed,
    Failed,
    Stopped,
    Disconnected,
    Unknown,
}

impl SessionState {
    pub fn is_terminal(&self) -> bool {
        matches!(self, Self::Completed | Self::Failed | Self::Stopped)
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Created => "CREATED",
            Self::Starting => "STARTING",
            Self::Running => "RUNNING",
            Self::Idle => "IDLE",
            Self::WaitingInput => "WAITING_INPUT",
            Self::WaitingApproval => "WAITING_APPROVAL",
            Self::Completed => "COMPLETED",
            Self::Failed => "FAILED",
            Self::Stopped => "STOPPED",
            Self::Disconnected => "DISCONNECTED",
            Self::Unknown => "UNKNOWN",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "CREATED" => Self::Created,
            "STARTING" => Self::Starting,
            "RUNNING" => Self::Running,
            "IDLE" => Self::Idle,
            "WAITING_INPUT" => Self::WaitingInput,
            "WAITING_APPROVAL" => Self::WaitingApproval,
            "COMPLETED" => Self::Completed,
            "FAILED" => Self::Failed,
            "STOPPED" => Self::Stopped,
            "DISCONNECTED" => Self::Disconnected,
            "UNKNOWN" => Self::Unknown,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Transition {
    pub session_id: String,
    pub from: SessionState,
    pub to: SessionState,
    pub confidence: Confidence,
    pub reason: String,
    pub event_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ApplyOutcome {
    Duplicate,
    /// Event stored but not allowed to change state (stale, terminal already reached...).
    Ignored(String),
    NoChange,
    Changed(Transition),
}

/// How an event relates to what the engine has already applied (see `freshness`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Freshness {
    /// Not older than the last applied event.
    Current,
    /// Older than the last applied event of the current lifecycle.
    Stale,
    /// Older than the start of the current lifecycle (before a restart).
    PreviousLifecycle,
}

#[derive(Debug, Clone)]
pub struct TrackedState {
    pub state: SessionState,
    pub confidence: Confidence,
    pub reason: String,
    pub exit_code: Option<i64>,
    /// Real progress in [0,1] from explicit events only. `None` = unknown.
    pub progress: Option<f64>,
    pub stop_requested: bool,
    last_event_time: Option<DateTime<FixedOffset>>,
    /// Start of the current lifecycle when it was (re)started by `restart`.
    lifecycle_start: Option<DateTime<FixedOffset>>,
    seen: HashSet<String>,
    seen_order: VecDeque<String>,
}

/// Everything the engine needs to continue a session loaded from storage
/// (supervisor restart) exactly where it stopped: state, last explicit progress,
/// the time of the last applied event (stale detection) and the lifecycle floor.
#[derive(Debug, Clone)]
pub struct RestoredState {
    pub state: SessionState,
    pub confidence: Confidence,
    pub reason: String,
    pub exit_code: Option<i64>,
    pub progress: Option<f64>,
    pub last_event_time: Option<DateTime<FixedOffset>>,
    pub lifecycle_start: Option<DateTime<FixedOffset>>,
}

impl TrackedState {
    /// Time of the last event the engine applied (not older than any applied before).
    pub fn last_event_time(&self) -> Option<DateTime<FixedOffset>> {
        self.last_event_time
    }

    fn new() -> Self {
        Self {
            state: SessionState::Created,
            confidence: Confidence::Observed,
            reason: "session created".into(),
            exit_code: None,
            progress: None,
            stop_requested: false,
            last_event_time: None,
            lifecycle_start: None,
            seen: HashSet::new(),
            seen_order: VecDeque::new(),
        }
    }

    fn remember(&mut self, id: &str) -> bool {
        const CAP: usize = 4096;
        if self.seen.contains(id) {
            return false;
        }
        self.seen.insert(id.to_string());
        self.seen_order.push_back(id.to_string());
        if self.seen_order.len() > CAP {
            if let Some(old) = self.seen_order.pop_front() {
                self.seen.remove(&old);
            }
        }
        true
    }
}

#[derive(Default)]
pub struct StateEngine {
    sessions: HashMap<String, TrackedState>,
}

impl StateEngine {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn register(&mut self, session_id: &str) {
        self.sessions
            .entry(session_id.to_string())
            .or_insert_with(TrackedState::new);
    }

    /// Restore a session loaded from storage. Progress, the last applied event
    /// time and the lifecycle floor are kept, so informational, stale or
    /// previous-lifecycle events after a restart behave as before it.
    pub fn restore(&mut self, session_id: &str, r: RestoredState) {
        let mut t = TrackedState::new();
        t.state = r.state;
        t.confidence = r.confidence;
        t.reason = r.reason;
        t.exit_code = r.exit_code;
        t.progress = r.progress.filter(|p| (0.0..=1.0).contains(p));
        t.lifecycle_start = r.lifecycle_start;
        t.last_event_time = match (r.last_event_time, r.lifecycle_start) {
            (Some(a), Some(b)) => Some(a.max(b)),
            (a, b) => a.or(b),
        };
        self.sessions.insert(session_id.to_string(), t);
    }

    /// Begin a new lifecycle (observed session resumed after it ended): state back to
    /// CREATED, progress/exit code cleared, and events older than `at` ignored from now
    /// on. Already seen event ids stay remembered.
    pub fn restart(&mut self, session_id: &str, at: Option<DateTime<FixedOffset>>, reason: &str) {
        let t = self
            .sessions
            .entry(session_id.to_string())
            .or_insert_with(TrackedState::new);
        t.state = SessionState::Created;
        t.confidence = Confidence::Observed;
        t.reason = reason.to_string();
        t.exit_code = None;
        t.progress = None;
        t.stop_requested = false;
        t.lifecycle_start = at;
        t.last_event_time = at;
    }

    /// Set the lifecycle floor of a session restored from storage (supervisor restart)
    /// without touching its state.
    pub fn set_lifecycle_start(&mut self, session_id: &str, at: Option<DateTime<FixedOffset>>) {
        if let Some(t) = self.sessions.get_mut(session_id) {
            t.lifecycle_start = at;
            if t.last_event_time.is_none() {
                t.last_event_time = at;
            }
        }
    }

    /// Classify `ev` against the current state without applying it.
    pub fn freshness(&self, ev: &AgentDockEvent) -> Freshness {
        let (Some(t), Some(time)) = (self.sessions.get(&ev.session_id), ev.parsed_time()) else {
            return Freshness::Current;
        };
        if t.lifecycle_start.is_some_and(|start| time < start) {
            Freshness::PreviousLifecycle
        } else if t.last_event_time.is_some_and(|last| time < last) {
            Freshness::Stale
        } else {
            Freshness::Current
        }
    }

    pub fn get(&self, session_id: &str) -> Option<&TrackedState> {
        self.sessions.get(session_id)
    }

    pub fn mark_stop_requested(&mut self, session_id: &str) {
        if let Some(t) = self.sessions.get_mut(session_id) {
            t.stop_requested = true;
        }
    }

    fn set(
        t: &mut TrackedState,
        session_id: &str,
        to: SessionState,
        confidence: Confidence,
        reason: String,
        event_id: Option<String>,
    ) -> ApplyOutcome {
        if t.state == to && t.confidence == confidence {
            t.reason = reason;
            return ApplyOutcome::NoChange;
        }
        let from = t.state;
        t.state = to;
        t.confidence = confidence;
        t.reason = reason.clone();
        ApplyOutcome::Changed(Transition {
            session_id: session_id.to_string(),
            from,
            to,
            confidence,
            reason,
            event_id,
        })
    }

    /// Apply an event. Unknown sessions are auto-registered (observed sessions).
    pub fn apply(&mut self, ev: &AgentDockEvent) -> ApplyOutcome {
        let t = self
            .sessions
            .entry(ev.session_id.clone())
            .or_insert_with(TrackedState::new);
        if !t.remember(&ev.event_id) {
            return ApplyOutcome::Duplicate;
        }

        let time = ev.parsed_time();
        if let (Some(now), Some(start)) = (time, t.lifecycle_start) {
            if now < start {
                return ApplyOutcome::Ignored(format!(
                    "{} predates the current lifecycle; ignored",
                    ev.event_type
                ));
            }
        }
        let stale = match (time, t.last_event_time) {
            (Some(now), Some(last)) => now < last,
            _ => false,
        };

        let conf = ev.confidence;
        let eid = Some(ev.event_id.clone());
        let target: Option<(SessionState, Confidence, String)> = match ev.event_type.as_str() {
            types::SESSION_STARTED => Some((
                SessionState::Starting,
                conf,
                "session start requested".into(),
            )),
            types::PROCESS_STARTED => {
                let pid = ev
                    .payload_i64("pid")
                    .map(|p| format!(" (pid {p})"))
                    .unwrap_or_default();
                Some((SessionState::Running, conf, format!("process running{pid}")))
            }
            types::PROCESS_EXITED => {
                let code = ev.payload_i64("exit_code");
                if t.stop_requested {
                    Some((SessionState::Stopped, conf, "stopped by user".into()))
                } else {
                    match code {
                        Some(0) => {
                            Some((SessionState::Completed, conf, "exited with code 0".into()))
                        }
                        Some(c) => {
                            Some((SessionState::Failed, conf, format!("exited with code {c}")))
                        }
                        None => Some((
                            SessionState::Unknown,
                            Confidence::Unknown,
                            "process exited, exit code unavailable".into(),
                        )),
                    }
                }
            }
            types::SESSION_STOPPED => Some((
                SessionState::Stopped,
                conf,
                ev.payload_str("reason").unwrap_or("stopped").to_string(),
            )),
            types::SESSION_COMPLETED => Some((
                SessionState::Completed,
                conf,
                format!(
                    "session ended ({})",
                    ev.payload_str("reason").unwrap_or("completed")
                ),
            )),
            types::TRAINING_FAILED => Some((
                SessionState::Failed,
                conf,
                format!(
                    "training failed: {}",
                    ev.payload_str("error")
                        .unwrap_or("reported by training log")
                ),
            )),
            types::SESSION_FAILED => Some((
                SessionState::Failed,
                conf,
                ev.payload_str("error")
                    .unwrap_or("session failed")
                    .to_string(),
            )),
            // The reported reason / message (e.g. the permission question) is
            // the evidence shown to the user; the fixed text is the fallback.
            types::SESSION_WAITING_INPUT => Some((
                SessionState::WaitingInput,
                conf,
                ev.payload_str("reason")
                    .or_else(|| ev.payload_str("message"))
                    .filter(|m| !m.trim().is_empty())
                    .unwrap_or("waiting for user input")
                    .into(),
            )),
            types::SESSION_WAITING_APPROVAL => Some((
                SessionState::WaitingApproval,
                conf,
                ev.payload_str("message")
                    .or_else(|| ev.payload_str("reason"))
                    .filter(|m| !m.trim().is_empty())
                    .unwrap_or("waiting for user approval")
                    .into(),
            )),
            types::MONITOR_DISCONNECTED => Some((
                SessionState::Disconnected,
                conf,
                "monitoring connection lost".into(),
            )),
            types::MONITOR_RECONNECTED => Some((
                SessionState::Unknown,
                Confidence::Inferred,
                "monitor reconnected; awaiting new evidence".into(),
            )),
            types::AGENT_STARTED
            | types::AGENT_TOOL_STARTED
            | types::AGENT_TOOL_COMPLETED
            | types::TASK_STARTED
            | types::TASK_PROGRESS
            | types::TRAINING_STARTED
            | types::TRAINING_PROGRESS => Some((
                SessionState::Running,
                conf,
                format!("activity: {}", ev.event_type),
            )),
            _ => None,
        };

        let Some((to, confidence, reason)) = target else {
            if !stale {
                t.last_event_time = time.or(t.last_event_time);
            }
            return ApplyOutcome::NoChange;
        };

        let exit_code = (ev.event_type == types::PROCESS_EXITED)
            .then(|| ev.payload_i64("exit_code"))
            .flatten();
        if t.state.is_terminal() {
            // The process may exit after the session was already reported as ended
            // (training.failed / session.failed first): keep that real exit code once.
            if ev.event_type == types::PROCESS_EXITED && t.exit_code.is_none() {
                t.exit_code = exit_code;
            }
            return ApplyOutcome::Ignored(format!(
                "session already {}; {} ignored",
                t.state.as_str(),
                ev.event_type
            ));
        }
        if stale && !to.is_terminal() {
            return ApplyOutcome::Ignored(format!("stale event {} ignored", ev.event_type));
        }
        if !stale {
            t.last_event_time = time.or(t.last_event_time);
        }
        if ev.event_type == types::PROCESS_EXITED {
            t.exit_code = exit_code;
        }
        // Progress is only ever taken from explicit payloads of applied events.
        if matches!(
            ev.event_type.as_str(),
            types::TASK_PROGRESS | types::TRAINING_PROGRESS
        ) {
            if let Some(p) = ev.payload.get("progress") {
                t.progress = p.as_f64().filter(|f| (0.0..=1.0).contains(f));
            }
        }
        Self::set(t, &ev.session_id, to, confidence, reason, eid)
    }

    /// Rule-based activity inference driven by output timing (never sets WAITING_*).
    pub fn infer_activity(
        &mut self,
        session_id: &str,
        active: bool,
        reason: &str,
    ) -> Option<Transition> {
        let t = self.sessions.get_mut(session_id)?;
        let to = match (t.state, active) {
            (SessionState::Running, false) => SessionState::Idle,
            (SessionState::Idle, true) => SessionState::Running,
            _ => return None,
        };
        let conf = if active {
            Confidence::Observed
        } else {
            Confidence::Inferred
        };
        match Self::set(t, session_id, to, conf, reason.to_string(), None) {
            ApplyOutcome::Changed(tr) => Some(tr),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::event::sources;
    use serde_json::json;

    fn ev(sid: &str, ty: &str, payload: serde_json::Value) -> AgentDockEvent {
        AgentDockEvent::new(
            "h",
            None,
            sid,
            sources::CORE,
            ty,
            Confidence::Observed,
            payload,
        )
    }

    #[test]
    fn lifecycle_success() {
        let mut e = StateEngine::new();
        e.register("s");
        assert_eq!(e.get("s").unwrap().state, SessionState::Created);
        e.apply(&ev("s", types::SESSION_STARTED, json!({})));
        assert_eq!(e.get("s").unwrap().state, SessionState::Starting);
        e.apply(&ev("s", types::PROCESS_STARTED, json!({"pid": 1})));
        assert_eq!(e.get("s").unwrap().state, SessionState::Running);
        e.apply(&ev("s", types::PROCESS_EXITED, json!({"exit_code": 0})));
        assert_eq!(e.get("s").unwrap().state, SessionState::Completed);
    }

    #[test]
    fn failure_and_stop() {
        let mut e = StateEngine::new();
        e.apply(&ev("a", types::PROCESS_STARTED, json!({})));
        e.apply(&ev("a", types::PROCESS_EXITED, json!({"exit_code": 3})));
        let t = e.get("a").unwrap();
        assert_eq!(t.state, SessionState::Failed);
        assert_eq!(t.exit_code, Some(3));

        e.apply(&ev("b", types::PROCESS_STARTED, json!({})));
        e.mark_stop_requested("b");
        e.apply(&ev("b", types::PROCESS_EXITED, json!({"exit_code": 1})));
        assert_eq!(e.get("b").unwrap().state, SessionState::Stopped);
    }

    #[test]
    fn duplicates_and_terminal_sticky() {
        let mut e = StateEngine::new();
        let started = ev("s", types::PROCESS_STARTED, json!({}));
        assert!(matches!(e.apply(&started), ApplyOutcome::Changed(_)));
        assert_eq!(e.apply(&started), ApplyOutcome::Duplicate);
        e.apply(&ev("s", types::PROCESS_EXITED, json!({"exit_code": 0})));
        // A late activity event must not revive a finished session.
        let late = ev("s", types::TASK_PROGRESS, json!({"progress": 0.5}));
        assert!(matches!(e.apply(&late), ApplyOutcome::Ignored(_)));
        assert_eq!(e.get("s").unwrap().state, SessionState::Completed);
    }

    #[test]
    fn out_of_order_non_terminal_ignored() {
        let mut e = StateEngine::new();
        let mut older = ev("s", types::SESSION_STARTED, json!({}));
        older.timestamp = "2026-01-01T00:00:00+00:00".into();
        let mut newer = ev("s", types::PROCESS_STARTED, json!({}));
        newer.timestamp = "2026-01-01T00:00:05+00:00".into();
        e.apply(&newer);
        assert!(matches!(e.apply(&older), ApplyOutcome::Ignored(_)));
        assert_eq!(e.get("s").unwrap().state, SessionState::Running);
        // A terminal event older than the last one still applies (exit is a fact).
        let mut exit = ev("s", types::PROCESS_EXITED, json!({"exit_code": 2}));
        exit.timestamp = "2026-01-01T00:00:03+00:00".into();
        e.apply(&exit);
        assert_eq!(e.get("s").unwrap().state, SessionState::Failed);
    }

    #[test]
    fn idle_is_inferred_and_never_waiting() {
        let mut e = StateEngine::new();
        e.apply(&ev("s", types::PROCESS_STARTED, json!({})));
        let tr = e.infer_activity("s", false, "no output for 5s").unwrap();
        assert_eq!(tr.to, SessionState::Idle);
        assert_eq!(tr.confidence, Confidence::Inferred);
        assert!(e.infer_activity("s", false, "x").is_none());
        let tr = e.infer_activity("s", true, "output").unwrap();
        assert_eq!(tr.to, SessionState::Running);
    }

    #[test]
    fn progress_only_from_explicit_payload() {
        let mut e = StateEngine::new();
        e.apply(&ev("t", types::TRAINING_STARTED, json!({})));
        assert_eq!(e.get("t").unwrap().progress, None);
        e.apply(&ev("t", types::TRAINING_PROGRESS, json!({"progress": 0.7})));
        assert_eq!(e.get("t").unwrap().progress, Some(0.7));
        e.apply(&ev(
            "t",
            types::TRAINING_PROGRESS,
            json!({"progress": null}),
        ));
        assert_eq!(e.get("t").unwrap().progress, None);
    }

    fn at(mut e: AgentDockEvent, ts: &str) -> AgentDockEvent {
        e.timestamp = ts.into();
        e
    }

    #[test]
    fn ignored_events_do_not_touch_progress() {
        let mut e = StateEngine::new();
        e.apply(&at(
            ev("t", types::TRAINING_PROGRESS, json!({"progress": 0.8})),
            "2026-01-01T00:00:10+00:00",
        ));
        assert_eq!(e.get("t").unwrap().progress, Some(0.8));
        // An older 20 % event arriving late is stale: neither state nor progress change.
        let old = at(
            ev("t", types::TRAINING_PROGRESS, json!({"progress": 0.2})),
            "2026-01-01T00:00:02+00:00",
        );
        assert_eq!(e.freshness(&old), Freshness::Stale);
        assert!(matches!(e.apply(&old), ApplyOutcome::Ignored(_)));
        assert_eq!(e.get("t").unwrap().progress, Some(0.8));
        // Duplicate of the applied event: no change either.
        let dup = at(
            ev("t", types::TRAINING_PROGRESS, json!({"progress": 0.9})),
            "2026-01-01T00:00:11+00:00",
        );
        e.apply(&dup);
        assert_eq!(e.apply(&dup), ApplyOutcome::Duplicate);
        assert_eq!(e.get("t").unwrap().progress, Some(0.9));
        // After the session ended, late progress is ignored and keeps the last value.
        e.apply(&at(
            ev("t", types::PROCESS_EXITED, json!({"exit_code": 0})),
            "2026-01-01T00:00:12+00:00",
        ));
        let late = at(
            ev("t", types::TRAINING_PROGRESS, json!({"progress": 0.3})),
            "2026-01-01T00:00:13+00:00",
        );
        assert!(matches!(e.apply(&late), ApplyOutcome::Ignored(_)));
        let t = e.get("t").unwrap();
        assert_eq!((t.state, t.progress), (SessionState::Completed, Some(0.9)));
    }

    #[test]
    fn exit_code_not_overwritten_by_ignored_exit() {
        let mut e = StateEngine::new();
        e.apply(&ev("s", types::PROCESS_STARTED, json!({})));
        e.apply(&ev("s", types::PROCESS_EXITED, json!({"exit_code": 0})));
        // A late/second exit report must not change the recorded code or the state.
        let late = ev("s", types::PROCESS_EXITED, json!({"exit_code": 9}));
        assert!(matches!(e.apply(&late), ApplyOutcome::Ignored(_)));
        let t = e.get("s").unwrap();
        assert_eq!((t.state, t.exit_code), (SessionState::Completed, Some(0)));
    }

    #[test]
    fn exit_code_collected_after_training_failed() {
        // Normal flow: the training log reports failure first, then the process exits.
        let mut e = StateEngine::new();
        e.apply(&ev("t", types::TRAINING_STARTED, json!({})));
        e.apply(&ev(
            "t",
            types::TRAINING_FAILED,
            json!({"error": "nan loss"}),
        ));
        assert_eq!(e.get("t").unwrap().exit_code, None);
        let exit = ev("t", types::PROCESS_EXITED, json!({"exit_code": 1}));
        assert!(matches!(e.apply(&exit), ApplyOutcome::Ignored(_)));
        let t = e.get("t").unwrap();
        assert_eq!(t.state, SessionState::Failed, "state stays FAILED");
        assert!(t.reason.contains("nan loss"));
        assert_eq!(t.exit_code, Some(1), "real exit code is kept");
        // ...but only once.
        e.apply(&ev("t", types::PROCESS_EXITED, json!({"exit_code": 0})));
        assert_eq!(e.get("t").unwrap().exit_code, Some(1));
    }

    #[test]
    fn restart_ignores_previous_lifecycle_events() {
        let mut e = StateEngine::new();
        e.apply(&at(
            ev("s", types::SESSION_COMPLETED, json!({})),
            "2026-01-01T00:00:10+00:00",
        ));
        e.restart(
            "s",
            parse_ts("2026-01-01T00:00:20+00:00"),
            "session restarted",
        );
        assert_eq!(e.get("s").unwrap().state, SessionState::Created);
        e.apply(&at(
            ev("s", types::SESSION_STARTED, json!({})),
            "2026-01-01T00:00:20+00:00",
        ));
        e.apply(&at(
            ev("s", types::TASK_STARTED, json!({})),
            "2026-01-01T00:00:21+00:00",
        ));
        // A terminal event of the old lifecycle arriving late does not end the new one.
        let old_exit = at(
            ev("s", types::PROCESS_EXITED, json!({"exit_code": 4})),
            "2026-01-01T00:00:09+00:00",
        );
        assert_eq!(e.freshness(&old_exit), Freshness::PreviousLifecycle);
        assert!(matches!(e.apply(&old_exit), ApplyOutcome::Ignored(_)));
        let t = e.get("s").unwrap();
        assert_eq!((t.state, t.exit_code), (SessionState::Running, None));
    }

    #[test]
    fn restore_keeps_progress_and_stale_floor() {
        let mut e = StateEngine::new();
        e.restore(
            "s",
            RestoredState {
                state: SessionState::Completed,
                confidence: Confidence::Observed,
                reason: "session ended".into(),
                exit_code: Some(0),
                progress: Some(0.8),
                last_event_time: parse_ts("2026-01-01T00:00:10+00:00"),
                lifecycle_start: None,
            },
        );
        let t = e.get("s").unwrap();
        assert_eq!((t.state, t.progress), (SessionState::Completed, Some(0.8)));
        // Informational event: no state change, progress kept.
        e.apply(&at(
            ev("s", "agent.message", json!({})),
            "2026-01-01T00:00:11+00:00",
        ));
        assert_eq!(e.get("s").unwrap().progress, Some(0.8));
        // Older than the restored last applied event: stale.
        let old = at(
            ev("s", types::TASK_STARTED, json!({})),
            "2026-01-01T00:00:05+00:00",
        );
        assert_eq!(e.freshness(&old), Freshness::Stale);

        // Running session: a stale progress event stays ignored after restore.
        e.restore(
            "r",
            RestoredState {
                state: SessionState::Running,
                confidence: Confidence::Observed,
                reason: "activity".into(),
                exit_code: None,
                progress: Some(0.5),
                last_event_time: parse_ts("2026-01-01T00:00:10+00:00"),
                lifecycle_start: None,
            },
        );
        let late = at(
            ev("r", types::TRAINING_PROGRESS, json!({"progress": 0.1})),
            "2026-01-01T00:00:02+00:00",
        );
        assert!(matches!(e.apply(&late), ApplyOutcome::Ignored(_)));
        assert_eq!(e.get("r").unwrap().progress, Some(0.5));
    }

    fn parse_ts(s: &str) -> Option<DateTime<FixedOffset>> {
        DateTime::parse_from_rfc3339(s).ok()
    }

    #[test]
    fn unknown_event_type_keeps_state() {
        let mut e = StateEngine::new();
        e.apply(&ev("s", types::PROCESS_STARTED, json!({})));
        assert_eq!(
            e.apply(&ev("s", "vendor.custom.thing", json!({}))),
            ApplyOutcome::NoChange
        );
        assert_eq!(e.get("s").unwrap().state, SessionState::Running);
    }
}
