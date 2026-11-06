# 제품별 참고 노트

2026-11-06 기준 공식 제품 문서 또는 공식 저장소를 읽고 요약했습니다. 기능 설명은 구현/운영 흐름을 참고하기 위한 것이며, 원문 문장·코드·이미지를 복제한 자료가 아닙니다.

| 제품 | 참고 파일 | 살펴볼 설계 포인트 |
|---|---|---|
| Roo Code | [roo-code.md](./roo-code.md) | 부모/하위 작업, context handoff, 승인 |
| Cline | [cline.md](./cline.md) | 계획/실행 분리, diff/checkpoint, 승인 |
| Aider | [aider.md](./aider.md) | Git 변경 추적, 검증 루프, 알림 |
| OpenHands SDK | [openhands-sdk.md](./openhands-sdk.md) | 이벤트 흐름, context 압축, 안전 확인 |

참고 범위가 서로 다릅니다. Roo Code/Cline/Aider는 사용자가 직접 쓰는 개발 도구이고, OpenHands SDK 자료는 에이전트 내부 구조를 다룹니다. AgentDock에 적용할 때는 기존의 관찰 전용/비파괴 원칙을 우선합니다.
