# Aider — 변경 단위 Git 추적과 검증 루프

확인일: 2026-11-06  
공식 문서: [Usage](https://aider.chat/docs/usage.html) · [Git integration](https://aider.chat/docs/git.html) · [Linting and testing](https://aider.chat/docs/usage/lint-test.html) · [Notifications](https://aider.chat/docs/usage/notifications.html)

## 제품에서 확인한 흐름

- 작업에 필요한 파일만 컨텍스트에 추가하고, diff 기반으로 변경을 확인합니다.
- `/diff`, `/undo`, `/commit` 등으로 변경과 Git 이력을 작업 루프 안에서 다룹니다.
- 설정에 따라 편집 후 lint/test를 자동 실행하고 오류 출력을 다음 수정에 활용합니다.
- 입력을 기다리는 상태가 되면 OS 또는 사용자 설정 알림 명령으로 알릴 수 있습니다.
- 공식 문서는 기존 dirty 파일을 먼저 별도 커밋하는 동작도 설명합니다.

## AgentDock에 적용할 아이디어

- 세션 이벤트 타임라인에서 “에이전트 변경 → 테스트 실행 → 테스트 결과”를 함께 읽기 쉽게 연결
- 완료 카드에 실행된 검증 명령과 결과를 출처와 함께 표시
- 변경 전후 diff나 undo를 제공한다면 사용자 승인과 백업/복구 조건을 먼저 정의
- 알림은 단순히 “완료”뿐 아니라 “작업 종료 후 입력을 기다림”을 구분

## 적용하지 말아야 할 점

Aider가 문서화한 기존 변경 파일 처리/자동 커밋 동작은 AgentDock의 비파괴 원칙과 다를 수 있습니다. AgentDock에서 작업 파일을 자동 커밋하거나 되돌리는 동작을 추가하자는 의미가 아닙니다. 여기서는 변경을 추적하고 검증하는 **가시성**만 참고하는 것이 적절합니다.
