"""오프라인 시연용 가짜 관리 AI (manager="mock").

claude/codex 없이 전체 흐름을 시연하고 테스트하기 위한 결정적(항상 같은 답) 관리 AI다.
실제 AI와 똑같이 manager.py 가 만든 **프롬프트 문자열을 받아 텍스트로 답**한다.
프롬프트 안의 입력 데이터(JSON)를 읽어 답을 만들고, 답은 설명문 + ```json 코드 블록으로 감싸서
manager.py 의 JSON 추출·형식 검사 코드가 실제 AI 때와 같은 경로로 실행되게 한다.

규칙
  plan    : goal 을 줄바꿈, ",", " 그리고 " 로 나눠 조각마다 하위 작업 하나.
            {"title": 조각, "input": 조각, "agent": worker_agent}
  review  : diff 가 있으면 승인. 작업 지시(input)에 "거부" 가 있으면 거부(시연용).
  resolve : 충돌 블록을 "ours 다음에 theirs" 로 합친다. 양쪽이 같으면 하나만 남긴다.
            어느 쪽에든 "해결불가" 가 있으면 unresolvable(사용자 알림 시연용).
"""
import json
import re

DATA_BEGIN = "=== 입력 데이터 (JSON) ==="  # manager.DATA_BEGIN 과 같아야 한다

_SPLIT_RE = re.compile(r"\n|,| 그리고 ")


def _read_data(prompt):
    at = prompt.find(DATA_BEGIN)
    if at < 0:
        return None
    rest = prompt[at + len(DATA_BEGIN):].lstrip()
    try:
        value, _ = json.JSONDecoder().raw_decode(rest)
    except ValueError:
        return None
    return value if isinstance(value, dict) else None


def _wrap(note, value):
    return f"{note}\n```json\n{json.dumps(value, ensure_ascii=False, indent=2)}\n```\n"


def split_goal(goal):
    """goal 을 하위 작업 조각으로 나눈다(앞뒤 공백 제거, 빈 조각 제외)."""
    return [p.strip() for p in _SPLIT_RE.split(goal) if p.strip()]


def plan(data):
    agent = data.get("worker_agent", "mock")
    tasks = [{"title": p, "input": p, "agent": agent} for p in split_goal(data.get("goal", ""))]
    return _wrap(f"[mock 관리 AI] 전체 작업을 {len(tasks)}개로 나눴습니다.", {"tasks": tasks})


def review(data):
    diff = data.get("diff", "")
    if "거부" in data.get("input", ""):
        verdict = {"approve": False, "reason": "작업 지시에 '거부'가 있어 거부합니다(mock 시연)"}
    elif diff.strip():
        changed = sum(1 for l in diff.splitlines()
                      if l[:1] in "+-" and not l.startswith(("+++", "---")))
        verdict = {"approve": True, "reason": f"변경 {changed}줄을 확인했습니다(mock 승인)"}
    else:
        verdict = {"approve": False, "reason": "변경 없음"}
    return _wrap("[mock 관리 AI] 검토 결과입니다.", verdict)


def resolve(data):
    ours, theirs = data.get("ours", ""), data.get("theirs", "")
    if "해결불가" in ours or "해결불가" in theirs:
        return _wrap("[mock 관리 AI] 해결할 수 없습니다.",
                     {"unresolvable": "충돌 내용에 '해결불가' 표시가 있습니다(mock 시연)"})
    merged = ours if ours == theirs else ours + theirs
    return _wrap("[mock 관리 AI] 두 변경을 차례로 합쳤습니다.", {"resolved": merged})


HANDLERS = {"plan": plan, "review": review, "resolve": resolve}


def respond(prompt: str) -> str:
    """manager.py 의 프롬프트에 대한 답(텍스트). 알아볼 수 없는 프롬프트면 형식에 맞지 않는 답을 한다."""
    data = _read_data(prompt)
    handler = HANDLERS.get(data.get("request")) if data else None
    if handler is None:
        return "[mock 관리 AI] 요청을 이해하지 못했습니다."
    return handler(data)
