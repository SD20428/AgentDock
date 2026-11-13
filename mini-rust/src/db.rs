//! SQLite 저장소.
//!
//! 파일 위치: ~/.agentdock-mini/data.db
//! 환경변수 AGENTDOCK_MINI_HOME 으로 폴더를 바꿀 수 있다(테스트는 임시 폴더를 쓴다).
//! 스키마는 Python 버전과 똑같아서 두 버전이 같은 DB 파일을 함께 쓸 수 있다.
//!
//! 여러 스레드(실행 중인 작업마다 하나)가 같은 연결을 쓰므로 모든 작업을 잠금(Mutex) 안에서 한다.
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use rusqlite::types::Value;
use rusqlite::{Connection, OptionalExtension, Row, params, params_from_iter};

use crate::error::{Error, Result};
use crate::util::now;

/// 작업 상태 (DB 값, 화면 이름)
pub const STATUS_LABELS: &[(&str, &str)] = &[
    ("queued", "대기"),
    ("running", "실행 중"),
    ("done", "완료"),
    ("failed", "실패"),
    ("cancelled", "취소"),
    ("merged", "병합됨"),
    ("rejected", "거부됨"), // 관리 AI 검토에서 거부(브랜치는 남김)
    ("conflict", "충돌"),   // 충돌 해결 실패, 사용자 확인 필요(브랜치는 남김)
];
/// 전체 작업(run) 상태: planning → running → reviewing → merging → done | needs_user | failed
pub const RUN_STATUS_LABELS: &[(&str, &str)] = &[
    ("planning", "분할 중"),
    ("running", "실행 중"),
    ("reviewing", "검토 중"),
    ("merging", "병합 중"),
    ("done", "완료"),
    ("needs_user", "사용자 확인 필요"),
    ("failed", "실패"),
];
pub const AGENTS: &[&str] = &["claude", "codex", "shell", "mock"];
pub const DEFAULT_TIMEOUT: f64 = 600.0; // 초

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS projects (
    id          INTEGER PRIMARY KEY AUTOINCREMENT,
    name        TEXT NOT NULL UNIQUE,
    path        TEXT NOT NULL,
    base_branch TEXT NOT NULL,
    created_at  REAL NOT NULL
);
CREATE TABLE IF NOT EXISTS runs (
    id          INTEGER PRIMARY KEY AUTOINCREMENT,
    project_id  INTEGER NOT NULL REFERENCES projects(id),
    goal        TEXT NOT NULL,             -- 사용자가 입력한 전체 작업
    manager     TEXT NOT NULL,             -- 관리 AI 종류(mock/claude/codex)
    status      TEXT NOT NULL DEFAULT 'planning',
    created_at  REAL NOT NULL,
    ended_at    REAL,
    note        TEXT                       -- 실패 이유나 요약
);
CREATE TABLE IF NOT EXISTS tasks (
    id                INTEGER PRIMARY KEY AUTOINCREMENT,
    project_id        INTEGER NOT NULL REFERENCES projects(id),
    title             TEXT NOT NULL,
    agent             TEXT NOT NULL,
    prompt_or_command TEXT NOT NULL,
    status            TEXT NOT NULL DEFAULT 'queued',
    branch            TEXT,
    worktree_path     TEXT,
    exit_code         INTEGER,
    reason            TEXT,            -- 실패/취소 이유
    timeout           REAL NOT NULL DEFAULT 600,
    pid               INTEGER,         -- 실행 중인 agentrun 의 PID (취소용)
    created_at        REAL NOT NULL,
    started_at        REAL,
    ended_at          REAL,
    run_id            INTEGER REFERENCES runs(id),  -- 관리 AI 가 나눈 하위 작업이면 run, 단독 작업은 NULL
    merge_order       INTEGER,         -- run 안에서 병합할 순서
    review_note       TEXT,            -- 관리 AI 검토 결과
    merge_note        TEXT             -- 병합·충돌 결과
);
CREATE TABLE IF NOT EXISTS logs (
    task_id INTEGER NOT NULL REFERENCES tasks(id),
    seq     INTEGER NOT NULL,
    ts      REAL NOT NULL,
    stream  TEXT NOT NULL,             -- stdout / stderr / system
    line    TEXT NOT NULL,
    PRIMARY KEY (task_id, seq)
);
";

/// 예전 DB 파일(위 열이 없던 시절)에 더할 열. 이미 있으면 건너뛴다.
const MIGRATIONS: &[(&str, &[(&str, &str)])] = &[(
    "tasks",
    &[
        ("run_id", "INTEGER REFERENCES runs(id)"),
        ("merge_order", "INTEGER"),
        ("review_note", "TEXT"),
        ("merge_note", "TEXT"),
    ],
)];

/// 'running' → '실행 중'. 모르는 값은 그대로.
pub fn status_label(status: &str) -> String {
    label_of(STATUS_LABELS, status)
}

pub fn run_status_label(status: &str) -> String {
    label_of(RUN_STATUS_LABELS, status)
}

fn label_of(table: &[(&str, &str)], key: &str) -> String {
    table.iter().find(|(k, _)| *k == key).map(|(_, v)| v.to_string()).unwrap_or_else(|| key.to_string())
}

/// 데이터 폴더. 없으면 만든다.
pub fn home_dir() -> PathBuf {
    let path = match std::env::var("AGENTDOCK_MINI_HOME") {
        Ok(p) if !p.is_empty() => expand_tilde(&p),
        _ => expand_tilde("~/.agentdock-mini"),
    };
    let _ = std::fs::create_dir_all(&path);
    path
}

pub fn expand_tilde(p: &str) -> PathBuf {
    if (p == "~" || p.starts_with("~/"))
        && let Some(home) = std::env::var_os("HOME")
    {
        return PathBuf::from(home).join(p.trim_start_matches('~').trim_start_matches('/'));
    }
    PathBuf::from(p)
}

/// 작업 번호 3 → 't3'
pub fn task_label(task_id: i64) -> String {
    format!("t{task_id}")
}

/// 't3' 또는 '3' → 3
pub fn parse_task_id(text: &str) -> Result<i64> {
    let t = text.trim();
    let digits = t.strip_prefix(['t', 'T']).unwrap_or(t);
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return Err(Error::Value(format!("작업 ID 형식이 아닙니다: '{digits}' (예: t3)")));
    }
    digits.parse().map_err(|_| Error::Value(format!("작업 ID 형식이 아닙니다: '{digits}' (예: t3)")))
}

#[derive(Debug, Clone, PartialEq)]
pub struct Project {
    pub id: i64,
    pub name: String,
    pub path: String,
    pub base_branch: String,
    pub created_at: f64,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Task {
    pub id: i64,
    pub project_id: i64,
    pub title: String,
    pub agent: String,
    pub prompt_or_command: String,
    pub status: String,
    pub branch: Option<String>,
    pub worktree_path: Option<String>,
    pub exit_code: Option<i64>,
    pub reason: Option<String>,
    pub timeout: f64,
    pub pid: Option<i64>,
    pub created_at: f64,
    pub started_at: Option<f64>,
    pub ended_at: Option<f64>,
    pub run_id: Option<i64>,
    pub merge_order: Option<i64>,
    pub review_note: Option<String>,
    pub merge_note: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Run {
    pub id: i64,
    pub project_id: i64,
    pub goal: String,
    pub manager: String,
    pub status: String,
    pub created_at: f64,
    pub ended_at: Option<f64>,
    pub note: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct LogRow {
    pub task_id: i64,
    pub seq: i64,
    pub ts: f64,
    pub stream: String,
    pub line: String,
}

/// list_tasks 의 run 거르기
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum RunFilter {
    /// 거르지 않음
    Any,
    /// 단독 작업(task add 로 만든 것)만
    Standalone,
    /// 그 run 의 하위 작업만(병합 순서대로)
    Run(i64),
}

/// update_task / update_run 에 넘기는 (열 이름, 값) 목록
pub type Fields = Vec<(&'static str, Value)>;

/// update_task 에 넣을 수 있는 값
pub trait IntoSql {
    fn into_sql(self) -> Value;
}

impl IntoSql for Value {
    fn into_sql(self) -> Value {
        self
    }
}
impl IntoSql for &str {
    fn into_sql(self) -> Value {
        Value::Text(self.to_string())
    }
}
impl IntoSql for String {
    fn into_sql(self) -> Value {
        Value::Text(self)
    }
}
impl IntoSql for i64 {
    fn into_sql(self) -> Value {
        Value::Integer(self)
    }
}
impl IntoSql for f64 {
    fn into_sql(self) -> Value {
        Value::Real(self)
    }
}
impl<T: IntoSql> IntoSql for Option<T> {
    fn into_sql(self) -> Value {
        self.map(IntoSql::into_sql).unwrap_or(Value::Null)
    }
}

/// 값 만들기 도우미: f("status", "done"), f("pid", Value::Null) ...
pub fn f(col: &'static str, v: impl IntoSql) -> (&'static str, Value) {
    (col, v.into_sql())
}

fn project_from(r: &Row) -> rusqlite::Result<Project> {
    Ok(Project {
        id: r.get("id")?,
        name: r.get("name")?,
        path: r.get("path")?,
        base_branch: r.get("base_branch")?,
        created_at: r.get("created_at")?,
    })
}

fn task_from(r: &Row) -> rusqlite::Result<Task> {
    Ok(Task {
        id: r.get("id")?,
        project_id: r.get("project_id")?,
        title: r.get("title")?,
        agent: r.get("agent")?,
        prompt_or_command: r.get("prompt_or_command")?,
        status: r.get("status")?,
        branch: r.get("branch")?,
        worktree_path: r.get("worktree_path")?,
        exit_code: r.get("exit_code")?,
        reason: r.get("reason")?,
        timeout: r.get("timeout")?,
        pid: r.get("pid")?,
        created_at: r.get("created_at")?,
        started_at: r.get("started_at")?,
        ended_at: r.get("ended_at")?,
        run_id: r.get("run_id")?,
        merge_order: r.get("merge_order")?,
        review_note: r.get("review_note")?,
        merge_note: r.get("merge_note")?,
    })
}

fn run_from(r: &Row) -> rusqlite::Result<Run> {
    Ok(Run {
        id: r.get("id")?,
        project_id: r.get("project_id")?,
        goal: r.get("goal")?,
        manager: r.get("manager")?,
        status: r.get("status")?,
        created_at: r.get("created_at")?,
        ended_at: r.get("ended_at")?,
        note: r.get("note")?,
    })
}

pub struct Database {
    pub path: PathBuf,
    conn: Mutex<Connection>,
}

impl Database {
    /// 기본 위치(home_dir()/data.db)의 DB를 연다.
    pub fn open_default() -> Result<Database> {
        Database::open(&home_dir().join("data.db"))
    }

    pub fn open(path: &Path) -> Result<Database> {
        let conn = Connection::open(path)?;
        conn.busy_timeout(std::time::Duration::from_secs(10))?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        // WAL 에서는 NORMAL 이어도 DB 가 깨지지 않는다(전원이 꺼지면 마지막 몇 줄만 잃을 수 있음).
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        conn.execute_batch(SCHEMA)?;
        let db = Database { path: path.to_path_buf(), conn: Mutex::new(conn) };
        db.migrate()?;
        Ok(db)
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Connection> {
        // 다른 스레드가 잠금을 쥔 채 패닉해도 DB 는 계속 쓴다.
        self.conn.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// 예전 스키마로 만든 DB 파일에 빠진 열을 ALTER TABLE 로 더한다(기존 행은 그대로).
    fn migrate(&self) -> Result<()> {
        let conn = self.lock();
        for (table, columns) in MIGRATIONS {
            let mut stmt = conn.prepare(&format!("PRAGMA table_info({table})"))?;
            let have: Vec<String> = stmt.query_map([], |r| r.get::<_, String>(1))?.collect::<rusqlite::Result<_>>()?;
            for (name, decl) in *columns {
                if !have.iter().any(|h| h == name) {
                    conn.execute(&format!("ALTER TABLE {table} ADD COLUMN {name} {decl}"), [])?;
                }
            }
        }
        conn.execute("CREATE INDEX IF NOT EXISTS tasks_run ON tasks(run_id)", [])?;
        Ok(())
    }

    // ---------- 프로젝트 ----------

    pub fn add_project(&self, name: &str, path: &str, base_branch: &str) -> Result<i64> {
        let conn = self.lock();
        conn.execute(
            "INSERT INTO projects (name, path, base_branch, created_at) VALUES (?, ?, ?, ?)",
            params![name, path, base_branch, now()],
        )?;
        Ok(conn.last_insert_rowid())
    }

    pub fn list_projects(&self) -> Result<Vec<Project>> {
        let conn = self.lock();
        let mut stmt = conn.prepare("SELECT * FROM projects ORDER BY id")?;
        let rows = stmt.query_map([], project_from)?.collect::<rusqlite::Result<_>>()?;
        Ok(rows)
    }

    /// 이름 또는 숫자 ID로 프로젝트를 찾는다. 없으면 None.
    pub fn get_project(&self, key: &str) -> Result<Option<Project>> {
        let conn = self.lock();
        let p = conn.query_row("SELECT * FROM projects WHERE name = ?", [key], project_from).optional()?;
        if p.is_some() {
            return Ok(p);
        }
        if !key.is_empty()
            && key.bytes().all(|b| b.is_ascii_digit())
            && let Ok(id) = key.parse::<i64>()
        {
            return Ok(conn.query_row("SELECT * FROM projects WHERE id = ?", [id], project_from).optional()?);
        }
        Ok(None)
    }

    pub fn get_project_by_id(&self, id: i64) -> Result<Option<Project>> {
        let conn = self.lock();
        Ok(conn.query_row("SELECT * FROM projects WHERE id = ?", [id], project_from).optional()?)
    }

    // ---------- 작업 ----------

    #[allow(clippy::too_many_arguments)]
    pub fn add_task(
        &self,
        project_id: i64,
        title: &str,
        agent: &str,
        prompt_or_command: &str,
        timeout: f64,
        run_id: Option<i64>,
        merge_order: Option<i64>,
    ) -> Result<i64> {
        if !AGENTS.contains(&agent) {
            return Err(Error::Value(format!("알 수 없는 에이전트: {agent} (가능: {})", AGENTS.join(", "))));
        }
        let conn = self.lock();
        conn.execute(
            "INSERT INTO tasks (project_id, title, agent, prompt_or_command, timeout, created_at, run_id, merge_order)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
            params![project_id, title, agent, prompt_or_command, timeout, now(), run_id, merge_order],
        )?;
        Ok(conn.last_insert_rowid())
    }

    pub fn get_task(&self, task_id: i64) -> Result<Option<Task>> {
        let conn = self.lock();
        Ok(conn.query_row("SELECT * FROM tasks WHERE id = ?", [task_id], task_from).optional()?)
    }

    pub fn list_tasks(&self, project_id: Option<i64>, status: Option<&str>, run: RunFilter) -> Result<Vec<Task>> {
        let mut sql = String::from("SELECT * FROM tasks WHERE 1=1");
        let mut args: Vec<Value> = Vec::new();
        if let Some(p) = project_id {
            sql.push_str(" AND project_id = ?");
            args.push(p.into());
        }
        if let Some(s) = status {
            sql.push_str(" AND status = ?");
            args.push(s.to_string().into());
        }
        let mut order = " ORDER BY id";
        match run {
            RunFilter::Any => {}
            RunFilter::Standalone => sql.push_str(" AND run_id IS NULL"),
            RunFilter::Run(id) => {
                sql.push_str(" AND run_id = ?");
                args.push(id.into());
                order = " ORDER BY COALESCE(merge_order, id), id";
            }
        }
        sql.push_str(order);
        let conn = self.lock();
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(params_from_iter(args), task_from)?.collect::<rusqlite::Result<_>>()?;
        Ok(rows)
    }

    pub fn update_task(&self, task_id: i64, fields: Fields) -> Result<()> {
        self.update("tasks", task_id, fields)
    }

    fn update(&self, table: &str, id: i64, fields: Fields) -> Result<()> {
        if fields.is_empty() {
            return Ok(());
        }
        let cols: Vec<String> = fields.iter().map(|(k, _)| format!("{k} = ?")).collect();
        let sql = format!("UPDATE {table} SET {} WHERE id = ?", cols.join(", "));
        let mut args: Vec<Value> = fields.into_iter().map(|(_, v)| v).collect();
        args.push(id.into());
        self.lock().execute(&sql, params_from_iter(args))?;
        Ok(())
    }

    /// 대기 중인 작업을 '실행 중'으로 바꾼다. 다른 곳에서 먼저 가져갔으면 false.
    pub fn claim_task(&self, task_id: i64) -> Result<bool> {
        let n = self.lock().execute(
            "UPDATE tasks SET status = 'running', started_at = ?, reason = NULL WHERE id = ? AND status = 'queued'",
            params![now(), task_id],
        )?;
        Ok(n == 1)
    }

    /// 대기 중이면 바로 취소한다. 그 사이 실행이 시작됐으면 false.
    pub fn cancel_if_queued(&self, task_id: i64) -> Result<bool> {
        let n = self.lock().execute(
            "UPDATE tasks SET status = 'cancelled', reason = '사용자가 취소함', ended_at = ? WHERE id = ? AND status = 'queued'",
            params![now(), task_id],
        )?;
        Ok(n == 1)
    }

    // ---------- 전체 작업(run) ----------

    pub fn add_run(&self, project_id: i64, goal: &str, manager: &str) -> Result<i64> {
        let conn = self.lock();
        conn.execute(
            "INSERT INTO runs (project_id, goal, manager, status, created_at) VALUES (?, ?, ?, 'planning', ?)",
            params![project_id, goal, manager, now()],
        )?;
        Ok(conn.last_insert_rowid())
    }

    pub fn get_run(&self, run_id: i64) -> Result<Option<Run>> {
        let conn = self.lock();
        Ok(conn.query_row("SELECT * FROM runs WHERE id = ?", [run_id], run_from).optional()?)
    }

    pub fn list_runs(&self, project_id: Option<i64>) -> Result<Vec<Run>> {
        let conn = self.lock();
        let rows: rusqlite::Result<Vec<Run>> = match project_id {
            None => conn.prepare("SELECT * FROM runs ORDER BY id")?.query_map([], run_from)?.collect(),
            Some(p) => {
                conn.prepare("SELECT * FROM runs WHERE project_id = ? ORDER BY id")?.query_map([p], run_from)?.collect()
            }
        };
        rows.map_err(Error::from)
    }

    pub fn update_run(&self, run_id: i64, fields: Fields) -> Result<()> {
        self.update("runs", run_id, fields)
    }

    // ---------- 로그 ----------

    pub fn add_log(&self, task_id: i64, stream: &str, line: &str, ts: Option<f64>) -> Result<i64> {
        let conn = self.lock();
        let seq: i64 =
            conn.query_row("SELECT COALESCE(MAX(seq), 0) + 1 FROM logs WHERE task_id = ?", [task_id], |r| r.get(0))?;
        conn.execute(
            "INSERT INTO logs (task_id, seq, ts, stream, line) VALUES (?, ?, ?, ?, ?)",
            params![task_id, seq, ts.unwrap_or_else(now), stream, line],
        )?;
        Ok(seq)
    }

    pub fn get_logs(&self, task_id: i64, after_seq: i64) -> Result<Vec<LogRow>> {
        let conn = self.lock();
        let mut stmt = conn.prepare("SELECT * FROM logs WHERE task_id = ? AND seq > ? ORDER BY seq")?;
        let rows = stmt
            .query_map(params![task_id, after_seq], |r| {
                Ok(LogRow {
                    task_id: r.get("task_id")?,
                    seq: r.get("seq")?,
                    ts: r.get("ts")?,
                    stream: r.get("stream")?,
                    line: r.get("line")?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        Ok(rows)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_db() -> (tempfile::TempDir, Database) {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(&dir.path().join("data.db")).unwrap();
        (dir, db)
    }

    #[test]
    fn task_id_parsing() {
        assert_eq!(parse_task_id("t3").unwrap(), 3);
        assert_eq!(parse_task_id(" T12 ").unwrap(), 12);
        assert_eq!(parse_task_id("7").unwrap(), 7);
        assert!(parse_task_id("tx").is_err());
        assert!(parse_task_id("").is_err());
        assert_eq!(task_label(5), "t5");
    }

    #[test]
    fn projects_tasks_logs_roundtrip() {
        let (_d, db) = temp_db();
        let pid = db.add_project("demo", "/tmp/demo", "main").unwrap();
        assert_eq!(db.get_project("demo").unwrap().unwrap().id, pid);
        assert_eq!(db.get_project(&pid.to_string()).unwrap().unwrap().name, "demo");
        assert!(db.get_project("없음").unwrap().is_none());

        let t = db.add_task(pid, "제목", "mock", "app.py 수정", 600.0, None, None).unwrap();
        assert!(db.add_task(pid, "x", "nope", "y", 600.0, None, None).is_err());
        assert!(db.claim_task(t).unwrap());
        assert!(!db.claim_task(t).unwrap());
        db.update_task(t, vec![f("status", "done"), f("pid", Value::Null), f("reason", "이유")]).unwrap();
        let task = db.get_task(t).unwrap().unwrap();
        assert_eq!(task.status, "done");
        assert_eq!(task.reason.as_deref(), Some("이유"));

        assert_eq!(db.add_log(t, "stdout", "첫 줄", None).unwrap(), 1);
        assert_eq!(db.add_log(t, "stderr", "둘째", None).unwrap(), 2);
        assert_eq!(db.get_logs(t, 1).unwrap().len(), 1);
    }

    #[test]
    fn run_filter_and_merge_order() {
        let (_d, db) = temp_db();
        let pid = db.add_project("demo", "/tmp/demo", "main").unwrap();
        let run = db.add_run(pid, "목표", "mock").unwrap();
        let solo = db.add_task(pid, "단독", "mock", "x", 600.0, None, None).unwrap();
        let a = db.add_task(pid, "a", "mock", "x", 600.0, Some(run), Some(2)).unwrap();
        let b = db.add_task(pid, "b", "mock", "x", 600.0, Some(run), Some(1)).unwrap();
        let ids = |v: Vec<Task>| v.into_iter().map(|t| t.id).collect::<Vec<_>>();
        assert_eq!(ids(db.list_tasks(None, None, RunFilter::Standalone).unwrap()), vec![solo]);
        assert_eq!(ids(db.list_tasks(None, None, RunFilter::Run(run)).unwrap()), vec![b, a]);
        assert_eq!(db.list_tasks(Some(pid), None, RunFilter::Any).unwrap().len(), 3);
        db.update_run(run, vec![f("status", "done")]).unwrap();
        assert_eq!(db.get_run(run).unwrap().unwrap().status, "done");
    }

    #[test]
    fn old_db_file_gets_new_columns() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("old.db");
        {
            let c = Connection::open(&path).unwrap();
            c.execute_batch(
                "CREATE TABLE tasks (id INTEGER PRIMARY KEY AUTOINCREMENT, project_id INTEGER NOT NULL,
                 title TEXT NOT NULL, agent TEXT NOT NULL, prompt_or_command TEXT NOT NULL,
                 status TEXT NOT NULL DEFAULT 'queued', branch TEXT, worktree_path TEXT, exit_code INTEGER,
                 reason TEXT, timeout REAL NOT NULL DEFAULT 600, pid INTEGER, created_at REAL NOT NULL,
                 started_at REAL, ended_at REAL);
                 INSERT INTO tasks (project_id, title, agent, prompt_or_command, created_at) VALUES (1, '옛 작업', 'mock', 'x', 0);",
            )
            .unwrap();
        }
        let db = Database::open(&path).unwrap();
        let t = db.get_task(1).unwrap().unwrap();
        assert_eq!(t.title, "옛 작업");
        assert_eq!(t.run_id, None);
    }
}
