"""SQLite 저장소.

파일 위치: ~/.agentdock-mini/data.db
환경변수 AGENTDOCK_MINI_HOME 으로 폴더를 바꿀 수 있다(테스트는 임시 폴더를 쓴다).

여러 스레드(실행 중인 작업마다 하나)가 같은 연결을 쓰므로 모든 작업을 잠금(lock) 안에서 한다.
"""
import os
import sqlite3
import threading
import time
from pathlib import Path

# 작업 상태 (DB 값 → 화면 이름)
STATUS_LABELS = {
    "queued": "대기",
    "running": "실행 중",
    "done": "완료",
    "failed": "실패",
    "cancelled": "취소",
    "merged": "병합됨",
    "rejected": "거부됨",      # 관리 AI 검토에서 거부(브랜치는 남김)
    "conflict": "충돌",        # 충돌 해결 실패, 사용자 확인 필요(브랜치는 남김)
}
# 전체 작업(run) 상태: planning → running → reviewing → merging → done | needs_user | failed
RUN_STATUS_LABELS = {
    "planning": "분할 중",
    "running": "실행 중",
    "reviewing": "검토 중",
    "merging": "병합 중",
    "done": "완료",
    "needs_user": "사용자 확인 필요",
    "failed": "실패",
}
ANY = object()  # list_tasks(run_id=ANY): run 으로 거르지 않는다
AGENTS = ("claude", "codex", "shell", "mock")
DEFAULT_TIMEOUT = 600  # 초

SCHEMA = """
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
"""
# 예전 DB 파일(위 열이 없던 시절)에 더할 열. 이미 있으면 건너뛴다.
MIGRATIONS = {
    "tasks": [("run_id", "INTEGER REFERENCES runs(id)"), ("merge_order", "INTEGER"),
              ("review_note", "TEXT"), ("merge_note", "TEXT")],
}


def home_dir() -> Path:
    """데이터 폴더. 없으면 만든다."""
    path = Path(os.environ.get("AGENTDOCK_MINI_HOME", "~/.agentdock-mini")).expanduser()
    path.mkdir(parents=True, exist_ok=True)
    return path


def task_label(task_id) -> str:
    """작업 번호 3 → 't3'"""
    return f"t{task_id}"


def parse_task_id(text) -> int:
    """'t3' 또는 '3' → 3"""
    text = str(text).strip()
    if text.lower().startswith("t"):
        text = text[1:]
    if not text.isdigit():
        raise ValueError(f"작업 ID 형식이 아닙니다: {text!r} (예: t3)")
    return int(text)


class Database:
    def __init__(self, path=None):
        self.path = Path(path) if path else home_dir() / "data.db"
        self._lock = threading.RLock()
        self._conn = sqlite3.connect(str(self.path), timeout=10, check_same_thread=False,
                                     isolation_level=None)  # 자동 커밋
        self._conn.row_factory = sqlite3.Row
        with self._lock:
            self._conn.execute("PRAGMA journal_mode=WAL")
            # WAL 에서는 NORMAL 이어도 DB 가 깨지지 않는다(전원이 꺼지면 마지막 몇 줄만 잃을 수 있음).
            # FULL 은 로그 한 줄마다 fsync 해서 출력이 많은 작업에서 매우 느리다.
            self._conn.execute("PRAGMA synchronous=NORMAL")
            self._conn.execute("PRAGMA foreign_keys=ON")
            self._conn.executescript(SCHEMA)
            self._migrate()

    def _migrate(self):
        """예전 스키마로 만든 DB 파일에 빠진 열을 ALTER TABLE 로 더한다(기존 행은 그대로)."""
        for table, columns in MIGRATIONS.items():
            have = {r[1] for r in self._conn.execute(f"PRAGMA table_info({table})")}
            for name, decl in columns:
                if name not in have:
                    self._conn.execute(f"ALTER TABLE {table} ADD COLUMN {name} {decl}")
        self._conn.execute("CREATE INDEX IF NOT EXISTS tasks_run ON tasks(run_id)")

    def close(self):
        with self._lock:
            self._conn.close()

    def _query(self, sql, params=()):
        with self._lock:
            return [dict(r) for r in self._conn.execute(sql, params).fetchall()]

    def _exec(self, sql, params=()):
        with self._lock:
            return self._conn.execute(sql, params)

    # ---------- 프로젝트 ----------

    def add_project(self, name, path, base_branch) -> int:
        cur = self._exec(
            "INSERT INTO projects (name, path, base_branch, created_at) VALUES (?, ?, ?, ?)",
            (name, str(path), base_branch, time.time()))
        return cur.lastrowid

    def list_projects(self):
        return self._query("SELECT * FROM projects ORDER BY id")

    def get_project(self, key):
        """이름 또는 숫자 ID로 프로젝트를 찾는다. 없으면 None."""
        rows = self._query("SELECT * FROM projects WHERE name = ?", (str(key),))
        if not rows and str(key).isdigit():
            rows = self._query("SELECT * FROM projects WHERE id = ?", (int(key),))
        return rows[0] if rows else None

    # ---------- 작업 ----------

    def add_task(self, project_id, title, agent, prompt_or_command, timeout=DEFAULT_TIMEOUT,
                 run_id=None, merge_order=None) -> int:
        if agent not in AGENTS:
            raise ValueError(f"알 수 없는 에이전트: {agent} (가능: {', '.join(AGENTS)})")
        cur = self._exec(
            "INSERT INTO tasks (project_id, title, agent, prompt_or_command, timeout, created_at,"
            " run_id, merge_order) VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
            (project_id, title, agent, prompt_or_command, float(timeout), time.time(),
             run_id, merge_order))
        return cur.lastrowid

    def get_task(self, task_id):
        rows = self._query("SELECT * FROM tasks WHERE id = ?", (int(task_id),))
        return rows[0] if rows else None

    def list_tasks(self, project_id=None, status=None, run_id=ANY):
        """run_id: ANY(기본)=거르지 않음, None=단독 작업만, 숫자=그 run 의 하위 작업만(병합 순서대로)."""
        sql, params = "SELECT * FROM tasks WHERE 1=1", []
        if project_id is not None:
            sql += " AND project_id = ?"
            params.append(project_id)
        if status is not None:
            sql += " AND status = ?"
            params.append(status)
        order = " ORDER BY id"
        if run_id is None:
            sql += " AND run_id IS NULL"
        elif run_id is not ANY:
            sql += " AND run_id = ?"
            params.append(int(run_id))
            order = " ORDER BY COALESCE(merge_order, id), id"
        return self._query(sql + order, params)

    def update_task(self, task_id, **fields):
        if not fields:
            return
        cols = ", ".join(f"{k} = ?" for k in fields)
        self._exec(f"UPDATE tasks SET {cols} WHERE id = ?", (*fields.values(), int(task_id)))

    def claim_task(self, task_id) -> bool:
        """대기 중인 작업을 '실행 중'으로 바꾼다. 다른 곳에서 먼저 가져갔으면 False."""
        cur = self._exec(
            "UPDATE tasks SET status = 'running', started_at = ?, reason = NULL"
            " WHERE id = ? AND status = 'queued'", (time.time(), int(task_id)))
        return cur.rowcount == 1

    def cancel_if_queued(self, task_id) -> bool:
        """대기 중이면 바로 취소한다. 그 사이 실행이 시작됐으면 False."""
        cur = self._exec(
            "UPDATE tasks SET status = 'cancelled', reason = '사용자가 취소함', ended_at = ?"
            " WHERE id = ? AND status = 'queued'", (time.time(), int(task_id)))
        return cur.rowcount == 1

    # ---------- 전체 작업(run) ----------

    def add_run(self, project_id, goal, manager) -> int:
        cur = self._exec(
            "INSERT INTO runs (project_id, goal, manager, status, created_at) VALUES (?, ?, ?, 'planning', ?)",
            (project_id, goal, manager, time.time()))
        return cur.lastrowid

    def get_run(self, run_id):
        rows = self._query("SELECT * FROM runs WHERE id = ?", (int(run_id),))
        return rows[0] if rows else None

    def list_runs(self, project_id=None):
        if project_id is None:
            return self._query("SELECT * FROM runs ORDER BY id")
        return self._query("SELECT * FROM runs WHERE project_id = ? ORDER BY id", (project_id,))

    def update_run(self, run_id, **fields):
        if not fields:
            return
        cols = ", ".join(f"{k} = ?" for k in fields)
        self._exec(f"UPDATE runs SET {cols} WHERE id = ?", (*fields.values(), int(run_id)))

    # ---------- 로그 ----------

    def add_log(self, task_id, stream, line, ts=None) -> int:
        with self._lock:
            row = self._conn.execute(
                "SELECT COALESCE(MAX(seq), 0) + 1 FROM logs WHERE task_id = ?",
                (int(task_id),)).fetchone()
            seq = row[0]
            self._conn.execute(
                "INSERT INTO logs (task_id, seq, ts, stream, line) VALUES (?, ?, ?, ?, ?)",
                (int(task_id), seq, ts or time.time(), stream, line))
            return seq

    def get_logs(self, task_id, after_seq=0):
        return self._query(
            "SELECT * FROM logs WHERE task_id = ? AND seq > ? ORDER BY seq",
            (int(task_id), after_seq))
