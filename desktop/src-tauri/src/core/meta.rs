//! Session metadata derived from events: agent identity, sub-agent tree,
//! tool activity, plan counters and training metrics. Pure functions so the
//! rules can be unit tested without processes.

use chrono::{DateTime, FixedOffset};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::event::{types, AgentDockEvent};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SubagentInfo {
    pub agent_id: String,
    pub agent_type: Option<String>,
    pub started_at: String,
    pub ended_at: Option<String>,
    /// RUNNING | COMPLETED | UNKNOWN (parent ended without a stop event)
    pub state: String,
    pub last_activity: Option<String>,
    pub tool_calls: u64,
    /// Task handed to the sub-agent — only when the start event carried it.
    #[serde(default)]
    pub task: Option<String>,
    /// Completion summary — only when the stop event carried it. Never
    /// derived from the parent's end.
    #[serde(default)]
    pub result_summary: Option<String>,
}

/// A sub-agent stop received before its start (out-of-order delivery). Kept so
/// the late start is recorded as already finished instead of RUNNING forever.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct OrphanStop {
    pub agent_id: String,
    pub at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result_summary: Option<String>,
}

/// Bound for remembered stops without a start.
pub const MAX_ORPHAN_STOPS: usize = 64;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct TrainingInfo {
    /// started | progress | completed | failed | ended_unconfirmed
    pub status: String,
    pub epoch: Option<f64>,
    pub total_epochs: Option<f64>,
    pub step: Option<f64>,
    pub total_steps: Option<f64>,
    pub loss: Option<f64>,
    pub val_loss: Option<f64>,
    pub accuracy: Option<f64>,
    pub val_accuracy: Option<f64>,
    pub started_at: Option<String>,
    pub updated_at: Option<String>,
    /// Estimate only; present when enough progress points exist.
    pub eta_secs: Option<f64>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PlanInfo {
    pub done: u64,
    pub total: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct MetricPoint {
    pub t: String,
    pub elapsed_secs: f64,
    pub epoch: Option<f64>,
    pub step: Option<f64>,
    pub progress: Option<f64>,
    pub loss: Option<f64>,
    pub val_loss: Option<f64>,
    pub accuracy: Option<f64>,
    pub val_accuracy: Option<f64>,
}

/// Fields of `SessionSnapshot` that this module maintains.
pub struct MetaTarget<'a> {
    pub agent: &'a mut Option<String>,
    pub cwd: &'a mut Option<String>,
    pub last_activity: &'a mut Option<String>,
    pub last_event_at: &'a mut Option<String>,
    pub subagents: &'a mut Vec<SubagentInfo>,
    pub training: &'a mut Option<TrainingInfo>,
    pub plan: &'a mut Option<PlanInfo>,
    pub tool_calls: &'a mut u64,
    pub orphan_stops: &'a mut Vec<OrphanStop>,
}

pub const MAX_METRIC_POINTS: usize = 5000;

fn num(p: &Value, k: &str) -> Option<f64> {
    p.get(k).and_then(Value::as_f64).filter(|f| f.is_finite())
}

fn secs_between(a: &str, b: &str) -> Option<f64> {
    let a: DateTime<FixedOffset> = DateTime::parse_from_rfc3339(a).ok()?;
    let b: DateTime<FixedOffset> = DateTime::parse_from_rfc3339(b).ok()?;
    Some((b - a).num_milliseconds() as f64 / 1000.0)
}

pub fn is_terminal_event(ty: &str) -> bool {
    matches!(
        ty,
        types::PROCESS_EXITED
            | types::SESSION_COMPLETED
            | types::SESSION_STOPPED
            | types::SESSION_FAILED
    )
}

/// Apply `ev` to the session metadata.
///
/// Events of a *previous lifecycle* must not be passed here at all (the caller
/// keeps them as stored history only).
///
/// `latest` is false for events of the current lifecycle that the state engine
/// did not accept as current (stale, or ignored after the session ended). Those
/// never overwrite "latest value" fields — last activity / event time, plan,
/// training status and metrics, the metric history — but still record
/// order-independent facts: sub-agent start/stop and tool call counts.
///
/// `session_ended` = the session is in a terminal state after this event. A
/// sub-agent whose start only arrives then is recorded as UNKNOWN (the parent
/// ended without a stop for it), never as RUNNING.
pub fn apply(
    m: MetaTarget<'_>,
    ev: &AgentDockEvent,
    history: &mut Vec<MetricPoint>,
    latest: bool,
    session_ended: bool,
) {
    let p = &ev.payload;
    if latest {
        *m.last_event_at = Some(ev.timestamp.clone());
    }
    if let Some(a) = p.get("agent").and_then(Value::as_str) {
        if m.agent.is_none() {
            *m.agent = Some(a.to_string());
        }
    }
    if m.cwd.is_none() {
        if let Some(c) = p.get("cwd").and_then(Value::as_str) {
            *m.cwd = Some(c.to_string());
        }
    }
    let summary = p.get("summary").and_then(Value::as_str).map(str::to_string);
    let sub_id = p
        .get("agent_id")
        .and_then(Value::as_str)
        .map(str::to_string);

    match ev.event_type.as_str() {
        types::AGENT_SUBAGENT_STARTED => {
            if let Some(id) = sub_id {
                let ty = p
                    .get("agent_type")
                    .and_then(Value::as_str)
                    .map(str::to_string);
                let task = p.get("task").and_then(Value::as_str).map(str::to_string);
                if let Some(s) = m.subagents.iter_mut().find(|s| s.agent_id == id) {
                    s.agent_type = s.agent_type.take().or(ty.clone());
                    s.task = s.task.take().or(task);
                } else {
                    // Stop already received (stop-before-start): finished, not running.
                    let stop = m
                        .orphan_stops
                        .iter()
                        .position(|o| o.agent_id == id)
                        .map(|i| m.orphan_stops.remove(i));
                    let stop_summary = stop.as_ref().and_then(|o| o.result_summary.clone());
                    let (state, ended_at) = match stop {
                        Some(o) => ("COMPLETED", Some(o.at)),
                        None if session_ended => ("UNKNOWN", None),
                        None => ("RUNNING", None),
                    };
                    m.subagents.push(SubagentInfo {
                        agent_id: id.clone(),
                        agent_type: ty.clone(),
                        started_at: ev.timestamp.clone(),
                        ended_at,
                        state: state.into(),
                        last_activity: None,
                        tool_calls: 0,
                        task,
                        result_summary: stop_summary,
                    });
                }
                if latest {
                    *m.last_activity = Some(format!("서브에이전트 시작: {}", ty.unwrap_or(id)));
                }
            }
        }
        types::AGENT_SUBAGENT_STOPPED => {
            if let Some(id) = sub_id {
                let result = p
                    .get("result_summary")
                    .and_then(Value::as_str)
                    .map(str::to_string);
                if let Some(s) = m.subagents.iter_mut().find(|s| s.agent_id == id) {
                    s.ended_at = Some(ev.timestamp.clone());
                    s.state = "COMPLETED".into();
                    if result.is_some() {
                        s.result_summary = result;
                    }
                } else if !m.orphan_stops.iter().any(|o| o.agent_id == id) {
                    // A stop without a recorded start is not turned into a sub-agent,
                    // only remembered (bounded) in case its start arrives late.
                    m.orphan_stops.push(OrphanStop {
                        agent_id: id,
                        at: ev.timestamp.clone(),
                        result_summary: result,
                    });
                    if m.orphan_stops.len() > MAX_ORPHAN_STOPS {
                        m.orphan_stops.remove(0);
                    }
                }
            }
        }
        types::AGENT_TOOL_STARTED | types::AGENT_TOOL_COMPLETED => {
            let done = ev.event_type == types::AGENT_TOOL_COMPLETED;
            let target = sub_id.as_ref().and_then(|id| {
                m.subagents
                    .iter_mut()
                    .find(|s| &s.agent_id == id && s.state == "RUNNING")
            });
            match target {
                Some(s) => {
                    if latest {
                        s.last_activity = summary.clone();
                    }
                    if done {
                        s.tool_calls += 1;
                    }
                }
                None => {
                    if done {
                        *m.tool_calls += 1;
                    }
                }
            }
            if let Some(sm) = summary.filter(|_| latest) {
                let failed = p.get("success").and_then(Value::as_bool) == Some(false);
                *m.last_activity = Some(if failed { format!("✗ {sm}") } else { sm });
            }
        }
        "agent.plan" if !latest => {}
        "agent.plan" => {
            if let (Some(d), Some(t)) = (
                p.get("todo_done").and_then(Value::as_u64),
                p.get("todo_total").and_then(Value::as_u64),
            ) {
                *m.plan = Some(PlanInfo { done: d, total: t });
            }
        }
        types::TRAINING_STARTED
        | types::TRAINING_PROGRESS
        | types::TRAINING_COMPLETED
        | types::TRAINING_FAILED
            if !latest => {}
        types::TRAINING_STARTED
        | types::TRAINING_PROGRESS
        | types::TRAINING_COMPLETED
        | types::TRAINING_FAILED => {
            let t = m.training.get_or_insert_with(TrainingInfo::default);
            if t.started_at.is_none()
                || ev.event_type == types::TRAINING_STARTED && history.is_empty()
            {
                t.started_at = Some(ev.timestamp.clone());
            }
            t.status = ev.event_type.trim_start_matches("training.").to_string();
            for (field, key) in [
                (&mut t.epoch, "epoch"),
                (&mut t.total_epochs, "total_epochs"),
                (&mut t.step, "step"),
                (&mut t.total_steps, "total_steps"),
                (&mut t.loss, "loss"),
                (&mut t.val_loss, "val_loss"),
                (&mut t.accuracy, "accuracy"),
                (&mut t.val_accuracy, "val_accuracy"),
            ] {
                if let Some(v) = num(p, key) {
                    *field = Some(v);
                }
            }
            if let Some(e) = p.get("error").and_then(Value::as_str) {
                t.error = Some(e.to_string());
            }
            t.updated_at = Some(ev.timestamp.clone());
            let elapsed = t
                .started_at
                .as_deref()
                .and_then(|s| secs_between(s, &ev.timestamp))
                .unwrap_or(0.0)
                .max(0.0);
            let progress = num(p, "progress").filter(|v| (0.0..=1.0).contains(v));
            if ev.event_type == types::TRAINING_PROGRESS {
                history.push(MetricPoint {
                    t: ev.timestamp.clone(),
                    elapsed_secs: elapsed,
                    epoch: num(p, "epoch"),
                    step: num(p, "step"),
                    progress,
                    loss: num(p, "loss"),
                    val_loss: num(p, "val_loss"),
                    accuracy: num(p, "accuracy"),
                    val_accuracy: num(p, "val_accuracy"),
                });
                if history.len() > MAX_METRIC_POINTS {
                    history.drain(..history.len() - MAX_METRIC_POINTS);
                }
            }
            // ETA: only an estimate, and only with >= 3 progress points and >= 5 % done.
            t.eta_secs = match (progress, ev.event_type.as_str()) {
                (Some(pr), types::TRAINING_PROGRESS)
                    if (0.05..1.0).contains(&pr)
                        && history.iter().filter(|h| h.progress.is_some()).count() >= 3
                        && elapsed > 0.0 =>
                {
                    Some(elapsed / pr * (1.0 - pr))
                }
                _ => None,
            };
            let mut parts = vec![];
            if let (Some(e), Some(te)) = (t.epoch, t.total_epochs) {
                parts.push(format!("epoch {e}/{te}"));
            }
            if let Some(l) = t.loss {
                parts.push(format!("loss {l:.4}"));
            }
            if let Some(a) = t.accuracy {
                parts.push(format!("acc {a:.3}"));
            }
            if !parts.is_empty() {
                *m.last_activity = Some(parts.join(" · "));
            }
        }
        _ if !latest => {}
        _ => {
            if let Some(sm) = summary {
                *m.last_activity = Some(sm);
            } else if let Some(r) = p.get("reason").and_then(Value::as_str) {
                if ev.event_type.starts_with("session.") {
                    *m.last_activity = Some(r.to_string());
                }
            } else if let Some(msg) = p.get("message").and_then(Value::as_str) {
                *m.last_activity = Some(msg.to_string());
            }
        }
    }

    if latest && is_terminal_event(&ev.event_type) {
        for s in m.subagents.iter_mut().filter(|s| s.state == "RUNNING") {
            s.state = "UNKNOWN".into();
        }
        // The session ended but the log never reported completion or failure
        // (always the case for CSV / TensorBoard): process exit != training success.
        if let Some(t) = m.training.as_mut() {
            if matches!(t.status.as_str(), "started" | "progress") {
                t.status = "ended_unconfirmed".into();
                t.eta_secs = None;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::event::{sources, Confidence};
    use serde_json::json;

    struct M {
        agent: Option<String>,
        cwd: Option<String>,
        last: Option<String>,
        at: Option<String>,
        subs: Vec<SubagentInfo>,
        tr: Option<TrainingInfo>,
        plan: Option<PlanInfo>,
        tools: u64,
        hist: Vec<MetricPoint>,
        orphans: Vec<OrphanStop>,
        ended: bool,
    }
    impl M {
        fn new() -> Self {
            M {
                agent: None,
                cwd: None,
                last: None,
                at: None,
                subs: vec![],
                tr: None,
                plan: None,
                tools: 0,
                hist: vec![],
                orphans: vec![],
                ended: false,
            }
        }
        fn feed(&mut self, ty: &str, payload: Value, ts: &str) {
            self.feed_as(ty, payload, ts, true)
        }
        fn feed_as(&mut self, ty: &str, payload: Value, ts: &str, latest: bool) {
            let mut ev = AgentDockEvent::new(
                "h",
                None,
                "s",
                sources::CORE,
                ty,
                Confidence::Observed,
                payload,
            );
            ev.timestamp = ts.into();
            apply(
                MetaTarget {
                    agent: &mut self.agent,
                    cwd: &mut self.cwd,
                    last_activity: &mut self.last,
                    last_event_at: &mut self.at,
                    subagents: &mut self.subs,
                    training: &mut self.tr,
                    plan: &mut self.plan,
                    tool_calls: &mut self.tools,
                    orphan_stops: &mut self.orphans,
                },
                &ev,
                &mut self.hist,
                latest,
                self.ended,
            );
        }
    }

    #[test]
    fn not_latest_events_keep_latest_values() {
        let mut m = M::new();
        m.feed(
            types::TRAINING_STARTED,
            json!({"total_epochs": 10}),
            "2026-01-01T00:00:00Z",
        );
        m.feed(
            types::TRAINING_PROGRESS,
            json!({"epoch": 8, "total_epochs": 10, "progress": 0.8, "loss": 0.1}),
            "2026-01-01T00:00:08Z",
        );
        m.feed(
            types::AGENT_SUBAGENT_STARTED,
            json!({"agent_id": "a1"}),
            "2026-01-01T00:00:08Z",
        );
        let before = (m.tr.clone(), m.last.clone(), m.at.clone(), m.hist.len());
        // Late 20 % event (stale) and post-terminal noise.
        m.feed_as(
            types::TRAINING_PROGRESS,
            json!({"epoch": 2, "progress": 0.2, "loss": 0.9}),
            "2026-01-01T00:00:02Z",
            false,
        );
        m.feed_as(
            types::AGENT_TOOL_STARTED,
            json!({"summary": "old tool"}),
            "2026-01-01T00:00:03Z",
            false,
        );
        m.feed_as(
            "agent.plan",
            json!({"todo_done": 0, "todo_total": 5}),
            "2026-01-01T00:00:03Z",
            false,
        );
        assert_eq!(
            (m.tr.clone(), m.last.clone(), m.at.clone(), m.hist.len()),
            before
        );
        assert_eq!(m.plan, None);
        // Order-independent facts still count.
        m.feed_as(
            types::AGENT_TOOL_COMPLETED,
            json!({"summary": "x"}),
            "2026-01-01T00:00:04Z",
            false,
        );
        assert_eq!(m.tools, 1);
        m.feed_as(
            types::AGENT_SUBAGENT_STOPPED,
            json!({"agent_id": "a1"}),
            "2026-01-01T00:00:05Z",
            false,
        );
        assert_eq!(m.subs[0].state, "COMPLETED");
    }

    #[test]
    fn late_subagent_start_after_stop_or_end_is_not_running() {
        let mut m = M::new();
        // Stop delivered before its start (same lifecycle).
        m.feed(
            types::AGENT_SUBAGENT_STOPPED,
            json!({"agent_id": "a1"}),
            "2026-01-01T00:00:05Z",
        );
        assert!(m.subs.is_empty(), "stray stop invents no sub-agent");
        m.feed_as(
            types::AGENT_SUBAGENT_STARTED,
            json!({"agent_id": "a1", "agent_type": "Explore"}),
            "2026-01-01T00:00:02Z",
            false,
        );
        assert_eq!(m.subs.len(), 1);
        assert_eq!(m.subs[0].state, "COMPLETED");
        assert_eq!(m.subs[0].ended_at.as_deref(), Some("2026-01-01T00:00:05Z"));
        assert!(m.orphans.is_empty());
        // Start delivered after the session ended: UNKNOWN, not RUNNING.
        m.ended = true;
        m.feed_as(
            types::AGENT_SUBAGENT_STARTED,
            json!({"agent_id": "a2"}),
            "2026-01-01T00:00:03Z",
            false,
        );
        assert_eq!(m.subs[1].state, "UNKNOWN");
        // Orphan stops are bounded.
        for i in 0..(MAX_ORPHAN_STOPS + 10) {
            m.feed(
                types::AGENT_SUBAGENT_STOPPED,
                json!({"agent_id": format!("ghost-{i}")}),
                "2026-01-01T00:00:06Z",
            );
        }
        assert_eq!(m.orphans.len(), MAX_ORPHAN_STOPS);
    }

    #[test]
    fn subagent_tree() {
        let mut m = M::new();
        m.feed(
            "agent.subagent.started",
            json!({"agent":"claude_code","agent_id":"a1","agent_type":"Explore","cwd":"C:\\p"}),
            "2026-01-01T00:00:00Z",
        );
        m.feed(
            "agent.tool.completed",
            json!({"agent_id":"a1","summary":"Grep: foo","success":true}),
            "2026-01-01T00:00:01Z",
        );
        m.feed(
            "agent.tool.completed",
            json!({"summary":"Bash: ls","success":true}),
            "2026-01-01T00:00:02Z",
        );
        m.feed(
            "agent.subagent.started",
            json!({"agent_id":"a2","agent_type":"Plan"}),
            "2026-01-01T00:00:03Z",
        );
        m.feed(
            "agent.subagent.stopped",
            json!({"agent_id":"a1"}),
            "2026-01-01T00:00:04Z",
        );
        m.feed(
            "agent.subagent.stopped",
            json!({"agent_id":"ghost"}),
            "2026-01-01T00:00:05Z",
        );
        assert_eq!(m.agent.as_deref(), Some("claude_code"));
        assert_eq!(m.cwd.as_deref(), Some("C:\\p"));
        assert_eq!(
            m.subs.len(),
            2,
            "no sub-agent invented from a stray stop event"
        );
        assert_eq!(m.subs[0].state, "COMPLETED");
        assert_eq!(m.subs[0].tool_calls, 1);
        assert_eq!(m.subs[0].last_activity.as_deref(), Some("Grep: foo"));
        assert_eq!(m.tools, 1);
        m.feed(
            "session.completed",
            json!({"reason":"other"}),
            "2026-01-01T00:00:06Z",
        );
        assert_eq!(
            m.subs[1].state, "UNKNOWN",
            "parent ended without a stop event"
        );
    }

    #[test]
    fn training_metrics_and_eta() {
        let mut m = M::new();
        m.feed(
            "training.started",
            json!({"total_epochs": 10}),
            "2026-01-01T00:00:00Z",
        );
        for e in 1..=4 {
            m.feed("training.progress", json!({"epoch": e, "total_epochs": 10, "progress": e as f64 / 10.0, "loss": 1.0 / e as f64}), &format!("2026-01-01T00:00:{:02}Z", e * 10));
        }
        let t = m.tr.clone().unwrap();
        assert_eq!(t.epoch, Some(4.0));
        assert_eq!(m.hist.len(), 4);
        // 40 s for 40 % => 60 s remaining (estimate)
        assert!(
            (t.eta_secs.unwrap() - 60.0).abs() < 0.01,
            "{:?}",
            t.eta_secs
        );
        assert_eq!(m.last.as_deref(), Some("epoch 4/10 · loss 0.2500"));
        m.feed(
            "training.completed",
            json!({"progress": 1.0}),
            "2026-01-01T00:01:00Z",
        );
        assert_eq!(m.tr.as_ref().unwrap().status, "completed");
        assert!(m.tr.as_ref().unwrap().eta_secs.is_none());
    }

    #[test]
    fn no_eta_without_enough_points() {
        let mut m = M::new();
        m.feed(
            "training.progress",
            json!({"progress": 0.5}),
            "2026-01-01T00:00:10Z",
        );
        assert!(m.tr.unwrap().eta_secs.is_none());
    }
}
