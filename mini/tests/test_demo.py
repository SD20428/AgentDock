"""docs/DEMO.md · README 시연 절차 회귀 테스트.

문서의 "보여야 할 것"에 적힌 문구가 실제 CLI 출력에 나오는지 확인한다.
 - test_auto_demo   : DEMO 1~7단계 — auto 한 번으로 6단계, 이어서 해결불가 충돌 알림
                      (실제 manager.py 의 mock 관리 AI 사용. manager.py 가 없으면 건너뜀)
 - test_manual_demo : DEMO 9단계 / README 수동 명령 — task add → run → logs·diff → check → merge
실제 bin/agentrun 과 bin/overlap 을 사용한다(make 가 먼저 필요).
"""
import contextlib
import importlib
import io
import unittest

from helpers import TempEnvTestCase, git, require_build

from agentdock_mini.__main__ import main as cli_main


def setUpModule():
    require_build()


def has_manager():
    try:
        importlib.import_module("agentdock_mini.manager")
        return True
    except ModuleNotFoundError:
        return False


class DemoScenarioTest(TempEnvTestCase):
    def cli(self, *args, expect=0):
        out = io.StringIO()
        with contextlib.redirect_stdout(out), contextlib.redirect_stderr(out):
            code = cli_main(list(args))
        text = out.getvalue()
        self.assertEqual(code, expect, f"{' '.join(args)} 종료 코드 {code}\n{text}")
        return text

    @unittest.skipUnless(has_manager(), "agentdock_mini/manager.py 가 아직 없습니다")
    def test_auto_demo(self):
        shop = self.make_folder("demo-shop", {"app.py": "print('쇼핑몰')\n"})
        wt_root = shop.parent / "demo-shop.worktrees"
        self.assertFalse((shop / ".git").exists())

        out = self.cli("auto", str(shop), "app.py 에 로그인 추가, app.py 에 결제 추가, README.md 작성",
                       "--parallel", "3")
        # ① 저장소 자동 준비
        self.assertIn(f"* Git 저장소가 없어 새로 만들고 첫 커밋을 저장했습니다 ({shop})\n"
                      f"* 프로젝트를 등록했습니다: demo-shop ({shop}, 기준 브랜치 main)\n", out)
        # ② 분할
        self.assertIn("[관리 AI] 전체 작업을 하위 작업 3개로 나눴습니다 (run 1)\n"
                      "  t1 (mock) app.py 에 로그인 추가\n"
                      "  t2 (mock) app.py 에 결제 추가\n"
                      "  t3 (mock) README.md 작성\n", out)
        # ③ 병렬 실행: 세 작업이 모두 시작한 뒤에 첫 완료가 나온다
        for label, branch in (("t1", "mini/t1-app-py"), ("t2", "mini/t2-app-py"), ("t3", "mini/t3-readme-md")):
            self.assertIn(f"[{label}]* worktree 준비: {wt_root / label} (브랜치 {branch})", out)
            self.assertIn(f"[{label}]  [mock {label}] 1/4 요청을 읽는 중...", out)
        last_start = max(out.index(f"[t{i}] 상태: 실행 중") for i in (1, 2, 3))
        first_done = min(out.index(f"[t{i}] 상태: 완료") for i in (1, 2, 3))
        self.assertLess(last_start, first_done)
        # ④ 검토
        for i in (1, 2, 3):
            self.assertIn(f"[관리 AI] t{i} 검토: 승인 — 변경 1줄을 확인했습니다(mock 승인)", out)
        # ⑤ 순서대로 병합 + 충돌 자동 해결
        self.assertIn("[병합] t1 병합했습니다\n[t1] 상태: 병합됨\n"
                      "[관리 AI] t2 충돌 부분만 골라 해결했습니다: app.py\n"
                      "[병합] t2 병합했습니다 (충돌을 관리 AI가 해결)\n[t2] 상태: 병합됨\n"
                      "[병합] t3 병합했습니다\n[t3] 상태: 병합됨\n", out)
        # ⑥ 정리와 요약
        self.assertTrue(out.endswith(
            "run 1 결과: 완료 (병합됨 3개)\n"
            "  t1  병합됨  app.py 에 로그인 추가  — 병합됨 · worktree 와 브랜치를 정리했습니다.\n"
            "  t2  병합됨  app.py 에 결제 추가  — 병합됨 (관리 AI가 충돌 해결: app.py) · worktree 와 브랜치를 정리했습니다.\n"
            "  t3  병합됨  README.md 작성  — 병합됨 · worktree 와 브랜치를 정리했습니다.\n"), out[-600:])
        # 결과 확인
        self.assertEqual((shop / "app.py").read_text(encoding="utf-8"),
                         "print('쇼핑몰')\n# t1: app.py 에 로그인 추가\n# t2: app.py 에 결제 추가\n")
        self.assertEqual(git(shop, "log", "-1", "--format=%B", "HEAD~1").strip(),
                         "mini: t2 app.py 에 결제 추가 병합\n\n관리 AI가 충돌 해결: app.py")
        self.assertEqual(git(shop, "branch").strip(), "* main")
        self.assertFalse(wt_root.exists())
        out = self.cli("run-show", "1")
        self.assertRegex(out, r"(?m)^2\s+t2\s+병합됨\s.*승인: .*병합됨 \(관리 AI가 충돌 해결: app.py\)")

        # 7. 해결할 수 없는 충돌 → 사용자 알림 (종료 코드 2)
        out = self.cli("auto", "demo-shop", "app.py 에 회원가입 추가, app.py 에 쿠폰 추가 해결불가", expect=2)
        self.assertIn("[관리 AI] 전체 작업을 하위 작업 2개로 나눴습니다 (run 2)\n"
                      "  t4 (mock) app.py 에 회원가입 추가\n"
                      "  t5 (mock) app.py 에 쿠폰 추가 해결불가\n", out)
        self.assertIn("[병합] t5 충돌을 해결하지 못했습니다: app.py → 병합을 취소하고 원래 상태로 되돌렸습니다\n"
                      "[t5] 상태: 충돌\n"
                      "! 사용자 확인 필요: t5 app.py 에 쿠폰 추가 해결불가\n"
                      "! 이유: 충돌 해결 실패: app.py\n"
                      "! 원본은 t5 병합 전 상태 그대로이고, 브랜치 mini/t5-app-py 는 남겨 두었습니다.\n"
                      f"! 직접 해결하려면: git -C {shop} merge mini/t5-app-py  (충돌 파일을 고친 뒤 git add, git commit)\n",
                      out)
        self.assertIn("run 2 결과: 사용자 확인 필요 (병합됨 1개, 충돌 1개)\n", out)
        self.assertTrue((shop / "app.py").read_text(encoding="utf-8").endswith("# t4: app.py 에 회원가입 추가\n"))
        self.assertEqual(git(shop, "status", "--short"), "")
        self.assertEqual(git(shop, "branch", "--format=%(refname:short)").split(), ["main", "mini/t5-app-py"])
        out = self.cli("runs")
        self.assertRegex(out, r"(?m)^1\s+demo-shop\s+완료\s")
        self.assertRegex(out, r"(?m)^2\s+demo-shop\s+사용자 확인 필요\s")

    def test_manual_demo(self):
        shop = self.make_folder("demo-shop", {"app.py": "print('쇼핑몰')\n"})

        # 등록: 옵션 없이 자동 준비, --no-init 이면 거부
        out = self.cli("project", "add", "shop", str(shop), "--no-init", expect=1)
        self.assertIn("오류: Git 저장소가 아닙니다. 자동으로 만들려면 --no-init 을 빼고 다시 실행하세요.", out)
        self.assertFalse((shop / ".git").exists())
        out = self.cli("project", "add", "shop", str(shop))
        self.assertEqual(out, "Git 저장소가 없어 새로 만들고 첫 커밋을 저장했습니다\n"
                              f"프로젝트를 등록했습니다: shop ({shop}, 기준 브랜치 main)\n")
        self.assertIn("AgentDock Mini: 첫 커밋", git(shop, "log", "--oneline"))

        out = self.cli("task", "add", "shop", "로그인 기능", "--agent", "mock", "--input", "app.py 에 로그인 추가")
        self.assertIn("작업을 추가했습니다: t1 (mock) 로그인 기능", out)
        self.cli("task", "add", "shop", "README 작성", "--agent", "mock", "--input", "README.md 작성")
        self.cli("task", "add", "shop", "결제 기능", "--agent", "mock", "--input", "app.py 에 결제 추가")

        out = self.cli("run", "shop", "--parallel", "3")
        for label in ("t1", "t2", "t3"):
            self.assertRegex(out, rf"(?m)^{label}\s+완료\s")
        self.assertEqual((shop / "app.py").read_text(encoding="utf-8"), "print('쇼핑몰')\n")

        out = self.cli("logs", "t1")
        self.assertRegex(out, r"\* 실행 시작 \(pid \d+\)")
        self.assertIn("* 변경 사항을 커밋했습니다", out)
        out = self.cli("diff", "t1")
        self.assertIn("t1 변경 파일 1개:\n  app.py\n", out)
        self.assertIn("+# t1: app.py 에 로그인 추가", out)

        out = self.cli("check", "shop")
        self.assertEqual(out,
                         "검사한 작업: t1, t2, t3 / 변경 파일 2개 / 겹침 1개\n"
                         "경고: t1과 t3이 app.py를 함께 수정했습니다. "
                         "순서대로 병합하고 두 번째 병합에서 충돌을 확인하세요.\n")

        for label, josa in (("t1", "을"), ("t2", "를")):
            out = self.cli("merge", label)
            self.assertEqual(out, f"{label}{josa} main 브랜치에 병합했습니다. worktree 와 브랜치를 정리했습니다.\n")
        head_before = git(shop, "rev-parse", "HEAD")
        out = self.cli("merge", "t3", expect=1)
        self.assertEqual(out, "병합 충돌이 났습니다. 병합을 취소하고 원래 상태로 되돌렸습니다.\n"
                              "충돌 파일: app.py\n")
        self.assertEqual(git(shop, "status", "--short"), "")
        self.assertEqual(git(shop, "rev-parse", "HEAD"), head_before)
        self.assertEqual(git(shop, "branch", "--format=%(refname:short)").split(), ["main", "mini/t3-task"])
        out = self.cli("task", "list", "shop")
        self.assertRegex(out, r"(?m)^t1\s+병합됨\s")
        self.assertRegex(out, r"(?m)^t3\s+완료\s")
