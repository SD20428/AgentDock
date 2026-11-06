# AgentDock 테스트 결과 보고서

- 작성일: 2026-11-06
- 대상: 이번 작업 세션에서 실행한 **모든** 테스트와 결과 (Round 5 → Round 6 → 실제 도구 연동)
- 기준 커밋: `5ef1baf`(Round 5 반영), `b463953`(Round 6), `e0a444d`(최신 GitHub Actions 실행, §12)
- 표기: **PASS** 통과 · **FAIL** 실패 · **NOT RUN** 미실행 · **SKIP** 조건 미충족으로 건너뜀(통과로 집계되지만 실행된 것은 아님)

## 1. 한눈에 보기

| 영역 | 환경 | 결과 |
|---|---|---|
| Rust headless 전체 (로컬) | WSL2 Linux, rustc 1.99.1 | **PASS 94** (unit 68 + 통합 26, PyTorch 실제 테스트 포함) |
| CI `b463953` linux-headless | GitHub `ubuntu-latest` | **PASS** Rust 92 · vitest 19/19 · `npm run build` · fmt · clippy `-D warnings` |
| CI `b463953` windows-gui | GitHub `windows-2025-vs2026` | **PASS** vitest 19/19 · clippy · Rust **108** (Windows 전용 포함) · `tauri build --no-bundle` · exe artifact |
| CI `e0a444d` 전체 | GitHub Actions run [42214861187](https://github.com/SD20428/AgentManageDock/actions/runs/42214861187) | **PASS** Linux Rust 94 · Windows Rust 110 · vitest 19/19 · fmt/clippy · Tauri release build · exe artifact (§12) |
| CI `5ef1baf` windows-gui | 같음 | **FAIL** → 경로 별칭 결함 발견 및 수정 (§4) |
| 프런트엔드 (로컬) | Node v22.11.0 | **PASS** vitest 19/19, `npm run build` |
| 실제 Claude Code hooks | claude 2.1.319 | **PASS 28/28** (§7) |
| 실제 Codex CLI | codex-cli 0.167.0 | **PASS 13/13** (§8) + 실제 출력 fixture 테스트 3개 PASS |
| 실제 PyTorch `SummaryWriter` | torch 2.15.0+cpu, tensorboard 2.21.0 | **PASS** (§6.2) |
| GUI E2E (실제 Windows 창, CI exe) | Windows 10.0.26200, WebView2 156, Node v26.13.0 | 1차 37/43(실패 6건은 `py`·git이 없는 환경 원인, §11.2) → Python·Git 설치 후 **40/40 PASS** (§13) |
| GUI 강제 종료 후 재실행 (G6) | 같음 | **PASS 6/6** (§11.3) |
| GUI 2개 동시 시작 (G6) | 같음 | **PASS** — supervisor 1개, GUI 2개 모두 연결 (§11.4) |
| 이벤트 → UI 표시 지연 (G14) | 같음, 부하 세션 5개 | **PASS** p95 16.6 ms (목표 ≤ 1000 ms) (§11.5) |
| 메모리 (G14) | 같음 | 측정함: GUI 36–43 MB, WebView2 509–524 MB(WS), supervisor 28 MB (§11.6) |
| NSIS 설치 패키지 (G9) | CI run 42217360451 `setup.exe`, 사용자 범위 무인 설치 | **PASS 12/12** — 설치·실행·제거, 사용자 데이터 보존 (§14) |
| 트레이, 토스트 | — | **NOT RUN** (§10) |

## 2. 실행 환경

| 구분 | 내용 |
|---|---|
| 로컬 | WSL2 Linux `6.18.54.1-microsoft-standard-WSL2`, 14 코어, 메모리 7 GB, rustc/cargo 1.99.1, git, Python 3 |
| 로컬 도구 | Node.js v22.11.0 / npm 10.9.0 (`~/.local/node/bin`, 기본 PATH에 없음), PyTorch 2.15.0+cpu·tensorboard 2.21.0 (다른 프로젝트 venv, 읽기 전용 사용), Claude Code 2.1.319, codex-cli 0.167.0 |
| 로컬 Windows 측 | Windows 10.0.26200, WSL interop 가능. Rust·Node·git·VS Build Tools **없음** → Windows 빌드는 CI로만 수행 |
| CI Linux | `ubuntu-latest`, rustc 1.99.1, Node 22.23.4 |
| CI Windows | `windows-latest` = 이미지 `windows-2025-vs2026` 20261030.294.1, rustc 1.99.1 (msvc), Node 22.23.4, git 2.56.0.windows.4 |

## 3. Round 5 — 검토 항목 R-01–R-06 수정 테스트

기준: [REVIEW_STATUS_AND_ACTIONS_2026-11-06.md](REVIEW_STATUS_AND_ACTIONS_2026-11-06.md). 작업 전 기준선은 `cargo test --no-default-features` **PASS 72**였다.

### 3.1 신규 테스트와 결과

| 항목 | 테스트 | 검증 내용 | 결과 |
|---|---|---|---|
| R-01 | `review_regression_tests::r01_observed_events_follow_the_session_project` | 실제 `AppCore` + RPC + `ingest_hook`. 프로젝트 폴더, 실제 git **외부 linked worktree**, 다른 프로젝트, 미등록 cwd. 명시적 project_id 유지, 과거 null 행 포함. 조회 건수와 내보내기 건수 일치. 프로젝트 로그 삭제 시 다른 프로젝트·미귀속 이벤트와 전이 기록은 보존 | PASS |
| R-02 | `r02_previous_lifecycle_events_do_not_touch_current_metadata` | resume 뒤 이전 lifecycle의 subagent start/stop·tool completed·plan이 늦게 와도 현재 스냅샷 불변. 같은 lifecycle의 stop-before-start는 COMPLETED, 종료 후 start는 UNKNOWN | PASS |
| R-02 | `meta::tests::late_subagent_start_after_stop_or_end_is_not_running` | orphan stop 기억(최대 64개), 늦은 start 처리 | PASS |
| R-03 | `r03_progress_and_state_survive_reopening_the_database` | **파일 DB를 닫았다가 다시 연 뒤** 정보성·중복·stale 이벤트가 와도 진행률 0.8, COMPLETED 유지. 실행 중 세션의 stale 기준선 유지 | PASS |
| R-03 | `r03_snapshot_without_new_fields_is_compatible` | 새 필드가 없는 구버전 스냅샷은 `last_event_at`을 기준으로 사용 | PASS |
| R-03 | `state::tests::restore_keeps_progress_and_stale_floor` | 엔진 단위 복원 | PASS |
| R-04 | `r04_observed_session_reconnects_after_appcore_restart` | **실제 AppCore 재시작**(파일 DB): DISCONNECTED → stale 이벤트는 무시 → 현재 hook이 오면 RUNNING + live + active count 1. 종료된 세션은 되살아나지 않음 | PASS |
| R-04 | `r04_managed_session_is_not_reconnected` | managed 세션은 재연결하지 않음 | PASS |
| R-05 | `supervisor_lock_tests::concurrent_starts_leave_exactly_one_owner` | 실제 `--supervisor` 프로세스 4개 동시 시작 → 소유자 1개, 나머지 3개는 "already running"으로 exit 0. 세션 실행 중 3개를 추가로 시작해도 세션은 RUNNING 유지(메모리·DB) | PASS |
| R-05 | `killed_owner_leaves_no_stale_lock` | 소유자 SIGKILL 후 runtime 파일이 남아 있어도 다음 시작이 소유권 획득 | PASS |
| R-05 | `paths::tests::instance_lock_is_exclusive_and_released_on_drop` | 잠금 배타성과 해제 | PASS |
| R-06 | `rpc_limits_tests::unauthenticated_connection_times_out` | 인증 없는 연결과 개행 없는 부분 hello 모두 5초 뒤 종료 | PASS |
| R-06 | `oversized_frames_close_the_connection` | 인증 전 256 KB, 인증 후 8 MB 초과 프레임 → 연결 종료, `frame too large` 응답. 다른 클라이언트는 정상 응답 | PASS |
| R-06 | `request_flood_keeps_other_clients_responsive` | 응답을 읽지 않는 클라이언트가 요청 3000개를 보내는 동안 다른 클라이언트 ping은 2초 이내 응답. 나중에 3000개 모두 응답 | PASS |
| R-06 | `non_reading_client_is_bounded` (Unix) | 약 400 MB 출력을 읽지 않는 클라이언트 → sink 해제, 다른 클라이언트 응답성 유지, `output-overflow` 전달 | PASS |
| R-06 | `rpc::server::tests::outbox_counts_every_message_exactly`, `frames_are_bounded` | 섞인 메시지에 대한 정확한 바이트 회계, 프레임 상한 | PASS |

### 3.2 수정 전 코드로 되돌려 실행 (테스트가 실제 결함을 잡는지 확인)

| 테스트 | 수정 전 결과 | 실제 관찰값 |
|---|---|---|
| `r01_*` | FAIL | 저장된 이벤트의 `project_id`가 null |
| `r02_*` | FAIL | 이전 lifecycle의 `old-agent`가 서브에이전트로 추가됨 |
| `r03_progress_*` | FAIL | 재개방 후 `(Completed, None)`, 진행률 소실 |
| `r03_snapshot_*` | FAIL | stale 이벤트가 적용됨(`Created → Running`) |
| `r04_observed_*` | FAIL | 복원 후 stale 이벤트가 무시되지 않음 |
| `r04_managed_*` | FAIL | `(Running, false)` — RUNNING인데 live=false |
| `concurrent_starts_*` | FAIL 3/3 | supervisor 여러 개가 동시에 계속 실행됨, 두 번째 인스턴스가 exit 1 |
| `unauthenticated_*`, `oversized_frames_*` | FAIL | 연결이 끊기지 않음 |
| `request_flood_*`, `non_reading_client_*` | PASS | 기존 코드에도 출력 32 MB 상한이 있었음. 카운터가 어긋나는 문제는 `Outbox` 단위 테스트로 확인 |

Round 5 최종 결과(로컬): **PASS 89** (unit 64 + 통합 25), `cargo fmt --check` 통과, `cargo clippy --no-default-features --all-targets` 경고 0개.

## 4. Round 6 — 첫 Windows CI와 경로 별칭 결함

### 4.1 CI run [42206868184](https://github.com/SD20428/AgentManageDock/actions/runs/42206868184) (`5ef1baf`)

| Job / 단계 | 결과 |
|---|---|
| linux-headless: fmt, clippy `-D warnings`, Rust 89, vitest 19/19, `npm run build` | PASS |
| windows-gui: Frontend (`npm ci`, vitest 19/19) | PASS |
| windows-gui: `cargo clippy --all-targets -D warnings` (gui feature) | PASS |
| windows-gui: `cargo test` | **FAIL** — lib 62/63 |
| windows-gui: `tauri build` | 건너뜀 (앞 단계 실패) |

실패 로그:

```
thread 'workspace::git::tests::worktree_lifecycle_protects_original' panicked at src\workspace\git.rs:442:9:
assertion failed: path_within(&wt.path, &base.join("repo.worktrees").to_string_lossy())
test result: FAILED. 62 passed; 1 failed
```

cargo가 lib 실패에서 멈췄기 때문에 **Windows 전용 통합 테스트는 하나도 실행되지 않았다**.

### 4.2 원인과 제품 영향

- 원인: 경로를 문자열로만 비교했다. CI 러너의 `TEMP`는 8.3 짧은 경로(`C:\Users\RUNNER~1\…`)이고 git은 긴 경로(`C:/Users/runneradmin/…`)를 돌려준다. 같은 폴더가 서로 다른 문자열로 보였다.
- 제품 결함으로 재현(Linux, 심볼릭 링크): 저장소 경로의 별칭을 대상으로 주면 `create_worktree`의 "원본 저장소 밖에만 생성" 보호를 우회해, worktree가 실제로 저장소 **안에** 생성됐다. worktree 제거 시 찾기, "실행 중 세션이 사용 중" 확인, 프로젝트 판별(R-01)에도 같은 취약점이 있었다.
- 수정: `git::resolve`(canonicalize, 존재하지 않는 경로는 가장 가까운 존재하는 상위 폴더 기준, `\\?\` 제거, 호스트 경로가 아니면 원본 유지), `git::same_path`, 해석된 경로로도 판단하는 `path_within`. `core/mod.rs`의 프로젝트 판별에도 적용했다.
- 회귀 테스트 `workspace::git::tests::path_aliases_do_not_bypass_checks` (Unix):

| 시점 | 결과 |
|---|---|
| 수정 전 | FAIL — `create_worktree(&repo, "agent/alias", Some(alias/inner-wt))`가 성공함(보호 우회) |
| 수정 후 | PASS |

- CI 변경: `cargo test --no-fail-fast`, `tauri build`를 항상 실행, release exe를 artifact로 보관.

### 4.3 불안정 테스트 관찰

`workspace_tests::tc07_two_agents_in_separate_worktrees`가 로컬 전체 실행 **8회 중 1회** `workspace_tests.rs:201`(worktree 세션이 COMPLETED가 아님)에서 실패했다. 실패 메시지는 남기지 못했다. 이후 7회(단독 실행 4회 포함)와 CI 2회에서는 재현되지 않았다. 재현이 안 돼서 코드는 수정하지 않았고 관찰 항목으로 남긴다.

## 5. CI run [42211639783](https://github.com/SD20428/AgentManageDock/actions/runs/42211639783) (`b463953`) — 전체 PASS

### 5.1 linux-headless (3분 26초)

| 바이너리 | 테스트 수 | 결과 |
|---|---|---|
| lib (unit) | 66 | PASS |
| event_integrity_tests | 4 | PASS |
| review_regression_tests | 6 | PASS |
| rpc_limits_tests | 4 | PASS |
| schema_tests | 3 | PASS |
| supervisor_lock_tests | 2 | PASS |
| training_log_tests | 5 (PyTorch 테스트는 SKIP — CI에 torch 없음) | PASS |
| workspace_tests | 2 | PASS |
| Windows 전용 바이너리 (agent/resource/session/supervisor_tests) | 0 (Linux에서는 컴파일만 됨) | — |
| **Rust 합계** | **92** | PASS |
| vitest | 19/19 | PASS |
| `npm run build` | built in 488 ms | PASS |

### 5.2 windows-gui (19분 53초)

| 바이너리 | 테스트 수 | 결과 |
|---|---|---|
| lib (unit, Unix 전용 2개 제외) | 64 | PASS — `worktree_lifecycle_protects_original` 포함, **경로 수정이 Windows에서 확인됨** |
| agent_tests (Windows 전용: Claude hook 모의, Codex fixture 세션, Training JSONL 50 epoch, 알림) | 7 | PASS |
| event_integrity_tests | 3 (Unix 전용 1개 제외) | PASS |
| resource_tests (Windows 전용) | 1 | PASS |
| review_regression_tests | 6 | PASS |
| rpc_limits_tests | 3 (Unix 전용 출력 과부하 테스트 제외) | PASS |
| schema_tests | 3 | PASS |
| session_tests (Windows 전용: ConPTY, PowerShell, CMD, 다중 세션, 실패·중지, 부하, WSL) | 11 | PASS |
| supervisor_lock_tests (**Windows `LockFileEx` 동시 시작·강제 종료**) | 2 | PASS |
| supervisor_tests (Windows 전용: GUI 재시작 시 세션 유지, 순차 단일 인스턴스, shutdown) | 2 | PASS |
| training_log_tests | 4 | PASS |
| workspace_tests (TC-07) | 2 | PASS |
| **Rust 합계** | **108** | PASS |
| vitest | 19/19 | PASS |
| `cargo clippy --all-targets -D warnings` | 경고 0개 | PASS |
| `npx tauri build --no-bundle` | release 빌드 7분 39초, `agentdock.exe` 생성 | PASS |
| exe artifact | `agentdock-windows-b463953…` (4,091,926 bytes, 14일 보관) | 업로드됨 |

참고: `session_tests::wsl_session_if_available`는 통과로 집계됐다. 하지만 CI 러너에 WSL 배포판이 있는지 몰라서 실제 실행인지 건너뜀인지는 로그로 구분할 수 없다(출력이 캡처됨).

## 6. 로컬 실행 (Round 6 추가분)

### 6.1 프런트엔드

| 명령 | 결과 |
|---|---|
| `npm test` | Test Files 2 passed, **Tests 19 passed (19)** |
| `npm run build` (`tsc --noEmit && vite build`) | PASS — `index.js` 310.77 kB, `TerminalView.js` 334.24 kB, `index.css` 36.03 kB, built in 568 ms |

### 6.2 실제 PyTorch `SummaryWriter`

- 테스트: `training_log_tests::real_pytorch_summarywriter_log_follow`. 실행하려면 `AGENTDOCK_TORCH_PYTHON`이 필요하고, 없으면 SKIP한다.
- 내용: AgentDock managed 세션이 실제 PyTorch 학습 루프(Linear 모델, SGD, 6 epoch)를 실행한다. 루프는 `Loss/train`, `Loss/val`, `Accuracy/train`을 `add_scalar`하고 step마다 `flush`한다. AgentDock은 이 로그 폴더를 TensorBoard 형식으로 따라간다.
- 결과: **PASS** (6.70초) — step 6, loss·val_loss·accuracy 수신, 지표 6개, `progress = null`(총 epoch 정보가 없으므로 진행률 표시 없음), adapter 오류 0. 출력 `torch 2.15.0+cpu`.

### 6.3 실제 Codex 출력 fixture 테스트

| 테스트 | fixture (실제 출력, 경로를 `/work/proj`로 치환, 비밀정보 없음) | 결과 |
|---|---|---|
| `adapters::codex::tests::parses_real_codex_0_167_output` | `codex-0.167-real.jsonl` (읽기 전용, `cat note.txt`) | PASS — `agent.started, task.started, agent.message, agent.tool.started, agent.tool.completed(exit 0), agent.message, task.completed` |
| `parses_real_codex_0_167_file_change` | `codex-0.167-real-file-change.jsonl` (apply_patch로 `a.txt` 수정) | PASS — `file_change: update /work/proj/a.txt` |
| `parses_real_codex_0_167_error` | `codex-0.167-real-error.jsonl` (지원하지 않는 모델) | PASS — `agent.error ×2, task.failed` ("not supported") |

### 6.4 최종 로컬 전체 실행

`AGENTDOCK_TORCH_PYTHON=… cargo test --no-default-features --no-fail-fast` → **PASS 94** (lib 68, event_integrity 4, review_regression 6, rpc_limits 4, schema 3, supervisor_lock 2, training_log 5, workspace 2). `cargo fmt --check` 통과, `cargo clippy --no-default-features --all-targets -- -D warnings` 경고 0개.

## 7. 실제 Claude Code hooks E2E — PASS 28/28

- 도구: `scripts/real_cli_e2e.py <exe> <빈 작업 폴더> claude`
- 구성: headless supervisor(`target/debug/agentdock`), 임시 데이터 폴더, 임시 `settings.json`, 임시 git 프로젝트. 사용자 `~/.claude/settings.json`은 읽지도 쓰지도 않았다.
- Claude 실행: `claude -p … --settings <임시 settings.json> --output-format json --allowedTools "Bash(ls:*)" "Bash(sleep:*)" Agent Task`

| # | 확인 항목 | 결과 / 관찰값 |
|---|---|---|
| 1 | 동의 없는 hook 설치 거부 | PASS |
| 2 | 설치 시 사용자 키와 기존 사용자 hook 보존 | PASS |
| 3 | 설치 시 백업 생성 | PASS — `settings.json.agentdock-backup-20261106-204310` |
| 4 | hook 명령이 `agentdock hook claude`를 가리킴 | PASS |
| 5 | 실행 1 (서브에이전트 + Bash `ls`) exit 0 | PASS |
| 6 | observed 세션 종료 상태 COMPLETED | PASS |
| 7 | 세션이 등록 프로젝트에 귀속 (R-01 실제) | PASS |
| 8 | 서브에이전트가 부모 아래 기록 (TC-03 실제) | PASS — `general-purpose`, `last_activity: "Bash: ls"`, tool_calls 1, COMPLETED |
| 9 | RUNNING으로 남은 서브에이전트 없음 | PASS |
| 10–17 | 이벤트 `session.started`, `session.waiting_input`, `task.started`, `agent.tool.started`, `agent.subagent.started`, `agent.subagent.stopped`, `agent.tool.completed`, `session.completed` | 모두 PASS |
| 18 | 모든 이벤트에 project_id 저장 | PASS |
| 19 | 프로젝트 로그에 해당 세션 이벤트만 포함 | PASS — 12건 |
| 20 | `--resume` exit 0 | PASS |
| 21 | resume이 새 lifecycle 시작 (`lifecycle_started_at`) | PASS |
| 22 | resume 시 이전 서브에이전트 초기화 (R-02 실제) | PASS — tool_calls 1 → 0 |
| 23 | resume 후 COMPLETED | PASS |
| 24 | `sleep 25` 실행 중인 세션이 live로 관찰됨 | PASS |
| 25 | supervisor를 **SIGKILL**한 뒤 재시작 → DISCONNECTED, live=false | PASS |
| 26 | 다음 hook으로 재연결 (R-04 실제) | PASS — `(WAITING_INPUT, live=true)` |
| 27 | 재연결된 세션이 정상 종료 | PASS — COMPLETED |
| 28 | hook 해제 시 AgentDock hook만 제거, 사용자 키와 hook 보존 | PASS |

재연결 세션의 실제 전이 기록:

```
CREATED -> STARTING -> WAITING_INPUT -> RUNNING      (task.started)
   [supervisor kill → 재시작: DISCONNECTED]
DISCONNECTED -> WAITING_INPUT                        (Stop hook: 응답 완료 — 다음 입력 대기)
WAITING_INPUT -> RUNNING                             (task.started)
RUNNING -> WAITING_INPUT -> COMPLETED                (Stop, SessionEnd)
```

Claude가 `sleep 25`를 백그라운드로 실행했기 때문에 재시작 후 처음 도착한 hook은 `Stop`이었다. 그 시점의 실제 상태(입력 대기)로 정확하게 복구되었다.

- 첫 시도는 18/28이었다. 원인은 드라이버의 실수였다. 사용자 설정 예시로 `"model": "keep-me"`를 넣는 바람에 Claude가 존재하지 않는 모델을 사용했다(`duration_api_ms: 0`). 키를 `agentdockTestKey`로 바꾼 뒤 28/28. 제품 결함이 아니다.
- 발견 사항: 설치기의 백업 파일 이름은 원본 파일 이름과 무관하게 항상 `settings.json.agentdock-backup-*`이다. 실제 대상은 `settings.json`이라 문제는 없지만, 다른 이름의 파일에 설치하면 백업 이름이 원본과 달라진다.
- 미확인: 대화형 모드에서 사용자의 승인을 기다리는 상태(`WAITING_APPROVAL`)는 `-p` 모드로 만들 수 없어 실행하지 않았다.

## 8. 실제 Codex CLI E2E — PASS 13/13

- 도구: `scripts/real_cli_e2e.py <exe> <빈 작업 폴더> codex`
- Codex를 AgentDock **managed 세션**(posix shell, `codex_jsonl` 어댑터, 등록 프로젝트)으로 실행했다. 쓰기는 `-s workspace-write`로 프로젝트 폴더 안에만 허용했다(사용자 허용).

| # | 실행 | 확인 항목 | 결과 |
|---|---|---|---|
| 1–8 | `codex exec --json -s workspace-write "Create a file named created.txt …"` | COMPLETED(exit 0), 실제 파일 생성, `agent.started`·`task.started`·`task.completed`·`process.exited`, adapter 오류 0, 프로젝트 귀속 | 모두 PASS |
| 9–11 | `… "Append a second line … to a.txt. Use your apply_patch …"` | COMPLETED, `a.txt` = `hello\nworld\n`, `file_change: update …/a.txt` 이벤트 | 모두 PASS |
| 12–13 | `codex exec --json -m no-such-model-xyz "hi"` | FAILED(exit 1), 이벤트 `agent.error ×2, task.failed, session.failed` | 모두 PASS |

발견 사항:
- codex 0.167.0에는 `--full-auto` 옵션이 **없다**(`error: unexpected argument '--full-auto'`, exit 2). 이때 AgentDock은 세션을 FAILED("exited with code 2")로 정확히 표시했다. 대신 `-s workspace-write`를 사용했다.
- 파일 생성 요청에서 Codex는 `printf hi > created.txt` 셸 명령을 썼다. 그래서 `file_change` 항목이 생성되지 않았고 AgentDock도 표시하지 않았다(Codex 보고 내용과 일치). `file_change`는 apply_patch를 쓴 수정 요청에서 확인했다.
- 세션 중 처음 쓰기 권한 실행 시도는 이 작업 세션의 권한 정책에 차단됐다. 사용자가 허용한 뒤 실행했다.

## 9. Round 6 추가 변경 (`b463953` 이후)

| 파일 | 내용 |
|---|---|
| `src-tauri/src/adapters/codex.rs` | 실제 Codex fixture 테스트 2개 추가 (file_change, error) |
| `src-tauri/tests/fixtures/codex-0.167-real-file-change.jsonl`, `codex-0.167-real-error.jsonl` | 실제 출력 fixture |
| `scripts/real_cli_e2e.py` | 실제 Claude/Codex E2E 드라이버 |
| `docs/result.md` | 이 보고서 |

이 변경들은 로컬에서만 테스트했다(§6.4). CI에서는 아직 실행하지 않았다.

## 10. 실행하지 못한 항목과 이유

| 항목 (RELEASE_CHECKLIST) | 상태 | 이유 |
|---|---|---|
| G7 트레이, G8 토스트 | NOT RUN | 실제 데스크톱에서 클릭하고 눈으로 확인해야 함 |
| G9 MSI | 제외 | 사용자 결정으로 MSI는 빌드하지 않음(컴퓨터 전체 설치, 관리자 권한 필요). NSIS만 검증 (§14) |
| G9 새 Windows 사용자 계정에서 설치 | NOT RUN | 같은 사용자 계정에서 설치·제거만 검증 |
| G10 대화형 Claude 승인 대기 | NOT RUN | `-p` 모드로는 만들 수 없음 (나머지 Claude 항목은 §7 PASS) |
| G12 TF2 `tf.summary` | NOT RUN | TensorFlow 미설치 (PyTorch는 §6.2 PASS) |
| G15 Windows AppData 권한, 외부 통신 확인 | NOT RUN | Windows 데스크톱 필요. Unix 권한과 마스킹은 테스트로 PASS |
| 화면 결과 (R-01–R-04 UI 표시) | NOT RUN | 코어·RPC·실제 CLI 수준에서만 확인 |

배포 판단: [RELEASE_CHECKLIST.md](RELEASE_CHECKLIST.md) 기준 **NO-GO**. 현재 확인된 상태:
- G1–G4: CI에서 PASS
- G5: 실제 Windows에서 40/40 PASS
- G6, G14: 실제 Windows에서 PASS
- G9: NSIS PASS

남은 것: G7 트레이, G8 토스트(사람이 직접 확인), G15의 Windows 부분, 대화형 Claude 승인 대기, TF2. 또한 G1–G15를 **같은 후보 커밋**에서 모두 확인해야 한다(지금은 `b463953`·`e0a444d`·`e9ed13e`에 나뉘어 있음).

## 11. 실제 Windows 데스크톱 테스트 (이 PC)

### 11.1 구성

| 항목 | 내용 |
|---|---|
| OS | Windows 10.0.26200 (호스트 이름 `뇨옫` — `host_id: windows-뇨옫`은 정상값이다. 콘솔 코드페이지 때문에 깨져 보였을 뿐 결함이 아님) |
| 실행 파일 | CI run 42211639783(`b463953`)의 `agentdock.exe` artifact. `e0a444d`는 테스트·문서만 바꿨으므로 제품 코드가 같음 |
| 런타임 | WebView2 156.0.4314.58, Node.js v26.13.0 (Windows, 사용자 설치) |
| 격리 | `AGENTDOCK_DATA_DIR=C:\Users\09042\AgentDockE2E\data`, `AGENTDOCK_CLAUDE_SETTINGS`도 임시 파일. 사용자의 실제 AgentDock 데이터와 Claude 설정은 건드리지 않음 |
| 저장소 사본 | `git archive HEAD examples scripts src-tauri/tests/fixtures` → `C:\Users\09042\AgentDockE2E\repo` |
| 구동 | `WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS=--remote-debugging-port=9333`으로 GUI 실행, Windows의 Node로 CDP 스크립트 실행 (WSL은 NAT 모드라 Windows의 localhost에 접근할 수 없어 WSL Node는 사용할 수 없음) |
| 증거 | 스크린샷 15장과 `results.json`: `C:\Users\09042\AgentDockE2E\screens` |

### 11.2 GUI E2E — `node scripts\e2e-cdp.mjs` → 37/43

| 영역 | 체크 | 결과 |
|---|---|---|
| Supervisor / IPC | GUI가 별도 supervisor 프로세스에 연결, `app_info` 왕복, SQLite 초기화 | PASS (3) |
| 화면 | 제목, 사이드바 8개, 페이지 7개 렌더링, Agents의 hook 상태 표시 | PASS (10) |
| TC-01 | 실행 중에는 진행률 없이 indeterminate 링, 터미널을 숨겨도 계속 실행, 숨긴 상태에서 완료 감지(`COMPLETED exit=0 last=job-finished`), 카드에 완료 표시 | PASS (5) |
| TC-06 | `exit 7` → FAILED, 카드에 exit 7 표시 | PASS (2) |
| TC-02 | 동시 세션 6개(PowerShell 3, CMD 2, **WSL·Ubuntu 1**) 표시, 각 세션의 상태와 exit 코드 독립(0/2/0/9/0/0), 로그가 섞이지 않음 | PASS (8) |
| Test 7 | 30000줄(2,179,123 bytes) 출력 중 페이지 전환 76회 — 출력 세션 완료, 전환 p95 **18 ms** (max 23 ms) | PASS (2) |
| 이벤트 | SQLite 저장, 중복 이벤트 무시, 잘못된 이벤트 거부(중단 없음) | PASS (3) |
| 프로젝트 | 프로젝트 단위 이벤트 조회, 등록 해제해도 폴더 유지 | PASS (2) |
| 프로젝트 | git 정보가 포함된 프로젝트 등록 | **FAIL (환경)** — Windows에 git 없음 → `git: null` |
| TC-05 학습 | determinate 링, 학습 차트, 50 epoch 완료 (실패 체크 5개) | **FAIL (환경)** — 스크립트가 `py`를 실행하지만 Windows에 Python 런처가 없음. 세션은 `exit 1`로 끝났고 AgentDock은 이를 FAILED로 정확히 표시했다. 같은 시나리오는 Windows CI `agent_tests::training_jsonl_stdout_50_epochs`에서 PASS |
| TC-04 | Codex JSONL: 도구 3회, 계획 1/2, 가짜 진행률 없음, Agents 타임라인 | PASS (1) |
| 알림 | 실패·완료 알림이 앱 안에 표시됨 | PASS (1) |

스크린샷을 직접 확인했다. 다중 세션 대시보드(완료·실패 카드와 exit 코드)와 Codex 타임라인이 체크 내용과 일치했다. 관찰: Agents 화면 캡처에서 사이드바의 "Agents"와 "Training"이 둘 다 강조돼 보였다. 캡처 시점의 실제 마우스 hover로 보이며 결함인지는 확정하지 않았다.

### 11.3 G6 — GUI 강제 종료 후 재실행 (`scripts\g6-cdp.mjs`) → PASS 6/6

순서: 40초짜리 PowerShell 세션 시작 → GUI를 `Stop-Process -Force`(충돌 상황 모사) → 8초 대기 → GUI 재실행.

| 체크 | 결과 |
|---|---|
| GUI 종료 후에도 supervisor 살아 있음 | PASS (pid 5216) |
| 재실행한 GUI가 같은 supervisor에 재연결 | PASS — pid 5216 → 5216 |
| GUI가 없는 동안 세션이 계속 실행됨 | PASS — `RUNNING live=true` |
| GUI가 없는 동안의 출력이 scrollback에 있음 | PASS — tick 12개 |
| 터미널 재부착 시 scrollback 재생 | PASS |
| 재부착 후 실시간 출력 계속 | PASS — tick 12 → 29 |
| 정상 완료 | PASS — COMPLETED |

### 11.4 G6 — GUI 2개 동시 시작 → PASS

빈 데이터 폴더(`data2`)에서 `Start-Process`로 GUI 2개를 동시에 실행했다.

| 체크 | 결과 |
|---|---|
| `data2`용 supervisor 수 | **1** (pid 14224) |
| runtime 파일의 pid | 14224 (일치) |
| `supervisor.lock` 파일 | 있음 (Windows `LockFileEx`) |
| GUI 2개 모두 살아 있음 | PASS |
| supervisor에 연결된 TCP 연결 | 2 (GUI 2개 모두 연결됨) |

관찰: 첫 시도에서는 디버그 포트 인자로 실행한 GUI가 이미 떠 있는 상태에서, 인자 없이 GUI 2개를 시작했더니 둘 다 바로 종료됐다(데이터 폴더조차 만들지 않음). WebView2는 같은 사용자 데이터 폴더에 서로 다른 인자로 두 번째 인스턴스를 만들지 않는 것으로 보인다. 테스트용 인자를 쓸 때만 생기는 상황이지만, 사용자에게 오류 표시 없이 종료된다는 점은 기록해 둔다(원인 확정 안 함).

### 11.5 G14 — 이벤트 → UI 표시 지연 (`scripts\perf-cdp.mjs 60 5`) → PASS

- 측정 방법: 페이지 안에서 `performance.now()`로 시간을 잰다. Claude `PreToolUse` hook을 GUI → supervisor RPC로 보내고, supervisor가 저장·publish하면 GUI store가 갱신·렌더링한다. 고유 표식 문자열이 대시보드 세션 카드에 **보일 때까지**의 시간이며, `requestAnimationFrame` 단위로 확인한다.
- 부하: PowerShell 세션 5개가 측정 내내 계속 출력했다(측정 중 세션당 약 2.83–2.88 MB, 합계 약 14.3 MB).

| 표본 | 표시됨 | 누락 | min | p50 | **p95** | max |
|---|---|---|---|---|---|---|
| 60 | 60 | 0 | 9.4 ms | 13.4 ms | **16.6 ms** | 20.2 ms |

목표(p95 ≤ 1초) 충족. 한계: 같은 PC에서 GUI가 직접 보낸 이벤트를 측정했다. 외부 hook 프로세스의 시작 시간(`agentdock hook claude` 실행)은 포함되지 않는다.

### 11.6 G14 — 메모리 (Working Set / Private)

| 시점 | GUI `agentdock.exe` | WebView2 (GUI 자식 6개) | Supervisor | 세션 자식 프로세스 |
|---|---|---|---|---|
| E2E + 성능 측정 직후 | 43.4 / 8.7 MB | 508.9 / 310.0 MB | 27.6 / 16.7 MB | 0개 |
| GUI 재실행 직후 (새 창) | 36.5 / 6.6 MB | 524.3 / 344.0 MB | 27.9 / 17.1 MB | — |

새 창의 WebView2 사용량이 테스트 직후와 같은 수준이다. 따라서 약 0.5 GB는 **WebView2 기본 사용량**이며 테스트 중 누적이 아니다. AgentDock 자체 프로세스(GUI + supervisor)는 합계 약 65–70 MB(WS)다. 합격 기준이 정해져 있지 않아 측정값만 기록한다.

### 11.7 정리

테스트가 끝난 뒤 만든 GUI·supervisor 프로세스는 모두 종료했다(`agentdock` 프로세스 0개). 테스트 데이터와 스크린샷은 `C:\Users\09042\AgentDockE2E`에 남겨 두었다. 측정 스크립트 `scripts/perf-cdp.mjs`, `scripts/g6-cdp.mjs`는 저장소에 추가했다.

## 12. 최신 GitHub Actions — 전체 PASS

- 실행: [42214861187](https://github.com/SD20428/AgentManageDock/actions/runs/42214861187)
- 트리거: `main` push · 커밋 `e0a444d55ab1cc2fbdc8d137766eab34fed20a2e`
- 실행 시간: 약 22분 34초 · 전체 결과: **PASS**

| 작업 | 실행 결과 |
|---|---|
| `linux-headless` | Rust **94 PASS** (unit 68 + integration 26), fmt, clippy `-D warnings`, vitest **19/19**, `npm run build` 모두 PASS |
| `windows-gui` | Rust **110 PASS** (Windows 전용 세션/ConPTY 테스트 포함), vitest **19/19**, Clippy `-D warnings`, Tauri release build 모두 PASS |

Windows 빌드 산출물 `agentdock.exe`는 run artifact로 업로드되었다(14일 보관). 이 워크플로는 exe를 빌드하지만 GUI를 직접 실행하지는 않으며, GUI E2E·트레이·토스트·설치 프로그램 검증은 §10–§11의 수동 검증 범위에 남는다.

## 13. GUI E2E 재실행 — Windows에 Python·Git 설치 후 40/40 PASS

§11.2에서 환경 문제로 실패한 6건을 확인하려고, 사용자 승인을 받아 Windows에 도구를 설치했다.

| 도구 | 설치 | 처리 |
|---|---|---|
| Python 3.13.17 + Python Launcher(`py`) | `winget install Python.Python.3.13 --scope user` | **테스트 직후 삭제**(사용자 요청: 저장공간 확보). `winget uninstall`로 Python과 Launcher를 지우고 `%LOCALAPPDATA%\Programs\Python`, `%TEMP%\WinGet`도 삭제. 삭제 후 `py`는 없음, `python`은 설치 전부터 있던 Store 연결 파일 |
| Git 2.56.0.windows.4 | `winget install Git.Git` (설치 프로그램이 관리자 권한을 요청함) | 유지(사용자 결정) |

C: 여유 공간: 설치 전 137.0 GB → Python 삭제 후 136.6 GB(차이는 주로 Git).

재실행 조건: 같은 CI exe(`b463953`), 새 데이터 폴더 `data-e2e2`, 저장소 사본을 Windows git으로 `git init`·commit해서 git 정보가 나오게 했다.

| 체크 | 1차 (§11.2) | 재실행 |
|---|---|---|
| 프로젝트 git 정보 | FAIL (git 없음) | **PASS** — `{"branch":"main","changed_files":0,"is_linked_worktree":false}` |
| TC-05 determinate 링(실제 %) | FAIL (`py` 없음) | **PASS** — 2%부터 표시 |
| TC-05 50 epoch, 진행률 100%, loss 감소 | FAIL | **PASS** — `progress=1`, 지표 50개 |
| TC-05 학습 차트 / 완료 대기 | FAIL (timeout) | PASS (timeout 없음) |
| 나머지 (§11.2와 같은 항목) | PASS | PASS — Test 7 페이지 전환 160회, p95 39 ms, max 48 ms |
| **합계** | 37/43 | **40/40** (대기 체크 3개는 시간 초과로 실패할 때만 집계되므로 전체 수가 줄어듦) |

## 14. NSIS 설치 패키지 테스트 (G9) — PASS 12/12

- 설치 파일: CI run [42217360451](https://github.com/SD20428/AgentManageDock/actions/runs/42217360451)(`e9ed13e`)의 `AgentDock_0.1.0_x64-setup.exe` (3.0 MB). 이 run도 전체 PASS(Linux Rust 94, Windows Rust 110, vitest 19/19, release 빌드 7분 18초)
- 이 run은 MSI도 함께 빌드했지만 사용하지 않았고 받은 파일도 바로 지웠다. 이후 CI는 `npx tauri build --bundles nsis`로 MSI를 빌드하지 않는다.
- 스크립트: `scripts/install-test.ps1`(설치·검사·제거), `scripts/install-smoke.mjs`(설치된 앱 동작 확인). 경로가 이 PC 기준으로 고정돼 있다.
- 실행 권한: 관리자 권한 없음(사용자 범위 설치). 테스트 데이터는 `AGENTDOCK_DATA_DIR`로 분리했다.

| # | 체크 | 결과 |
|---|---|---|
| 1 | 무인 설치(`setup.exe /S`) exit 0 | PASS |
| 2 | 제거 정보 등록 (HKCU — 사용자 범위) | PASS — `AgentDock 0.1.0` |
| 3 | 프로그램 설치 | PASS — `%LOCALAPPDATA%\AgentDock\agentdock.exe` (설치 크기 10.2 MB) |
| 4 | 제거 프로그램 존재 | PASS |
| 5 | 시작 메뉴 바로가기 | PASS — 바탕화면 바로가기는 만들지 않음 |
| 6 | 설치된 앱 실행: 화면 렌더링, supervisor 연결, PowerShell 세션 COMPLETED (`installed-ok`) | PASS |
| 7 | supervisor가 설치 경로의 exe로 실행됨 | PASS |
| 8 | 무인 제거(`uninstall.exe /S`) exit 0 | PASS |
| 9 | 프로그램 파일과 폴더 삭제 | PASS |
| 10 | 제거 정보 레지스트리 삭제 | PASS |
| 11 | 시작 메뉴 바로가기 삭제 | PASS |
| 12 | 사용자 데이터 보존 (`agentdock.db` 유지) | PASS |

관찰:
- 제거 후에도 WebView2 프로필 `%LOCALAPPDATA%\dev.agentdock.app`이 남는다. Tauri NSIS 제거 프로그램의 "앱 데이터 삭제" 옵션이 무인 제거에서는 기본으로 꺼져 있기 때문으로 보인다. 사용자 데이터 보존 정책과는 맞지만, 완전 제거를 원하는 사용자를 위해 문서에 안내가 필요하다.
- 테스트 전후 C: 여유 공간 차이 −2.5 MB(테스트 데이터·WebView2 캐시).
- 끝난 뒤 `agentdock` 프로세스 0개.

## 15. 정리 (테스트 파일 삭제)

결과를 이 문서에 기록한 뒤, 사용자 요청에 따라 이 PC에 만든 테스트 파일을 삭제했다. 삭제 대상과 확보한 공간은 아래 표에 기록한다. 스크린샷(§11, §13)도 함께 삭제되므로 이 문서의 기록만 남는다.

| 삭제 대상 | 만든 시점 | 크기 | 결과 |
|---|---|---|---|
| `C:\Users\09042\AgentDockE2E` (CI exe·설치 파일, 저장소 사본, 테스트 데이터 폴더 5개, 스크린샷) | 2026-11-06 21:12 (테스트 시작) | 36.3 MB | 삭제됨 |
| `%LOCALAPPDATA%\dev.agentdock.app` (테스트 GUI가 만든 WebView2 프로필) | 2026-11-06 21:12 (테스트 GUI 첫 실행; 이전에는 없었음) | 68.7 MB | 삭제됨 |

삭제 전 `agentdock` 프로세스 0개를 확인했다. 삭제 후 C: 여유 공간은 136.7 GB(98.4 MB 회수, 측정 오차 포함). Git은 사용자 결정에 따라 남겨 두었고, Python은 §13에서 이미 삭제했다.
