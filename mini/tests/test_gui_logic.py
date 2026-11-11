"""GUI 의 화면과 무관한 로직(gui_logic.py)과, tkinter 가 없을 때의 gui 명령 테스트.

tkinter 가 설치돼 있지 않아도 돌아간다.
"""
import contextlib
import io
import subprocess
import sys
import unittest
from unittest import mock

from helpers import MINI, TempEnvTestCase

from agentdock_mini import gui_logic as gl
from agentdock_mini.__main__ import main as cli_main
from agentdock_mini.db import STATUS_LABELS


def task(id=1, status="queued", title="로그인", agent="mock", branch=None):
    return {"id": id, "status": status, "title": title, "agent": agent, "branch": branch}


class GuiLogicTest(unittest.TestCase):
    def test_status_label_and_colors(self):
        self.assertEqual(gl.status_label("running"), "실행 중")
        self.assertEqual(gl.status_label("merged"), "병합됨")
        self.assertEqual(gl.status_label("weird"), "weird")
        # 모든 상태에 색이 있고, 상태마다 색이 다르다
        self.assertEqual(set(gl.STATUS_COLORS), set(STATUS_LABELS))
        self.assertEqual(len(set(gl.STATUS_COLORS.values())), len(gl.STATUS_COLORS))

    def test_task_row(self):
        self.assertEqual(gl.task_row(task(3, "done", branch="mini/t3-task")),
                         ("t3", "로그인", "mock", "완료", "mini/t3-task"))
        self.assertEqual(gl.task_row(task(1))[4], "-")

    def test_status_bar_text(self):
        self.assertEqual(gl.status_bar_text([task(status="done")], busy=False), "준비")
        tasks = [task(1, "running"), task(2, "running"), task(3, "queued")]
        self.assertEqual(gl.status_bar_text(tasks, busy=False), "실행 중 2개")
        # 이 창에서 실행 스레드가 돌고 있으면(작업 준비 중) 0개라도 실행 중으로 보인다
        self.assertEqual(gl.status_bar_text([task(status="queued")], busy=True), "실행 중 0개")
        # 실행 중이 아니면 마지막 전체 작업 결과 같은 idle 글을 보여 준다
        self.assertEqual(gl.status_bar_text([task(status="done")], busy=False, idle="run 1 결과: 완료"),
                         "run 1 결과: 완료")
        self.assertEqual(gl.status_bar_text([task(status="running")], busy=False, idle="x"), "실행 중 1개")

    def test_log_tag(self):
        self.assertEqual(gl.log_tag("stderr"), "stderr")
        self.assertEqual(gl.log_tag("system"), "system")
        self.assertIsNone(gl.log_tag("stdout"))

    def test_diff_chunks(self):
        diff = ("diff --git a/app.py b/app.py\n--- a/app.py\n+++ b/app.py\n"
                "@@ -1 +1,2 @@\n print('x')\n-old\n+# t1: 추가\n")
        tags = [tag for _, tag in gl.diff_chunks(diff)]
        self.assertEqual(tags, [None, None, None, "hunk", None, "del", "add"])
        self.assertEqual("".join(line for line, _ in gl.diff_chunks(diff)), diff)
        self.assertEqual(gl.diff_chunks(""), [("변경된 파일이 없습니다.\n", None)])

    def test_overlap_chunks(self):
        warn = "t1과 t3이 app.py를 함께 수정했습니다. 순서대로 병합하고 두 번째 병합에서 충돌을 확인하세요."
        chunks = gl.overlap_chunks({"tasks": ["t1", "t2", "t3"], "warnings": [warn],
                                    "summary": {"files": 2, "conflicts": 1}})
        self.assertEqual(chunks[0], ("검사한 작업: t1, t2, t3\n변경 파일 2개, 겹치는 파일 1개\n\n", None))
        self.assertEqual(chunks[1], ("⚠ " + warn + "\n", "warn"))
        empty = gl.overlap_chunks({"tasks": [], "warnings": [], "summary": {"files": 0, "conflicts": 0}})
        self.assertIn("없음", empty[0][0])
        self.assertEqual(empty[1][0], "겹치는 파일이 없습니다. 어떤 순서로 병합해도 됩니다.\n")

    def test_merge_block_reason(self):
        self.assertIsNone(gl.merge_block_reason(task(1, "done")))
        self.assertEqual(gl.merge_block_reason(task(1, "running")), "t1은 완료 상태가 아닙니다.")
        self.assertEqual(gl.merge_block_reason(task(2, "merged")), "t2는 완료 상태가 아닙니다.")
        for status in ("queued", "failed", "cancelled"):
            self.assertIsNotNone(gl.merge_block_reason(task(1, status)))

    def test_merge_confirm_message(self):
        msg = gl.merge_confirm_message(task(4, "done", title="결제"), ["app.py", "b.py"])
        self.assertEqual(msg, "t4 결제\n\n변경 파일:\n  app.py\n  b.py\n\n원본 저장소에 병합할까요?")
        self.assertIn("  (변경 없음)", gl.merge_confirm_message(task(), []))
        many = gl.merge_confirm_message(task(), [f"f{i}.py" for i in range(20)])
        self.assertIn("  f14.py\n  ... 외 5개", many)
        self.assertNotIn("f15.py", many)

    def test_default_project_name(self):
        self.assertEqual(gl.default_project_name("/tmp/demo-shop"), "demo-shop")
        self.assertEqual(gl.default_project_name("/tmp/demo-shop/"), "demo-shop")

    def test_parse_task_form(self):
        self.assertEqual(gl.parse_task_form(" 로그인 ", "app.py 수정\n", "30"),
                         ("로그인", "app.py 수정", 30.0))
        with self.assertRaisesRegex(ValueError, "제목과 프롬프트/명령을 입력하세요"):
            gl.parse_task_form("  ", "x", "600")
        with self.assertRaisesRegex(ValueError, "제목과 프롬프트/명령을 입력하세요"):
            gl.parse_task_form("제목", "\n", "600")
        with self.assertRaisesRegex(ValueError, "시간 제한은 숫자로"):
            gl.parse_task_form("제목", "x", "십초")

    def test_parse_parallel(self):
        self.assertEqual(gl.parse_parallel("3"), 3)
        self.assertEqual(gl.parse_parallel(" 2 "), 2)
        for bad in ("", "abc", "0", "-1", "1.5"):
            with self.assertRaisesRegex(ValueError, "1 이상의 정수"):
                gl.parse_parallel(bad)

    def test_close_needs_confirm(self):
        self.assertTrue(gl.close_needs_confirm(2, run_busy=True))
        self.assertFalse(gl.close_needs_confirm(0, run_busy=True))
        self.assertFalse(gl.close_needs_confirm(2, run_busy=False))  # 다른 터미널에서 실행 중

    def test_gui_logic_does_not_need_tkinter(self):
        code = ("import sys; sys.modules['tkinter'] = None\n"
                "import agentdock_mini.gui_logic\n"
                "assert 'agentdock_mini.gui' not in sys.modules\n")
        proc = subprocess.run([sys.executable, "-c", code], cwd=MINI, capture_output=True, text=True)
        self.assertEqual(proc.returncode, 0, proc.stderr)

    def test_gui_module_imports_with_stub_tkinter(self):
        """tkinter 가 없는 환경에서도 gui.py 의 import·이름 오류는 잡아낸다."""
        code = ("import sys; from unittest import mock\n"
                "tk = mock.MagicMock()\n"
                "sys.modules.update({'tkinter': tk, 'tkinter.filedialog': tk, 'tkinter.messagebox': tk,\n"
                "                    'tkinter.simpledialog': tk, 'tkinter.ttk': tk})\n"
                "import agentdock_mini.gui as g\n"
                "assert callable(g.main) and g.App and g.TaskDialog\n")
        proc = subprocess.run([sys.executable, "-c", code], cwd=MINI, capture_output=True, text=True)
        self.assertEqual(proc.returncode, 0, proc.stderr)


class PipelineEventTextTest(unittest.TestCase):
    """자동 흐름 이벤트 → 화면 글(CLI auto 출력과 GUI '전체 작업' 탭이 함께 쓴다)."""
    NEEDS = {"task_id": 2, "title": "결제", "branch": "mini/t2-x", "files": ["app.py"],
             "reason": "충돌 해결 실패: app.py", "how": "git -C /tmp/shop merge mini/t2-x"}

    def test_project_and_plan(self):
        lines = gl.pipeline_event_lines("project", {"name": "shop", "path": "/tmp/shop",
                                                    "base_branch": "main", "created_repo": True})
        self.assertEqual(lines, ["* Git 저장소가 없어 새로 만들고 첫 커밋을 저장했습니다 (/tmp/shop)",
                                 "* 프로젝트를 등록했습니다: shop (/tmp/shop, 기준 브랜치 main)"])
        self.assertEqual(len(gl.pipeline_event_lines("project", {"name": "s", "path": "/p", "base_branch": "main",
                                                                 "created_repo": False})), 1)
        plan = gl.pipeline_event_lines("plan", {"run_id": 3, "tasks": [
            {"id": 7, "title": "로그인", "agent": "mock", "input": "app.py"}]})
        self.assertEqual(plan, ["[관리 AI] 전체 작업을 하위 작업 1개로 나눴습니다 (run 3)", "  t7 (mock) 로그인"])

    def test_status_log_review_merge(self):
        self.assertEqual(gl.pipeline_event_lines("task_status", {"task_id": 1, "status": "conflict"}),
                         ["[t1] 상태: 충돌"])
        self.assertEqual(gl.pipeline_event_lines("log", {"task_id": 1, "stream": "stderr", "line": "x"}),
                         ["[t1]! x"])
        self.assertEqual(gl.pipeline_event_lines("review", {"task_id": 1, "approve": False, "reason": "무관"}),
                         ["[관리 AI] t1 검토: 거부 — 무관"])
        self.assertEqual(gl.pipeline_event_lines("merge", {"task_id": 2, "merged": True,
                                                           "resolved_files": ["app.py"], "unresolved_files": []}),
                         ["[병합] t2 병합했습니다 (충돌을 관리 AI가 해결)"])
        self.assertIn("되돌렸습니다", gl.pipeline_event_lines("merge", {
            "task_id": 2, "merged": False, "resolved_files": [], "unresolved_files": ["app.py"]})[0])
        self.assertEqual(gl.pipeline_event_lines("conflict_resolved", {"task_id": 2, "files": ["a", "b"]}),
                         ["[관리 AI] t2 충돌 부분만 골라 해결했습니다: a, b"])
        self.assertEqual(gl.pipeline_event_lines("unknown", {}), [])

    def test_needs_user_message_has_id_files_and_how(self):
        msg = gl.needs_user_message(self.NEEDS)
        for part in ("t2", "app.py", "git -C /tmp/shop merge mini/t2-x", "병합 전 상태"):
            self.assertIn(part, msg)
        lines = gl.pipeline_event_lines("needs_user", self.NEEDS)
        self.assertTrue(all(line.startswith("! ") for line in lines))

    def test_finished(self):
        data = {"run_id": 1, "status": "needs_user", "note": "병합됨 1개, 충돌 1개", "results": [
            {"task_id": 1, "title": "a", "status": "merged", "merge": "병합됨", "reason": None, "review": "승인"},
            {"task_id": 2, "title": "b", "status": "conflict", "merge": None, "reason": "충돌", "review": "승인"}]}
        lines = gl.pipeline_event_lines("finished", data)
        self.assertEqual(lines[1], "run 1 결과: 사용자 확인 필요 (병합됨 1개, 충돌 1개)")
        self.assertEqual(lines[2:], ["  t1  병합됨  a  — 병합됨", "  t2  충돌  b  — 충돌"])
        self.assertTrue(gl.run_finished_is_alert(data))
        self.assertFalse(gl.run_finished_is_alert(dict(data, status="done")))


class GuiWithoutTkinterTest(TempEnvTestCase):
    def test_gui_command_prints_install_hint(self):
        out = io.StringIO()
        saved = {k: sys.modules.pop(k) for k in list(sys.modules)
                 if k == "agentdock_mini.gui" or k.split(".")[0] in ("tkinter", "_tkinter")}
        try:
            with mock.patch.dict(sys.modules, {"tkinter": None}), \
                    contextlib.redirect_stdout(out), contextlib.redirect_stderr(out):
                code = cli_main(["gui"])
        finally:
            sys.modules.pop("agentdock_mini.gui", None)
            sys.modules.update(saved)
        self.assertEqual(code, 1)
        text = out.getvalue()
        self.assertIn("tkinter 를 불러올 수 없습니다", text)
        self.assertIn("sudo apt install python3-tk", text)
        self.assertNotIn("Traceback", text)


if __name__ == "__main__":
    unittest.main()
