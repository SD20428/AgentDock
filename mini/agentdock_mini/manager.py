"""관리 AI: 작업 분할 · 변경 검토 · 충돌 부분 해결.

    plan_tasks(goal, project_path, manager, worker_agent, max_tasks) -> [{"title", "input", "agent"}, ...]
    review_task(task, diff, manager)                                -> {"approve": bool, "reason": str}
    resolve_conflict(path, text, context, manager)                  -> 해결한 전체 파일 내용 | None

관리 AI 종류(manager)
  "mock"   : mock_manager.respond() — 오프라인 결정적 동작(시연·테스트용)
  "claude" : claude -p "<프롬프트>" --output-format text  (쓰기 권한을 주지 않는다)
  "codex"  : codex exec --sandbox read-only "<프롬프트>"

세 종류 모두 같은 경로를 거친다:
  프롬프트 만들기(입력 데이터는 JSON 으로 넣음) → AI 호출 → 응답에서 첫 JSON 찾기 → 형식 검사
  → 형식이 틀리면 한 번 더 요청 → 그래도 틀리면 ManagerError.

관리 AI는 파일을 고치지 않고 답만 한다. 충돌 해결도 AI는 "블록 자리에 들어갈 코드"만 답하고,
파일을 합치는 일은 이 모듈(apply_resolutions)이 한다.

테스트·시연용 환경 변수
  AGENTDOCK_MANAGER_CLAUDE / AGENTDOCK_MANAGER_CODEX : 실행 파일 경로(기본: PATH 에서 찾음)
  AGENTDOCK_MANAGER_TIMEOUT                           : AI 한 번 호출의 시간 제한(초, 기본 180)
"""
import json
import os
import re
import signal
import subprocess
from dataclasses import dataclass
from pathlib import Path
from string import Template

from . import mock_manager
from .db import AGENTS

__all__ = ["ManagerError", "MANAGER_KINDS", "plan_tasks", "review_task", "resolve_conflict",
           "Segment", "split_conflicts", "apply_resolutions", "extract_json"]


class ManagerError(Exception):
    """관리 AI 호출 실패(설치 안 됨, 시간 초과, 응답 형식 오류). 메시지는 사용자에게 그대로 보여 준다."""


MANAGER_KINDS = ("mock", "claude", "codex")

DEFAULT_TIMEOUT = 180         # AI 한 번 호출의 시간 제한(초)
FILE_LIST_LIMIT = 200         # 분할 프롬프트에 넣는 프로젝트 파일 수
DIFF_LIMIT = 20_000           # 검토 프롬프트에 넣는 diff 글자 수
CONFLICT_FILE_LIMIT = 100_000 # 이보다 긴 파일은 AI에 보내지 않는다
CONTEXT_LINES = 10            # 충돌 블록 앞뒤로 함께 보내는 줄 수
ARG_LIMIT = 100_000           # 프롬프트가 이보다 크면(바이트) 명령 인자 대신 표준 입력으로 보낸다

DATA_BEGIN = "=== 입력 데이터 (JSON) ==="
DATA_END = "=== 입력 데이터 끝 ==="

# ---------------------------------------------------------------------------
# 프롬프트 (발표 자료에 그대로 인용할 수 있게 상수로 둔다)
# $이름 자리에 값이 들어간다. 입력 데이터는 JSON 으로 넣어 경계가 분명하다.
# ---------------------------------------------------------------------------

PLAN_PROMPT = Template("""\
당신은 여러 AI 작업자를 지휘하는 관리 AI입니다. 파일은 고치지 말고 계획만 답하세요.

입력 데이터의 goal(전체 목표)을 하위 작업으로 나누세요.
하위 작업 하나는 AI 작업자 한 명이 자기 Git 브랜치와 worktree 에서 혼자 처리하고,
끝나면 메인 브랜치에 차례로 병합합니다.

규칙
1. 하위 작업들이 서로 다른 파일을 고치도록 나눕니다. 같은 파일을 두 작업이 고치면 병합할 때 충돌합니다.
2. 각 하위 작업은 다른 하위 작업의 결과 없이 혼자 완료하고 검증할 수 있어야 합니다.
3. 하위 작업은 최대 $max_tasks개입니다. 나눌 필요가 없으면 1개도 괜찮습니다.
4. input 에는 작업자에게 그대로 전달할 구체적인 지시를 쓰고, 고칠 파일 경로를 적습니다.
5. agent 는 $agents 중 하나입니다. 특별한 이유가 없으면 "$worker_agent" 를 씁니다.
6. files 는 프로젝트의 파일 목록입니다(최대 $file_limit개, file_count 가 전체 개수).

$data_begin
$data
$data_end

설명 없이 다음 형식의 JSON 하나만 출력하세요.
{"tasks": [{"title": "짧은 제목", "input": "작업자에게 줄 구체적인 지시", "agent": "$worker_agent"}]}
""")

REVIEW_PROMPT = Template("""\
당신은 코드 변경을 검토하는 관리 AI입니다. 파일은 고치지 말고 판정만 답하세요.

AI 작업자가 끝낸 하위 작업의 변경(diff)이 지시(title, input)에 맞는지 검토해
메인 브랜치에 병합해도 되는지 정하세요.

다음 중 하나라도 있으면 거부합니다.
1. 지시와 무관한 변경
2. 비밀 정보(비밀번호, API 키, 토큰, 개인 키 등)
3. 지시에 없는 대량 삭제
해당하지 않고 지시를 수행했다면 승인합니다. diff 가 잘렸으면("생략됨") 보이는 부분으로 판단합니다.

$data_begin
$data
$data_end

설명 없이 다음 형식의 JSON 하나만 출력하세요.
{"approve": true 또는 false, "reason": "한두 문장의 이유"}
""")

RESOLVE_PROMPT = Template("""\
당신은 Git 병합 충돌을 해결하는 관리 AI입니다. 파일은 고치지 말고 답만 하세요.

입력 데이터는 파일 path 를 병합하다 생긴 충돌 블록 하나입니다.
- ours   : 기준 브랜치(base_branch)의 내용
- theirs : 작업 브랜치(branch)의 내용. 이 작업의 제목은 task_title, 지시는 task_input 입니다.
- base   : 두 브랜치의 공통 조상 내용(null 이면 없음)
- before, after : 충돌 블록 바로 앞뒤의 코드(참고용)

규칙
1. 두 변경의 의도를 모두 살린 코드만 출력합니다.
2. 충돌 블록 자리에 들어갈 내용만 씁니다. before 와 after 는 다시 쓰지 않습니다.
3. 충돌 표시(<<<<<<<, =======, >>>>>>>, |||||||)를 남기지 않습니다.
4. 두 변경이 모순돼 한쪽을 버려야 하거나 의도를 알 수 없으면 해결하지 말고 unresolvable 로 답합니다.

$data_begin
$data
$data_end

설명 없이 다음 두 형식 중 하나의 JSON 만 출력하세요.
{"resolved": "충돌 블록 자리에 들어갈 코드"}
{"unresolvable": "해결할 수 없는 이유"}
""")

RETRY_PROMPT = Template("""
[다시 요청] 이전 답변을 읽을 수 없었습니다: $error
설명이나 다른 글 없이, 위에서 지정한 형식의 JSON 하나만 출력하세요.
""")


def _fill(template, data, **extra):
    return template.substitute(data=json.dumps(data, ensure_ascii=False, indent=1),
                               data_begin=DATA_BEGIN, data_end=DATA_END, **extra)


# ---------------------------------------------------------------------------
# AI 호출
# ---------------------------------------------------------------------------

class _FormatError(Exception):
    """응답 형식이 틀림(다시 요청할 대상)."""


def _timeout():
    try:
        value = float(os.environ.get("AGENTDOCK_MANAGER_TIMEOUT", DEFAULT_TIMEOUT))
    except ValueError:
        return DEFAULT_TIMEOUT
    return value if value > 0 else DEFAULT_TIMEOUT


def _executable(kind):
    override = os.environ.get(f"AGENTDOCK_MANAGER_{kind.upper()}")
    if override:
        path = override
    else:
        import shutil
        path = shutil.which(kind)
    if not path or not (os.path.isfile(path) and os.access(path, os.X_OK)):
        raise ManagerError(f"{kind} 가 설치돼 있지 않습니다. 관리 AI를 mock 으로 바꿔 시연할 수 있습니다.")
    return path


def _cli_command(kind, exe, prompt):
    """(명령 인자, 표준 입력) — 프롬프트가 크면 인자 길이 제한을 피해 표준 입력으로 보낸다."""
    use_stdin = len(prompt.encode("utf-8")) > ARG_LIMIT
    if kind == "claude":
        # --permission-mode 를 주지 않는다: 비대화형(-p)에서 파일 쓰기는 승인받지 못해 실행되지 않는다.
        if use_stdin:
            return [exe, "-p", "--output-format", "text"], prompt
        return [exe, "-p", prompt, "--output-format", "text"], None
    # codex: 읽기 전용 샌드박스. "-" 는 프롬프트를 표준 입력에서 읽으라는 뜻.
    if use_stdin:
        return [exe, "exec", "--sandbox", "read-only", "-"], prompt
    return [exe, "exec", "--sandbox", "read-only", prompt], None


def _run_cli(kind, prompt, cwd):
    exe = _executable(kind)
    cmd, stdin_text = _cli_command(kind, exe, prompt)
    limit = _timeout()
    workdir = cwd if cwd and os.path.isdir(cwd) else None
    try:
        # 새 세션으로 띄워, 시간 초과 때 CLI 가 만든 하위 프로세스까지 함께 끝낸다.
        proc = subprocess.Popen(cmd, cwd=workdir, text=True, encoding="utf-8", errors="replace",
                                stdin=subprocess.PIPE if stdin_text is not None else subprocess.DEVNULL,
                                stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                                start_new_session=True)
    except OSError as e:
        raise ManagerError(f"{kind} 를 실행할 수 없습니다: {e}") from e
    try:
        out, err = proc.communicate(stdin_text, timeout=limit)
    except subprocess.TimeoutExpired:
        try:
            os.killpg(proc.pid, signal.SIGKILL)
        except ProcessLookupError:
            pass
        proc.communicate()
        raise ManagerError(f"{kind} 응답 시간이 초과됐습니다({limit:g}초)") from None
    if proc.returncode != 0:
        tail = (err or out or "").strip()[-300:]
        raise ManagerError(f"{kind} 실행 실패(종료 코드 {proc.returncode}): {tail}")
    return out


def _ask(manager, prompt, cwd):
    """관리 AI에게 프롬프트를 보내고 답(텍스트)을 받는다."""
    if manager == "mock":
        return mock_manager.respond(prompt)
    return _run_cli(manager, prompt, cwd)


def _ask_json(manager, prompt, cwd, validate):
    """답에서 JSON 을 찾아 validate 로 검사한다. 형식이 틀리면 한 번 더 요청한다."""
    current = prompt
    last = None
    for _ in range(2):
        raw = _ask(manager, current, cwd)
        try:
            return validate(extract_json(raw))
        except _FormatError as e:
            last = e
            current = prompt + RETRY_PROMPT.substitute(error=str(e))
    raise ManagerError(f"관리 AI({manager}) 응답 형식이 올바르지 않습니다: {last}")


def _check_manager(manager):
    if manager not in MANAGER_KINDS:
        raise ManagerError(f"알 수 없는 관리 AI: {manager} (가능: {', '.join(MANAGER_KINDS)})")


def extract_json(text):
    """응답 안의 첫 JSON 객체 또는 배열을 찾아 돌려준다(앞뒤 설명문, ``` 코드 블록 허용).

    찾지 못하면 _FormatError.
    """
    if not isinstance(text, str) or not text.strip():
        raise _FormatError("빈 응답")
    decoder = json.JSONDecoder()
    for m in re.finditer(r"[\[{]", text):
        try:
            value, _ = decoder.raw_decode(text, m.start())
        except ValueError:
            continue
        if isinstance(value, (dict, list)):
            return value
    raise _FormatError("응답에서 JSON 객체나 배열을 찾지 못했습니다")


# ---------------------------------------------------------------------------
# 1) 작업 분할
# ---------------------------------------------------------------------------

def _project_files(project_path):
    """(앞 FILE_LIST_LIMIT 개 파일, 전체 개수). Git 저장소면 git ls-files, 아니면 폴더를 훑는다."""
    try:
        out = subprocess.run(["git", "ls-files"], cwd=project_path, capture_output=True,
                             text=True, timeout=30)
        if out.returncode == 0:
            files = [l for l in out.stdout.splitlines() if l]
            return files[:FILE_LIST_LIMIT], len(files)
    except (OSError, subprocess.SubprocessError):
        pass
    files = []
    root = Path(project_path)
    if root.is_dir():
        for dirpath, dirnames, filenames in os.walk(root):
            dirnames[:] = sorted(d for d in dirnames if d != ".git")
            for name in sorted(filenames):
                files.append(str((Path(dirpath) / name).relative_to(root)))
    return files[:FILE_LIST_LIMIT], len(files)


def _allowed_agents(worker_agent):
    """관리 AI가 고를 수 있는 작업자. shell 은 사용자가 직접 shell 을 고른 경우에만 허용한다
    (관리 AI의 답이 그대로 쉘 명령으로 실행되는 것을 막는다)."""
    return tuple(a for a in AGENTS if a != "shell" or worker_agent == "shell")


def _clean_plan(data, worker_agent, max_tasks):
    """분할 결과 검증: 빈 값·중복 제목 제거, 허용되지 않은 agent 대체, 개수 자르기."""
    if isinstance(data, dict):
        data = data.get("tasks")
    if not isinstance(data, list):
        raise _FormatError('{"tasks": [...]} 형식이 아닙니다')
    tasks, seen = [], set()
    for item in data:
        if not isinstance(item, dict):
            continue
        title = item.get("title")
        text = item.get("input")
        title = title.strip() if isinstance(title, str) else ""
        text = text.strip() if isinstance(text, str) else ""
        if not title or not text or title in seen:
            continue
        agent = item.get("agent")
        if agent not in _allowed_agents(worker_agent):
            agent = worker_agent
        seen.add(title)
        tasks.append({"title": title, "input": text, "agent": agent})
        if len(tasks) == max_tasks:
            break
    return tasks


def plan_tasks(goal: str, project_path: str, manager: str = "mock",
               worker_agent: str = "mock", max_tasks: int = 5) -> list:
    """전체 작업(goal)을 하위 작업으로 나눈다.

    반환: [{"title": str, "input": str, "agent": str}, ...]  (1개 이상, max_tasks 이하)
    실패하면 ManagerError.
    """
    _check_manager(manager)
    if worker_agent not in AGENTS:
        raise ManagerError(f"알 수 없는 작업자 에이전트: {worker_agent} (가능: {', '.join(AGENTS)})")
    if not isinstance(goal, str) or not goal.strip():
        raise ManagerError("전체 작업 내용이 비어 있습니다")
    if not isinstance(max_tasks, int) or max_tasks < 1:
        raise ManagerError("max_tasks 는 1 이상이어야 합니다")

    files, count = _project_files(project_path)
    data = {"request": "plan", "goal": goal.strip(), "max_tasks": max_tasks,
            "worker_agent": worker_agent, "file_count": count, "files": files}
    prompt = _fill(PLAN_PROMPT, data, max_tasks=max_tasks, agents="|".join(_allowed_agents(worker_agent)),
                   worker_agent=worker_agent, file_limit=FILE_LIST_LIMIT)
    tasks = _ask_json(manager, prompt, project_path,
                      lambda d: _clean_plan(d, worker_agent, max_tasks))
    if not tasks:
        raise ManagerError("관리 AI가 유효한 하위 작업을 하나도 만들지 못했습니다")
    return tasks


# ---------------------------------------------------------------------------
# 2) 변경 검토
# ---------------------------------------------------------------------------

def _clean_review(data):
    if not isinstance(data, dict) or not isinstance(data.get("approve"), bool):
        raise _FormatError('{"approve": true|false, "reason": "..."} 형식이 아닙니다')
    reason = data.get("reason")
    reason = reason.strip() if isinstance(reason, str) else ""
    return {"approve": data["approve"], "reason": reason or ("승인" if data["approve"] else "거부")}


def _shorten_diff(diff):
    if len(diff) <= DIFF_LIMIT:
        return diff
    return diff[:DIFF_LIMIT] + f"\n... (이하 {len(diff) - DIFF_LIMIT}자 생략됨)\n"


def review_task(task: dict, diff: str, manager: str = "mock") -> dict:
    """완료된 하위 작업의 변경을 검토한다.

    task: db 의 작업 행(dict: id, title, prompt_or_command, status ...)
    반환: {"approve": bool, "reason": str}. 실패하면 ManagerError.
    """
    _check_manager(manager)
    task = dict(task)
    # AI에 묻기 전에 규칙으로 바로 판정하는 경우
    if not isinstance(diff, str) or not diff.strip():
        return {"approve": False, "reason": "변경 없음"}
    status = task.get("status")
    if status != "done":
        return {"approve": False, "reason": f"완료(done) 상태가 아닌 작업입니다: {status}"}

    data = {"request": "review", "title": task.get("title") or "",
            "input": task.get("prompt_or_command") or "", "diff": _shorten_diff(diff)}
    return _ask_json(manager, _fill(REVIEW_PROMPT, data), task.get("worktree_path"), _clean_review)


# ---------------------------------------------------------------------------
# 3) 충돌 부분만 해결
# ---------------------------------------------------------------------------

@dataclass
class Segment:
    """split_conflicts 의 결과 조각.

    kind == "text"     : text 는 원문 그대로(충돌 블록 밖)
    kind == "conflict" : ours/theirs(/base) 는 각 쪽 내용(줄바꿈 포함), text 는 표시 줄까지 포함한 원문
    """
    kind: str
    text: str
    ours: str = ""
    theirs: str = ""
    base: str = None
    ours_label: str = ""
    theirs_label: str = ""
    eol: str = "\n"          # 이 블록의 줄바꿈 문자(CRLF 파일이면 "\r\n")
    at_eof: bool = False     # 끝 표시(>>>>>>>) 줄이 파일 마지막이고 줄바꿈이 없음


def _marker(line, mark):
    """line 이 충돌 표시 mark(7글자)로 시작하는 표시 줄이면 표시 뒤의 이름(없으면 ""), 아니면 None."""
    if not line.startswith(mark):
        return None
    rest = line[len(mark):]
    body = rest.rstrip("\r\n")
    if body == "":
        return ""
    if body.startswith(" ") and mark != "=======":
        return body[1:]
    return None


def split_conflicts(text: str):
    """파일 내용을 일반 구간과 충돌 블록으로 나눈다. 표시가 짝이 맞지 않으면 None.

    지원 형식: 기본(<<<<<<< / ======= / >>>>>>>)과 diff3(||||||| base 구간 포함).
    일반 구간의 "=======" 한 줄(예: 마크다운 제목 밑줄)은 블록 밖이면 그냥 글로 본다.
    """
    segments = []
    plain = []
    state = None   # None | "ours" | "base" | "theirs"
    cur = None
    raw = []
    for line in text.splitlines(keepends=True):
        start = _marker(line, "<<<<<<<")
        mid = _marker(line, "=======")
        bar = _marker(line, "|||||||")
        end = _marker(line, ">>>>>>>")
        if state is None:
            if start is not None:
                if plain:
                    segments.append(Segment("text", "".join(plain)))
                    plain = []
                cur = {"ours": [], "base": None, "theirs": [], "ours_label": start,
                       "eol": "\r\n" if line.endswith("\r\n") else "\n"}
                raw = [line]
                state = "ours"
            elif end is not None or bar is not None:
                return None            # 시작 표시 없는 끝/기준 표시
            else:
                plain.append(line)
            continue

        raw.append(line)
        if start is not None:
            return None                # 블록 안에서 다시 시작(중첩)
        if state == "ours":
            if bar is not None:
                cur["base"] = []
                state = "base"
            elif mid is not None:
                state = "theirs"
            elif end is not None:
                return None            # ======= 없이 끝남
            else:
                cur["ours"].append(line)
        elif state == "base":
            if mid is not None:
                state = "theirs"
            elif bar is not None or end is not None:
                return None
            else:
                cur["base"].append(line)
        else:  # theirs
            if end is not None:
                segments.append(Segment(
                    "conflict", "".join(raw), ours="".join(cur["ours"]),
                    theirs="".join(cur["theirs"]),
                    base=None if cur["base"] is None else "".join(cur["base"]),
                    ours_label=cur["ours_label"], theirs_label=end, eol=cur["eol"],
                    at_eof=not line.endswith("\n")))
                state, cur, raw = None, None, []
            elif mid is not None or bar is not None:
                return None
            else:
                cur["theirs"].append(line)
    if state is not None:
        return None                    # 끝 표시 없이 파일이 끝남
    if plain:
        segments.append(Segment("text", "".join(plain)))
    return segments


def _fit_resolution(seg, resolved):
    """해결 코드의 줄바꿈을 블록에 맞춘다(CRLF 파일, 마지막 줄 개행 없음)."""
    body = resolved.replace("\r\n", "\n")
    if body and not body.endswith("\n"):
        body += "\n"
    if seg.at_eof and body.endswith("\n"):
        body = body[:-1]               # 원래 파일 끝에 개행이 없었다
    if seg.eol == "\r\n":
        body = body.replace("\n", "\r\n")
    return body


def apply_resolutions(segments, resolutions) -> str:
    """일반 구간은 원문 그대로, 충돌 블록은 resolutions(블록 순서대로의 코드)로 바꿔 이어 붙인다."""
    blocks = [s for s in segments if s.kind == "conflict"]
    if len(blocks) != len(resolutions):
        raise ValueError(f"충돌 블록 {len(blocks)}개에 해결 코드 {len(resolutions)}개")
    out = []
    it = iter(resolutions)
    for seg in segments:
        out.append(seg.text if seg.kind == "text" else _fit_resolution(seg, next(it)))
    return "".join(out)


_MARKER_RE = re.compile(r"^(<<<<<<<|>>>>>>>|\|\|\|\|\|\|\|)( |\r?$)", re.M)
_MID_RE = re.compile(r"^=======\r?$", re.M)


def has_conflict_markers(text, include_separator=False) -> bool:
    if _MARKER_RE.search(text):
        return True
    return bool(include_separator and _MID_RE.search(text))


def _context_lines(text, last):
    lines = text.splitlines(keepends=True)
    return "".join(lines[-CONTEXT_LINES:] if last else lines[:CONTEXT_LINES])


def _clean_resolution(data):
    if isinstance(data, dict):
        if isinstance(data.get("resolved"), str):
            if has_conflict_markers(data["resolved"], include_separator=True):
                raise _FormatError("해결 코드에 충돌 표시가 남아 있습니다")
            return ("resolved", data["resolved"])
        if "unresolvable" in data:
            return ("unresolvable", str(data["unresolvable"]))
    raise _FormatError('{"resolved": "..."} 또는 {"unresolvable": "..."} 형식이 아닙니다')


def resolve_conflict(path: str, text: str, context: dict, manager: str = "mock"):
    """충돌 표시가 들어 있는 파일 내용 text 의 충돌 블록만 해결한 전체 내용을 돌려준다.

    충돌 블록마다 따로 AI에 묻고, 일반 구간은 AI에게 보내거나 다시 쓰게 하지 않는다.
    블록 하나라도 해결할 수 없거나, AI 호출이 실패하거나, 결과에 충돌 표시가 남으면 None
    (부분 해결 금지). 예외를 던지지 않는다.
    """
    try:
        return _resolve(path, text, context or {}, manager)
    except Exception:  # noqa: BLE001 - 약속: 실패는 None(사용자에게 알림)으로 처리
        return None


def _resolve(path, text, context, manager):
    if manager not in MANAGER_KINDS or not isinstance(text, str):
        return None
    if "\x00" in text or len(text) > CONFLICT_FILE_LIMIT:
        return None                    # 바이너리이거나 너무 큰 파일은 AI에 보내지 않는다
    segments = split_conflicts(text)
    if segments is None:
        return None
    resolutions = []
    for i, seg in enumerate(segments):
        if seg.kind != "conflict":
            continue
        before = segments[i - 1].text if i > 0 and segments[i - 1].kind == "text" else ""
        after = (segments[i + 1].text
                 if i + 1 < len(segments) and segments[i + 1].kind == "text" else "")
        data = {"request": "resolve", "path": path,
                "base_branch": context.get("base_branch", ""), "branch": context.get("branch", ""),
                "task_title": context.get("task_title", ""), "task_input": context.get("task_input", ""),
                "ours_label": seg.ours_label, "theirs_label": seg.theirs_label,
                "before": _context_lines(before, last=True), "ours": seg.ours,
                "base": seg.base, "theirs": seg.theirs, "after": _context_lines(after, last=False)}
        try:
            verdict, value = _ask_json(manager, _fill(RESOLVE_PROMPT, data), None,
                                       _clean_resolution)
        except ManagerError:
            return None
        if verdict != "resolved":
            return None
        resolutions.append(value)
    result = apply_resolutions(segments, resolutions)
    if has_conflict_markers(result):
        return None
    return result
