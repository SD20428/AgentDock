# Contributing to AgentDock

한국어와 영어 이슈·PR을 환영합니다. 개인 프로젝트이므로 응답·수정·병합 일정은 보장하지 않습니다.
기여하는 코드는 프로젝트의 [MIT 라이선스](LICENSE)로 제공하며, 제공할 권한이 있는 코드만 제출하세요.
외부 코드·에셋의 기존 라이선스와 고지는 유지합니다. 별도 기여자 계약(CLA)은 요구하지 않습니다.

## 작업 흐름

1. 기존 이슈와 문서를 확인합니다. 큰 기능·구조 변경은 먼저 이슈로 범위를 논의합니다.
2. 브랜치에서 한 가지 문제를 해결합니다. 사용자 데이터, 실제 자격 증명, 개인 설정은 커밋하지 않습니다.
3. 변경 범위에 맞는 검증을 실행하고 결과와 실행하지 못한 검증을 PR에 적습니다.
4. UI·API·권한·데이터 형식이 바뀌면 관련 문서도 수정합니다.

의존성 설치는 `npm ci`를 사용하고 의존성을 변경한 경우 lockfile을 함께 갱신하세요.
Node.js 22.12+, Rust stable 1.90+가 필요합니다. Android는 JDK 21 / SDK 36이 필요합니다.

## 검증

데스크톱 프런트엔드 (`desktop/`):

```sh
npm ci
npm test
npm run build
```

Rust (`desktop/src-tauri/`, Linux headless):

```sh
cargo fmt --check
cargo clippy --locked --no-default-features --all-targets -- -D warnings
cargo test --locked --no-default-features --no-fail-fast
```

Windows에서는 기본 GUI 기능으로 `cargo clippy --locked --all-targets -- -D warnings`,
`cargo test --locked --no-fail-fast`를 실행합니다. Linux 성공은 Windows GUI 검증을 대신하지 않습니다.

모바일 (`mobile/`):

```sh
npm ci
npm test
npm run typecheck
npm run build
```

Android 코드를 변경했다면 `npm run android:apk`와 실제 기기 페어링·취소·인증서 불일치 검증도 필요합니다.
루트에서는 `python3 scripts/check-publication.py`로 기본 공개 파일 검사를 실행할 수 있습니다.
유지관리용 검사 기록은 [공개 준비 현황](docs/OPEN_SOURCE_READINESS.md)에 있습니다.

## 리뷰 기준

- 최소 권한, 승인 경계, 로그 마스킹을 유지합니다. UI 검증만으로 백엔드 권한 검사를 대체하지 않습니다.
- 버그 수정에는 가능하면 재현 사례를 포함합니다. 민감정보는 합성 데이터로 바꿉니다.
- 가져온 코드·이미지·폰트는 출처, 라이선스, 수정 여부를 기록합니다.
- AI 도구를 사용했어도 기여자가 변경 내용과 테스트, 코드 출처를 검토합니다.
- 취약점은 공개 이슈에 올리지 않고 [보안 정책](SECURITY.md)을 따릅니다.

[행동 규칙](CODE_OF_CONDUCT.md)은 이슈, PR 및 프로젝트 대화에 적용됩니다.
