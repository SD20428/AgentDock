"""시연용 가짜 AI 에이전트.

    python -m agentdock_mini.mock_agent "<프롬프트>"

 - 1~3초 동안 진행 로그를 출력한다(AGENTDOCK_MOCK_DELAY 로 시간을 바꿀 수 있다).
 - 프롬프트에 파일 경로(예: notes.txt, src/app.py)가 있으면 그 파일 끝에 한 줄을 덧붙인다.
   경로가 없으면 mock_notes/<작업ID>.md 를 만든다.
 - 프롬프트에 '실패' 또는 'fail' 이 있으면 오류를 출력하고 종료 코드 1로 끝난다.
현재 폴더(= 작업의 worktree)만 고친다.
"""
import os
import random
import re
import sys
import time
from pathlib import Path

PATH_RE = re.compile(r"(?<![A-Za-z0-9_./-])([A-Za-z0-9_.-]+(?:/[A-Za-z0-9_.-]+)*\.[A-Za-z][A-Za-z0-9]*)")
# 파일 종류별 주석 기호(덧붙인 줄이 그 언어의 문법을 깨지 않게)
COMMENT = {".py": "# ", ".sh": "# ", ".c": "// ", ".h": "// ", ".js": "// ", ".ts": "// ",
           ".java": "// ", ".css": "/* "}
STEPS = ["요청을 읽는 중", "프로젝트 파일을 살펴보는 중", "변경 내용을 작성하는 중", "결과를 검토하는 중"]


def find_paths(prompt):
    """프롬프트에서 안전한 상대 경로만 골라낸다('..' 이 들어간 경로는 제외)."""
    paths = []
    for p in PATH_RE.findall(prompt):
        if ".." in Path(p).parts or p in paths:
            continue
        paths.append(p)
    return paths


def main(argv):
    prompt = " ".join(argv[1:]).strip()
    task = os.environ.get("AGENTDOCK_TASK_ID", "t0")
    delay = float(os.environ.get("AGENTDOCK_MOCK_DELAY", random.uniform(1.0, 3.0)))

    print(f"[mock {task}] 프롬프트: {prompt}", flush=True)
    for i, step in enumerate(STEPS, 1):
        time.sleep(delay / len(STEPS))
        print(f"[mock {task}] {i}/{len(STEPS)} {step}...", flush=True)

    if "실패" in prompt or "fail" in prompt.lower():
        print(f"[mock {task}] 오류: 요청에 따라 일부러 실패합니다", file=sys.stderr, flush=True)
        return 1

    targets = find_paths(prompt) or [f"mock_notes/{task}.md"]
    root = Path.cwd().resolve()
    for rel in targets:
        target = (root / rel).resolve()
        if root not in target.parents:
            print(f"[mock {task}] 작업 폴더 밖의 경로는 건너뜁니다: {rel}", file=sys.stderr, flush=True)
            continue
        target.parent.mkdir(parents=True, exist_ok=True)
        existed = target.exists()
        prefix = COMMENT.get(target.suffix, "- ")
        suffix = " */" if prefix == "/* " else ""
        with open(target, "a", encoding="utf-8") as f:
            f.write(f"{prefix}{task}: {prompt}{suffix}\n")
        print(f"[mock {task}] {'수정' if existed else '생성'}: {rel}", flush=True)

    print(f"[mock {task}] 완료", flush=True)
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
