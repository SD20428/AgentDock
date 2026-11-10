import unittest

from helpers import TempEnvTestCase

from agentdock_mini.db import parse_task_id, task_label


class DatabaseTest(TempEnvTestCase):
    def test_db_file_is_in_agentdock_home(self):
        self.assertEqual(self.db.path, self.tmp / "home" / "data.db")
        self.assertTrue(self.db.path.exists())

    def test_project_and_task(self):
        pid = self.db.add_project("demo", "/tmp/demo", "main")
        self.assertEqual(self.db.get_project("demo")["id"], pid)
        self.assertEqual(self.db.get_project(str(pid))["name"], "demo")
        self.assertIsNone(self.db.get_project("없음"))

        tid = self.db.add_task(pid, "제목", "mock", "프롬프트")
        task = self.db.get_task(tid)
        self.assertEqual(task["status"], "queued")
        self.assertEqual(self.db.list_tasks(pid, status="queued")[0]["id"], tid)

        self.assertTrue(self.db.claim_task(tid))
        self.assertFalse(self.db.claim_task(tid))  # 두 번 가져갈 수 없다
        self.assertEqual(self.db.get_task(tid)["status"], "running")

    def test_unknown_agent_rejected(self):
        pid = self.db.add_project("demo", "/tmp/demo", "main")
        with self.assertRaises(ValueError):
            self.db.add_task(pid, "x", "gpt", "y")

    def test_logs_sequence(self):
        pid = self.db.add_project("demo", "/tmp/demo", "main")
        tid = self.db.add_task(pid, "t", "mock", "p")
        self.assertEqual(self.db.add_log(tid, "stdout", "하나"), 1)
        self.assertEqual(self.db.add_log(tid, "stderr", "둘"), 2)
        self.assertEqual([r["line"] for r in self.db.get_logs(tid)], ["하나", "둘"])
        self.assertEqual([r["line"] for r in self.db.get_logs(tid, after_seq=1)], ["둘"])

    def test_cancel_if_queued(self):
        pid = self.db.add_project("demo", "/tmp/demo", "main")
        tid = self.db.add_task(pid, "t", "mock", "p")
        self.assertTrue(self.db.cancel_if_queued(tid))
        self.assertEqual(self.db.get_task(tid)["status"], "cancelled")
        self.assertFalse(self.db.cancel_if_queued(tid))

    def test_task_id_format(self):
        self.assertEqual(task_label(3), "t3")
        self.assertEqual(parse_task_id("t12"), 12)
        self.assertEqual(parse_task_id("7"), 7)
        with self.assertRaises(ValueError):
            parse_task_id("abc")


if __name__ == "__main__":
    unittest.main()
