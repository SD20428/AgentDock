# AgentDock 저장소 분석

## 한 줄 요약

AgentDock은 여러 터미널 작업과 AI 에이전트, 모델 학습 작업의 상태를 한 화면에서 모니터링하고 관리하는 Windows 중심 데스크톱 앱이다. 터미널을 직접 들여다보지 않아도 세션 상태, 에이전트의 도구·하위 에이전트 활동, 학습 지표, 시스템 자원과 작업 공간 충돌 위험을 확인하는 것이 목적이다.

## 구성과 역할

- **프런트엔드 (`src/`)**: React와 TypeScript로 대시보드, 프로젝트·세션 관리, 터미널, 에이전트, 학습, 시스템 모니터, 이벤트 이력, 설정 화면을 제공한다. `AppStore`가 화면 상태와 백엔드 이벤트를 관리하고 `services/api.ts`가 호출 인터페이스를 제공한다.
- **Tauri GUI (`src-tauri/`)**: 창과 시스템 트레이를 제공하는 얇은 클라이언트다. 화면이 닫혀도 세션 상태를 계속 보존하도록 세션 관리 책임은 별도 감독 프로세스에 둔다.
- **Session Supervisor (`src-tauri/src/supervisor.rs`, `rpc/`)**: 세션과 프로세스, 데이터베이스, 이벤트·알림, 자원 및 작업 공간 관리를 맡는다. GUI와는 로컬 TCP의 줄 단위 JSON RPC로 통신하고, 상태 변경은 구독 이벤트로 GUI에 전달한다. GUI 재시작 후에는 감독 프로세스에 재접속하고 세션 목록과 터미널 출력을 다시 연결한다.
- **Rust Core (`src-tauri/src/core/`)**: 세션 상태 전이, 이벤트 처리, 출력 관리, 에이전트·학습 메타데이터와 알림을 처리한다. SQLite에 상태와 이벤트를 저장한다.
- **Adapters (`src-tauri/src/adapters/`)**: 일반 셸 출력과 Claude Code 훅, Codex JSONL, 학습 JSONL/CSV, TensorBoard 로그를 공통 이벤트 및 지표로 변환한다.

## 주요 기능

1. PowerShell, CMD, WSL 등의 터미널 세션을 시작·중지하고 출력을 GUI에서 확인한다. 대화형 세션에는 PTY를, 구조화된 출력 어댑터에는 파이프 또는 로그 파일 추적을 사용한다.
2. Claude Code 훅과 Codex 실행 로그를 통해 에이전트 상태, 도구 사용, 하위 에이전트 관계, 대기·승인 상태를 추적한다. 훅 설치는 기존 설정을 보존하고 백업을 만드는 방식으로 제공된다.
3. 학습 로그에서 epoch/step, loss, accuracy 등을 표시하고, 가능한 경우 진행률과 ETA를 추정한다. CSV와 TensorBoard도 별도 추적 어댑터로 지원한다.
4. 프로젝트별 세션과 Git worktree를 관리하고, 동일 작업 공간의 에이전트 동시 작업 위험을 표시한다. worktree 제거는 변경 사항이 없고 실행 세션이 없을 때만 허용하며 강제 제거는 하지 않는다.
5. 이벤트 이력의 검색·내보내기·삭제, 앱 알림과 Windows 토스트, 시스템 자원 모니터링을 제공한다.

## 데이터 및 이벤트 흐름

외부 프로세스나 어댑터가 공통 이벤트를 만들면 Rust Core가 이벤트를 검증·마스킹하고 저장한 뒤 세션 상태와 메타데이터를 갱신한다. 그 결과는 이벤트 버스를 거쳐 RPC 구독자에게 전달되고, 프런트엔드 상태 저장소가 대시보드와 세부 화면을 갱신한다. 공통 형식은 `schemas/agentdock-event-v1.schema.json`과 `docs/EVENT_SCHEMA.md`에 정의되어 있으며, 신뢰 수준(`observed`, `inferred`, `unknown`)으로 실제 관측과 추론 상태를 구분한다.

## 기술 및 실행 환경

- UI: React 19, TypeScript, Vite, Tailwind CSS
- 데스크톱·백엔드: Tauri 2, Rust, Tokio, SQLite
- 데이터 기본 위치: Windows의 `%APPDATA%\\dev.agentdock.app\\agentdock.db`
- 프로젝트 문서상 검증 대상은 Windows 11이며, Windows GUI 빌드에는 Rust MSVC 도구 체인과 WebView2가 필요하다. GUI 없이 코어를 빌드·테스트하는 `--no-default-features` 경로도 있어 Linux/WSL에서 헤드리스 검증이 가능하다.

## 저장소에서 더 볼 곳

| 경로 | 내용 |
|---|---|
| `README.md`, `PRDV1.md` | 제품 개요, 요구사항, 실행 방법 |
| `docs/ARCHITECTURE.md` | 프로세스 구성, 감독자 수명 주기, RPC와 이벤트 흐름 |
| `docs/INTEGRATIONS.md` | Claude, Codex, 학습 로그, Git worktree 통합 동작 |
| `docs/SECURITY.md` | 프로세스 실행, Git 작업, 데이터 보호 관련 기준 |
| `src/` | UI 페이지, 공용 컴포넌트, 상태 저장소, RPC 호출 |
| `src-tauri/src/` | 세션 코어, 어댑터, 저장소, 감독자와 Tauri 명령 |
| `schemas/`, `src-tauri/tests/` | 이벤트 스키마 예시와 Rust 통합 테스트 |

## 요약 및 범위상 주의점

이 프로젝트의 핵심은 터미널 출력 뷰어가 아니라 **세션의 수명 주기를 GUI와 분리해 유지하면서 다양한 작업 신호를 공통 이벤트 모델로 모으는 모니터링 도구**라는 점이다. AI 작업 결과를 대신 실행하거나 코드를 병합하는 자동화 도구는 아니다. Git 기능은 안전한 worktree 관리와 상태 표시를 중심으로 하며, 병합·리베이스·푸시 등은 범위에서 제외한다. 문서상 Windows가 주 사용 환경이고 Linux 지원은 현재 코어 중심이므로, 모든 플랫폼에서 동일한 GUI 기능이 지원된다고 해석해서는 안 된다.
