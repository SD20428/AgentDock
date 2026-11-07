//! Training CSV adapter (FR-07 #2: an explicitly registered CSV training log).
//!
//! The first non-empty line is the header; every following line is one row.
//! Known column names are mapped to the canonical training fields (see
//! [`canonical_metric`]); every numeric column is also kept verbatim under
//! `payload.metrics`. Rows become `training.progress` events. Progress is only
//! derived from reported counters (`derive_progress`), never guessed.
//!
//! Supported: comma separated values, optional surrounding double quotes,
//! empty cells (e.g. PyTorch Lightning's CSVLogger, which writes step rows and
//! epoch rows with different columns filled). Not supported: quoted cells that
//! contain commas or line breaks.

use std::sync::Mutex;

use serde_json::{Map, Value};

use super::training::derive_progress;
use super::{IngestAdapter, IngestContext};
use crate::core::event::{sources, types, AgentDockEvent, Confidence};

/// Maximum number of columns accepted in a header (guards against garbage).
const MAX_COLUMNS: usize = 256;

/// Map a metric / column / TensorBoard tag name to a canonical training field.
///
/// Matching is done on lower-cased tokens (split at `/ _ - . space`):
/// * `epoch` → epoch, `total_epochs`/`max_epochs`/`epochs` → total_epochs
/// * `step`/`global_step`/`iteration`/`iter` → step, `total_steps`/`max_steps` → total_steps
/// * a `loss` token → loss, or val_loss when a `val`/`valid`/`validation` token is present
/// * an `acc`/`accuracy` token → accuracy / val_accuracy
/// * `lr`/`learning_rate` → lr
///
/// Everything else (including `test_*`) returns `None` and stays in `metrics` only.
pub fn canonical_metric(name: &str) -> Option<&'static str> {
    let lower = name.trim().to_ascii_lowercase();
    let tokens: Vec<&str> = lower
        .split(['/', '_', '-', '.', ' '])
        .filter(|t| !t.is_empty())
        .collect();
    let joined = tokens.join("_");
    match joined.as_str() {
        "epoch" => return Some("epoch"),
        "epochs" | "total_epochs" | "max_epochs" | "num_epochs" => return Some("total_epochs"),
        "step" | "global_step" | "iteration" | "iter" | "steps" => return Some("step"),
        "total_steps" | "max_steps" | "num_steps" | "total_iterations" => {
            return Some("total_steps")
        }
        "lr" | "learning_rate" => return Some("lr"),
        "progress" => return Some("progress"),
        _ => {}
    }
    let has = |w: &[&str]| tokens.iter().any(|t| w.contains(t));
    if has(&["test"]) {
        return None;
    }
    let val = has(&["val", "valid", "validation"]);
    if has(&["loss"]) {
        return Some(if val { "val_loss" } else { "loss" });
    }
    if has(&["acc", "accuracy"]) {
        return Some(if val { "val_accuracy" } else { "accuracy" });
    }
    if lower.starts_with("val") && lower.contains("loss") {
        return Some("val_loss");
    }
    None
}

/// Build a `training.progress` payload from (name, value) pairs.
/// Returns `None` when no value was usable.
pub fn metrics_payload<'a>(
    values: impl IntoIterator<Item = (&'a str, f64)>,
) -> Option<Map<String, Value>> {
    let mut payload = Map::new();
    let mut raw = Map::new();
    for (name, v) in values {
        if !v.is_finite() {
            continue;
        }
        raw.insert(name.to_string(), Value::from(v));
        if let Some(key) = canonical_metric(name) {
            // The first column wins for a canonical key (e.g. `loss` over `loss_epoch`).
            payload.entry(key.to_string()).or_insert(Value::from(v));
        }
    }
    if raw.is_empty() {
        return None;
    }
    payload.insert("metrics".into(), Value::Object(raw));
    let progress = derive_progress(&payload);
    payload.insert(
        "progress".into(),
        progress.map(Value::from).unwrap_or(Value::Null),
    );
    payload.insert("agent".into(), Value::String("training".into()));
    Some(payload)
}

fn split_row(line: &str) -> Vec<String> {
    line.split(',')
        .map(|c| {
            let c = c.trim();
            c.strip_prefix('"')
                .and_then(|c| c.strip_suffix('"'))
                .unwrap_or(c)
                .trim()
                .to_string()
        })
        .collect()
}

#[derive(Default)]
pub struct TrainingCsvAdapter {
    header: Mutex<Option<Vec<String>>>,
}

impl TrainingCsvAdapter {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn has_header(&self) -> bool {
        self.header.lock().unwrap().is_some()
    }
}

impl IngestAdapter for TrainingCsvAdapter {
    fn id(&self) -> &'static str {
        "training_csv"
    }

    fn reset(&self) {
        *self.header.lock().unwrap() = None;
    }

    fn parse_record(&self, line: &str, ctx: &IngestContext) -> Result<Vec<AgentDockEvent>, String> {
        let line = line.trim_start_matches('\u{feff}').trim();
        if line.is_empty() {
            return Ok(vec![]);
        }
        let mut header = self.header.lock().unwrap();
        let Some(cols) = header.as_ref() else {
            let cols = split_row(line);
            if cols.len() > MAX_COLUMNS || cols.iter().all(|c| c.is_empty()) {
                return Err("invalid CSV header".into());
            }
            *header = Some(cols);
            return Ok(vec![]);
        };
        let cells = split_row(line);
        // A repeated header (e.g. a script that re-writes it on resume) is skipped.
        if cells == *cols {
            return Ok(vec![]);
        }
        if cells.len() > cols.len() {
            return Err(format!(
                "row has {} cells, header has {}",
                cells.len(),
                cols.len()
            ));
        }
        let mut values = Vec::new();
        for (name, cell) in cols.iter().zip(cells.iter()) {
            if cell.is_empty() {
                continue;
            }
            match cell.parse::<f64>() {
                Ok(v) => values.push((name.as_str(), v)),
                // Non-numeric cells (timestamps, names) are ignored.
                Err(_) => continue,
            }
        }
        let Some(payload) = metrics_payload(values) else {
            return Ok(vec![]);
        };
        let ev = AgentDockEvent::new(
            &ctx.host_id,
            ctx.project_id.clone(),
            &ctx.session_id,
            sources::TRAINING_CSV,
            types::TRAINING_PROGRESS,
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

    fn ctx() -> IngestContext {
        IngestContext {
            host_id: "h".into(),
            project_id: Some("p".into()),
            session_id: "s".into(),
        }
    }

    #[test]
    fn canonical_names() {
        for (n, want) in [
            ("epoch", Some("epoch")),
            ("Epoch", Some("epoch")),
            ("global_step", Some("step")),
            ("train_loss", Some("loss")),
            ("Loss/train", Some("loss")),
            ("loss", Some("loss")),
            ("val_loss", Some("val_loss")),
            ("Loss/val", Some("val_loss")),
            ("valid-loss", Some("val_loss")),
            ("train_acc", Some("accuracy")),
            ("Accuracy/validation", Some("val_accuracy")),
            ("lr", Some("lr")),
            ("test_loss", None),
            ("grad_norm", None),
            ("max_epochs", Some("total_epochs")),
        ] {
            assert_eq!(canonical_metric(n), want, "{n}");
        }
    }

    #[test]
    fn parses_csv_log() {
        let a = TrainingCsvAdapter::new();
        let text = include_str!("../../tests/fixtures/training-log.csv");
        let evs: Vec<AgentDockEvent> = text
            .lines()
            .flat_map(|l| a.parse_record(l, &ctx()).unwrap())
            .collect();
        assert_eq!(evs.len(), 4, "header and empty rows produce no event");
        assert!(evs.iter().all(|e| e.event_type == "training.progress"));
        assert!(evs.iter().all(|e| e.source == "training_csv"));
        assert_eq!(evs[0].payload["epoch"], 1.0);
        assert_eq!(evs[0].payload["loss"], 0.9);
        assert_eq!(evs[0].payload["progress"], 0.25, "epoch/total_epochs");
        assert_eq!(evs[0].payload["metrics"]["grad_norm"], 1.5);
        assert!(evs[1].payload.get("val_loss").is_some());
        assert!(
            evs[2].payload.get("val_loss").is_none(),
            "empty cell skipped"
        );
        assert_eq!(evs[3].payload["progress"], 1.0);
    }

    #[test]
    fn no_counters_means_no_progress_and_errors_are_reported() {
        let a = TrainingCsvAdapter::new();
        assert!(a.parse_record("loss,note", &ctx()).unwrap().is_empty());
        let ev = a.parse_record("0.5,hello", &ctx()).unwrap();
        assert!(ev[0].payload["progress"].is_null());
        assert!(a.parse_record("1,2,3", &ctx()).is_err(), "too many cells");
        assert!(
            a.parse_record("x,y", &ctx()).unwrap().is_empty(),
            "no numbers"
        );
        assert!(
            a.parse_record("loss,note", &ctx()).unwrap().is_empty(),
            "repeated header"
        );
        a.reset();
        assert!(!a.has_header());
        assert!(a.parse_record("step,loss", &ctx()).unwrap().is_empty());
        assert_eq!(
            a.parse_record("3,0.1", &ctx()).unwrap()[0].payload["step"],
            3.0
        );
    }
}
