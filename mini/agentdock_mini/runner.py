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


def build_command(agent, text):
    """작업 종류별 실행 명령(인자 배열)을 만든다."""
    if agent == "claude":
        if not shutil.which("claude"):
            raise RunnerError("claude CLI 가 설치돼 있지 않습니다. mock 에이전트로 시연할 수 있습니다.")
        return ["claude", "-p", text, "--permission-mode", "acceptEdits"]
    if agent == "codex":
        if not shutil.which("codex"):
            raise RunnerError("codex CLI 가 설치돼 있지 않습니다. mock 에이전트로 시연할 수 있습니다.")
        return ["codex", "exec", text]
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
