# 발표 시연 시나리오 (약 5분)

흐름: **`auto` 명령 한 번으로 6단계** — 저장소 자동 준비 → 관리 AI 작업 분할 → 하위 작업 병렬 실행 → 관리 AI 검토 → 순서대로 병합(충돌 자동 해결) → worktree·브랜치 정리.
이어서 관리 AI가 **해결할 수 없는 충돌**이 나면 사용자에게 알리고 원본을 지키는 장면을 보여 줍니다.

`claude`/`codex`가 없어도 `mock` 관리 AI와 `mock` 작업 AI로 전부 시연할 수 있습니다. 기본값은 실제 AI(설치된 claude, 없으면 codex)이므로 시연 명령에는 `--manager mock --agent mock`을 붙입니다.
아래 명령은 모두 `mini` 폴더에서 실행합니다. 출력의 PID·커밋 해시·시각은 매번 다르고,
동시에 실행되므로 `[t1]`·`[t2]`·`[t3]` 줄의 순서도 매번 조금씩 다릅니다.

## 0. 준비 (발표 전에)

```bash
cd mini
make && make test
export AGENTDOCK_MINI_HOME=/tmp/agentdock-demo-home
rm -rf /tmp/demo-shop /tmp/demo-shop.worktrees "$AGENTDOCK_MINI_HOME"
mkdir -p /tmp/demo-shop && printf "print('쇼핑몰')\n" > /tmp/demo-shop/app.py
```

**보여야 할 것**: `make`가 경고 없이 끝나고(이미 빌드돼 있으면 `make: Nothing to be done for 'all'.`), `make test` 마지막에 `Ran N tests in ...s` 다음 줄에 `OK`가 나온다.
`export`는 시연 데이터를 평소 데이터(`~/.agentdock-mini`)와 분리하려는 것입니다.
`/tmp/demo-shop`은 **Git 저장소가 아닌** 평범한 폴더라는 점을 짚어 둡니다(`ls -a /tmp/demo-shop` → `.git` 없음).

## 1~6. 전체 작업 한 번에 (2분)

```bash
python3 -m agentdock_mini auto /tmp/demo-shop "app.py 에 로그인 추가, app.py 에 결제 추가, README.md 작성" --parallel 3 --manager mock --agent mock
```

출력을 위에서부터 단계별로 짚습니다(종료 코드 0).

**① 저장소 자동 준비** — 옵션 없이도 저장소와 첫 커밋을 만들고 프로젝트로 등록합니다.
```
* Git 저장소가 없어 새로 만들고 첫 커밋을 저장했습니다 (/tmp/demo-shop)
* 프로젝트를 등록했습니다: demo-shop (/tmp/demo-shop, 기준 브랜치 main)
```

**② 관리 AI 분할** — 전체 작업을 하위 작업으로 나눕니다. t1과 t2가 **같은 app.py**를 고친다는 점을 짚습니다.
```
[관리 AI] 전체 작업을 하위 작업 3개로 나눴습니다 (run 1)
  t1 (mock) app.py 에 로그인 추가
  t2 (mock) app.py 에 결제 추가
  t3 (mock) README.md 작성
```

**③ 병렬 실행** — 작업마다 다른 브랜치·worktree에서 동시에 실행되고, C 실행기 `agentrun`이 출력과 종료를 감시합니다.
```
[t1] 상태: 실행 중
[t2] 상태: 실행 중
[t3] 상태: 실행 중
[t1]* worktree 준비: /tmp/demo-shop.worktrees/t1 (브랜치 mini/t1-app-py)
[t1]* 실행 시작 (pid 26318): /usr/bin/python3 -m agentdock_mini.mock_agent app.py 에 로그인 추가
[t2]* worktree 준비: /tmp/demo-shop.worktrees/t2 (브랜치 mini/t2-app-py)
[t3]* worktree 준비: /tmp/demo-shop.worktrees/t3 (브랜치 mini/t3-readme-md)
[t1]  [mock t1] 1/4 요청을 읽는 중...
...                                   ← 세 작업의 로그가 섞여 나온다 = 동시에 실행 중
[t2]  [mock t2] 수정: app.py
[t2]* 변경 사항을 커밋했습니다
[t2] 상태: 완료
...
[t1] 상태: 완료
```
(선택) 실행 중에 원본이 그대로인지 보여 주려면 `AGENTDOCK_MOCK_DELAY=10`을 앞에 붙여 실행하고,
다른 터미널에서 `cat /tmp/demo-shop/app.py` → `print('쇼핑몰')` 한 줄 그대로.

**④ 관리 AI 검토**
```
[관리 AI] t1 검토: 승인 — 변경 1줄을 확인했습니다(mock 승인)
[관리 AI] t2 검토: 승인 — 변경 1줄을 확인했습니다(mock 승인)
[관리 AI] t3 검토: 승인 — 변경 1줄을 확인했습니다(mock 승인)
```

**⑤ 순서대로 병합 + 충돌 자동 해결** — t1이 먼저 app.py에 들어갔기 때문에 t2 병합에서 실제로 충돌이 나고,
관리 AI가 **충돌 블록만** 골라 두 변경을 모두 살려 해결합니다.
```
[병합] t1 병합했습니다
[t1] 상태: 병합됨
[관리 AI] t2 충돌 부분만 골라 해결했습니다: app.py
[병합] t2 병합했습니다 (충돌을 관리 AI가 해결)
[t2] 상태: 병합됨
[병합] t3 병합했습니다
[t3] 상태: 병합됨
```

**⑥ 정리와 요약**
```
run 1 결과: 완료 (병합됨 3개)
  t1  병합됨  app.py 에 로그인 추가  — 병합됨 · worktree 와 브랜치를 정리했습니다.
  t2  병합됨  app.py 에 결제 추가  — 병합됨 (관리 AI가 충돌 해결: app.py) · worktree 와 브랜치를 정리했습니다.
  t3  병합됨  README.md 작성  — 병합됨 · worktree 와 브랜치를 정리했습니다.
```

결과 확인:
```bash
cat /tmp/demo-shop/app.py
git -C /tmp/demo-shop log -1 --format=%B HEAD~1
git -C /tmp/demo-shop branch
ls /tmp/demo-shop.worktrees
python3 -m agentdock_mini run-show 1
```

**보여야 할 것**
- `app.py`: 로그인과 결제가 **둘 다** 들어 있고 충돌 표시(`<<<<<<<`)가 없다.
  ```
  print('쇼핑몰')
  # t1: app.py 에 로그인 추가
  # t2: app.py 에 결제 추가
  ```
- `HEAD~1`(t2 병합 커밋) 메시지: `mini: t2 app.py 에 결제 추가 병합` 다음에 빈 줄, `관리 AI가 충돌 해결: app.py`.
- `branch`: `* main` 하나만 남음. `ls`: `ls: cannot access '/tmp/demo-shop.worktrees': No such file or directory` — worktree 폴더까지 정리됨.
- `run-show 1`: 순서 1~3, 세 작업 모두 `병합됨`, 검토 칸 `승인: ...`, t2의 병합·충돌 칸 `병합됨 (관리 AI가 충돌 해결: app.py) · worktree 와 브랜치를 정리했습니다.`

## 7. 해결할 수 없는 충돌 → 사용자 알림 (1분)

이번에는 등록된 프로젝트 이름(`demo-shop`)으로 실행합니다. 입력의 `해결불가`는 mock 관리 AI가 일부러 해결을 포기하게 하는 시연용 표시입니다.

```bash
python3 -m agentdock_mini auto demo-shop "app.py 에 회원가입 추가, app.py 에 쿠폰 추가 해결불가" --manager mock --agent mock
echo $?
```

**보여야 할 것** (실행 로그 줄은 생략)
```
[관리 AI] 전체 작업을 하위 작업 2개로 나눴습니다 (run 2)
  t4 (mock) app.py 에 회원가입 추가
  t5 (mock) app.py 에 쿠폰 추가 해결불가
...
[병합] t4 병합했습니다
[t4] 상태: 병합됨
[병합] t5 충돌을 해결하지 못했습니다: app.py → 병합을 취소하고 원래 상태로 되돌렸습니다
[t5] 상태: 충돌
! 사용자 확인 필요: t5 app.py 에 쿠폰 추가 해결불가
! 이유: 충돌 해결 실패: app.py
! 원본은 t5 병합 전 상태 그대로이고, 브랜치 mini/t5-app-py 는 남겨 두었습니다.
! 직접 해결하려면: git -C /tmp/demo-shop merge mini/t5-app-py  (충돌 파일을 고친 뒤 git add, git commit)

run 2 결과: 사용자 확인 필요 (병합됨 1개, 충돌 1개)
  t4  병합됨  app.py 에 회원가입 추가  — 병합됨 · worktree 와 브랜치를 정리했습니다.
  t5  충돌  app.py 에 쿠폰 추가 해결불가  — 충돌 해결 실패: app.py
```
`echo $?` → `2` (사용자 확인 필요).

확인:
```bash
cat /tmp/demo-shop/app.py                 # 마지막 줄이 "# t4: app.py 에 회원가입 추가" — t5는 들어가지 않음
git -C /tmp/demo-shop status --short      # 아무것도 안 나옴 = 병합 도중 상태가 남지 않음
git -C /tmp/demo-shop branch              # * main, mini/t5-app-py (충돌 작업 브랜치만 남김)
python3 -m agentdock_mini runs            # run 1 완료, run 2 사용자 확인 필요
```

설명 포인트: 원본 저장소는 어떤 경우에도 "병합 전 상태" 또는 "정상 병합 상태" 둘 중 하나로만 남습니다.
사용자는 알림에 나온 `git -C /tmp/demo-shop merge mini/t5-app-py`로 직접 충돌을 보고 해결할 수 있습니다
(시연에서는 보여 준 뒤 `git -C /tmp/demo-shop merge --abort`로 되돌립니다).

## 8. (시간이 남으면) 중단

```bash
AGENTDOCK_MOCK_DELAY=30 python3 -m agentdock_mini auto demo-shop "a.txt 작성, b.txt 작성" --manager mock --agent mock
```
`실행 시작` 줄이 두 개 나오면 Ctrl+C. **보여야 할 것**: `[t6] 상태: 취소`, `[t7] 상태: 취소`, `run 3 결과: 실패 (사용자가 중단함)`,
`run 3을 중단했습니다. 실행 중이던 작업은 취소했고 남은 작업은 병합하지 않았습니다.` (종료 코드 130). 원본 `HEAD`는 그대로입니다.

## 9. (선택) 수동 명령과 GUI

관리 AI 없이 하나씩 다룰 수도 있습니다: `task add` → `run` → `logs`/`diff` → `check`(겹침 경고) → `merge`. 명령은 README "사용법"에 있습니다.
`merge`에 성공하면 worktree와 브랜치를 모두 정리하고(`... worktree 와 브랜치를 정리했습니다.`), 충돌이면 되돌리고 알립니다.

```bash
python3 -m agentdock_mini gui
```

**보여야 할 것**: 위쪽에 프로젝트 목록·작업 표(상태별 색: 대기 회색, 실행 중 파랑, 완료 초록, 실패 빨강, 취소 주황, 병합됨 보라, 거부됨 갈색, 충돌 진홍)·오른쪽 탭(로그 / 변경 파일·diff / 겹침 경고 / 전체 작업),
아래쪽에 `전체 작업` 입력 칸과 관리 AI·작업 AI 선택, `관리 AI로 실행`·`중단` 버튼. 실행하면 `전체 작업` 탭에 위 CLI와 같은 진행 글이 올라오고,
해결할 수 없는 충돌이 나면 "사용자 확인 필요" 대화상자가 뜹니다.
tkinter가 없으면 창 대신 `오류: tkinter 를 불러올 수 없습니다(...). Ubuntu/WSL 에서는 sudo apt install python3-tk 로 설치하세요. CLI 는 그대로 쓸 수 있습니다.`가 나옵니다.

## 걸리는 시간 (실측)

WSL2에서 `auto` 한 번은 약 3초(mock 작업은 1~3초씩, 동시에 실행), 7단계도 약 3초입니다. `make test`는 20~30초.
설명을 곁들여도 5분 안에 끝납니다.

## 시연 뒤 정리

```bash
rm -rf /tmp/demo-shop /tmp/demo-shop.worktrees /tmp/agentdock-demo-home
```
