# AgentDock Mini 제작 프롬프트

> 작성일: 2026-11-10
> 이 문서를 구현 담당 AI에게 그대로 전달하세요. `desktop/`(Tauri + Rust + React)의 핵심 아이디어만 남겨 **Python과 C로 다시 만드는 학교 수행평가용 간소화 버전**입니다.
> `desktop/`와 `mobile/` 코드는 참고만 하고 수정하지 않습니다. 모든 결과물은 `mini/` 안에만 만듭니다.

## 0. 구현 담당 AI에게

여러 AI 코딩 에이전트(또는 일반 명령)를 하나의 프로젝트에서 **동시에** 실행해도 서로의 파일을 덮어쓰지 않게 하는 작은 관리 도구를 만들어라. 작업마다 Git 브랜치와 worktree를 자동으로 나누고, 실행은 C로 만든 실행기가 맡고, 결과(로그·변경 파일·충돌 가능성)를 확인한 뒤 사용자가 승인하면 병합한다.

- 계획만 쓰지 말고 실제 코드, 빌드 스크립트, 테스트, README까지 완성해라.
- 학생이 직접 설명하고 발표할 수 있는 수준으로 단순하고 읽기 쉽게 작성해라. 화려한 기능보다 **동작이 확실하고 구조가 설명 가능한 것**이 우선이다.
- 외부 라이브러리는 쓰지 않는다. Python은 표준 라이브러리만, C는 C11 표준 라이브러리와 POSIX만 쓴다.
- 주석과 사용자에게 보이는 메시지는 한국어로 쓴다. 함수와 변수 이름은 영어로 쓴다.

## 1. 실행 환경

| 항목 | 기준 |
| --- | --- |
| OS | Linux / WSL2 (주 대상). Windows 네이티브는 범위 밖이며 README에 명시 |
| Python | 3.10 이상 (개발 환경은 3.14). 표준 라이브러리만: `sqlite3`, `subprocess`, `argparse`, `json`, `tkinter`, `threading`, `unittest` |
| C | `gcc -std=c11 -Wall -Wextra -O2`, 경고 0개. POSIX(`fork`, `execvp`, `pipe`, `poll`, `waitpid`, `kill`) 사용 |
| 빌드 | `make` 한 번으로 C 프로그램 빌드, `make test`로 C·Python 테스트 전체 실행 |
| Git | 2.30 이상 (`git worktree` 사용) |
| AI CLI | `claude`, `codex`가 설치돼 있으면 사용하고, 없어도 **`mock` 에이전트로 모든 기능을 시연할 수 있어야 함** |

## 2. 역할 분담: Python과 C

| 언어 | 담당 | 이유(발표용) |
| --- | --- | --- |
| **C** | `agentrun`: 프로세스 실행·감시기 | 프로세스 생성, 파이프, 시간 제한, 시그널 같은 운영체제 기능을 직접 다룸 |
| **C** | `overlap`: 작업 간 변경 파일 겹침 검사기 | 해시 테이블을 직접 구현해 많은 파일 목록을 빠르게 비교 |
| **Python** | 프로젝트·작업 관리, Git/worktree 처리, 동시 실행 스케줄링, DB 저장, CLI·GUI | 문자열과 파일 처리, 데이터 저장, 화면 구성이 간단함 |

Python은 C 프로그램을 `subprocess`로 호출하고, C 프로그램은 결과를 **한 줄에 하나씩 JSON(JSON Lines)** 으로 표준 출력에 쓴다. 두 언어 사이의 약속은 3장의 형식만 따른다.

## 3. C 프로그램 명세

### 3-1. `agentrun` — 실행기 (`c/agentrun.c`)

```
agentrun [--timeout 초] [--cwd 경로] [--log 파일] -- 명령 [인자...]
```

- `fork` + `execvp`로 명령을 실행한다. 쉘을 거치지 않는다(`system()` 금지).
- 자식의 stdout/stderr를 `pipe`와 `poll`로 동시에 읽어 줄 단위로 처리한다.
- 출력은 JSON Lines로 쓴다. 각 줄에 이벤트 하나:
  ```json
  {"type":"start","pid":1234,"ts":1731200000.123}
  {"type":"out","stream":"stdout","ts":1731200000.456,"line":"hello"}
  {"type":"out","stream":"stderr","ts":1731200000.789,"line":"warn"}
  {"type":"exit","code":0,"signal":null,"timed_out":false,"duration":1.234}
  ```
  - 문자열의 `"`, `\`, 제어문자는 JSON 규칙대로 이스케이프한다. UTF-8 바이트는 그대로 통과시킨다.
  - 한 줄이 64KB를 넘으면 잘라서 내보내고 `"truncated":true`를 붙인다.
- `--log`가 있으면 같은 내용을 파일에도 쓴다.
- `--timeout`을 넘기면 `SIGTERM`, 3초 뒤에도 살아 있으면 `SIGKILL`을 보내고 `timed_out:true`로 끝낸다. 자식이 만든 손자 프로세스까지 끝나도록 `setpgid`로 프로세스 그룹을 만들고 그룹 전체에 시그널을 보낸다.
- `agentrun` 자신이 `SIGINT`/`SIGTERM`을 받으면 자식 그룹에 전달하고 `exit` 이벤트를 쓴 뒤 끝낸다(Python의 "취소" 버튼이 이 경로를 쓴다).
- 종료 코드: 자식 종료 코드를 그대로 돌려준다. 시간 초과는 124, 실행 실패(명령 없음)는 127로 돌려주고, 이때 `{"type":"error","message":"..."}`를 먼저 쓴다.

### 3-2. `overlap` — 겹침 검사기 (`c/overlap.c`, `c/hashset.c`, `c/hashset.h`)

```
overlap < 입력
```

- 입력 형식: 작업마다 `@task <작업ID>` 줄 다음에 변경된 파일 경로가 한 줄씩 온다.
- 직접 구현한 문자열 해시 셋(FNV-1a 해시 + 체이닝, 자동 확장)으로 "파일 경로 → 그 파일을 바꾼 작업 목록"을 만든다.
- 출력: 두 개 이상의 작업이 바꾼 파일마다 한 줄씩 쓴다.
  ```json
  {"path":"src/app.py","tasks":["t1","t3"]}
  ```
  마지막에 `{"type":"summary","files":120,"conflicts":2}`를 쓴다.
- 메모리를 모두 해제한다. `valgrind --leak-check=full`(설치돼 있을 때)에서 누수 0을 목표로 하고, 테스트 스크립트에서 설치 여부를 확인해 선택적으로 실행한다.

### 3-3. C 테스트 (`c/tests/`)

- `test_hashset.c`: 삽입·중복·확장(1만 개 이상)·조회를 검사한다.
- `agentrun` 통합 테스트(쉘 스크립트 또는 Python `unittest`):
  - `echo` 출력이 `out` 이벤트로 나온다.
  - stdout과 stderr가 구분된다.
  - `sleep 10`에 `--timeout 1`을 주면 124와 `timed_out:true`가 나온다.
  - 없는 명령이면 127과 `error` 이벤트가 나온다.
  - 따옴표·역슬래시·한글이 들어간 출력이 올바른 JSON으로 나온다.

## 4. Python 프로그램 명세 (`mini/agentdock_mini/`)

### 4-1. 데이터 (`db.py`, SQLite 파일 `~/.agentdock-mini/data.db`)

| 테이블 | 주요 열 |
| --- | --- |
| `projects` | `id`, `name`, `path`, `base_branch`, `created_at` |
| `tasks` | `id`, `project_id`, `title`, `agent`(`claude`/`codex`/`shell`/`mock`), `prompt_or_command`, `status`, `branch`, `worktree_path`, `exit_code`, `created_at`, `started_at`, `ended_at` |
| `logs` | `task_id`, `seq`, `ts`, `stream`, `line` |

- 상태: `대기(queued)` → `실행 중(running)` → `완료(done)` / `실패(failed)` / `취소(cancelled)` → `병합됨(merged)`.
- DB 경로는 환경변수 `AGENTDOCK_MINI_HOME`으로 바꿀 수 있게 한다(테스트에서 임시 폴더 사용).

### 4-2. Git과 worktree (`gitops.py`)

- **프로젝트 등록**: 폴더가 Git 저장소가 아니면 사용자에게 확인한 뒤 `git init -b main` + 첫 커밋을 만든다(GUI는 확인 창, CLI는 `--init` 옵션).
  - 첫 커밋: 파일이 없으면 `--allow-empty`, 있으면 `.gitignore`를 따라 `git add -A`.
  - `.gitignore`가 없으면 기본값(`__pycache__/`, `.venv/`, `node_modules/`, `.env`, `*.log`)으로 새로 만든다. 기존 `.gitignore`는 수정하지 않는다.
  - `.env`, `*.pem`, `*.key` 파일이 staging되면 커밋하지 않고 staging을 되돌린 뒤 이유를 보여 준다.
  - 사용자 git 이름이나 이메일이 없으면 그 명령에만 `-c user.name=AgentDock-Mini -c user.email=mini@localhost`를 붙인다.
- **작업 시작**: 브랜치 `mini/<작업ID>-<제목 slug>`, 경로 `<프로젝트 상위폴더>/<프로젝트이름>.worktrees/<작업ID>`에 `git worktree add -b`로 worktree를 만든다. 원본 폴더 안에는 만들지 않는다.
- **결과 확인**: 작업이 끝나면 worktree에서 변경 사항을 커밋한다(`mini: <제목>`). 그 뒤 `git diff --name-only <base>...<branch>`로 변경 파일 목록을, `git diff`로 내용을 보여 준다.
- **병합**: 사용자가 승인하면 원본 저장소에서 `git merge --no-ff`를 실행한다. 원본에 커밋하지 않은 변경이 있으면 거부한다. 충돌이 나면 `git merge --abort`로 되돌리고 충돌 파일 목록을 보여 준다.
- **정리**: 병합되거나 취소된 작업의 worktree는 `git worktree remove`(force 없이)로 지운다. 브랜치는 남긴다.
- 모든 git 호출은 `subprocess.run([...])` 인자 배열로 한다(`shell=True` 금지). `reset --hard`, `clean`, `push --force`는 쓰지 않는다.

### 4-3. 실행과 스케줄링 (`runner.py`, `scheduler.py`)

- 작업 종류별 명령:
  | agent | 실행 명령 |
  | --- | --- |
  | `claude` | `claude -p "<프롬프트>" --permission-mode acceptEdits` (설치돼 있을 때만) |
  | `codex` | `codex exec "<프롬프트>"` (설치돼 있을 때만) |
  | `shell` | 사용자가 입력한 명령을 `shlex.split`으로 나눠 실행 |
  | `mock` | `python -m agentdock_mini.mock_agent "<프롬프트>"`: 1~3초 동안 진행 로그를 출력하고 프롬프트에 따라 파일을 만들거나 고친다. 시연용이다 |
- `agentrun`을 `subprocess.Popen`으로 실행하고, 출력 JSON Lines를 스레드에서 읽어 `logs`에 저장하고 화면에 전달한다.
- 동시 실행 한도(기본 2)를 두고 대기열 순서대로 실행한다. 프로그램을 다시 켰을 때 `running`으로 남아 있는 작업은 `failed`("앱 종료로 중단됨")로 정리한다.
- 취소하면 `agentrun`에 `SIGTERM`을 보낸다.
- `bin/agentrun`이 빌드되지 않았으면 "먼저 make를 실행하세요"라고 알리고 실행을 거부한다(C 실행기를 반드시 거치게 한다).

### 4-4. 충돌 가능성 검사 (`overlap.py`)

- 완료됐지만 아직 병합하지 않은 작업들의 변경 파일 목록을 모아 `bin/overlap`에 넘긴다.
- 같은 파일을 바꾼 작업 쌍을 경고로 보여 준다. 예: "t1과 t3이 src/app.py를 함께 수정했습니다. 순서대로 병합하고 두 번째 병합에서 충돌을 확인하세요."

### 4-5. 사용자 화면

**CLI (`python -m agentdock_mini ...`)** — 필수. 모든 기능은 CLI로도 할 수 있어야 한다.
```
project add <이름> <경로> [--init]
project list
task add <프로젝트> "<제목>" --agent mock|shell|claude|codex --input "<프롬프트 또는 명령>"
task list [<프로젝트>]
run [<프로젝트>] [--parallel 2]
logs <작업ID> [--follow]
diff <작업ID>
check <프로젝트>          # 겹침 검사
merge <작업ID>
cancel <작업ID>
```

**GUI (`python -m agentdock_mini gui`, tkinter)** — 창 하나로 구성한다.
- 왼쪽: 프로젝트 목록과 추가 버튼.
- 가운데: 작업 표(`ttk.Treeview`). 열은 ID, 제목, 에이전트, 상태, 브랜치. 상태마다 색을 다르게 한다.
- 오른쪽 탭: 로그(실시간), 변경 파일과 diff, 겹침 경고.
- 아래 버튼: 작업 추가, 실행, 취소, 병합.
- 실행 중인 작업이 있어도 화면이 멈추면 안 된다. 백그라운드 스레드의 결과는 `queue.Queue`와 `root.after()`로 화면에 전달한다.

### 4-6. 관리 AI (`manager.py`, `mock_manager.py`)

전체 작업을 하위 작업으로 나누고, 끝난 작업을 검토하고, 병합 충돌을 **충돌 블록 단위로** 해결한다.
관리 AI는 파일을 고치지 않고 JSON으로 답만 한다.

```python
class ManagerError(Exception): ...          # 관리 AI 호출 실패(설치 안 됨, 시간 초과, 응답 형식 오류)
MANAGER_KINDS = ("mock", "claude", "codex")

def plan_tasks(goal, project_path, manager="mock", worker_agent="mock", max_tasks=5) -> list[dict]
    # [{"title": str, "input": str, "agent": str}, ...]  1개 이상, max_tasks 이하. 실패 시 ManagerError
def review_task(task, diff, manager="mock") -> dict
    # {"approve": bool, "reason": str}. 실패 시 ManagerError
def resolve_conflict(path, text, context, manager="mock") -> str | None
    # 충돌 블록만 해결한 전체 파일 내용. 해결할 수 없으면 None(예외 없음)
    # context = {"base_branch", "branch", "task_title", "task_input"}
```

- **호출**: `claude -p "<프롬프트>" --output-format text`(쓰기 권한 옵션 없음) 또는 `codex exec --sandbox read-only "<프롬프트>"`를 쉘 없이 실행한다. cwd는 프로젝트 폴더, 시간 제한은 180초. 실행 파일이 없으면 `ManagerError("claude 가 설치돼 있지 않습니다")`.
- **응답**: 프롬프트(모듈 상단 한국어 상수)에서 JSON으로 답하도록 요구하고, 응답 안의 첫 JSON 객체나 배열을 찾는다(앞뒤 설명문, ``` 코드 블록 허용). 형식이 틀리면 한 번 더 요청하고, 또 틀리면 `ManagerError`.
- **분할 규칙**: 프롬프트에 목표, `git ls-files` 상위 200개, "서로 다른 파일을 고치도록", "혼자 완료·검증 가능하게", 최대 개수를 넣는다. 결과에서 빈 제목·빈 입력·중복 제목을 지우고 `max_tasks`로 자르며, 허용되지 않은 agent는 `worker_agent`로 바꾼다(`shell`은 사용자가 작업자로 `shell`을 골랐을 때만 허용). 남은 작업이 없으면 `ManagerError`.
- **검토 규칙**: diff가 비면 `변경 없음`으로 거부, 상태가 `done`이 아니면 거부(AI에 묻지 않음). 그 밖에는 작업 지시와 diff(최대 2만 자, 넘으면 "생략됨")를 주고 "지시와 무관한 변경, 비밀 정보, 대량 삭제는 거부" 기준으로 묻는다.
- **충돌 해결 규칙**
  - `split_conflicts(text)`가 파일을 일반 구간과 충돌 블록(ours, theirs, diff3의 base)으로 나눈다. 표시가 짝이 맞지 않으면 `None`.
  - 충돌 블록마다 따로 AI에게 블록 내용, 앞뒤 일반 구간 각 10줄, 파일 경로, context를 보내 `{"resolved": "..."}` 또는 `{"unresolvable": "이유"}`를 받는다.
  - `apply_resolutions(segments, resolutions)`가 일반 구간은 **원문 그대로**, 블록 자리에는 답을 넣어 합친다. 블록 밖 내용은 원문과 바이트 단위로 같다.
  - 블록 하나라도 해결 불가이거나, 형식이 틀리거나, 결과에 충돌 표시가 남으면 파일 전체를 `None`으로 돌려준다(부분 해결 금지).
  - 바이너리 파일이나 10만 자를 넘는 파일은 AI에 보내지 않고 `None`.
- **mock 관리 AI**(오프라인 시연·테스트): 분할은 목표를 줄바꿈, `,`, ` 그리고 `로 나눈다. 검토는 diff가 있으면 승인하고, 지시에 `거부`가 있으면 거부한다. 충돌은 "ours 다음에 theirs"로 합치고(같으면 하나), `해결불가`가 있으면 unresolvable. 실제 AI와 같은 프롬프트 → JSON 응답 → 파싱 경로를 거친다.

## 5. 폴더 구조

```
mini/
├── product.md              # 이 문서
├── README.md               # 설치·빌드·실행·시연 방법
├── Makefile                # make / make test / make clean
├── c/
│   ├── agentrun.c
│   ├── overlap.c
│   ├── hashset.c
│   ├── hashset.h
│   ├── json_out.c / json_out.h   # JSON 문자열 이스케이프 공용
│   └── tests/
├── bin/                    # 빌드 결과물 (gitignore)
├── agentdock_mini/
│   ├── __main__.py         # CLI 진입점
│   ├── db.py
│   ├── gitops.py
│   ├── runner.py
│   ├── scheduler.py
│   ├── overlap.py
│   ├── mock_agent.py
│   ├── manager.py          # 관리 AI (분할·검토·충돌 블록 해결)
│   ├── mock_manager.py     # 오프라인 시연용 가짜 관리 AI
│   └── gui.py
├── tests/                  # Python unittest
└── docs/
    ├── DESIGN.md           # 구조도, 데이터 흐름, 언어 분담 이유
    └── DEMO.md             # 발표 시연 시나리오
```

## 6. 개발 순서

1. `Makefile`과 C의 `json_out`, `hashset`, 단위 테스트
2. `agentrun`과 통합 테스트
3. `overlap`
4. Python `db.py`, `gitops.py`(임시 저장소로 테스트)
5. `runner.py`, `scheduler.py`, `mock_agent.py`, CLI
6. `overlap.py`, `merge`
7. tkinter GUI
8. README, `docs/DESIGN.md`, `docs/DEMO.md`

단계마다 테스트를 통과시킨 뒤 다음 단계로 넘어간다.

## 7. 테스트와 완료 조건

- `cd mini && make && make test`가 깨끗한 WSL 환경에서 통과한다. gcc 경고는 0개다.
- Python 테스트(`python -m unittest discover -s tests`)는 임시 폴더에 Git 저장소를 만들어 다음을 검사한다.
  - Git이 아닌 폴더를 `--init`으로 등록하면 첫 커밋이 생긴다.
  - `mock` 작업 2개를 동시에 실행하면 서로 다른 worktree에서 실행되고, 원본 폴더의 파일은 바뀌지 않는다.
  - 두 작업이 같은 파일을 고치면 `check`가 겹침을 보고한다.
  - 첫 번째 `merge`는 성공한다. 두 번째 `merge`가 충돌하면 원본 저장소는 merge 전 상태로 돌아가 있다.
  - `cancel`하면 상태가 `cancelled`가 되고, 프로세스가 남지 않는다.
  - 시간 초과된 작업은 `failed`가 되고 이유가 기록된다.
- `claude`/`codex`가 설치돼 있지 않아도 모든 테스트가 통과한다.
- README의 시연 절차를 그대로 따라 하면 5분 안에 다음 흐름을 보여 줄 수 있다: 프로젝트 등록 → 작업 3개 동시 실행 → 로그 확인 → 겹침 경고 → 병합.

## 8. 수행평가 제출을 위한 문서

`docs/DESIGN.md`에 다음을 쓴다. 학생이 발표 자료로 다시 정리할 수 있도록 짧고 정확하게 쓴다.
- 문제 정의: AI 여러 개가 같은 폴더를 동시에 고치면 생기는 문제
- 해결 방법: 작업별 브랜치와 worktree 격리 → 실행 → 겹침 검사 → 승인 후 병합
- 구조도(텍스트 다이어그램): GUI/CLI → scheduler → `agentrun`(C) → 에이전트, 그리고 gitops ↔ Git
- Python과 C를 나눈 이유(2장 표의 근거)
- C에서 쓴 핵심 개념: `fork`/`execvp`, `pipe`, `poll`, 시그널과 프로세스 그룹, 해시 테이블(FNV-1a, 체이닝, 재해싱)
- 한계와 앞으로 할 일: Windows 미지원, 관리 AI(작업 자동 분배) 없음, 원격·모바일 없음
- 원본 `desktop/` 버전과 비교한 표: 무엇을 남기고 무엇을 뺐는지

`docs/DEMO.md`에는 발표 시연 명령을 순서대로 쓰고, 각 단계에서 화면에 무엇이 보여야 하는지 적는다.

## 9. 범위 밖 (만들지 않음)

- MCP 도구로 작업을 위임하는 대화형 오케스트레이션, 훅(관리 AI는 4-6의 한 번 묻고 답받는 방식만 쓴다)
- 모바일·원격 접속, 기기 등록, 인증
- Tauri/React/Rust 코드 재사용이나 빌드
- push/pull/clone 같은 원격 Git 작업
- Windows 네이티브 지원
