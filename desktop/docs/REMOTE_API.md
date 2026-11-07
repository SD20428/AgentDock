# AgentDock 원격 API v1 (컴퓨터 ↔ 핸드폰)

상태: 2026-11-08 컴퓨터 측 구현(`desktop/src-tauri/src/remote/`). **아직 빌드·테스트·실제 기기 검증 전입니다** — [TEST_PLAN Round 9](TEST_PLAN.md) 참고. 모바일 설계 초안은 [../../mobile/docs/REMOTE_CONNECTION.md](../../mobile/docs/REMOTE_CONNECTION.md).

## 1. 연결

- 컴퓨터 설정 → **핸드폰 연결**에서 켭니다. Supervisor 안에서 별도 포트(기본 `47821`)로 **HTTPS**만 받습니다. 로컬 RPC 포트·관리 토큰과는 무관합니다.
- 인증서는 컴퓨터마다 처음 켤 때 만드는 자체 서명 인증서입니다. 클라이언트는 공개 CA 검증 대신 **QR의 SHA-256 지문(`fp`)과 서버 인증서 DER의 SHA-256이 같은지**를 확인해야 합니다(인증서 고정). 호스트 이름 검증은 하지 않습니다. 지문이 다르면 연결하지 마세요.
- 지원 범위: 같은 네트워크(LAN)와 사설 네트워크(예: Tailscale) 주소. 인터넷 중계는 아직 없습니다.

### 등록 QR (`payload`, JSON 문자열)

```json
{"app":"agentdock","v":1,"hosts":["192.168.0.10","100.64.0.10"],"port":47821,
 "fp":"<sha256 hex of cert DER>","code":"ABCD-EF23","exp":"2026-11-08T12:05:00+09:00"}
```

`hosts`를 순서대로 시도합니다. 코드는 한 번만 쓸 수 있고 `exp`(기본 5분)에 만료되며, 틀린 코드가 5번 들어오면 대기 중인 코드가 무효가 됩니다. Supervisor가 재시작되면 코드는 사라집니다.

### 등록

`POST /v1/pair` (인증 없음, 주소당 분당 10회)

```json
{"code":"ABCD-EF23","device_name":"내 폰","platform":"android"}
```

`201` → `data`: `device_id`, `token`(**한 번만 반환**, 플랫폼 보안 저장소에 보관), `permission`(`read`|`operate`), `project_scope`(`all`|`selected`), `project_ids`, `computer`.

이후 모든 요청: `Authorization: Bearer <token>`. 컴퓨터에는 비밀값의 SHA-256만 저장됩니다. 연결 취소된 기기는 다음 요청부터 `401 device_revoked`.

## 2. 공통

- 요청·응답 JSON(UTF-8). POST는 `Content-Type: application/json`, 본문 최대 64 KiB.
- 성공: `{"api_version":1,"data":{…}}` · 오류: `{"api_version":1,"error":{"code","message"}}`. 응답 헤더 `agentdock-api: 1`.
- 기기별 한도: 조회 분당 240, 쓰기 분당 30(설정 가능) → `429 rate_limited`.
- 권한 밖 프로젝트·작업·실행은 존재 여부를 숨기고 `404 not_found`.

| code | HTTP | 의미 |
|---|---|---|
| `unauthorized` / `device_revoked` | 401 | 인증 실패 / 취소된 기기 |
| `forbidden` | 403 | 조회 전용 기기의 쓰기 |
| `pairing_invalid` | 403 | 잘못되었거나 만료된 등록 코드 |
| `not_found` | 404 | 없음 또는 권한 밖 |
| `bad_request` | 400/415 | 필드 누락·형식 오류 |
| `payload_too_large` | 413 | 64 KiB 초과 |
| `request_id_conflict` | 409 | 같은 `request_id`에 다른 내용 |
| `request_in_progress` | 409 | 같은 요청 처리 중 |
| `stale_state` | 409 | `expected_run_id`가 현재 실행과 다름 (`error.current` 포함) |
| `already_handled` | 409 | 이미 승인·답변·종료됨 |
| `rejected` | 422 | 오케스트레이터가 거절 (메시지 참고) |
| `rate_limited` | 429 | 한도 초과 |

## 3. 조회

| 요청 | 내용 |
|---|---|
| `GET /v1/hello` | 인증 없음. 앱·API 버전 |
| `GET /v1/status` | 컴퓨터(이름·OS·버전·실행 중 세션·`server_time`), 내 기기 권한, 허용된 프로젝트 요약(관리 AI, 실행 중, 상태별 작업 수, 열린 질문, 승인 대기), `cursor` |
| `GET /v1/projects/{id}?full=1` | 프로젝트 스냅샷(기본: 작업당 최근 시도 5개·관리 AI 턴 30개와 실행 중인 실행, 생략 수 `omitted_runs`; `full=1`이면 전체): 설정·정책, 배치(관리 AI/작업자), 작업(`version.current_run_id`), 실행(AI 보고 `ai_report`와 AgentDock 수집 `collected` 분리, 질문), inbox, `cursor` |
| `GET /v1/tasks/{id}` | 작업과 모든 실행 시도 |
| `GET /v1/runs/{id}/log?limit=50&before=<ts>&tail=1` | 실행 세션 이벤트(마스킹, ≤100, `before`로 이전 구간), `tail=1`이면 출력 끝 4000자(보존되지 않았으면 `available:false`) |
| `GET /v1/events?cursor=<c>&wait=25` | 변경 알림 long poll(최대 25초) |
| `GET /v1/requests/{request_id}` | 내가 보낸 쓰기 요청의 처리 결과 |

### 변경 알림(`/v1/events`)

1. 스냅샷(`status`/`projects/{id}`)의 `cursor`를 받습니다(스냅샷을 만들기 **전** 시점의 커서).
2. `GET /v1/events?cursor=…` → `{"cursor","resync","items":[{"seq","at","kind","project_id","id","state"}]}`.
   `kind`: `project`(작업·실행·inbox 변경) · `session`(세션 상태) · `support`(AI 지원 진단) · `resync` ·
   `offline`(`state`: `shutdown` = Supervisor 종료, `remote_off` = 원격 연결 꺼짐, `restart` = 주소·포트 변경으로 재시작).
3. 알림에는 내용이 없습니다. 해당 프로젝트 스냅샷을 다시 받으세요. 받은 `cursor`로 다음 요청을 이어갑니다. 변화가 없으면 25초 뒤 빈 `items`.
4. `resync: true`(Supervisor 재시작, 보존 범위 2000건 초과, 서버 내부 누락) → 스냅샷부터 다시 받습니다.

### 연결 상태 판단

| 관찰 | 의미 | 표시 예 |
|---|---|---|
| `offline` 알림 수신 | 컴퓨터가 의도적으로 종료·원격 끔 | "컴퓨터 꺼짐 / 원격 꺼짐" |
| 응답 없음·연결 실패·시간 초과 | 네트워크 단절, 절전, 비정상 종료 — 구분 불가 | "연결 안 됨 (마지막 응답 시각)" |
| `401 device_revoked` | 등록 취소 | "다시 등록 필요" |

`/v1/status`의 `server_time`과 마지막 성공 응답 시각을 함께 표시하세요. 컴퓨터 원격 부팅(절전 해제)은 지원하지 않습니다.

## 4. 쓰기 (`operate` 권한)

모든 쓰기 본문에 `request_id`(8–100자, `[A-Za-z0-9_-]`, UUID 권장)가 필요합니다.

- 같은 기기 + 같은 `request_id` + 같은 내용 → 저장된 결과를 그대로 반환(재실행 없음). 응답 유실·이중 탭 시 같은 ID로 다시 보내거나 `GET /v1/requests/{id}`로 확인하세요.
- 같은 ID에 다른 내용 → `409 request_id_conflict`.
- 기록은 효과 **전에** 저장됩니다. 처리 중 컴퓨터가 재시작되면 `status: "unknown"`(HTTP 202)이 되고 **다시 실행하지 않습니다** — 작업 상태를 조회해 판단하세요.
- 응답 `data`: `request_id`, `status`(`completed`|`rejected`|`unknown`), `accepted`, `result`, `error`, `message`. `completed`는 **접수·처리**를 뜻하며 실행 성공이나 목표 달성이 아닙니다. 실제 진행은 작업·실행 상태로 확인합니다.
- 오프라인 중 요청을 저장했다가 자동으로 보내지 마세요.

| 요청 | 본문 | 비고 |
|---|---|---|
| `POST /v1/projects/{id}/messages` | `text`, `acceptance?`, `constraints?` | 관리 AI inbox에 목표·메시지 전달 |
| `POST /v1/projects/{id}/tasks` | `title`, `instructions`, `placement_id`(배치된 작업자), `acceptance?`, `constraints?`, `parent_task_id?`, `depends_on?`, `isolation?` | 작업 생성 → 기존 오케스트레이터가 실행 |
| `POST /v1/tasks/{id}/approve` | — | 승인 대기 작업만 (`already_handled`) |
| `POST /v1/tasks/{id}/cancel` | `expected_run_id`(조회한 `current_run_id`, 없으면 `null`), `reason?` | 상태 버전 검사 |
| `POST /v1/tasks/{id}/retry` | `expected_run_id` | 새 실행 시도. 상태 버전 검사 |
| `POST /v1/runs/{id}/answer` | `question_id`, `answer` | 이미 답한 질문은 `already_handled` |
| `POST /v1/projects/{id}/manager/stop` | — | 실행 중인 관리 AI 턴 중지 |

첫 범위에서 제외: 임의 셸 명령, DB 수정, Git 쓰기(commit·merge·push), 세션 입력, 관찰 전용 세션 제어, AI 지원 조치 실행, 백그라운드 푸시.

## 5. 감사

기기 등록·실패, 연결 취소·권한 변경, 인증 실패, 모든 쓰기 요청(행동·대상·request_id·결과)이 컴퓨터에 남습니다. 토큰·비밀값·메시지 본문은 남기지 않습니다. 기본 90일 보존.
