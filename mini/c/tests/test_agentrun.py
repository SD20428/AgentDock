"""agentrun / overlap 통합 테스트 (make test 에서 실행).

C 프로그램을 실제로 실행해 JSON Lines 출력과 종료 코드를 확인한다.

환경 변수
  AGENTRUN_BIN_DIR   검사할 바이너리 폴더 (기본: mini/bin). make sanitize 는 bin/san 을 넘긴다.
  AGENTRUN_SANITIZE  1 이면 C 프로그램 stderr 에 ASan/UBSan/LSan 보고가 있을 때 실패로 본다.
"""
import json
import os
import signal
import subprocess
import sys
import tempfile
import time
import unittest
from pathlib import Path

MINI = Path(__file__).resolve().parents[2]
BIN_DIR = Path(os.environ.get("AGENTRUN_BIN_DIR") or (MINI / "bin"))
if not BIN_DIR.is_absolute():
    BIN_DIR = MINI / BIN_DIR
AGENTRUN = BIN_DIR / "agentrun"
OVERLAP = BIN_DIR / "overlap"
SANITIZE = os.environ.get("AGENTRUN_SANITIZE") == "1"

SANITIZER_MARKERS = (b"ERROR: AddressSanitizer", b"ERROR: LeakSanitizer",
                     b"runtime error:", b"SUMMARY: UndefinedBehaviorSanitizer")


def check_sanitizer(stderr):
    """sanitize 빌드에서 ASan/UBSan/LSan 보고가 있으면 AssertionError."""
    if SANITIZE and stderr and any(m in stderr for m in SANITIZER_MARKERS):
        raise AssertionError("sanitizer 보고:\n" + stderr.decode("utf-8", "replace"))


def parse_events(data):
    return [json.loads(line) for line in data.decode("utf-8").splitlines()]


def run_agentrun(*args, timeout=30, input=None):
    proc = subprocess.run([str(AGENTRUN), *args], capture_output=True, timeout=timeout,
                          input=input)
    check_sanitizer(proc.stderr)
    return proc.returncode, parse_events(proc.stdout)


def out_lines(events, stream=None):
    return [e["line"] for e in events
            if e["type"] == "out" and (stream is None or e["stream"] == stream)]


@unittest.skipUnless(AGENTRUN.exists(), "먼저 make 를 실행하세요")
class AgentrunTest(unittest.TestCase):
    def test_echo_becomes_out_event(self):
        code, events = run_agentrun("--", "echo", "hello")
        self.assertEqual(code, 0)
        self.assertEqual(events[0]["type"], "start")
        self.assertIsInstance(events[0]["pid"], int)
        self.assertEqual(out_lines(events, "stdout"), ["hello"])
        self.assertEqual(events[-1]["type"], "exit")
        self.assertEqual(events[-1]["code"], 0)
        self.assertFalse(events[-1]["timed_out"])

    def test_stdout_and_stderr_are_separated(self):
        code, events = run_agentrun("--", "sh", "-c", "echo out; echo err >&2; exit 3")
        self.assertEqual(code, 3)
        self.assertEqual(out_lines(events, "stdout"), ["out"])
        self.assertEqual(out_lines(events, "stderr"), ["err"])
        self.assertEqual(events[-1]["code"], 3)

    def test_timeout_returns_124(self):
        start = time.monotonic()
        code, events = run_agentrun("--timeout", "1", "--", "sleep", "10")
        self.assertEqual(code, 124)
        self.assertTrue(events[-1]["timed_out"])
        self.assertLess(time.monotonic() - start, 6)

    def test_timeout_kills_process_ignoring_sigterm(self):
        # SIGTERM 을 무시하는 프로그램은 3초 뒤 SIGKILL 로 끝난다.
        code, events = run_agentrun(
            "--timeout", "0.5", "--", "sh", "-c", "trap '' TERM; while :; do sleep 0.1; done")
        self.assertEqual(code, 124)
        self.assertTrue(events[-1]["timed_out"])
        self.assertEqual(events[-1]["signal"], signal.SIGKILL)

    def test_missing_command_returns_127(self):
        code, events = run_agentrun("--", "no-such-command-agentdock")
        self.assertEqual(code, 127)
        self.assertEqual(events[0]["type"], "error")
        self.assertIn("no-such-command-agentdock", events[0]["message"])
        self.assertEqual(events[-1]["code"], 127)

    def test_special_characters_are_valid_json(self):
        text = 'say "hi" \\ back\\slash 한글 출력 \t tab'
        code, events = run_agentrun("--", "printf", "%s\\n", text)
        self.assertEqual(code, 0)
        self.assertEqual(out_lines(events), [text])

    def test_control_characters_are_escaped(self):
        code, events = run_agentrun("--", "printf", "a\\001b\\033[0mc\\n")
        self.assertEqual(out_lines(events), ["a\x01b\x1b[0mc"])

    def test_long_line_is_truncated(self):
        code, events = run_agentrun("--", sys.executable, "-c", "print('가' * 40000); print('next')")
        self.assertEqual(code, 0)
        outs = [e for e in events if e["type"] == "out"]
        self.assertTrue(outs[0].get("truncated"))
        self.assertLessEqual(len(outs[0]["line"].encode("utf-8")), 64 * 1024)
        self.assertEqual(outs[1]["line"], "next")

    def test_last_line_without_newline(self):
        code, events = run_agentrun("--", "printf", "no newline")
        self.assertEqual(out_lines(events), ["no newline"])

    def test_cwd_and_log_file(self):
        with tempfile.TemporaryDirectory() as d:
            log = Path(d) / "run.jsonl"
            code, events = run_agentrun("--cwd", d, "--log", str(log), "--", "pwd")
            self.assertEqual(out_lines(events), [os.path.realpath(d)])
            logged = [json.loads(l) for l in log.read_text(encoding="utf-8").splitlines()]
            self.assertEqual([e["type"] for e in logged], [e["type"] for e in events])

    def test_bad_cwd_returns_127(self):
        code, events = run_agentrun("--cwd", "/no/such/dir", "--", "true")
        self.assertEqual(code, 127)
        self.assertEqual(events[0]["type"], "error")

    def test_sigterm_cancels_whole_group(self):
        marker = "agentdock-cancel-test-%d" % os.getpid()
        script = f"sleep 60 & exec -a {marker} sleep 60"
        with subprocess.Popen([str(AGENTRUN), "--", "bash", "-c", script],
                              stdout=subprocess.PIPE, stderr=subprocess.PIPE) as proc:
            first = json.loads(proc.stdout.readline())
            self.assertEqual(first["type"], "start")
            pgid = first["pid"]
            time.sleep(0.3)
            proc.send_signal(signal.SIGTERM)
            out, err = proc.communicate(timeout=10)
            rest = parse_events(out)
        check_sanitizer(err)
        self.assertTrue(rest[-1].get("cancelled"))
        time.sleep(0.2)
        with self.assertRaises(ProcessLookupError):
            os.killpg(pgid, 0)  # 그룹에 남은 프로세스가 없다


@unittest.skipUnless(OVERLAP.exists(), "먼저 make 를 실행하세요")
class OverlapTest(unittest.TestCase):
    def run_overlap(self, text):
        proc = subprocess.run([str(OVERLAP)], input=text.encode("utf-8"),
                              capture_output=True, timeout=30)
        check_sanitizer(proc.stderr)
        self.assertEqual(proc.returncode, 0)
        return [json.loads(l) for l in proc.stdout.decode("utf-8").splitlines()]

    def test_reports_shared_files(self):
        out = self.run_overlap("@task t1\nsrc/app.py\nREADME.md\n@task t2\ndocs/a.md\n"
                               "@task t3\nsrc/app.py\n")
        self.assertEqual(out[0], {"path": "src/app.py", "tasks": ["t1", "t3"]})
        self.assertEqual(out[-1], {"type": "summary", "files": 3, "conflicts": 1})

    def test_no_conflicts(self):
        out = self.run_overlap("@task t1\na\n@task t2\nb\n")
        self.assertEqual(out, [{"type": "summary", "files": 2, "conflicts": 0}])

    def test_many_files_and_special_paths(self):
        lines = ["@task t1"] + [f"f{i}.txt" for i in range(5000)]
        lines += ["@task t2", "f4999.txt", '이상한 "경로"\\파일.txt', "@task t3", '이상한 "경로"\\파일.txt']
        out = self.run_overlap("\n".join(lines) + "\n")
        paths = {o["path"]: o["tasks"] for o in out if "path" in o}
        self.assertEqual(paths["f4999.txt"], ["t1", "t2"])
        self.assertEqual(paths['이상한 "경로"\\파일.txt'], ["t2", "t3"])
        self.assertEqual(out[-1]["files"], 5001)

    def test_duplicate_path_in_same_task_counts_once(self):
        out = self.run_overlap("@task t1\na\na\n")
        self.assertEqual(out, [{"type": "summary", "files": 1, "conflicts": 0}])


if __name__ == "__main__":
    unittest.main()
