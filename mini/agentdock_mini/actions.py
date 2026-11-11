"""CLI 와 GUI 가 함께 쓰는 작업 단위 기능: 프로젝트 등록, 결과(diff) 보기, 병합, 정리."""
from pathlib import Path

from . import gitops
from .db import task_label
from .overlap import josa


class ActionError(Exception):
    """사용자에게 그대로 보여 줄 오류."""


REPO_CREATED_MSG = "Git 저장소가 없어 새로 만들고 첫 커밋을 저장했습니다"


def add_project(db, name, path, allow_init=True):
    """프로젝트를 등록한다. Git 저장소가 아니면 기본으로 자동 준비한다(allow_init=False 면 거부).

    돌려주는 프로젝트 dict 에 "created_repo"(이번에 저장소·첫 커밋을 만들었는지)가 더해진다.
    """
    path = Path(path).expanduser().resolve()
    if db.get_project(name):
        raise ActionError(f"같은 이름의 프로젝트가 이미 있습니다: {name}")
    base, created = gitops.ensure_repo(path, allow_init=allow_init)
    pid = db.add_project(name, path, base)
    return dict(db.get_project(pid), created_repo=created)


def unique_project_name(db, base):
    """폴더 이름을 프로젝트 이름으로 쓰되, 이미 있으면 -2, -3 ... 을 붙인다."""
    name, n = base or "project", 2
    while db.get_project(name):
        name, n = f"{base}-{n}", n + 1
    return name


def get_task_and_project(db, task_id):
    task = db.get_task(task_id)
    if task is None:
        raise ActionError(f"작업이 없습니다: {task_label(task_id)}")
    return task, db.get_project(task["project_id"])


def task_changes(db, task_id):
    """(변경 파일 목록, diff 문자열). 아직 브랜치가 없으면 빈 결과."""
    task, project = get_task_and_project(db, task_id)
    if not task["branch"]:
        return [], ""
    files = gitops.changed_files(project["path"], project["base_branch"], task["branch"])
    diff = gitops.diff_text(project["path"], project["base_branch"], task["branch"])
    return files, diff


MERGEABLE = ("done", "rejected")  # rejected: 관리 AI 가 거부했지만 사용자가 직접 병합을 승인하는 경우


def merge_task(db, task_id):
    """완료된 작업을 원본 저장소에 병합한다. 성공하면 worktree 와 브랜치를 정리하고 안내 메시지를 돌려준다.

    충돌이면 gitops.MergeConflict 가 그대로 올라간다(원본은 병합 전 상태로 돌아가 있다).
    """
    task, project = get_task_and_project(db, task_id)
    label = task_label(task_id)
    if task["status"] not in MERGEABLE:
        raise ActionError(f"{josa(label, '은', '는')} 완료 상태가 아니어서 병합할 수 없습니다 (상태: {task['status']}).")
    if not task["branch"] or not gitops.branch_exists(project["path"], task["branch"]):
        raise ActionError(f"{label}의 작업 브랜치가 없습니다: {task['branch'] or '-'}")
    gitops.merge_branch(project["path"], project["base_branch"], task["branch"],
                        f"mini: {label} {task['title']} 병합")
    db.update_task(task_id, status="merged", merge_note="사용자가 직접 병합")
    msg = f"{josa(label, '을', '를')} {project['base_branch']} 브랜치에 병합했습니다."
    return msg + " " + cleanup(db, task_id, merged=True)


def cleanup(db, task_id, merged):
    """작업의 worktree(병합됐으면 브랜치까지)를 정리하고 결과 문장을 돌려준다. 실패해도 예외 대신 문장."""
    task, project = get_task_and_project(db, task_id)
    try:
        return gitops.cleanup_task(project["path"], task["worktree_path"], task["branch"], merged)
    except gitops.GitError as e:
        return f"(정리 실패: {e})"
