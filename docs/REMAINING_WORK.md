# AgentDock 수정 및 검증 작업 목록

작성일: 2026-11-06 · 확인 기준 커밋: `5ef1baf` (`re`)

## 현재 상태와 작업 원칙

앞선 완성도 평가는 Round 4 시점의 검토를 기준으로 했다. 현재 저장소에는 Round 5 수정 결과가 추가되어 있으므로, 당시 발견한 6건을 그대로 미수정 결함으로 취급하면 안 된다.

[종합 검토 문서 §7](REVIEW_STATUS_AND_ACTIONS_2026-11-06.md#7-처리-결과-round-5-2026-11-06)과 [테스트 기록](TEST_PLAN.md)에 따르면 R-01–R-06은 수정되었고 Linux headless 테스트 89개가 통과했다. 이는 기존 기록이며, 이 작업 목록 작성 중 테스트를 다시 실행한 것은 아니다. Windows GUI 및 배포 검증은 아직 남아 있다.

목표는 새로운 기능 추가보다 현재 기능의 정확성과 대상 플랫폼의 동작을 확인하는 것이다. 아래 미완료 항목은 확인된 코드 결함과 구분되는 **검증 및 검증 결과에 따른 수정 작업**이다. 실패를 재현한 경우에만 해당 구현을 수정하고 회귀 테스트를 추가한다.

## 1. 기존 수정 사항: 완료 기록 유지 및 대상 플랫폼 재검증

| ID | 수정 대상 | Round 5 기록 | 다음 확인 사항 |
|---|---|---|---|
| R-01 | 관찰 세션의 프로젝트별 로그 누락 | 저장 전 프로젝트 귀속, 기존 null 이벤트 조회·내보내기·삭제 필터 수정 | Windows 일반 프로젝트와 외부 linked worktree에서 프로젝트 로그 범위 확인 |
| R-02 | 이전 실행의 서브에이전트·도구 정보 혼입 | 이전 lifecycle metadata 적용 차단, 실행 단위 metadata 초기화 | GUI에서 종료·재개 후 이전 에이전트가 실행 중으로 나타나지 않는지 확인 |
| R-03 | 복원 후 진행률 소실 | progress·마지막 적용 시각·lifecycle 복원 | 파일 DB 재개방 후 GUI 진행률 유지, 구버전 스냅샷 호환 확인 |
| R-04 | 재연결 후 RUNNING/live=false 불일치 | observed 세션의 유효한 현재 이벤트 수신 시 live 복구 | 실제 Supervisor 재시작 후 hook 수신으로 화면·알림·활성 세션 판단 복구 확인 |
| R-05 | Supervisor 중복 시작 경쟁 | 코어 초기화 전 OS 파일 잠금 | Windows 동시 시작·강제 종료·재시작에서 단일 소유권 확인 |
| R-06 | RPC 입력·큐·동시 요청 제한 부족 | 프레임 상한, 인증 timeout, bounded queue, 바이트 회계, 동시 요청 제한 | Windows GUI와 느린 소비자 환경에서 정상 응답·메모리·재연결 확인 |

이 6건의 상세 원인과 수정 요구사항은 [기존 검토 문서](REVIEW_STATUS_AND_ACTIONS_2026-11-06.md)에 보존한다. 재검증에 실패하면 해당 ID를 다시 열고 실패 커밋·재현 절차·로그를 기록한다.

## 2. 우선순위 P1: 배포 전 필수 작업

### A. 프런트엔드 및 Windows 빌드·테스트

- [ ] 검증할 릴리스 후보 커밋을 하나 지정한다.
- [x] Node.js 사용 가능 환경에서 `npm ci`, `npm test`, `npm run build`를 실행한다. — CI `5ef1baf`: vitest 19/19 (Linux·Windows), `npm run build`는 Linux만 실행
- [ ] Windows에서 `src-tauri`를 작업 디렉터리로 `cargo clippy --all-targets -- -D warnings`, `cargo test`를 실행한다. — CI `5ef1baf`: clippy PASS, `cargo test` **FAIL** (lib 62/63) → Round 6 수정, 재실행 대기
- [ ] 저장소 루트에서 `npx tauri build --no-bundle`로 실제 GUI 실행 파일을 빌드한다. — CI에서 앞 단계 실패로 건너뜀; 이제 실패와 무관하게 실행하고 exe를 artifact로 보관
- [ ] Windows 전용 테스트 바이너리가 0개 실행으로 끝나지 않는지 확인한다. WSL 관련 테스트의 실행/건너뜀도 기록한다. — CI `5ef1baf`에서는 lib 실패로 **실행되지 않음**; `--no-fail-fast` 추가
- [ ] 빌드·타입·플랫폼 오류가 나오면 수정하고 실패한 검사 및 영향받은 회귀 검사를 다시 실행한다. — 경로 별칭(8.3/심볼릭 링크) 결함 수정 + 회귀 테스트, Linux 재실행 PASS; Windows 재실행 대기

완료 조건: 동일 커밋에서 프런트엔드와 Windows 기본 feature 빌드·테스트가 통과하고 결과 로그를 남긴다. Linux PASS를 Windows PASS로 대체하지 않는다.

### B. GUI 상태 정확성과 장애 복구

- [ ] `scripts/e2e-cdp.mjs`로 최신 release 실행 파일의 GUI E2E를 실행한다.
- [ ] R-01–R-04의 화면 결과를 확인한다: 프로젝트 로그, 서브에이전트, 저장 진행률, 재연결 상태.
- [ ] 작업 실행 중 GUI 종료·재실행 후 세션 유지, scrollback 및 실시간 출력 복구를 확인한다.
- [ ] 외부 Claude 세션 실행 중 Supervisor 종료·재시작 후 다음 hook으로 observed 상태가 복구되는지 확인한다.
- [ ] managed 프로세스는 재부착 가능한 것으로 오인하지 않도록 실제 생존/종료와 표시 정책을 확인한다.
- [ ] 잘못된 JSON, 중복·지연 이벤트, 연결 끊김이 있어도 UI가 중단되거나 허위 진행률을 표시하지 않는지 확인한다.
- [ ] Windows에서 동시 GUI 시작, RPC 출력 과부하, 느린 클라이언트 후 정상 복구를 확인한다.

완료 조건: 화면의 상태·진행률·실행 여부가 코어 및 저장 데이터와 일치하며, 오류 발생 후 사용자에게 연결 상태가 명확히 보인다.

### C. 실제 도구 연동

- [ ] 테스트 프로필에서 Settings를 통한 Claude hook 설치·해제를 확인한다. 기존 설정 보존과 백업도 검사한다.
- [ ] 실제 Claude에서 도구 호출, 서브에이전트, 입력/승인 대기, resume, SessionEnd를 확인한다.
- [ ] 실제 `codex exec --json` 실행으로 시작·도구·파일 변경·완료·오류 이벤트를 확인한다. — codex-cli 0.167.0 읽기 전용 실행으로 시작·도구·메시지·완료 PASS (fixture `codex-0.167-real.jsonl`); 파일 변경·오류는 쓰기 권한 실행이 권한 정책에 막혀 NOT RUN
- [ ] Training JSONL 50 epoch 예제로 진행률·loss·완료/실패 표시를 확인한다.
- [ ] 실제 PyTorch `SummaryWriter`, TF2 `tf.summary` 파일 추적과 지표 표시를 확인한다. — PyTorch PASS (torch 2.15.0+cpu, Linux headless, 화면 미확인); TF2 미설치로 NOT RUN
- [ ] 총 epoch/step이 없는 로그에는 임의의 진행률이 표시되지 않는지 확인한다. — 코어 PASS (실제 PyTorch 로그 포함, `progress = null`); 화면 미확인

완료 조건: 도구 버전, 실행 명령, 입력/출력 예시와 화면 증거를 남긴다. fixture 통과를 실제 CLI/writer 호환 검증으로 기록하지 않는다. 실제 연동에서 실패하면 어댑터를 수정하고 해당 출력의 비밀정보를 제거한 fixture를 추가한다.

### D. 설치·트레이·알림·데이터 보호

- [ ] 트레이의 열기, GUI만 종료, 세션 포함 전체 종료를 실제 클릭하여 확인한다.
- [ ] 실패·완료·승인 필요 Windows 토스트를 눈으로 확인하고, 유형 비활성화와 반복 제한을 확인한다.
- [ ] `npx tauri build`로 생성한 설치 패키지를 새 사용자 환경에서 설치·실행·제거한다.
- [ ] 제거 시 사용자 데이터 보존 정책이 실제 동작과 일치하는지 확인한다.
- [ ] Windows AppData 접근 권한과 테스트 비밀정보의 DB·내보내기·UI 마스킹을 확인한다.
- [ ] AgentDock 자체의 외부 통신 여부를 확인하되 사용자가 실행한 shell/AI 프로세스와 분리해서 기록한다.

완료 조건: 설치부터 종료·제거까지 정상 동작하고, 원본 프로젝트 및 사용자 설정을 훼손하지 않는다. 실제 사용자 프로필의 hook 설정 변경은 명시적 동의 범위에서만 수행한다.

## 3. 우선순위 P2: 성능 및 반복 검증 체계

### E. 성능 측정과 필요한 최적화

- [ ] 최소 5개 세션의 고출력과 hook 이벤트를 함께 발생시킨다.
- [ ] 로컬 이벤트 수신부터 UI 표시까지 p95 지연을 측정한다. 목표는 1초 이내다.
- [ ] GUI와 Supervisor 메모리를 각각 측정하고 자식 AI/학습 프로세스 사용량을 분리한다.
- [ ] 터미널 표시/숨김, 페이지 전환, 재연결, 느린 소비자 발생 후 응답성과 메모리 회복을 기록한다.
- [ ] 기준을 넘는 경우 병목을 확인한 후 이벤트 배칭·렌더링·큐 처리를 수정하고 같은 조건으로 재측정한다.

완료 조건: 부하 조건·측정 시간·표본 수·p95·메모리 기록이 있다. 측정하지 않은 성능 수치나 근거 없는 메모리 합격 기준을 만들지 않는다.

### F. CI 실행 및 문서 정합성

- [x] 이미 추가된 `.github/workflows/ci.yml`의 `linux-headless`, `windows-gui`를 실제 실행한다. — run 42206868184 (`5ef1baf`): linux-headless PASS, windows-gui FAIL
- [ ] 실패하는 의존성 설치·빌드·테스트를 수정하고 두 job의 성공 실행 링크를 남긴다. — 수정은 작업 트리에 있음, 성공 실행 링크 없음
- [ ] CI에 포함되지 않는 GUI E2E·설치·트레이·토스트 검증은 수동 결과로 별도 기록한다.
- [x] `TEST_PLAN.md`에 커밋, OS, 도구 버전, 명령, 결과 및 미실행 사유를 갱신한다. — 상단 요약표, Round 6
- [x] `README.md`의 지원/검증 상태와 실제 완료 항목을 맞춘다.
- [x] `RELEASE_CHECKLIST.md`의 G15 부분 검증도 배포 판단에 포함되도록 마지막 판단 문구를 정합적으로 수정한다. 현재 G2–G14 실행만 언급하는 문구로 보안 확인이 빠지지 않게 한다.

완료 조건: workflow 파일의 존재와 CI 성공을 구분하고, 과거 커밋의 PASS를 새 릴리스 증거로 재사용하지 않는다.

## 4. 실행 순서 및 완료 기록

권장 순서: **A 빌드·테스트 → B GUI/복구 → C 실제 연동 → D 설치/운영 → E 성능 → F 증거 및 배포 판단 정리**. CI 실행은 A와 함께 시작할 수 있다.

각 실패는 다음 양식으로 기록한다.

| 항목 | 기록할 내용 |
|---|---|
| 작업 ID | R-01–R-06 재발 또는 A–F의 세부 작업 |
| 기준 | 커밋, OS, 도구 버전 |
| 재현 | 실행 명령, 입력, 기대 결과, 실제 결과 |
| 수정 | 원인, 변경 파일, 회귀 테스트 |
| 검증 | PASS / FAIL / NOT RUN, 로그·스크린샷·CI 링크 |
| 미완료 사유 | 환경 부족, 외부 도구 부재, 남은 결함 등 |

최종 배포 판단은 [RELEASE_CHECKLIST.md](RELEASE_CHECKLIST.md)의 G1–G15를 같은 후보 커밋에서 확인한 뒤 기록한다. 부분 실행은 세부 항목별 PASS/FAIL/NOT RUN으로 분리한다. 이 문서는 작업 목록이며, 체크되지 않은 작업을 수행하거나 코드 수정을 완료했다는 의미가 아니다.

## 5. 진행 기록

| 작업 ID | 기준 | 재현 | 수정 | 검증 | 미완료 사유 |
|---|---|---|---|---|---|
| A (Windows `cargo test`) | `5ef1baf`, `windows-2025-vs2026` 20261030.294.1, rustc 1.99.1 | CI run 42206868184: `worktree_lifecycle_protects_original` 실패 (8.3 짧은 임시 경로 vs git 긴 경로). Linux에서 심볼릭 링크로 같은 유형 재현: 저장소 경로 별칭을 쓰면 "원본 저장소 밖" 보호를 우회해 worktree가 저장소 **안에** 생성됨 | `workspace/git.rs` `resolve`/`same_path`/`path_within`, `core/mod.rs` 프로젝트 판별; 회귀 테스트 `path_aliases_do_not_bypass_checks` (수정 전 FAIL → 후 PASS) | Linux 로컬 PASS 90; Windows NOT RUN | 새 CI 실행 필요 (커밋·push 전) |
| A, F (CI) | `.github/workflows/ci.yml` | 실패 한 건이 Windows 전용 통합 테스트 전체를 가림 | `--no-fail-fast`, `tauri build`를 항상 실행, exe artifact | NOT RUN | 같음 |
| A (프런트엔드) | 작업 트리, WSL Node 22.11.0 (`~/.local/node/bin`) | — | — | `npm test` 19/19, `npm run build` PASS | — |
| C (PyTorch) | torch 2.15.0+cpu, tensorboard 2.21.0 (다른 프로젝트 venv, 읽기 전용 사용) | `real_pytorch_summarywriter_log_follow` | 없음 (기존 어댑터로 통과) | PASS | 화면 미확인 |
| C (Codex) | codex-cli 0.167.0 | 읽기 전용 `codex exec --json` 1회, 출력 fixture화 | 없음 (기존 어댑터로 통과) | PASS `parses_real_codex_0_167_output` | 파일 변경·오류: 쓰기 권한 실행이 권한 정책으로 거부됨 |
| C (Claude, TF2) | — | — | — | NOT RUN | Claude 실행은 사용자 승인 필요, TF 미설치 |
| A (관찰) | 작업 트리, WSL | `tc07_two_agents_in_separate_worktrees` 8회 중 1회 실패 (`workspace_tests.rs:201`), 이후 7회 재현 안 됨 | 재현 안 되어 수정하지 않음 | — | CI에서 계속 관찰 |
| B, D, E | — | — | — | NOT RUN | GUI는 Windows 전용이고 이 PC의 Windows에는 Rust·Node.js·Build Tools가 없음 |
