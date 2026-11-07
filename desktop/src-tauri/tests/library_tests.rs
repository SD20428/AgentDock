//! renew.md (2026-11): session categories, agent library, training logs.
//! Real processes (POSIX shell), real SQLite files, real log files.

#![cfg(unix)]

mod common;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use agentdock_lib::adapters::shell::ShellKind;
use agentdock_lib::assets::{AssetInput, AssetLibrary};
use agentdock_lib::core::event_bus::EventBus;
use agentdock_lib::core::process::ProcessManager;
use agentdock_lib::core::session::{CoreSettings, SessionLogView, SessionManager};
use agentdock_lib::storage::StorageManager;
use common::*;

const T: Duration = Duration::from_secs(20);

fn tmpdir() -> PathBuf {
    let d = std::env::temp_dir().join(format!("agentdock-lib-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn manager(storage: Arc<StorageManager>) -> SessionManager {
    SessionManager::new(
        "test-host",
        EventBus::new(1024),
        storage,
        ProcessManager::native(),
        CoreSettings::default(),
    )
}

fn wait_log(
    mgr: &SessionManager,
    id: &str,
    pred: impl Fn(&SessionLogView) -> bool,
) -> SessionLogView {
    let t0 = Instant::now();
    loop {
        let v = mgr.session_log(id, 0, 5000);
        if pred(&v) {
            return v;
        }
        assert!(t0.elapsed() < T, "timeout; log: {:#?}", v);
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn texts(v: &SessionLogView) -> Vec<String> {
    v.lines.iter().map(|l| l.text.clone()).collect()
}

// ---------------------------------------------------------------- categories

#[test]
fn v1_database_is_migrated_to_default_categories() {
    let dir = tmpdir();
    let db = dir.join("agentdock.db");
    {
        // A v1 database with sessions stored before categories existed.
        let c = rusqlite::Connection::open(&db).unwrap();
        c.execute_batch(
            "CREATE TABLE schema_meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
             INSERT INTO schema_meta VALUES ('db_version','1');
             CREATE TABLE sessions (id TEXT PRIMARY KEY, data TEXT NOT NULL, state TEXT NOT NULL, project_id TEXT, created_at TEXT NOT NULL, updated_at TEXT NOT NULL);",
        )
        .unwrap();
        let base = serde_json::json!({
            "name": "x", "kind": "managed", "shell": {"type": "posix"}, "shell_label": "Shell",
            "command": null, "cwd": null, "project_id": null, "host_id": "h", "state": "COMPLETED",
            "confidence": "observed", "state_reason": "", "pid": null, "created_at": "2026-01-01T00:00:00+00:00",
            "started_at": null, "ended_at": null, "exit_code": 0, "last_activity": null, "last_output_at": null,
            "progress": null, "error": null, "output_bytes": 0, "live": false
        });
        let rows = [
            ("term", serde_json::json!({"io_mode": "pty"})),
            (
                "train",
                serde_json::json!({"io_mode": "pipe", "adapter": "training_jsonl", "agent": "training"}),
            ),
            (
                "codex",
                serde_json::json!({"io_mode": "pipe", "adapter": "codex_jsonl", "agent": "codex"}),
            ),
            (
                "claude",
                serde_json::json!({"kind": "observed", "io_mode": "none", "agent": "claude_code"}),
            ),
            (
                "events",
                serde_json::json!({"io_mode": "pipe", "adapter": "agentdock_jsonl"}),
            ),
        ];
        for (id, extra) in rows {
            let mut d = base.clone();
            d["id"] = id.into();
            for (k, v) in extra.as_object().unwrap() {
                d[k] = v.clone();
            }
            c.execute(
                "INSERT INTO sessions VALUES (?1, ?2, 'COMPLETED', NULL, '2026-01-01', '2026-01-01')",
                rusqlite::params![id, d.to_string()],
            )
            .unwrap();
        }
        c.execute(
            "INSERT INTO sessions VALUES ('broken', '{not json', 'X', NULL, '2026', '2026')",
            [],
        )
        .unwrap();
    }
    let s = StorageManager::open(&db).unwrap();
    assert_eq!(s.db_version().unwrap(), agentdock_lib::storage::DB_VERSION);
    let cat = |id: &str| {
        let x = s.get_session(id).unwrap().unwrap();
        assert_eq!(x.category_source, "auto");
        assert_eq!(x.name, "x", "data preserved");
        x.category
    };
    assert_eq!(cat("term"), "terminal");
    assert_eq!(cat("train"), "training");
    assert_eq!(cat("codex"), "ai");
    assert_eq!(cat("claude"), "ai");
    assert_eq!(
        cat("events"),
        "uncategorized",
        "no evidence -> uncategorized"
    );
    // The migration wrote the category into the stored row.
    let raw: String = rusqlite::Connection::open(&db)
        .unwrap()
        .query_row("SELECT data FROM sessions WHERE id='train'", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert!(raw.contains("\"category\":\"training\""), "{raw}");
    let broken: String = rusqlite::Connection::open(&db)
        .unwrap()
        .query_row("SELECT data FROM sessions WHERE id='broken'", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(broken, "{not json", "unparseable rows untouched");
    drop(s);
    // Re-opening does not migrate again.
    assert_eq!(
        StorageManager::open(&db).unwrap().db_version().unwrap(),
        agentdock_lib::storage::DB_VERSION
    );
}

#[test]
fn category_change_keeps_process_and_survives_restart() {
    let dir = tmpdir();
    let db = dir.join("agentdock.db");
    let storage = Arc::new(StorageManager::open(&db).unwrap());
    let mgr = manager(storage.clone());

    let term = mgr.create_session(spec(ShellKind::Posix, "")).unwrap();
    assert_eq!(
        (term.category.as_str(), term.category_source.as_str()),
        ("terminal", "auto")
    );
    let mut sp = spec(ShellKind::Posix, "sleep 30");
    sp.category = Some("training".into());
    let marked = mgr.create_session(sp).unwrap();
    assert_eq!(
        (marked.category.as_str(), marked.category_source.as_str()),
        ("training", "user")
    );
    let mut bad = spec(ShellKind::Posix, "true");
    bad.category = Some("games".into());
    assert!(mgr.create_session(bad).is_err());

    // Re-classify a running shell: only metadata changes.
    let before = mgr.snapshot(&term.id).unwrap();
    let after = mgr.set_category(&term.id, Some("ai")).unwrap();
    assert_eq!(
        (after.category.as_str(), after.category_source.as_str()),
        ("ai", "user")
    );
    assert!(after.live);
    assert_eq!(after.pid, before.pid);
    assert_eq!(after.command, before.command);
    assert_eq!(after.adapter, before.adapter);
    assert_eq!(after.started_at, before.started_at, "not restarted");
    mgr.write_input(&term.id, "printf '%s\\n' still-here\r")
        .unwrap();
    let t0 = Instant::now();
    while !mgr
        .output_text(&term.id)
        .unwrap()
        .contains("still-here\r\n")
    {
        assert!(
            t0.elapsed() < T,
            "shell keeps working after re-classification"
        );
        std::thread::sleep(Duration::from_millis(30));
    }
    // Back to automatic.
    let auto = mgr.set_category(&term.id, None).unwrap();
    assert_eq!(
        (auto.category.as_str(), auto.category_source.as_str()),
        ("terminal", "auto")
    );
    mgr.set_category(&term.id, Some("uncategorized")).unwrap();

    // Restart keeps the user's category.
    for id in [&term.id, &marked.id] {
        mgr.stop(id).unwrap();
        wait_terminal(&mgr, id, T);
    }
    let again = mgr.restart_session(&marked.id).unwrap();
    assert_eq!(again.category, "training");
    mgr.stop(&again.id).unwrap();
    wait_terminal(&mgr, &again.id, T);
    drop(mgr);
    drop(storage);

    // "App restart": a new manager on the same database.
    let storage = Arc::new(StorageManager::open(&db).unwrap());
    let mgr = manager(storage.clone());
    let list = mgr.list_sessions();
    let get = |id: &str| list.iter().find(|s| s.id == id).unwrap().clone();
    assert_eq!(get(&term.id).category, "uncategorized");
    assert_eq!(get(&term.id).category_source, "user");
    assert_eq!(get(&marked.id).category, "training");
    // Stored-only sessions can be re-classified too.
    let changed = mgr.set_category(&marked.id, Some("terminal")).unwrap();
    assert_eq!(changed.category, "terminal");
    assert_eq!(
        storage.get_session(&marked.id).unwrap().unwrap().category,
        "terminal"
    );
}

// ---------------------------------------------------------------- assets

#[test]
fn asset_library_import_dedupe_status_and_persistence() {
    let dir = tmpdir();
    let db = dir.join("agentdock.db");
    let agents = dir.join("proj").join(".claude").join("agents");
    std::fs::create_dir_all(&agents).unwrap();
    let reviewer = agents.join("reviewer.md");
    std::fs::write(
        &reviewer,
        "---\nname: reviewer\ndescription: Reviews code\ntools: Read\n---\nReview carefully.\n",
    )
    .unwrap();
    let mcp = dir.join("proj").join(".mcp.json");
    std::fs::write(
        &mcp,
        r#"{"mcpServers":{"docs":{"command":"docs-mcp","env":{"KEY":"s3cr3t-value"}},"remote":{"url":"https://example.invalid/mcp"}}}"#,
    )
    .unwrap();

    let storage = StorageManager::open(&db).unwrap();
    let lib = AssetLibrary::new(&storage);
    assert!(
        lib.list(None, None).unwrap().is_empty(),
        "no running session needed"
    );

    // Manual definition.
    let manual = lib
        .create(AssetInput {
            kind: Some("agent".into()),
            name: Some("planner".into()),
            description: Some("Plans work".into()),
            runtime: Some("generic".into()),
            content: Some("You plan. api_key=abcdef123456".into()),
            project_id: None,
        })
        .unwrap();
    assert_eq!(manual.source_status, "manual");
    assert!(
        !manual.asset.content.contains("abcdef123456"),
        "secrets masked"
    );
    assert!(lib
        .create(AssetInput {
            name: Some("Planner".into()),
            content: Some("x".into()),
            ..Default::default()
        })
        .unwrap_err()
        .contains("이미"));

    // Import: copy of a Claude sub-agent, reference to MCP servers.
    let r = lib
        .import(reviewer.to_str().unwrap(), "copy", None)
        .unwrap();
    assert_eq!(r.len(), 1);
    assert_eq!(r[0].action, "created");
    let r = lib
        .import(mcp.to_str().unwrap(), "reference", None)
        .unwrap();
    assert_eq!(
        r.iter().map(|o| o.action.as_str()).collect::<Vec<_>>(),
        vec!["created", "created"]
    );
    let all = lib.list(None, None).unwrap();
    assert_eq!(all.len(), 4);
    let tools = lib.list(None, Some("tool")).unwrap();
    assert_eq!(tools.len(), 2);
    assert!(tools
        .iter()
        .all(|t| !t.asset.content.contains("s3cr3t-value")));
    assert_eq!(lib.list(Some("review"), None).unwrap().len(), 1, "search");
    // Importing runs nothing; agents can be placed, tools only attached.
    assert!(all
        .iter()
        .all(|a| a.agentdock_support.contains(if a.asset.kind == "tool" {
            "에이전트로 실행하지 않음"
        } else {
            "아무것도 실행하지 않으며"
        }) || (a.asset.kind == "tool"
            && a.agentdock_support.contains("실행 연결 미지원"))));

    // Re-import: same source + entry = same asset.
    let again = lib
        .import(reviewer.to_str().unwrap(), "copy", None)
        .unwrap();
    assert_eq!(again[0].action, "unchanged");
    assert_eq!(lib.list(None, None).unwrap().len(), 4, "no duplicate");
    let rid = again[0].asset_id.clone().unwrap();
    lib.update(
        &rid,
        AssetInput {
            description: Some("my notes".into()),
            ..Default::default()
        },
    )
    .unwrap();

    // Source changed → status, then re-import updates in place (id kept, edits kept).
    std::fs::write(
        &reviewer,
        "---\nname: reviewer\ndescription: Reviews code\n---\nReview very carefully.\n",
    )
    .unwrap();
    assert_eq!(lib.get(&rid).unwrap().source_status, "changed");
    let upd = lib
        .import(reviewer.to_str().unwrap(), "copy", None)
        .unwrap();
    assert_eq!(upd[0].action, "updated");
    assert_eq!(upd[0].asset_id.as_deref(), Some(rid.as_str()));
    let v = lib.get(&rid).unwrap();
    assert_eq!(v.source_status, "ok");
    assert_eq!(v.asset.description, "my notes");
    assert!(v.asset.content.contains("very carefully"));

    // Reference content is read-only here; manual content is editable.
    let docs = tools
        .iter()
        .find(|t| t.asset.name == "docs")
        .unwrap()
        .asset
        .id
        .clone();
    assert!(lib
        .update(
            &docs,
            AssetInput {
                content: Some("x".into()),
                ..Default::default()
            }
        )
        .is_err());
    lib.update(
        &manual.asset.id,
        AssetInput {
            content: Some("You plan v2.".into()),
            ..Default::default()
        },
    )
    .unwrap();

    // Errors: unsupported / invalid / missing.
    std::fs::write(dir.join("a.yaml"), "x: 1").unwrap();
    assert!(lib
        .import(dir.join("a.yaml").to_str().unwrap(), "copy", None)
        .unwrap_err()
        .contains("지원하지 않는 형식"));
    std::fs::write(dir.join("bad.json"), "{oops").unwrap();
    assert!(lib
        .import(dir.join("bad.json").to_str().unwrap(), "copy", None)
        .is_err());
    assert!(lib
        .import(dir.join("nope.md").to_str().unwrap(), "copy", None)
        .is_err());

    // Source removed: the copy stays, the status says so.
    std::fs::remove_file(&mcp).unwrap();
    assert_eq!(lib.get(&docs).unwrap().source_status, "missing");
    assert!(lib.refresh(&docs).is_err());

    // Deleting an asset never deletes the source file.
    assert!(lib.delete(&rid).unwrap());
    assert!(reviewer.exists());
    drop(storage);

    // Persistence across restart.
    let storage = StorageManager::open(&db).unwrap();
    let lib = AssetLibrary::new(&storage);
    let names: Vec<String> = lib
        .list(None, None)
        .unwrap()
        .into_iter()
        .map(|a| a.asset.name)
        .collect();
    assert_eq!(names, vec!["docs", "planner", "remote"]);
    assert!(lib
        .get(&manual.asset.id)
        .unwrap()
        .asset
        .content
        .contains("v2"));
}

// ---------------------------------------------------------------- training log

#[test]
fn training_log_text_and_jsonl_file_with_status() {
    let h = harness();
    let dir = tmpdir();
    let log = dir.join("train.jsonl");
    let script = format!(
        "printf 'plain text epoch 1\\n'; sleep 0.3; printf '{{\"type\":\"training.progress\",\"epoch\":1,\"total_epochs\":2,\"loss\":0.5}}\\n' | tee -a {p}; sleep 0.3; printf 'err line\\n' >&2; printf '{{\"type\":\"training.progress\",\"epoch\":2,\"total_epochs\":2,\"loss\":0.25}}\\n' >> {p}; sleep 0.5",
        p = log.display()
    );
    let mut sp = spec(ShellKind::Posix, &script);
    sp.adapter = Some("training_jsonl".into());
    sp.log_file = Some(log.display().to_string());
    let s = h.mgr.create_session(sp).unwrap();
    assert_eq!(s.category, "training");
    let first = h.mgr.session_log(&s.id, 0, 100);
    assert!(first.available);
    assert_eq!(first.retention, "memory");
    assert_eq!(first.file.as_ref().unwrap().format, "jsonl");

    let v = wait_log(&h.mgr, &s.id, |v| {
        texts(v).iter().any(|t| t.contains("\"epoch\":2"))
    });
    let t = texts(&v);
    assert!(t.contains(&"plain text epoch 1".to_string()), "{t:?}");
    assert!(t.contains(&"err line".to_string()));
    assert_eq!(
        t.iter().filter(|x| x.contains("\"epoch\":1")).count(),
        1,
        "same record from stdout (tee) and file kept once: {t:?}"
    );
    assert!(v.deduped >= 1);
    let json = v
        .lines
        .iter()
        .find(|l| l.text.contains("\"epoch\":2"))
        .unwrap();
    assert_eq!(json.kind, "json");
    assert_eq!(json.source, "file");
    assert_eq!(json.fields.as_ref().unwrap()["loss"], 0.25);
    assert_eq!(
        v.lines
            .iter()
            .find(|l| l.text == "err line")
            .unwrap()
            .source,
        "stderr"
    );
    assert_eq!(v.file.as_ref().unwrap().status, "ok");

    // Incremental reads: no line delivered twice.
    let next = v.next_seq;
    assert!(h.mgr.session_log(&s.id, next, 100).lines.is_empty());
    let done = wait_terminal(&h.mgr, &s.id, T);
    assert!(!done.live);
    // Ended: still readable from memory; metrics remain auxiliary.
    let end = h.mgr.session_log(&s.id, 0, 5000);
    assert!(end.available && !end.live);
    assert!(done.training.is_some(), "metrics still collected");
}

#[test]
fn training_log_file_waiting_truncation_and_isolation() {
    let h = harness();
    let dir = tmpdir();
    let csv = dir.join("m.csv");
    let mut sp = spec(
        ShellKind::Posix,
        &format!(
            "sleep 0.5; printf 'epoch,loss\\n1,0.9\\n' > {p}; sleep 0.8; printf 'epoch,loss\\n' > {p}; printf '2,0.4\\n' >> {p}; sleep 0.8",
            p = csv.display()
        ),
    );
    sp.adapter = Some("training_csv".into());
    sp.log_file = Some(csv.display().to_string());
    let a = h.mgr.create_session(sp).unwrap();
    assert_eq!(
        h.mgr.session_log(&a.id, 0, 10).file.unwrap().status,
        "waiting",
        "file not created yet"
    );

    // A second, plain-text training session (user-classified PTY shell).
    let mut other = spec(
        ShellKind::Posix,
        "for i in 1 2 3; do printf 'B-%s\\n' $i; sleep 0.2; done",
    );
    other.category = Some("training".into());
    let b = h.mgr.create_session(other).unwrap();
    assert!(
        h.mgr.session_log(&b.id, 0, 10).file.is_none(),
        "no log source configured"
    );

    let v = wait_log(&h.mgr, &a.id, |v| v.lines.iter().any(|l| l.text == "2,0.4"));
    let kinds: Vec<(&str, &str)> = v.lines.iter().map(|l| (l.kind, l.text.as_str())).collect();
    assert!(
        kinds.iter().any(|(k, t)| *k == "csv" && *t == "1,0.9"),
        "{kinds:?}"
    );
    assert!(
        kinds
            .iter()
            .any(|(k, t)| *k == "notice" && t.contains("잘리거나 교체")),
        "truncation is announced: {kinds:?}"
    );
    let row = v.lines.iter().find(|l| l.text == "2,0.4").unwrap();
    assert_eq!(row.fields.as_ref().unwrap()["loss"], 0.4);

    let vb = wait_log(&h.mgr, &b.id, |v| v.lines.iter().any(|l| l.text == "B-3"));
    assert!(
        vb.lines.iter().all(|l| !l.text.contains("0.9")),
        "sessions do not mix"
    );
    assert!(v.lines.iter().all(|l| !l.text.starts_with("B-")));
    assert_eq!(
        vb.lines.iter().find(|l| l.text == "B-1").unwrap().source,
        "terminal"
    );
    for id in [&a.id, &b.id] {
        wait_terminal(&h.mgr, id, T);
    }

    // Missing file after the start.
    let gone = dir.join("never.jsonl");
    let mut sp = spec(ShellKind::Posix, "sleep 0.6");
    sp.adapter = Some("training_jsonl".into());
    sp.log_file = Some(gone.display().to_string());
    let c = h.mgr.create_session(sp).unwrap();
    wait_terminal(&h.mgr, &c.id, T);
    assert_eq!(
        h.mgr.session_log(&c.id, 0, 10).file.unwrap().status,
        "waiting"
    );
}

#[test]
fn stored_session_log_reports_what_was_kept() {
    let dir = tmpdir();
    let db = dir.join("agentdock.db");
    let storage = Arc::new(StorageManager::open(&db).unwrap());
    let settings = CoreSettings {
        persist_output_tail: true,
        ..Default::default()
    };
    let mgr = SessionManager::new(
        "h",
        EventBus::new(64),
        storage.clone(),
        ProcessManager::native(),
        settings,
    );
    let kept = mgr
        .create_session(spec(ShellKind::Posix, "printf 'kept-line\\n'"))
        .unwrap();
    wait_terminal(&mgr, &kept.id, T);
    let mgr2 = manager(storage.clone());
    let lost = mgr2
        .create_session(spec(ShellKind::Posix, "printf 'lost-line\\n'"))
        .unwrap();
    wait_terminal(&mgr2, &lost.id, T);
    drop((mgr, mgr2));

    let mgr = manager(Arc::new(StorageManager::open(&db).unwrap()));
    let v = mgr.session_log(&kept.id, 0, 10);
    assert!(!v.available);
    assert_eq!(v.retention, "persisted_tail");
    assert!(v.tail.unwrap().contains("kept-line"));
    let v = mgr.session_log(&lost.id, 0, 10);
    assert_eq!(v.retention, "none", "nothing invented for unsaved output");
    assert!(v.tail.is_none());
}

/// v3 → v4 → v5: an existing project keeps its row and gets the default
/// project settings (no manager, default policy); the orchestration and
/// support tables exist and re-opening is a no-op.
#[test]
fn v3_database_with_projects_is_migrated_to_v4() {
    let dir = tmpdir();
    let db = dir.join("agentdock.db");
    {
        let c = rusqlite::Connection::open(&db).unwrap();
        c.execute_batch(
            "CREATE TABLE schema_meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
             INSERT INTO schema_meta VALUES ('db_version','3');
             CREATE TABLE projects (id TEXT PRIMARY KEY, name TEXT NOT NULL, path TEXT NOT NULL, environment TEXT NOT NULL, wsl_distro TEXT, created_at TEXT NOT NULL);
             INSERT INTO projects VALUES ('p1', 'Old', '/tmp/old', 'windows', NULL, '2026-01-01T00:00:00+00:00');
             CREATE TABLE agent_assets (id TEXT PRIMARY KEY, kind TEXT NOT NULL, name TEXT NOT NULL, data TEXT NOT NULL, source_key TEXT, created_at TEXT NOT NULL, updated_at TEXT NOT NULL);
             CREATE TABLE session_notes (session_id TEXT PRIMARY KEY, data TEXT NOT NULL, updated_at TEXT NOT NULL);",
        )
        .unwrap();
    }
    for _ in 0..2 {
        let s = StorageManager::open(&db).unwrap();
        assert_eq!(s.db_version().unwrap(), agentdock_lib::storage::DB_VERSION);
        let p = s.list_projects().unwrap();
        assert_eq!(p.len(), 1);
        assert_eq!(p[0].name, "Old");
        assert_eq!(p[0].config.manager_placement_id, None);
        assert_eq!(p[0].config.default_runtime, "claude_code");
        assert_eq!(p[0].config.policy.max_concurrency, 2);
        for t in agentdock_lib::storage::DOC_TABLES {
            assert!(s.list_docs(t, Some("p1")).unwrap().is_empty());
        }
        s.put_doc("tasks", "t1", "p1", "{}").unwrap();
        assert_eq!(s.list_docs("tasks", Some("p1")).unwrap().len(), 1);
        assert!(s.put_doc("bogus", "x", "p1", "{}").is_err());
        s.delete_doc("tasks", "t1").unwrap();
    }
}

/// v4 → v5 (AI support tables): orchestration documents are untouched, the
/// support tables are empty and usable; re-opening is a no-op.
#[test]
fn v4_database_with_work_is_migrated_to_v5() {
    let dir = tmpdir();
    let db = dir.join("agentdock.db");
    {
        let s = StorageManager::open(&db).unwrap();
        s.put_doc("tasks", "t1", "p1", r#"{"id":"t1"}"#).unwrap();
        s.insert_doc_if_absent("deliveries", "result:r1", "p1", "{}")
            .unwrap();
        // Pretend this database was written by a v4 build.
        let c = rusqlite::Connection::open(&db).unwrap();
        c.execute_batch(
            "DROP TABLE diagnoses; DROP TABLE support_actions; DROP TABLE support_runs;
             UPDATE schema_meta SET value = '4' WHERE key = 'db_version';",
        )
        .unwrap();
    }
    for _ in 0..2 {
        let s = StorageManager::open(&db).unwrap();
        assert_eq!(s.db_version().unwrap(), agentdock_lib::storage::DB_VERSION);
        assert_eq!(s.list_docs("tasks", Some("p1")).unwrap().len(), 1);
        assert_eq!(s.list_deliveries("p1").unwrap().len(), 1);
        for t in ["diagnoses", "support_actions", "support_runs"] {
            assert!(s.list_docs(t, None).unwrap().is_empty() || t == "diagnoses");
        }
        s.put_doc("diagnoses", "d1", "p1", "{}").unwrap();
        assert_eq!(s.list_docs("diagnoses", Some("p1")).unwrap().len(), 1);
    }
}
