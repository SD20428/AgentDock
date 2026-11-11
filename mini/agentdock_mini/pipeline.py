"""전체 자동 흐름: 사용자가 입력한 전체 작업 1건(run)을 끝까지 처리한다.

  1. 저장소 자동 준비      프로젝트가 없으면 경로로 등록하고 Git 저장소·첫 커밋을 자동으로 만든다
  2. 관리 AI 분할          manager.plan_tasks() → 하위 작업(tasks, merge_order = 받은 순서)
  3. 병렬 실행             Scheduler.run_queued(run_id=...) — 작업마다 브랜치·worktree, C agentrun 이 감시
  4. 검토                  manager.review_task() — 거부되면 rejected(브랜치는 남김)
  5. 순차 병합·충돌 해결   merge_order 순서로 gitops.merge_with_resolver(), 충돌은 manager.resolve_conflict()
                           해결 못 하면 conflict + 사용자 알림, 원본은 그 작업 병합 전 상태 그대로
  6. 정리                  병합된 작업은 worktree·브랜치 삭제, 나머지는 worktree 만 삭제

진행 상황은 on_event(kind, data) 로 알린다. data 는 dict 이다.
  project, plan, task_status, log, review, merge, conflict_resolved, needs_user, finished

manager 모듈(에이전트 1의 manager.py)은 실행할 때 불러온다. 테스트는 _load_manager 를 가짜로 바꾼다.
"""
import importlib
import threading
import time
from pathlib import Path

from . import gitops
from .actions import ActionError, add_project, cleanup, unique_project_name
from .db import STATUS_LABELS, task_label
from .scheduler import Scheduler, cancel_task

MANAGER_CHOICES = ("mock", "claude", "codex")
WORKER_CHOICES = ("mock", "claude", "codex")
STOP_WAIT = 20  # 중단할 때 작업 스레드가 정리를 마치기를 기다리는 최대 시간(초)


class RunStopped(Exception):
    """사용자가 중단했다(Ctrl+C 또는 GUI 중단). run 은 failed 로 기록돼 있다."""


def _load_manager():
    try:
        return importlib.import_module(".manager", __package__)
    except ModuleNotFoundError as e:
        if e.name and e.name.endswith("manager"):
            raise ActionError("관리 AI 모듈(agentdock_mini/manager.py)이 없습니다.") from e
        raise


def resolve_project(db, project_key, emit):
    """등록된 프로젝트 이름/ID, 또는 폴더 경로. 경로면 등록하고 저장소를 자동 준비한다."""
    project = db.get_project(project_key)
    if project is not None:
        return project
    path = Path(project_key).expanduser()
    if not path.is_dir():
        raise ActionError(f"등록된 프로젝트도 아니고 폴더도 아닙니다: {project_key}")
    path = path.resolve()
    for p in db.list_projects():  # 같은 폴더가 다른 이름으로 이미 등록돼 있으면 그것을 쓴다
        if Path(p["path"]) == path:
            return p
    project = add_project(db, unique_project_name(db, path.name), path, allow_init=True)
    emit("project", {"name": project["name"], "path": project["path"],
                     "base_branch": project["base_branch"], "created_repo": project["created_repo"]})
    return project


def check_original(project):
    """병합할 수 있는 상태인지 미리 확인한다(AI 시간을 쓰기 전에)."""
    path, base = project["path"], project["base_branch"]
    if gitops.current_branch(path) != base:
        raise ActionError(f"원본 저장소가 기준 브랜치({base})에 있지 않습니다. 먼저 git switch {base} 를 실행하세요.")
    if not gitops.is_clean(path):
        raise ActionError("원본 저장소에 커밋하지 않은 변경이 있습니다. 먼저 커밋하거나 정리한 뒤 실행하세요.")


def run_goal(db, project_key, goal, manager="mock", worker_agent="mock", parallel=2, max_tasks=5,
             timeout=600, on_event=None, stop=None) -> int:
    """전체 작업 하나를 1~6단계로 처리하고 run_id 를 돌려준다.

    stop: threading.Event. 설정되면(GUI 중단) Ctrl+C 와 같이 실행 중인 작업을 취소하고 병합하지 않는다.
    중단되면 RunStopped, 관리 AI 오류(ManagerError)는 run 을 failed 로 기록한 뒤 그대로 올린다.
    """
    emit = _emitter(on_event)
    goal = goal.strip()
    if not goal:
        raise ActionError("전체 작업 내용이 비어 있습니다.")
    mgr = _load_manager()
    project = resolve_project(db, project_key, emit)
    check_original(project)

    run_id = db.add_run(project["id"], goal, manager)
    try:
        # 2. 분할
        plan = mgr.plan_tasks(goal, project["path"], manager=manager,
                              worker_agent=worker_agent, max_tasks=max_tasks)
        ids = [db.add_task(project["id"], t["title"], t["agent"], t["input"], timeout=timeout,
                           run_id=run_id, merge_order=i)
               for i, t in enumerate(plan, 1)]
        emit("plan", {"run_id": run_id, "tasks": [
            {"id": tid, "title": t["title"], "agent": t["agent"], "input": t["input"]}
            for tid, t in zip(ids, plan)]})

        # 3. 병렬 실행
        db.update_run(run_id, status="running")
        _execute(db, run_id, parallel, emit, stop)

        # 4~6. 검토 → 순차 병합 → 정리
        status = merge_run(db, run_id, manager=manager, on_event=on_event, mgr=mgr)
    except (KeyboardInterrupt, RunStopped):
        _abort(db, run_id, "사용자가 중단함", emit)
        raise RunStopped(f"run {run_id}을 중단했습니다. 실행 중이던 작업은 취소했고 남은 작업은 병합하지 않았습니다.") from None
    except Exception as e:
        kind = "관리 AI 오류" if isinstance(e, getattr(mgr, "ManagerError", ())) else "오류"
        _abort(db, run_id, f"{kind}: {e}", emit)
        raise
    emit("finished", summary(db, run_id))
    return run_id


def merge_run(db, run_id, manager="mock", on_event=None, mgr=None) -> str:
    """끝난 하위 작업들을 검토하고 merge_order 순서대로 병합·정리한다. run 의 최종 상태를 돌려준다."""
    emit = _emitter(on_event)
    mgr = mgr or _load_manager()
    run = db.get_run(run_id)
    project = db.get_project(run["project_id"])
    path, base = project["path"], project["base_branch"]

    # 4. 검토 (병합 전에 모두 검토하므로 관리 AI 오류가 나도 원본은 아직 그대로다)
    db.update_run(run_id, status="reviewing")
    approved = []
    for task in db.list_tasks(run_id=run_id):
        if task["status"] != "done":  # 실패·취소: 건너뛰고 worktree 만 정리(브랜치는 남김)
            db.update_task(task["id"], merge_note=f"건너뜀({task['status']})")
            cleanup(db, task["id"], merged=False)
            continue
        diff = gitops.diff_text(path, base, task["branch"])
        review = mgr.review_task(task, diff, manager=manager)
        approve, reason = bool(review.get("approve")), str(review.get("reason", ""))
        db.update_task(task["id"], review_note=("승인" if approve else "거부") + (f": {reason}" if reason else ""))
        emit("review", {"task_id": task["id"], "approve": approve, "reason": reason})
        if approve:
            approved.append(task)
        else:
            db.update_task(task["id"], status="rejected", reason=f"검토 거부: {reason}")
            emit("task_status", {"task_id": task["id"], "status": "rejected"})
            cleanup(db, task["id"], merged=False)

    # 5. 순차 병합 + 충돌 해결, 6. 정리
    db.update_run(run_id, status="merging")
    for task in approved:
        _merge_one(db, project, task, manager, mgr, emit)

    tasks = db.list_tasks(run_id=run_id)
    status = "done" if tasks and all(t["status"] == "merged" for t in tasks) else "needs_user"
    db.update_run(run_id, status=status, ended_at=time.time(), note=_note(tasks))
    return status


def _merge_one(db, project, task, manager, mgr, emit):
    tid, label, branch = task["id"], task_label(task["id"]), task["branch"]
    path, base = project["path"], project["base_branch"]
    context = {"base_branch": base, "branch": branch,
               "task_title": task["title"], "task_input": task["prompt_or_command"]}

    def resolver(rel, text):
        return mgr.resolve_conflict(rel, text, context, manager=manager)

    try:
        result = gitops.merge_with_resolver(path, base, branch, f"mini: {label} {task['title']} 병합", resolver)
        error = None
    except gitops.GitError as e:  # 원본이 그 사이 바뀌는 등 병합 자체를 못 함(원본은 그대로)
        result = {"merged": False, "resolved_files": [], "unresolved_files": []}
        error = str(e)
    if result["merged"] and result["resolved_files"]:
        emit("conflict_resolved", {"task_id": tid, "files": result["resolved_files"]})
    emit("merge", dict(result, task_id=tid))

    if result["merged"]:
        note = "병합됨" + (f" (관리 AI가 충돌 해결: {', '.join(result['resolved_files'])})"
                          if result["resolved_files"] else "")
        db.update_task(tid, status="merged", merge_note=note)
        db.update_task(tid, merge_note=note + " · " + cleanup(db, tid, merged=True))
        emit("task_status", {"task_id": tid, "status": "merged"})
        return

    files = result["unresolved_files"]
    reason = error or ("충돌 해결 실패: " + ", ".join(files))
    db.update_task(tid, status="conflict", reason=reason, merge_note=reason)
    cleanup(db, tid, merged=False)
    emit("task_status", {"task_id": tid, "status": "conflict"})
    emit("needs_user", {"task_id": tid, "title": task["title"], "branch": branch, "files": files,
                        "reason": reason, "how": f"git -C {path} merge {branch}"})


def summary(db, run_id) -> dict:
    run = db.get_run(run_id)
    return {"run_id": run_id, "status": run["status"], "note": run["note"],
            "results": [{"task_id": t["id"], "title": t["title"], "status": t["status"],
                         "review": t["review_note"], "merge": t["merge_note"], "reason": t["reason"]}
                        for t in db.list_tasks(run_id=run_id)]}


# ---------- 내부 ----------

def _emitter(on_event):
    def emit(kind, data):
        if on_event:
            try:
                on_event(kind, data)
            except Exception:  # 화면 쪽 오류가 흐름을 망치지 않게
                pass
    return emit


def _execute(db, run_id, parallel, emit, stop):
    """이 run 의 하위 작업을 병렬로 실행하고 모두 끝날 때까지 기다린다."""
    def on_sched(kind, task_id, data):
        if kind == "status":
            emit("task_status", {"task_id": task_id, "status": data})
        elif kind == "log":
            emit("log", {"task_id": task_id, "stream": data[0], "line": data[1]})

    sched = Scheduler(db, parallel=parallel, on_event=on_sched)
    error = []

    def work():
        try:
            sched.run_queued(run_id=run_id)
        except Exception as e:  # 예: agentrun 이 빌드되지 않음
            error.append(e)

    worker = threading.Thread(target=work, name=f"run-{run_id}", daemon=True)
    worker.start()
    while worker.is_alive():  # 주 스레드는 join 에서 기다려야 Ctrl+C 를 바로 받는다
        worker.join(0.2)
        if stop is not None and stop.is_set():
            raise RunStopped()
    if error:
        raise error[0]


def _abort(db, run_id, note, emit):
    """중단·오류: 실행 중인 작업을 취소하고, 남은 worktree 를 정리(브랜치는 남김)한 뒤 run 을 failed 로."""
    for t in db.list_tasks(run_id=run_id):
        if t["status"] in ("queued", "running"):
            try:
                cancel_task(db, t["id"])
            except ValueError:
                pass
    end = time.monotonic() + STOP_WAIT
    while time.monotonic() < end and any(t["status"] in ("queued", "running")
                                         for t in db.list_tasks(run_id=run_id)):
        time.sleep(0.1)
    for t in db.list_tasks(run_id=run_id):
        if t["status"] != "merged" and t["worktree_path"] and Path(t["worktree_path"]).exists():
            cleanup(db, t["id"], merged=False)
    db.update_run(run_id, status="failed", ended_at=time.time(), note=note)
    emit("finished", summary(db, run_id))


def _note(tasks):
    counts = {}
    for t in tasks:
        counts[t["status"]] = counts.get(t["status"], 0) + 1
    return ", ".join(f"{STATUS_LABELS.get(k, k)} {v}개" for k, v in counts.items())
