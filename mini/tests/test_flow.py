"""실행 → 겹침 검사 → 병합 → 취소/시간 초과까지 전체 흐름 테스트.

실제 bin/agentrun 과 bin/overlap 을 사용한다(make 가 먼저 필요).
"""
import contextlib
import io
import os
import threading
import time
import unittest
from pathlib import Path

from helpers import TempEnvTestCase, git, require_build, wait_until

from agentdock_mini import gitops
from agentdock_mini.__main__ import main as cli_main
from agentdock_mini.actions import add_project, merge_task, task_changes
from agentdock_mini.overlap import check_project, josa
from agentdock_mini.runner import RunnerError
from agentdock_mini.scheduler import Scheduler, cancel_task


def setUpModule():
    require_build()


def processes_with(marker):
    """'sleep <marker>' 로 실행 중인 프로세스 PID 목록"""
    found = []
    for d in Path("/proc").iterdir():
        if not d.name.isdigit():
            continue
        try:
            cmd = (d / "cmdline").read_bytes().replace(b"\0", b" ").decode(errors="replace")
        except OSError:
            continue
        if cmd.strip() == f"sleep {marker}":
            found.append(int(d.name))
    return found


class FlowTest(TempEnvTestCase):
    def setUp(self):
        super().setUp()
        self.folder = self.make_folder(files={"app.py": "print('hi')\n", "README.md": "# demo\n"})
        self.project = add_project(self.db, "demo", self.folder, allow_init=True)
        self.base_head = gitops.head_commit(self.folder)

    def add(self, title, agent, text, timeout=60):
        return self.db.add_task(self.project["id"], title, agent, text, timeout=timeout)

    def test_parallel_mock_tasks_are_isolated(self):
        t1 = self.add("first", "mock", "app.py 에 인사 추가")
        t2 = self.add("second", "mock", "app.py 에 로그 추가")
        t3 = self.add("third", "mock", "notes.txt 작성")
        Scheduler(self.db, parallel=2).run_queued()

        tasks = {t: self.db.get_task(t) for t in (t1, t2, t3)}
        for t in tasks.values():
            self.assertEqual(t["status"], "done", t["reason"])
        # 서로 다른 worktree 에서 실행됐다
        self.assertEqual(len({t["worktree_path"] for t in tasks.values()}), 3)
        # 첫 두 작업은 동시에 실행됐다(하나가 끝나기 전에 다른 하나가 시작)
        self.assertLess(tasks[t2]["started_at"], tasks[t1]["ended_at"])
        # 원본 폴더는 바뀌지 않았다
        self.assertEqual((self.folder / "app.py").read_text(), "print('hi')\n")
        self.assertFalse((self.folder / "notes.txt").exists())
        self.assertEqual(gitops.head_commit(self.folder), self.base_head)
        self.assertEqual(git(self.folder, "status", "--porcelain"), "")
        # 각 브랜치에는 자기 변경만 있다
        self.assertEqual(task_changes(self.db, t3)[0], ["notes.txt"])
        self.assertIn("t1: app.py", task_changes(self.db, t1)[1])
        # 로그가 저장됐다
        lines = [r["line"] for r in self.db.get_logs(t1)]
        self.assertTrue(any("완료" in l for l in lines))

    def test_check_overlap_and_merge_conflict_rollback(self):
        t1 = self.add("first", "mock", "app.py 에 인사 추가")
        t2 = self.add("second", "mock", "README.md 보완")
        t3 = self.add("third", "mock", "app.py 에 로그 추가")
        Scheduler(self.db, parallel=3).run_queued()

        result = check_project(self.db, self.project)
        self.assertEqual(result["conflicts"], [{"path": "app.py", "tasks": ["t1", "t3"]}])
        self.assertEqual(result["warnings"],
                         ["t1과 t3이 app.py를 함께 수정했습니다. 순서대로 병합하고 두 번째 병합에서 충돌을 확인하세요."])

        merge_task(self.db, t1)
        self.assertEqual(self.db.get_task(t1)["status"], "merged")
        self.assertFalse(Path(self.db.get_task(t1)["worktree_path"]).exists())
        merge_task(self.db, t2)  # 겹치지 않는 작업은 문제없이 병합된다

        before = gitops.head_commit(self.folder)
        before_app = (self.folder / "app.py").read_text()
        with self.assertRaises(gitops.MergeConflict) as ctx:
            merge_task(self.db, t3)
        self.assertEqual(ctx.exception.files, ["app.py"])
        # 원본 저장소는 merge 전 상태 그대로
        self.assertEqual(gitops.head_commit(self.folder), before)
        self.assertEqual((self.folder / "app.py").read_text(), before_app)
        self.assertEqual(git(self.folder, "status", "--porcelain"), "")
        self.assertFalse((self.folder / ".git" / "MERGE_HEAD").exists())
        self.assertEqual(self.db.get_task(t3)["status"], "done")

    def test_cancel_running_task_leaves_no_process(self):
        marker = "37.%d" % os.getpid()  # 다른 프로세스와 구별되는 sleep 인자
        tid = self.add("long", "shell", f"sh -c 'sleep {marker} & sleep {marker}'")
        th = threading.Thread(target=Scheduler(self.db).run_queued)
        th.start()
        self.assertTrue(wait_until(lambda: self.db.get_task(tid)["pid"]))
        self.assertTrue(wait_until(lambda: len(processes_with(marker)) == 2))

        print_msg = cancel_task(self.db, tid)
        self.assertIn("취소", print_msg)
        th.join(20)
        self.assertFalse(th.is_alive())

        task = self.db.get_task(tid)
        self.assertEqual(task["status"], "cancelled")
        self.assertIsNone(task["pid"])
        self.assertTrue(wait_until(lambda: processes_with(marker) == [], timeout=5))
        self.assertFalse(Path(task["worktree_path"]).exists())  # worktree 정리

    def test_cancel_queued_task(self):
        tid = self.add("later", "mock", "x.txt")
        cancel_task(self.db, tid)
        self.assertEqual(self.db.get_task(tid)["status"], "cancelled")
        Scheduler(self.db).run_queued()  # 취소된 작업은 실행되지 않는다
        self.assertIsNone(self.db.get_task(tid)["branch"])

    def test_timeout_marks_failed_with_reason(self):
        tid = self.add("slow", "shell", "sleep 10", timeout=1)
        start = time.monotonic()
        Scheduler(self.db).run_queued()
        self.assertLess(time.monotonic() - start, 8)
        task = self.db.get_task(tid)
        self.assertEqual(task["status"], "failed")
        self.assertIn("시간 초과", task["reason"])

    def test_failing_agent_and_missing_command(self):
        t1 = self.add("fail", "mock", "일부러 실패")
        t2 = self.add("missing", "shell", "no-such-command-agentdock --x")
        Scheduler(self.db).run_queued()
        self.assertEqual(self.db.get_task(t1)["status"], "failed")
        self.assertEqual(self.db.get_task(t1)["reason"], "종료 코드 1")
        self.assertEqual(self.db.get_task(t2)["status"], "failed")
        self.assertIn("no-such-command-agentdock", self.db.get_task(t2)["reason"])

    def test_broken_screen_callback_does_not_break_tasks(self):
        def broken(kind, task_id, data):
            raise BrokenPipeError(32, "Broken pipe")  # 예: 출력이 끊긴 터미널
        tid = self.add("x", "mock", "x.txt 작성")
        Scheduler(self.db, on_event=broken).run_queued()
        self.assertEqual(self.db.get_task(tid)["status"], "done")

    def test_stale_running_task_recovered(self):
        tid = self.add("stale", "mock", "x")
        self.db.update_task(tid, status="running", started_at=time.time() - 120, pid=None)
        Scheduler(self.db).recover_stale()
        task = self.db.get_task(tid)
        self.assertEqual(task["status"], "failed")
        self.assertEqual(task["reason"], "앱 종료로 중단됨")

    def test_refuses_to_run_without_agentrun(self):
        os.environ["AGENTDOCK_MINI_BIN"] = str(self.tmp / "no-bin")
        tid = self.add("x", "mock", "x")
        with self.assertRaises(RunnerError) as ctx:
            Scheduler(self.db).run_queued()
        self.assertIn("make", str(ctx.exception))
        self.assertEqual(self.db.get_task(tid)["status"], "queued")

    def test_cli_end_to_end(self):
        def cli(*args):
            out = io.StringIO()
            with contextlib.redirect_stdout(out), contextlib.redirect_stderr(out):
                code = cli_main(list(args))
            return code, out.getvalue()

        self.assertEqual(cli("task", "add", "demo", "a", "--agent", "mock", "--input", "app.py 수정")[0], 0)
        self.assertEqual(cli("task", "add", "demo", "b", "--agent", "mock", "--input", "app.py 고침")[0], 0)
        code, out = cli("run", "demo", "--parallel", "2")
        self.assertEqual(code, 0)
        self.assertIn("[t1]", out)
        code, out = cli("check", "demo")
        self.assertIn("t1과 t2가 app.py를 함께 수정했습니다", out)
        code, out = cli("diff", "t1")
        self.assertIn("app.py", out)
        self.assertEqual(cli("merge", "t1")[0], 0)
        code, out = cli("merge", "t2")
        self.assertEqual(code, 1)
        self.assertIn("충돌", out)
        code, out = cli("logs", "t1")
        self.assertIn("완료", out)
        code, out = cli("task", "list", "demo")
        self.assertIn("병합됨", out)
        code, out = cli("cancel", "t1")
        self.assertEqual(code, 1)


class JosaTest(unittest.TestCase):
    def test_josa(self):
        self.assertEqual(josa("t1", "과", "와"), "t1과")
        self.assertEqual(josa("t2", "과", "와"), "t2와")
        self.assertEqual(josa("app.py", "을", "를"), "app.py를")
        self.assertEqual(josa("index.html", "을", "를"), "index.html을")
        self.assertEqual(josa("설정", "을", "를"), "설정을")


if __name__ == "__main__":
    unittest.main()
