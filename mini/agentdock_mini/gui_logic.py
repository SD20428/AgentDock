"""GUI 에서 쓰는, 화면(tkinter)과 무관한 판단과 문자열 만들기.

tkinter 없이 import 할 수 있어서 tkinter 가 없는 환경에서도 테스트할 수 있다(tests/test_gui_logic.py).
gui.py 는 이 함수들의 결과를 위젯에 옮기기만 한다.
자동 흐름(pipeline) 이벤트를 글로 바꾸는 pipeline_event_lines 는 CLI(auto)도 함께 쓴다.
"""
from .actions import REPO_CREATED_MSG
from .db import RUN_STATUS_LABELS, STATUS_LABELS, task_label
from .overlap import josa

STATUS_COLORS = {
    "queued": "#6b7280",     # 회색
    "running": "#2563eb",    # 파랑
    "done": "#16a34a",       # 초록
    "failed": "#dc2626",     # 빨강
    "cancelled": "#d97706",  # 주황
    "merged": "#7c3aed",     # 보라
    "rejected": "#92400e",   # 갈색
    "conflict": "#be123c",   # 진홍
}
FINISHED_STATUSES = ("done", "failed", "cancelled")  # 끝나서 diff 를 다시 읽을 상태
MERGE_LIST_LIMIT = 15                                # 병합 확인 창에 보여 줄 파일 수


def status_label(status) -> str:
    """'running' → '실행 중'. 모르는 값은 그대로."""
    return STATUS_LABELS.get(status, status)


def task_row(task):
    """작업 표 한 줄: (ID, 제목, 에이전트, 상태, 브랜치)"""
    return (task_label(task["id"]), task["title"], task["agent"],
            status_label(task["status"]), task["branch"] or "-")


def status_bar_text(tasks, busy, idle="준비") -> str:
    """아래 상태 표시줄. busy: 이 창에서 시작한 실행 스레드가 살아 있는지.
    idle: 실행 중이 아닐 때 보여 줄 글(마지막 전체 작업 결과 요약 등)."""
    running = sum(1 for t in tasks if t["status"] == "running")
    return f"실행 중 {running}개" if running or busy else idle


def log_tag(stream):
    """로그 줄 색 태그: stderr(빨강), system(회색), 나머지는 기본색(None)."""
    return stream if stream in ("stderr", "system") else None


def diff_line_tag(line):
    if line.startswith("+") and not line.startswith("+++"):
        return "add"
    if line.startswith("-") and not line.startswith("---"):
        return "del"
    if line.startswith("@@"):
        return "hunk"
    return None


def diff_chunks(diff):
    """diff 문자열 → [(줄, 태그), ...]. 비어 있으면 안내 문구 한 줄."""
    chunks = [(line, diff_line_tag(line)) for line in diff.splitlines(keepends=True)]
    return chunks or [("변경된 파일이 없습니다.\n", None)]


def overlap_chunks(result):
    """check_project() 결과 → 겹침 경고 탭에 넣을 [(문자열, 태그), ...]"""
    s = result["summary"]
    chunks = [(f"검사한 작업: {', '.join(result['tasks']) or '없음'}\n"
               f"변경 파일 {s['files']}개, 겹치는 파일 {s['conflicts']}개\n\n", None)]
    if not result["warnings"]:
        chunks.append(("겹치는 파일이 없습니다. 어떤 순서로 병합해도 됩니다.\n", None))
    for w in result["warnings"]:
        chunks.append(("⚠ " + w + "\n", "warn"))
    return chunks


def merge_block_reason(task):
    """병합할 수 없으면 그 이유(경고 문구), 할 수 있으면 None."""
    if task["status"] != "done":
        return f"{josa(task_label(task['id']), '은', '는')} 완료 상태가 아닙니다."
    return None


def merge_confirm_message(task, files, limit=MERGE_LIST_LIMIT) -> str:
    """병합 승인 창 본문. 파일이 많으면 limit 개까지만 보여 준다."""
    listing = "\n".join(f"  {f}" for f in files[:limit]) or "  (변경 없음)"
    if len(files) > limit:
        listing += f"\n  ... 외 {len(files) - limit}개"
    return (f"{task_label(task['id'])} {task['title']}\n\n변경 파일:\n{listing}\n\n"
            "원본 저장소에 병합할까요?")


def default_project_name(path) -> str:
    """폴더 경로 → 프로젝트 이름 기본값(마지막 폴더 이름)."""
    return path.rstrip("/").split("/")[-1]


def parse_task_form(title, text, timeout_text):
    """작업 추가 창 입력 확인. (제목, 프롬프트/명령, 시간 제한) 또는 ValueError(안내 문구)."""
    title, text = title.strip(), text.strip()
    if not title or not text:
        raise ValueError("제목과 프롬프트/명령을 입력하세요.")
    try:
        timeout = float(timeout_text)
    except ValueError:
        raise ValueError("시간 제한은 숫자로 입력하세요.") from None
    return title, text, timeout


def parse_parallel(text) -> int:
    """'동시 실행' 칸 값 → 1 이상의 정수 또는 ValueError(안내 문구)."""
    try:
        value = int(str(text).strip())
    except ValueError:
        value = 0
    if value < 1:
        raise ValueError("동시 실행 수는 1 이상의 정수로 입력하세요.")
    return value


def close_needs_confirm(running_count, run_busy) -> bool:
    """창을 닫을 때 '실행 중인 작업을 취소하고 종료할까요?'를 물어야 하는지.

    이 창에서 시작한 실행이 돌고 있을 때만 묻는다(다른 터미널의 실행은 건드리지 않는다).
    """
    return running_count > 0 and run_busy


# ---------- 자동 흐름(pipeline) 이벤트 ----------

LOG_MARKS = {"stderr": "!", "system": "*"}


def _files(files):
    return ", ".join(files) if files else "-"


def pipeline_event_lines(kind, data):
    """pipeline 이벤트 하나 → 화면에 보여 줄 줄 목록(보여 줄 것이 없으면 빈 목록)."""
    if kind == "project":
        lines = [f"* {REPO_CREATED_MSG} ({data['path']})"] if data.get("created_repo") else []
        return lines + [f"* 프로젝트를 등록했습니다: {data['name']} ({data['path']}, 기준 브랜치 {data['base_branch']})"]
    if kind == "plan":
        return ([f"[관리 AI] 전체 작업을 하위 작업 {len(data['tasks'])}개로 나눴습니다 (run {data['run_id']})"]
                + [f"  {task_label(t['id'])} ({t['agent']}) {t['title']}" for t in data["tasks"]])
    if kind == "task_status":
        return [f"[{task_label(data['task_id'])}] 상태: {status_label(data['status'])}"]
    if kind == "log":
        return [f"[{task_label(data['task_id'])}]{LOG_MARKS.get(data['stream'], ' ')} {data['line']}"]
    if kind == "review":
        verdict = "승인" if data["approve"] else "거부"
        return [f"[관리 AI] {task_label(data['task_id'])} 검토: {verdict}"
                + (f" — {data['reason']}" if data.get("reason") else "")]
    if kind == "merge":
        label = task_label(data["task_id"])
        if data["merged"]:
            extra = " (충돌을 관리 AI가 해결)" if data.get("resolved_files") else ""
            return [f"[병합] {label} 병합했습니다{extra}"]
        if data.get("unresolved_files"):
            return [f"[병합] {label} 충돌을 해결하지 못했습니다: {_files(data['unresolved_files'])} "
                    "→ 병합을 취소하고 원래 상태로 되돌렸습니다"]
        return [f"[병합] {label} 병합하지 못했습니다(원본은 그대로)"]
    if kind == "conflict_resolved":
        return [f"[관리 AI] {task_label(data['task_id'])} 충돌 부분만 골라 해결했습니다: {_files(data['files'])}"]
    if kind == "needs_user":
        return ["! " + line for line in needs_user_message(data).splitlines()]
    if kind == "finished":
        lines = ["", f"run {data['run_id']} 결과: {RUN_STATUS_LABELS.get(data['status'], data['status'])}"
                 + (f" ({data['note']})" if data.get("note") else "")]
        for r in data["results"]:
            detail = r.get("merge") or r.get("reason") or r.get("review") or ""
            lines.append(f"  {task_label(r['task_id'])}  {status_label(r['status'])}  {r['title']}"
                         + (f"  — {detail}" if detail else ""))
        return lines
    return []


def needs_user_message(data) -> str:
    """충돌을 해결하지 못해 사용자 확인이 필요할 때 알림 본문(작업 ID, 충돌 파일, 직접 해결 방법)."""
    label = task_label(data["task_id"])
    return (f"사용자 확인 필요: {label} {data['title']}\n"
            f"이유: {data['reason']}\n"
            f"원본은 {label} 병합 전 상태 그대로이고, 브랜치 {data['branch']} 는 남겨 두었습니다.\n"
            f"직접 해결하려면: {data['how']}  (충돌 파일을 고친 뒤 git add, git commit)")


def run_finished_is_alert(data) -> bool:
    """자동 흐름이 끝났을 때 경고 창을 띄워야 하는지(완료가 아니면)."""
    return data.get("status") != "done"
