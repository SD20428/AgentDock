# 모바일이 사용하는 컴퓨터 원격 API v1

기준: [desktop/docs/REMOTE_API.md](../../desktop/docs/REMOTE_API.md)와 구현 `desktop/src-tauri/src/remote/` (2026-11-08 확인). 모바일은 이 API에 맞춰 작성됐고 계약을 새로 정의하지 않습니다. 와이어 형식은 [`src/api/wire.ts`](../src/api/wire.ts), 화면용 모델 변환은 [`src/api/map.ts`](../src/api/map.ts)에 있습니다.

> 검증 범위: 모든 동작은 같은 와이어 형식·규칙을 흉내 낸 목업([`src/api/mock.ts`](../src/api/mock.ts))으로만 확인했습니다. 실제 컴퓨터와 통신해 본 적은 없습니다.

## 사용 방식

| 기능 | 호출 | 모바일 동작 |
| --- | --- | --- |
| 등록 | QR JSON(`app, v, hosts, port, fp, code, exp`) → `GET /v1/hello` → `POST /v1/pair` | `hosts`를 순서대로 시도, `exp` 지난 QR은 보내기 전에 거부, 토큰은 보안 저장소에만 |
| 인증서 | QR `fp`(인증서 DER SHA-256) 고정 | 고정할 수 있는 전송 계층이 있을 때만 연결(`src/api/transport.ts`). 브라우저는 연결하지 않음 |
| 상태 | `GET /v1/status` | 프로젝트 요약·기기 권한·커서. 질문+승인 대기+실패를 "확인 필요"로 집계 |
| 프로젝트 | `GET /v1/projects/{id}` | 작업 트리·실행·질문·inbox. 열어 본 프로젝트와 확인 필요가 있는 프로젝트만 받음(최근 8개 캐시). 기본 스냅샷은 오래된 실행 시도를 생략하므로 `omitted_runs`를 표시 (`?full=1`은 아직 사용하지 않음) |
| 변경 알림 | `GET /v1/events?cursor&wait=25` | 알림에 내용이 없으므로 바뀐 프로젝트의 스냅샷을 다시 받음. `resync`면 전체 재조회. 스냅샷 반영 후에 커서를 전진. `offline`(`shutdown`/`remote_off`/`restart`)이면 응답 없음과 구분해 "컴퓨터 종료됨/원격 꺼짐"으로 표시하고 재연결을 계속 시도 |
| 로그 | `GET /v1/runs/{id}/log?limit=50&before=<ts>&tail=1` | 실행별로 분리, 이전 구간 더 불러오기, 따라가기는 화면이 보일 때만 3초 간격 재조회, 출력 끝 4000자 |
| 결과 | 프로젝트 스냅샷의 `runs[].ai_report` / `collected` | AI 보고(주장)와 AgentDock 수집 근거를 나눠 표시 |
| 목표 전달 | `POST /v1/projects/{id}/messages` `{text, acceptance, constraints}` | inbox 전달 → 관리 AI 턴이 소비하면 그 실행 상태로 표시 |
| 작업 시작 | `POST /v1/projects/{id}/tasks` | 배치된 작업자 중 선택. 결과의 `task_id` 상태로 진행 표시 |
| 취소·재시도 | `POST /v1/tasks/{id}/cancel` · `/retry` `{expected_run_id}` | 확인 화면을 열 때 스냅샷을 다시 받고, 그때의 `current_run_id`를 보냄 → 바뀌었으면 `stale_state` |
| 질문 답변 | `POST /v1/runs/{id}/answer` `{question_id, answer}` | 이미 답한 질문은 `already_handled` |
| 승인 | `POST /v1/tasks/{id}/approve` | 승인 대기 작업만 |
| 관리 AI 중지 | `POST /v1/projects/{id}/manager/stop` | 실행 중인 관리 AI 턴에서만 노출 |
| 요청 결과 | `GET /v1/requests/{id}` | 응답 유실·앱 재시작 후 확인. `404`면 "미전송"으로 표시하고 자동 재전송하지 않음 |

### 요청 상태 표시

컴퓨터의 `completed`는 "접수·처리됨"이며 실행 성공이 아닙니다. 모바일 표시:

| 표시 | 근거 |
| --- | --- |
| 전송 중 / 미전송 | 핸드폰 쪽 상태 (`404` = 컴퓨터가 받은 적 없음) |
| 접수됨 | `accepted`, 또는 `completed`인데 아직 작업·관리 AI 턴이 시작되지 않음 |
| 실행 중 · 완료 · 실패 | 요청이 만든 작업(`task_id`) 또는 목표를 소비한 관리 AI 실행의 실제 상태 |
| 거부됨 | `rejected` (코드별 사유 표시) |
| 처리 확인 필요 | 응답 유실, 또는 컴퓨터가 처리 중 재시작한 `unknown` — 다시 실행하지 않음 |

## 컴퓨터 측에 요청할 사항 (모바일 요구사항 대비 부족한 부분)

모바일은 아래 항목을 지어내지 않고 "제공되지 않음"으로 표시합니다.

1. **브라우저 접근 경로 (차단 요인)** — 자체 서명 인증서 + 지문 고정 + CORS 미응답 때문에 PWA는 연결할 수 없습니다. [PLATFORM.md](PLATFORM.md)의 선택지 중 하나가 필요합니다.
2. **기기 스스로 등록 취소** (`DELETE /v1/device` 등) — 없으면 핸드폰의 "연결 해제"는 로컬 삭제만 가능하고 컴퓨터에서 따로 취소해야 합니다.
3. **승인 거부** — `approve`만 있어 거부는 작업 취소로 대신합니다.
4. **diff 조회** — 변경 파일 목록만 표시하고 diff는 컴퓨터에서 보라고 안내합니다 (M-06).
5. **런타임 사용 가능 여부** — 작업 시작 전 작업자 런타임이 쓸 수 있는지 모바일이 알 수 없습니다.
6. **지원 AI 진단 조회** — 변경 알림에 `support`가 있지만 진단 내용 조회 엔드포인트가 없습니다.
7. **실행 단위 중지·서브에이전트 관계** — 중지는 작업 취소/관리 AI 중지로만 가능하고, 실행 간 부모 관계(서브에이전트)가 없어 트리는 작업 계층으로만 구성합니다.
8. **로그 증분 조회** — `before`만 있어 따라가기는 최신 구간을 반복 조회해 병합합니다. `after` 커서가 있으면 트래픽이 줄어듭니다.
