# AgentDock Remote API v1 — 컴퓨터 측 구현 요청서

작성일: 2026-11-08. **컴퓨터 앱에는 아직 구현돼 있지 않습니다.** 모바일 클라이언트(`mobile/src/api/`)가 이 계약에 맞춰 작성됐고, 같은 규칙을 따르는 목업(`mobile/src/api/mock.ts`)으로만 검증했습니다. 타입 정의의 기준 파일은 [`src/api/contract.ts`](../src/api/contract.ts)이며 필드 이름은 `desktop/src/types/index.ts`의 Task·Run·Placement와 맞췄습니다.

컴퓨터 측 요구사항: [desktop/product.md](../../desktop/product.md) D-04 ~ D-06. 이 문서는 그 요구사항을 모바일이 실제로 호출하는 형태로 구체화한 것입니다.

## 1. 공통

- 기본 경로: `https://<컴퓨터 주소>/remote/v1`. Supervisor의 로컬 RPC 포트·관리 토큰과 **분리된** 원격 계층이 제공합니다.
- 모든 요청 헤더: `AgentDock-Api-Version: 1`. 지원하지 않는 버전 → `400 unsupported_version`.
- 인증: `Authorization: Bearer <기기 토큰>`. 쿠키는 사용하지 않습니다. 토큰은 URL 쿼리에 넣지 않습니다.
- 교차 출처: 허용된 앱 출처만 CORS 허용(`Authorization`, `Content-Type`, `AgentDock-Api-Version` 헤더). 그 외 `Origin`은 거부.
- 시각: RFC 3339 UTC. ID: 불투명 문자열.
- 오류 본문: `{ "error": { "code", "message", "retryable", "retry_after_secs"? } }`. `message`에 비밀정보를 넣지 않습니다.

| code | HTTP | 의미 |
| --- | --- | --- |
| `unsupported_version` | 400 | API 버전 불일치 |
| `unauthorized` | 401 | 토큰 없음·형식 오류·만료 |
| `device_revoked` | 401 | 컴퓨터에서 기기 등록 취소됨 |
| `forbidden_project` | 403 | 해당 프로젝트 권한 없음 |
| `forbidden_scope` | 403 | 조회 전용 기기의 실행 요청 |
| `pairing_code_invalid` / `pairing_code_expired` / `pairing_closed` | 400/400/403 | 기기 등록 실패 사유 구분 |
| `remote_disabled` | 503 | 원격 연결 꺼짐 |
| `not_found` | 404 | 대상 없음 (요청 조회에서는 "받은 적 없음") |
| `not_supported` | 409 | 런타임·observed 세션 등에서 지원하지 않는 동작 |
| `stale_version` | 409 | `expected_version` 불일치 (다른 곳에서 먼저 조작) |
| `already_handled` | 409 | 이미 답변·승인됐거나 만료된 확인 요청 |
| `request_id_conflict` | 409 | 같은 `request_id`에 다른 내용 |
| `rate_limited` | 429 | 빈도 제한 |
| `payload_too_large` | 413 | 크기 제한 |
| `invalid_request` / `computer_busy` / `internal` | 400/503/500 | |

## 2. 기기 등록·인증

| 메서드 | 경로 | 인증 | 설명 |
| --- | --- | --- | --- |
| GET | `/info` | 없음 | `{api_versions, computer_id, computer_name, pairing_open, network: "lan"\|"relay"}` — 프로젝트 정보 없음 |
| POST | `/pair` | 없음 | `{code, device_name, api_version}` → `{device_id, token, token_expires_at, computer_id, computer_name, scopes, projects}` |
| DELETE | `/device` | 기기 | 이 기기 스스로 등록 취소 |
| GET | `/capabilities` | 기기 | 토큰 검증 + 기능·권한·한도 (아래) |

- 등록 코드는 컴퓨터 소유자가 설정에서 만들며 **일회용·짧은 유효 기간**(권장 10분 이하)·시도 횟수 제한을 둡니다. 성공하면 즉시 폐기합니다.
- QR 내용: `agentdock://pair?url=<URL 인코딩된 기본 주소>&code=<코드>&name=<컴퓨터 이름>`. 장기 자격증명을 넣지 않습니다.
- `scopes`: `read`(조회) / `control`(실행·제어). `projects`: `"all"` 또는 프로젝트 ID 목록. 서버가 모든 요청에서 검사합니다.
- 토큰은 컴퓨터에 해시로 저장하고, 취소 시 즉시 모든 요청을 `device_revoked`로 거부하며 이벤트 `device.revoked`를 보냅니다.

`/capabilities` 응답: `api_version`, `computer_id`, `computer_name`, `device{id,name,scopes,projects,paired_at}`, `features{goal,start_task,stop,retry,answer,approve,diff,support_diagnosis}`, `runtimes[{id,label,available,delegation,note}]`, `limits{max_log_page,max_diff_bytes,max_goal_chars,event_retention}`, `server_time`. 모바일은 `features`가 `false`인 버튼을 표시하지 않습니다.

## 3. 조회

| 메서드 | 경로 | 응답 |
| --- | --- | --- |
| GET | `/projects` | `{cursor, generated_at, projects: ProjectSummary[]}` — 기기에 허용된 프로젝트만 |
| GET | `/projects/{id}/board` | `{cursor, generated_at, project, placements, tasks, runs, attention}` |
| GET | `/runs/{id}/log?limit=&after=\|before=` | `LogPage` — `after`: 이후 줄, `before`: 이전 줄, 둘 다 없으면 마지막 페이지. `has_more_before`, `gap`(보존 범위 밖 누락), `retention` 포함 |
| GET | `/runs/{id}/result` | `{run_id, task_id, status, result, diagnosis}` — `result.collected`는 컴퓨터가 수집한 근거, 나머지는 AI 보고. 진단이 없으면 `diagnosis: null` |
| GET | `/runs/{id}/diff?path=&offset=` | `{run_id, path, text, offset, next_offset, total_bytes}` — `max_diff_bytes` 단위로 끊어서 제공 |

엔티티 공통 필드:
- `version`: 엔티티가 바뀔 때마다 증가하는 정수. 클라이언트는 같거나 큰 버전만 반영합니다.
- `controls{stop, retry, answer, reason}`: **현재 실제로 가능한** 제어. observed 세션은 모두 `false`와 이유를 보냅니다.
- `Run.session_kind`: `managed` / `observed`. `Run.parent_run_id`: 서브에이전트 실행의 부모 실행.
- `AttentionItem{id, project_id, kind: question|approval|failure|needs_input, task_id, run_id, title, text, scope, created_at, expires_at, actions, version}`.
- 진행률·예상 완료 시각 필드는 없습니다(근거 없는 값 생성 금지).
- 로그·결과·diff는 저장 전과 같은 비밀정보 마스킹을 거친 내용만 보냅니다.

## 4. 이벤트 (커서 기반 롱 폴링)

`GET /events?cursor=<커서>&wait=<초, 최대 25>` → `{events, next_cursor, reset}`

- 새 이벤트가 없으면 `wait`초까지 대기 후 빈 목록을 반환합니다.
- 이벤트는 **상태를 담은 upsert**입니다: `project.upsert`, `project.removed`, `task.upsert`, `run.upsert`, `attention.upsert`, `attention.removed{id, version}`, `request.update`, `device.revoked`. 각 이벤트에 `seq`, `at` 포함.
- 기기에 허용되지 않은 프로젝트의 이벤트는 보내지 않습니다.
- 커서가 보존 범위를 벗어나면 `reset: true` + 현재 `next_cursor` → 클라이언트가 스냅샷을 다시 받습니다.
- 스냅샷의 `cursor`는 그 스냅샷 시점의 이벤트 위치여야 합니다(스냅샷 이후 이벤트를 놓치지 않도록).

WebSocket/SSE 대신 롱 폴링을 택한 이유: 헤더 인증을 그대로 쓰고, 중계 서버·프록시 통과가 단순하며, 앱 복귀 시 재연결 로직이 커서 하나로 끝납니다. 필요하면 v1.1에서 같은 이벤트 형식으로 WebSocket을 추가합니다.

## 5. 상태 변경 요청 (멱등)

`POST /requests` 본문:

```json
{ "request_id": "<클라이언트 UUID>", "kind": "goal|start_task|stop|retry|answer|approve|deny",
  "project_id": "...", "expected_version": 3, "body": { ... } }
```

| kind | body | 컴퓨터 처리 |
| --- | --- | --- |
| `goal` | `{goal, acceptance, constraints}` | 프로젝트 관리 AI inbox에 전달 (D-01) |
| `start_task` | `{title, instructions, acceptance, constraints, placement_id, parent_task_id}` | 기존 오케스트레이터로 작업 생성·실행 |
| `stop` | `{run_id}` | 현재 실행 ID·상태 확인 후 중지 |
| `retry` | `{task_id, run_id}` | 새 실행 시도 |
| `answer` | `{attention_id, answer}` | 질문에 답변 전달 |
| `approve` / `deny` | `{attention_id}` / `{attention_id, reason}` | 승인 응답 |

응답과 `GET /requests/{request_id}`: `RequestStatus{request_id, kind, project_id, state, reason, error_code, task_id, run_id, received_at, updated_at}`.

- `state`: `accepted`(접수) → `running`(실제 실행 시작) → `completed` / `failed`, 또는 `rejected`, `unknown`(결과 확인 불가). **접수와 실행 시작, 프로세스 종료와 목표 달성을 구분**합니다.
- **멱등성**: `request_id`별로 정규화한 본문 해시와 결과를 **영속 저장**합니다(컴퓨터 재시작 후에도 유지, 최소 24시간).
  - 같은 ID + 같은 내용 → 저장된 상태를 그대로 반환(재실행 없음).
  - 같은 ID + 다른 내용 → `409 request_id_conflict`.
  - 거부된 요청도 기록해 같은 ID 재전송에 같은 결과를 줍니다.
- `GET /requests/{id}`가 `404 not_found` → 컴퓨터가 받은 적 없음. 모바일은 자동 재전송하지 않고 사용자가 확인 후 **같은 ID로** 다시 보냅니다.
- **동시 조작**: `expected_version`이 현재 엔티티 버전과 다르면 `409 stale_version`. 이미 처리됐거나 만료된 확인 요청은 `409 already_handled`. 대상 실행이 현재 실행이 아니면 거부합니다.
- 상태 변화는 `request.update` 이벤트로도 보냅니다.
- 임의 셸 명령, DB 직접 수정, Git push/merge, 파일 삭제는 v1 범위에 없습니다.

## 6. 운영 요구

- 요청 크기 제한(권장 64 KiB)과 기기별 빈도 제한, 로그 마스킹.
- 감사 이력: 기기 등록·취소, 모든 `/requests`와 처리 결과(비밀정보 제외).
- 원격 연결을 꺼도 로컬 작업·Supervisor는 계속 동작하고, 원격 계층은 `remote_disabled`를 반환하거나 응답하지 않습니다.

## 7. 컴퓨터 측 검증 체크리스트 (모바일 목업 테스트와 같은 시나리오)

`mobile/src/state/store.test.ts`의 시나리오를 실제 서버로 반복합니다: 잘못된/만료된 코드, 토큰 저장 위치, 기기 취소, 오프라인 차단, 커서 리셋 후 재동기화, 이중 탭, 응답 유실 후 상태 조회, 미수신 요청의 수동 재전송, 앱 재시작 후 재확인, 같은 ID 다른 내용, 오래된 버전 거부, 이미 처리된 승인 거부, observed 세션 중지 거부.
