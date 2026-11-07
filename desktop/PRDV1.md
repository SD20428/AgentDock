# AgentDock — Product Requirements Document (PRD)

**프로젝트명:** AgentDock  
**제품 유형:** Cross-Platform Terminal & AI Agent Monitoring Platform  
**개발 기술:** Rust + Tauri 2 + React + TypeScript  
**개발 환경:** Windows 11 (초기), WSL2 Ubuntu (초기), Linux/macOS (추가 지원)  
**개발 주체:** Claude Code  
**문서 버전:** 1.0  
**개발 상태:** 신규 프로젝트 / 구현 전

---

# 1. 프로젝트 개요

## 1.1 제품 정의

AgentDock은 Windows PowerShell, CMD, WSL, Linux, macOS 등의 터미널에서 실행되는 프로세스와 Claude Code, Codex CLI 등의 AI 코딩 에이전트를 통합적으로 관찰하고 관리하는 데스크톱 애플리케이션이다.

기존 터미널 프로그램이 명령어 입력과 출력에 집중한다면 AgentDock은 실행 중인 작업의 상태를 구조화하고 시각적으로 표현하는 데 집중한다.

**핵심 목표: 사용자가 터미널 화면을 직접 확인하지 않고도 현재 어떤 작업이 진행 중인지, 어떤 단계에 있는지, 문제가 발생했는지 알 수 있도록 한다.**

AgentDock의 핵심 구성은 다음과 같다.

1. Universal Terminal Manager
2. AI Agent Monitoring System
3. Real-Time Task Visualization
4. System Resource Monitor
5. Project & Workspace Manager
6. Training Progress Monitor
7. Event Logging & Notification System

## 1.2 해결하고자 하는 문제

### 문제 A. 터미널 상태 확인의 비효율성

여러 PowerShell, CMD, WSL 터미널을 동시에 사용하면 작업 상태를 확인하기 위해 각 터미널을 직접 열어야 한다.

### 문제 B. AI 에이전트 진행 상황의 불투명성

Claude Code와 Codex CLI를 여러 개 동시에 실행하면 어느 에이전트가 작업 중이고, 어떤 에이전트가 사용자의 응답을 기다리는지 파악하기 어렵다.

### 문제 C. 서브에이전트 관리의 어려움

AI가 내부적으로 서브에이전트를 생성한 경우, 전체 작업 구조와 각 에이전트의 진행 상태를 한눈에 파악하기 어렵다.

### 문제 D. 학습 프로세스 확인의 번거로움

Python으로 AI 모델을 학습시키는 경우 Epoch, Loss, Accuracy, 학습 실패 등을 확인하려면 터미널 출력이나 별도의 로그를 확인해야 한다.

### 문제 E. 시스템 자원과 작업 간 충돌

여러 AI 및 개발 프로그램이 동시에 실행되면 CPU, RAM, 파일, Git 브랜치, 네트워크 포트 등의 자원을 경쟁적으로 사용하면서 충돌하거나 성능이 저하될 수 있다.

---

# 2. 제품 개발 목표

## 2.1 핵심 목표

- 여러 터미널 세션을 하나의 프로젝트로 묶어 관리한다.
- 백그라운드에서 실행되는 작업의 상태를 실시간 표시한다.
- Claude Code와 Codex CLI를 동시에 관찰할 수 있다.
- AI 서브에이전트의 생성, 실행, 종료를 시각화한다.
- Python 모델 학습의 Epoch, Loss, Accuracy를 표시한다.
- CPU 및 RAM 등 시스템 자원 사용량을 확인한다.
- 작업 완료, 오류, 사용자 입력 필요 상태를 구분한다.
- GUI와 시스템 관리 코드를 분리해 확장성을 확보한다.
- 향후 Linux/macOS 환경과 새로운 AI CLI 도구를 지원할 수 있도록 한다.

## 2.2 제품 원칙

**원칙 1 — Observability First**

터미널 제어 기능보다 작업 상태를 정확하게 관찰하는 기능을 우선한다.

**원칙 2 — Event-Driven**

터미널 문자열만 분석하는 방식에 의존하지 않고, 가능한 경우 도구가 제공하는 구조화된 이벤트를 활용한다.

**원칙 3 — Trustworthy Status**

실제로 확인된 상태, 추정된 상태, 확인할 수 없는 상태를 구분한다.

**원칙 4 — Non-Destructive**

기존 파일, 터미널, Git 저장소 및 실행 중인 작업을 임의로 종료하거나 변경하지 않는다.

**원칙 5 — Modular Architecture**

새로운 터미널과 AI 도구를 어댑터 방식으로 추가할 수 있도록 설계한다.

**원칙 6 — Lightweight**

AgentDock 자체가 개발 환경의 성능을 과도하게 점유하지 않도록 한다.

---

# 3. 개발 범위 및 지원 환경

## 3.1 초기 지원 플랫폼

| 플랫폼 | 초기 지원 범위 |
|---|---|
| Windows 11 | GUI, PowerShell, CMD, 프로세스 관리 |
| WSL2 Ubuntu | 세션 실행, 상태 수집, 작업 경로 연동 |
| Linux | 후속 네이티브 지원 |
| macOS | 후속 네이티브 지원 |

초기 개발과 테스트는 Windows 11에서 진행한다.

그러나 운영체제별 기능은 공통 인터페이스 뒤에 분리하여 후속 포팅이 가능하도록 한다.

## 3.2 지원 대상 프로그램

### 1차 대상

- PowerShell
- CMD
- WSL2 Ubuntu
- Claude Code
- Codex CLI
- Python 학습 스크립트

### 후속 지원

- Bash / Zsh
- Git Bash
- 일반적인 CLI 프로그램
- 기타 AI 코딩 에이전트
- 외부 프로세스 감지 및 제한적 연결

## 3.3 세션 관리 유형

세션 유형은 반드시 구분한다.

**Managed Session**

AgentDock이 직접 실행하고 입출력 및 프로세스 생명주기를 관리하는 세션.

**Observed Session**

AgentDock 밖에서 실행되어 프로세스 메타데이터 또는 별도 연동 이벤트를 통해 관찰되는 세션.

Managed Session은 터미널 입출력과 실행 상태를 수집할 수 있다.

Observed Session은 프로세스 정보, 명시적으로 연결된 로그, Hooks 등 실제로 접근 가능한 정보만 제공한다.

외부 세션의 전체 터미널 출력과 내부 작업 내용을 자동으로 확인할 수 있다고 가정하지 않는다.

---

# 4. 사용자 인터페이스 요구사항

## 4.1 메인 대시보드

메인 화면은 다음 영역으로 구성한다.

### A. Sidebar

- Dashboard
- Projects
- Sessions
- Agents
- Training
- System Monitor
- Event History
- Settings

### B. 상단 상태 표시

- 실행 중인 세션 수
- 실행 중인 AI 에이전트 수
- 사용자 개입이 필요한 세션 수
- CPU / RAM 상태
- 최근 오류 및 경고

### C. 프로젝트 영역

등록된 프로젝트를 카드 또는 목록으로 표시한다.

각 프로젝트는 다음 정보를 포함한다.

- 프로젝트명
- 프로젝트 경로 및 운영체제
- 실행 중인 세션 수
- 현재 주요 작업
- 최근 활동
- Git 브랜치와 Worktree 상태
- 경고 여부

### D. 작업 상태 카드

각 세션은 개별 카드로 표시한다.

카드 구성:

- 실행 프로그램 아이콘
- 프로그램 및 세션명
- 현재 작업 상태
- 최근 활동 요약
- 실행 시간
- 원형 상태 표시
- 관련 서브에이전트 수
- 경고 및 오류 표시

기본 화면에서 전체 터미널 출력은 숨긴다.

사용자가 카드를 클릭하면 상세 화면에서 출력 내용을 확인할 수 있어야 한다.

## 4.2 원형 상태 표시

원형 표시를 가장 중요한 UI 요소 중 하나로 구현한다.

세 가지 모드를 구분한다.

**Indeterminate**

실행 중인 것은 확인되었지만 전체 진행률을 알 수 없는 상태.

애니메이션으로 표시하며 가짜 백분율은 생성하지 않는다.

**Determinate**

전체 작업량과 완료된 작업량이 확인되는 상태.

실제 진행률을 원형 그래프로 표시한다.

**Terminal State**

작업이 종료되거나 중단된 상태.

완료, 실패, 사용자 중단에 따라 별도의 아이콘을 표시한다.

예시:

- Claude Code 코드 분석: Indeterminate
- Python 학습 Epoch 35/50: Determinate 70%
- Codex 프로세스 정상 종료: Completed
- 사용자 승인 필요: Waiting Approval
- 오류로 종료: Failed

## 4.3 세션 상세 화면

선택한 세션의 상세 화면에는 다음을 제공한다.

- 현재 작업 상태
- 전체 실행 시간
- 최근 이벤트 타임라인
- 터미널 출력 뷰어
- 실행 프로세스 정보
- 자원 사용량
- 에이전트 활동 내역
- 관련 파일 및 Git 변경 사항
- 실행 종료 코드

Managed Session에는 터미널 입력 기능을 제공한다.

Observed Session에는 실제 연결 기능이 없는 경우 읽기 전용이라고 명확하게 표시한다.

---

# 5. 핵심 기능 요구사항

## FR-01. 프로젝트 관리

사용자는 로컬 폴더 또는 Git 저장소를 프로젝트로 등록할 수 있다.

필수 기능:

- 프로젝트 생성 및 등록
- 프로젝트 경로 선택
- Windows / WSL 작업 환경 지정
- 프로젝트별 세션 그룹
- 프로젝트별 작업 및 이벤트 기록
- 등록된 프로젝트 삭제

프로젝트 등록 해제는 기본적으로 실제 폴더를 삭제하지 않는다.

## FR-02. 터미널 실행 및 관리

AgentDock 내부에서 터미널 프로세스를 시작할 수 있어야 한다.

필수 기능:

- PowerShell 실행
- CMD 실행
- WSL 실행
- 세션 시작 및 종료
- 표준 출력/오류 수집
- PTY 기반 대화형 세션 지원
- 터미널 화면 숨김/표시
- 프로세스 종료 상태 감지

Windows에서는 ConPTY, Linux/macOS에서는 POSIX PTY를 사용할 수 있는 추상화 계층을 설계한다.

## FR-03. 세션 상태 감지

다음 상태를 공통 상태 모델로 사용한다.

| 상태 | 의미 |
|---|---|
| CREATED | 세션 생성됨 |
| STARTING | 프로세스 실행 시작 |
| RUNNING | 실행 중임을 확인 |
| IDLE | 실행 중이지만 현재 활동이 확인되지 않음 |
| WAITING_INPUT | 사용자 입력 대기 확인 |
| WAITING_APPROVAL | 사용자 승인 대기 확인 |
| COMPLETED | 실행 작업 정상 종료 |
| FAILED | 실행 작업 비정상 종료 |
| STOPPED | 사용자 또는 시스템에 의해 중단 |
| DISCONNECTED | 모니터링 연결 끊김 |
| UNKNOWN | 상태 확인 불가 |

프로세스가 살아 있다는 사실만으로 작업이 정상 진행 중이라고 판단하지 않는다.

AI가 사용자 응답을 기다리는 상태도 명시적인 이벤트가 없으면 임의로 확정하지 않는다.

작업의 정상 종료와 사용자가 요구한 목표의 달성은 별도로 구분한다.

## FR-04. Claude Code 연동

Claude Code Hooks를 활용하여 실행 정보를 수집한다.

1차 연동 이벤트:

- SessionStart
- SessionEnd
- PreToolUse
- PostToolUse
- PostToolUseFailure
- Stop
- Notification
- SubagentStart
- SubagentStop

필수 기능:

- Claude 세션 감지
- 도구 실행 시작/종료 감지
- 서브에이전트 감지
- 서브에이전트별 상태 표시
- 최근 활동 표시
- 오류 및 종료 상태 표시

Hooks는 사용자 동의를 받아 설정한다.

기존 Claude Code 설정은 덮어쓰지 않고 기존 값을 보존하면서 병합한다.

이벤트 수집은 기본적으로 관찰 목적으로 사용하며 승인 및 보안 동작을 임의로 변경하지 않는다.

## FR-05. Codex CLI 연동

Codex는 우선 비대화형 `codex exec --json` 실행 결과의 JSONL 이벤트를 수집한다.

필수 기능:

- Codex 실행 감지
- 세션 시작 및 종료 표시
- 실행 명령 추적
- 파일 변경 작업 상태 수집
- 오류 이벤트 표시
- 작업 완료 감지

대화형 Codex의 세부 이벤트 연동은 별도의 어댑터 기능으로 확장한다.

이벤트가 제공되지 않는 실행 방식은 일반 터미널 세션으로 취급한다.

## FR-06. 서브에이전트 계층 시각화

서브에이전트는 부모 세션 아래 계층 구조로 표시한다.

표시 항목:

- Agent ID
- Agent Type
- Parent Session ID
- 시작 시간
- 종료 시간
- 현재 상태
- 마지막으로 관찰된 활동

서브에이전트가 실제로 생성되었다는 이벤트가 없는 경우 임의로 생성하지 않는다.

## FR-07. AI 학습 모니터링

PyTorch 등의 학습 스크립트를 모니터링한다.

우선 다음 세 가지 수집 방식을 지원한다.

1. JSONL 형태의 구조화된 학습 이벤트
2. 명시적으로 등록된 CSV 학습 로그
3. TensorBoard 이벤트 로그

표시 항목:

- Epoch 및 전체 Epoch
- Batch / Step (제공되는 경우)
- Training Loss
- Validation Loss
- Accuracy
- 학습 소요 시간
- 학습 완료 및 실패
- 예상 잔여 시간(충분한 데이터가 있을 때만 추정치로 표시)

진행률은 기본적으로 Epoch 또는 Step 기준으로 계산한다.

학습 진행률과 실제 남은 시간을 혼동하지 않도록 한다.

학습 스크립트를 수정하지 않고 일반 프로세스만 관찰하는 경우 정확한 Epoch와 Loss를 자동으로 알 수 있다고 가정하지 않는다.

## FR-08. 시스템 자원 모니터링

Rust Core에서 시스템 자원 상태를 수집한다.

- CPU 사용률
- RAM 사용량
- 프로세스별 CPU 사용량
- 프로세스별 메모리 사용량
- 세션 실행 시간
- 프로세스 종료 여부
- GPU 사용량(지원 가능한 환경에 한해 후속 추가)

프로세스별 측정값과 시스템 전체 측정값을 구분한다.

프로세스별 메모리 합계가 실제 시스템 메모리 사용량과 정확히 같다고 가정하지 않는다.

## FR-09. 충돌 방지 기능

여러 AI가 동시에 개발 작업을 수행하는 상황을 고려한다.

필수 기능:

- 동일 프로젝트에서 실행되는 AI 세션 감지
- 동일 작업 디렉터리를 공유할 경우 경고
- Git Worktree 생성 지원
- Worktree별 세션 분리
- 현재 변경 사항 및 브랜치 표시
- 기존 작업 공간을 보호하는 안전 검사

파일 잠금이나 Worktree만으로 모든 충돌을 제거할 수 있다고 가정하지 않는다.

Git 병합은 별도의 검증 및 사용자 승인 절차를 거친다.

## FR-10. 알림 시스템

다음 상황에서 알림을 제공한다.

- 작업 정상 종료
- 작업 실패
- 사용자 승인 필요
- 일정 시간 이벤트 수신 중단
- CPU/RAM 경고 임계값 초과
- 모니터링 연결 끊김
- Git 작업 공간 충돌 위험

알림은 반복 발생을 제한하고 사용자가 유형별로 비활성화할 수 있어야 한다.

## FR-11. 로그 및 이력 관리

작업 이벤트를 SQLite 데이터베이스에 저장한다.

기록 정보:

- 프로젝트 ID
- 세션 ID
- 이벤트 ID
- 이벤트 유형
- 발생 시각
- 이벤트 출처
- 관련 프로세스
- 작업 상태
- 오류 정보

전체 터미널 원문 로그 저장은 기본적으로 제한하거나 사용자가 직접 활성화할 수 있게 한다.

API 키, 인증 토큰, 비밀번호 등 민감한 정보에 대한 마스킹 처리를 적용한다.

---

# 6. 공통 이벤트 데이터 규격

Python 시제품과 Rust 정식 버전이 동일한 형식을 사용하도록 한다.

**스키마명:** AgentDock Event Schema  
**버전:** 1.0

기본 JSON 예시:

```json
{
  "schema_version": "1.0",
  "event_id": "event-uuid",
  "timestamp": "2026-11-06T10:00:00+09:00",
  "host_id": "windows-local",
  "project_id": "project-001",
  "session_id": "session-001",
  "parent_session_id": null,
  "source": "claude_hook",
  "event_type": "agent.subagent.started",
  "confidence": "observed",
  "payload": {
    "agent_id": "agent-123",
    "agent_type": "Explore"
  }
}
```

## 6.1 공통 이벤트 분류

```text
session.started
session.stopped
session.failed

process.started
process.exited

agent.started
agent.tool.started
agent.tool.completed
agent.subagent.started
agent.subagent.stopped

task.started
task.progress
task.completed
task.failed

training.started
training.progress
training.completed
training.failed

resource.sample
resource.warning

monitor.disconnected
monitor.reconnected
```

## 6.2 상태 신뢰성 표시

다음 구분을 유지한다.

- `observed`: 실제 이벤트나 프로세스 정보로 확인
- `inferred`: 정해진 판단 규칙으로 추론
- `unknown`: 충분한 관찰 정보가 없음

`confidence` 필드는 실제 측정된 확률이 아니라 상태 판단의 근거 유형을 의미한다.

## 6.3 학습 이벤트 예시

```json
{
  "schema_version": "1.0",
  "event_id": "event-002",
  "timestamp": "2026-11-06T10:01:00+09:00",
  "host_id": "windows-local",
  "project_id": "project-001",
  "session_id": "training-001",
  "parent_session_id": null,
  "source": "training_jsonl",
  "event_type": "training.progress",
  "confidence": "observed",
  "payload": {
    "epoch": 35,
    "total_epochs": 50,
    "progress": 0.7,
    "loss": 0.024,
    "accuracy": 0.95
  }
}
```

`progress`는 0.0부터 1.0까지의 범위로 정의한다.

진행률을 알 수 없는 경우 `null`을 사용하고 UI에는 백분율을 표시하지 않는다.

모든 이벤트에는 타임스탬프와 고유 이벤트 ID를 부여한다.

중복 이벤트 수신, 이벤트 순서 뒤바뀜, 연결 복구 상황을 고려한다.

이벤트 스키마와 Rust 타입, TypeScript 타입, Python 시제품 데이터 규격을 일치시킨다.

---

# 7. 시스템 아키텍처

## 7.1 기술 스택

| 계층 | 기술 |
|---|---|
| Desktop Application | Tauri 2 |
| Native Backend | Rust |
| Frontend | React + TypeScript |
| Build Tool | Vite |
| UI Styling | Tailwind CSS |
| Terminal Rendering | xterm.js |
| Async Runtime | Tokio |
| Terminal PTY | portable-pty 등 |
| Process Monitoring | sysinfo |
| Serialization | serde / serde_json |
| Persistence | SQLite |
| Git Integration | Git CLI |
| Training Integration | JSONL / CSV / TensorBoard Adapter |

라이브러리의 버전 및 플랫폼 호환성은 실제 구현 시 확인하고 의존성을 고정한다.

## 7.2 내부 구조

```text
AgentDock Desktop
│
├── Frontend (React + TypeScript)
│   ├── Dashboard
│   ├── Project Manager
│   ├── Session Monitor
│   ├── Agent Tree
│   ├── Training Dashboard
│   ├── Resource Monitor
│   └── Event Timeline
│
├── Tauri IPC
│
├── Rust Core
│   ├── Session Supervisor
│   ├── Process Manager
│   ├── PTY Manager
│   ├── Event Bus
│   ├── State Engine
│   ├── Resource Monitor
│   ├── Workspace Manager
│   ├── Notification Manager
│   └── SQLite Storage
│
└── Integration Adapters
    ├── PowerShell Adapter
    ├── CMD Adapter
    ├── WSL Adapter
    ├── Claude Code Adapter
    ├── Codex CLI Adapter
    └── Training Adapter
```

## 7.3 Rust Core

Rust Core는 다음 책임을 가진다.

- 자식 프로세스 실행 및 종료
- PTY 입출력 연결
- 세션 생명주기 관리
- 이벤트 수신 및 정규화
- 시스템 자원 수집
- 프로젝트별 세션 연결
- SQLite 데이터 저장
- Frontend로 상태 변경 전달

실행 프로세스의 대량 출력과 일반 상태 알림을 분리한다.

Tauri Channel은 스트리밍 데이터에 활용하고, 일반 이벤트는 상황에 맞게 이벤트 시스템이나 명령형 IPC를 활용한다.

고빈도 출력이 UI 전체 렌더링을 과도하게 유발하지 않도록 버퍼링 및 갱신 제한을 적용한다.

## 7.4 상태 처리 엔진

State Engine은 이벤트를 세션 상태로 변환한다.

이벤트에 따른 상태 전환 규칙을 정의한다.

예시:

- 프로세스 시작 확인 → RUNNING
- 명시적 승인 대기 이벤트 → WAITING_APPROVAL
- 비정상 종료 코드 → FAILED
- 정상 종료 코드 → COMPLETED
- 모니터 연결 끊김 → DISCONNECTED
- 관찰 정보 불충분 → UNKNOWN

단순히 새 출력이 발생하지 않았다는 이유로 사용자 입력 대기를 확정하지 않는다.

명시적 근거와 추론 결과를 구분하여 저장한다.

## 7.5 GUI 종료와 프로세스 생명주기

초기 버전에서는 사용자가 창을 닫을 때 시스템 트레이로 최소화하여 Rust Core의 실행을 유지한다.

완전 종료 요청이 발생하면 실행 중인 작업의 처리 방식을 안내한다.

장기적으로는 GUI와 독립적으로 실행되는 Session Supervisor 프로세스를 분리하여 GUI 재시작 후 재연결을 지원한다.

초기 버전에서 완전 종료 후 세션 유지 기능을 구현하지 않았다면 이를 지원한다고 표시하지 않는다.

---

# 8. 보안 및 안정성 요구사항

## 8.1 프로세스 실행 보안

- 임의 명령의 자동 실행을 기본적으로 제한한다.
- 명령어 실행 요청은 Rust Core에서 검증한다.
- 사용자 승인 없이 위험한 작업을 수행하지 않는다.
- API 인증 정보를 직접 수집하거나 평문으로 저장하지 않는다.
- 기존 CLI 도구의 권한·승인 체계를 우회하지 않는다.

## 8.2 Git 안전성

- 기존 Git 변경 사항을 강제로 초기화하지 않는다.
- 사용자 승인 없이 `git reset --hard` 등의 파괴적인 명령을 실행하지 않는다.
- 기존 브랜치 및 Worktree를 보호한다.
- Git 병합 충돌이 발생하면 작업을 중단하고 사용자에게 알린다.

## 8.3 데이터 보호

- 이벤트 로그의 민감 정보 마스킹
- 로컬 데이터 저장 기본 설정
- 불필요한 외부 네트워크 전송 금지
- 로그 보존 기간 설정
- 로그 삭제 및 내보내기 기능

## 8.4 안정성

- 프로세스 중단과 UI 오류를 분리한다.
- 특정 어댑터의 오류가 프로그램 전체 종료로 이어지지 않도록 한다.
- 잘못된 JSON 이벤트를 안전하게 무시하거나 오류로 기록한다.
- 로그 파일이 무제한으로 증가하지 않도록 한다.
- WSL이 설치되지 않은 시스템에서도 Windows 기능은 정상 작동해야 한다.

---

# 9. 비기능 요구사항

다음 수치는 초기 성능 목표이며 실제 측정을 통해 검증한다.

| 항목 | 목표 |
|---|---|
| 상태 이벤트 표시 지연 | 로컬 수신 후 1초 이내, p95 |
| 자원 모니터링 주기 | 기본 2초 |
| 동시 Managed Session | 최소 5개 검증 |
| 대시보드 | 터미널 출력 증가에도 응답성 유지 |
| 메모리 사용량 | 앱 자체 사용량을 분리 측정하고 최적화 |
| 데이터 보존 | SQLite 기반 세션·이벤트 기록 |
| 오류 복구 | UI 오류로 기존 프로젝트 파일 손상 방지 |

성능 측정 시 AI 에이전트 자체의 메모리 사용량과 AgentDock의 메모리 사용량을 분리한다.

---

# 10. 개발 단계

## Phase 0 — Foundation

목표: 실행 가능한 Tauri 애플리케이션과 Rust Core의 기초 구조 완성.

구현 항목:

- Tauri 2 프로젝트 생성
- React / TypeScript 구성
- Rust 모듈 구조 생성
- 기본 레이아웃 제작
- SQLite 초기화
- 이벤트 타입 정의
- 기본 테스트 환경 구성

완료 조건:

- 애플리케이션이 Windows에서 실행됨
- React와 Rust 간 IPC 작동
- 빌드 및 기본 테스트 통과
- 프로젝트 구조가 문서화됨

## Phase 1 — Terminal Monitoring MVP

목표: PowerShell 작업을 터미널 화면 없이 관찰.

구현 항목:

- PowerShell Managed Session
- 프로세스 실행 및 종료
- 출력 수집
- 세션 상태 표시
- 기본 원형 활동 표시
- 세션 상세 화면
- 이벤트 로그 저장

완료 조건:

- PowerShell에서 테스트 명령 실행
- 터미널 패널 숨김 상태에서 실행 여부 확인
- 정상 종료와 오류 종료 구분
- 세션별 로그 조회 가능

## Phase 2 — Project Dashboard & WSL

목표: 프로젝트별 여러 세션 통합 관리.

구현 항목:

- 프로젝트 등록 및 목록
- 프로젝트별 세션 연결
- WSL 환경 감지
- WSL Managed Session 실행
- 프로세스 자원 모니터링
- 여러 세션 동시 표시

완료 조건:

- Windows 및 WSL 세션 동시 실행
- 프로젝트별 분류 확인
- CPU/RAM 측정
- WSL 미설치 환경 오류 처리

## Phase 3 — AI Agent Integration

목표: Claude Code와 Codex CLI의 작업 상태 표시.

구현 항목:

- Claude Code Hooks 연동
- Codex JSONL 이벤트 수집
- AI 세션 카드
- 작업 이벤트 타임라인
- 서브에이전트 트리
- 사용자 개입 필요 상태 표시

완료 조건:

- Claude Code 세션 시작/종료 이벤트 확인
- Claude 서브에이전트 시작/종료 감지
- Codex JSONL 실행 이벤트 파싱
- 알 수 없는 상태에서 가짜 진행률 표시 금지

## Phase 4 — Training Monitor

목표: AI 모델 학습 상태 확인.

구현 항목:

- JSONL Training Adapter
- CSV Training Adapter
- Epoch/Step 진행률
- Loss 및 Accuracy 그래프
- 학습 완료/실패 알림
- TensorBoard 로그 연동 검토 및 구현

완료 조건:

- 테스트 학습 스크립트의 진행률 표시
- Epoch 및 Loss 변화 시각화
- 학습 중 오류 감지
- 로그가 없는 경우 UNKNOWN 상태 처리

## Phase 5 — Workspace Safety

목표: 다중 AI 작업 환경의 충돌 위험 완화.

구현 항목:

- Git 상태 확인
- Worktree 생성 및 조회
- 세션별 작업 디렉터리 관리
- 동일 작업 공간 접근 경고
- Git 변경 사항 표시
- 안전한 세션 종료 처리

완료 조건:

- 서로 다른 Worktree에서 두 AI 실행 가능
- 원본 브랜치 및 작업 파일 보존
- 충돌 위험을 사용자에게 표시
- 사용자 승인 없는 강제 병합 금지

---

# 11. 핵심 테스트 시나리오

## TC-01. 터미널 백그라운드 관찰

1. AgentDock에서 PowerShell 실행
2. 일정 시간 실행되는 테스트 프로세스 시작
3. 터미널 패널 숨김
4. 메인 대시보드에서 상태 확인
5. 프로세스 종료 후 완료 상태 확인

예상 결과: 터미널 출력 화면을 열지 않아도 상태 변경이 확인되어야 한다.

## TC-02. 다중 세션

PowerShell, CMD, WSL 등 최소 5개의 세션을 실행하고 각 세션의 상태가 독립적으로 표시되는지 확인한다.

## TC-03. Claude 서브에이전트

Claude Code가 서브에이전트를 생성하는 테스트를 수행하고, 에이전트 ID와 상태가 부모 세션 아래 표시되는지 확인한다.

## TC-04. Codex 이벤트

Codex JSONL 실행 이벤트를 수집하고, 작업 시작·도구 실행·종료 이벤트가 올바르게 표시되는지 확인한다.

## TC-05. AI 학습

50 Epoch의 테스트 학습 스크립트를 실행하여 진행률 및 Loss가 갱신되는지 확인한다.

## TC-06. 비정상 종료

테스트 프로세스를 비정상 종료시켜 오류 상태와 종료 코드가 기록되는지 확인한다.

## TC-07. Git 작업 공간 안전성

두 에이전트를 별도 Worktree에서 실행하고, 원본 저장소의 변경 사항이 자동으로 덮어써지지 않는지 확인한다.

## TC-08. 이벤트 장애

잘못된 JSON, 중복 이벤트, 연결 끊김 및 재연결 상황에서 UI가 중단되지 않고 적절한 상태를 표시하는지 확인한다.

---

# 12. 초기 버전에서 제외할 기능

아래 기능은 정식 로드맵에 포함할 수 있으나 초기 MVP의 필수 범위에서는 제외한다.

- AI가 모든 작업을 스스로 분배하는 완전 자율 오케스트레이션
- 모든 외부 터미널의 무조건적인 입출력 제어
- 모든 CLI 프로그램의 정확한 작업 진행률 자동 인식
- Git 충돌의 무조건적인 자동 해결
- 인터넷 기반 원격 PC 관리
- 클라우드 동기화
- 모바일 애플리케이션
- 자체 LLM 모델 탑재
- AI 작업 결과의 무조건적인 자동 승인

초기 MVP는 작업을 정확히 관찰하고 표시하는 것을 최우선으로 한다.

---

# 13. 저장소 구조 제안

```text
AgentDock/
├── README.md
├── PRD.md
├── docs/
│   ├── ARCHITECTURE.md
│   ├── EVENT_SCHEMA.md
│   ├── SECURITY.md
│   └── TEST_PLAN.md
│
├── src/
│   ├── components/
│   ├── pages/
│   ├── hooks/
│   ├── types/
│   ├── stores/
│   └── services/
│
├── src-tauri/
│   ├── src/
│   │   ├── main.rs
│   │   ├── lib.rs
│   │   ├── commands/
│   │   ├── core/
│   │   │   ├── session.rs
│   │   │   ├── process.rs
│   │   │   ├── event.rs
│   │   │   ├── state.rs
│   │   │   └── resource.rs
│   │   ├── adapters/
│   │   ├── workspace/
│   │   ├── storage/
│   │   └── security/
│   └── capabilities/
│
├── schemas/
│   └── agentdock-event-v1.schema.json
│
├── tests/
└── package.json
```

실제 파일 구조는 사용 중인 Tauri 프로젝트 템플릿과 Rust 모듈 구성에 맞게 조정할 수 있다.

`schemas/agentdock-event-v1.schema.json`은 Python 시제품과의 공통 계약으로 사용한다.

---

# 14. Claude Code 개발 수행 지침

이 PRD를 구현하기 위한 개발 규칙은 다음과 같다.

1. 먼저 전체 요구사항을 분석하고 기능 의존성과 구현 순서를 정리한다.
2. Phase 0부터 단계별로 실제 코드를 작성한다.
3. 단순히 개발 계획 문서를 작성하는 데 그치지 않는다.
4. 각 단계 종료 시 빌드와 가능한 자동 테스트를 수행한다.
5. 실제로 테스트하지 않은 기능을 완료로 표시하지 않는다.
6. 기존 파일이나 Git 데이터를 파괴적으로 변경하지 않는다.
7. 사용자 승인 없이 외부 프로젝트를 수정하지 않는다.
8. 불필요한 기능이나 라이브러리를 추가하지 않는다.
9. 이벤트 데이터 규격의 호환성을 유지한다.
10. Windows 환경을 우선 검증하되 운영체제 종속 코드를 격리한다.
11. 모든 오류를 숨기지 않고 확인 가능한 형태로 보고한다.
12. 단계별 구현 내역, 테스트 결과, 미완료 기능을 명확히 정리한다.

## 초기 개발에서 가장 중요한 성공 기준

**AgentDock에서 PowerShell 작업을 실행한 뒤 터미널 패널을 닫아도 메인 화면에서 해당 작업의 실행·종료·실패 상태를 확인할 수 있어야 한다.**

이 기능을 구현한 후 WSL, Claude Code, Codex CLI, AI 학습 모니터링 기능을 순차적으로 추가한다.

## 개발 시작 요청

이 PRD에 따라 AgentDock 정식 버전을 구현하라.

우선 Phase 0의 프로젝트 기반을 구축한 뒤 Phase 1의 Terminal Monitoring MVP까지 구현하고, Windows 환경에서 실제 실행 및 테스트를 수행하라.

구현 과정에서 다음 항목을 유지하라.

- Event-Driven Architecture
- Modular Adapter System
- Rust Backend / React Frontend Separation
- Safe Process Management
- Shared AgentDock Event Schema v1.0
- Non-Destructive Git Operations

완성한 기능은 실제 테스트 결과를 근거로 보고하고, 미구현 기능은 명확하게 구분하라.

**최종 제품 목표: 여러 터미널과 AI 에이전트가 수행하는 작업을 터미널 화면을 확인하지 않고도 이해할 수 있는 통합 개발 관리 시스템.**