"""충돌 처리 병합(gitops.merge_with_resolver)과 정리(cleanup_task, merge_task) 테스트."""
from pathlib import Path

from helpers import TempEnvTestCase, git

from agentdock_mini import gitops
from agentdock_mini.actions import add_project, merge_task


class RepoTestCase(TempEnvTestCase):
    def setUp(self):
        super().setUp()
        self.repo = self.make_folder(files={"app.py": "print('hi')\n", "README.md": "# demo\n"})
        gitops.prepare_project(self.repo)

    def branch(self, task_id, edits, deletes=()):
        """worktree 를 만들어 파일을 고치고 커밋한다. (브랜치, worktree)"""
        branch, wt = gitops.create_worktree(self.repo, "main", task_id, f"task {task_id}")
        for rel, text in edits.items():
            (wt / rel).write_text(text, encoding="utf-8")
        for rel in deletes:
            (wt / rel).unlink()
        gitops.commit_worktree(wt, f"mini: task {task_id}")
        return branch, wt

    def state(self):
        """원본 저장소 상태: (HEAD, 작업 트리 파일 내용, git status)"""
        files = {p.name: p.read_text(encoding="utf-8") for p in self.repo.iterdir() if p.is_file()}
        return gitops.head_commit(self.repo), files, git(self.repo, "status", "--porcelain")


class MergeWithResolverTest(RepoTestCase):
    def test_no_conflict_merges_without_calling_resolver(self):
        b1, _ = self.branch(1, {"README.md": "# demo\nmore\n"})
        calls = []
        result = gitops.merge_with_resolver(self.repo, "main", b1, "merge t1",
                                            lambda p, t: calls.append(p))
        self.assertEqual(result, {"merged": True, "resolved_files": [], "unresolved_files": []})
        self.assertEqual(calls, [])
        self.assertIn("more", (self.repo / "README.md").read_text())
        self.assertEqual(git(self.repo, "log", "-1", "--format=%s %P").split()[:2], ["merge", "t1"])
        self.assertEqual(len(git(self.repo, "log", "-1", "--format=%P").split()), 2)  # 병합 커밋

    def test_resolver_fixes_conflict(self):
        b1, _ = self.branch(1, {"app.py": "print('hi')\nlogin()\n"})
        b2, _ = self.branch(2, {"app.py": "print('hi')\npay()\n"})
        gitops.merge_branch(self.repo, "main", b1, "merge t1")
        seen = {}

        def resolver(path, text):
            seen[path] = text
            return "print('hi')\nlogin()\npay()\n"

        result = gitops.merge_with_resolver(self.repo, "main", b2, "merge t2", resolver)
        self.assertEqual(result, {"merged": True, "resolved_files": ["app.py"], "unresolved_files": []})
        self.assertIn("<<<<<<<", seen["app.py"])          # resolver 는 충돌 표시가 든 내용을 받는다
        app = (self.repo / "app.py").read_text()
        self.assertEqual(app, "print('hi')\nlogin()\npay()\n")
        self.assertFalse(gitops.has_conflict_markers(app))
        self.assertEqual(git(self.repo, "status", "--porcelain"), "")
        self.assertFalse((self.repo / ".git" / "MERGE_HEAD").exists())
        body = git(self.repo, "log", "-1", "--format=%B")
        self.assertIn("관리 AI가 충돌 해결: app.py", body)
        self.assertEqual(len(git(self.repo, "log", "-1", "--format=%P").split()), 2)

    def test_unresolved_conflict_restores_original_exactly(self):
        b1, _ = self.branch(1, {"app.py": "print('hi')\nlogin()\n", "README.md": "# t1\n"})
        b2, _ = self.branch(2, {"app.py": "print('hi')\npay()\n", "new.txt": "n\n"})
        gitops.merge_branch(self.repo, "main", b1, "merge t1")
        before = self.state()
        result = gitops.merge_with_resolver(self.repo, "main", b2, "merge t2", lambda p, t: None)
        self.assertEqual(result, {"merged": False, "resolved_files": [], "unresolved_files": ["app.py"]})
        self.assertEqual(self.state(), before)
        self.assertFalse((self.repo / "new.txt").exists())
        self.assertFalse((self.repo / ".git" / "MERGE_HEAD").exists())

    def test_one_unresolved_file_aborts_everything(self):
        b1, _ = self.branch(1, {"app.py": "a\n", "README.md": "r1\n"})
        b2, _ = self.branch(2, {"app.py": "b\n", "README.md": "r2\n"})
        gitops.merge_branch(self.repo, "main", b1, "merge t1")
        before = self.state()
        result = gitops.merge_with_resolver(
            self.repo, "main", b2, "merge t2", lambda p, t: "fixed\n" if p == "README.md" else None)
        self.assertFalse(result["merged"])
        self.assertEqual(result["unresolved_files"], ["app.py"])
        self.assertEqual(self.state(), before)  # README.md 해결분도 쓰지 않았다

    def test_resolver_output_with_markers_is_unresolved(self):
        b1, _ = self.branch(1, {"app.py": "a\n"})
        b2, _ = self.branch(2, {"app.py": "b\n"})
        gitops.merge_branch(self.repo, "main", b1, "merge t1")
        before = self.state()
        result = gitops.merge_with_resolver(self.repo, "main", b2, "m", lambda p, t: t)  # 표시를 그대로 돌려줌
        self.assertEqual(result["unresolved_files"], ["app.py"])
        self.assertEqual(self.state(), before)

    def test_delete_modify_conflict_does_not_call_resolver(self):
        b1, _ = self.branch(1, {}, deletes=["app.py"])
        b2, _ = self.branch(2, {"app.py": "print('changed')\n"})
        gitops.merge_branch(self.repo, "main", b1, "merge t1")
        before = self.state()
        calls = []
        result = gitops.merge_with_resolver(self.repo, "main", b2, "m",
                                            lambda p, t: calls.append(p) or "x\n")
        self.assertEqual(calls, [])
        self.assertFalse(result["merged"])
        self.assertEqual(result["unresolved_files"], ["app.py"])
        self.assertEqual(self.state(), before)

    def test_binary_conflict_does_not_call_resolver(self):
        (self.repo / "logo.bin").write_bytes(b"\0\1\2")
        git(self.repo, "add", "logo.bin")
        git(self.repo, "-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q", "-m", "bin")
        b1, wt1 = gitops.create_worktree(self.repo, "main", 1, "a")
        (wt1 / "logo.bin").write_bytes(b"\0\1\3")
        gitops.commit_worktree(wt1, "a")
        b2, wt2 = gitops.create_worktree(self.repo, "main", 2, "b")
        (wt2 / "logo.bin").write_bytes(b"\0\1\4")
        gitops.commit_worktree(wt2, "b")
        gitops.merge_branch(self.repo, "main", b1, "merge t1")
        head = gitops.head_commit(self.repo)
        calls = []
        result = gitops.merge_with_resolver(self.repo, "main", b2, "m", lambda p, t: calls.append(p))
        self.assertEqual((calls, result["merged"], result["unresolved_files"]), ([], False, ["logo.bin"]))
        self.assertEqual(gitops.head_commit(self.repo), head)
        self.assertEqual((self.repo / "logo.bin").read_bytes(), b"\0\1\3")

    def test_resolver_exception_restores_original(self):
        b1, _ = self.branch(1, {"app.py": "a\n"})
        b2, _ = self.branch(2, {"app.py": "b\n"})
        gitops.merge_branch(self.repo, "main", b1, "merge t1")
        before = self.state()

        def boom(path, text):
            raise RuntimeError("AI 고장")

        with self.assertRaises(RuntimeError):
            gitops.merge_with_resolver(self.repo, "main", b2, "m", boom)
        self.assertEqual(self.state(), before)
        self.assertFalse((self.repo / ".git" / "MERGE_HEAD").exists())

    def test_crlf_is_kept_in_resolution(self):
        b1, _ = self.branch(1, {"app.py": "x\n"})
        b2, wt2 = gitops.create_worktree(self.repo, "main", 2, "crlf")
        (wt2 / "app.py").write_bytes(b"y\r\n")
        gitops.commit_worktree(wt2, "crlf")
        gitops.merge_branch(self.repo, "main", b1, "merge t1")
        result = gitops.merge_with_resolver(self.repo, "main", b2, "m", lambda p, t: "x\r\ny\r\n")
        self.assertTrue(result["merged"])
        self.assertEqual((self.repo / "app.py").read_bytes(), b"x\r\ny\r\n")

    def test_refuses_dirty_original(self):
        b1, _ = self.branch(1, {"README.md": "x\n"})
        (self.repo / "app.py").write_text("dirty\n")
        with self.assertRaisesRegex(gitops.GitError, "커밋하지 않은 변경"):
            gitops.merge_with_resolver(self.repo, "main", b1, "m", lambda p, t: None)
        self.assertEqual((self.repo / "app.py").read_text(), "dirty\n")


class CleanupTest(RepoTestCase):
    def test_merged_task_removes_worktree_and_branch(self):
        b1, wt = self.branch(1, {"README.md": "x\n"})
        gitops.merge_branch(self.repo, "main", b1, "merge")
        msg = gitops.cleanup_task(self.repo, wt, b1, merged=True)
        self.assertEqual(msg, "worktree 와 브랜치를 정리했습니다.")
        self.assertFalse(wt.exists())
        self.assertFalse(wt.parent.exists())  # 비어 있던 <프로젝트>.worktrees 폴더도 지웠다
        self.assertFalse(gitops.branch_exists(self.repo, b1))
        self.assertNotIn(str(wt), git(self.repo, "worktree", "list"))

    def test_unmerged_task_keeps_branch(self):
        b1, wt = self.branch(1, {"README.md": "x\n"})
        b2, wt2 = self.branch(2, {"README.md": "y\n"})
        msg = gitops.cleanup_task(self.repo, wt, b1, merged=False)
        self.assertIn(f"브랜치 {b1} 는 남김", msg)
        self.assertFalse(wt.exists())
        self.assertTrue(wt2.exists() and wt.parent.exists())  # 다른 작업의 worktree 는 그대로
        self.assertTrue(gitops.branch_exists(self.repo, b1))

    def test_branch_delete_is_safe(self):
        """병합되지 않은 브랜치를 merged=True 로 잘못 정리하려 해도 git branch -d 가 거부한다."""
        b1, wt = self.branch(1, {"README.md": "x\n"})
        with self.assertRaises(gitops.GitError):
            gitops.cleanup_task(self.repo, wt, b1, merged=True)
        self.assertTrue(gitops.branch_exists(self.repo, b1))

    def test_merge_task_cleans_branch_too(self):
        project = add_project(self.db, "demo", self.repo)
        tid = self.db.add_task(project["id"], "edit", "mock", "README.md")
        b1, wt = self.branch(tid, {"README.md": "x\n"})
        self.db.update_task(tid, status="done", branch=b1, worktree_path=str(wt))
        msg = merge_task(self.db, tid)
        self.assertEqual(msg, "t1을 main 브랜치에 병합했습니다. worktree 와 브랜치를 정리했습니다.")
        self.assertEqual(self.db.get_task(tid)["status"], "merged")
        self.assertFalse(Path(wt).exists())
        self.assertFalse(gitops.branch_exists(self.repo, b1))
