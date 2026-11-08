# AgentDock

터미널 작업과 AI 에이전트의 진행 상황을 한곳에서 확인하는 데스크톱 앱입니다.
프로젝트별 관리 AI, 작업 트리, Git worktree, 승인 흐름과 실행 기록을 제공합니다.

**개발 중인 개인 프로젝트입니다.** 지원 환경과 알려진 제한 사항을 확인하고 사용하세요.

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

## 사용법과 개발

- [사용법](desktop/docs/usage.md) · [데스크톱 개발](desktop/README.md) · [모바일 개발](mobile/README.md)
- [기여 안내와 테스트 명령](CONTRIBUTING.md)
- [보안 및 데이터 처리](desktop/docs/SECURITY.md) · [보안 안내](SECURITY.md)

## 운영 방침

개인적으로 개발하고 사용하는 프로젝트입니다. 필요한 분은 MIT 라이선스 조건에 따라
자유롭게 사용·수정·배포할 수 있습니다. 버그와 개선 제안은
[GitHub Issues](https://github.com/SD20428/AgentManageDock/issues)에 남길 수 있고 PR도 환영합니다.
응답·수정·병합이나 지속적인 유지보수는 보장하지 않습니다. 별도 고객지원 채널은 운영하지 않습니다.

## 라이선스

[MIT](LICENSE). Copyright (c) 2026 SD20428 and contributors.
외부 구성 요소는 각자의 라이선스를 따릅니다. [외부 구성 요소 안내](THIRD_PARTY_NOTICES.md)를 참고하세요.
