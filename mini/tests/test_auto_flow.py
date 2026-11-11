"""자동 흐름(pipeline) 단위 테스트. 관리 AI(manager.py)는 가짜 모듈로 바꿔 검사한다.

실제 bin/agentrun 과 mock 작업자를 사용한다(make 가 먼저 필요).
"""
import contextlib
import io
import sqlite3
import threading
import types
from unittest import mock

from helpers import TempEnvTestCase, git, require_build, wait_until

from agentdock_mini import gitops, pipeline
from agentdock_mini.__main__ import main as cli_main
from agentdock_mini.actions import ActionError, add_project
from agentdock_mini.db import Database


def setUpModule():
    require_build()


class FakeManagerError(Exception):
    pass


def fake_manager(plan, approve=lambda task: True, resolve=None):
    """plan: [(제목, 입력)] → 가짜 manager 모듈. resolve(path, text) 기본은 'ours 다음 theirs'."""
    calls = {"review": [], "resolve": []}

    def plan_tasks(goal, project_path, manager="mock", worker_agent="mock", max_tasks=5):
        if plan is None:
            raise FakeManagerError("분할 실패")
        return [{"title": t, "input": i, "agent": worker_agent} for t, i in plan][:max_tasks]

    def review_task(task, diff, manager="mock"):
        calls["review"].append(task["id"])
        ok = approve(task)
        if ok is None:
            raise FakeManagerError("검토 실패")
        return {"approve": ok, "reason": "좋음" if ok else "지시와 무관"}

    def resolve_conflict(path, text, context, manager="mock"):
        calls["resolve"].append((path, context["task_title"]))
        if resolve:
            return resolve(path, text)
        out = []
        for line in text.splitlines(keepends=True):
            if not line.startswith(("<<<<<<<", "=======", ">>>>>>>")):
                out.append(line)
        return "".join(out)

    mod = types.SimpleNamespace(ManagerError=FakeManagerError, MANAGER_KINDS=("mock",),
                                plan_tasks=plan_tasks, review_task=review_task,
                                resolve_conflict=resolve_conflict, calls=calls)
    return mod


class AutoFlowTest(TempEnvTestCase):
    def setUp(self):
        super().setUp()
        self.folder = self.make_folder("shop", files={"app.py": "print('shop')\n"})
        self.events = []

    def run_goal(self, mgr, key=None, **kw):
        with mock.patch.object(pipeline, "_load_manager", return_value=mgr):
            return pipeline.run_goal(self.db, key or str(self.folder), "목표", parallel=3,
                                     on_event=lambda k, d: self.events.append((k, d)), **kw)

    def kinds(self, kind):
        return [d for k, d in self.events if k == kind]

    def test_auto_prepares_repo_and_merges_in_order_with_cleanup(self):
        mgr = fake_manager([("로그인", "app.py 에 로그인"), ("결제", "app.py 에 결제"), ("문서", "README.md 작성")])
        run_id = self.run_goal(mgr)

        # 1. 저장소 자동 준비 + 등록
        project = self.kinds("project")[0]
        self.assertTrue(project["created_repo"])
        self.assertEqual(self.db.get_project("shop")["path"], str(self.folder))
        # 2. 하위 작업과 병합 순서
        tasks = self.db.list_tasks(run_id=run_id)
        self.assertEqual([t["merge_order"] for t in tasks], [1, 2, 3])
        self.assertEqual(len({t["worktree_path"] for t in tasks}), 3)
        # 4~6. 모두 병합 + 충돌 해결 + 정리
        self.assertEqual([t["status"] for t in tasks], ["merged"] * 3)
        self.assertEqual(self.db.get_run(run_id)["status"], "done")
        self.assertEqual(self.kinds("conflict_resolved"), [{"task_id": tasks[1]["id"], "files": ["app.py"]}])
        self.assertEqual((self.folder / "app.py").read_text(),
                         "print('shop')\n# t1: app.py 에 로그인\n# t2: app.py 에 결제\n")
        merges = git(self.folder, "log", "--merges", "--reverse", "--format=%s").splitlines()
        self.assertEqual(merges, ["mini: t1 로그인 병합", "mini: t2 결제 병합", "mini: t3 문서 병합"])
        self.assertEqual(git(self.folder, "branch", "--format=%(refname:short)").split(), ["main"])
        self.assertFalse((self.folder.parent / "shop.worktrees").exists())
        self.assertEqual(git(self.folder, "status", "--porcelain"), "")
        self.assertEqual(self.kinds("finished")[-1]["status"], "done")

    def test_merge_follows_merge_order_not_task_id(self):
        project = add_project(self.db, "shop", self.folder)
        mgr = fake_manager([])
        run_id = self.db.add_run(project["id"], "목표", "mock")
        ids = [self.db.add_task(project["id"], f"작업{i}", "mock", f"f{i}.txt 작성", run_id=run_id,
                                merge_order=order) for i, order in ((1, 3), (2, 1), (3, 2))]
        pipeline._execute(self.db, run_id, 3, lambda k, d: None, None)
        self.assertEqual(pipeline.merge_run(self.db, run_id, mgr=mgr), "done")
        merges = git(self.folder, "log", "--merges", "--reverse", "--format=%s").splitlines()
        self.assertEqual(merges, [f"mini: t{ids[1]} 작업2 병합", f"mini: t{ids[2]} 작업3 병합",
                                  f"mini: t{ids[0]} 작업1 병합"])
        self.assertEqual(mgr.calls["review"], [ids[1], ids[2], ids[0]])

    def test_unresolvable_conflict_needs_user_and_keeps_original(self):
        mgr = fake_manager([("a", "app.py 에 A"), ("b", "app.py 에 B"), ("c", "c.txt 작성")],
                           resolve=lambda path, text: None)
        snapshot = {}

        def on_merge_event(k, d):
            self.events.append((k, d))
            if k == "task_status" and d["status"] == "merged" and d["task_id"] == 1:
                snapshot["head"] = gitops.head_commit(self.folder)
                snapshot["app"] = (self.folder / "app.py").read_text()

        with mock.patch.object(pipeline, "_load_manager", return_value=mgr):
            run_id = pipeline.run_goal(self.db, str(self.folder), "목표", on_event=on_merge_event)
        t1, t2, t3 = self.db.list_tasks(run_id=run_id)
        self.assertEqual((t1["status"], t2["status"], t3["status"]), ("merged", "conflict", "merged"))
        self.assertEqual(self.db.get_run(run_id)["status"], "needs_user")
        alert = self.kinds("needs_user")[0]
        self.assertEqual(alert["task_id"], t2["id"])
        self.assertEqual(alert["files"], ["app.py"])
        self.assertIn(f"merge {t2['branch']}", alert["how"])
        # t2 는 들어가지 않았다: app.py 는 t1 병합 직후 그대로, t3 은 그 뒤에 병합됐다
        self.assertEqual((self.folder / "app.py").read_text(), snapshot["app"])
        self.assertNotIn("B", (self.folder / "app.py").read_text())
        self.assertTrue((self.folder / "c.txt").exists())
        self.assertEqual(git(self.folder, "status", "--porcelain"), "")
        # 충돌 작업은 worktree 만 지우고 브랜치는 남긴다
        self.assertTrue(gitops.branch_exists(self.folder, t2["branch"]))
        self.assertFalse(gitops.branch_exists(self.folder, t1["branch"]))
        self.assertFalse(any((self.folder.parent / "shop.worktrees").glob("*")))

    def test_rejected_task_is_not_merged_and_keeps_branch(self):
        mgr = fake_manager([("좋은 작업", "a.txt 작성"), ("나쁜 작업", "b.txt 작성")],
                           approve=lambda t: t["title"] != "나쁜 작업")
        run_id = self.run_goal(mgr)
        good, bad = self.db.list_tasks(run_id=run_id)
        self.assertEqual((good["status"], bad["status"]), ("merged", "rejected"))
        self.assertEqual(bad["review_note"], "거부: 지시와 무관")
        self.assertFalse((self.folder / "b.txt").exists())
        self.assertTrue(gitops.branch_exists(self.folder, bad["branch"]))
        self.assertEqual(self.db.get_run(run_id)["status"], "needs_user")

    def test_failed_task_is_skipped(self):
        mgr = fake_manager([("ok", "a.txt 작성"), ("bad", "실패 시키기")])
        run_id = self.run_goal(mgr)
        ok, bad = self.db.list_tasks(run_id=run_id)
        self.assertEqual((ok["status"], bad["status"]), ("merged", "failed"))
        self.assertEqual(bad["merge_note"], "건너뜀(failed)")
        self.assertEqual(mgr.calls["review"], [ok["id"]])  # 실패한 작업은 검토하지 않는다
        self.assertFalse(any((self.folder.parent / "shop.worktrees").glob("*")))

    def test_manager_error_in_plan_marks_run_failed(self):
        add_project(self.db, "shop", self.folder)
        head = gitops.head_commit(self.folder)
        with self.assertRaises(FakeManagerError):
            self.run_goal(fake_manager(None), key="shop")
        run = self.db.list_runs()[0]
        self.assertEqual(run["status"], "failed")
        self.assertIn("관리 AI 오류: 분할 실패", run["note"])
        self.assertEqual(gitops.head_commit(self.folder), head)

    def test_manager_error_in_review_cleans_worktrees_and_keeps_original(self):
        add_project(self.db, "shop", self.folder)
        head = gitops.head_commit(self.folder)
        mgr = fake_manager([("a", "a.txt 작성"), ("b", "b.txt 작성")], approve=lambda t: None)
        with self.assertRaises(FakeManagerError):
            self.run_goal(mgr, key="shop")
        run = self.db.list_runs()[0]
        self.assertEqual(run["status"], "failed")
        self.assertEqual(gitops.head_commit(self.folder), head)
        self.assertFalse(any((self.folder.parent / "shop.worktrees").glob("*")))
        for t in self.db.list_tasks(run_id=run["id"]):
            self.assertTrue(gitops.branch_exists(self.folder, t["branch"]))  # 결과는 브랜치에 남는다

    def test_stop_cancels_tasks_and_skips_merge(self):
        add_project(self.db, "shop", self.folder)
        head = gitops.head_commit(self.folder)
        mgr = fake_manager([("느림", "a.txt 작성")])
        stop = threading.Event()
        with mock.patch.object(pipeline, "_load_manager", return_value=mgr), \
                mock.patch.dict("os.environ", {"AGENTDOCK_MOCK_DELAY": "30"}):
            th = threading.Thread(target=lambda: self.assertRaises(
                pipeline.RunStopped, pipeline.run_goal, self.db, "shop", "목표", stop=stop))
            th.start()
            self.assertTrue(wait_until(lambda: any(t["pid"] for t in self.db.list_tasks())))
            stop.set()
            th.join(30)
        self.assertFalse(th.is_alive())
        run = self.db.list_runs()[0]
        self.assertEqual((run["status"], run["note"]), ("failed", "사용자가 중단함"))
        self.assertEqual(self.db.list_tasks()[0]["status"], "cancelled")
        self.assertEqual(mgr.calls["review"], [])
        self.assertEqual(gitops.head_commit(self.folder), head)

    def test_refuses_dirty_original_before_planning(self):
        add_project(self.db, "shop", self.folder)
        (self.folder / "app.py").write_text("dirty\n")
        with self.assertRaisesRegex(ActionError, "커밋하지 않은 변경"):
            self.run_goal(fake_manager([("a", "a.txt")]), key="shop")
        self.assertEqual(self.db.list_runs(), [])

    def test_plain_run_does_not_take_pipeline_tasks(self):
        project = add_project(self.db, "shop", self.folder)
        run_id = self.db.add_run(project["id"], "목표", "mock")
        sub = self.db.add_task(project["id"], "하위", "mock", "a.txt", run_id=run_id, merge_order=1)
        alone = self.db.add_task(project["id"], "단독", "mock", "b.txt")
        from agentdock_mini.scheduler import Scheduler
        Scheduler(self.db).run_queued()
        self.assertEqual(self.db.get_task(sub)["status"], "queued")
        self.assertEqual(self.db.get_task(alone)["status"], "done")

    def test_cli_auto_runs_and_run_show(self):
        def cli(*args):
            out = io.StringIO()
            with contextlib.redirect_stdout(out), contextlib.redirect_stderr(out):
                code = cli_main(list(args))
            return code, out.getvalue()

        mgr = fake_manager([("a", "app.py 에 A"), ("b", "app.py 에 B")], resolve=lambda p, t: None)
        with mock.patch.object(pipeline, "_load_manager", return_value=mgr):
            code, out = cli("auto", str(self.folder), "목표")
        self.assertEqual(code, 2)  # 사용자 확인 필요
        self.assertIn("Git 저장소가 없어 새로 만들고 첫 커밋을 저장했습니다", out)
        self.assertIn("[관리 AI] 전체 작업을 하위 작업 2개로 나눴습니다 (run 1)", out)
        self.assertIn("! 사용자 확인 필요: t2 b", out)
        self.assertIn("run 1 결과: 사용자 확인 필요", out)
        code, out = cli("runs")
        self.assertRegex(out, r"(?m)^1\s+shop\s+사용자 확인 필요")
        code, out = cli("run-show", "1")
        self.assertEqual(code, 0)
        self.assertRegex(out, r"(?m)^1\s+t1\s+병합됨")
        self.assertRegex(out, r"(?m)^2\s+t2\s+충돌\s.*충돌 해결 실패: app.py")
        self.assertEqual(cli("run-show", "9")[0], 1)
        code, out = cli("auto", "/없는/폴더", "목표")
        self.assertEqual(code, 1)
        self.assertIn("등록된 프로젝트도 아니고 폴더도 아닙니다", out)

    def test_cli_project_add_no_init(self):
        out = io.StringIO()
        with contextlib.redirect_stdout(out), contextlib.redirect_stderr(out):
            self.assertEqual(cli_main(["project", "add", "shop", str(self.folder), "--no-init"]), 1)
            self.assertEqual(cli_main(["project", "add", "shop", str(self.folder), "--init"]), 0)
        self.assertIn("--no-init 을 빼고", out.getvalue())
        self.assertIn("Git 저장소가 없어 새로 만들고 첫 커밋을 저장했습니다", out.getvalue())


class MigrationTest(TempEnvTestCase):
    OLD_SCHEMA = """
    CREATE TABLE projects (id INTEGER PRIMARY KEY AUTOINCREMENT, name TEXT NOT NULL UNIQUE,
        path TEXT NOT NULL, base_branch TEXT NOT NULL, created_at REAL NOT NULL);
    CREATE TABLE tasks (id INTEGER PRIMARY KEY AUTOINCREMENT, project_id INTEGER NOT NULL REFERENCES projects(id),
        title TEXT NOT NULL, agent TEXT NOT NULL, prompt_or_command TEXT NOT NULL,
        status TEXT NOT NULL DEFAULT 'queued', branch TEXT, worktree_path TEXT, exit_code INTEGER,
        reason TEXT, timeout REAL NOT NULL DEFAULT 600, pid INTEGER, created_at REAL NOT NULL,
        started_at REAL, ended_at REAL);
    CREATE TABLE logs (task_id INTEGER NOT NULL REFERENCES tasks(id), seq INTEGER NOT NULL, ts REAL NOT NULL,
        stream TEXT NOT NULL, line TEXT NOT NULL, PRIMARY KEY (task_id, seq));
    INSERT INTO projects VALUES (1, 'old', '/tmp/old', 'main', 0);
    INSERT INTO tasks (project_id, title, agent, prompt_or_command, status, created_at)
        VALUES (1, '예전 작업', 'mock', 'x', 'merged', 0);
    """

    def test_old_db_file_still_works(self):
        path = self.tmp / "old.db"
        conn = sqlite3.connect(path)
        conn.executescript(self.OLD_SCHEMA)
        conn.commit()
        conn.close()

        db = Database(path)
        try:
            old = db.get_task(1)
            self.assertEqual((old["title"], old["status"], old["run_id"], old["merge_order"]),
                             ("예전 작업", "merged", None, None))
            run_id = db.add_run(1, "새 목표", "mock")
            tid = db.add_task(1, "하위", "mock", "y", run_id=run_id, merge_order=1)
            self.assertEqual([t["id"] for t in db.list_tasks(run_id=run_id)], [tid])
            self.assertEqual([t["id"] for t in db.list_tasks(run_id=None)], [1])
            self.assertEqual(len(db.list_tasks()), 2)
            db.update_run(run_id, status="done")
            self.assertEqual(db.get_run(run_id)["status"], "done")
        finally:
            db.close()
        Database(path).close()  # 두 번 열어도(이미 마이그레이션됨) 문제없다
