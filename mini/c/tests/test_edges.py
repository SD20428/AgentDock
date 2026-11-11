"""agentrun / overlap 경계 테스트 (make test, make sanitize 에서 실행).

test_agentrun.py 의 기본 동작 테스트에 더해, 명세(product.md 3-1, 3-2)의 모서리 경우를 확인한다.
바이너리 위치와 sanitizer 검사는 test_agentrun.py 와 같은 환경 변수를 따른다.
"""
import json
import os
import signal
import subprocess
import sys
import tempfile
import time
import unittest

from test_agentrun import (AGENTRUN, OVERLAP, SANITIZE, check_sanitizer, out_lines,
                           parse_events, run_agentrun)

MAX_LINE = 64 * 1024
# sanitize 빌드는 느리므로 시간 한도를 넉넉히 준다.
SLOW = 3 if SANITIZE else 1


def group_gone(pgid, wait=2.0):
    """프로세스 그룹에 남은 프로세스가 없어질 때까지 최대 wait 초 기다린다."""
    until = time.monotonic() + wait
    while time.monotonic() < until:
        try:
            os.killpg(pgid, 0)
        except ProcessLookupError:
            return True
        time.sleep(0.05)
    return False


def start_pid(events):
    assert events[0]["type"] == "start", events[0]
    return events[0]["pid"]


class Popen:
    """agentrun 을 띄우고 start 이벤트(와 원하면 특정 out 줄)까지 읽는 도우미."""

    def __init__(self, *args):
        self.proc = subprocess.Popen([str(AGENTRUN), *args],
                                     stdout=subprocess.PIPE, stderr=subprocess.PIPE)
        first = json.loads(self.proc.stdout.readline())
        assert first["type"] == "start", first
        self.pgid = first["pid"]
        self.events = [first]

    def wait_line(self, text, limit=10):
        until = time.monotonic() + limit
        while time.monotonic() < until:
            raw = self.proc.stdout.readline()
            if not raw:
                break
            ev = json.loads(raw)
            self.events.append(ev)
            if ev.get("type") == "out" and ev.get("line") == text:
                return
        raise AssertionError(f"{text!r} 줄이 나오지 않았습니다: {self.events}")

    def finish(self, timeout=15):
        out, err = self.proc.communicate(timeout=timeout)
        check_sanitizer(err)
        self.events += parse_events(out)
        return self.proc.returncode, self.events


@unittest.skipUnless(AGENTRUN.exists(), "먼저 make 를 실행하세요")
class AgentrunOutputEdges(unittest.TestCase):
    def test_no_output_at_all(self):
        code, events = run_agentrun("--", "true")
        self.assertEqual(code, 0)
        self.assertEqual([e["type"] for e in events], ["start", "exit"])

    def test_no_output_nonzero_exit(self):
        code, events = run_agentrun("--", "false")
        self.assertEqual(code, 1)
        self.assertEqual([e["type"] for e in events], ["start", "exit"])
        self.assertEqual(events[-1]["code"], 1)

    def test_hundred_thousand_lines_fast(self):
        n = 100_000
        start = time.monotonic()
        code, events = run_agentrun(
            "--", sys.executable, "-c",
            f"import sys\nsys.stdout.write(''.join('%d\\n' % i for i in range({n})))",
            timeout=60)
        elapsed = time.monotonic() - start
        self.assertEqual(code, 0)
        lines = out_lines(events, "stdout")
        self.assertEqual(len(lines), n)
        self.assertEqual(lines[0], "0")
        self.assertEqual(lines[-1], str(n - 1))
        self.assertEqual(lines, [str(i) for i in range(n)])  # 순서·누락 없음
        self.assertLess(elapsed, 20 * SLOW)

    def test_both_streams_flooding_do_not_deadlock(self):
        # 두 스트림을 동시에 많이 써도 poll 로 함께 읽어 막히지 않는다.
        script = ("import sys\n"
                  "for i in range(50000):\n"
                  "    sys.stdout.write('o%d\\n' % i)\n"
                  "    sys.stderr.write('e%d\\n' % i)\n")
        code, events = run_agentrun("--", sys.executable, "-c", script, timeout=60)
        self.assertEqual(code, 0)
        self.assertEqual(out_lines(events, "stdout"), ["o%d" % i for i in range(50000)])
        self.assertEqual(out_lines(events, "stderr"), ["e%d" % i for i in range(50000)])

    def test_line_of_exactly_64kb_is_not_truncated(self):
        # 명세: 64KB를 "넘으면" 자른다. 정확히 64KB 인 줄은 그대로 나와야 한다.
        code, events = run_agentrun(
            "--", sys.executable, "-c", f"print('a' * {MAX_LINE}); print('next')")
        self.assertEqual(code, 0)
        outs = [e for e in events if e["type"] == "out"]
        self.assertEqual(len(outs[0]["line"]), MAX_LINE)
        self.assertFalse(outs[0].get("truncated"), "정확히 64KB 인 줄에 truncated 가 붙었습니다")
        self.assertEqual(outs[1]["line"], "next")

    def test_line_of_64kb_plus_one_is_truncated(self):
        code, events = run_agentrun(
            "--", sys.executable, "-c", f"print('a' * {MAX_LINE + 1}); print('next')")
        outs = [e for e in events if e["type"] == "out"]
        self.assertTrue(outs[0].get("truncated"))
        self.assertEqual(len(outs[0]["line"]), MAX_LINE)
        self.assertEqual(outs[1]["line"], "next")
        self.assertEqual(len(outs), 2)  # 잘린 나머지는 따로 나오지 않는다

    def test_exact_64kb_line_with_crlf_is_not_truncated(self):
        code, events = run_agentrun(
            "--", sys.executable, "-c",
            f"import sys; sys.stdout.buffer.write(b'a' * {MAX_LINE} + b'\\r\\nnext\\r\\n')")
        outs = [e for e in events if e["type"] == "out"]
        self.assertTrue(outs[0]["line"] == "a" * MAX_LINE, "CRLF 64KB 줄 내용이 다릅니다")
        self.assertFalse(outs[0].get("truncated"), "CRLF 로 끝난 64KB 줄에 truncated 가 붙었습니다")
        self.assertEqual(outs[1]["line"], "next")

    def test_truncation_respects_4byte_utf8_boundary(self):
        # 'a' 1바이트 + 4바이트 글자들: 65536 바이트 지점이 글자 한가운데에 온다.
        code, events = run_agentrun(
            "--", sys.executable, "-c",
            "import sys; sys.stdout.buffer.write(('a' + '\\U0001F600' * 20000 + '\\n').encode())")
        out = [e for e in events if e["type"] == "out"][0]
        self.assertTrue(out.get("truncated"))
        raw = out["line"].encode("utf-8")  # json.loads 가 성공했고 다시 인코딩된다 = 온전한 UTF-8
        self.assertEqual(len(raw), 1 + 4 * ((MAX_LINE - 1) // 4))
        self.assertTrue(out["line"].endswith("\U0001F600"))

    def test_truncated_chunk_keeps_carriage_return_inside_line(self):
        # 잘린 조각의 끝 바이트가 '\r' 이어도 그것은 줄 끝(CRLF)이 아니므로 지우면 안 된다.
        code, events = run_agentrun(
            "--", sys.executable, "-c",
            f"import sys; sys.stdout.buffer.write(b'a' * {MAX_LINE - 1} + b'\\rbbbb\\n')")
        out = [e for e in events if e["type"] == "out"][0]
        self.assertTrue(out.get("truncated"))
        self.assertEqual(len(out["line"]), MAX_LINE)
        self.assertEqual(out["line"][-2:], "a\r")

    def test_all_control_bytes_and_specials_round_trip(self):
        payload = bytes(b for b in range(0, 32) if b not in (10, 13)) + b'"\\/\x7f end'
        code, events = run_agentrun(
            "--", sys.executable, "-c",
            f"import sys; sys.stdout.buffer.write({payload!r} + b'\\n')")
        self.assertEqual(code, 0)
        self.assertEqual(out_lines(events), [payload.decode("ascii")])

    def test_raw_output_has_escaped_nul_and_one_event_per_line(self):
        proc = subprocess.run([str(AGENTRUN), "--", "printf", 'a\\000b\\n'],
                              capture_output=True, timeout=10)
        check_sanitizer(proc.stderr)
        self.assertIn(b'"line":"a\\u0000b"', proc.stdout)
        for raw in proc.stdout.splitlines():
            json.loads(raw)


@unittest.skipUnless(AGENTRUN.exists(), "먼저 make 를 실행하세요")
class AgentrunProcessEdges(unittest.TestCase):
    def test_child_is_leader_of_its_own_group(self):
        p = Popen("--", "sleep", "0.5")
        try:
            self.assertEqual(os.getpgid(p.pgid), p.pgid)
            self.assertNotEqual(os.getpgid(p.pgid), os.getpgrp())
        finally:
            code, _ = p.finish()
        self.assertEqual(code, 0)

    def test_closed_stdout_then_normal_exit(self):
        # 출력을 닫고도 계속 돌다가 끝나는 명령: EOF 뒤에도 자식을 기다려 종료 코드를 받는다.
        code, events = run_agentrun(
            "--", "sh", "-c", "echo before; exec >&- 2>&-; sleep 1; exit 4")
        self.assertEqual(code, 4)
        self.assertEqual(out_lines(events), ["before"])
        self.assertGreaterEqual(events[-1]["duration"], 0.9)

    def test_closed_stdout_then_timeout(self):
        start = time.monotonic()
        code, events = run_agentrun(
            "--timeout", "1", "--", "sh", "-c", "exec >&- 2>&-; sleep 60")
        self.assertEqual(code, 124)
        self.assertTrue(events[-1]["timed_out"])
        self.assertLess(time.monotonic() - start, 4 * SLOW)
        self.assertTrue(group_gone(start_pid(events)))

    def test_timeout_kills_grandchildren(self):
        start = time.monotonic()
        code, events = run_agentrun(
            "--timeout", "1", "--", "sh", "-c", "sleep 60 & sleep 60 & wait")
        self.assertEqual(code, 124)
        self.assertLess(time.monotonic() - start, 4 * SLOW)
        self.assertTrue(group_gone(start_pid(events)))

    def test_timeout_kills_grandchild_ignoring_sigterm(self):
        # 손자가 SIGTERM 을 무시하면 유예 3초 뒤 SIGKILL 로 그룹 전체가 끝난다.
        start = time.monotonic()
        code, events = run_agentrun(
            "--timeout", "0.5", "--", "sh", "-c", "trap '' TERM; sleep 60 & wait")
        elapsed = time.monotonic() - start
        self.assertEqual(code, 124)
        self.assertGreaterEqual(elapsed, 3.0)
        self.assertLess(elapsed, 6 * SLOW)
        self.assertTrue(group_gone(start_pid(events)))

    def test_grandchild_holding_pipe_after_child_exits(self):
        # 자식은 끝났는데 손자가 stdout 을 붙잡고 있으면 정리하고 자식의 종료 코드로 끝낸다.
        start = time.monotonic()
        code, events = run_agentrun("--", "sh", "-c", "sleep 60 & echo done; exit 6")
        self.assertEqual(code, 6)
        self.assertEqual(out_lines(events), ["done"])
        self.assertLess(time.monotonic() - start, 4 * SLOW)
        self.assertTrue(group_gone(start_pid(events)))

    def test_grandchild_with_closed_output_after_child_exits(self):
        code, events = run_agentrun(
            "--", "sh", "-c", "sleep 60 </dev/null >/dev/null 2>&1 & exit 0")
        self.assertEqual(code, 0)
        self.assertTrue(group_gone(start_pid(events)))

    def test_cancel_kills_grandchild_ignoring_sigterm(self):
        p = Popen("--", "sh", "-c", "trap '' TERM; sleep 60 & echo ready; wait")
        p.wait_line("ready")
        p.proc.send_signal(signal.SIGTERM)
        code, events = p.finish()
        self.assertTrue(events[-1].get("cancelled"))
        self.assertTrue(group_gone(p.pgid))

    def test_sigint_is_forwarded_as_sigint(self):
        # 명세: agentrun 이 받은 SIGINT/SIGTERM 을 자식 그룹에 "전달"한다.
        script = ("import signal, sys, time\n"
                  "def h(s, f):\n"
                  "    print('got', s, flush=True); sys.exit(0)\n"
                  "signal.signal(signal.SIGINT, h)\n"
                  "signal.signal(signal.SIGTERM, h)\n"
                  "print('ready', flush=True)\n"
                  "time.sleep(60)\n")
        for sig in (signal.SIGINT, signal.SIGTERM):
            with self.subTest(sig=sig.name):
                p = Popen("--", sys.executable, "-c", script)
                p.wait_line("ready")
                p.proc.send_signal(sig)
                code, events = p.finish()
                self.assertIn(f"got {int(sig)}", out_lines(events))
                self.assertTrue(events[-1].get("cancelled"))
                self.assertEqual(code, 0)

    def test_log_file_descriptor_is_not_inherited(self):
        # --log 로 연 파일이 실행한 명령에 열린 채 넘어가면 안 된다.
        with tempfile.TemporaryDirectory() as d:
            log = os.path.join(d, "run.jsonl")
            script = ("import os\n"
                      "for fd in os.listdir('/proc/self/fd'):\n"
                      "    try: print(os.readlink('/proc/self/fd/' + fd))\n"
                      "    except OSError: pass\n")
            code, events = run_agentrun("--log", log, "--", sys.executable, "-c", script)
            self.assertEqual(code, 0)
            self.assertNotIn(os.path.realpath(log), out_lines(events))

    def test_usage_errors_return_2(self):
        for args in ([], ["echo"], ["--"], ["--timeout", "abc", "--", "true"],
                     ["--timeout", "-1", "--", "true"], ["--bogus", "--", "true"]):
            with self.subTest(args=args):
                proc = subprocess.run([str(AGENTRUN), *args], capture_output=True, timeout=10)
                check_sanitizer(proc.stderr)
                self.assertEqual(proc.returncode, 2)
                self.assertEqual(proc.stdout, b"")

    def test_signal_exit_reports_signal(self):
        code, events = run_agentrun("--", "sh", "-c", "kill -USR1 $$")
        self.assertEqual(code, 128 + signal.SIGUSR1)
        self.assertIsNone(events[-1]["code"])
        self.assertEqual(events[-1]["signal"], signal.SIGUSR1)


@unittest.skipUnless(OVERLAP.exists(), "먼저 make 를 실행하세요")
class OverlapEdges(unittest.TestCase):
    def run_overlap(self, data):
        if isinstance(data, str):
            data = data.encode("utf-8")
        proc = subprocess.run([str(OVERLAP)], input=data, capture_output=True, timeout=30)
        check_sanitizer(proc.stderr)
        self.assertEqual(proc.returncode, 0)
        return [json.loads(l) for l in proc.stdout.decode("utf-8").splitlines()], proc.stderr

    def test_empty_input(self):
        out, _ = self.run_overlap("")
        self.assertEqual(out, [{"type": "summary", "files": 0, "conflicts": 0}])

    def test_only_blank_lines(self):
        out, _ = self.run_overlap("\n\n  \n\t\n")
        self.assertEqual(out, [{"type": "summary", "files": 0, "conflicts": 0}])

    def test_only_task_headers(self):
        out, _ = self.run_overlap("@task t1\n@task t2\n")
        self.assertEqual(out, [{"type": "summary", "files": 0, "conflicts": 0}])

    def test_paths_before_first_task_are_ignored_with_warning(self):
        out, err = self.run_overlap("a.py\nb.py\n@task t1\na.py\n@task t2\na.py\n")
        self.assertEqual(out[0], {"path": "a.py", "tasks": ["t1", "t2"]})
        self.assertEqual(out[-1], {"type": "summary", "files": 1, "conflicts": 1})
        self.assertIn("a.py".encode(), err)

    def test_task_without_id_is_ignored(self):
        out, err = self.run_overlap("@task t1\na.py\n@task\na.py\n@task   \na.py\n")
        self.assertEqual(out, [{"type": "summary", "files": 1, "conflicts": 0}])
        self.assertNotEqual(err, b"")

    def test_crlf_and_missing_final_newline(self):
        out, _ = self.run_overlap("@task t1\r\na.py\r\n@task t2\r\na.py")
        self.assertEqual(out[0], {"path": "a.py", "tasks": ["t1", "t2"]})

    def test_similar_but_not_task_header_is_a_path(self):
        out, _ = self.run_overlap("@task t1\n@tasks\n@task t2\n@tasks\n")
        self.assertEqual(out[0], {"path": "@tasks", "tasks": ["t1", "t2"]})

    def test_repeated_task_id_is_one_task(self):
        # 같은 작업 ID가 두 번 나와도 하나의 작업이다. 자기 자신과 겹친다고 보고하면 안 된다.
        out, _ = self.run_overlap("@task t1\na.py\n@task t2\nb.py\n@task t1\na.py\nc.py\n")
        self.assertEqual(out, [{"type": "summary", "files": 3, "conflicts": 0}])

    def test_repeated_task_id_merges_with_others(self):
        out, _ = self.run_overlap("@task t1\na.py\n@task t2\na.py\n@task t1\na.py\n")
        self.assertEqual(out[0], {"path": "a.py", "tasks": ["t1", "t2"]})
        self.assertEqual(out[-1]["conflicts"], 1)

    def test_very_long_path_line(self):
        long_path = "d/" * 50000 + "f.txt"
        out, _ = self.run_overlap(f"@task t1\n{long_path}\n@task t2\n{long_path}\n")
        self.assertEqual(out[0], {"path": long_path, "tasks": ["t1", "t2"]})

    def test_many_tasks_on_one_file(self):
        text = "".join(f"@task t{i}\nshared.txt\n" for i in range(1000))
        out, _ = self.run_overlap(text)
        self.assertEqual(out[0]["tasks"], [f"t{i}" for i in range(1000)])
        self.assertEqual(out[-1], {"type": "summary", "files": 1, "conflicts": 1})

    def test_binary_garbage_does_not_crash(self):
        proc = subprocess.run([str(OVERLAP)], input=bytes(range(256)) * 50,
                              capture_output=True, timeout=30)
        check_sanitizer(proc.stderr)
        self.assertEqual(proc.returncode, 0)
        self.assertTrue(proc.stdout.endswith(b'"conflicts":0}\n'))


if __name__ == "__main__":
    unittest.main()
