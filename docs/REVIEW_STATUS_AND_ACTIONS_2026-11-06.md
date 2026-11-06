# AgentDock 진행 상황 및 종합 검토

- 검토일: 2026-11-06
- 기준 커밋: `72cc511` (`up2`), 검토 시작 시 작업 트리 변경 없음
- 검토 범위: `docs/`의 기존 Markdown 6개, `README.md`, `PRDV1.md`, Rust 코어·저장소·RPC·어댑터, 주요 React 상태/화면 코드와 테스트
- 이번 작업: 검토 및 후속 작업 문서 작성. 제품 소스는 수정하지 않음.
- 판정 구분: **재현 확인**, **정적 검토**, **기존 문서의 결과**, **이번에 미검증**을 구분한다. 모든 UI 경로와 외부 CLI를 실사용한 전수 검사는 아니다.

## 1. 현재 진행 상황

Phase 0–5의 주요 구현이 존재하며, 단순 MVP 골격을 넘어 Supervisor·에이전트·학습·Worktree 기능까지 확장된 상태다. 다만 최신 코드의 Windows GUI 검증과 아래 정확성 문제 해결이 남아 있으므로, 전체 완료 또는 배포 준비 완료로 판단하기는 이르다.

| 영역 | 구현 및 근거 | 진행 판단 / 남은 검증 |
|---|---|---|
| Phase 0 기반 | Tauri/React, SQLite, 이벤트 스키마, IPC | 구현됨. 현재 Linux headless 코어 검증 통과; 최신 Windows GUI 빌드 미검증 |
| Phase 1 터미널 | PTY/pipe, 출력 버퍼, 상태 엔진, 종료 코드, 터미널 재연결 | 구현됨. PowerShell/CMD/ConPTY 실동작은 기존 Round 1–2 기록이며 이번 실행에는 포함되지 않음 |
| Phase 2 프로젝트/WSL/자원 | 프로젝트 등록, WSL 실행, CPU/RAM, 세션 분류 | 구현됨. Windows에서 WSL 내부 프로세스별 자원 수집은 별도 어댑터가 필요하다고 UI에 명시됨 |
| Phase 3 AI 연동 | Claude hooks, Codex JSONL, 서브에이전트, 계획/타임라인 | 구현됨. Claude 실연동은 과거 기록; 실제 Codex CLI 검증은 미완료. 생명주기/재연결 결함 발견 |
| Phase 4 학습 | JSONL/CSV/TensorBoard, 진행률, 지표, ETA | 구현됨. Linux 파일 추적 테스트 통과. 실제 PyTorch/TF2 writer 및 최신 GUI 그래프 검증은 남음 |
| Phase 5 작업 공간 | Worktree 생성·조회·안전 제거, 충돌 경고, 로그 내보내기/삭제 | 구현됨. Linux Worktree 통합 테스트 통과. 관찰 세션의 프로젝트별 로그 누락 발견 |
| Supervisor/알림 | GUI와 분리된 프로세스, 인증 RPC, 재연결, 저장 알림 | 구현됨. 동시 Supervisor 시작과 느린 RPC 소비자에 대한 보호 보완 필요 |

완료율을 숫자로 산정하지 않았다. 기능의 존재, 테스트 통과, 대상 플랫폼의 인수 검증은 서로 다른 완료 기준이다.

## 2. 기존 수정 요청 4건 확인

[`IMPLEMENTATION_FIX_PROMPT.md`](IMPLEMENTATION_FIX_PROMPT.md)의 요청은 이미 Round 4에 반영되어 있다. 이 파일을 그대로 다음 작업 요청으로 사용하면 완료된 수정이 다시 요청될 수 있다.

| 기존 요청 | 현재 근거 | 판단 |
|---|---|---|
| 이벤트 payload 마스킹 | `security::mask_json`, `dispatch`, `insert_event`, `row_to_event`; 저장/조회/내보내기 회귀 테스트 | 반영됨, 이번 테스트 통과 |
| Unix 인증 파일 권한 | `ensure_private_dir`, `create_runtime_tmp`, `write_runtime`; 디렉터리 0700, 파일 0600 | 반영됨, 이번 Unix 테스트 통과 |
| 무시된 이벤트의 progress/exit_code 변경 방지 | StateEngine의 적용 순서 변경, metadata의 `latest` 구분 | 기존 재현 사례는 해결됨. 아래 R-02/R-03은 추가 경계 조건 |
| 지연 시작에 의한 observed 세션 재시작 방지 | `restart_if_resumed`, `lifecycle_started_at`, 복원 테스트 | 기존 재현 사례는 해결됨. 이전 생명주기의 metadata 처리에는 추가 문제 존재 |

기존 보안 제한도 여전히 유효하다. 과거 SQLite/WAL/백업의 원문 비밀정보가 자동 정리되는 것은 아니며, 패턴이나 민감 키로 인식되지 않는 자유 텍스트는 마스킹되지 않을 수 있다. 이번 검토에서 기존 데이터를 변경하거나 삭제하지 않았다.

## 3. 우선 수정할 문제

우선순위 P1은 상태·데이터 신뢰성 또는 세션 소유권에 영향을 주는 문제, P2는 부하 안정성 및 검증/문서 보완이다. 아래 R-01–R-04는 현재 빌드의 공개 Rust API를 호출하는 임시 재현 프로그램으로 실제 결과를 확인했다. 임시 프로그램은 `/tmp`에서 실행했고, DB는 메모리 DB를 사용했다.

### R-01 · P1 · 관찰 세션 이벤트가 프로젝트 로그에서 누락됨 — 재현 확인

- 위치: `src-tauri/src/core/session.rs:646,806`, `src-tauri/src/adapters/claude.rs`의 `parse_hook`, `src-tauri/src/storage/mod.rs:230,466,485`
- 원인: Claude 이벤트는 `project_id=null`로 생성된다. `dispatch`는 먼저 이벤트를 저장하고, 이후 `ensure_observed`가 cwd로 프로젝트를 찾아 **세션 스냅샷에만** 연결한다. 이벤트의 `project_id`는 보완되지 않는다.
- 재현: 프로젝트 resolver가 `project-review`를 반환하도록 설정하고 `project_id=null`, `payload.cwd=/tmp`인 `session.started`를 전달한다. 스냅샷은 `Some("project-review")`지만 `list_events(None, Some("project-review"), 100)` 결과는 **0건**이다.
- 영향: 프로젝트 화면에는 세션이 속해 있어도 프로젝트별 이벤트 조회·내보내기에 빠지고, 프로젝트 로그 삭제로도 해당 이벤트가 지워지지 않는다. 전이 기록은 세션 연결로 삭제될 수 있어 삭제 범위도 달라진다.
- 수정 방향: 명시적 프로젝트 ID의 우선순위를 유지하면서 저장 전에 프로젝트 귀속을 확정하거나, 조회·내보내기·삭제 모두에 일관된 세션 귀속 정책을 적용한다. 과거 null 이벤트의 취급도 정한다. 단순히 snapshot 필드만 수정해서는 해결되지 않는다.
- 완료 조건:
  - 일반 프로젝트 및 외부 linked worktree의 Claude hook 이벤트가 프로젝트별 조회/내보내기에 포함된다.
  - 같은 프로젝트 로그 삭제가 해당 이벤트와 전이 기록을 일관되게 삭제하고 다른 프로젝트 기록은 보존한다.
  - 명시적 project_id, null project_id, 등록되지 않은 cwd와 기존 DB 기록에 대한 정책을 테스트한다.

### R-02 · P1 · 이전 생명주기 이벤트가 현재 서브에이전트 정보를 변경함 — 재현 확인

- 위치: `src-tauri/src/core/session.rs:833`, `src-tauri/src/core/meta.rs:124–180`
- 원인: `Freshness::PreviousLifecycle`도 `latest=false`로만 전달된다. `meta::apply`는 `latest=false`에서도 서브에이전트 시작/종료와 도구 횟수를 반영한다. 동일 생명주기의 순서 역전과 이전 생명주기의 이벤트가 구분되지 않는다.
- 재현 순서: `session.started(t=1)` → `session.completed(t=10)` → `session.started(t=20)` → 뒤늦은 `agent.subagent.started(t=5, agent_id=old-agent)`.
- 실제 결과: 엔진은 `Ignored("... predates the current lifecycle ...")`를 반환하지만 스냅샷에는 `old-agent`, **state=RUNNING**이 추가된다.
- 영향: 현재 실행에 속하지 않는 에이전트가 실행 중으로 보일 수 있으며, 이전 도구 이벤트가 현재 집계에도 영향을 줄 수 있다.
- 수정 방향: `PreviousLifecycle`은 저장 이력으로만 남기고 현재 lifecycle metadata에는 적용하지 않는다. 동일 lifecycle의 stale 이벤트를 허용하는 규칙은 별도로 유지한다. 재시작 시 plan/서브에이전트/도구 횟수/학습 이력을 초기화할지 누적할지도 명시한다.
- 완료 조건: 이전 lifecycle의 subagent start/stop 및 tool completed를 보내도 현재 스냅샷이 바뀌지 않는다. 동일 lifecycle의 순서 역전, 종료 후 지연 start, stop-before-start도 별도로 검증한다.

### R-03 · P1 · 저장된 세션을 복원한 뒤 진행률이 사라짐 — 재현 확인

- 위치: `src-tauri/src/core/state.rs:177,213`, `src-tauri/src/core/session.rs:623,738`
- 원인: 엔진 `restore`는 저장된 progress와 마지막 적용 이벤트 시각을 복원하지 않는다. `merged`는 스냅샷의 진행률을 엔진의 `None`으로 덮어쓴다. 저장된 live 세션은 `register`로 초기화되는 경로도 있다.
- 재현 순서: `training.progress(progress=0.8)` → `session.completed` → 동일 DB로 새 SessionManager 생성 → 같은 세션에 `agent.message` 전달.
- 실제 결과: 재생성 전 progress는 **Some(0.8)**, 이후 **None**이다. 단순 조회만으로 소실된다고 확인한 것은 아니며, 이벤트가 들어와 저장 세션이 메모리에 복원되는 경로에서 재현했다.
- 영향: 완료된 작업의 마지막 진행률이 사라진다. 마지막 적용 시각의 유실은 재시작 후 stale 판정을 약화시키는 별도의 위험이므로 함께 테스트해야 한다.
- 수정 방향: 복원 전용 상태 구조에 progress, 마지막 적용 이벤트 시각, lifecycle 기준을 포함한다. metadata의 `last_event_at`을 그대로 쓸 수 있는지도 의미를 검토한다.
- 완료 조건: 실제 파일 DB를 닫았다 다시 연 후 정보성·stale·중복 이벤트를 전달해도 기존 진행률과 상태가 유지된다. 기존 스냅샷에 신규 필드가 없을 때의 호환 동작도 검증한다.

### R-04 · P1 · 관찰 세션 재연결 후 RUNNING이지만 live=false — 재현 확인

- 위치: `src-tauri/src/storage/mod.rs:339`, `src-tauri/src/core/session.rs:738,770,1510`
- 원인: 재시작 처리에서 비종료 세션은 DISCONNECTED/live=false가 된다. 이후 새로운 활동 이벤트는 상태를 RUNNING으로 바꾸지만 live를 복구하지 않는다. `restart_if_resumed`는 기존 상태가 terminal일 때만 동작하므로 DISCONNECTED 복구를 처리하지 못한다.
- 재현 순서: 관찰 세션 시작 → `mark_orphans_disconnected()` → 동일 DB로 새 SessionManager 생성 → 새 `task.started` 수신.
- 실제 결과: **state=Running, live=false**.
- 영향: 실행 중 표시와 live 기반 필터·알림·`active_observed_count`가 불일치한다. 다른 busy 조건이 없으면 Supervisor idle 종료 판단에서도 해당 관찰 세션이 제외될 수 있다.
- 수정 방향: 새롭고 유효한 observed 활동 수신에 대한 연결 복구 규칙을 추가한다. 종료 세션과 stale 이벤트는 되살리지 않고, managed 프로세스의 재부착 불가 정책과도 구분한다.
- 완료 조건: 실제 AppCore 재시작 후 현재 시각의 hook 수신으로 observed 세션의 state/live/active count가 함께 복구된다. 종료 세션과 오래된 이벤트에는 복구가 발생하지 않는다.

### R-05 · P1 · Supervisor 단일 인스턴스 보장이 원자적이지 않음 — 정적 검토

- 위치: `src-tauri/src/supervisor.rs:31–96`
- 근거: `runtime_alive` 확인 → DB 초기화 → 임의 포트 bind → runtime 파일 작성 사이에 프로세스 간 배타 잠금이 없다. 두 프로세스가 동시에 시작하면 둘 다 최초 확인을 통과할 여지가 있다. runtime 파일의 원자적 rename은 실행 권한의 배타 확보와 다르다.
- 영향 예상: 두 Supervisor가 같은 DB를 사용하거나 뒤늦게 시작한 코어가 기존 세션을 orphan으로 처리할 수 있다. 동시 실행 장애 자체는 이번에 재현하지 않았다.
- 수정 방향: **DB 초기화 전에** 데이터 디렉터리별 OS 파일 잠금/Windows mutex 등으로 소유권을 확보하고 프로세스 수명 동안 유지한다. 재시작 후 stale lock 처리를 포함한다.
- 완료 조건: 같은 데이터 디렉터리로 여러 프로세스를 동시에 시작해 하나만 코어를 초기화하고, runtime 정보·세션 소유권이 유지되는지 Windows와 headless 환경에서 검증한다. 기존의 순차적인 두 번째 실행 테스트와 구분한다.

### R-06 · P2 · RPC 입력 및 큐 한계 보완 — 정적 검토

- 위치: `src-tauri/src/rpc/server.rs:66,79,84,128,158,220`
- 근거:
  - 인증 전/후 `lines().next_line()`에 프레임 길이 제한이 없고 인증 대기 시간 제한도 없다.
  - 송신은 unbounded channel이고 일반 이벤트/응답은 출력 바이트 예산에 포함되지 않는다.
  - `queued`는 output 전송 때만 증가하지만 writer는 모든 메시지 길이를 차감한다. 일반 메시지가 섞이면 실제 output 적체보다 카운터가 작아질 수 있다.
  - 일반 RPC 요청마다 task를 생성하며 연결별 동시 요청 제한은 보이지 않는다.
- 영향 예상: 느린 소비자, 큰 프레임, 과도한 요청에서 메모리/작업 수 증가 가능. 인증 토큰 노출이나 원격 침해를 확인했다는 의미는 아니다.
- 수정 방향: 프레임 상한, 인증 timeout, bounded queue/backpressure, 동시 요청 제한을 도입하고 메시지별 정확한 output 바이트 회계를 적용한다. 복구가 필요한 경우 resync/re-attach 정책을 유지한다.
- 완료 조건: 인증하지 않는 연결, 큰 무개행 프레임, 일반 이벤트와 output 혼합 스트림, 읽지 않는 클라이언트에 대한 자원 상한·연결 정리·정상 클라이언트 응답성을 검증한다.

## 4. 문서 수정 및 추가 권장사항

| 대상 | 수정/추가 내용 | 완료 기준 |
|---|---|---|
| `README.md` | 현재 `Status (Windows 11, tested)`가 뒤에 추가된 모든 기능에 대한 최신 검증으로 읽히지 않게 플랫폼/라운드별 상태를 표시 | 구현됨 / Windows 검증됨 / headless만 검증됨이 구분됨 |
| `IMPLEMENTATION_FIX_PROMPT.md` | 상단에 Round 4 반영 완료 표시, 완료 근거와 본 검토 문서 연결 | 기존 4건을 미완료 작업으로 오인하지 않음 |
| `ARCHITECTURE.md` | R-02–R-05 해결 후 lifecycle 복원/재연결/단일 인스턴스 규칙을 실제 코드에 맞춤 | 정상 흐름뿐 아니라 지연 이벤트·동시 시작·재시작 정책을 설명 |
| `EVENT_SCHEMA.md` | `agent.* → RUNNING`을 실제 처리 타입 목록으로 좁힘. `agent.message`, `agent.plan`, subagent 이벤트 등은 모두 같은 상태 전이가 아님. 이미 구현된 waiting/completed 타입의 `proposed` 표현 정리 | 엔진 switch와 표가 일치하고 terminal sticky/lifecycle 예외를 정확히 구분 |
| `EVENT_SCHEMA.md` | 이벤트 project_id 귀속 및 snapshot과의 관계 추가 | 프로젝트 조회/내보내기/삭제 계약이 R-01 수정과 일치 |
| `SECURITY.md` | `no outbound network traffic`의 주체를 AgentDock 자체로 한정; 사용자가 실행한 shell/AI 프로세스의 네트워크까지 막는다는 의미가 아님을 명시 | 보장 범위가 명확함. RPC 자원 제한은 구현 후에만 보장으로 기록 |
| `TEST_PLAN.md` | 최신 요약 표를 상단에 추가하고 Round 1–4는 이력으로 유지. TC-08에 lifecycle 경계, 재연결, RPC 과부하를 연결 | 과거 PASS와 현재 실행 결과/미실행이 분리됨 |
| 신규 `docs/RELEASE_CHECKLIST.md` | Windows 기본 feature 빌드, GUI E2E, tray, toast, installer, 실제 CLI, 성능 측정 게이트 | 각 항목에 커밋·환경·명령·증거·결과·미완료 사유 기록 |
| CI 구성 및 테스트 운영 문서 | Linux headless와 Windows GUI/전용 테스트를 별도 job으로 구성 | Windows 전용 테스트가 Linux에서 0개 실행된 것을 전체 검증으로 집계하지 않음 |

문서의 플랫폼 제한은 기능 미구현과 구분해서 유지한다. Linux/macOS GUI, Windows에서 WSL 내부 Git 경로, 실제 Codex CLI 및 PyTorch/TF2 writer는 현재 문서에 적힌 검증 공백을 그대로 남겨야 한다. 외부 제품의 최신 API/버전 호환성을 이번 검토에서 확인한 것은 아니다.

## 5. 이번에 실행한 검증

환경: WSL2 Linux `6.18.54.1-microsoft-standard-WSL2`, `rustc 1.99.1 (58cf8f9c3 2026-10-13)`.

| 검사 | 이번 결과 |
|---|---|
| `cd src-tauri && cargo test --no-default-features` | **PASS 72개**: unit 59 + event_integrity 4 + schema 3 + training_log 4 + workspace 2 |
| `cd src-tauri && cargo fmt --check` | PASS |
| `cd src-tauri && cargo clippy --no-default-features --all-targets` | PASS, 경고 없음 |
| 임시 Rust 재현 프로그램 | R-01–R-04의 문제 동작 확인. 정상 동작을 검증한 PASS 테스트로 집계하지 않음 |
| `npm test && npm run build` | `npm: command not found`로 실행 불가; build는 앞 명령 실패로 시작되지 않음 |
| Windows 전용 Rust 테스트 | Linux에서 해당 test binary들은 **0개 실행**. Windows 검증 PASS가 아님 |
| Windows GUI 빌드/GUI E2E/tray/toast/installer | 이번 미실행 |
| 실제 Claude/Codex/PyTorch/TF2 연동 | 이번 미실행 |
| 이벤트 표시 p95 ≤ 1초, 앱 자체 메모리 | 이번 미측정; 별도 부하/지연 측정 필요 |

재현 프로그램은 현재 `libagentdock_lib.rlib`에 링크하여 `SessionManager`, `StorageManager`, `AgentDockEvent`의 공개 API를 호출했다. DB 재사용 검사는 메모리 DB를 공유한 manager 재생성으로 수행했다. 실제 OS 프로세스 재시작과 파일 DB 재개방까지 검증한 것으로 확대 해석하지 않는다. 후속 수정에서는 위 완료 조건을 정식 통합 테스트로 추가해야 한다.

기존 72개 테스트가 통과해도 R-01–R-04는 존재한다. 기존 테스트가 틀렸다는 뜻이 아니라, 프로젝트 로그 연결과 lifecycle metadata/복원 경계 조건이 아직 충분히 검증되지 않았다는 뜻이다.

## 6. 권장 작업 순서

1. R-01–R-04를 각각 회귀 테스트로 고정하고 상태/저장 일관성을 수정한다. 특히 R-03/R-04는 실제 AppCore 재시작도 포함한다.
2. R-05의 Supervisor 소유권 보호를 추가하고 동시 시작을 검증한다.
3. R-06의 RPC 자원 제한과 느린 소비자 복구를 검증한다.
4. 기존 완료 프롬프트와 현재 상태 문서를 갱신하고, Linux/Windows CI 및 배포 체크리스트를 만든다.
5. 최신 커밋으로 Windows GUI·실제 연동·성능 측정을 마친 뒤 배포 여부를 판단한다.

이 목록은 후속 구현을 위한 제안이다. 이번 변경에는 이 문서만 포함되며 위 결함을 수정 완료한 것은 아니다.

## 7. 처리 결과 (Round 5, 2026-11-06)

위 1–4번 권장 작업을 수행했다. 상세 결과는 [TEST_PLAN.md](TEST_PLAN.md) Round 5, 동작 규칙은 [ARCHITECTURE.md](ARCHITECTURE.md)·[EVENT_SCHEMA.md](EVENT_SCHEMA.md)에 반영했다. 환경은 §5와 같은 WSL2 Linux이며 Windows/Node.js는 여전히 없다.

| 항목 | 처리 | 검증 (Linux headless) | 남은 것 |
|---|---|---|---|
| R-01 | 저장 전 프로젝트 귀속(`attribute_project`), 조회·내보내기·삭제 공통 필터(`EVENT_FILTER`)로 과거 null 행도 세션 기준 귀속 | `r01_*` (실제 git 외부 linked worktree 포함) PASS | Windows 경로·WSL 내부 경로 미검증 |
| R-02 | 이전 lifecycle 이벤트는 metadata 미적용, 재시작 시 실행 단위 metadata 초기화, stop-before-start·종료 후 start 처리 | `r02_*`, `meta::tests` PASS | — |
| R-03 | `RestoredState`(progress, `last_applied_event_at`, lifecycle 기준) 복원, 저장된 모든 스냅샷 복원 | 파일 DB 재개방 `r03_*` PASS, 구 스냅샷 호환 PASS | — |
| R-04 | DISCONNECTED observed 세션은 현재 이벤트로 비종료 상태가 되면 live 동시 복구 | 실제 `AppCore` 재시작 `r04_*` PASS | GUI 표시 미검증 |
| R-05 | 코어 초기화 전 `supervisor.lock` OS 파일 잠금, 프로세스 수명 동안 유지 | 동시 4개 시작·실행 중 추가 시작·kill 후 재시작 PASS | **Windows(`LockFileEx`) 미검증** |
| R-06 | 프레임 상한, 인증 timeout, bounded queue + 정확한 바이트 회계, 동시 요청 32, 종료 시 flush 상한 | `rpc_limits_tests` 4개, `Outbox`/frame 단위 테스트 PASS | Windows·GUI 부하 미검증 |
| §4 문서 | README 플랫폼/라운드 상태표, FIX_PROMPT 완료 표시, ARCHITECTURE/EVENT_SCHEMA/SECURITY/TEST_PLAN 갱신, `RELEASE_CHECKLIST.md`, `.github/workflows/ci.yml`(linux-headless / windows-gui 분리) | 문서 | CI는 아직 한 번도 실행되지 않음 |

수정 전 소스로 되돌려 실행했을 때 신규 `review_regression_tests` 6개 전부, 동시 시작 테스트(3/3), 인증 timeout·프레임 상한 테스트가 실패했다. 테스트 합계는 72 → 89개 (모두 PASS).

§6의 5번(최신 커밋으로 Windows GUI·실제 연동·성능 측정)은 수행하지 못했다. 배포 판단은 [RELEASE_CHECKLIST.md](RELEASE_CHECKLIST.md) 기준으로 **NO-GO** 상태다.
