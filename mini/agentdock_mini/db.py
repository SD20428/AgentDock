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
}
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
    ended_at          REAL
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
            self._conn.execute("PRAGMA foreign_keys=ON")
            self._conn.executescript(SCHEMA)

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

    def add_task(self, project_id, title, agent, prompt_or_command, timeout=DEFAULT_TIMEOUT) -> int:
        if agent not in AGENTS:
            raise ValueError(f"알 수 없는 에이전트: {agent} (가능: {', '.join(AGENTS)})")
        cur = self._exec(
            "INSERT INTO tasks (project_id, title, agent, prompt_or_command, timeout, created_at)"
            " VALUES (?, ?, ?, ?, ?, ?)",
            (project_id, title, agent, prompt_or_command, float(timeout), time.time()))
        return cur.lastrowid

    def get_task(self, task_id):
        rows = self._query("SELECT * FROM tasks WHERE id = ?", (int(task_id),))
        return rows[0] if rows else None

    def list_tasks(self, project_id=None, status=None):
        sql, params = "SELECT * FROM tasks WHERE 1=1", []
        if project_id is not None:
            sql += " AND project_id = ?"
            params.append(project_id)
        if status is not None:
            sql += " AND status = ?"
            params.append(status)
        return self._query(sql + " ORDER BY id", params)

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
