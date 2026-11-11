"""통합 테스트: 실제 manager.py(mock 관리자) + mock 작업자 + C agentrun 으로 auto 전체 흐름.

manager.py 가 아직 없으면 건너뛴다.
"""
import importlib
import unittest

from helpers import TempEnvTestCase, git, require_build

from agentdock_mini import gitops, pipeline

GOAL = "app.py 에 로그인 추가, app.py 에 결제 추가, README.md 작성"


def setUpModule():
    require_build()
    try:
        importlib.import_module("agentdock_mini.manager")
    except ModuleNotFoundError:
        raise unittest.SkipTest("agentdock_mini/manager.py 가 아직 없어 통합 테스트를 건너뜁니다")


class PipelineIntegrationTest(TempEnvTestCase):
    def setUp(self):
        super().setUp()
        self.folder = self.make_folder("shop", files={"app.py": "print('쇼핑몰')\n"})
        self.events = []
        self.during_run = []  # 하위 작업이 끝날 때마다 본 원본 상태

    def on_event(self, kind, data):
        self.events.append((kind, data))
        if kind == "task_status" and data["status"] == "done":
            self.during_run.append(((self.folder / "app.py").read_text(encoding="utf-8"),
                                    gitops.head_commit(self.folder)))

    def kinds(self, kind):
        return [d for k, d in self.events if k == kind]

    def test_auto_full_flow(self):
        run_id = pipeline.run_goal(self.db, str(self.folder), GOAL, manager="mock", worker_agent="mock",
                                   parallel=3, on_event=self.on_event)
        tasks = self.db.list_tasks(run_id=run_id)
        project = self.db.get_project(tasks[0]["project_id"])

        # 1. 저장소 자동 준비
        self.assertTrue(self.kinds("project")[0]["created_repo"])
        first = git(self.folder, "rev-list", "--max-parents=0", "HEAD").strip()
        self.assertEqual(git(self.folder, "log", "-1", "--format=%s", first).strip(), "AgentDock Mini: 첫 커밋")
        # 2. 하위 작업 3개, 작업마다 다른 브랜치·worktree
        self.assertEqual([t["title"] for t in tasks], ["app.py 에 로그인 추가", "app.py 에 결제 추가", "README.md 작성"])
        self.assertEqual(len({t["worktree_path"] for t in tasks}), 3)
        self.assertEqual(len({t["branch"] for t in tasks}), 3)
        # 3. 병렬 실행, 실행 중 원본은 그대로
        starts = sorted(t["started_at"] for t in tasks)
        self.assertLess(starts[-1], min(t["ended_at"] for t in tasks))
        self.assertEqual(len(self.during_run), 3)
        first_head = self.during_run[0][1]
        for app, head in self.during_run:
            self.assertEqual((app, head), ("print('쇼핑몰')\n", first_head))
        # 4. 검토 승인
        self.assertEqual([r["approve"] for r in self.kinds("review")], [True] * 3)
        # 5. 순서대로 병합, app.py 충돌은 관리 AI 가 해결
        merges = git(self.folder, "log", "--merges", "--reverse", "--format=%s").splitlines()
        self.assertEqual([m.split()[1] for m in merges], [f"t{t['id']}" for t in tasks])
        self.assertEqual(self.kinds("conflict_resolved"), [{"task_id": tasks[1]["id"], "files": ["app.py"]}])
        app = (self.folder / "app.py").read_text(encoding="utf-8")
        self.assertEqual(app, "print('쇼핑몰')\n# t1: app.py 에 로그인 추가\n# t2: app.py 에 결제 추가\n")
        self.assertFalse(gitops.has_conflict_markers(app))
        self.assertIn("관리 AI가 충돌 해결: app.py", git(self.folder, "log", "-1", "--format=%B", "HEAD~1"))
        # 6. worktree 와 브랜치 모두 정리
        self.assertEqual(git(self.folder, "branch", "--format=%(refname:short)").split(), [project["base_branch"]])
        self.assertEqual(len(git(self.folder, "worktree", "list").splitlines()), 1)
        self.assertFalse((self.folder.parent / "shop.worktrees").exists())
        self.assertEqual(git(self.folder, "status", "--porcelain"), "")
        self.assertEqual([t["status"] for t in tasks], ["merged"] * 3)
        self.assertEqual(self.db.get_run(run_id)["status"], "done")

    def test_unresolvable_conflict_notifies_user(self):
        run_id = pipeline.run_goal(self.db, str(self.folder), "app.py 에 로그인 추가, app.py 에 결제 추가 해결불가",
                                   on_event=self.on_event)
        t1, t2 = self.db.list_tasks(run_id=run_id)
        self.assertEqual((t1["status"], t2["status"]), ("merged", "conflict"))
        self.assertEqual(self.db.get_run(run_id)["status"], "needs_user")
        alert = self.kinds("needs_user")
        self.assertEqual(len(alert), 1)
        self.assertEqual((alert[0]["task_id"], alert[0]["files"]), (t2["id"], ["app.py"]))
        # 원본은 t2 병합 전 상태(= t1 병합 직후) 그대로
        self.assertEqual((self.folder / "app.py").read_text(encoding="utf-8"),
                         "print('쇼핑몰')\n# t1: app.py 에 로그인 추가\n")
        self.assertEqual(git(self.folder, "log", "-1", "--format=%s").strip(), f"mini: t{t1['id']} {t1['title']} 병합")
        self.assertEqual(git(self.folder, "status", "--porcelain"), "")
        self.assertFalse((self.folder / ".git" / "MERGE_HEAD").exists())
        self.assertTrue(gitops.branch_exists(self.folder, t2["branch"]))   # 사용자가 볼 수 있게 남김
        self.assertFalse(gitops.branch_exists(self.folder, t1["branch"]))


if __name__ == "__main__":
    unittest.main()
