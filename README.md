# AgentDock

터미널 작업과 AI 에이전트의 진행 상황을 한곳에서 확인하는 데스크톱 앱입니다.
프로젝트별 관리 AI, 작업 트리, Git worktree, 승인 흐름과 실행 기록을 제공합니다.

**개발 중 / 공개 준비 단계입니다.** 구현 여부와 실제 환경 검증 여부는 다릅니다.
안정판 설치 파일이나 전체 플랫폼 지원을 보장하지 않습니다.

| 구성 | 기술 | 상태 |
| --- | --- | --- |
| [Desktop](desktop/README.md) | Tauri 2 · Rust · React | Windows 중심 개발. Linux는 headless 테스트 범위이며 최신 Windows GUI 검증은 별도 필요 |
| [Mobile](mobile/README.md) | React · Capacitor · Android | Android 네이티브 통신·보안 저장 구현. APK 및 실기기 검증 필요. 브라우저는 목업 전용 |

## 시작하기

필수: Node.js **22.12 이상**, npm, Rust **1.90 이상 stable**.
Windows 데스크톱은 MSVC 도구 체인, Visual Studio C++ Build Tools와 WebView2가 필요합니다.

```sh
cd desktop
npm ci
npm run tauri dev
```

모바일 화면을 목업으로 확인하려면 별도 터미널에서 실행합니다.

```sh
cd mobile
npm ci
npm run dev
```

Android 빌드는 JDK 21, Android SDK 36과 `ANDROID_HOME` 설정이 필요합니다.
[플랫폼 및 빌드 안내](mobile/docs/PLATFORM.md)를 확인하세요. iOS는 아직 지원하지 않습니다.

AI 기능은 사용자가 별도로 설치·인증한 Claude Code 또는 Codex CLI를 실행합니다.
해당 서비스의 계정·요금·사용 제한이 적용되며, AgentDock에 AI 이용권이 포함되지 않습니다.
실행한 셸과 에이전트는 사용자의 권한으로 동작하므로 테스트 프로젝트부터 시작하세요.

## 개발과 참여

- [기여 안내와 테스트 명령](CONTRIBUTING.md)
- [사용법](desktop/docs/usage.md) · [아키텍처](desktop/docs/ARCHITECTURE.md)
- [보안 신고 정책](SECURITY.md) · [보안 설계와 데이터 처리](desktop/docs/SECURITY.md)
- [행동 규칙](CODE_OF_CONDUCT.md)
- [공개 준비 현황](docs/OPEN_SOURCE_READINESS.md) · [라이선스 결정](docs/LICENSING.md)
- [릴리스 검증 기준](desktop/docs/RELEASE_CHECKLIST.md)

## 라이선스

프로젝트 라이선스는 아직 결정되지 않았습니다. 공개 전 루트 `LICENSE`와 패키지
메타데이터를 함께 확정해야 합니다. 이 저장소의 준비 문서는 라이선스 허여를 대신하지 않습니다.
외부 구성 요소는 각자의 라이선스를 따릅니다. [외부 구성 요소 검토](THIRD_PARTY_NOTICES.md)를 참고하세요.
