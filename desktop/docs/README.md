# 문서 안내

현재 사용·개발 문서와 과거 검증 기록을 구분합니다. 기록 문서의 날짜·커밋별 결과를 현재 버전의 검증 결과로 해석하지 마세요.

## 사용·개발에 사용하는 문서

| 문서 | 용도 |
| --- | --- |
| [usage.md](usage.md) | 앱 사용 설명서 |
| [ARCHITECTURE.md](ARCHITECTURE.md) | Supervisor·RPC·오케스트레이터 구조 |
| [EVENT_SCHEMA.md](EVENT_SCHEMA.md) | 이벤트 계약과 상태 전이 |
| [INTEGRATIONS.md](INTEGRATIONS.md) | AI CLI·학습 로그·worktree 연동 |
| [SECURITY.md](SECURITY.md) | 인증·권한·데이터 보호 정책 |
| [renew.md](renew.md) | 프로젝트 중심 개편과 Supervisor AI 지원 제작 요구사항 |
| [REMAINING_WORK.md](REMAINING_WORK.md) | 통합된 후속 수정·검증 목록 |
| [test.md](test.md) | 직접 실행하는 수동·자동 테스트 절차 |
| [RELEASE_CHECKLIST.md](RELEASE_CHECKLIST.md) | 후보 커밋별 배포 판단 기준과 기록 양식 |

## 고유 정보가 있어 보존하는 검토·검증 기록

| 문서 | 보존 이유 |
| --- | --- |
| [TEST_PLAN.md](TEST_PLAN.md) | 라운드별 자동 테스트·실제 AI 실행·미검증 범위 |
| [result.md](result.md) | TEST_PLAN에 모두 포함되지 않은 Windows GUI·설치·성능 검증 상세 |
| [REVIEW_STATUS_AND_ACTIONS_2026-11-06.md](REVIEW_STATUS_AND_ACTIONS_2026-11-06.md) | R-01–R-06 결함의 재현·원인·수정 근거. 처리 결과는 §7 참고 |
| [fetch.md](fetch.md) | Windows↔WSL 실행·훅 연결 경계 검토. 보완 항목은 REMAINING_WORK 참고 |

## 2026-11-08 정리 내역

- 완료된 수정 프롬프트 `IMPLEMENTATION_FIX_PROMPT.md` 삭제: 완료 근거는 TEST_PLAN Round 4 및 종합 검토에 보존.
- 이전 구조 개요 `review.md` 삭제: README·ARCHITECTURE·usage와 중복되며 AI 위임과 Git 작업을 제외한다는 설명은 현재 구현과 불일치.
- 임시 후속 목록 `new.md` 삭제: 미완료 N-01–N-07, WSL 보완, 배포 확인 항목은 REMAINING_WORK로 통합. 임시 다운로드 삭제 기록과 중복 개요는 제거.
- REMAINING_WORK의 오래된 ‘재실행 대기’ 상태를 후속 기록 중심으로 정리. 과거 실행 결과 원문은 TEST_PLAN·result에 보존.

이번 정리는 문서 분류·통합이며 미완료 검증을 완료 처리하지 않습니다.
