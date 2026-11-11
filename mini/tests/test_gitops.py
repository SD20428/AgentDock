import os
import unittest

from helpers import TempEnvTestCase, git

from agentdock_mini import gitops
from agentdock_mini.actions import ActionError, add_project


class ProjectRegistrationTest(TempEnvTestCase):
    def test_init_creates_first_commit(self):
        folder = self.make_folder(files={"app.py": "print('hi')\n"})
        project = add_project(self.db, "demo", folder, allow_init=True)
        self.assertEqual(project["base_branch"], "main")
        self.assertTrue(gitops.has_commit(folder))
        self.assertEqual(git(folder, "ls-files").split(), [".gitignore", "app.py"])
        self.assertIn("__pycache__/", (folder / ".gitignore").read_text())

    def test_empty_folder_gets_commit(self):
        folder = self.make_folder()
        (folder / ".gitignore").write_text("*\n")  # 아무것도 staging 되지 않게
        add_project(self.db, "demo", folder, allow_init=True)
        self.assertTrue(gitops.has_commit(folder))
        self.assertEqual((folder / ".gitignore").read_text(), "*\n")  # 기존 .gitignore 는 그대로

    def test_non_repo_is_prepared_automatically(self):
        folder = self.make_folder(files={"a.txt": "a"})
        project = add_project(self.db, "demo", folder)  # 옵션 없이
        self.assertTrue(project["created_repo"])
        self.assertEqual(project["base_branch"], "main")
        self.assertEqual(git(folder, "log", "--format=%s").strip(), "AgentDock Mini: 첫 커밋")
        self.assertEqual(git(folder, "ls-files").split(), [".gitignore", "a.txt"])
        # 이미 저장소면 새로 만들지 않는다
        self.assertEqual(gitops.ensure_repo(folder), ("main", False))

    def test_existing_repo_without_commit_gets_first_commit(self):
        folder = self.make_folder(files={"a.txt": "a"})
        git(folder, "init", "-q", "-b", "main")
        self.assertEqual(gitops.ensure_repo(folder), ("main", True))
        self.assertTrue(gitops.has_commit(folder))

    def test_non_repo_with_no_init_is_refused(self):
        folder = self.make_folder(files={"a.txt": "a"})
        with self.assertRaisesRegex(gitops.GitError, "--no-init"):
            add_project(self.db, "demo", folder, allow_init=False)
        self.assertFalse((folder / ".git").exists())
        self.assertEqual(self.db.list_projects(), [])

    def test_subfolder_of_other_repo_is_refused(self):
        folder = self.make_folder(files={"sub/a.txt": "a"})
        gitops.prepare_project(folder)
        with self.assertRaisesRegex(gitops.GitError, "하위 폴더"):
            add_project(self.db, "sub", folder / "sub")

    def test_sensitive_files_block_automatic_first_commit(self):
        folder = self.make_folder(files={"app.py": "x\n", "server.key": "secret"})
        with self.assertRaisesRegex(gitops.GitError, r"server\.key"):
            add_project(self.db, "demo", folder)  # 자동 준비여도 비밀 파일이 있으면 거부
        self.assertFalse(gitops.has_commit(folder))
        self.assertEqual(self.db.list_projects(), [])

    def test_sensitive_files_block_first_commit(self):
        folder = self.make_folder(files={"app.py": "x\n", "server.pem": "secret"})
        with self.assertRaises(gitops.GitError) as ctx:
            add_project(self.db, "demo", folder, allow_init=True)
        self.assertIn("server.pem", str(ctx.exception))
        self.assertFalse(gitops.has_commit(folder))
        self.assertEqual(gitops.staged_files(folder), [])  # staging 을 되돌렸다

    def test_duplicate_name_refused(self):
        folder = self.make_folder()
        add_project(self.db, "demo", folder, allow_init=True)
        with self.assertRaises(ActionError):
            add_project(self.db, "demo", folder, allow_init=True)

    def test_fallback_identity_when_git_user_missing(self):
        empty = self.tmp / "empty-gitconfig"
        empty.write_text("")
        os.environ["GIT_CONFIG_GLOBAL"] = str(empty)
        os.environ["GIT_CONFIG_NOSYSTEM"] = "1"
        folder = self.make_folder(files={"a.txt": "a"})
        add_project(self.db, "demo", folder, allow_init=True)
        self.assertEqual(git(folder, "log", "-1", "--format=%an <%ae>").strip(),
                         "AgentDock-Mini <mini@localhost>")
        self.assertEqual(git(folder, "config", "--get-all", "user.name").strip() if
                         gitops.has_identity(folder) else "", "")  # 설정 자체는 바꾸지 않는다


class WorktreeTest(TempEnvTestCase):
    def setUp(self):
        super().setUp()
        self.folder = self.make_folder(files={"app.py": "print('hi')\n"})
        gitops.prepare_project(self.folder, allow_init=True)

    def test_worktree_outside_project(self):
        branch, wt = gitops.create_worktree(self.folder, "main", 5, "Fix Login Bug!")
        self.assertEqual(branch, "mini/t5-fix-login-bug")
        self.assertEqual(wt, self.tmp / "demo.worktrees" / "t5")
        self.assertTrue((wt / "app.py").exists())
        self.assertNotIn(self.folder, wt.parents)

    def test_commit_changes_and_diff(self):
        branch, wt = gitops.create_worktree(self.folder, "main", 1, "edit")
        (wt / "app.py").write_text("print('bye')\n")
        (wt / "new.txt").write_text("new\n")
        (wt / "id.key").write_text("secret")
        committed, warnings = gitops.commit_worktree(wt, "mini: edit")
        self.assertTrue(committed)
        self.assertIn("id.key", warnings[0])
        self.assertEqual(sorted(gitops.changed_files(self.folder, "main", branch)), ["app.py", "new.txt"])
        self.assertIn("+print('bye')", gitops.diff_text(self.folder, "main", branch))
        self.assertEqual((self.folder / "app.py").read_text(), "print('hi')\n")  # 원본은 그대로

    def test_merge_refused_when_original_is_dirty(self):
        branch, wt = gitops.create_worktree(self.folder, "main", 1, "edit")
        (wt / "b.txt").write_text("b\n")
        gitops.commit_worktree(wt, "mini: edit")
        (self.folder / "app.py").write_text("dirty\n")
        with self.assertRaises(gitops.GitError):
            gitops.merge_branch(self.folder, "main", branch, "merge")
        self.assertFalse((self.folder / "b.txt").exists())

    def test_remove_worktree_keeps_branch(self):
        branch, wt = gitops.create_worktree(self.folder, "main", 2, "x")
        gitops.remove_worktree(self.folder, wt)
        self.assertFalse(wt.exists())
        self.assertIn(branch, git(self.folder, "branch", "--list", branch))


class SlugTest(unittest.TestCase):
    def test_slug(self):
        self.assertEqual(gitops.slugify("Add README"), "add-readme")
        self.assertEqual(gitops.slugify("한글 제목"), "task")
        self.assertEqual(gitops.slugify("앱 v2 개선"), "v2")


if __name__ == "__main__":
    unittest.main()
