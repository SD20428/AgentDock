"""관리 AI 모듈(manager.py, mock_manager.py) 테스트.

실제 claude/codex 는 호출하지 않는다. CLI 경로는 AGENTDOCK_MANAGER_CLAUDE/CODEX 를
가짜 스크립트로 바꿔 검사하고, PATH 를 비워 "설치 안 됨" 경우를 만든다.
"""
import json
import os
import subprocess
import sys
import tempfile
import textwrap
import time
import unittest
from pathlib import Path
from unittest import mock

# `python3 -m unittest tests.test_manager`(mini 폴더에서)로도 돌 수 있게 tests/ 를 경로에 넣는다.
sys.path.insert(0, str(Path(__file__).resolve().parent))
from helpers import MINI, git  # noqa: E402  (helpers 가 mini/ 를 sys.path 에 넣는다)

from agentdock_mini import manager, mock_manager  # noqa: E402
from agentdock_mini.manager import (ManagerError, apply_resolutions, extract_json,
                                    plan_tasks, resolve_conflict, review_task, split_conflicts)

CTX = {"base_branch": "main", "branch": "mini/t2-x", "task_title": "결제 추가",
       "task_input": "app.py 에 결제 추가"}

ONE_BLOCK = ("line1\n"
             "line2\n"
             "<<<<<<< HEAD\n"
             "ours a\n"
             "=======\n"
             "theirs b\n"
             ">>>>>>> mini/t2-x\n"
             "line3\n")


REAL_RESPOND = mock_manager.respond


def block(ours, theirs, base=None, start="<<<<<<< HEAD", end=">>>>>>> mini/t2"):
    mid = f"||||||| base\n{base}=======\n" if base is not None else "=======\n"
    return f"{start}\n{ours}{mid}{theirs}{end}\n"


class SpyMock:
    """mock_manager.respond 를 감싸 받은 프롬프트를 기록한다(동작은 그대로)."""

    def __init__(self, replace=None):
        self.prompts = []
        self.replace = replace

    def __call__(self, prompt):
        self.prompts.append(prompt)
        if self.replace is not None:
            return self.replace(prompt, len(self.prompts))
        return REAL_RESPOND(prompt)

    def data(self, i):
        return mock_manager._read_data(self.prompts[i])


def spy(replace=None):
    s = SpyMock(replace)
    return s, mock.patch.object(mock_manager, "respond", s)


# ---------------------------------------------------------------------------
# split_conflicts / apply_resolutions
# ---------------------------------------------------------------------------

class SplitConflictsTest(unittest.TestCase):
    def test_single_block(self):
        segs = split_conflicts(ONE_BLOCK)
        self.assertEqual([s.kind for s in segs], ["text", "conflict", "text"])
        self.assertEqual(segs[0].text, "line1\nline2\n")
        c = segs[1]
        self.assertEqual((c.ours, c.theirs, c.base), ("ours a\n", "theirs b\n", None))
        self.assertEqual((c.ours_label, c.theirs_label), ("HEAD", "mini/t2-x"))
        self.assertEqual(segs[2].text, "line3\n")
        self.assertEqual("".join(s.text for s in segs), ONE_BLOCK)  # 원문 그대로 다시 합쳐진다

    def test_multiple_blocks_and_adjacent_blocks(self):
        text = "a\n" + block("1\n", "2\n") + "b\n" + block("3\n", "4\n") + block("5\n", "6\n") + "c\n"
        segs = split_conflicts(text)
        self.assertEqual([s.kind for s in segs],
                         ["text", "conflict", "text", "conflict", "conflict", "text"])
        self.assertEqual([s.ours for s in segs if s.kind == "conflict"], ["1\n", "3\n", "5\n"])

    def test_diff3_base_section(self):
        segs = split_conflicts("x\n" + block("ours\n", "theirs\n", base="orig\n"))
        c = segs[1]
        self.assertEqual((c.ours, c.base, c.theirs), ("ours\n", "orig\n", "theirs\n"))

    def test_empty_sides(self):
        c = split_conflicts(block("", "only theirs\n"))[0]
        self.assertEqual((c.ours, c.theirs), ("", "only theirs\n"))

    def test_unmatched_markers_return_none(self):
        bad = {
            "끝 표시 없음": "a\n<<<<<<< HEAD\nx\n=======\ny\n",
            "구분선 없음": "<<<<<<< HEAD\nx\n>>>>>>> b\n",
            "시작 없이 끝": "a\n>>>>>>> b\n",
            "시작 없이 기준": "||||||| base\n",
            "중첩": "<<<<<<< HEAD\n<<<<<<< HEAD\nx\n=======\ny\n>>>>>>> b\n",
            "구분선 두 번": "<<<<<<< HEAD\nx\n=======\ny\n=======\nz\n>>>>>>> b\n",
            "theirs 뒤 기준": "<<<<<<< HEAD\nx\n=======\ny\n||||||| base\n>>>>>>> b\n",
            "시작만": "<<<<<<<\n",
        }
        for name, text in bad.items():
            with self.subTest(name):
                self.assertIsNone(split_conflicts(text))

    def test_separator_outside_block_is_plain_text(self):
        text = "제목\n=======\n본문\n"   # 마크다운 제목 밑줄
        segs = split_conflicts(text)
        self.assertEqual([(s.kind, s.text) for s in segs], [("text", text)])

    def test_marker_lookalikes_are_text(self):
        text = "<<<<<<<< 8개\n>>>>>>>x\n<<<<<<<HEAD\n"
        self.assertEqual([s.kind for s in split_conflicts(text)], ["text"])

    def test_no_conflicts(self):
        self.assertEqual([s.kind for s in split_conflicts("a\nb")], ["text"])
        self.assertEqual(split_conflicts(""), [])

    def test_crlf(self):
        text = ONE_BLOCK.replace("\n", "\r\n")
        segs = split_conflicts(text)
        self.assertEqual(segs[1].ours, "ours a\r\n")
        self.assertEqual(segs[1].eol, "\r\n")
        out = apply_resolutions(segs, ["merged\nlines\n"])  # AI 는 보통 \n 으로 답한다
        self.assertEqual(out, "line1\r\nline2\r\nmerged\r\nlines\r\nline3\r\n")

    def test_last_line_without_newline(self):
        text = "a\n" + block("x\n", "y\n").rstrip("\n")   # 끝 표시가 마지막 줄, 개행 없음
        segs = split_conflicts(text)
        self.assertTrue(segs[1].at_eof)
        self.assertEqual(apply_resolutions(segs, ["x\ny\n"]), "a\nx\ny")
        # 일반 구간의 마지막 줄 개행 없음도 그대로
        text2 = block("x\n", "y\n") + "tail"
        self.assertEqual(apply_resolutions(split_conflicts(text2), ["z"]), "z\ntail")

    def test_apply_adds_missing_final_newline_and_handles_empty(self):
        segs = split_conflicts("a\n" + block("x\n", "y\n") + "b\n")
        self.assertEqual(apply_resolutions(segs, ["xy"]), "a\nxy\nb\n")
        self.assertEqual(apply_resolutions(segs, [""]), "a\nb\n")  # 블록을 통째로 지우는 해결

    def test_apply_count_mismatch(self):
        segs = split_conflicts(ONE_BLOCK)
        with self.assertRaises(ValueError):
            apply_resolutions(segs, [])
        with self.assertRaises(ValueError):
            apply_resolutions(segs, ["a", "b"])


class PreservationTest(unittest.TestCase):
    """충돌 블록 밖의 내용은 해결 결과에서 원문과 바이트 단위로 같아야 한다."""

    def test_text_outside_blocks_is_byte_identical(self):
        head = "# -*- coding: utf-8 -*-\r\n\t들여쓰기  특수 공백  \n\n\n=======\n"
        middle = "def f():\n    return '\\x00 같은 글자 아님'   \n"
        tail = "끝 줄 개행 없음 \t"
        text = head + block("o1\n", "t1\n") + middle + block("o2\n", "t2\n") + tail
        result = resolve_conflict("app.py", text, CTX)
        self.assertIsNotNone(result)
        self.assertEqual(result, head + "o1\nt1\n" + middle + "o2\nt2\n" + tail)
        self.assertEqual(result.encode("utf-8")[:len(head.encode())], head.encode("utf-8"))
        self.assertTrue(result.encode("utf-8").endswith(tail.encode("utf-8")))

    def test_ai_never_receives_far_away_text(self):
        far = ["FAR_AWAY_%d\n" % i for i in range(20)]
        near = ["near_%d\n" % i for i in range(10)]
        text = "".join(far + near) + block("o\n", "t\n") + "".join(near[::-1] + far[::-1])
        s, patch = spy()
        with patch:
            self.assertIsNotNone(resolve_conflict("a.txt", text, CTX))
        self.assertEqual(len(s.prompts), 1)
        self.assertNotIn("FAR_AWAY", s.prompts[0])
        d = s.data(0)
        self.assertEqual(d["before"], "".join(near))       # 앞 10줄
        self.assertEqual(d["after"], "".join(near[::-1]))  # 뒤 10줄
        self.assertEqual((d["ours"], d["theirs"]), ("o\n", "t\n"))


# ---------------------------------------------------------------------------
# resolve_conflict (mock)
# ---------------------------------------------------------------------------

class ResolveConflictTest(unittest.TestCase):
    def test_mock_merges_ours_then_theirs(self):
        self.assertEqual(resolve_conflict("f", ONE_BLOCK, CTX), "line1\nline2\nours a\ntheirs b\nline3\n")

    def test_identical_sides_kept_once(self):
        self.assertEqual(resolve_conflict("f", block("same\n", "same\n"), CTX), "same\n")

    def test_diff3_block(self):
        self.assertEqual(resolve_conflict("f", block("o\n", "t\n", base="b\n"), CTX), "o\nt\n")

    def test_each_block_sent_separately_with_context(self):
        text = "a\n" + block("1\n", "2\n") + "b\n" + block("3\n", "4\n") + "c\n"
        s, patch = spy()
        with patch:
            self.assertEqual(resolve_conflict("src/app.py", text, CTX), "a\n1\n2\nb\n3\n4\nc\n")
        self.assertEqual(len(s.prompts), 2)
        first, second = s.data(0), s.data(1)
        self.assertEqual((first["ours"], first["theirs"]), ("1\n", "2\n"))
        self.assertEqual((second["ours"], second["theirs"]), ("3\n", "4\n"))
        self.assertEqual((first["before"], first["after"]), ("a\n", "b\n"))
        self.assertEqual((second["before"], second["after"]), ("b\n", "c\n"))
        for key, value in CTX.items():
            self.assertEqual(first[key], value)
        self.assertEqual(first["path"], "src/app.py")
        self.assertEqual((first["ours_label"], first["theirs_label"]), ("HEAD", "mini/t2"))

    def test_one_unresolvable_block_means_none(self):
        text = block("1\n", "2\n") + "mid\n" + block("3\n", "해결불가\n")
        self.assertIsNone(resolve_conflict("f", text, CTX))

    def test_unresolvable_first_block_stops_early(self):
        text = block("해결불가\n", "2\n") + block("3\n", "4\n")
        s, patch = spy()
        with patch:
            self.assertIsNone(resolve_conflict("f", text, CTX))
        self.assertEqual(len(s.prompts), 1)

    def test_binary_and_huge_files_are_not_sent(self):
        s, patch = spy()
        with patch:
            self.assertIsNone(resolve_conflict("a.bin", "x\x00" + ONE_BLOCK, CTX))
            big = ONE_BLOCK + "x" * (manager.CONFLICT_FILE_LIMIT + 1)
            self.assertIsNone(resolve_conflict("big.txt", big, CTX))
        self.assertEqual(s.prompts, [])

    def test_unmatched_markers_none(self):
        self.assertIsNone(resolve_conflict("f", "<<<<<<< HEAD\nx\n", CTX))

    def test_no_markers_returns_text_unchanged(self):
        self.assertEqual(resolve_conflict("f", "plain\n", CTX), "plain\n")

    def test_markers_left_in_answer_means_none(self):
        for bad in ("<<<<<<< HEAD\nx\n", "x\n=======\ny\n", ">>>>>>> b\n", "||||||| base\n"):
            with self.subTest(bad=bad):
                _, patch = spy(lambda p, n, bad=bad: json.dumps({"resolved": bad}))
                with patch:
                    self.assertIsNone(resolve_conflict("f", ONE_BLOCK, CTX))

    def test_bad_format_twice_means_none_and_once_is_retried(self):
        s, patch = spy(lambda p, n: "형식 아님")
        with patch:
            self.assertIsNone(resolve_conflict("f", ONE_BLOCK, CTX))
        self.assertEqual(len(s.prompts), 2)
        self.assertIn("[다시 요청]", s.prompts[1])

        s, patch = spy(lambda p, n: "형식 아님" if n == 1 else '{"resolved": "ok\\n"}')
        with patch:
            self.assertEqual(resolve_conflict("f", ONE_BLOCK, CTX), "line1\nline2\nok\nline3\n")

    def test_never_raises(self):
        def boom(prompt):
            raise RuntimeError("예상 못 한 오류")
        with mock.patch.object(mock_manager, "respond", boom):
            self.assertIsNone(resolve_conflict("f", ONE_BLOCK, CTX))
        self.assertIsNone(resolve_conflict("f", ONE_BLOCK, CTX, manager="gpt"))
        self.assertIsNone(resolve_conflict("f", None, CTX))
        self.assertEqual(resolve_conflict("f", ONE_BLOCK, None), "line1\nline2\nours a\ntheirs b\nline3\n")

    def test_real_git_conflict_end_to_end(self):
        """mock 작업자처럼 같은 파일 끝에 줄을 덧붙인 두 브랜치를 병합해 생긴 실제 충돌을 해결한다."""
        with tempfile.TemporaryDirectory() as d:
            repo = Path(d)
            git(repo, "init", "-q", "-b", "main")
            git(repo, "config", "user.name", "t")
            git(repo, "config", "user.email", "t@localhost")
            (repo / "app.py").write_text("print('app')\n", encoding="utf-8")
            git(repo, "add", "-A")
            git(repo, "commit", "-qm", "init")
            for br, line in (("t1", "# t1: 로그인 추가\n"), ("t2", "# t2: 결제 추가\n")):
                git(repo, "checkout", "-qb", br, "main")
                with open(repo / "app.py", "a", encoding="utf-8") as f:
                    f.write(line)
                git(repo, "commit", "-qam", br)
            git(repo, "checkout", "-q", "main")
            git(repo, "merge", "-q", "--no-ff", "t1", "-m", "m1")
            r = subprocess.run(["git", "merge", "--no-ff", "t2", "-m", "m2"], cwd=repo,
                               capture_output=True, text=True)
            self.assertNotEqual(r.returncode, 0)
            text = (repo / "app.py").read_text(encoding="utf-8")
            self.assertIn("<<<<<<<", text)
            result = resolve_conflict("app.py", text, CTX)
            self.assertEqual(result, "print('app')\n# t1: 로그인 추가\n# t2: 결제 추가\n")
            subprocess.run(["git", "merge", "--abort"], cwd=repo, check=True)


# ---------------------------------------------------------------------------
# JSON 추출
# ---------------------------------------------------------------------------

class ExtractJsonTest(unittest.TestCase):
    def test_code_block(self):
        self.assertEqual(extract_json('결과:\n```json\n{"a": 1}\n```\n끝'), {"a": 1})

    def test_surrounding_text_and_array(self):
        self.assertEqual(extract_json('다음과 같습니다 [1, "x"] 이상입니다'), [1, "x"])

    def test_skips_brackets_that_are_not_json(self):
        self.assertEqual(extract_json('[참고] {잘못된 것} 그리고 {"ok": "{}[]"}'), {"ok": "{}[]"})

    def test_first_json_wins(self):
        self.assertEqual(extract_json('{"a": 1} {"b": 2}'), {"a": 1})

    def test_no_json(self):
        for text in ("", "   ", "그냥 글", '{"a": 1', "123", None):
            with self.subTest(text=text):
                with self.assertRaises(manager._FormatError):
                    extract_json(text)


# ---------------------------------------------------------------------------
# plan_tasks
# ---------------------------------------------------------------------------

def answer(value):
    return lambda prompt, n: "설명문\n```json\n" + json.dumps(value, ensure_ascii=False) + "\n```"


class PlanTasksTest(unittest.TestCase):
    def setUp(self):
        self._tmp = tempfile.TemporaryDirectory()
        self.proj = self._tmp.name

    def tearDown(self):
        self._tmp.cleanup()

    def test_mock_split_example(self):
        tasks = plan_tasks("app.py 에 로그인 추가, app.py 에 결제 추가, README.md 작성", self.proj,
                           worker_agent="shell")
        self.assertEqual(tasks, [
            {"title": "app.py 에 로그인 추가", "input": "app.py 에 로그인 추가", "agent": "shell"},
            {"title": "app.py 에 결제 추가", "input": "app.py 에 결제 추가", "agent": "shell"},
            {"title": "README.md 작성", "input": "README.md 작성", "agent": "shell"},
        ])

    def test_mock_split_on_newline_and_geurigo(self):
        tasks = plan_tasks("a.py 수정 그리고 b.py 수정\n\n c.md 작성 ,", self.proj)
        self.assertEqual([t["title"] for t in tasks], ["a.py 수정", "b.py 수정", "c.md 작성"])
        self.assertTrue(all(t["agent"] == "mock" for t in tasks))

    def test_max_tasks_trims(self):
        tasks = plan_tasks("a, b, c, d, e, f, g", self.proj, max_tasks=3)
        self.assertEqual([t["title"] for t in tasks], ["a", "b", "c"])

    def test_validation_rules(self):
        raw = {"tasks": [
            {"title": " 첫 작업 ", "input": " 지시 1 ", "agent": "claude"},
            {"title": "", "input": "제목 없음"},
            {"title": "입력 없음", "input": "   "},
            {"title": "첫 작업", "input": "중복 제목"},
            "문자열 항목",
            {"title": 3, "input": "숫자 제목"},
            {"title": "이상한 agent", "input": "지시 2", "agent": "gpt"},
            {"title": "agent 없음", "input": "지시 3"},
        ]}
        _, patch = spy(answer(raw))
        with patch:
            tasks = plan_tasks("아무거나", self.proj, worker_agent="codex")
        self.assertEqual(tasks, [
            {"title": "첫 작업", "input": "지시 1", "agent": "claude"},
            {"title": "이상한 agent", "input": "지시 2", "agent": "codex"},
            {"title": "agent 없음", "input": "지시 3", "agent": "codex"},
        ])

    def test_ai_cannot_pick_shell_unless_user_did(self):
        # 관리 AI의 답(input)이 쉘 명령으로 실행되면 안 된다. 사용자가 shell 을 고른 경우만 허용.
        raw = {"tasks": [{"title": "a", "input": "rm -rf ~", "agent": "shell"},
                         {"title": "b", "input": "지시", "agent": "codex"}]}
        s, patch = spy(answer(raw))
        with patch:
            tasks = plan_tasks("x", self.proj, worker_agent="mock")
            self.assertEqual([t["agent"] for t in tasks], ["mock", "codex"])
            self.assertNotIn("shell", s.prompts[0].split("agent 는", 1)[1].split("\n", 1)[0])
            tasks = plan_tasks("x", self.proj, worker_agent="shell")
            self.assertEqual([t["agent"] for t in tasks], ["shell", "codex"])

    def test_bare_list_is_accepted(self):
        _, patch = spy(answer([{"title": "a", "input": "b"}]))
        with patch:
            self.assertEqual(plan_tasks("x", self.proj), [{"title": "a", "input": "b", "agent": "mock"}])

    def test_nothing_left_raises(self):
        _, patch = spy(answer({"tasks": [{"title": "", "input": ""}]}))
        with patch, self.assertRaises(ManagerError):
            plan_tasks("x", self.proj)

    def test_invalid_arguments(self):
        for kwargs in ({"goal": "  "}, {"manager": "gpt"}, {"worker_agent": "robot"},
                       {"max_tasks": 0}):
            with self.subTest(kwargs=kwargs):
                args = {"goal": "a, b", "project_path": self.proj, **kwargs}
                with self.assertRaises(ManagerError):
                    plan_tasks(**args)

    def test_retry_once_then_fail(self):
        s, patch = spy(lambda p, n: '{"tasks": "목록 아님"}')
        with patch, self.assertRaises(ManagerError) as cm:
            plan_tasks("x", self.proj)
        self.assertEqual(len(s.prompts), 2)
        self.assertIn("형식", str(cm.exception))

        s, patch = spy(lambda p, n: "몰라요" if n == 1 else '{"tasks":[{"title":"a","input":"b"}]}')
        with patch:
            self.assertEqual(len(plan_tasks("x", self.proj)), 1)
        self.assertEqual(len(s.prompts), 2)

    def test_prompt_contains_rules_and_git_file_list(self):
        repo = Path(self.proj)
        git(repo, "init", "-q", "-b", "main")
        for i in range(250):
            (repo / f"f{i:03d}.txt").write_text("x", encoding="utf-8")
        git(repo, "add", "-A")
        s, patch = spy()
        with patch:
            plan_tasks("f000.txt 수정", self.proj, max_tasks=4)
        prompt = s.prompts[0]
        self.assertIn("서로 다른 파일", prompt)
        self.assertIn("최대 4개", prompt)
        d = s.data(0)
        self.assertEqual(len(d["files"]), manager.FILE_LIST_LIMIT)
        self.assertEqual(d["file_count"], 250)
        self.assertEqual(d["files"][0], "f000.txt")

    def test_file_list_without_git(self):
        (Path(self.proj) / "sub").mkdir()
        (Path(self.proj) / "sub" / "a.py").write_text("", encoding="utf-8")
        s, patch = spy()
        with patch:
            plan_tasks("a", self.proj)
        self.assertEqual(s.data(0)["files"], [os.path.join("sub", "a.py")])


# ---------------------------------------------------------------------------
# review_task
# ---------------------------------------------------------------------------

TASK = {"id": 1, "title": "로그인 추가", "prompt_or_command": "app.py 에 로그인 추가", "status": "done"}
DIFF = "--- a/app.py\n+++ b/app.py\n@@ -1 +1,2 @@\n print('app')\n+# 로그인\n"


class ReviewTaskTest(unittest.TestCase):
    def test_empty_diff_rejected_without_ai(self):
        s, patch = spy()
        with patch:
            for diff in ("", "  \n", None):
                self.assertEqual(review_task(TASK, diff), {"approve": False, "reason": "변경 없음"})
        self.assertEqual(s.prompts, [])

    def test_not_done_rejected_without_ai(self):
        s, patch = spy()
        with patch:
            r = review_task({**TASK, "status": "failed"}, DIFF)
        self.assertFalse(r["approve"])
        self.assertIn("failed", r["reason"])
        self.assertEqual(s.prompts, [])

    def test_mock_approves(self):
        r = review_task(TASK, DIFF)
        self.assertTrue(r["approve"])
        self.assertTrue(r["reason"])

    def test_mock_rejects_on_keyword(self):
        r = review_task({**TASK, "prompt_or_command": "이 작업은 거부 시연"}, DIFF)
        self.assertFalse(r["approve"])

    def test_sqlite_row_like_task(self):
        import sqlite3
        con = sqlite3.connect(":memory:")
        con.row_factory = sqlite3.Row
        row = con.execute("SELECT 1 AS id, 't' AS title, 'x' AS prompt_or_command, 'done' AS status").fetchone()
        self.assertTrue(review_task(row, DIFF)["approve"])

    def test_long_diff_is_truncated_in_prompt(self):
        long_diff = "+" + "가" * 30000 + "\n"
        s, patch = spy()
        with patch:
            review_task(TASK, long_diff)
        sent = s.data(0)["diff"]
        self.assertTrue(sent.startswith(long_diff[:manager.DIFF_LIMIT]))
        self.assertIn("생략됨", sent)
        self.assertLess(len(sent), manager.DIFF_LIMIT + 100)
        prompt = s.prompts[0]
        for rule in ("지시와 무관한 변경", "비밀 정보", "대량 삭제"):
            self.assertIn(rule, prompt)

    def test_bad_format_raises(self):
        _, patch = spy(lambda p, n: '{"approve": "yes"}')
        with patch, self.assertRaises(ManagerError):
            review_task(TASK, DIFF)

    def test_missing_reason_gets_default(self):
        _, patch = spy(lambda p, n: '{"approve": false}')
        with patch:
            self.assertEqual(review_task(TASK, DIFF), {"approve": False, "reason": "거부"})


# ---------------------------------------------------------------------------
# claude / codex 호출 (가짜 실행 파일)
# ---------------------------------------------------------------------------

FAKE_CLI = textwrap.dedent("""\
    #!{python}
    # 가짜 claude/codex: 호출 기록을 남기고 FAKE_STATE 의 답을 차례로 돌려준다.
    import json, os, sys, time
    record = {{"argv": sys.argv[1:], "cwd": os.getcwd(), "stdin": sys.stdin.read()}}
    with open(os.environ["FAKE_LOG"], "a", encoding="utf-8") as f:
        f.write(json.dumps(record, ensure_ascii=False) + "\\n")
    with open(os.environ["FAKE_STATE"], encoding="utf-8") as f:
        answers = json.load(f)
    ans = answers.pop(0) if len(answers) > 1 else answers[0]
    with open(os.environ["FAKE_STATE"], "w", encoding="utf-8") as f:
        json.dump(answers, f)
    time.sleep(ans.get("sleep", 0))
    sys.stdout.write(ans.get("stdout", ""))
    sys.stderr.write(ans.get("stderr", ""))
    sys.exit(ans.get("exit", 0))
    """)


class CliManagerTest(unittest.TestCase):
    def setUp(self):
        self._tmp = tempfile.TemporaryDirectory()
        self.dir = Path(self._tmp.name).resolve()
        self.proj = self.dir / "proj"
        self.proj.mkdir()
        self.empty_bin = self.dir / "emptybin"
        self.empty_bin.mkdir()
        self.fake = self.dir / "fake_cli"
        self.fake.write_text(FAKE_CLI.format(python=sys.executable), encoding="utf-8")
        self.fake.chmod(0o755)
        self.log = self.dir / "log.jsonl"
        self.state = self.dir / "state.json"
        env = {"FAKE_LOG": str(self.log), "FAKE_STATE": str(self.state),
               "AGENTDOCK_MANAGER_CLAUDE": str(self.fake), "AGENTDOCK_MANAGER_CODEX": str(self.fake)}
        self._env = mock.patch.dict(os.environ, env)
        self._env.start()

    def tearDown(self):
        self._env.stop()
        self._tmp.cleanup()

    def answers(self, *items):
        self.state.write_text(json.dumps(list(items), ensure_ascii=False), encoding="utf-8")

    def calls(self):
        if not self.log.exists():
            return []
        return [json.loads(l) for l in self.log.read_text(encoding="utf-8").splitlines()]

    def not_installed_env(self):
        return mock.patch.dict(os.environ, {"PATH": str(self.empty_bin),
                                            "AGENTDOCK_MANAGER_CLAUDE": "",
                                            "AGENTDOCK_MANAGER_CODEX": ""})

    def test_claude_command_shape(self):
        self.answers({"stdout": '좋습니다.\n```json\n{"tasks":[{"title":"a","input":"b"}]}\n```'})
        tasks = plan_tasks("목표", str(self.proj), manager="claude", worker_agent="mock")
        self.assertEqual(tasks, [{"title": "a", "input": "b", "agent": "mock"}])
        (call,) = self.calls()
        argv = call["argv"]
        self.assertEqual(argv[0], "-p")
        self.assertIn("목표", argv[1])
        self.assertEqual(argv[2:], ["--output-format", "text"])
        self.assertFalse(any("permission" in a for a in argv))  # 쓰기 권한을 주지 않는다
        self.assertEqual(call["cwd"], str(self.proj))           # cwd 는 프로젝트 폴더

    def test_codex_command_shape(self):
        self.answers({"stdout": '{"approve": true, "reason": "좋음"}'})
        r = review_task(TASK, DIFF, manager="codex")
        self.assertEqual(r, {"approve": True, "reason": "좋음"})
        argv = self.calls()[0]["argv"]
        self.assertEqual(argv[:3], ["exec", "--sandbox", "read-only"])
        self.assertIn("로그인 추가", argv[3])

    def test_retry_after_bad_json_succeeds(self):
        self.answers({"stdout": "음... 잘 모르겠어요 {깨진"}, {"stdout": '{"approve": false, "reason": "무관한 변경"}'})
        r = review_task(TASK, DIFF, manager="claude")
        self.assertEqual(r, {"approve": False, "reason": "무관한 변경"})
        calls = self.calls()
        self.assertEqual(len(calls), 2)
        self.assertIn("[다시 요청]", calls[1]["argv"][1])

    def test_retry_after_bad_json_fails(self):
        self.answers({"stdout": "답 없음"})
        with self.assertRaises(ManagerError):
            plan_tasks("목표", str(self.proj), manager="claude")
        self.assertEqual(len(self.calls()), 2)
        self.assertIsNone(resolve_conflict("f", ONE_BLOCK, CTX, manager="claude"))

    def test_resolve_with_cli(self):
        self.answers({"stdout": '```json\n{"resolved": "ours a\\ntheirs b\\n"}\n```'})
        self.assertEqual(resolve_conflict("f", ONE_BLOCK, CTX, manager="codex"),
                         "line1\nline2\nours a\ntheirs b\nline3\n")
        self.answers({"stdout": '{"unresolvable": "의도가 모순됨"}'})
        self.assertIsNone(resolve_conflict("f", ONE_BLOCK, CTX, manager="codex"))

    def test_not_installed(self):
        with self.not_installed_env():
            for kind in ("claude", "codex"):
                with self.subTest(kind=kind):
                    with self.assertRaises(ManagerError) as cm:
                        plan_tasks("목표", str(self.proj), manager=kind)
                    self.assertIn(f"{kind} 가 설치돼 있지 않습니다", str(cm.exception))
                    with self.assertRaises(ManagerError):
                        review_task(TASK, DIFF, manager=kind)
                    self.assertIsNone(resolve_conflict("f", ONE_BLOCK, CTX, manager=kind))
        self.assertEqual(self.calls(), [])

    def test_override_pointing_to_missing_file(self):
        with mock.patch.dict(os.environ, {"AGENTDOCK_MANAGER_CLAUDE": str(self.dir / "없음")}):
            with self.assertRaises(ManagerError):
                review_task(TASK, DIFF, manager="claude")

    def test_nonzero_exit(self):
        self.answers({"stdout": "", "stderr": "인증 필요", "exit": 3})
        with self.assertRaises(ManagerError) as cm:
            review_task(TASK, DIFF, manager="claude")
        self.assertIn("종료 코드 3", str(cm.exception))
        self.assertIn("인증 필요", str(cm.exception))

    def test_timeout(self):
        self.answers({"stdout": '{"approve": true}', "sleep": 30})
        with mock.patch.dict(os.environ, {"AGENTDOCK_MANAGER_TIMEOUT": "0.5"}):
            start = time.monotonic()
            with self.assertRaises(ManagerError) as cm:
                review_task(TASK, DIFF, manager="claude")
            self.assertLess(time.monotonic() - start, 10)
        self.assertIn("시간", str(cm.exception))

    def test_huge_prompt_goes_through_stdin(self):
        self.answers({"stdout": '{"approve": true, "reason": "ok"}'})
        big_title = "가" * 40000   # 120KB: 명령 인자 대신 표준 입력으로 보낸다
        review_task({**TASK, "title": big_title}, DIFF, manager="claude")
        review_task({**TASK, "title": big_title}, DIFF, manager="codex")
        claude_call, codex_call = self.calls()
        self.assertEqual(claude_call["argv"], ["-p", "--output-format", "text"])
        self.assertIn(big_title, claude_call["stdin"])
        self.assertEqual(codex_call["argv"], ["exec", "--sandbox", "read-only", "-"])
        self.assertIn(big_title, codex_call["stdin"])


class ImportTest(unittest.TestCase):
    def test_import_without_tkinter_or_cli(self):
        code = ("import sys; sys.modules['tkinter'] = None\n"
                "from agentdock_mini import manager\n"
                "assert manager.MANAGER_KINDS == ('mock', 'claude', 'codex')\n"
                "print(manager.plan_tasks('a, b', '.')[1]['title'])\n")
        env = {**os.environ, "PATH": "/nonexistent", "PYTHONPATH": str(MINI)}
        r = subprocess.run([sys.executable, "-c", code], cwd=MINI, env=env,
                           capture_output=True, text=True, timeout=30)
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(r.stdout.strip(), "b")

    def test_interface_signatures(self):
        import inspect
        self.assertEqual(str(inspect.signature(plan_tasks)),
                         "(goal: str, project_path: str, manager: str = 'mock', "
                         "worker_agent: str = 'mock', max_tasks: int = 5) -> list")
        self.assertEqual(list(inspect.signature(review_task).parameters), ["task", "diff", "manager"])
        self.assertEqual(list(inspect.signature(resolve_conflict).parameters),
                         ["path", "text", "context", "manager"])
        self.assertTrue(issubclass(ManagerError, Exception))


if __name__ == "__main__":
    unittest.main()
