# Windows 실사용 검증 절차 (update_d.md D-02)

이 환경(WSL, GUI 빌드 불가)에서는 실행하지 못했습니다. Windows 11에서 아래를 수행하고 결과를 TEST_PLAN에 **대상 커밋·OS 빌드·CLI 버전**과 함께 기록하세요. 목업 렌더링·Linux 코어 통과와 구분합니다.

## 0. 후보 커밋 고정·빌드
```powershell
git checkout <commit>; cd desktop
npm ci; npm test; npm run build
cd src-tauri; cargo clippy --all-targets -- -D warnings; cargo test --no-fail-fast
cd ..; npx tauri build --bundles nsis
```
`cargo test`는 `failure_retry_cancel_and_recovery`를 병렬로 10회 이상 반복해 D-01 수정도 확인합니다(`for /L %i in (1,1,10) do cargo test --lib failure_retry`).

## 1. 프로젝트 작업 (실제 GUI)
1. 프로젝트 만들기(기존 저장소) → Git 탭에서 브랜치·변경 확인.
2. 관리 AI(Claude Code) 지정 → 목표 전달 → 작업 트리에 위임 작업 생성 확인.
3. 작업자 실행(worktree) → 결과 회수 → 관리 AI 후속 턴 → 작업 상세의 통합 검토(merge 미리보기).
4. 작업 취소·재시도: 취소한 실행이 **취소**(실패 아님)로 표시되는지.

## 2. AI 지원
설정에서 켜기 → 연결 테스트 → 실패 작업 진단 질문 → 조치 승인 → "해결 확인됨".

## 3. 수명주기
GUI 종료·재실행(실행 유지·재연결), 트레이, 알림, NSIS 설치·삭제, Supervisor 재시작 후 `unknown` 표시.

## 4. 핸드폰 연결
설정 → 핸드폰 연결 켜기 → Windows 방화벽 허용 → 같은 Wi-Fi의 핸드폰에서 QR 등록·조회·목표 전달·취소된 기기 거부.

## 5. 런타임별 범위
Claude Code / Codex 각각 위임·결과 회수 성공 여부와 CLI 버전. 런타임 선택 목록의 "검증 범위" 문구를 결과에 맞게 `orchestrator/runtime.rs`의 `verified_scope`에 갱신합니다.
