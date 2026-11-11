# AgentDock Mini 핵심 사용자 정의 함수 보고서

## 1. 핵심 알고리즘

이 프로그램의 핵심 알고리즘은 **여러 AI가 같은 작업물을 동시에 수정하며 발생하는 충돌을 막는 것**이다.

1. 사용자가 작업을 입력하면, 프로젝트 폴더가 Git 저장소인지 확인한다. 아니면 자동으로 저장소를 만들고 현재 상태를 첫 커밋으로 저장한다.
2. 관리 AI가 전체 작업을 여러 하위 작업으로 나눈다. 하위 작업마다 별도 브랜치와 작업 폴더(Git worktree)를 만들어 AI에게 하나씩 배정한다.
   각 AI가 서로 다른 폴더에서 작업하므로 같은 파일을 동시에 덮어쓰는 문제가 원천적으로 생기지 않는다.
3. 각 AI는 자기 터미널에서 병렬로 작업한다. 프로그램은 각 터미널의 상태를 감시해 작업이 끝났는지 확인한다.
4. 모든 작업이 끝나면 관리 AI가 각 브랜치의 변경 내용을 검토하고, 메인 브랜치에 순서대로 병합한다.
5. 병합 중 충돌이 나면 관리 AI가 충돌 부분만 골라 해결한다. 해결할 수 없으면 사용자에게 알린다.
6. 병합이 끝나면 사용이 끝난 작업 폴더와 브랜치를 정리한다.

### 단계별 사용자 정의 함수

| 단계 | 핵심 함수 | 파일 |
| --- | --- | --- |
| ① 저장소 준비 | `ensure_repo`, `make_initial_commit` | `agentdock_mini/gitops.py` |
| ② 작업 분할 | `plan_tasks` (공통: `extract_json`, 관리 AI 호출 `_ask_json`) | `agentdock_mini/manager.py`, `mock_manager.py` |
| ② 브랜치·worktree 배정 | `create_worktree`, `worktree_location`, `slugify` | `agentdock_mini/gitops.py` |
| ③ 병렬 실행 | `Scheduler.run_queued`, `Database.claim_task` | `agentdock_mini/scheduler.py`, `db.py` |
| ③ 터미널 감시 | `run_agentrun`, C 실행기 `agentrun`(`main`, `child_main`, `signal_group`) | `agentdock_mini/runner.py`, `c/agentrun.c` |
| ③ 완료 판정·기록 | `Scheduler._run_task`, `commit_worktree` | `agentdock_mini/scheduler.py`, `gitops.py` |
| ④ 변경 검토 | `changed_files`, `diff_text`, `find_overlaps`, `review_task` | `gitops.py`, `overlap.py`(+ C `overlap`), `manager.py` |
| ④ 순차 병합 | `run_goal`, `merge_run` | `agentdock_mini/pipeline.py` |
| ⑤ 충돌 해결·알림 | `merge_with_resolver`, `resolve_conflict`, `split_conflicts`, `apply_resolutions` | `gitops.py`, `manager.py` |
| ⑥ 정리 | `cleanup_task`, `remove_worktree`, `delete_branch` | `gitops.py` |

> **현재 구현 상태 (2026-11-12 기준)**
> 표의 함수는 모두 구현돼 있다. `manager.py`(관리 AI)는 실제 코드와 대조해 고쳤고,
> mock 관리 AI + mock 작업자로 ①~⑥이 끝까지 실행되는 것을 확인했다
> (3개로 분할 → 병렬 실행 → 3개 승인 → `app.py` 충돌을 관리 AI가 해결해 병합 → worktree·브랜치 정리).
> 설명과 실제 동작이 다른 부분은 8장에 적었다.

### 전체 흐름도

```
사용자 ──"전체 작업"──▶ run_goal (pipeline.py)
                         │
   ① ensure_repo ────────┤  Git 저장소 아니면 init + 첫 커밋
   ② plan_tasks ─────────┤  관리 AI: 하위 작업 N개
                         ▼
          Scheduler.run_queued  ──(스레드 N개, 동시 실행 한도 내)──┐
            │ _run_task                                          │
            │   create_worktree ──▶ 브랜치 mini/t<ID>-<제목>       │
            │                       폴더 <프로젝트>.worktrees/t<ID> │
            │   run_agentrun ──▶ C agentrun ──fork/execvp──▶ AI 프로세스
            │                     (pipe+poll 감시, 시간 초과 시 그룹 종료)
            │   commit_worktree ──▶ 작업 브랜치에 커밋               │
            └───────────────────────────────────────────────────┘
                         ▼  (merge_order 순서대로)
   ④ diff_text → review_task ── 거부 → cleanup_task(merged=False)
                         │ 승인
   ⑤ merge_with_resolver ── 충돌 → resolve_conflict(충돌 블록만)
                         │        └ 해결 불가 → merge --abort, 사용자 알림
   ⑥ cleanup_task(merged=True)  worktree + 브랜치 삭제
```

---

## 2. ① 저장소 준비

### `ensure_repo(path, allow_init=True) -> (기준 브랜치, 새로 만들었는지)`
`gitops.py` (예전 이름인 `prepare_project(path)`는 기준 브랜치만 돌려주는 간단한 형태로 남아 있다)

- **역할**: 프로젝트 폴더를 Git 저장소로 준비하고, 작업 브랜치를 만들 때 기준이 될 브랜치 이름(`main`)을 돌려준다.
- **동작 순서**
  1. 폴더가 있는지 확인한다.
  2. `repo_root()`(`git rev-parse --show-toplevel`)로 저장소 최상위 폴더를 찾는다. 다른 저장소의 **하위 폴더**이면 거부한다.
  3. 저장소가 아니면 `git init -b main`으로 **자동 생성**한다.
  4. `has_commit()`이 거짓이면(커밋 없음) `make_initial_commit()`을 호출한다.
  5. `(current_branch(), created)`를 돌려준다. `created`가 참이면 화면에 "새로 만들고 첫 커밋을 저장했습니다"라고 알린다.
- **왜 첫 커밋이 필요한가**: `git worktree add`는 **커밋을 기준으로** 새 폴더를 만든다. 첫 커밋은 모든 AI가 공유하는 공통 출발점이고, 나중에 병합할 때 비교하는 공통 조상이 된다.
- **선택권**: CLI의 `--no-init`(`allow_init=False`)을 주면 자동으로 만들지 않고 거부한다.

### `make_initial_commit(path)`
`gitops.py`

- **역할**: 현재 폴더 상태를 첫 커밋으로 저장한다.
- **동작 순서**
  1. `.gitignore`가 없으면 기본값(`__pycache__/`, `.env` 등)을 만든다. 이미 있으면 건드리지 않는다.
  2. `git add -A`로 모든 파일을 스테이징하고 `staged_files()`로 목록을 얻는다.
  3. `is_sensitive()`로 `.env`, `.env.*`, `*.pem`, `*.key`처럼 비밀 정보일 수 있는 파일을 찾는다. 있으면 `_unstage()`로 되돌리고 **커밋을 거부**한다. 비밀 정보가 기록에 영구히 남는 것을 막기 위해서다.
  4. `AgentDock Mini: 첫 커밋`으로 커밋한다. 빈 폴더이면 `--allow-empty`를 쓴다.
     `git(identity=True)`는 사용자 Git 이름과 이메일이 설정돼 있지 않아도 커밋할 수 있게 임시 작성자를 넣는다.

---

## 3. ② 작업 분할과 브랜치·worktree 배정

### 관리 AI 호출 공통부: `_ask_json(manager, prompt, cwd, validate)`, `extract_json(text)`
`manager.py`, `mock_manager.py`

관리 AI의 세 함수(`plan_tasks`, `review_task`, `resolve_conflict`)는 모두 같은 경로로 관리 AI에 묻는다.

```
프롬프트(모듈 상단 한국어 상수 PLAN_PROMPT / REVIEW_PROMPT / RESOLVE_PROMPT)
  + 입력 데이터(JSON, "=== 입력 데이터 (JSON) ===" 사이)
        │
        ▼ _ask(manager, prompt)
  mock   → mock_manager.respond(prompt)              오프라인, 항상 같은 답
  claude → claude -p <프롬프트> --output-format text   쓰기 권한 옵션 없음, cwd = 프로젝트
  codex  → codex exec --sandbox read-only <프롬프트>
        │
        ▼ extract_json: 답 안의 첫 JSON 객체/배열(앞뒤 설명문, ``` 코드 블록 허용)
        ▼ validate: 형식 검사 ─ 틀림 → "[다시 요청]"을 붙여 한 번 더 → 또 틀림 → ManagerError
```

- **관리 AI는 파일을 고치지 않는다.** JSON으로 답만 하고, 파일을 쓰는 일은 프로그램이 한다.
- 쉘을 거치지 않고 인자 배열로 실행한다. 시간 제한은 180초이고, 넘으면 CLI가 만든 하위 프로세스까지 프로세스 그룹째 끝낸다.
  실행 파일이 없으면 `ManagerError("claude 가 설치돼 있지 않습니다 ...")`를 낸다.
- **mock도 같은 경로를 거친다**: `mock_manager.respond()`는 프롬프트에서 입력 데이터 JSON을 읽고, 설명문과 ```json 코드 블록으로 답한다. 그래서 JSON 추출·형식 검사·재요청 코드가 시연과 테스트에서도 실제로 실행된다.

### `plan_tasks(goal, project_path, manager="mock", worker_agent="mock", max_tasks=5) -> list[dict]`
`manager.py`

- **역할**: 관리 AI가 사용자의 전체 작업(`goal`)을 하위 작업 목록 `[{"title", "input", "agent"}, ...]`으로 나눈다.
- **동작**
  1. 관리 AI 종류, 작업자 종류, 목표가 비었는지, `max_tasks ≥ 1`인지 확인한다.
  2. 프로젝트 파일 목록을 구한다. `git ls-files`의 앞 200개와 전체 개수를 쓰고, Git 저장소가 아니면 폴더를 훑는다.
  3. 프롬프트(`PLAN_PROMPT`)에 전체 목표, 파일 목록, 규칙을 넣어 묻는다. 규칙은 "하위 작업들이 서로 **다른 파일**을 고치도록 나눌 것", "각 하위 작업은 다른 작업의 결과 없이 혼자 완료·검증할 수 있을 것", 최대 개수다.
  4. 답 `{"tasks": [...]}`(배열만 와도 받음)를 검증한다.
- **결과 검증**: 빈 제목이나 빈 입력, 중복 제목은 제거하고, `max_tasks` 초과분은 자른다. 허용되지 않은 에이전트는 `worker_agent`로 바꾼다. 관리 AI가 `shell`을 고르면 그 지시가 쉘 명령으로 실행되므로, 사용자가 작업자로 `shell`을 고른 경우가 아니면 `shell`도 `worker_agent`로 바꾼다. 남은 작업이 없으면 `ManagerError`를 낸다.
- **mock 관리 AI**: 목표를 줄바꿈, `,`, ` 그리고 `로 나눈다. 예: `"app.py 에 로그인 추가, app.py 에 결제 추가, README.md 작성"` → 3개.
- **충돌 방지와의 관계**: 처음부터 서로 다른 파일을 맡도록 나누면 병합 충돌 자체가 줄어든다. 이것이 1차 예방이다.

### `create_worktree(project_path, base_branch, task_id, title) -> (branch, wt)`
`gitops.py`

- **역할**: 하위 작업 하나에 **전용 브랜치와 전용 작업 폴더**를 동시에 만든다.
- **동작**
  1. 브랜치 이름: `mini/t<작업ID>-<slugify(제목)>`. `slugify()`는 제목을 영문 소문자, 숫자, 하이픈만 남기고 30자로 자른다.
  2. 폴더 위치: `worktree_location()` → `<상위폴더>/<프로젝트>.worktrees/t<ID>`. **원본 폴더 밖에** 만들어 원본이 섞이지 않게 한다.
  3. 폴더가 이미 있으면 덮어쓰지 않고 거부한다.
  4. `git worktree add -b <브랜치> <폴더> <기준 브랜치>`를 실행한다.
- **충돌 방지의 핵심**: 각 AI는 **물리적으로 다른 폴더**에서 실행되므로 실행 중에는 같은 파일을 동시에 덮어쓸 수 없다.
  모든 worktree가 하나의 `.git` 저장소를 공유하므로 나중에 브랜치끼리 병합할 수 있다.
- 동시에 여러 스레드가 `git worktree add`를 부르면 Git 내부 잠금이 충돌할 수 있다. 그래서 `Scheduler._git_lock`으로 한 번에 하나씩만 실행한다.

---

## 4. ③ 병렬 실행과 터미널 감시

### `Scheduler.run_queued(project_id=None, run_id=None)`
`scheduler.py`

- **역할**: 대기 중인 하위 작업을 동시 실행 한도(`parallel`) 안에서 **병렬**로 실행하고, 모두 끝날 때까지 기다린다. `run_id`를 주면 그 전체 작업(run)의 하위 작업만 실행한다(`run_goal`이 이렇게 부른다).
- **동작**
  1. `require_binary("agentrun")`: C 실행기가 빌드돼 있지 않으면 시작하지 않는다.
  2. `recover_stale()`: 프로그램이 비정상 종료해 `running`으로 남은 작업을 실패로 정리한다.
  3. 반복: 끝난 스레드를 목록에서 빼고, 빈자리만큼 `queued` 작업을 꺼내 스레드(`_worker`)로 시작한다.
     실행 중인 작업도 대기 작업도 없으면 끝낸다. 조건 변수(`_cond.wait`)로 작업 종료 알림이나 0.5초 간격으로 깨어난다.
- **`Database.claim_task(task_id)`** (`db.py`): `UPDATE tasks SET status='running' WHERE id=? AND status='queued'`를 실행하고, 실제로 바뀐 행이 있을 때만 참을 돌려준다.
  검사와 변경이 SQL 한 문장에서 **원자적으로** 일어나므로 같은 작업이 두 번 실행되지 않는다.

### `Scheduler._run_task(task_id)`
`scheduler.py`

- **역할**: 하위 작업 하나의 전 과정을 처리한다(worktree 생성 → 실행 → 완료 판정 → 커밋).
- **동작**
  1. `build_command()`로 에이전트 종류별 명령을 만든다. 예: `claude -p "<지시>" --permission-mode acceptEdits`
  2. `create_worktree()`로 전용 폴더를 만들고 DB에 브랜치와 경로를 기록한다.
  3. `run_agentrun(cmd, wt, ...)`로 **그 worktree를 작업 폴더로** 삼아 AI를 실행한다. 출력 한 줄마다 `_log()`로 DB와 화면에 기록한다.
  4. 종료 결과로 상태를 판정한다.

     | `agentrun` 결과 | 상태 | 기록되는 이유 |
     | --- | --- | --- |
     | 종료 코드 0 | `done` | — |
     | 시간 초과 | `failed` | `시간 초과(N초)` |
     | 종료 코드 ≠ 0 | `failed` | `종료 코드 N` |
     | 신호로 종료 | `failed` | `신호 N(으)로 종료` |
     | 취소 요청 | `cancelled` | `사용자가 취소함` |

  5. `commit_worktree()`로 변경을 **그 작업의 브랜치에** 커밋한다. 원본 브랜치는 아직 건드리지 않는다.

### `run_agentrun(cmd, cwd, timeout, log_path, env, on_event, on_start)`
`runner.py`

- **역할**: C 실행기 `agentrun`을 실행하고, 그 표준 출력으로 오는 JSON 이벤트를 한 줄씩 읽어 `on_event`로 넘긴다. 프로그램은 이 이벤트로 각 AI 터미널의 상태를 감시한다.
- 이벤트 종류: `start`(PID), `out`(stdout/stderr 한 줄), `error`(실행 실패), `exit`(종료 코드, 신호, 시간 초과 여부, 실행 시간)
- `agentrun`이 `exit` 이벤트 없이 죽으면 그것도 실패로 처리한다.

### C 실행기 `agentrun` (`c/agentrun.c`)
터미널 감시를 운영체제 수준에서 직접 처리한다.

| 함수 | 역할 |
| --- | --- |
| `child_main` | 자식 프로세스에서 `setpgid(0,0)`으로 **새 프로세스 그룹**을 만들고, `chdir(worktree)` 후 `execvp`로 AI 명령을 실행한다(쉘을 거치지 않음) |
| `main` | `fork`로 자식을 만들고 `pipe` 두 개로 stdout과 stderr를 받는다. `poll`로 두 파이프를 **동시에** 감시하며 줄 단위로 JSON 이벤트를 출력한다 |
| `feed`, `emit_line`, `utf8_safe_cut` | 읽은 바이트를 줄로 나누고, 너무 긴 줄은 UTF-8 글자가 깨지지 않는 위치에서 자른다 |
| `signal_group`, `group_alive` | 시간 초과나 취소가 들어오면 `kill(-pgid, SIGTERM)`으로 **AI가 만든 손자 프로세스까지** 한 번에 종료한다. 3초 뒤에도 살아 있으면 `SIGKILL`을 보낸다 |

---

## 5. ④ 변경 검토와 순차 병합

### `changed_files(...)`, `diff_text(...)`
`gitops.py`

- `git diff --name-only 기준...작업브랜치`와 `git diff 기준...작업브랜치`로 하위 작업이 **기준 시점 이후에 바꾼 것만** 구한다. 점 세 개(`...`)는 공통 조상과 비교한다는 뜻이다.

### `find_overlaps(changes) -> (겹침 목록, 요약)`
`overlap.py` + C `overlap`(`c/overlap.c`, `c/hashset.c`)

- **역할**: 병합 전에 **두 개 이상의 작업이 같은 파일을 고쳤는지** 검사해, 충돌 가능성을 미리 경고한다(CLI `check`).
- **알고리즘**: 해시 테이블에 `파일 경로 → 그 파일을 고친 작업 목록`을 쌓고, 작업이 2개 이상인 파일만 보고한다.
  - `hs_hash`: FNV-1a 64비트 해시
  - `hs_insert`: 체이닝으로 충돌을 처리하고, 원소 수가 버킷 수의 3/4를 넘으면 `grow()`로 버킷을 2배로 늘려 **재해싱**한다.
  - 파일이 n개일 때 평균 O(n)이다.

### `review_task(task, diff, manager="mock") -> {"approve", "reason"}`
`manager.py`

- **역할**: 관리 AI가 각 브랜치의 변경 내용(`diff_text` 결과)을 검토해 병합할지 정한다.
- **규칙으로 바로 판정**(AI에 묻지 않음): diff가 비면 `approve=False, reason="변경 없음"`. 작업 상태가 `done`이 아니면 거부한다.
- 나머지는 프롬프트(`REVIEW_PROMPT`)에 작업 제목·지시와 diff를 넣어 묻는다. diff가 2만 자를 넘으면 앞 2만 자에 "생략됨"을 붙인다.
  거부 기준은 "지시와 무관한 변경, 비밀 정보, 대량 삭제"다. 답은 `{"approve": true|false, "reason": "..."}`이고, `approve`가 참/거짓이 아니면 다시 요청한다.
- **mock 관리 AI**: diff가 있으면 승인하고, 작업 지시에 `거부`가 있으면 거부한다(시연용).

### `run_goal(db, project_key, goal, manager, worker_agent, parallel, max_tasks, timeout, on_event, stop) -> run_id` → `merge_run(db, run_id, manager)`
`pipeline.py`

- **역할**: 1장의 6단계를 한 번에 실행하는 전체 흐름 함수다(CLI `auto`).
- **순서**: 프로젝트 확인(등록되지 않은 경로면 등록하고 `ensure_repo`로 자동 준비) → 원본이 기준 브랜치이고 깨끗한지 확인 → `plan_tasks` → 하위 작업 저장(`merge_order` = 분할 순서) → `Scheduler.run_queued`(이 run의 작업만 병렬 실행) → `merge_run`.
- **`merge_run`** (검토와 병합을 두 단계로 나눈다)
  1. **검토 단계**: 모든 하위 작업을 먼저 검토한다. `done`이 아닌 작업은 건너뛰고 worktree만 정리한다. `review_task`에서 거부되면 상태를 `rejected`로 바꾸고 `cleanup_task(merged=False)`를 호출한다.
     병합을 시작하기 전에 검토를 모두 끝내므로, 검토 중 관리 AI 오류가 나도 원본은 아직 그대로다.
  2. **병합 단계**: 승인된 작업을 `merge_order` **순서대로** `merge_with_resolver`에 넘긴다. resolver는 `resolve_conflict(path, text, context, manager)`를 감싼 함수다.
     - 성공하면 상태를 `merged`로 바꾸고 `cleanup_task(merged=True)`를 호출한다.
     - 실패하면 상태를 `conflict`로 바꾸고 `cleanup_task(merged=False)`를 호출한 뒤 **사용자 알림**(`needs_user`: 작업 ID, 충돌 파일, `git merge <브랜치>` 안내)을 낸다.
  3. 모든 작업이 `merged`이면 run은 `done`, 하나라도 아니면 `needs_user`다.
- `ManagerError`가 나면 run을 `failed`로 기록한다. Ctrl+C(또는 GUI 중단)가 들어오면 실행 중인 작업을 취소하고 병합 단계에 들어가지 않는다.
- **순서대로 병합하는 이유**: 한 번에 하나씩 병합해야 각 병합이 "이전 병합까지 반영된 main"을 기준으로 이루어진다. 충돌이 났을 때도 어느 작업 때문인지 정확히 알 수 있다.

---

## 6. ⑤ 충돌 해결과 ⑥ 정리

### `merge_with_resolver(project_path, base_branch, branch, message, resolver) -> dict`
`gitops.py`

- **역할**: 작업 브랜치를 메인 브랜치에 병합하고, 충돌이 나면 `resolver`(관리 AI)로 파일별 해결을 시도한다.
- **동작 순서**
  1. **사전 검사**: 원본이 기준 브랜치에 있는지 확인한다. 커밋하지 않은 사용자 변경이 있으면(`is_clean`) 거부한다.
  2. `git merge --no-ff --no-commit <branch>`를 실행한다. 충돌이 없으면 바로 병합 커밋을 만든다.
  3. 충돌이 나면 `unmerged_stages()`(`git ls-files -u`)로 충돌 파일과 stage 번호를 구한다. stage 1은 공통 조상, 2는 ours, 3은 theirs다.
  4. `_read_text_conflict()`로 **내용 충돌인 파일만** 고른다. 삭제와 수정 충돌, 이름 바꾸기 충돌, 바이너리 파일, 충돌 표시가 없는 파일은 해결 불가로 분류한다.
  5. 파일마다 `resolver(path, text)`를 호출한다. 돌려받은 결과에 충돌 표시가 남아 있으면(`has_conflict_markers`) 해결 실패로 본다.
  6. **모든 파일이 해결되면** 결과를 쓰고 `git add` 후 커밋한다. 메시지 끝에 `관리 AI가 충돌 해결: 파일 목록`을 남긴다.
  7. **하나라도 해결하지 못하면** `git merge --abort`로 원본을 **병합 전 상태로 완전히 되돌리고** `unresolved_files`를 돌려준다. 이 목록이 사용자 알림에 쓰인다.
- **보장**: Ctrl+C를 포함한 어떤 예외가 나도 `except BaseException`에서 병합을 취소한다. 그래서 원본은 언제나 "병합 전 상태" 아니면 "정상 병합 커밋 상태" 둘 중 하나다. 반쯤 병합된 상태로 남지 않는다.
- 예전 함수 `merge_branch()`는 충돌이 나면 해결을 시도하지 않고 바로 되돌린다. 단독 병합 명령(`merge`)이 이 함수를 쓴다.

### `resolve_conflict(path, text, context, manager="mock") -> str | None`
`manager.py` (보조: `split_conflicts`, `apply_resolutions`)

- **역할**: `merge_with_resolver`의 `resolver` 자리에 들어가는 함수다. **충돌 부분만 골라** 해결한 전체 파일 내용을 돌려주고, 해결할 수 없으면 `None`을 돌려준다. 어떤 실패에도 예외를 던지지 않는다.
- **알고리즘**

  ```
  [일반 0] [충돌 A] [일반 1] [충돌 B] [일반 2]     ← split_conflicts(text)
               │                 │
         AI 호출 ①          AI 호출 ②            ← 블록 + 앞뒤 10줄만 보냄
               ▼                 ▼
  [원문 0] [ 답 a ] [원문 1] [ 답 b ] [원문 2]     ← apply_resolutions()
  ```

  1. 바이너리 파일(`\0` 포함)이나 10만 자를 넘는 파일은 AI에 보내지 않고 `None`을 돌려준다.
  2. `split_conflicts(text)`로 파일을 "일반 구간"과 "충돌 블록"(`<<<<<<<` ours `=======` theirs `>>>>>>>`, diff3 형식이면 `|||||||` base 포함)으로 나눈다.
     줄 단위 상태 기계(일반 → ours → base → theirs → 일반)다. 표시 짝이 맞지 않으면(시작 없는 끝, 중첩, 끝 없이 파일 끝) `None`을 돌려준다. 블록 밖의 `=======` 한 줄(마크다운 제목 밑줄)은 글로 본다.
  3. **충돌 블록마다 따로** 양쪽 내용(과 base), 앞뒤 일반 구간 각 10줄, 파일 경로, 기준·작업 브랜치, 작업 제목·지시를 관리 AI에 보낸다.
     "두 변경의 의도를 모두 살린 코드만" `{"resolved": "..."}`로 받고, 모순되면 `{"unresolvable": "이유"}`로 받는다.
  4. `apply_resolutions()`로 해결된 블록만 끼워 넣는다. 일반 구간은 **AI에게 다시 쓰게 하지 않고 원문을 그대로** 이어 붙인다. 그래서 충돌과 무관한 코드는 바뀔 수 없다.
     AI 답의 줄바꿈은 원래 파일에 맞춘다(CRLF 파일, 마지막 줄 개행 없음).
  5. 블록 하나라도 `unresolvable`이거나, 응답 형식이 두 번 틀리거나, 답·결과에 충돌 표시가 남으면 파일 전체에 대해 `None`을 돌려준다(부분 해결 금지).
     그러면 `merge_with_resolver`가 병합을 되돌리고 사용자에게 알린다.
- **검증**: 해결 결과에서 충돌 블록 밖의 내용이 원문과 **바이트 단위로 같은지** 테스트한다(`tests/test_manager.py`의 `PreservationTest`).
- **예시**(mock 관리 AI는 "ours 다음에 theirs"로 합친다. 양쪽이 같으면 하나만 남기고, `해결불가`가 있으면 unresolvable로 답한다.)

  ```
  입력                                   결과
  print('app')                           print('app')
  <<<<<<< HEAD                           # t1: app.py 에 로그인 추가
  # t1: app.py 에 로그인 추가              # t2: app.py 에 결제 추가
  =======
  # t2: app.py 에 결제 추가
  >>>>>>> mini/t2-app-py
  ```

### `cleanup_task(project_path, wt, branch, merged) -> str`
`gitops.py`

- **역할**: 사용이 끝난 작업 폴더와 브랜치를 정리하고, 무엇을 했는지 한 문장으로 돌려준다.
- **병합된 작업**(`merged=True`): `remove_worktree()` 후 `delete_branch()`로 **worktree와 브랜치를 모두 삭제**한다.
- 마지막 worktree였다면 비어 있는 `<프로젝트>.worktrees` 폴더도 지운다. `rmdir`을 쓰므로 비어 있을 때만 지워진다.
- **거부되거나 충돌 해결에 실패한 작업**(`merged=False`): worktree만 지우고 **브랜치는 남긴다**. 사용자가 `git merge <브랜치>`로 직접 확인하고 해결할 수 있게 하기 위해서다.
- 안전 장치
  - `remove_worktree()`는 `--force` 없이 `git worktree remove`를 쓴다. 커밋되지 않은 변경이 있으면 Git이 삭제를 거부하므로 작업이 사라지지 않는다. 폴더가 이미 없으면 `git worktree prune`으로 Git 기록만 정리한다.
  - `delete_branch()`는 `git branch -d`(안전 삭제)를 쓴다. **병합되지 않은 브랜치는 Git이 지우지 않는다.**
- 취소된 작업은 `Scheduler._end_cancelled()`가 하던 변경을 브랜치에 커밋해 둔 뒤 worktree를 정리한다.

---

## 7. 충돌을 막는 3중 장치 요약

| 단계 | 장치 | 함수 |
| --- | --- | --- |
| 실행 전 (예방) | 관리 AI가 서로 다른 파일을 맡도록 작업을 나눔 | `plan_tasks` |
| 실행 중 (격리) | 작업마다 별도 브랜치와 폴더. 동시 덮어쓰기가 원천적으로 불가능 | `create_worktree`, `_run_task` |
| 병합 전 (경고) | 같은 파일을 고친 작업을 해시 테이블로 탐지 | `find_overlaps` |
| 병합 중 (해결·복구) | 충돌 블록만 AI가 해결하고, 실패하면 원본을 완전히 되돌린 뒤 사용자에게 알림 | `merge_with_resolver`, `resolve_conflict` |

---

## 8. 구현 상태와 설명과의 차이

| 함수 | 상태 |
| --- | --- |
| `ensure_repo`, `make_initial_commit`, `create_worktree`, `Scheduler.run_queued`, `_run_task`, `run_agentrun`, `agentrun`, `find_overlaps` | 구현됨 |
| `merge_with_resolver`, `cleanup_task`, `delete_branch` | 구현됨(에이전트 2) |
| `plan_tasks`, `review_task`, `resolve_conflict`, `split_conflicts`, `apply_resolutions`, `extract_json` | 구현됨(`manager.py`, `mock_manager.py`). 테스트 `tests/test_manager.py` 63개 |
| `run_goal`, `merge_run`, CLI `auto` | 구현됨(에이전트 2, `pipeline.py`) |

**검증 (2026-11-12)**: `make test`가 전부 통과했다. C 통합 테스트 51개, Python 테스트 145개다. valgrind는 설치돼 있지 않아 누수 검사는 건너뛰었다.
임시 폴더에서 `auto`를 mock 관리 AI와 mock 작업자로 직접 실행해 두 경우를 확인했다.
- `"app.py 에 로그인 추가, app.py 에 결제 추가, README.md 작성"`: 3개로 분할 → 3개 승인 → t2의 `app.py` 충돌을 관리 AI가 해결해 병합 → run `done`. worktree와 작업 브랜치는 모두 정리됐고 `main`만 남았다.
- `"app.py 에 로그인 추가, app.py 에 결제 해결불가"`: t1 병합 → t2 충돌 해결 실패 → t2 `conflict`, run `needs_user`, 사용자 알림 출력. 원본은 t2 병합 전 상태로 깨끗하게 남았고, 브랜치 `mini/t2-app-py`는 남아 있다.

1장의 설명과 실제 동작이 다른 부분은 다음과 같다. 발표나 보고서에서 사실과 다르게 쓰지 않도록 따로 적는다.

| 설명 | 실제 코드 |
| --- | --- |
| 관리 AI가 각 브랜치를 검토하고 순서대로 병합한다 | 검토를 **모두 먼저** 끝낸 뒤 승인된 작업만 순서대로 병합한다(`merge_run`). 검토 중 관리 AI 오류가 나도 원본이 반쯤 병합된 상태가 되지 않게 하려는 설계다 |
| 충돌이 나면 관리 AI가 충돌 부분만 해결한다 | **텍스트 내용 충돌**만 관리 AI에 보낸다. 삭제와 수정, 이름 바꾸기, 바이너리 충돌과 10만 자를 넘는 파일은 해결 불가로 처리해 원본을 되돌리고 사용자에게 알린다 |
| 관리 AI가 작업을 나누고 지휘한다 | 관리 AI는 분할 한 번, 작업마다 검토 한 번, 충돌 블록마다 한 번 묻고 JSON으로 답받는다. 결과를 보고 다시 나누거나 재시도를 지시하는 대화형 오케스트레이션(desktop의 MCP 위임)은 없다 |
| 관리 AI가 충돌을 해결한다 | 프로그램은 형식(충돌 표시 없음, 블록 밖 원문 보존)만 보장한다. AI가 합친 코드가 실제로 맞는지는 병합 뒤 테스트를 돌리거나 사람이 확인해야 한다 |
| 사용자가 작업을 입력하면 저장소를 자동으로 만든다 | `auto`에 등록되지 않은 폴더 경로를 주거나 `project add`로 등록할 때 만든다. `--no-init`을 주면 만들지 않는다 |
