//! StorageManager: SQLite persistence.
//!
//! Raw events (`events`) and derived session state (`sessions`,
//! `state_transitions`) are kept in separate tables. Events are keyed by
//! `event_id`, so duplicate deliveries are ignored (`INSERT OR IGNORE`).
//! Raw terminal output is NOT stored by default; only an optional, masked and
//! size-capped tail is stored when the user enables it.

use std::path::Path;
use std::sync::Mutex;

use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::core::event::{AgentDockEvent, Confidence};
use crate::core::notify::Notification;
use crate::core::session::SessionSnapshot;
use crate::core::state::{SessionState, Transition};

#[derive(Debug, Error)]
pub enum StorageError {
    #[error("sqlite: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("serialization: {0}")]
    Json(#[from] serde_json::Error),
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
}

pub type Result<T> = std::result::Result<T, StorageError>;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Project {
    pub id: String,
    pub name: String,
    pub path: String,
    /// "windows" | "wsl"
    pub environment: String,
    pub wsl_distro: Option<String>,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct TransitionRecord {
    pub session_id: String,
    pub from_state: String,
    pub to_state: String,
    pub confidence: String,
    pub reason: String,
    pub event_id: Option<String>,
    pub at: String,
}

pub struct StorageManager {
    conn: Mutex<Connection>,
}

/// Event filter shared by query, export and deletion (`?1` session, `?2` project).
///
/// Project attribution: an event belongs to project P when its `project_id` is
/// P, or when it has no `project_id` and its session's snapshot belongs to P.
/// The second rule covers rows stored before `SessionManager::dispatch` filled
/// in the project (and any producer that omits it). An explicit `project_id` of
/// another project is never re-attributed. Events of sessions that belong to no
/// project (unregistered cwd) only match unfiltered queries.
const EVENT_FILTER: &str = "(?1 IS NULL OR session_id = ?1) AND (?2 IS NULL OR project_id = ?2
     OR (project_id IS NULL AND session_id IN (SELECT id FROM sessions WHERE project_id = ?2)))";

const MIGRATION_V1: &str = r#"
CREATE TABLE IF NOT EXISTS schema_meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS events (
    event_id TEXT PRIMARY KEY,
    schema_version TEXT NOT NULL,
    timestamp TEXT NOT NULL,
    host_id TEXT NOT NULL,
    project_id TEXT,
    session_id TEXT NOT NULL,
    parent_session_id TEXT,
    source TEXT NOT NULL,
    event_type TEXT NOT NULL,
    confidence TEXT NOT NULL,
    payload TEXT NOT NULL,
    received_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_events_session ON events(session_id, timestamp);
CREATE INDEX IF NOT EXISTS idx_events_project ON events(project_id, timestamp);
CREATE INDEX IF NOT EXISTS idx_events_time ON events(timestamp);
CREATE TABLE IF NOT EXISTS sessions (
    id TEXT PRIMARY KEY,
    data TEXT NOT NULL,
    state TEXT NOT NULL,
    project_id TEXT,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_sessions_project ON sessions(project_id);
CREATE TABLE IF NOT EXISTS state_transitions (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    session_id TEXT NOT NULL,
    from_state TEXT NOT NULL,
    to_state TEXT NOT NULL,
    confidence TEXT NOT NULL,
    reason TEXT NOT NULL,
    event_id TEXT,
    at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_transitions_session ON state_transitions(session_id, id);
CREATE TABLE IF NOT EXISTS projects (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    path TEXT NOT NULL,
    environment TEXT NOT NULL,
    wsl_distro TEXT,
    created_at TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS settings (key TEXT PRIMARY KEY, value TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS notifications (
    id TEXT PRIMARY KEY,
    kind TEXT NOT NULL,
    title TEXT NOT NULL,
    body TEXT NOT NULL,
    session_id TEXT,
    created_at TEXT NOT NULL,
    read INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS idx_notifications_time ON notifications(created_at);
CREATE TABLE IF NOT EXISTS output_tails (
    session_id TEXT PRIMARY KEY,
    text TEXT NOT NULL,
    saved_at TEXT NOT NULL
);
"#;

/// v2: agent asset library + session categories (backfilled by `migrate_v2`).
const MIGRATION_V2: &str = r#"
CREATE TABLE IF NOT EXISTS agent_assets (
    id TEXT PRIMARY KEY,
    kind TEXT NOT NULL,
    name TEXT NOT NULL,
    data TEXT NOT NULL,
    source_key TEXT,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);
CREATE UNIQUE INDEX IF NOT EXISTS idx_assets_source ON agent_assets(source_key) WHERE source_key IS NOT NULL;
CREATE INDEX IF NOT EXISTS idx_assets_name ON agent_assets(name);
"#;

/// v3: user-written session notes (goal, success criteria, verification
/// command, memo, tags, archived). Kept apart from the collected snapshot.
const MIGRATION_V3: &str = r#"
CREATE TABLE IF NOT EXISTS session_notes (
    session_id TEXT PRIMARY KEY,
    data TEXT NOT NULL,
    updated_at TEXT NOT NULL
);
"#;

pub const DB_VERSION: &str = "3";

impl StorageManager {
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let conn = Connection::open(path)?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        Self::init(conn)
    }

    pub fn open_in_memory() -> Result<Self> {
        Self::init(Connection::open_in_memory()?)
    }

    fn init(mut conn: Connection) -> Result<Self> {
        conn.execute_batch(MIGRATION_V1)?;
        conn.execute(
            "INSERT OR IGNORE INTO schema_meta(key, value) VALUES('db_version', '1')",
            [],
        )?;
        let version: String = conn.query_row(
            "SELECT value FROM schema_meta WHERE key='db_version'",
            [],
            |r| r.get(0),
        )?;
        let v = version.parse::<u32>().unwrap_or(1);
        if v < 2 {
            Self::migrate_v2(&mut conn)?;
        }
        if v < 3 {
            conn.execute_batch(MIGRATION_V3)?;
            conn.execute(
                "UPDATE schema_meta SET value = ?1 WHERE key = 'db_version'",
                params![DB_VERSION],
            )?;
        }
        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    /// v1 → v2 in one transaction: create the asset table and give every stored
    /// session its default category (`category_source = "auto"`). Rows that
    /// cannot be parsed are left untouched (still served as before).
    fn migrate_v2(conn: &mut Connection) -> Result<()> {
        let tx = conn.transaction()?;
        tx.execute_batch(MIGRATION_V2)?;
        let rows: Vec<(String, String)> = {
            let mut stmt = tx.prepare("SELECT id, data FROM sessions")?;
            let r = stmt
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            r
        };
        for (id, data) in rows {
            let Ok(mut snap) = serde_json::from_str::<SessionSnapshot>(&data) else {
                continue;
            };
            crate::core::category::apply(&mut snap);
            tx.execute(
                "UPDATE sessions SET data = ?2 WHERE id = ?1",
                params![id, serde_json::to_string(&snap)?],
            )?;
        }
        tx.execute(
            "UPDATE schema_meta SET value = '2' WHERE key = 'db_version'",
            [],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn get_notes(&self, session_id: &str) -> Result<Option<crate::core::review::SessionNotes>> {
        let c = self.conn.lock().unwrap();
        let data: Option<String> = c
            .query_row(
                "SELECT data FROM session_notes WHERE session_id = ?1",
                params![session_id],
                |r| r.get(0),
            )
            .optional()?;
        Ok(data.and_then(|d| serde_json::from_str(&d).ok()))
    }

    pub fn put_notes(&self, session_id: &str, n: &crate::core::review::SessionNotes) -> Result<()> {
        let c = self.conn.lock().unwrap();
        c.execute(
            "INSERT INTO session_notes(session_id, data, updated_at) VALUES (?1, ?2, ?3)
             ON CONFLICT(session_id) DO UPDATE SET data=excluded.data, updated_at=excluded.updated_at",
            params![session_id, serde_json::to_string(n)?, n.updated_at],
        )?;
        Ok(())
    }

    pub fn all_notes(&self) -> Result<Vec<(String, crate::core::review::SessionNotes)>> {
        let c = self.conn.lock().unwrap();
        let mut stmt = c.prepare("SELECT session_id, data FROM session_notes")?;
        let rows = stmt
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows
            .into_iter()
            .filter_map(|(id, d)| serde_json::from_str(&d).ok().map(|n| (id, n)))
            .collect())
    }

    /// The stored event plus when AgentDock received it.
    pub fn event_with_received(&self, event_id: &str) -> Result<Option<(AgentDockEvent, String)>> {
        let c = self.conn.lock().unwrap();
        Ok(c.query_row(
            "SELECT event_id, schema_version, timestamp, host_id, project_id, session_id, parent_session_id, source, event_type, confidence, payload, received_at FROM events WHERE event_id = ?1",
            params![event_id],
            |r| Ok((Self::row_to_event(r)?, r.get::<_, String>(11)?)),
        )
        .optional()?)
    }

    /// Agent library: insert or replace one asset (full JSON in `data`).
    pub fn put_asset(&self, a: &crate::assets::AgentAsset) -> Result<()> {
        let c = self.conn.lock().unwrap();
        c.execute(
            "INSERT INTO agent_assets(id, kind, name, data, source_key, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
             ON CONFLICT(id) DO UPDATE SET kind=excluded.kind, name=excluded.name, data=excluded.data,
               source_key=excluded.source_key, updated_at=excluded.updated_at",
            params![
                a.id,
                a.kind,
                a.name,
                serde_json::to_string(a)?,
                a.source_key(),
                a.created_at,
                a.updated_at
            ],
        )?;
        Ok(())
    }

    pub fn list_assets(&self) -> Result<Vec<crate::assets::AgentAsset>> {
        let c = self.conn.lock().unwrap();
        let mut stmt =
            c.prepare("SELECT data FROM agent_assets ORDER BY name COLLATE NOCASE, created_at")?;
        let rows = stmt
            .query_map([], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows
            .into_iter()
            .filter_map(|d| serde_json::from_str(&d).ok())
            .collect())
    }

    pub fn get_asset(&self, id: &str) -> Result<Option<crate::assets::AgentAsset>> {
        let c = self.conn.lock().unwrap();
        let data: Option<String> = c
            .query_row(
                "SELECT data FROM agent_assets WHERE id = ?1",
                params![id],
                |r| r.get(0),
            )
            .optional()?;
        Ok(data.and_then(|d| serde_json::from_str(&d).ok()))
    }

    pub fn find_asset_by_source(&self, key: &str) -> Result<Option<crate::assets::AgentAsset>> {
        let c = self.conn.lock().unwrap();
        let data: Option<String> = c
            .query_row(
                "SELECT data FROM agent_assets WHERE source_key = ?1",
                params![key],
                |r| r.get(0),
            )
            .optional()?;
        Ok(data.and_then(|d| serde_json::from_str(&d).ok()))
    }

    /// Removes the library entry only; source files are never touched.
    pub fn delete_asset(&self, id: &str) -> Result<bool> {
        let c = self.conn.lock().unwrap();
        Ok(c.execute("DELETE FROM agent_assets WHERE id = ?1", params![id])? > 0)
    }

    pub fn db_version(&self) -> Result<String> {
        let c = self.conn.lock().unwrap();
        Ok(c.query_row(
            "SELECT value FROM schema_meta WHERE key='db_version'",
            [],
            |r| r.get(0),
        )?)
    }

    /// Returns `true` if inserted, `false` if the event_id already existed.
    ///
    /// The payload is always stored masked (`security::mask_json`), whoever calls
    /// this; `SessionManager::dispatch` masks earlier as well so the bus and the
    /// metadata never see the raw values either.
    pub fn insert_event(&self, ev: &AgentDockEvent) -> Result<bool> {
        let mut payload = ev.payload.clone();
        crate::security::mask_json(&mut payload);
        let payload = serde_json::to_string(&payload)?;
        let c = self.conn.lock().unwrap();
        let n = c.execute(
            "INSERT OR IGNORE INTO events(event_id, schema_version, timestamp, host_id, project_id, session_id, parent_session_id, source, event_type, confidence, payload, received_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
            params![
                ev.event_id,
                ev.schema_version,
                ev.timestamp,
                ev.host_id,
                ev.project_id,
                ev.session_id,
                ev.parent_session_id,
                ev.source,
                ev.event_type,
                ev.confidence.as_str(),
                payload,
                crate::core::event::now_rfc3339(),
            ],
        )?;
        Ok(n == 1)
    }

    fn row_to_event(r: &rusqlite::Row) -> rusqlite::Result<AgentDockEvent> {
        let confidence: String = r.get(9)?;
        let payload: String = r.get(10)?;
        Ok(AgentDockEvent {
            event_id: r.get(0)?,
            schema_version: r.get(1)?,
            timestamp: r.get(2)?,
            host_id: r.get(3)?,
            project_id: r.get(4)?,
            session_id: r.get(5)?,
            parent_session_id: r.get(6)?,
            source: r.get(7)?,
            event_type: r.get(8)?,
            confidence: match confidence.as_str() {
                "observed" => Confidence::Observed,
                "inferred" => Confidence::Inferred,
                _ => Confidence::Unknown,
            },
            // Masked again on read: rows written before payload masking existed
            // (or by another tool) never leave storage unmasked through queries
            // or exports. The raw row itself is not rewritten.
            payload: {
                let mut v = serde_json::from_str(&payload).unwrap_or(serde_json::Value::Null);
                crate::security::mask_json(&mut v);
                v
            },
        })
    }

    /// Most recent events first. Filters are optional.
    pub fn list_events(
        &self,
        session_id: Option<&str>,
        project_id: Option<&str>,
        limit: u32,
    ) -> Result<Vec<AgentDockEvent>> {
        let c = self.conn.lock().unwrap();
        let mut stmt = c.prepare(&format!(
            "SELECT event_id, schema_version, timestamp, host_id, project_id, session_id, parent_session_id, source, event_type, confidence, payload
             FROM events WHERE {EVENT_FILTER}
             ORDER BY timestamp DESC, rowid DESC LIMIT ?3"
        ))?;
        let rows = stmt
            .query_map(params![session_id, project_id, limit], Self::row_to_event)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    pub fn count_events(&self, session_id: Option<&str>) -> Result<i64> {
        let c = self.conn.lock().unwrap();
        Ok(c.query_row(
            "SELECT COUNT(*) FROM events WHERE (?1 IS NULL OR session_id = ?1)",
            params![session_id],
            |r| r.get(0),
        )?)
    }

    pub fn upsert_session(&self, s: &SessionSnapshot) -> Result<()> {
        let c = self.conn.lock().unwrap();
        c.execute(
            "INSERT INTO sessions(id, data, state, project_id, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(id) DO UPDATE SET data=excluded.data, state=excluded.state, project_id=excluded.project_id, updated_at=excluded.updated_at",
            params![
                s.id,
                serde_json::to_string(s)?,
                s.state.as_str(),
                s.project_id,
                s.created_at,
                crate::core::event::now_rfc3339()
            ],
        )?;
        Ok(())
    }

    pub fn list_sessions(&self, limit: u32) -> Result<Vec<SessionSnapshot>> {
        let c = self.conn.lock().unwrap();
        let mut stmt = c.prepare("SELECT data FROM sessions ORDER BY created_at DESC LIMIT ?1")?;
        let rows = stmt
            .query_map(params![limit], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows
            .into_iter()
            .filter_map(|d| serde_json::from_str::<SessionSnapshot>(&d).ok())
            .map(|mut s| {
                crate::core::category::apply(&mut s);
                s
            })
            .collect())
    }

    pub fn get_session(&self, id: &str) -> Result<Option<SessionSnapshot>> {
        let c = self.conn.lock().unwrap();
        let data: Option<String> = c
            .query_row(
                "SELECT data FROM sessions WHERE id = ?1",
                params![id],
                |r| r.get(0),
            )
            .optional()?;
        Ok(data
            .and_then(|d| serde_json::from_str::<SessionSnapshot>(&d).ok())
            .map(|mut s| {
                crate::core::category::apply(&mut s);
                s
            }))
    }

    pub fn delete_session(&self, id: &str) -> Result<()> {
        let c = self.conn.lock().unwrap();
        c.execute("DELETE FROM sessions WHERE id = ?1", params![id])?;
        c.execute(
            "DELETE FROM session_notes WHERE session_id = ?1",
            params![id],
        )?;
        c.execute(
            "DELETE FROM output_tails WHERE session_id = ?1",
            params![id],
        )?;
        Ok(())
    }

    pub fn insert_transition(&self, t: &Transition) -> Result<()> {
        let c = self.conn.lock().unwrap();
        c.execute(
            "INSERT INTO state_transitions(session_id, from_state, to_state, confidence, reason, event_id, at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                t.session_id,
                t.from.as_str(),
                t.to.as_str(),
                t.confidence.as_str(),
                t.reason,
                t.event_id,
                crate::core::event::now_rfc3339()
            ],
        )?;
        Ok(())
    }

    pub fn list_transitions(&self, session_id: &str) -> Result<Vec<TransitionRecord>> {
        let c = self.conn.lock().unwrap();
        let mut stmt = c.prepare(
            "SELECT session_id, from_state, to_state, confidence, reason, event_id, at FROM state_transitions WHERE session_id = ?1 ORDER BY id ASC",
        )?;
        let rows = stmt
            .query_map(params![session_id], |r| {
                Ok(TransitionRecord {
                    session_id: r.get(0)?,
                    from_state: r.get(1)?,
                    to_state: r.get(2)?,
                    confidence: r.get(3)?,
                    reason: r.get(4)?,
                    event_id: r.get(5)?,
                    at: r.get(6)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// Sessions left non-terminal by a previous run can no longer be observed:
    /// mark them DISCONNECTED (honest status) and return them.
    pub fn mark_orphans_disconnected(&self) -> Result<Vec<SessionSnapshot>> {
        let all = self.list_sessions(10_000)?;
        let mut changed = Vec::new();
        for mut s in all {
            if !s.state.is_terminal() && s.state != SessionState::Disconnected {
                s.state = SessionState::Disconnected;
                s.confidence = Confidence::Observed;
                s.state_reason = "AgentDock restarted; process is no longer managed".into();
                s.live = false;
                self.upsert_session(&s)?;
                changed.push(s);
            }
        }
        Ok(changed)
    }

    pub fn save_output_tail(&self, session_id: &str, text: &str) -> Result<()> {
        let c = self.conn.lock().unwrap();
        c.execute(
            "INSERT INTO output_tails(session_id, text, saved_at) VALUES (?1, ?2, ?3)
             ON CONFLICT(session_id) DO UPDATE SET text=excluded.text, saved_at=excluded.saved_at",
            params![session_id, text, crate::core::event::now_rfc3339()],
        )?;
        Ok(())
    }

    pub fn get_output_tail(&self, session_id: &str) -> Result<Option<String>> {
        let c = self.conn.lock().unwrap();
        Ok(c.query_row(
            "SELECT text FROM output_tails WHERE session_id = ?1",
            params![session_id],
            |r| r.get(0),
        )
        .optional()?)
    }

    /// Delete events older than `days`. Returns number of deleted rows.
    pub fn prune_events(&self, days: i64) -> Result<usize> {
        let cutoff = (chrono::Local::now() - chrono::Duration::days(days))
            .to_rfc3339_opts(chrono::SecondsFormat::Micros, false);
        let c = self.conn.lock().unwrap();
        // Timestamps from different offsets are compared via julianday().
        Ok(c.execute(
            "DELETE FROM events WHERE julianday(timestamp) < julianday(?1)",
            params![cutoff],
        )?)
    }

    // ---- notifications ----

    pub fn insert_notification(&self, n: &Notification) -> Result<()> {
        let c = self.conn.lock().unwrap();
        c.execute(
            "INSERT OR IGNORE INTO notifications(id, kind, title, body, session_id, created_at, read) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![n.id, n.kind, n.title, n.body, n.session_id, n.created_at, n.read as i64],
        )?;
        // Bounded history.
        c.execute(
            "DELETE FROM notifications WHERE id NOT IN (SELECT id FROM notifications ORDER BY created_at DESC LIMIT 1000)",
            [],
        )?;
        Ok(())
    }

    pub fn list_notifications(&self, limit: u32) -> Result<Vec<Notification>> {
        let c = self.conn.lock().unwrap();
        let mut stmt = c.prepare(
            "SELECT id, kind, title, body, session_id, created_at, read FROM notifications ORDER BY created_at DESC LIMIT ?1",
        )?;
        let rows = stmt
            .query_map(params![limit], |r| {
                Ok(Notification {
                    id: r.get(0)?,
                    kind: r.get(1)?,
                    title: r.get(2)?,
                    body: r.get(3)?,
                    session_id: r.get(4)?,
                    created_at: r.get(5)?,
                    read: r.get::<_, i64>(6)? != 0,
                    toast: false,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// Mark the given notifications (or all when `ids` is None) as read.
    pub fn mark_notifications_read(&self, ids: Option<&[String]>) -> Result<usize> {
        let c = self.conn.lock().unwrap();
        Ok(match ids {
            None => c.execute("UPDATE notifications SET read = 1 WHERE read = 0", [])?,
            Some(ids) => {
                let mut n = 0;
                for id in ids {
                    n += c.execute(
                        "UPDATE notifications SET read = 1 WHERE id = ?1",
                        params![id],
                    )?;
                }
                n
            }
        })
    }

    pub fn clear_notifications(&self) -> Result<usize> {
        let c = self.conn.lock().unwrap();
        Ok(c.execute("DELETE FROM notifications", [])?)
    }

    /// Delete events (and recorded state transitions) of one session, of one
    /// project, or everything when both filters are None (log deletion, PRD 8.3).
    /// Returns the number of deleted events.
    pub fn delete_events(
        &self,
        session_id: Option<&str>,
        project_id: Option<&str>,
    ) -> Result<usize> {
        let mut c = self.conn.lock().unwrap();
        let tx = c.transaction()?;
        // Transitions have no project column: delete those of the sessions that
        // belong to the project (by snapshot or by explicitly attributed events).
        // Evaluated before the events are deleted.
        tx.execute(
            "DELETE FROM state_transitions WHERE (?1 IS NULL OR session_id = ?1)
               AND (?2 IS NULL OR session_id IN (SELECT DISTINCT session_id FROM events WHERE project_id = ?2)
                               OR session_id IN (SELECT id FROM sessions WHERE project_id = ?2))",
            params![session_id, project_id],
        )?;
        let n = tx.execute(
            &format!("DELETE FROM events WHERE {EVENT_FILTER}"),
            params![session_id, project_id],
        )?;
        tx.commit()?;
        Ok(n)
    }

    /// Write matching events as JSONL (oldest first) — each line is a valid
    /// AgentDock Event v1 object. Returns the number of lines written.
    pub fn export_events_jsonl(
        &self,
        session_id: Option<&str>,
        project_id: Option<&str>,
        out: &mut dyn std::io::Write,
    ) -> Result<usize> {
        let c = self.conn.lock().unwrap();
        let mut stmt = c.prepare(&format!(
            "SELECT event_id, schema_version, timestamp, host_id, project_id, session_id, parent_session_id, source, event_type, confidence, payload
             FROM events WHERE {EVENT_FILTER}
             ORDER BY timestamp ASC, rowid ASC"
        ))?;
        let mut rows = stmt.query(params![session_id, project_id])?;
        let mut n = 0;
        while let Some(r) = rows.next()? {
            let ev = Self::row_to_event(r)?;
            let line = serde_json::to_string(&ev)?;
            out.write_all(line.as_bytes())?;
            out.write_all(b"\n")?;
            n += 1;
        }
        Ok(n)
    }

    // ---- projects ----

    pub fn insert_project(&self, p: &Project) -> Result<()> {
        let c = self.conn.lock().unwrap();
        c.execute(
            "INSERT INTO projects(id, name, path, environment, wsl_distro, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![p.id, p.name, p.path, p.environment, p.wsl_distro, p.created_at],
        )?;
        Ok(())
    }

    pub fn list_projects(&self) -> Result<Vec<Project>> {
        let c = self.conn.lock().unwrap();
        let mut stmt = c.prepare(
            "SELECT id, name, path, environment, wsl_distro, created_at FROM projects ORDER BY created_at ASC",
        )?;
        let rows = stmt
            .query_map([], |r| {
                Ok(Project {
                    id: r.get(0)?,
                    name: r.get(1)?,
                    path: r.get(2)?,
                    environment: r.get(3)?,
                    wsl_distro: r.get(4)?,
                    created_at: r.get(5)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// Unregister only — never touches the folder on disk.
    pub fn delete_project(&self, id: &str) -> Result<bool> {
        let c = self.conn.lock().unwrap();
        Ok(c.execute("DELETE FROM projects WHERE id = ?1", params![id])? == 1)
    }

    // ---- settings ----

    pub fn get_setting(&self, key: &str) -> Result<Option<String>> {
        let c = self.conn.lock().unwrap();
        Ok(c.query_row(
            "SELECT value FROM settings WHERE key = ?1",
            params![key],
            |r| r.get(0),
        )
        .optional()?)
    }

    pub fn set_setting(&self, key: &str, value: &str) -> Result<()> {
        let c = self.conn.lock().unwrap();
        c.execute(
            "INSERT INTO settings(key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value=excluded.value",
            params![key, value],
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::event::{sources, types};
    use serde_json::json;

    #[test]
    fn events_dedup_and_query() {
        let s = StorageManager::open_in_memory().unwrap();
        assert_eq!(s.db_version().unwrap(), DB_VERSION);
        let ev = AgentDockEvent::new(
            "h",
            None,
            "s1",
            sources::CORE,
            types::PROCESS_STARTED,
            Confidence::Observed,
            json!({"pid": 1}),
        );
        assert!(s.insert_event(&ev).unwrap());
        assert!(!s.insert_event(&ev).unwrap(), "duplicate must be ignored");
        let ev2 = AgentDockEvent::new(
            "h",
            None,
            "s2",
            sources::CORE,
            types::PROCESS_STARTED,
            Confidence::Observed,
            json!({}),
        );
        s.insert_event(&ev2).unwrap();
        assert_eq!(s.count_events(None).unwrap(), 2);
        let only = s.list_events(Some("s1"), None, 10).unwrap();
        assert_eq!(only.len(), 1);
        assert_eq!(only[0], ev);
    }

    #[test]
    fn export_and_delete_events() {
        let s = StorageManager::open_in_memory().unwrap();
        let mk = |sid: &str, pid: Option<&str>| {
            AgentDockEvent::new(
                "h",
                pid.map(str::to_string),
                sid,
                "agentdock_core",
                "session.started",
                Confidence::Observed,
                serde_json::json!({"token": "x"}),
            )
        };
        for (sid, pid) in [
            ("a", Some("p1")),
            ("a", Some("p1")),
            ("b", Some("p2")),
            ("c", None),
        ] {
            s.insert_event(&mk(sid, pid)).unwrap();
        }
        let mut buf = Vec::new();
        assert_eq!(
            s.export_events_jsonl(None, Some("p1"), &mut buf).unwrap(),
            2
        );
        let text = String::from_utf8(buf).unwrap();
        for line in text.lines() {
            AgentDockEvent::from_json(line).expect("exported line is a valid v1 event");
        }
        let mut all = Vec::new();
        assert_eq!(s.export_events_jsonl(None, None, &mut all).unwrap(), 4);
        assert_eq!(s.delete_events(Some("b"), None).unwrap(), 1);
        assert_eq!(s.delete_events(None, Some("p1")).unwrap(), 2);
        assert_eq!(s.count_events(None).unwrap(), 1);
        assert_eq!(s.delete_events(None, None).unwrap(), 1);
        assert_eq!(s.count_events(None).unwrap(), 0);
    }

    #[test]
    fn payload_secrets_never_stored_or_returned_raw() {
        let s = StorageManager::open_in_memory().unwrap();
        let ev = AgentDockEvent::new(
            "h",
            None,
            "s",
            sources::CLAUDE_HOOK,
            types::AGENT_TOOL_STARTED,
            Confidence::Observed,
            json!({"summary": "Bash: curl -H 'Authorization: Bearer abcdefghijklmnop.qrstu'",
                   "tool_input": {"password": "hunter2", "env": ["GITHUB_TOKEN=ghp_abcdefghijklmnopqrstuvwxyz1234"]},
                   "exit_code": 0, "ok": true}),
        );
        s.insert_event(&ev).unwrap();
        // A row written before masking existed (raw secret in the DB file).
        let legacy = AgentDockEvent::new(
            "h",
            None,
            "s",
            sources::CORE,
            types::SESSION_STARTED,
            Confidence::Observed,
            json!({"api_key": "legacy-raw-value"}),
        );
        {
            let c = s.conn.lock().unwrap();
            c.execute(
                "INSERT INTO events(event_id, schema_version, timestamp, host_id, project_id, session_id, parent_session_id, source, event_type, confidence, payload, received_at)
                 VALUES (?1, '1.0', ?2, 'h', NULL, 's', NULL, 'agentdock_core', 'session.started', 'observed', ?3, ?2)",
                params![legacy.event_id, legacy.timestamp, legacy.payload.to_string()],
            )
            .unwrap();
        }
        let raw_rows: Vec<String> = {
            let c = s.conn.lock().unwrap();
            let mut st = c
                .prepare("SELECT payload FROM events WHERE event_id = ?1")
                .unwrap();
            st.query_map(params![ev.event_id], |r| r.get(0))
                .unwrap()
                .collect::<rusqlite::Result<_>>()
                .unwrap()
        };
        let secrets = ["abcdefghijklmnop", "hunter2", "ghp_abc", "legacy-raw-value"];
        for raw in &raw_rows {
            for sec in secrets {
                assert!(!raw.contains(sec), "SQLite row leaked {sec}: {raw}");
            }
            let v: serde_json::Value = serde_json::from_str(raw).unwrap();
            assert_eq!(v["exit_code"], 0);
            assert_eq!(v["ok"], true);
        }
        let listed = serde_json::to_string(&s.list_events(Some("s"), None, 10).unwrap()).unwrap();
        let mut buf = Vec::new();
        assert_eq!(s.export_events_jsonl(None, None, &mut buf).unwrap(), 2);
        let exported = String::from_utf8(buf).unwrap();
        for out in [&listed, &exported] {
            for sec in secrets {
                assert!(!out.contains(sec), "query/export leaked {sec}: {out}");
            }
        }
        for line in exported.lines() {
            AgentDockEvent::from_json(line)
                .unwrap()
                .validate()
                .expect("masked export is still a valid v1 event");
        }
        // The legacy row is masked on read but not rewritten or deleted.
        assert_eq!(s.count_events(None).unwrap(), 2);
    }

    #[test]
    fn prune_old_events() {
        let s = StorageManager::open_in_memory().unwrap();
        let mut old = AgentDockEvent::new(
            "h",
            None,
            "s",
            sources::CORE,
            types::PROCESS_STARTED,
            Confidence::Observed,
            json!({}),
        );
        old.timestamp = "2020-01-01T00:00:00+09:00".into();
        s.insert_event(&old).unwrap();
        let fresh = AgentDockEvent::new(
            "h",
            None,
            "s",
            sources::CORE,
            types::PROCESS_EXITED,
            Confidence::Observed,
            json!({}),
        );
        s.insert_event(&fresh).unwrap();
        assert_eq!(s.prune_events(30).unwrap(), 1);
        assert_eq!(s.count_events(None).unwrap(), 1);
    }

    #[test]
    fn projects_and_settings() {
        let s = StorageManager::open_in_memory().unwrap();
        let p = Project {
            id: "p1".into(),
            name: "Demo".into(),
            path: "C:\\demo".into(),
            environment: "windows".into(),
            wsl_distro: None,
            created_at: crate::core::event::now_rfc3339(),
        };
        s.insert_project(&p).unwrap();
        assert_eq!(s.list_projects().unwrap(), vec![p]);
        assert!(s.delete_project("p1").unwrap());
        assert!(s.list_projects().unwrap().is_empty());
        assert_eq!(s.get_setting("x").unwrap(), None);
        s.set_setting("x", "1").unwrap();
        s.set_setting("x", "2").unwrap();
        assert_eq!(s.get_setting("x").unwrap().as_deref(), Some("2"));
    }
}
