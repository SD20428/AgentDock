# AgentDock Mini

여러 AI 코딩 에이전트(또는 일반 명령)를 한 프로젝트에서 **동시에** 실행해도 서로의 파일을 덮어쓰지 않게 하는 작은 관리 도구입니다.
전체 작업을 입력하면 관리 AI가 하위 작업으로 나누고, 작업마다 Git 브랜치와 worktree를 따로 만들어 병렬로 실행하고(C 실행기 `agentrun`),
관리 AI가 검토한 뒤 순서대로 병합하며 충돌은 충돌 부분만 골라 해결합니다. 해결할 수 없으면 원본을 그대로 두고 사용자에게 알립니다.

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
| AI CLI | `claude` 또는 `codex`(로그인 필요). 기본으로 실제 AI를 씁니다. 없으면 `--manager mock --agent mock`으로 시연만 할 수 있습니다 |

## 노트북에 앱으로 설치하기

Windows 노트북은 WSL2(Ubuntu) 안에서 설치합니다. Windows 11의 WSLg가 있으면 Linux 앱 창이 Windows 창처럼 뜨고, 바로가기가 시작 메뉴에 나타납니다.

```bash
sudo apt install python3 python3-tk build-essential git   # 처음 한 번
npm config set prefix ~/.local                             # npm 전역 설치를 내 폴더로(EACCES 권한 오류 방지)
npm install -g @anthropic-ai/claude-code && claude         # AI CLI 설치·로그인(codex 를 써도 됨)
cd mini
sh setup.sh            # 확인 → C 실행기 빌드 → agentdock 명령과 'AgentDock Mini' 앱 바로가기 등록
```

`claude --version`이 이미 버전을 출력하면 npm 두 줄은 건너뜁니다. 이미 설치돼 있는데 npm으로 다시 설치하면 `EEXIST` 오류가 납니다(`--force`로 덮어쓰지 마세요).

- **앱으로 쓰기**: 시작 메뉴(또는 앱 목록)에서 **AgentDock Mini**를 누르거나 터미널에서 `agentdock`을 입력합니다.
  전체 작업을 적고 [관리 AI로 실행]을 누르면 프로젝트 폴더를 고르는 창이 뜹니다. 관리 AI·작업 AI는 설치된 claude(없으면 codex)가 기본입니다.
- **터미널로 쓰기**: 프로젝트 폴더에서 `agentdock auto . "할 일 1, 할 일 2"`. 결과는 `agentdock runs`, `agentdock run-show <runID>`.
- C 실행기가 없으면 앱이 처음 열릴 때 직접 빌드합니다. 아이콘으로 연 앱의 오류는 `~/.agentdock-mini/app.log`에 남습니다.
- 등록을 지우려면 `sh setup.sh --uninstall`을 실행합니다(작업 기록은 남깁니다).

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

### 전체 작업 자동 실행: `auto`

```bash
python3 -m agentdock_mini auto <프로젝트|경로> "<전체 작업>" [--manager mock|claude|codex] [--agent mock|claude|codex] \
                                                           [--parallel 2] [--max-tasks 5] [--timeout 600]
python3 -m agentdock_mini runs [<프로젝트>]        # 전체 작업 목록과 상태
python3 -m agentdock_mini run-show <runID>          # 하위 작업별 상태, 검토 결과, 병합·충돌 결과
```

`auto` 한 번이 다음 6단계를 모두 합니다.

1. **저장소 자동 준비**: 등록된 프로젝트 이름이 아니라 폴더 경로를 주면 그 폴더를 프로젝트로 등록합니다. Git 저장소가 아니면 `git init -b main`과 현재 상태의 첫 커밋을 자동으로 만듭니다.
2. **관리 AI 분할**: 관리 AI(`--manager`, 기본: 설치된 `claude`, 없으면 `codex`)가 전체 작업을 최대 `--max-tasks`개의 하위 작업으로 나눕니다.
3. **병렬 실행**: 하위 작업마다 브랜치(`mini/t<ID>-...`)와 worktree를 만들어 작업 AI(`--agent`)에게 하나씩 맡기고, `--parallel`개까지 동시에 실행합니다. 원본 폴더는 실행 중 바뀌지 않습니다.
4. **검토**: 모든 작업이 끝나면 관리 AI가 각 브랜치의 diff를 검토합니다. 거부된 작업은 `거부됨`이 되고 병합하지 않습니다.
5. **순서대로 병합·충돌 해결**: 분할 순서대로 기준 브랜치에 `--no-ff` 병합합니다. 충돌이 나면 관리 AI가 충돌 블록만 해결하고 병합 커밋에 `관리 AI가 충돌 해결: <파일>`을 남깁니다. 해결할 수 없으면 `git merge --abort`로 원본을 그 작업 병합 전 상태로 되돌리고, 작업을 `충돌`로 표시한 뒤 직접 해결하는 방법(`git merge <브랜치>`)과 함께 알립니다.
6. **정리**: 병합된 작업은 worktree와 브랜치를 모두 지웁니다. 거부·충돌·실패한 작업은 worktree만 지우고 브랜치는 남깁니다.

종료 코드: `0` 모두 병합됨, `2` 사용자 확인이 필요한 작업이 있음, `1` 오류(관리 AI 오류 포함), `130` Ctrl+C로 중단(실행 중인 작업은 취소하고 병합하지 않음).
원본 저장소에 커밋하지 않은 변경이 있거나 기준 브랜치가 아니면 관리 AI를 부르기 전에 거부합니다.

### 하나씩 다루기

```bash
python3 -m agentdock_mini project add <이름> <경로> [--no-init]   # 프로젝트 등록(Git 저장소가 아니면 자동 준비)
python3 -m agentdock_mini project list
python3 -m agentdock_mini task add <프로젝트> "<제목>" --agent mock|shell|claude|codex --input "<프롬프트 또는 명령>" [--timeout 600]
python3 -m agentdock_mini task list [<프로젝트>]
python3 -m agentdock_mini run [<프로젝트>] [--parallel 2]      # 대기 중인 작업 실행 (Ctrl+C: 취소)
python3 -m agentdock_mini logs <작업ID> [--follow]
python3 -m agentdock_mini diff <작업ID>
python3 -m agentdock_mini check <프로젝트>                     # 작업 간 변경 파일 겹침 검사
python3 -m agentdock_mini merge <작업ID>                       # 성공하면 worktree 와 브랜치를 정리
python3 -m agentdock_mini cancel <작업ID>
python3 -m agentdock_mini gui                                  # tkinter 화면
```

작업 ID는 `t3`처럼 쓰거나 숫자 `3`만 써도 됩니다.
`project add`는 Git 저장소가 아니면 저장소와 첫 커밋을 자동으로 만들고 `Git 저장소가 없어 새로 만들고 첫 커밋을 저장했습니다`를 출력합니다.
자동으로 만들지 않으려면 `--no-init`을 붙이세요(거부만 함). 예전 옵션 `--init`은 받기만 하고 무시합니다.
`run`은 `task add`로 직접 넣은 작업만 실행합니다. `auto`의 하위 작업은 `auto`가 병합까지 맡습니다.

### 에이전트 종류

| agent | 실행 명령 |
| --- | --- |
| `mock` | 시연용 가짜 에이전트. 1~3초 동안 진행 로그를 내고, 프롬프트에 파일 경로(예: `app.py`)가 있으면 그 파일 끝에 한 줄을 덧붙입니다. 경로가 없으면 `mock_notes/<작업ID>.md`를 만듭니다. 프롬프트에 `실패`가 있으면 일부러 실패합니다 |
| `shell` | 입력한 명령을 `shlex.split`으로 나눠 쉘 없이 실행 (예: `pytest -q`) |
| `claude` | `claude -p "<프롬프트>" --permission-mode acceptEdits` (설치돼 있을 때만) |
| `codex` | `codex exec "<프롬프트>"` (설치돼 있을 때만) |

### 작업 상태

`대기(queued)` → `실행 중(running)` → `완료(done)` / `실패(failed)` / `취소(cancelled)` → `병합됨(merged)` / `거부됨(rejected)` / `충돌(conflict)`

- `거부됨`: 관리 AI 검토에서 거부(브랜치는 남김). 사용자가 확인한 뒤 `merge <작업ID>`로 직접 병합할 수도 있습니다.
- `충돌`: 관리 AI가 충돌을 해결하지 못함. 원본은 그대로이고 브랜치가 남아 있으니 `git merge <브랜치>`로 직접 해결합니다.
- 전체 작업(run) 상태: `분할 중` → `실행 중` → `검토 중` → `병합 중` → `완료` / `사용자 확인 필요` / `실패`.

- 실패 이유(종료 코드, `시간 초과(N초)`, `앱 종료로 중단됨` 등)는 `task list`의 비고 칸에 나옵니다.
- 취소하면 하던 변경은 작업 브랜치에 커밋해 남기고 worktree는 지웁니다.

## 5분 시연 절차

```bash
cd mini && make
export AGENTDOCK_MINI_HOME=/tmp/agentdock-demo-home         # 시연용 데이터 폴더(선택)
rm -rf /tmp/demo-shop /tmp/demo-shop.worktrees "$AGENTDOCK_MINI_HOME"
mkdir -p /tmp/demo-shop && printf "print('쇼핑몰')\n" > /tmp/demo-shop/app.py

# 1~6단계 한 번에: 저장소 자동 준비 → 분할 → 병렬 실행 → 검토 → 순서대로 병합(app.py 충돌 자동 해결) → 정리
python3 -m agentdock_mini auto /tmp/demo-shop "app.py 에 로그인 추가, app.py 에 결제 추가, README.md 작성" --parallel 3 --manager mock --agent mock
python3 -m agentdock_mini run-show 1

# 해결할 수 없는 충돌 → 사용자 알림, 원본은 병합 전 상태 그대로 (종료 코드 2)
python3 -m agentdock_mini auto demo-shop "app.py 에 회원가입 추가, app.py 에 쿠폰 추가 해결불가" --manager mock --agent mock
python3 -m agentdock_mini runs
```

각 단계에서 화면에 무엇이 보이는지는 [docs/DEMO.md](docs/DEMO.md)에 있습니다.

## 데이터와 파일 위치

| 무엇 | 어디 |
| --- | --- |
| DB (SQLite) | `~/.agentdock-mini/data.db` (`AGENTDOCK_MINI_HOME`으로 변경) |
| 실행 로그 원본 (JSON Lines) | `~/.agentdock-mini/logs/t<ID>.jsonl` |
| 작업 worktree | `<프로젝트 상위폴더>/<프로젝트폴더이름>.worktrees/t<ID>` (원본 폴더 밖) |
| 작업 worktree | 병합·취소·거부·충돌 뒤 지움. 마지막 worktree 를 지우면 빈 `.worktrees` 폴더도 지움 |
| 작업 브랜치 | `mini/t<ID>-<제목 slug>`. 병합되면 `git branch -d`로 지우고, 거부·충돌·실패·취소면 남김 |

## 안전 규칙

- git은 항상 인자 배열로 호출합니다(`shell=True` 없음). `reset --hard`, `clean`, `push --force`를 쓰지 않고 worktree도 force 없이 지웁니다.
- 원본 저장소에 커밋하지 않은 변경이 있거나 기준 브랜치가 아니면 병합을 거부합니다. 충돌을 해결하지 못하면(관리 AI 해결 실패, 삭제·수정·이름 바꾸기·바이너리 충돌, 오류, Ctrl+C 포함) `git merge --abort`로 병합 전 상태로 되돌립니다. 원본은 언제나 "병합 전 상태" 또는 "정상 병합 상태" 둘 중 하나입니다.
- 브랜치는 `git branch -d`(병합된 브랜치만 지워지는 안전 삭제)로만 지웁니다.
- `.env`, `.env.*`, `*.pem`, `*.key` 파일은 커밋하지 않습니다(첫 커밋은 아예 만들지 않고 이유를 보여 줍니다).
- git 이름/이메일이 설정돼 있지 않으면 그 명령에만 `AgentDock-Mini <mini@localhost>`를 씁니다(설정은 바꾸지 않습니다).
- 시간 초과나 취소 시 `agentrun`이 프로세스 그룹 전체에 SIGTERM, 3초 뒤 SIGKILL을 보내 손자 프로세스까지 정리합니다.

## 폴더 구조

```
mini/
├── Makefile
├── c/                    # C: agentrun(실행기), overlap(겹침 검사), hashset, json_out, tests/
├── bin/                  # 빌드 결과 (git에 올리지 않음)
├── agentdock_mini/       # Python: CLI, GUI, DB, Git, 실행·스케줄링, 자동 흐름(pipeline), 관리 AI(manager), 겹침 검사, mock
├── tests/                # Python unittest
└── docs/                 # DESIGN.md, DEMO.md
```

## 범위 밖

MCP/훅, 모바일·원격 접속, push/pull/clone 같은 원격 Git 작업, Windows 네이티브 지원은 만들지 않았습니다.
