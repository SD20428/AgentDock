# AgentDock Mini

여러 AI 코딩 에이전트(또는 일반 명령)를 한 프로젝트에서 **동시에** 실행해도 서로의 파일을 덮어쓰지 않게 하는 작은 관리 도구입니다.
작업마다 Git 브랜치와 worktree를 따로 만들고, C로 만든 실행기(`agentrun`)가 실행을 맡고,
결과(로그·변경 파일·겹침 경고)를 확인한 뒤 사용자가 승인하면 원본에 병합합니다.

`desktop/`(Tauri + Rust + React) 버전의 핵심 아이디어만 남겨 **Python과 C로 다시 만든 학교 수행평가용 간소화 버전**입니다.
설계 설명은 [docs/DESIGN.md](docs/DESIGN.md), 발표 시연 순서는 [docs/DEMO.md](docs/DEMO.md)를 보세요.

## 실행 환경

| 항목 | 기준 |
| --- | --- |
| OS | Linux / WSL2. **Windows 네이티브는 지원하지 않습니다**(`fork`, 시그널 등 POSIX 기능을 씁니다) |
| Python | 3.10 이상, 표준 라이브러리만 사용 |
| C 컴파일러 | gcc (C11) + make |
| Git | 2.30 이상 |
| GUI (선택) | tkinter. Ubuntu/WSL에서 없으면 `sudo apt install python3-tk`, 화면은 WSLg(Windows 11) 필요 |
| AI CLI (선택) | `claude`, `codex`. 없어도 `mock` 에이전트로 모든 기능을 시연할 수 있습니다 |

## 빌드와 테스트

```bash
cd mini
make          # bin/agentrun, bin/overlap 빌드
make test     # C 단위 테스트 + agentrun/overlap 통합 테스트 + Python 테스트
make clean    # 빌드 결과 삭제
```

- gcc 옵션은 `-std=c11 -Wall -Wextra -O2`이며 경고 0개로 빌드됩니다.
- `valgrind`가 설치돼 있으면 `make test`가 메모리 누수 검사도 합니다(없으면 건너뜁니다).
- 테스트는 임시 폴더에 Git 저장소와 데이터 폴더를 만들어 쓰므로 실제 데이터에 영향을 주지 않습니다.
- `bin/agentrun`이 없으면 프로그램이 "먼저 make를 실행하세요"라고 알리고 작업 실행을 거부합니다.

## 사용법 (CLI)

모든 명령은 `mini` 폴더에서 `python3 -m agentdock_mini ...`로 실행합니다.

```bash
python3 -m agentdock_mini project add <이름> <경로> [--init]   # 프로젝트 등록
python3 -m agentdock_mini project list
python3 -m agentdock_mini task add <프로젝트> "<제목>" --agent mock|shell|claude|codex --input "<프롬프트 또는 명령>" [--timeout 600]
python3 -m agentdock_mini task list [<프로젝트>]
python3 -m agentdock_mini run [<프로젝트>] [--parallel 2]      # 대기 중인 작업 실행 (Ctrl+C: 취소)
python3 -m agentdock_mini logs <작업ID> [--follow]
python3 -m agentdock_mini diff <작업ID>
python3 -m agentdock_mini check <프로젝트>                     # 작업 간 변경 파일 겹침 검사
python3 -m agentdock_mini merge <작업ID>
python3 -m agentdock_mini cancel <작업ID>
python3 -m agentdock_mini gui                                  # tkinter 화면
```

작업 ID는 `t3`처럼 쓰거나 숫자 `3`만 써도 됩니다.

### 에이전트 종류

| agent | 실행 명령 |
| --- | --- |
| `mock` | 시연용 가짜 에이전트. 1~3초 동안 진행 로그를 내고, 프롬프트에 파일 경로(예: `app.py`)가 있으면 그 파일 끝에 한 줄을 덧붙입니다. 경로가 없으면 `mock_notes/<작업ID>.md`를 만듭니다. 프롬프트에 `실패`가 있으면 일부러 실패합니다 |
| `shell` | 입력한 명령을 `shlex.split`으로 나눠 쉘 없이 실행 (예: `pytest -q`) |
| `claude` | `claude -p "<프롬프트>" --permission-mode acceptEdits` (설치돼 있을 때만) |
| `codex` | `codex exec "<프롬프트>"` (설치돼 있을 때만) |

### 작업 상태

`대기(queued)` → `실행 중(running)` → `완료(done)` / `실패(failed)` / `취소(cancelled)` → `병합됨(merged)`

- 실패 이유(종료 코드, `시간 초과(N초)`, `앱 종료로 중단됨` 등)는 `task list`의 비고 칸에 나옵니다.
- 취소하면 하던 변경은 작업 브랜치에 커밋해 남기고 worktree는 지웁니다.

## 5분 시연 절차

```bash
cd mini && make
export AGENTDOCK_MINI_HOME=/tmp/agentdock-demo-home         # 시연용 데이터 폴더(선택)
rm -rf /tmp/demo-shop /tmp/demo-shop.worktrees "$AGENTDOCK_MINI_HOME"
mkdir -p /tmp/demo-shop && printf "print('쇼핑몰')\n" > /tmp/demo-shop/app.py

python3 -m agentdock_mini project add shop /tmp/demo-shop --init           # 1. 프로젝트 등록
python3 -m agentdock_mini task add shop "로그인 기능" --agent mock --input "app.py 에 로그인 추가"
python3 -m agentdock_mini task add shop "README 작성" --agent mock --input "README.md 작성"
python3 -m agentdock_mini task add shop "결제 기능" --agent mock --input "app.py 에 결제 추가"
python3 -m agentdock_mini run shop --parallel 3                              # 2. 작업 3개 동시 실행
python3 -m agentdock_mini logs t1                                            # 3. 로그 확인
python3 -m agentdock_mini check shop                                         # 4. 겹침 경고 (t1과 t3이 app.py)
python3 -m agentdock_mini merge t1                                           # 5. 병합 성공
python3 -m agentdock_mini merge t2                                           #    병합 성공
python3 -m agentdock_mini merge t3                                           #    충돌 → 자동으로 되돌림
```

각 단계에서 화면에 무엇이 보이는지는 [docs/DEMO.md](docs/DEMO.md)에 있습니다.

## 데이터와 파일 위치

| 무엇 | 어디 |
| --- | --- |
| DB (SQLite) | `~/.agentdock-mini/data.db` (`AGENTDOCK_MINI_HOME`으로 변경) |
| 실행 로그 원본 (JSON Lines) | `~/.agentdock-mini/logs/t<ID>.jsonl` |
| 작업 worktree | `<프로젝트 상위폴더>/<프로젝트폴더이름>.worktrees/t<ID>` (원본 폴더 밖) |
| 작업 브랜치 | `mini/t<ID>-<제목 slug>` (병합·취소 뒤에도 남김) |

## 안전 규칙

- git은 항상 인자 배열로 호출합니다(`shell=True` 없음). `reset --hard`, `clean`, `push --force`를 쓰지 않고 worktree도 force 없이 지웁니다.
- 원본 저장소에 커밋하지 않은 변경이 있거나 기준 브랜치가 아니면 병합을 거부합니다. 충돌이 나면 `git merge --abort`로 병합 전 상태로 되돌립니다.
- `.env`, `.env.*`, `*.pem`, `*.key` 파일은 커밋하지 않습니다(첫 커밋은 아예 만들지 않고 이유를 보여 줍니다).
- git 이름/이메일이 설정돼 있지 않으면 그 명령에만 `AgentDock-Mini <mini@localhost>`를 씁니다(설정은 바꾸지 않습니다).
- 시간 초과나 취소 시 `agentrun`이 프로세스 그룹 전체에 SIGTERM, 3초 뒤 SIGKILL을 보내 손자 프로세스까지 정리합니다.

## 폴더 구조

```
mini/
├── Makefile
├── c/                    # C: agentrun(실행기), overlap(겹침 검사), hashset, json_out, tests/
├── bin/                  # 빌드 결과 (git에 올리지 않음)
├── agentdock_mini/       # Python: CLI, GUI, DB, Git, 실행·스케줄링, 겹침 검사, mock 에이전트
├── tests/                # Python unittest
└── docs/                 # DESIGN.md, DEMO.md
```

## 범위 밖

관리 AI의 자동 작업 분배, MCP/훅, 모바일·원격 접속, push/pull/clone 같은 원격 Git 작업, Windows 네이티브 지원은 만들지 않았습니다.
