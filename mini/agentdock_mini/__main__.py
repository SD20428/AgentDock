"""CLI 진입점:  python -m agentdock_mini <명령> ...

    auto <프로젝트|경로> "<전체 작업>" [--manager mock|claude|codex] [--agent mock|claude|codex]
         [--parallel 2] [--max-tasks 5] [--timeout 600]
    runs [<프로젝트>]
    run-show <runID>
    project add <이름> <경로> [--no-init]
    project list
    task add <프로젝트> "<제목>" --agent mock|shell|claude|codex --input "<프롬프트 또는 명령>" [--timeout 초]
    task list [<프로젝트>]
    run [<프로젝트>] [--parallel 2]
    logs <작업ID> [--follow]
    diff <작업ID>
    check <프로젝트>
    merge <작업ID>
    cancel <작업ID>
    gui
"""
import argparse
import sys
import threading
import time
import unicodedata
from datetime import datetime

from . import gitops
from . import pipeline
from .actions import REPO_CREATED_MSG, ActionError, add_project, merge_task, task_changes
from .db import (AGENTS, DEFAULT_TIMEOUT, RUN_STATUS_LABELS, STATUS_LABELS, Database, parse_task_id,
                 task_label)
from .gui_logic import pipeline_event_lines
from .overlap import check_project
from .runner import NO_AI_MSG, RunnerError, default_ai
from .scheduler import Scheduler, cancel_task


def width(text) -> int:
    """터미널에서 차지하는 칸 수(한글은 2칸)."""
    return sum(2 if unicodedata.east_asian_width(c) in "WF" else 1 for c in text)


def print_table(headers, rows):
    rows = [[str(c) for c in r] for r in rows]
    widths = [max(width(x) for x in col) for col in zip(headers, *rows)]
    for r in [headers, ["-" * w for w in widths], *rows]:
        print("  ".join(c + " " * (w - width(c)) for c, w in zip(r, widths)).rstrip())


def need_project(db, key):
    project = db.get_project(key)
    if project is None:
        raise ActionError(f"프로젝트가 없습니다: {key} (project list 로 확인하세요)")
    return project


def fmt_time(ts):
    return datetime.fromtimestamp(ts).strftime("%H:%M:%S") if ts else "-"


# ---------- 명령 ----------

def cmd_project_add(db, a):
    p = add_project(db, a.name, a.path, allow_init=not a.no_init)
    if p["created_repo"]:
        print(REPO_CREATED_MSG)
    print(f"프로젝트를 등록했습니다: {p['name']} ({p['path']}, 기준 브랜치 {p['base_branch']})")


def cmd_project_list(db, a):
    rows = [[p["id"], p["name"], p["base_branch"], p["path"]] for p in db.list_projects()]
    if not rows:
        print("등록된 프로젝트가 없습니다. project add 로 추가하세요.")
        return
    print_table(["ID", "이름", "기준 브랜치", "경로"], rows)


def cmd_task_add(db, a):
    project = need_project(db, a.project)
    agent = a.agent or default_ai()
    if agent is None:
        raise ActionError(NO_AI_MSG.replace("--manager mock --agent mock", "--agent mock"))
    tid = db.add_task(project["id"], a.title, agent, a.input, timeout=a.timeout)
    print(f"작업을 추가했습니다: {task_label(tid)} ({agent}) {a.title}")


def cmd_task_list(db, a):
    project_id = need_project(db, a.project)["id"] if a.project else None
    rows = [[task_label(t["id"]), STATUS_LABELS.get(t["status"], t["status"]), t["agent"],
             t["title"], t["branch"] or "-", t["reason"] or ""]
            for t in db.list_tasks(project_id)]
    if not rows:
        print("작업이 없습니다. task add 로 추가하세요.")
        return
    print_table(["ID", "상태", "에이전트", "제목", "브랜치", "비고"], rows)


def cmd_run(db, a):
    project_id = need_project(db, a.project)["id"] if a.project else None
    out_lock = threading.Lock()

    def on_event(kind, task_id, data):
        with out_lock:
            if kind == "log":
                stream, line = data
                mark = {"stderr": "!", "system": "*"}.get(stream, " ")
                print(f"[{task_label(task_id)}]{mark} {line}", flush=True)
            elif kind == "status":
                print(f"[{task_label(task_id)}] 상태: {STATUS_LABELS.get(data, data)}", flush=True)

    sched = Scheduler(db, parallel=a.parallel, on_event=on_event)
    for tid in sched.recover_stale():
        print(f"{task_label(tid)}: 이전 실행이 비정상 종료돼 '실패'로 정리했습니다.")
    queued = db.list_tasks(project_id, status="queued", run_id=None)
    if not queued:
        print("대기 중인 작업이 없습니다.")
        return
    print(f"작업 {len(queued)}개를 동시에 최대 {a.parallel}개씩 실행합니다. (Ctrl+C: 실행 중인 작업 취소)")
    worker = threading.Thread(target=sched.run_queued, args=(project_id,), daemon=True)
    worker.start()
    try:
        while worker.is_alive():
            worker.join(0.2)
    except KeyboardInterrupt:
        print("\n취소합니다...", flush=True)
        for t in (db.list_tasks(project_id, status="queued", run_id=None)
                  + db.list_tasks(project_id, status="running", run_id=None)):
            try:
                cancel_task(db, t["id"])
            except ValueError:
                pass
        worker.join(15)
    print()
    ids = [t["id"] for t in queued]
    print_table(["ID", "상태", "제목", "비고"],
                [[task_label(t["id"]), STATUS_LABELS.get(t["status"], t["status"]), t["title"],
                  t["reason"] or ""] for t in (db.get_task(i) for i in ids)])


def cmd_logs(db, a):
    tid = parse_task_id(a.task)
    if db.get_task(tid) is None:
        raise ActionError(f"작업이 없습니다: {task_label(tid)}")
    last = 0
    while True:
        # 상태를 먼저 확인해야 끝나는 순간 들어온 마지막 로그까지 출력된다.
        finished = not a.follow or db.get_task(tid)["status"] not in ("queued", "running")
        for row in db.get_logs(tid, after_seq=last):
            mark = {"stderr": "!", "system": "*"}.get(row["stream"], " ")
            print(f"{fmt_time(row['ts'])}{mark} {row['line']}", flush=True)
            last = row["seq"]
        if finished:
            break
        time.sleep(0.5)


def cmd_diff(db, a):
    tid = parse_task_id(a.task)
    files, diff = task_changes(db, tid)
    if not files:
        print(f"{task_label(tid)}: 변경된 파일이 없습니다.")
        return
    print(f"{task_label(tid)} 변경 파일 {len(files)}개:")
    for f in files:
        print(f"  {f}")
    print()
    print(diff, end="")


def cmd_check(db, a):
    project = need_project(db, a.project)
    result = check_project(db, project)
    s = result["summary"]
    print(f"검사한 작업: {', '.join(result['tasks']) or '없음'} / 변경 파일 {s['files']}개 / 겹침 {s['conflicts']}개")
    if not result["warnings"]:
        print("겹치는 파일이 없습니다. 어떤 순서로 병합해도 됩니다.")
    for w in result["warnings"]:
        print("경고: " + w)


def cmd_merge(db, a):
    tid = parse_task_id(a.task)
    try:
        print(merge_task(db, tid))
    except gitops.MergeConflict as e:
        print(str(e), file=sys.stderr)
        return 1
    return 0


def cmd_cancel(db, a):
    print(cancel_task(db, parse_task_id(a.task)))


def cmd_auto(db, a):
    out_lock = threading.Lock()

    def on_event(kind, data):
        with out_lock:
            for line in pipeline_event_lines(kind, data):
                print(line, file=sys.stderr if kind == "needs_user" else sys.stdout, flush=True)

    manager = a.manager or default_ai()
    agent = a.agent or default_ai()
    if manager is None or agent is None:
        raise ActionError(NO_AI_MSG)
    print(f"* 관리 AI: {manager}, 작업 AI: {agent}", flush=True)
    try:
        run_id = pipeline.run_goal(db, a.project, a.goal, manager=manager, worker_agent=agent,
                                   parallel=a.parallel, max_tasks=a.max_tasks, timeout=a.timeout,
                                   on_event=on_event)
    except pipeline.RunStopped as e:
        print(f"\n{e}", file=sys.stderr)
        return 130
    except Exception as e:
        if type(e).__name__ == "ManagerError":
            raise ActionError(f"관리 AI 오류: {e}") from e
        raise
    return 0 if db.get_run(run_id)["status"] == "done" else 2


def cmd_runs(db, a):
    project_id = need_project(db, a.project)["id"] if a.project else None
    names = {p["id"]: p["name"] for p in db.list_projects()}
    rows = [[r["id"], names.get(r["project_id"], "?"), RUN_STATUS_LABELS.get(r["status"], r["status"]),
             fmt_time(r["created_at"]), r["goal"], r["note"] or ""] for r in db.list_runs(project_id)]
    if not rows:
        print("전체 작업이 없습니다. auto 로 시작하세요.")
        return
    print_table(["run", "프로젝트", "상태", "시작", "전체 작업", "결과"], rows)


def cmd_run_show(db, a):
    text = str(a.run).lower().lstrip("r")
    if not text.isdigit() or db.get_run(int(text)) is None:
        raise ActionError(f"전체 작업(run)이 없습니다: {a.run} (runs 로 확인하세요)")
    run = db.get_run(int(text))
    project = db.get_project(run["project_id"])
    print(f"run {run['id']}  [{RUN_STATUS_LABELS.get(run['status'], run['status'])}]  "
          f"프로젝트 {project['name']}  관리 AI {run['manager']}")
    print(f"전체 작업: {run['goal']}")
    if run["note"]:
        print(f"결과: {run['note']}")
    tasks = db.list_tasks(run_id=run["id"])
    if not tasks:
        print("하위 작업이 없습니다.")
        return
    print()
    print_table(["순서", "ID", "상태", "제목", "브랜치", "검토", "병합·충돌"],
                [[t["merge_order"] or "-", task_label(t["id"]), STATUS_LABELS.get(t["status"], t["status"]),
                  t["title"], t["branch"] or "-", t["review_note"] or "-",
                  t["merge_note"] or t["reason"] or "-"] for t in tasks])


def cmd_gui(db, a):
    try:
        from .gui import main as gui_main
    except ImportError as e:
        raise ActionError(f"tkinter 를 불러올 수 없습니다({e}). Ubuntu/WSL 에서는 "
                          "sudo apt install python3-tk 로 설치하세요. CLI 는 그대로 쓸 수 있습니다.")
    gui_main(db)


# ---------- 인자 ----------

def build_parser():
    p = argparse.ArgumentParser(prog="python -m agentdock_mini",
                                description="AgentDock Mini — AI 에이전트 작업을 worktree 로 나눠 동시에 실행합니다.")
    sub = p.add_subparsers(dest="command", required=True)

    x = sub.add_parser("auto", help="전체 작업을 관리 AI 로 나눠 실행·검토·병합·정리까지 자동으로")
    x.add_argument("project", help="등록된 프로젝트 이름, 또는 폴더 경로(자동 등록·저장소 준비)")
    x.add_argument("goal", help="전체 작업 내용")
    x.add_argument("--manager", choices=pipeline.MANAGER_CHOICES, default=None,
                   help="관리 AI(기본: 설치된 claude, 없으면 codex)")
    x.add_argument("--agent", choices=pipeline.WORKER_CHOICES, default=None,
                   help="작업 AI(기본: 설치된 claude, 없으면 codex)")
    x.add_argument("--parallel", type=int, default=2, help="동시 실행 한도(기본 2)")
    x.add_argument("--max-tasks", type=int, default=5, help="하위 작업 최대 개수(기본 5)")
    x.add_argument("--timeout", type=float, default=DEFAULT_TIMEOUT, help="하위 작업 시간 제한(초, 기본 600)")
    x.set_defaults(func=cmd_auto)

    x = sub.add_parser("runs", help="전체 작업 목록")
    x.add_argument("project", nargs="?")
    x.set_defaults(func=cmd_runs)
    x = sub.add_parser("run-show", help="전체 작업의 하위 작업·검토·병합 결과")
    x.add_argument("run")
    x.set_defaults(func=cmd_run_show)

    proj = sub.add_parser("project", help="프로젝트 관리").add_subparsers(dest="sub", required=True)
    x = proj.add_parser("add", help="프로젝트 등록")
    x.add_argument("name")
    x.add_argument("path")
    x.add_argument("--init", action="store_true", help="(예전 옵션, 지금은 기본 동작이라 무시됨)")
    x.add_argument("--no-init", action="store_true",
                   help="Git 저장소가 아니면 자동으로 만들지 않고 거부한다(기본은 git init 과 첫 커밋을 자동으로)")
    x.set_defaults(func=cmd_project_add)
    proj.add_parser("list", help="프로젝트 목록").set_defaults(func=cmd_project_list)

    task = sub.add_parser("task", help="작업 관리").add_subparsers(dest="sub", required=True)
    x = task.add_parser("add", help="작업 추가")
    x.add_argument("project")
    x.add_argument("title")
    x.add_argument("--agent", choices=AGENTS, default=None, help="기본: 설치된 claude, 없으면 codex")
    x.add_argument("--input", required=True, help="프롬프트(AI) 또는 명령(shell)")
    x.add_argument("--timeout", type=float, default=DEFAULT_TIMEOUT, help="시간 제한(초, 기본 600)")
    x.set_defaults(func=cmd_task_add)
    x = task.add_parser("list", help="작업 목록")
    x.add_argument("project", nargs="?")
    x.set_defaults(func=cmd_task_list)

    x = sub.add_parser("run", help="대기 중인 작업 실행")
    x.add_argument("project", nargs="?")
    x.add_argument("--parallel", type=int, default=2, help="동시 실행 한도(기본 2)")
    x.set_defaults(func=cmd_run)

    x = sub.add_parser("logs", help="작업 로그 보기")
    x.add_argument("task")
    x.add_argument("--follow", "-f", action="store_true", help="끝날 때까지 계속 보기")
    x.set_defaults(func=cmd_logs)

    for name, func, help_ in (("diff", cmd_diff, "변경 파일과 diff 보기"),
                              ("merge", cmd_merge, "승인 후 원본에 병합"),
                              ("cancel", cmd_cancel, "작업 취소")):
        x = sub.add_parser(name, help=help_)
        x.add_argument("task")
        x.set_defaults(func=func)

    x = sub.add_parser("check", help="작업 간 변경 파일 겹침 검사")
    x.add_argument("project")
    x.set_defaults(func=cmd_check)

    sub.add_parser("gui", help="tkinter 화면 열기").set_defaults(func=cmd_gui)
    return p


def main(argv=None):
    argv = sys.argv[1:] if argv is None else list(argv)
    if not argv:  # 인자 없이 실행하면(앱 아이콘·agentdock) 화면을 연다
        argv = ["gui"]
    args = build_parser().parse_args(argv)
    db = Database()
    try:
        return args.func(db, args) or 0
    except (ActionError, gitops.GitError, RunnerError, ValueError) as e:
        print(f"오류: {e}", file=sys.stderr)
        return 1
    finally:
        db.close()


if __name__ == "__main__":
    sys.exit(main())
