//! AgentDock Event Schema v1.0 (see `schemas/agentdock-event-v1.schema.json`).
//!
//! The Rust type mirrors the JSON schema exactly so that events produced by the
//! Python prototype can be ingested and vice versa.

use chrono::{DateTime, FixedOffset, Local};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use thiserror::Error;

pub const SCHEMA_VERSION: &str = "1.0";

/// Kind of evidence behind an event. This is NOT a probability.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Hash)]
#[serde(rename_all = "lowercase")]
pub enum Confidence {
    /// Confirmed by a real event or process information.
    Observed,
    /// Derived from a rule (e.g. "no output for N seconds" -> IDLE).
    Inferred,
    /// Not enough information.
    Unknown,
}

impl Confidence {
    pub fn as_str(&self) -> &'static str {
        match self {
            Confidence::Observed => "observed",
            Confidence::Inferred => "inferred",
            Confidence::Unknown => "unknown",
        }
    }
}

/// Well-known event types. Stored as plain strings so unknown (future) types
/// from other producers are preserved instead of rejected.
pub mod types {
    pub const SESSION_STARTED: &str = "session.started";
    pub const SESSION_STOPPED: &str = "session.stopped";
    pub const SESSION_COMPLETED: &str = "session.completed";
    pub const SESSION_FAILED: &str = "session.failed";
    pub const SESSION_WAITING_INPUT: &str = "session.waiting_input";
    pub const SESSION_WAITING_APPROVAL: &str = "session.waiting_approval";
    pub const PROCESS_STARTED: &str = "process.started";
    pub const PROCESS_EXITED: &str = "process.exited";
    pub const AGENT_STARTED: &str = "agent.started";
    pub const AGENT_TOOL_STARTED: &str = "agent.tool.started";
    pub const AGENT_TOOL_COMPLETED: &str = "agent.tool.completed";
    pub const AGENT_SUBAGENT_STARTED: &str = "agent.subagent.started";
    pub const AGENT_SUBAGENT_STOPPED: &str = "agent.subagent.stopped";
    pub const TASK_STARTED: &str = "task.started";
    pub const TASK_PROGRESS: &str = "task.progress";
    pub const TASK_COMPLETED: &str = "task.completed";
    pub const TASK_FAILED: &str = "task.failed";
    pub const TRAINING_STARTED: &str = "training.started";
    pub const TRAINING_PROGRESS: &str = "training.progress";
    pub const TRAINING_COMPLETED: &str = "training.completed";
    pub const TRAINING_FAILED: &str = "training.failed";
    pub const RESOURCE_SAMPLE: &str = "resource.sample";
    pub const RESOURCE_WARNING: &str = "resource.warning";
    pub const MONITOR_DISCONNECTED: &str = "monitor.disconnected";
    pub const MONITOR_RECONNECTED: &str = "monitor.reconnected";
}

pub mod sources {
    pub const CORE: &str = "agentdock_core";
    pub const RESOURCE_MONITOR: &str = "resource_monitor";
    pub const CLAUDE_HOOK: &str = "claude_hook";
    pub const CODEX_JSONL: &str = "codex_jsonl";
    pub const CLAUDE_STREAM: &str = "claude_stream";
    pub const ORCHESTRATOR: &str = "agentdock_orchestrator";
    pub const TRAINING_JSONL: &str = "training_jsonl";
    pub const TRAINING_CSV: &str = "training_csv";
    pub const TENSORBOARD: &str = "tensorboard";
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AgentDockEvent {
    pub schema_version: String,
    pub event_id: String,
    /// RFC 3339 with offset.
    pub timestamp: String,
    pub host_id: String,
    /// Required key; value may be null.
    #[serde(deserialize_with = "required_nullable")]
    pub project_id: Option<String>,
    pub session_id: String,
    /// Required key; value may be null.
    #[serde(deserialize_with = "required_nullable")]
    pub parent_session_id: Option<String>,
    pub source: String,
    pub event_type: String,
    pub confidence: Confidence,
    pub payload: Value,
}

/// The schema requires these keys to be present even when null; serde would
/// otherwise silently default a missing Option to None.
fn required_nullable<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    Option::<String>::deserialize(d)
}

#[derive(Debug, Error, PartialEq)]
pub enum EventError {
    #[error("invalid JSON: {0}")]
    Json(String),
    #[error("unsupported schema_version '{0}'")]
    SchemaVersion(String),
    #[error("field '{0}' must not be empty")]
    Empty(&'static str),
    #[error("field '{0}' is too long")]
    TooLong(&'static str),
    #[error("invalid timestamp '{0}' (RFC 3339 with offset required)")]
    Timestamp(String),
    #[error("invalid event_type '{0}'")]
    EventType(String),
    #[error("invalid source '{0}'")]
    Source(String),
    #[error("payload must be a JSON object")]
    Payload,
    #[error("payload.progress must be null or a number in [0,1]")]
    Progress,
}

fn is_ident_segment(s: &str) -> bool {
    let mut chars = s.chars();
    matches!(chars.next(), Some(c) if c.is_ascii_lowercase())
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

pub fn now_rfc3339() -> String {
    Local::now().to_rfc3339_opts(chrono::SecondsFormat::Micros, false)
}

pub fn parse_timestamp(ts: &str) -> Option<DateTime<FixedOffset>> {
    // Requires an explicit offset ('Z' or +hh:mm), as the schema does.
    DateTime::parse_from_rfc3339(ts).ok()
}

impl AgentDockEvent {
    /// Build a new event with a fresh UUID and the current local time.
    pub fn new(
        host_id: &str,
        project_id: Option<String>,
        session_id: &str,
        source: &str,
        event_type: &str,
        confidence: Confidence,
        payload: Value,
    ) -> Self {
        Self {
            schema_version: SCHEMA_VERSION.to_string(),
            event_id: uuid::Uuid::new_v4().to_string(),
            timestamp: now_rfc3339(),
            host_id: host_id.to_string(),
            project_id,
            session_id: session_id.to_string(),
            parent_session_id: None,
            source: source.to_string(),
            event_type: event_type.to_string(),
            confidence,
            payload: if payload.is_null() {
                json!({})
            } else {
                payload
            },
        }
    }

    /// Parse and validate a JSON document. Invalid events are rejected with a
    /// descriptive error and never panic.
    pub fn from_json(text: &str) -> Result<Self, EventError> {
        let ev: AgentDockEvent =
            serde_json::from_str(text).map_err(|e| EventError::Json(e.to_string()))?;
        ev.validate()?;
        Ok(ev)
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string(self).expect("event serialization cannot fail")
    }

    /// Semantic validation that mirrors the JSON schema constraints.
    pub fn validate(&self) -> Result<(), EventError> {
        if self.schema_version != SCHEMA_VERSION {
            return Err(EventError::SchemaVersion(self.schema_version.clone()));
        }
        for (name, v, max) in [
            ("event_id", &self.event_id, 128usize),
            ("host_id", &self.host_id, 128),
            ("session_id", &self.session_id, 128),
        ] {
            if v.is_empty() {
                return Err(EventError::Empty(name));
            }
            if v.len() > max {
                return Err(EventError::TooLong(name));
            }
        }
        for (name, v) in [
            ("project_id", &self.project_id),
            ("parent_session_id", &self.parent_session_id),
        ] {
            if v.as_ref().is_some_and(|s| s.len() > 128) {
                return Err(EventError::TooLong(name));
            }
        }
        let ts_ok = parse_timestamp(&self.timestamp).is_some()
            && self.timestamp.contains('T')
            && (self.timestamp.ends_with('Z')
                || self.timestamp.len() > 6 && {
                    let tail = &self.timestamp[self.timestamp.len() - 6..];
                    (tail.starts_with('+') || tail.starts_with('-')) && tail.as_bytes()[3] == b':'
                });
        if !ts_ok {
            return Err(EventError::Timestamp(self.timestamp.clone()));
        }
        if self.source.is_empty() || self.source.len() > 64 || !is_ident_segment(&self.source) {
            return Err(EventError::Source(self.source.clone()));
        }
        let segs: Vec<&str> = self.event_type.split('.').collect();
        if self.event_type.len() > 96 || segs.len() < 2 || !segs.iter().all(|s| is_ident_segment(s))
        {
            return Err(EventError::EventType(self.event_type.clone()));
        }
        let obj = self.payload.as_object().ok_or(EventError::Payload)?;
        if let Some(p) = obj.get("progress") {
            match p {
                Value::Null => {}
                Value::Number(n) => {
                    let f = n.as_f64().unwrap_or(-1.0);
                    if !(0.0..=1.0).contains(&f) {
                        return Err(EventError::Progress);
                    }
                }
                _ => return Err(EventError::Progress),
            }
        }
        Ok(())
    }

    pub fn payload_obj(&self) -> Option<&Map<String, Value>> {
        self.payload.as_object()
    }

    pub fn payload_i64(&self, key: &str) -> Option<i64> {
        self.payload.get(key).and_then(Value::as_i64)
    }

    pub fn payload_str(&self, key: &str) -> Option<&str> {
        self.payload.get(key).and_then(Value::as_str)
    }

    pub fn parsed_time(&self) -> Option<DateTime<FixedOffset>> {
        parse_timestamp(&self.timestamp)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> AgentDockEvent {
        AgentDockEvent::new(
            "windows-local",
            Some("project-001".into()),
            "session-001",
            sources::CORE,
            types::PROCESS_STARTED,
            Confidence::Observed,
            json!({"pid": 10}),
        )
    }

    #[test]
    fn roundtrip() {
        let ev = sample();
        let text = ev.to_json();
        let back = AgentDockEvent::from_json(&text).unwrap();
        assert_eq!(ev, back);
        let v: Value = serde_json::from_str(&text).unwrap();
        for f in [
            "schema_version",
            "event_id",
            "timestamp",
            "host_id",
            "project_id",
            "session_id",
            "parent_session_id",
            "source",
            "event_type",
            "confidence",
            "payload",
        ] {
            assert!(v.get(f).is_some(), "missing field {f}");
        }
        assert_eq!(v["confidence"], "observed");
        assert!(v["parent_session_id"].is_null());
    }

    #[test]
    fn rejects_invalid() {
        let mut ev = sample();
        ev.schema_version = "2.0".into();
        assert!(matches!(ev.validate(), Err(EventError::SchemaVersion(_))));

        let mut ev = sample();
        ev.timestamp = "2026-11-06T10:00:00".into(); // no offset
        assert!(matches!(ev.validate(), Err(EventError::Timestamp(_))));

        let mut ev = sample();
        ev.event_type = "Started".into();
        assert!(matches!(ev.validate(), Err(EventError::EventType(_))));

        let mut ev = sample();
        ev.payload = json!({"progress": 1.5});
        assert_eq!(ev.validate(), Err(EventError::Progress));

        let mut ev = sample();
        ev.payload = json!([1, 2]);
        assert_eq!(ev.validate(), Err(EventError::Payload));

        assert!(matches!(
            AgentDockEvent::from_json("{not json"),
            Err(EventError::Json(_))
        ));
        assert!(matches!(
            AgentDockEvent::from_json(r#"{"schema_version":"1.0"}"#),
            Err(EventError::Json(_))
        ));
    }

    #[test]
    fn progress_null_is_allowed() {
        let mut ev = sample();
        ev.payload = json!({"progress": null});
        assert!(ev.validate().is_ok());
    }
}
