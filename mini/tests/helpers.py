"""테스트 공용 도구: 임시 데이터 폴더와 임시 Git 저장소를 만든다."""
import os
import subprocess
import sys
import tempfile
import time
import unittest
from pathlib import Path

MINI = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(MINI))

from agentdock_mini.db import Database  # noqa: E402
from agentdock_mini.runner import bin_path  # noqa: E402


def require_build():
    if not bin_path("agentrun").exists() or not bin_path("overlap").exists():
        raise RuntimeError("bin/agentrun, bin/overlap 이 없습니다. mini 폴더에서 make 를 먼저 실행하세요.")


def git(cwd, *args):
    return subprocess.run(["git", *args], cwd=cwd, capture_output=True, text=True, check=True).stdout


def wait_until(cond, timeout=15.0, interval=0.05):
    end = time.monotonic() + timeout
    while time.monotonic() < end:
        if cond():
            return True
        time.sleep(interval)
    return False


class TempEnvTestCase(unittest.TestCase):
    """테스트마다 새 데이터 폴더(AGENTDOCK_MINI_HOME)와 작업 폴더를 쓴다."""

    def setUp(self):
        self._tmp = tempfile.TemporaryDirectory(prefix="agentdock-mini-test-")
        self.tmp = Path(self._tmp.name).resolve()
        self._old_env = os.environ.copy()
        os.environ["AGENTDOCK_MINI_HOME"] = str(self.tmp / "home")
        os.environ["AGENTDOCK_MOCK_DELAY"] = "0.6"
        os.environ["AGENTDOCK_DEFAULT_AI"] = "mock"  # 테스트는 실제 AI 를 부르지 않는다
        self.db = Database()

    def tearDown(self):
        self.db.close()
        os.environ.clear()
        os.environ.update(self._old_env)
        self._tmp.cleanup()

    def make_folder(self, name="demo", files=None):
        path = self.tmp / name
        path.mkdir()
        for rel, text in (files or {}).items():
            (path / rel).parent.mkdir(parents=True, exist_ok=True)
            (path / rel).write_text(text, encoding="utf-8")
        return path
