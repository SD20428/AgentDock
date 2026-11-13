"""에이전트 명령 만들기와 C 실행기(agentrun) 호출.

모든 작업은 반드시 bin/agentrun 을 거쳐 실행된다. agentrun 이 빌드되지 않았으면 실행을 거부한다.
"""
import json
import os
import shlex
import shutil
import subprocess
import sys
from pathlib import Path

MINI_DIR = Path(__file__).resolve().parent.parent


class RunnerError(Exception):
    """실행 준비 실패. 메시지는 사용자에게 그대로 보여 준다."""


def bin_path(name) -> Path:
    base = os.environ.get("AGENTDOCK_MINI_BIN")
    return (Path(base) if base else MINI_DIR / "bin") / name


def require_binary(name) -> Path:
    path = bin_path(name)
    if not (path.is_file() and os.access(path, os.X_OK)):
        raise RunnerError(f"{path} 파일이 없습니다. 먼저 mini 폴더에서 make 를 실행하세요.")
    return path


def ensure_built():
    """C 실행기(agentrun, overlap)가 없으면 make 로 빌드한다(앱 첫 실행용). 실패하면 RunnerError."""
    if all(bin_path(n).is_file() for n in ("agentrun", "overlap")):
        return False
    if os.environ.get("AGENTDOCK_MINI_BIN"):
        raise RunnerError(f"{bin_path('agentrun')} 파일이 없습니다(AGENTDOCK_MINI_BIN 폴더).")
    if not (shutil.which("make") and shutil.which("gcc")):
        raise RunnerError("C 실행기를 빌드할 gcc·make 가 없습니다. sudo apt install build-essential 후 다시 여세요.")
    proc = subprocess.run(["make", "-C", str(MINI_DIR), "all"], capture_output=True, text=True,
                          encoding="utf-8", errors="replace")
    if proc.returncode != 0:
        tail = (proc.stderr or proc.stdout).strip()[-600:]
        raise RunnerError(f"C 실행기 빌드에 실패했습니다:\n{tail}")
    return True


REAL_AIS = ("claude", "codex")


def default_ai():
    """auto·task add·GUI 의 기본 AI. 실제 AI 를 우선한다.

    AGENTDOCK_DEFAULT_AI(claude|codex|mock)가 있으면 그것, 없으면 설치된 claude → codex 순서.
    둘 다 없으면 None(부르는 쪽이 설치 안내를 보여 준다). mock 은 직접 고르거나 환경 변수로만 쓴다.
    """
    env = os.environ.get("AGENTDOCK_DEFAULT_AI")
    if env in REAL_AIS + ("mock",):
        return env
    for name in REAL_AIS:
        if shutil.which(name):
            return name
    return None


NO_AI_MSG = ("claude 나 codex CLI 가 설치돼 있지 않습니다. 둘 중 하나를 설치하고 로그인한 뒤 다시 실행하세요. "
             "(AI 없이 시연만 하려면 --manager mock --agent mock)")


def build_command(agent, text):
    """작업 종류별 실행 명령(인자 배열)을 만든다."""
    if agent == "claude":
        if not shutil.which("claude"):
            raise RunnerError("claude CLI 가 설치돼 있지 않습니다. mock 에이전트로 시연할 수 있습니다.")
        return ["claude", "-p", text, "--permission-mode", "acceptEdits"]
    if agent == "codex":
        if not shutil.which("codex"):
            raise RunnerError("codex CLI 가 설치돼 있지 않습니다. mock 에이전트로 시연할 수 있습니다.")
        # 작업자는 worktree 안의 파일을 고쳐야 하므로 쓰기 가능한 샌드박스를 명시한다
        # (설정에 따라 exec 기본값이 read-only 이면 파일을 고치지 못한다).
        return ["codex", "exec", "--sandbox", "workspace-write", text]
    if agent == "shell":
        try:
            cmd = shlex.split(text)
        except ValueError as e:
            raise RunnerError(f"명령을 나눌 수 없습니다: {e}") from e
        if not cmd:
            raise RunnerError("실행할 명령이 비어 있습니다.")
        return cmd
    if agent == "mock":
        return [sys.executable, "-m", "agentdock_mini.mock_agent", text]
    raise RunnerError(f"알 수 없는 에이전트: {agent}")


def child_env(task_label):
    """에이전트에게 넘길 환경변수. mock 에이전트가 worktree 안에서도 import 되도록 PYTHONPATH 를 더한다."""
    env = os.environ.copy()
    old = env.get("PYTHONPATH")
    env["PYTHONPATH"] = str(MINI_DIR) + (os.pathsep + old if old else "")
    env["PYTHONUNBUFFERED"] = "1"
    env["AGENTDOCK_TASK_ID"] = task_label
    return env


def run_agentrun(cmd, cwd, timeout, log_path, env, on_event, on_start=None):
    """agentrun 으로 cmd 를 실행하고 끝날 때까지 이벤트를 읽는다.

    on_event(event)  : JSON 이벤트 하나마다 호출
    on_start(popen)  : agentrun 프로세스가 시작되면 호출(취소용 PID 저장)
    반환값            : exit 이벤트(dict). error 이벤트가 있었으면 "error" 키에 메시지가 들어간다.
    """
    agentrun = require_binary("agentrun")
    args = [str(agentrun), "--cwd", str(cwd), "--log", str(log_path)]
    if timeout and timeout > 0:
        args += ["--timeout", f"{timeout:g}"]
    args += ["--", *cmd]

    proc = subprocess.Popen(args, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
                            stderr=subprocess.PIPE, env=env)
    if on_start:
        on_start(proc)

    result = None
    error = None
    with proc:
        for raw in proc.stdout:
            try:
                event = json.loads(raw.decode("utf-8", errors="replace"))
            except json.JSONDecodeError:
                continue
            if event.get("type") == "error":
                error = event.get("message")
            elif event.get("type") == "exit":
                result = event
            on_event(event)
        stderr = proc.stderr.read().decode("utf-8", errors="replace").strip()
        proc.wait()

    if result is None:  # agentrun 자체가 비정상 종료
        result = {"type": "exit", "code": proc.returncode, "signal": None,
                  "timed_out": False, "duration": 0}
        error = error or stderr or f"agentrun 이 비정상 종료했습니다(코드 {proc.returncode})"
    if error:
        result["error"] = error
    return result


def is_agentrun_process(pid) -> bool:
    """pid 가 지금 실행 중인 agentrun 인지 확인한다(PID 재사용 대비)."""
    if not pid:
        return False
    try:
        cmdline = Path(f"/proc/{int(pid)}/cmdline").read_bytes().split(b"\0")
    except OSError:
        return False
    return bool(cmdline) and cmdline[0].endswith(b"agentrun")
