# 발표 시연 시나리오 (약 5분)

흐름: **프로젝트 등록 → 작업 3개 동시 실행 → 로그 확인 → 겹침 경고 → 병합(성공과 충돌 되돌림)**

`claude`/`codex`가 없어도 `mock` 에이전트로 전부 시연할 수 있습니다.
아래 명령은 모두 `mini` 폴더에서 실행합니다. 출력 예시의 시간·PID·커밋 해시는 매번 다릅니다.

## 0. 준비 (발표 전에)

```bash
cd mini
make && make test
export AGENTDOCK_MINI_HOME=/tmp/agentdock-demo-home
rm -rf /tmp/demo-shop /tmp/demo-shop.worktrees "$AGENTDOCK_MINI_HOME"
mkdir -p /tmp/demo-shop && printf "print('쇼핑몰')\n" > /tmp/demo-shop/app.py
```

**보여야 할 것**: `make`가 경고 없이 끝나고, `make test` 마지막에 `OK`가 나온다.
`export`는 시연 데이터를 평소 데이터(`~/.agentdock-mini`)와 분리하려는 것입니다.

## 1. 프로젝트 등록 (30초)

```bash
python3 -m agentdock_mini project add shop /tmp/demo-shop
python3 -m agentdock_mini project add shop /tmp/demo-shop --init
```

**보여야 할 것**
- 첫 줄: `오류: Git 저장소가 아닙니다. 새 저장소를 만들려면 --init 을 붙이세요.` → 사용자 확인 없이 저장소를 만들지 않는다는 점을 설명.
- 둘째 줄: `프로젝트를 등록했습니다: shop (/tmp/demo-shop, 기준 브랜치 main)`
- (선택) `git -C /tmp/demo-shop log --oneline` → `AgentDock Mini: 첫 커밋`

## 2. 작업 3개 추가 (30초)

```bash
python3 -m agentdock_mini task add shop "로그인 기능" --agent mock --input "app.py 에 로그인 추가"
python3 -m agentdock_mini task add shop "README 작성" --agent mock --input "README.md 작성"
python3 -m agentdock_mini task add shop "결제 기능" --agent mock --input "app.py 에 결제 추가"
python3 -m agentdock_mini task list shop
```

**보여야 할 것**: `작업을 추가했습니다: t1 (mock) 로그인 기능` … 그리고 표에 t1~t3이 모두 `대기`.
t1과 t3이 **같은 파일(app.py)** 을 고친다는 점을 미리 짚어 둡니다.

## 3. 동시 실행 (1분)

```bash
python3 -m agentdock_mini run shop --parallel 3
```

**보여야 할 것**
- `[t1] 상태: 실행 중`, `[t2] 상태: 실행 중`, `[t3] 상태: 실행 중`이 거의 동시에 나온다.
- `[t1]* worktree 준비: /tmp/demo-shop.worktrees/t1 (브랜치 mini/t1-task)` — 작업마다 다른 폴더.
- `[t1]  [mock t1] 1/4 요청을 읽는 중...` 같은 로그가 세 작업에서 섞여 나온다 → 동시에 실행 중.
- 마지막 표: 세 작업 모두 `완료`.

이어서 원본은 그대로인지 확인합니다.

```bash
cat /tmp/demo-shop/app.py         # print('쇼핑몰') 한 줄 그대로
ls /tmp/demo-shop.worktrees       # t1 t2 t3
```

## 4. 로그와 변경 확인 (1분)

```bash
python3 -m agentdock_mini logs t1
python3 -m agentdock_mini diff t1
```

**보여야 할 것**
- `logs`: 시각과 함께 `* 실행 시작 (pid ...)`, mock 진행 로그, `* 변경 사항을 커밋했습니다`, `* 완료`.
  (`*`는 AgentDock 안내, `!`는 에이전트의 오류 출력)
- `diff`: `t1 변경 파일 1개: app.py`와 `+# t1: app.py 에 로그인 추가` 줄.

설명 포인트: 출력은 C 실행기 `agentrun`이 `pipe`+`poll`로 모아 JSON Lines로 넘긴 것이고,
원본 기록은 `$AGENTDOCK_MINI_HOME/logs/t1.jsonl`에 있습니다.

## 5. 겹침 경고 (30초)

```bash
python3 -m agentdock_mini check shop
```

**보여야 할 것**
```
검사한 작업: t1, t2, t3 / 변경 파일 2개 / 겹침 1개
경고: t1과 t3이 app.py를 함께 수정했습니다. 순서대로 병합하고 두 번째 병합에서 충돌을 확인하세요.
```
설명 포인트: C로 직접 만든 해시 셋(FNV-1a + 체이닝)으로 "파일 → 작업 목록"을 만들어 찾습니다.

## 6. 병합 (1분)

```bash
python3 -m agentdock_mini merge t1
python3 -m agentdock_mini merge t2
python3 -m agentdock_mini merge t3
```

**보여야 할 것**
- t1, t2: `t1을 main 브랜치에 병합했습니다. worktree 를 정리했습니다(브랜치는 남김).`
- t3: 
  ```
  병합 충돌이 났습니다. 병합을 취소하고 원래 상태로 되돌렸습니다.
  충돌 파일: app.py
  ```
- 확인:
  ```bash
  git -C /tmp/demo-shop status --short     # 아무것도 안 나옴 = 깨끗함
  git -C /tmp/demo-shop log --oneline       # t1, t2 병합 커밋만 있음
  python3 -m agentdock_mini task list shop  # t1·t2 병합됨, t3 완료(병합 대기)
  ```

설명 포인트: 경고대로 두 번째 app.py 병합에서 충돌이 났고, 원본은 병합 전 상태로 자동 복구됐습니다.

## 7. (시간이 남으면) 취소와 시간 초과

```bash
python3 -m agentdock_mini task add shop "오래 걸림" --agent shell --input "sleep 60"
python3 -m agentdock_mini task add shop "시간 초과" --agent shell --input "sleep 60" --timeout 2
python3 -m agentdock_mini run shop        # "[t5] 상태: 실패"(2초 뒤 시간 초과)가 나온 뒤 Ctrl+C → t4 취소
python3 -m agentdock_mini task list shop  # t4 취소(사용자가 취소함), t5 실패(시간 초과(2초))
```

다른 터미널에서 `python3 -m agentdock_mini cancel t4`로 취소해도 됩니다.

## 8. (선택) GUI

```bash
python3 -m agentdock_mini gui
```

**보여야 할 것**: 왼쪽 프로젝트 목록, 가운데 작업 표(상태별 색: 대기 회색, 실행 중 파랑, 완료 초록, 실패 빨강, 취소 주황, 병합됨 보라),
오른쪽 탭(로그 / 변경 파일·diff / 겹침 경고). 아래 버튼으로 작업 추가 → 실행을 누르면 로그가 실시간으로 올라오고, 실행 중에도 창을 움직이거나 다른 작업을 클릭할 수 있습니다.
tkinter가 없으면 `sudo apt install python3-tk` 후 실행합니다.

## 시연 뒤 정리

```bash
rm -rf /tmp/demo-shop /tmp/demo-shop.worktrees /tmp/agentdock-demo-home
```
