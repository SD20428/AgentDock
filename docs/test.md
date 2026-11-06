# AgentDock 직접 테스트하기

이 문서는 사용자가 Windows에서 프로그램을 실행하고 기본 기능을 확인하는 안내서다. 아래 체크박스는 직접 실행한 뒤 표시한다. 문서 작성만으로 테스트를 통과한 것은 아니다.

## 1. 실행 환경 준비

GUI 테스트는 Windows PowerShell에서 진행한다. 현재 WSL 경로(`/home/sydhe/AgentManageDock`)에서 실행하는 Linux headless 테스트와 구분한다.

준비물:

- Windows 11 및 WebView2 Runtime
- Node.js와 npm — 저장소 README는 Node.js 20 이상을 안내하지만, 설치 시 패키지의 engine 요구사항도 확인한다.
- Rust MSVC 도구 체인
- Visual Studio Build Tools: **C++를 사용한 데스크톱 개발**, Windows SDK
- Git
- Python 3: 학습 데모 테스트를 할 경우

Windows PowerShell에서 확인한다.

```powershell
node --version
npm --version
rustc --version
cargo --version
git --version
```

명령이 인식되지 않으면 해당 도구 설치와 PATH를 확인한 뒤 PowerShell을 새로 연다. Python은 `py --version` 또는 `python --version`으로 확인한다.

### Windows 작업 폴더

테스트할 소스를 Windows 경로(예: `C:\dev\AgentManageDock`)에 준비한다. 아래 명령의 경로는 실제 위치로 바꾼다.

WSL의 소스를 복사한다면 현재 변경한 소스·설정·lock 파일도 포함한다. Linux에서 생성된 `node_modules`, `src-tauri/target`, `dist`는 복사하지 않고 Windows에서 다시 설치·빌드한다. 새로 clone하면 아직 커밋하지 않은 WSL 변경은 포함되지 않는다는 점도 확인한다.

```powershell
cd C:\dev\AgentManageDock
git rev-parse HEAD
npm ci
```

`npm ci`가 실패하면 오류부터 해결한다. 의존성 설치를 우회하려고 lock 파일을 삭제하지 않는다.

## 2. 프로그램 실행

### 개발 모드

프로젝트 루트의 PowerShell에서 실행한다.

```powershell
npm run tauri dev
```

최초 실행은 Rust 의존성 컴파일 때문에 시간이 걸릴 수 있다. 창이 열리면 대시보드와 세션 화면을 확인한다. 실행한 PowerShell은 로그 확인을 위해 열어 둔다.

`npm run dev`만 실행하면 프런트엔드 개발 서버만 시작된다. 데스크톱 IPC 기능까지 테스트하려면 `npm run tauri dev`를 사용한다.

### 실행 파일로 테스트

GUI 종료·재실행 테스트는 개발 서버와 분리된 실행 파일로 진행한다.

```powershell
cd C:\dev\AgentManageDock
npx tauri build --no-bundle
.\src-tauri\target\release\agentdock.exe
```

빌드가 성공한 뒤 실행한다. `--no-bundle`은 설치 프로그램을 만들지 않고 실행 파일을 빌드한다. 개발 모드와 release 앱을 동시에 띄우기보다 한 방식씩 테스트한다.

## 3. 기본 수동 테스트

아래 명령은 별도 PowerShell 창이 아니라 **AgentDock 세션 생성 화면의 명령 입력란**에 넣는다. 셸은 PowerShell, 모드는 일반 터미널을 선택한다. 작업 폴더는 존재하는 Windows 폴더를 지정한다.

### T1. 정상 실행 및 터미널 숨김

```powershell
1..10 | ForEach-Object { Write-Output "진행 중: $_ / 10"; Start-Sleep -Seconds 1 }
```

- [ ] 실행 중 상태와 세션별 출력이 보인다.
- [ ] 터미널 패널을 숨겨도 작업이 계속된다.
- [ ] 패널을 다시 열면 수집된 출력이 보인다.
- [ ] 약 10초 후 `COMPLETED`, 종료 코드 `0`이 표시된다.
- [ ] 이 명령은 구조화된 진행률을 제공하지 않으므로 임의의 퍼센트가 표시되지 않는다.

### T2. 비정상 종료

새 세션에서 실행한다.

```powershell
Write-Output "실패 테스트"; exit 7
```

- [ ] 상태가 `FAILED`로 바뀐다.
- [ ] 종료 코드 `7`이 표시된다.
- [ ] 이벤트 이력에서 해당 세션의 실패/종료 기록을 확인할 수 있다.

### T3. 다중 세션

T1 명령을 세션 이름 A/B/C로 각각 실행한다. 출력 문구에도 A/B/C를 넣으면 구별하기 쉽다.

- [ ] 각 세션의 출력과 종료 상태가 섞이지 않는다.
- [ ] 페이지 전환 중에도 수집이 계속된다.
- [ ] 기본 확인 후 5개 세션으로 늘려도 UI가 응답한다.

### T4. 사용자 중지

```powershell
1..60 | ForEach-Object { Write-Output "중지 테스트: $_"; Start-Sleep -Seconds 1 }
```

- [ ] 실행 중 중지 버튼을 누르면 작업이 종료된다.
- [ ] `STOPPED`가 표시된다.
- [ ] 중지 후 출력이 계속 증가하지 않는다.

### T5. GUI 종료 후 재연결

release 실행 파일에서 T4의 60초 명령을 시작한다. 트레이 또는 Settings의 **GUI 종료 (세션 유지)**를 선택하고, 60초가 지나기 전에 같은 실행 파일을 다시 연다.

- [ ] 새 앱이 기존 Supervisor에 연결한다.
- [ ] 실행 중이던 세션과 기존 출력이 보인다.
- [ ] 실시간 출력이 이어지고 최종 종료 상태가 표시된다.

이 검사는 GUI만 종료하는 검사다. **모두 종료 (세션 중지)**를 선택하거나 Supervisor를 종료하면 같은 결과를 기대하면 안 된다. 창의 X 버튼은 작업이 살아 있을 때 트레이 숨김으로 동작할 수 있으므로 GUI 프로세스 종료와 구분한다.

## 4. 프로젝트·Worktree·로그 테스트

중요한 작업 폴더 대신 별도 테스트용 Git 저장소를 사용한다. 아래 경로가 이미 있다면 새 이름을 선택한다.

```powershell
New-Item -ItemType Directory -Path C:\dev\agentdock-test-repo
cd C:\dev\agentdock-test-repo
git init
Set-Content README.md "AgentDock test repository"
git add README.md
git -c user.name="AgentDock Test" -c user.email="agentdock-test@example.invalid" commit -m "Initial test commit"
```

- [ ] Projects에서 테스트 저장소를 등록하고 브랜치가 표시되는지 확인한다.
- [ ] 해당 프로젝트를 선택하여 T1 세션을 실행한다.
- [ ] 프로젝트 이벤트 조회 및 JSONL 내보내기에 해당 세션 기록이 포함되는지 확인한다.
- [ ] Worktree 패널에서 새 브랜치와 저장소 바깥 경로를 지정하여 생성한다.
- [ ] Worktree를 작업 폴더로 선택한 세션이 올바르게 연결되는지 확인한다.
- [ ] 실행 중인 세션이 사용하는 Worktree 제거가 거부되는지 확인한다.
- [ ] 테스트 파일을 추가해 변경 사항이 있는 Worktree 제거도 거부되는지 확인한다.
- [ ] 세션 종료 및 변경 사항 정리 후 정상 제거되고 브랜치는 유지되는지 확인한다.
- [ ] 로그 삭제는 테스트 세션 범위로 실행하고, 다른 세션 기록은 남는지 확인한다.

Claude 관찰 세션의 프로젝트 귀속은 일반 managed 세션 검사와 별개다. 실제 Claude 연동을 사용한다면 같은 테스트 저장소에서 hook 이벤트가 프로젝트 로그에 포함되는지도 확인한다.

## 5. 학습 모니터링 테스트

Python 3가 필요하다. AgentDock의 세션 생성 화면에서 PowerShell과 **Training JSONL 모드**를 선택하고, 작업 폴더를 AgentDock 소스 루트로 지정한다. JSONL 파일 경로는 비워 stdout을 읽도록 한다.

### 정상 학습 데모

```powershell
py examples/train_demo.py --epochs 50 --delay 0.2
```

`py`를 사용할 수 없고 `python --version`이 Python 3로 확인되면 `py` 대신 `python`을 사용한다. 이 데모는 실제 모델을 학습하지 않으며 별도 Python 패키지도 필요 없다.

- [ ] Epoch가 50까지 증가한다.
- [ ] 명시적 epoch/total_epochs에 근거한 진행률이 표시된다.
- [ ] loss/accuracy 지표 및 그래프가 갱신된다.
- [ ] 최종 프로세스 종료와 학습 완료가 표시된다.

### 학습 실패 데모

```powershell
py examples/train_demo.py --epochs 50 --delay 0.2 --fail-at 10
```

- [ ] 10번째 epoch에서 실패가 보고된다.
- [ ] `FAILED`, 종료 코드 `1`, 모의 오류 메시지가 표시된다.
- [ ] 학습 성공으로 잘못 표시되지 않는다.

CSV/TensorBoard 및 실제 Claude/Codex 연동 절차는 [INTEGRATIONS.md](INTEGRATIONS.md)를 참고한다. 실제 AI CLI는 인증·설정이 필요하고 명령에 따라 파일 변경이나 사용 요금이 발생할 수 있으므로 테스트 프로젝트에서 의도한 명령으로 실행한다.

## 6. 자동 테스트

### Windows 프런트엔드

프로젝트 루트에서 각각 실행하고 종료 결과를 확인한다.

```powershell
cd C:\dev\AgentManageDock
npm test
npm run build
```

### Windows Rust 코어 및 플랫폼 테스트

```powershell
cd C:\dev\AgentManageDock\src-tauri
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
```

Windows 전용 테스트가 실제로 실행됐는지 테스트 수와 로그를 확인한다. WSL이 없는 환경에서 관련 검사가 건너뛰어졌다면 미검증으로 기록한다.

### WSL에서 코어만 확인

Windows GUI 준비 전에도 현재 WSL 작업 폴더에서 실행할 수 있다.

```bash
cd /home/sydhe/AgentManageDock/src-tauri
cargo fmt --check
cargo clippy --no-default-features --all-targets -- -D warnings
cargo test --no-default-features
```

이 명령은 Linux headless 검사다. 성공해도 Windows GUI, ConPTY, tray, toast, installer가 검증된 것은 아니다. Windows 전용 테스트 바이너리가 Linux에서 0개 실행되는 것도 구분한다.

## 7. GUI E2E 및 배포 전 확인

GUI E2E를 실행하려면 release 빌드를 먼저 완료한다. PowerShell 창 A에서:

```powershell
cd C:\dev\AgentManageDock
$env:WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS="--remote-debugging-port=9333"
.\src-tauri\target\release\agentdock.exe
```

앱이 열린 뒤 PowerShell 창 B에서:

```powershell
cd C:\dev\AgentManageDock
node scripts/e2e-cdp.mjs e2e-screens
```

E2E는 실제 앱을 조작하므로 기본 수동 테스트와 동시에 진행하지 않는다. 결과 로그와 생성된 화면 증거를 확인한다. 테스트 후 해당 앱과 디버깅용 PowerShell 창을 닫고 일반 실행으로 돌아간다.

정식 배포 전에는 [RELEASE_CHECKLIST.md](RELEASE_CHECKLIST.md)에 따라 설치 프로그램, 트레이 메뉴, 실제 토스트, 실제 CLI/writer 및 성능까지 확인한다. 기본 테스트 통과만으로 배포 검증이 끝난 것은 아니다.

## 8. 자주 막히는 부분

| 증상 | 확인 방법 |
|---|---|
| `npm`, `cargo` 명령을 찾지 못함 | Windows 측 설치와 PATH 확인, PowerShell 다시 실행 |
| `npm.ps1` 실행 정책 오류 | `npm.cmd ci`, `npm.cmd run tauri dev` 사용을 시도. 시스템 실행 정책을 무조건 완화하지 않음 |
| linker/Windows SDK 오류 | Visual Studio Build Tools의 C++ 도구·Windows SDK와 Rust MSVC 확인 |
| 패키지 engine 오류 | 오류에 표시된 Node.js 요구 버전과 현재 `node --version` 비교 |
| 브라우저 화면만 열리거나 IPC 실패 | `npm run dev`가 아닌 `npm run tauri dev`로 실행했는지 확인 |
| 창이 열리지 않거나 Supervisor 연결 실패 | 실행 터미널 로그와 앱 연결 상태 수집. runtime 파일의 인증 토큰은 공유하지 않음 |
| Python 스크립트를 못 찾음 | AgentDock 세션의 작업 폴더가 소스 루트인지 확인 |
| Linux 검사에는 Windows 테스트가 없음 | 예상되는 플랫폼 구분. Windows PowerShell에서 `cargo test` 별도 실행 |

## 9. 테스트 결과 기록

문제가 생기면 아래 양식과 오류 메시지를 함께 남긴다. 화면 캡처에는 토큰·비밀번호·개인 경로 등 민감정보가 포함되지 않도록 확인한다.

```text
테스트 날짜:
Git 커밋 / 커밋하지 않은 변경 여부:
OS / Node.js / Rust / 외부 CLI 버전:
실행 방식: 개발 모드 / release / WSL headless
테스트 항목: T1 / T2 / ...
입력한 명령과 작업 폴더:
재현 순서:
기대 결과:
실제 결과:
오류 로그 또는 화면:
결과: PASS / FAIL / NOT RUN
미실행 사유:
```

먼저 T1–T4로 기본 동작을 확인하고, 이어서 T5·프로젝트·학습 테스트를 진행하면 된다. 후속 수정 목록은 [REMAINING_WORK.md](REMAINING_WORK.md), 기존 검증 이력은 [TEST_PLAN.md](TEST_PLAN.md)를 참고한다.
