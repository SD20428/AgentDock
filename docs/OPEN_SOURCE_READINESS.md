# 공개 준비 현황

점검일: 2026-11-08. 기준 HEAD: `1e8e912` + 이번 공개 준비 작업 트리.
**공개 준비 중이며 공개 승인·릴리스 인증을 뜻하지 않습니다.**
저장소 공개, 원격 설정 변경, push, 릴리스 배포는 이번 작업에서 실행하지 않았습니다.

## 준비한 항목

- 사용자 중심 README, 짧은 참여·보안 안내와 지원을 보장하지 않는 운영 방침.
- MIT 라이선스 및 desktop/mobile/Rust 메타데이터 적용. 저작권 표기: SD20428 and contributors.
- 이슈·PR 양식, CI 최소 읽기 권한. (Dependabot 버전 업데이트는 2026-11-13에 껐다)
- 모바일 웹 테스트·빌드, 공개 파일 사전 검사, Gitleaks 이력 검사를 CI에 추가.
- 로컬 자격 증명·에이전트 설정·DB·서명키·Android 산출물 제외 규칙.
- Node 요구사항 통일(.nvmrc·mobile engines 포함), Android 구현 상태, 원격 연결 보안 설명 정리.
- 개인 홈 경로가 들어간 현재 문서 정리, 설치 테스트의 사용자 경로 일반화.
- npm 및 Rust 라이선스 메타데이터 목록과 재생성 스크립트.

## 수행한 검사

| 검사 | 결과 및 한계 |
| --- | --- |
| 기본 패턴 검사 | 현재 공개 대상 파일 및 로컬 refs의 606개 Git blob 검사. 후보 0건. 제한적인 자체 패턴 검사 |
| Gitleaks 8.30.1 | 공식 아카이브 체크섬 검증 후 실행. 현재 공개 대상 파일 스냅샷 4건, 로컬 Git 이력 4건. 모두 아래 합성 테스트 데이터로 확인 |
| 이력 예외 재검사 | 정확한 4개 이력 fingerprint만 `.gitleaksignore`에 기록한 후 통과. 테스트 디렉터리 전체를 제외하지 않음 |
| npm 메타데이터 | 두 lockfile 288개 항목, license 필드 미확인 0개. 고지 원문·호환성 검토를 대신하지 않음 |
| Rust 메타데이터 | Cargo.lock 542개 외부 패키지, cargo fetch --locked 후 0개 UNKNOWN. 고지 원문과 호환성 검토는 별도 필요 |
| 검사 도구 검증 | 합성 토큰 검출·출력 마스킹·삭제된 과거 토큰 검출 확인. CI/Dependabot YAML 파싱, 새 문서 내부 링크, 제외 규칙, 목록 재생성 일치 및 git diff --check 통과 |
| 개인 경로 | 현재 문서의 실제 사용자 경로를 일반화. 과거 커밋의 경로와 작성자 이름·이메일은 그대로이며 소유자 검토 필요 |

Gitleaks 검출 위치는 `review.rs`의 `notes_validation`, `library_tests.rs`의 마스킹 검증,
`storage/mod.rs`의 `payload_secrets_never_stored_or_returned_raw`,
`event_integrity_tests.rs`의 `secrets_masked_on_every_event_path`입니다.
각 값은 짧은 고정 예시 문자열이며 테스트가 마스킹 결과를 검증합니다. 실제 서비스 키로 사용하지 마세요.
현재 스냅샷 검사에는 이력 fingerprint가 적용되지 않으므로 동일한 4개 합성 값이 보고됩니다.

검사 범위는 로컬에 존재하는 refs와 공개 대상 파일입니다. 원격 전용 refs, 삭제된 refs,
GitHub 첨부파일·릴리스·Actions 로그, 무시된 로컬 설정은 검사하지 않았습니다.
실제 유출을 발견하면 먼저 자격 증명을 폐기하고 이력 정리는 별도 계획으로 진행합니다.

## 공개 전에 완료할 항목

- [x] MIT 및 공개 계정명을 사용한 저작권 표기, LICENSE·패키지 메타데이터 적용.
- [ ] 업무·계약 코드, 외부 기여 및 이미지의 공개 권한을 확인한다.
- [ ] THIRD_PARTY_NOTICES의 검토를 끝내고 배포에 필요한 원문 고지를 수집한다.
- [ ] 개인 경로·실제 CLI fixture·Git 작성자 정보·과거 문서의 공개 범위를 확인한다.
- [ ] CI를 실제 GitHub에서 실행하고 결과를 확인한다.
- [ ] 공개할 정확한 커밋에서 다시 이력·파일 검사를 수행한다.

## 선택적인 개선

- 사용자 데이터가 없는 데모 스크린샷 추가.
- 필요할 때 GitHub 비공개 취약점 신고 기능 및 브랜치 보호 설정.

별도 신고 연락처·담당자·커뮤니티 운영 조직은 공개 조건이 아닙니다.
이슈·PR은 받을 수 있지만 응답·수정·병합 및 지속적인 유지보수는 보장하지 않습니다.

소스 공개와 실행 파일 배포는 별도 결정입니다. 개발 중 소스를 공개할 수 있지만 설치 파일
릴리스는 [기존 릴리스 기준](../desktop/docs/RELEASE_CHECKLIST.md)을 충족해야 합니다.
Windows GUI·설치·실제 AI CLI·Android APK·실기기 페어링 검증은 이번 문서 작업으로 통과 처리하지 않습니다.

## 재검사 명령 (저장소 루트)

```sh
python3 scripts/check-publication.py
python3 scripts/check-publication.py --history
python3 scripts/dependency-inventory.py
python3 scripts/rust-dependency-inventory.py
# 설치된 Gitleaks 8.30.1 사용
# --redact는 출력에서 검출 값을 숨깁니다.
gitleaks git --redact --log-opts=--all .
git diff --check
```

Rust 목록은 Python 3.11+와 로컬 Cargo registry 캐시를 사용합니다. 필요하면
`desktop/src-tauri/`에서 `cargo fetch --locked`로 캐시를 채운 뒤 재생성하세요.
캐시와 대상 플랫폼에 따라 결과가 달라지므로 CI에서 목록 일치를 강제하지 않습니다.

Gitleaks 예외는 검출별 근거를 확인하고 최소 fingerprint로 추가합니다. 검출을 없애기 위해
테스트·문서·lockfile을 통째로 제외하지 마세요. CI의 다운로드 버전과 SHA-256은 함께 갱신해야 합니다.

공식 안내: [Gitleaks](https://github.com/gitleaks/gitleaks),
[GitHub 비공개 취약점 신고 설정](https://docs.github.com/en/code-security/how-tos/report-and-fix-vulnerabilities/configure-vulnerability-reporting/configure-for-a-repository).

## 이번 작업의 실행 환경 한계

Linux 환경에 실행 가능한 Node.js가 없어 앱의 npm 테스트·빌드는 이번에 실행하지 않았습니다.
새 CI 작업은 작성 및 YAML 검증까지 완료했으며 GitHub에서 실행하지 않았습니다.
앱 기능 코드는 변경하지 않았습니다. 설치 테스트의 경로 변경은 Windows에서 실행 확인이 필요합니다.

## MIT 적용 및 운영 간소화 검증

LICENSE와 npm·Cargo 메타데이터 일치, 문서 링크, 의존성 목록 재생성 일치 및 공백 오류 검사가 통과했습니다.
공개 대상 321개 파일에 대한 기본 패턴 검사에서 후보는 발견되지 않았습니다.
이 변경은 문서와 라이선스 메타데이터에 한정되며 앱 기능 테스트 대상 변경은 없습니다.
