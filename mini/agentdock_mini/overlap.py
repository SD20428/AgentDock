"""충돌 가능성 검사: 완료됐지만 아직 병합하지 않은 작업들이 같은 파일을 바꿨는지 C 프로그램 bin/overlap 으로 확인한다."""
import itertools
import json
import subprocess

from . import gitops
from .db import task_label
from .runner import require_binary


def has_batchim(word) -> bool:
    """마지막 글자에 받침이 있는지(조사 고르기용). 숫자·영문은 읽는 소리로 판단한다."""
    for ch in reversed(word):
        if "가" <= ch <= "힣":
            return (ord(ch) - 0xAC00) % 28 != 0
        if ch.isdigit():
            return ch in "013678"      # 영 일 삼 육 칠 팔
        if ch.isalpha():
            return ch.lower() in "lmnr"  # 엘 엠 엔 알
    return False


def josa(word, with_batchim, without_batchim) -> str:
    return word + (with_batchim if has_batchim(word) else without_batchim)


def find_overlaps(changes):
    """changes: {작업라벨: [변경 파일...]} → (겹침 목록, 요약)

    겹침 목록 원소: {"path": "src/app.py", "tasks": ["t1", "t3"]}
    """
    overlap_bin = require_binary("overlap")
    lines = []
    for label, files in changes.items():
        lines.append(f"@task {label}")
        lines.extend(f for f in files if "\n" not in f and "\r" not in f)
    proc = subprocess.run([str(overlap_bin)], input="\n".join(lines) + "\n",
                          capture_output=True, text=True, encoding="utf-8", check=True)
    conflicts, summary = [], {"files": 0, "conflicts": 0}
    for line in proc.stdout.splitlines():
        item = json.loads(line)
        if item.get("type") == "summary":
            summary = item
        else:
            conflicts.append(item)
    return conflicts, summary


def warning_messages(conflicts):
    msgs = []
    for c in conflicts:
        for a, b in itertools.combinations(c["tasks"], 2):
            msgs.append(f"{josa(a, '과', '와')} {josa(b, '이', '가')} {josa(c['path'], '을', '를')} "
                        "함께 수정했습니다. 순서대로 병합하고 두 번째 병합에서 충돌을 확인하세요.")
    return msgs


def check_project(db, project):
    """프로젝트의 '완료' 작업들 사이 겹침을 검사한다."""
    changes = {}
    for t in db.list_tasks(project["id"], status="done"):
        if t["branch"]:
            changes[task_label(t["id"])] = gitops.changed_files(
                project["path"], project["base_branch"], t["branch"])
    conflicts, summary = find_overlaps(changes)
    return {
        "tasks": list(changes),
        "conflicts": conflicts,
        "summary": summary,
        "warnings": warning_messages(conflicts),
    }
