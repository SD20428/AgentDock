> **상태: 완료 (Round 4 반영됨)** — 아래 4건은 이미 수정되었고 회귀 테스트가 있다
> (근거: [TEST_PLAN.md](TEST_PLAN.md) Round 4, `event_integrity_tests`, `paths::tests`, `state::tests`, `meta::tests`).
> 이 파일을 새 작업 요청으로 다시 사용하지 말 것. 이후 검토와 남은 작업은
> [REVIEW_STATUS_AND_ACTIONS_2026-11-06.md](REVIEW_STATUS_AND_ACTIONS_2026-11-06.md)를 참고 (R-01–R-06은 Round 5에서 처리).

# 구현 검토 후 수정 작업 프롬프트

이 저장소의 docs/*.md와 실제 구현을 확인하고, 아래 검토 결과를 재검증한 뒤 확인된 문제를 수정해줘. 계획 제시에서 멈추지 말고 구현, 회귀 테스트, 문서 갱신까지 완료해줘.

## 1. 이벤트 저장 전 비밀정보 마스킹

- src-tauri/src/core/session.rs의 dispatch와 storage/mod.rs의 insert_event 경로를 확인해줘.
- 외부 ingest_event, Training JSONL을 포함한 모든 이벤트 저장 경로에서 payload의 비밀정보가 노출되지 않도록 공통 처리를 적용해줘.
- 중첩 객체와 배열의 문자열, password/token/api_key 등 민감 키의 값을 처리하되 숫자·불리언·null과 이벤트 스키마는 유지해줘.
- SQLite, 이벤트 조회, JSONL 내보내기에 원문 비밀정보가 남지 않는지 테스트해줘.
- 기존 저장 데이터에 대한 처리 범위와 한계를 명시해줘. 기존 데이터를 임의로 삭제하지 마.

## 2. Unix Supervisor 인증 파일 권한 제한

- src-tauri/src/paths.rs의 write_runtime을 수정해줘.
- AgentDock 전용 데이터 디렉터리는 0700, 토큰을 포함한 임시 파일과 supervisor.json은 0600을 보장해줘.
- 파일 생성 순간부터 권한이 제한되도록 하고, 기존 파일·디렉터리와 원자적 교체도 고려해줘.
- 상위 디렉터리 권한은 변경하지 말고 Windows 동작을 유지해줘.
- Unix에서 실제 파일 권한을 검증하는 회귀 테스트를 추가해줘.

## 3. 무시된 이벤트의 상태 부수효과 방지

- src-tauri/src/core/state.rs에서 stale 이벤트와 종료 상태 검사를 하기 전에 progress 또는 exit_code가 변경되는 문제를 수정해줘.
- 무시된 이벤트가 상태에 부속된 진행률·종료 코드를 덮어쓰지 않게 해줘.
- 다만 training.failed 이후 실제 프로세스가 종료되는 정상 흐름에서 종료 코드를 수집해야 하는지는 기존 요구사항과 호출 경로를 검토해 명시적으로 처리해줘.
- 진행률 80% 이후 과거의 20% 이벤트, 종료 이후 지연 이벤트, 중복 이벤트를 테스트해줘.
- session.rs의 metadata 갱신에도 같은 종류의 문제가 있는지 확인하고, 최신 상태를 덮어쓰는 경우 함께 수정해줘.

## 4. 관찰 세션의 잘못된 재시작 방지

- src-tauri/src/core/session.rs에서 종료된 observed 세션에 session.started가 오면 무조건 초기화하는 로직을 수정해줘.
- 종료 이전에 생성된 지연 시작 이벤트는 세션을 되살리지 못하게 하고, 실제로 새로운 시작·재개 이벤트가 오면 정상적으로 새 생명주기를 시작하게 해줘.
- Supervisor 재시작 후 저장된 세션을 복원하는 경우에도 판단 기준이 유지되는지 확인해줘.
- 지연 시작 이벤트, 정상 재개, 중복 시작 이벤트에 대한 회귀 테스트를 추가해줘.

## 작업 원칙

- 먼저 저장소의 AGENTS.md 등 적용 지침을 확인해줘.
- 기존 사용자 변경을 보존하고 불필요한 리팩터링은 피해줘.
- 검토 결과가 실제 버그가 아니라면 근거를 설명하고 불필요한 수정은 하지 마.
- docs/SECURITY.md, EVENT_SCHEMA.md, ARCHITECTURE.md, TEST_PLAN.md 중 변경과 관련된 설명을 실제 동작에 맞춰 갱신해줘.
- cargo test --no-default-features, cargo fmt --check, cargo clippy --no-default-features --all-targets를 실행해줘.
- 프런트엔드를 변경했다면 npm test와 npm run build도 실행해줘.
- 실행하지 못한 검사와 Windows 전용 검증은 통과한 것으로 기록하지 마.
- 마지막에 변경 내용, 테스트 결과, 남은 제한사항을 간결하게 보고해줘.
