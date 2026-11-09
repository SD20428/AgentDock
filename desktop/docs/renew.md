# AgentDock Git 자동 준비 · worktree 격리 보장 프롬프트

> 갱신일: 2026-11-10
> 아래 프롬프트를 구현 담당 AI에게 전달하세요. 이전 요청 내용은 모두 삭제했습니다(이미 구현된 기능은 git 기록과 `docs/REMAINING_WORK.md`를 참고).

## 구현 요청

AgentDock에는 작업마다 전용 브랜치와 Git worktree를 자동으로 만들어 AI끼리 파일 충돌이 나지 않게 하는 기능이 이미 있다(`orchestrator/mod.rs` `ensure_worktree`). 그런데 **Git이 준비되지 않은 프로젝트에서는 이 격리가 조용히 꺼진다.** 다음 두 가지를 실제 코드 수정과 테스트까지 완료해라. 계획이나 설명만 쓰고 끝내지 마라.

1. **[필수] `git init` 직후 첫 커밋을 자동으로 만든다.** 새로 init한 프로젝트에서도 바로 worktree로 나뉘어야 한다.
2. **[선택 기능] worktree 격리가 필요한데 Git 저장소가 아니면 자동으로 init하고 첫 커밋까지 만든다.** 사용자 폴더에 `.git`이 생기는 일이므로 정책 설정으로 켜고 끈다.

아래 코드 위치는 이 문서를 쓴 시점(브랜치 `desktop-support-remote`, 커밋 `e5ee0ba`)의 관찰이다. 작업을 시작할 때 최신 코드와 다시 비교해라.

## 1. 현재 동작과 문제

| 위치 | 현재 동작 |
| --- | --- |
| `src-tauri/src/workspace/git_ops.rs:235` `init()` | `git init -b <branch>`만 실행한다. **커밋을 만들지 않는다.** |
| `src-tauri/src/orchestrator/mod.rs:414` 프로젝트 생성 `repo_mode: "init"` | 위 `init()`을 호출한다. |
| `src-tauri/src/orchestrator/mod.rs:531` `connect_git()` | 저장소가 아니면 `init()`을 호출하고 remote를 추가한다. 커밋은 없다. UI는 `GitPanel.tsx:77`의 "git init" 버튼이다. |
| `src-tauri/src/orchestrator/mod.rs:1683` `ensure_worktree()` | ① 호스트 경로가 아니거나 Git 저장소가 아니면 `isolation = "shared"`로 바꾸고 "Git 저장소가 아니어서 공유 작업 경로에서 실행합니다 (직렬 실행)"를 남긴다. ② `HEAD`가 없으면 `shared`로 바꾸고 "커밋이 없는 저장소라 worktree를 만들 수 없어…"를 남긴다. |
| `src-tauri/src/orchestrator/model.rs:39` `Policy` | `default_isolation`(기본 `worktree`), `worker_commit` 등이 있다. Git 자동 준비 관련 정책은 없다. |

결과적으로 다음 문제가 생긴다.

- 새 폴더를 "init"으로 만들거나 GitPanel에서 "git init"을 눌러도 HEAD가 없다. 그래서 모든 작업이 ②번 분기로 빠져 **같은 폴더에서 직렬로** 실행된다. 사용자는 격리되고 있다고 생각한다.
- Git이 없는 폴더(`repo_mode: "none"`)에서도 ①번 분기로 조용히 shared가 된다. 사용자에게 보이는 것은 작업의 `status_reason` 한 줄뿐이다.

## 2. 작업 1 — init 직후 첫 커밋 [필수]

### 요구사항

1. `git_ops`에 첫 커밋을 만드는 함수를 추가한다. 예: `pub fn initial_commit(dir: &Path, mode: InitialCommit) -> Result<String, String>`. 반환값은 커밋 해시다.
   - 이미 `HEAD`가 있으면 아무것도 하지 않고 기존 HEAD를 반환한다(멱등).
   - **폴더에 추적할 파일이 없으면** `git commit --allow-empty -m "AgentDock: initial commit"`을 실행한다.
   - **기존 파일이 있으면** worktree가 빈 커밋에서 갈라지면 작업자가 빈 폴더에서 일하게 된다. 그래서 기존 파일을 첫 커밋에 넣어야 한다. 다만 아래 안전장치를 반드시 지킨다.
     - `git add -A -- .`는 `.gitignore`를 따르게 한다. `-f`는 절대 쓰지 않는다.
     - `.gitignore`가 없으면 최소 기본값을 **새 파일로만** 만든다. 기본값: `node_modules/`, `target/`, `dist/`, `build/`, `.venv/`, `venv/`, `__pycache__/`, `.env`, `.env.*`, `*.log`, `.DS_Store`. 기존 `.gitignore`는 절대 수정하지 않는다.
     - 커밋하기 전에 staged 목록을 검사한다. 비밀로 보이는 파일(`.env*`, `*.pem`, `*.key`, `id_rsa*`, `*.p12`, `credentials*`)이나 큰 파일(기본 50MB 초과)이 하나라도 있으면 **커밋하지 말고** `git reset -q`로 staging을 되돌린다. 그리고 그 파일 목록과 함께 오류를 반환한다. 사용자의 작업 파일은 건드리지 않는다.
   - 커밋 작성자: 사용자의 `user.name`/`user.email`이 설정돼 있으면 그대로 쓴다. 없으면 **이 명령에만** `-c user.name=AgentDock -c user.email=agentdock@localhost`를 붙인다. 전역이나 저장소 설정 파일에는 쓰지 않는다.
   - 다른 git 쓰기 명령과 같은 규칙을 지킨다. `local()`/`git_timeout()`을 쓰고, 인자는 배열로 넘기고, 경로 앞에 `--`를 붙이고, `reset --hard`/`clean`은 금지한다. `commit.gpgsign=true` 환경이면 서명 실패로 멈출 수 있으니 `-c commit.gpgsign=false`를 붙인다.
2. 프로젝트 생성의 `"init"` 분기(`mod.rs:414`)와 `connect_git()`(`mod.rs:531`)에서 `init()` 다음에 `initial_commit()`을 호출한다.
   - 첫 커밋에 실패해도 init 자체는 성공한 상태로 둔다(.git은 남긴다). 프로젝트 생성/연결도 성공으로 처리한다. 대신 실패 사유를 사용자에게 보여 준다. 예: 반환 `Project`에 경고 필드를 추가하거나 기존 알림 경로를 쓴다.
   - `connect_git`은 이미 저장소인데 HEAD가 없는 경우에도 첫 커밋을 시도한다(이전 버전에서 init만 된 프로젝트 복구).
3. GitPanel(`src/components/project/GitPanel.tsx`)
   - 저장소는 있는데 HEAD가 없을 때 "첫 커밋 만들기" 버튼을 보여 준다. 새 RPC를 쓰거나 `connect_git`을 재사용하고, `api.ts`·`types/index.ts`·`rpc/mod.rs`의 허용 목록도 함께 갱신한다.
   - 비밀/대용량 파일 때문에 거부되면 그 목록을 그대로 보여 주고 ".gitignore에 추가한 뒤 다시 시도하세요"라고 안내한다.
4. `ensure_worktree`의 "커밋이 없는 저장소" 메시지에 해결 방법(GitPanel의 "첫 커밋 만들기")을 덧붙인다.

### 테스트 (`workspace/git_ops.rs` 단위 테스트 + `orchestrator/tests.rs`)

- 빈 폴더 init → HEAD가 생기고, 빈 커밋 1개가 있다.
- 파일이 있는 폴더 init → 파일이 첫 커밋에 들어 있고, `.gitignore` 기본값이 만들어지고, `node_modules/` 안의 파일은 커밋되지 않는다.
- 기존 `.gitignore`가 있으면 내용이 바뀌지 않는다.
- `.env`가 있고 무시 규칙이 없을 때(기존 `.gitignore`에 `.env`가 없는 경우) → 커밋이 거부되고, staging이 비어 있고, 작업 파일은 그대로다.
- `user.name`/`user.email`이 없는 환경(`HOME`/`GIT_CONFIG_GLOBAL`을 임시 경로로 돌린 상태)에서도 커밋에 성공하고, 저장소 `.git/config`에 user 설정이 남지 않는다.
- 이미 HEAD가 있으면 아무것도 바뀌지 않는다(멱등).
- 오케스트레이터: `repo_mode: "init"`으로 만든 프로젝트에서 작업 2개를 시작하면 각자 다른 `worktree_path`를 갖고, `isolation`이 `worktree`로 유지된다. 기존 테스트 `manager_delegates_children_run_isolated_and_results_flow_back`과 같은 방식으로 작성한다.

## 3. 작업 2 — worktree가 필요할 때 Git 자동 준비 [선택 기능]

### 요구사항

1. `Policy`(`orchestrator/model.rs`)에 `auto_git_init: bool`을 추가한다.
   - **기본값은 `false`**다. 사용자 폴더에 `.git`을 만드는 것은 되돌리기 번거로운 변경이라서다.
   - 기존 DB의 정책을 읽을 때 필드가 없으면 `false`가 되게 `#[serde(default)]`로 하위 호환을 지킨다.
   - `types/index.ts`의 `Policy` 타입과 정책 편집 UI에 체크박스를 추가한다. 문구 예: "worktree 격리가 필요할 때 Git이 없으면 자동으로 git init + 첫 커밋".
2. `ensure_worktree`의 분기를 다음처럼 바꾼다.
   - 호스트 경로가 아니면(WSL 내부 경로) 지금처럼 `shared`로 바꾼다. init은 WSL 경로를 지원하지 않는다(`mod.rs:416`).
   - Git 저장소가 아니고 `auto_git_init == true`이면 `git_ops::init()` → `initial_commit()`을 실행하고, 프로젝트 `config.repo_mode = "init"`을 저장한 뒤 worktree를 만든다.
   - 저장소는 있는데 HEAD가 없고 `auto_git_init == true`이면 `initial_commit()`만 실행한다.
   - 자동 준비에 실패하면(비밀/대용량 파일 거부 등) 지금처럼 `shared`로 바꾼다. 이때 `status_reason`에 실패 사유를 그대로 남긴다.
   - `auto_git_init == false`이면 지금처럼 동작한다. 단, `status_reason`에 "정책에서 Git 자동 준비를 켜거나 GitPanel에서 git init을 실행하세요"라는 해결 방법을 덧붙인다.
3. **잠금 주의**: `connect_git()`은 `self.lock`을 잡는다. `ensure_worktree`는 `start_task_run`(`mod.rs:1803`) 안에서 불린다. 이미 잠금 안에서 불리는 경로라면 `connect_git()`을 호출하지 말고, 잠금을 잡지 않는 내부 함수(`git_ops::init` + `initial_commit` + `save_config`)를 직접 호출해 데드락을 피한다. 같은 프로젝트의 작업 두 개가 동시에 시작돼도 init이 두 번 실행되지 않아야 한다(`init()`은 이미 `.git`이 있으면 오류를 내므로, 재확인 후 건너뛰게 한다).
4. 자동 준비가 일어나면 사용자가 알 수 있게 한다. 프로젝트 알림(`self.notify`)과 이벤트/로그에 "Git 저장소를 자동으로 만들었습니다 (<branch>, 첫 커밋 <hash>)"를 남긴다.
5. 관리 AI 프롬프트(`orchestrator/prompts.rs`)에 이 정책을 넣을 필요는 없다. 다만 `shared`로 강등된 작업이 있으면 지금처럼 결과에 그 사실이 드러나는지 확인한다.

### 테스트

- `auto_git_init = false` + Git 아닌 폴더 → 지금처럼 `shared`가 되고 `.git`이 생기지 않는다(회귀 방지).
- `auto_git_init = true` + Git 아닌 폴더(파일 있음) → `.git`과 첫 커밋이 생기고, 작업이 worktree에서 실행되고, 원본 폴더 파일은 바뀌지 않는다.
- `auto_git_init = true` + `.env`가 있는 폴더 → 자동 커밋이 거부되고, `shared`로 바뀌고, `status_reason`에 거부 파일 목록이 있다.
- `auto_git_init = true` + 작업 2개 동시 시작 → init은 한 번만 실행되고, 두 작업 모두 각자의 worktree를 갖는다.
- 정책 필드가 없는 기존 프로젝트 config를 읽을 수 있다(serde 기본값).

## 4. 완료 조건

- `cd desktop/src-tauri && cargo test`가 모두 통과한다(새 테스트 포함).
- `cd desktop && npm run build`(타입 검사 포함)가 통과한다.
- 수동 확인: 새 빈 폴더로 `repo_mode: "init"` 프로젝트를 만들고 작업 2개를 위임한다. 그 뒤 GitPanel의 worktree 목록에 `agentdock/...` worktree가 2개 보이는지 확인한다.
- `docs/ARCHITECTURE.md`·`docs/usage.md`의 worktree/Git 설명과 `docs/REMAINING_WORK.md`를 바뀐 동작에 맞게 갱신한다.
- 커밋은 desktop 변경만 담는다(mobile과 섞지 않는다).

## 5. 하지 말 것

- 기존 `.gitignore`나 사용자 git 설정(전역/저장소 `user.*`)을 수정하지 않는다.
- `git add -f`, `reset --hard`, `clean`, force push는 쓰지 않는다. 사용자 파일을 삭제하거나 덮어쓰지 않는다.
- `auto_git_init`의 기본값을 `true`로 두지 않는다.
- WSL 내부 경로에 init을 시도하지 않는다.
