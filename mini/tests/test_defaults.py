"""실제 실행용 기본값: 기본 AI 고르기, codex 작업자 명령, AI 가 없을 때의 안내."""
import contextlib
import io
import os
import unittest
from unittest import mock

from helpers import TempEnvTestCase

from agentdock_mini import runner
from agentdock_mini.__main__ import main as cli_main


class DefaultAiTest(unittest.TestCase):
    def setUp(self):
        patcher = mock.patch.dict(os.environ)
        patcher.start()
        self.addCleanup(patcher.stop)
        os.environ.pop("AGENTDOCK_DEFAULT_AI", None)

    def which(self, installed):
        return mock.patch.object(runner.shutil, "which",
                                 side_effect=lambda n: f"/usr/bin/{n}" if n in installed else None)

    def test_prefers_claude_then_codex(self):
        with self.which({"claude", "codex"}):
            self.assertEqual(runner.default_ai(), "claude")
        with self.which({"codex"}):
            self.assertEqual(runner.default_ai(), "codex")
        with self.which(set()):
            self.assertIsNone(runner.default_ai())  # mock 으로 몰래 바꾸지 않는다

    def test_env_override(self):
        os.environ["AGENTDOCK_DEFAULT_AI"] = "codex"
        with self.which({"claude"}):
            self.assertEqual(runner.default_ai(), "codex")
        os.environ["AGENTDOCK_DEFAULT_AI"] = "이상한값"
        with self.which({"claude"}):
            self.assertEqual(runner.default_ai(), "claude")

    def test_codex_worker_can_write(self):
        with self.which({"codex"}):
            cmd = runner.build_command("codex", "app.py 고치기")
        self.assertEqual(cmd, ["codex", "exec", "--sandbox", "workspace-write", "app.py 고치기"])


class NoAiCliTest(TempEnvTestCase):
    def test_auto_without_ai_explains(self):
        os.environ.pop("AGENTDOCK_DEFAULT_AI", None)
        folder = self.make_folder("shop", {"app.py": "print(1)\n"})
        out = io.StringIO()
        with mock.patch.object(runner.shutil, "which", return_value=None), \
                contextlib.redirect_stdout(out), contextlib.redirect_stderr(out):
            code = cli_main(["auto", str(folder), "목표"])
        self.assertEqual(code, 1)
        self.assertIn("claude 나 codex CLI 가 설치돼 있지 않습니다", out.getvalue())
        self.assertFalse((folder / ".git").exists())  # AI 가 없으면 아무것도 바꾸지 않는다


class AppEntryTest(unittest.TestCase):
    def test_no_args_opens_gui(self):
        import sys
        import types
        import agentdock_mini.__main__ as cli
        called = []
        fake_gui = types.ModuleType("agentdock_mini.gui")  # tkinter 없이 화면 진입만 확인
        fake_gui.main = lambda db: called.append("gui")
        with mock.patch.dict(sys.modules, {"agentdock_mini.gui": fake_gui}), \
                mock.patch.object(cli, "Database"):
            self.assertEqual(cli.main([]), 0)
        self.assertEqual(called, ["gui"])

    def test_ensure_built_skips_when_built(self):
        with mock.patch.object(runner.subprocess, "run") as run:
            self.assertFalse(runner.ensure_built())  # make test 가 이미 빌드했다
        run.assert_not_called()


if __name__ == "__main__":
    unittest.main()
