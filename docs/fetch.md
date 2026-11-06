# PowerShell에서 실행하는 WSL2 AI 도구 연동 검토

## 결론

WSL2 안에 설치한 Claude Code와 Codex를 사용할 수는 있지만, AgentDock이 **PowerShell에서 실행된 모든 WSL 프로세스를 자동 탐지하는 구조는 아니다**. AgentDock이 세션을 시작하게 하거나, Claude Code 훅이 실행 중인 AgentDock Supervisor로 이벤트를 전달하도록 설정해야 한다.

| 실행 방식 | AgentDock에서 기대할 수 있는 동작 | 판정 |
|---|---|---|
| AgentDock에서 WSL 세션을 만들고 일반 셸 명령 실행 | WSL 프로세스의 터미널 출력과 종료 상태를 관리 세션으로 수집 | 지원 경로 |
| AgentDock의 WSL 세션에서 Codex를 `codex exec --json` + `codex_jsonl` 모드로 실행 | stdout JSONL에서 Codex의 turn, tool, message, 종료 이벤트를 세션에 반영 | 지원 경로 |
| AgentDock의 WSL 세션에서 Claude Code 실행 | 셸 출력은 수집. Claude 세부 상태와 하위 에이전트는 WSL의 Claude 훅이 별도로 이벤트를 전달해야 표시 | 추가 설정 필요 |
| PowerShell에서 직접 `wsl.exe ... claude` 또는 `wsl.exe ... codex` 실행 | 해당 PowerShell/WSL 프로세스의 출력과 수명 주기를 AgentDock이 자동으로 가져오지 않음 | 자동 감지되지 않음 |

## 코드에서 확인한 실행 경로

### AgentDock이 WSL 명령을 시작하는 경우

Windows에서는 설치된 WSL 배포판을 셸 목록에 표시한다. WSL 셸을 선택하면 Rust 백엔드가 `wsl.exe`를 실행하며, 선택된 배포판·작업 폴더·명령을 전달한다. 따라서 PowerShell 창에서 직접 명령을 시작하는 것보다 **AgentDock에서 WSL 세션을 만들어 명령을 실행하는 방법**이 출력과 프로세스 종료 상태를 추적하는 데 적합하다.

Codex의 구조화 이벤트는 일반 대화형 `codex` 명령이 아니라 `codex exec --json`의 JSONL 출력에서 만들어진다. AgentDock의 세션 생성 화면에서 WSL 셸, `Codex — codex exec --json` 모드를 선택하고, 예를 들어 다음 형태의 명령을 사용한다.

```text
codex exec --json "작업 지시"
```

어댑터 세션은 기본적으로 파이프 I/O를 사용하므로 완성된 stdout 줄을 JSONL 어댑터가 읽는다. WSL에서 `codex` 명령을 찾을 수 있어야 하며, 작업 폴더는 WSL 경로로 지정해야 한다.

### Claude Code 훅

Claude Code 통합은 외부 프로세스 검색이 아니라 Claude command hook을 통한 이벤트 관찰이다. 훅을 통해 세션 시작·종료, 프롬프트, 도구 실행, 승인 대기와 서브에이전트 이벤트를 받는다. Claude 세션은 별도의 읽기 전용 observed 세션으로 나타나며, AgentDock이 시작한 WSL 터미널 세션과는 구분된다.

현재 설정 화면의 설치 경로는 Windows에서 실행 중인 Supervisor의 `USERPROFILE`(없으면 `HOME`) 아래 `.claude/settings.json`이다. 따라서 이 설치 기능만으로 WSL 배포판의 Linux 홈 디렉터리(`~/.claude/settings.json`)까지 수정하지 않는다. WSL의 Claude Code에서 훅을 사용하려면 다음 조건이 필요하다.

1. 훅 설정이 **Claude Code가 실제 실행되는 WSL 배포판의** `~/.claude/settings.json`에 있어야 한다.
2. 훅 명령이 WSL에서 실행 가능한 경로로 Windows의 `agentdock.exe hook claude`를 호출해야 한다. 예를 들어 Windows 실행 파일의 WSL 마운트 경로를 사용할 수 있지만, 실제 설치 위치와 WSL interop 설정에 맞춰야 한다.
3. AgentDock Supervisor가 실행 중이어야 한다. 실행 중이지 않으면 훅 포워더는 이벤트를 저장하지 않고 버린다.

AgentDock의 설치·상태 확인 UI는 기본적으로 Windows 쪽 설정 파일을 대상으로 하므로, WSL 쪽 설정은 UI에 표시되거나 관리된다고 가정하면 안 된다. WSL에서 Windows 실행 파일 호출 및 훅 이벤트 전달은 현재 저장소의 자동화 테스트에서 직접 확인되지 않았다.

## 프로젝트 경로와 Git 기능

WSL 프로젝트를 `/home/...` 경로로 등록할 수 있고, Claude 훅 이벤트의 `cwd`가 등록된 경로와 일치하면 프로젝트에 귀속될 수 있다. 다만 Windows AgentDock은 WSL 내부 파일 시스템 경로를 호스트 경로로 직접 열 수 없으므로, 해당 프로젝트에 대한 Git 상태와 worktree 기능은 지원되지 않는다. Git 기능도 필요하면 Windows에서 접근 가능한 프로젝트 경로를 사용해야 한다. `C:\...` 경로는 WSL 안에서 `/mnt/c/...`로 변환될 수 있다.

## 테스트 근거와 미확인 범위

- `shell.rs`는 Windows에서 WSL 셸 명령을 `wsl.exe`로 구성하고 Windows 경로를 `/mnt/<drive>/...`로 바꾸는 코드를 포함한다.
- `session_tests::wsl_session_if_available`는 WSL 배포판에서 명령을 실행하고 출력 및 종료 코드가 수집되는지 확인한다. 테스트 계획에는 Ubuntu에서 실행해 통과한 기록이 있다. 단, 테스트는 WSL이 없으면 건너뛰며, GitHub Actions 결과만으로 매번 실제 배포판에서 실행되었는지는 보장되지 않는다.
- Codex JSONL 어댑터에는 fixture와 실제 Codex 출력 테스트가 있고, 보고서에는 WSL/Linux 환경에서 실제 Codex CLI를 사용한 검증도 기록되어 있다. 이는 **Windows AgentDock → `wsl.exe` → WSL Codex** 전체 경로를 검증한 것과 같지는 않다.
- Claude 훅 파싱 및 Windows 환경의 실제 Claude 훅 검증 기록은 있지만, WSL의 `settings.json` 설치와 PowerShell에서 시작한 WSL Claude의 이벤트 전달을 끝까지 검증한 기록은 없다.
- 이 검토에서는 사용자의 Windows PowerShell 프로필, WSL 배포판 내부의 실제 Claude/Codex 설정 파일과 실행 명령을 읽지 않았다. 따라서 개인 환경의 현재 훅 설치 상태나 실제 실행 경로는 판정하지 않는다.

## 권장 확인 절차

1. AgentDock에서 WSL 배포판을 선택해 새 세션을 만들고, 먼저 `pwd` 같은 간단한 명령으로 작업 위치와 출력 수집을 확인한다.
2. 같은 WSL 세션에서 Codex JSONL 모드로 `codex exec --json`을 실행해 Codex 표시, 도구 이벤트, 종료 상태를 확인한다.
3. Claude는 WSL 홈의 설정 파일에 훅을 구성한 뒤, 짧은 테스트 세션에서 observed 세션·도구 이벤트·종료 이벤트가 들어오는지 확인한다. Windows AgentDock 훅 설치 UI만으로 WSL 설정까지 설치됐다고 간주하지 않는다.
4. 프로젝트 연결이 필요하면 WSL `cwd`와 등록된 프로젝트 경로가 같은 표기인지 확인한다. `/home/...` 경로에서는 Git/worktree 기능을 별도로 기대하지 않는다.
5. 각 테스트에서 AgentDock 세션, Claude 훅 전달, Supervisor 연결 상태를 확인한다. PowerShell에서 별도로 실행하는 경우에는 AgentDock 세션이 자동 생성되는지와 무관하게 훅 이벤트 전달 여부를 따로 확인한다.
