"""동시 실행 스케줄러.

대기열(status='queued')의 작업을 ID 순서대로 꺼내, 동시 실행 한도(기본 2) 안에서 실행한다.
작업 하나마다 스레드 하나가 맡는다:
  worktree 만들기 → agentrun 으로 실행 → 로그 저장 → 결과 커밋 → 상태 기록
"""
import os
import signal
import threading
import time

from . import gitops
from .db import home_dir, task_label
from .overlap import josa
from .runner import (RunnerError, build_command, child_env, is_agentrun_process,
                     require_binary, run_agentrun)

CANCEL_REQUESTED = "취소 요청됨"


class Scheduler:
    def __init__(self, db, parallel=2, on_event=None):
        self.db = db
        self.parallel = max(1, int(parallel))
        # on_event(kind, task_id, data): kind 는 "status" / "log" / "finished"
        self.on_event = on_event or (lambda kind, task_id, data: None)
        self._git_lock = threading.Lock()  # 같은 저장소에 worktree 를 동시에 만들지 않는다
        self._cond = threading.Condition()

    # ---------- 공개 기능 ----------

    def recover_stale(self):
        """프로그램이 꺼져 'running' 으로 남은 작업을 'failed' 로 정리한다."""
        fixed = []
        for t in self.db.list_tasks(status="running"):
            if is_agentrun_process(t["pid"]):
                continue  # 다른 창(프로세스)에서 아직 실행 중
            if not t["pid"] and t["started_at"] and time.time() - t["started_at"] < 30:
                continue  # 방금 시작해 worktree 를 만드는 중일 수 있다
            self.db.update_task(t["id"], status="failed", reason="앱 종료로 중단됨",
                                pid=None, ended_at=time.time())
            fixed.append(t["id"])
        return fixed

    def run_queued(self, project_id=None, run_id=None):
        """대기 중인 작업을 모두 실행하고 끝날 때까지 기다린다(실행 중 추가된 작업도 이어서 실행).

        run_id=None 이면 단독 작업(task add 로 만든 것)만, 숫자면 그 전체 작업(run)의 하위 작업만 실행한다.
        관리 AI 흐름(pipeline)의 하위 작업은 병합까지 그 흐름이 맡으므로 일반 run 이 가져가지 않는다.
        """
        require_binary("agentrun")  # C 실행기가 없으면 아예 시작하지 않는다
        self.recover_stale()
        active = {}
        try:
            while True:
                with self._cond:
                    for tid, th in list(active.items()):
                        if not th.is_alive():
                            del active[tid]
                    queued = self.db.list_tasks(project_id, status="queued", run_id=run_id)
                    for t in queued:
                        if len(active) >= self.parallel:
                            break
                        if not self.db.claim_task(t["id"]):
                            continue
                        th = threading.Thread(target=self._worker, args=(t["id"],),
                                              name=f"task-{t['id']}", daemon=True)
                        active[t["id"]] = th
                        th.start()
                    if not active and not queued:
                        break
                    self._cond.wait(timeout=0.5)
        finally:
            self._emit("finished", None, None)

    # ---------- 작업 하나 실행 ----------

    def _worker(self, task_id):
        try:
            self._run_task(task_id)
        except Exception as e:  # 예상 못 한 오류도 작업 실패로 기록한다
            self._log(task_id, "system", f"오류: {e}")
            self._finish(task_id, "failed", reason=str(e))
        finally:
            with self._cond:
                self._cond.notify_all()

    def _emit(self, kind, task_id, data):
        """화면에 알린다. 화면 쪽 오류(예: 출력 파이프 끊김)가 작업 기록을 망치지 않게 막는다."""
        try:
            self.on_event(kind, task_id, data)
        except Exception:
            pass

    def _log(self, task_id, stream, line, ts=None):
        self.db.add_log(task_id, stream, line, ts)
        self._emit("log", task_id, (stream, line))

    def _finish(self, task_id, status, **fields):
        self.db.update_task(task_id, status=status, pid=None, ended_at=time.time(), **fields)
        self._emit("status", task_id, status)

    def _cancel_requested(self, task_id):
        t = self.db.get_task(task_id)
        return t["reason"] == CANCEL_REQUESTED

    def _run_task(self, task_id):
        task = self.db.get_task(task_id)
        project = self.db.get_project(task["project_id"])
        label = task_label(task_id)
        self._emit("status", task_id, "running")

        try:
            cmd = build_command(task["agent"], task["prompt_or_command"])
        except RunnerError as e:
            self._log(task_id, "system", str(e))
            self._finish(task_id, "failed", reason=str(e))
            return

        with self._git_lock:
            branch, wt = gitops.create_worktree(project["path"], project["base_branch"],
                                                task_id, task["title"])
        self.db.update_task(task_id, branch=branch, worktree_path=str(wt))
        self._log(task_id, "system", f"worktree 준비: {wt} (브랜치 {branch})")

        if self._cancel_requested(task_id):
            self._end_cancelled(task, project, wt)
            return

        log_dir = home_dir() / "logs"
        log_dir.mkdir(exist_ok=True)

        def on_start(proc):
            self.db.update_task(task_id, pid=proc.pid)
            if self._cancel_requested(task_id):  # PID 저장 직전에 취소가 들어온 경우
                proc.send_signal(signal.SIGTERM)

        def on_event(ev):
            kind = ev.get("type")
            if kind == "out":
                self._log(task_id, ev["stream"], ev["line"], ev.get("ts"))
            elif kind == "start":
                self._log(task_id, "system", f"실행 시작 (pid {ev['pid']}): {' '.join(cmd)}")
            elif kind == "error":
                self._log(task_id, "system", f"실행 실패: {ev['message']}")

        result = run_agentrun(cmd, wt, task["timeout"], log_dir / f"{label}.jsonl",
                              child_env(label), on_event, on_start)
        self.db.update_task(task_id, pid=None)
        code = result.get("code")

        if result.get("cancelled") or self._cancel_requested(task_id):
            self._end_cancelled(task, project, wt, code)
            return

        if result.get("timed_out"):
            status, reason = "failed", f"시간 초과({task['timeout']:g}초)"
        elif result.get("error"):
            status, reason = "failed", result["error"]
        elif code == 0:
            status, reason = "done", None
        elif code is None:
            status, reason = "failed", f"신호 {result.get('signal')}(으)로 종료"
        else:
            status, reason = "failed", f"종료 코드 {code}"

        suffix = "" if status == "done" else " (실패)"
        self._commit(task_id, wt, f"mini: {task['title']}{suffix}")
        self._log(task_id, "system", "완료" if status == "done" else f"실패: {reason}")
        self._finish(task_id, status, exit_code=code, reason=reason)

    def _commit(self, task_id, wt, message):
        committed, warnings = gitops.commit_worktree(wt, message)
        for w in warnings:
            self._log(task_id, "system", "경고: " + w)
        self._log(task_id, "system", "변경 사항을 커밋했습니다" if committed else "변경된 파일이 없습니다")

    def _end_cancelled(self, task, project, wt, code=None):
        """취소: 하던 변경은 브랜치에 커밋해 남기고 worktree 는 지운다."""
        task_id = task["id"]
        try:
            self._commit(task_id, wt, f"mini: {task['title']} (취소됨)")
            with self._git_lock:
                gitops.cleanup_task(project["path"], wt, task["branch"], merged=False)
            self._log(task_id, "system", "취소됨: worktree 를 정리했습니다(브랜치는 남김)")
        except gitops.GitError as e:
            self._log(task_id, "system", f"취소됨: worktree 정리 실패 — {e}")
        self._finish(task_id, "cancelled", exit_code=code, reason="사용자가 취소함")


def cancel_task(db, task_id) -> str:
    """작업을 취소한다. 다른 프로세스(예: 다른 터미널의 run)에서 실행 중이어도 동작한다."""
    task = db.get_task(task_id)
    if task is None:
        raise ValueError(f"작업이 없습니다: {task_label(task_id)}")
    if task["status"] == "queued":
        if db.cancel_if_queued(task_id):
            return f"{task_label(task_id)}: 대기 중이던 작업을 취소했습니다."
        task = db.get_task(task_id)  # 그 사이 실행이 시작됐다
    if task["status"] != "running":
        raise ValueError(f"{josa(task_label(task_id), '은', '는')} 실행 중이 아니어서 취소할 수 없습니다 (상태: {task['status']}).")

    pid = task["pid"]
    if is_agentrun_process(pid):
        db.update_task(task_id, reason=CANCEL_REQUESTED)
        os.kill(pid, signal.SIGTERM)  # agentrun 이 자식 프로세스 그룹 전체에 전달한다
        return f"{task_label(task_id)}: 취소 신호를 보냈습니다."
    if not pid and task["started_at"] and time.time() - task["started_at"] < 30:
        db.update_task(task_id, reason=CANCEL_REQUESTED)  # 작업 스레드가 시작 전에 확인한다
        return f"{task_label(task_id)}: 취소를 요청했습니다(실행 준비 중)."
    # 실행하던 프로그램이 이미 꺼져 있다 → 바로 취소로 정리
    db.update_task(task_id, status="cancelled", reason="사용자가 취소함(실행 프로세스 없음)",
                   pid=None, ended_at=time.time())
    return f"{task_label(task_id)}: 실행 프로세스가 없어 취소로 정리했습니다."
