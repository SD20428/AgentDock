//! Training JSONL adapter.
//!
//! Accepts, one JSON object per line (other lines are ignored):
//! * compact records: `{"type":"training.progress","epoch":35,"total_epochs":50,"loss":0.02,"accuracy":0.95}`
//!   (`type` ∈ training.started|progress|completed|failed; optional step,
//!   total_steps, val_loss, accuracy, val_accuracy, lr, progress, error)
//! * full AgentDock Event v1 objects (e.g. from the Python prototype); they are
//!   attached to the managed session, the original id is kept in the payload.
//!
//! Progress is only ever derived from reported counters: explicit `progress`,
//! otherwise step/total_steps, otherwise epoch/total_epochs. Without counters it
//! stays null and the UI shows no percentage.

use serde_json::{Map, Value};

use super::{IngestAdapter, IngestContext};
use crate::core::event::{sources, types, AgentDockEvent, Confidence};

pub struct TrainingJsonlAdapter;

pub fn derive_progress(p: &Map<String, Value>) -> Option<f64> {
    let num = |k: &str| p.get(k).and_then(Value::as_f64).filter(|f| f.is_finite());
    if let Some(v) = num("progress") {
        return (0.0..=1.0).contains(&v).then_some(v);
    }
    if let (Some(s), Some(t)) = (num("step"), num("total_steps")) {
        if t > 0.0 {
            return Some((s / t).clamp(0.0, 1.0));
        }
    }
    if let (Some(e), Some(t)) = (num("epoch"), num("total_epochs")) {
        if t > 0.0 {
            return Some((e / t).clamp(0.0, 1.0));
        }
    }
    None
}

const KNOWN: [&str; 4] = [
    types::TRAINING_STARTED,
    types::TRAINING_PROGRESS,
    types::TRAINING_COMPLETED,
    types::TRAINING_FAILED,
];

impl IngestAdapter for TrainingJsonlAdapter {
    fn id(&self) -> &'static str {
        "training_jsonl"
    }

    fn parse_record(&self, line: &str, ctx: &IngestContext) -> Result<Vec<AgentDockEvent>, String> {
        let line = line.trim();
        if !line.starts_with('{') {
            return Ok(vec![]);
        }
        let v: Value = serde_json::from_str(line).map_err(|e| e.to_string())?;
        let obj = v.as_object().ok_or("not an object")?;

        if obj.contains_key("schema_version") {
            let mut ev = AgentDockEvent::from_json(line).map_err(|e| e.to_string())?;
            if ev.session_id != ctx.session_id {
                if let Some(p) = ev.payload.as_object_mut() {
                    p.insert(
                        "original_session_id".into(),
                        Value::String(ev.session_id.clone()),
                    );
                }
                ev.session_id = ctx.session_id.clone();
            }
            if ev.project_id.is_none() {
                ev.project_id = ctx.project_id.clone();
            }
            return Ok(vec![ev]);
        }

        let Some(ty) = obj.get("type").and_then(Value::as_str) else {
            return Ok(vec![]);
        };
        if !KNOWN.contains(&ty) {
            return Ok(vec![]);
        }
        let mut payload: Map<String, Value> = obj
            .iter()
            .filter(|(k, _)| k.as_str() != "type")
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        let progress = if ty == types::TRAINING_COMPLETED {
            Some(1.0)
        } else {
            derive_progress(&payload)
        };
        payload.insert(
            "progress".into(),
            progress.map(Value::from).unwrap_or(Value::Null),
        );
        payload.insert("agent".into(), Value::String("training".into()));
        let ev = AgentDockEvent::new(
            &ctx.host_id,
            ctx.project_id.clone(),
            &ctx.session_id,
            sources::TRAINING_JSONL,
            ty,
            Confidence::Observed,
            Value::Object(payload),
        );
        ev.validate().map_err(|e| e.to_string())?;
        Ok(vec![ev])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_fixture() {
        let ctx = IngestContext {
            host_id: "h".into(),
            project_id: Some("p".into()),
            session_id: "s".into(),
        };
        let a = TrainingJsonlAdapter;
        let evs: Vec<AgentDockEvent> = include_str!("../../tests/fixtures/training-demo.jsonl")
            .lines()
            .flat_map(|l| a.parse_record(l, &ctx).unwrap())
            .collect();
        let tys: Vec<&str> = evs.iter().map(|e| e.event_type.as_str()).collect();
        assert_eq!(
            tys,
            vec![
                "training.started",
                "training.progress",
                "training.progress",
                "training.progress",
                "training.progress",
                "training.completed"
            ]
        );
        assert!(
            evs[0].payload["progress"].is_null(),
            "no counters => no progress"
        );
        assert_eq!(evs[1].payload["progress"], 0.25);
        assert_eq!(
            evs[3].payload["progress"], 0.25,
            "step/total_steps wins over epochs"
        );
        assert_eq!(evs[4].session_id, "s");
        assert_eq!(evs[4].payload["original_session_id"], "py-train");
        assert_eq!(evs[5].payload["progress"], 1.0);
        assert!(evs.iter().all(|e| e.session_id == "s"));
    }

    #[test]
    fn rejects_bad_progress_and_ignores_unknown() {
        let ctx = IngestContext {
            host_id: "h".into(),
            project_id: None,
            session_id: "s".into(),
        };
        let a = TrainingJsonlAdapter;
        let ev = a
            .parse_record(r#"{"type":"training.progress","progress":70}"#, &ctx)
            .unwrap();
        assert!(
            ev[0].payload["progress"].is_null(),
            "out of range progress is dropped, not invented"
        );
        assert!(a
            .parse_record(r#"{"type":"something.else"}"#, &ctx)
            .unwrap()
            .is_empty());
        assert!(a.parse_record("loss=0.3", &ctx).unwrap().is_empty());
    }
}
