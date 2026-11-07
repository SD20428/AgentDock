//! Test 5 — Event schema: the Rust types, the Rust validator and the shared JSON
//! schema file (`schemas/agentdock-event-v1.schema.json`) must agree.

use std::fs;
use std::path::PathBuf;

use agentdock_lib::core::event::{sources, types, AgentDockEvent, Confidence};
use serde_json::{json, Value};

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..")
}

fn validator() -> jsonschema::Validator {
    let schema: Value = serde_json::from_str(
        &fs::read_to_string(root().join("schemas/agentdock-event-v1.schema.json")).unwrap(),
    )
    .unwrap();
    jsonschema::validator_for(&schema).expect("schema compiles")
}

#[test]
fn generated_event_matches_schema() {
    let v = validator();
    let ev = AgentDockEvent::new(
        "windows-local",
        Some("project-001".into()),
        "session-001",
        sources::CORE,
        types::PROCESS_EXITED,
        Confidence::Observed,
        json!({"exit_code": 0}),
    );
    let value: Value = serde_json::from_str(&ev.to_json()).unwrap();
    let errors: Vec<String> = v.iter_errors(&value).map(|e| e.to_string()).collect();
    assert!(errors.is_empty(), "{errors:?}");
    for field in [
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
        assert!(value.get(field).is_some(), "required field {field}");
    }
    // Removing any required field must fail both validators.
    for field in [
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
        let mut broken = value.clone();
        broken.as_object_mut().unwrap().remove(field);
        assert!(!v.is_valid(&broken), "schema should reject missing {field}");
        assert!(
            AgentDockEvent::from_json(&broken.to_string()).is_err(),
            "rust should reject missing {field}"
        );
    }
}

#[test]
fn shared_fixtures_agree_with_rust_validator() {
    let v = validator();
    let mut checked = 0;
    for entry in fs::read_dir(root().join("src-tauri/tests/fixtures/schema")).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_name().unwrap().to_string_lossy().to_string();
        let text = fs::read_to_string(&path).unwrap();
        let value: Value = serde_json::from_str(&text).unwrap();
        let schema_ok = v.is_valid(&value);
        let rust_ok = AgentDockEvent::from_json(&text).is_ok();
        let expected = name.starts_with("valid-");
        assert_eq!(schema_ok, expected, "JSON schema verdict for {name}");
        assert_eq!(
            rust_ok,
            expected,
            "Rust verdict for {name}: {:?}",
            AgentDockEvent::from_json(&text).err()
        );
        checked += 1;
    }
    assert!(checked >= 9);
}

#[test]
fn round_trip_preserves_everything() {
    let text = fs::read_to_string(
        root().join("src-tauri/tests/fixtures/schema/valid-training-progress.json"),
    )
    .unwrap();
    let ev = AgentDockEvent::from_json(&text).unwrap();
    assert_eq!(ev.payload["progress"], 0.7);
    let again: Value = serde_json::from_str(&ev.to_json()).unwrap();
    let orig: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(again, orig);
}
