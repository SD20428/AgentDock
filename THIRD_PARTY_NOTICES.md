# Third-party review inventory

**검토용 목록입니다. 배포용 라이선스 고지 모음이 완성된 상태는 아닙니다.**
선택한 프로젝트 라이선스가 외부 구성 요소의 라이선스를 대체하지 않습니다.

| 대상 | 출처/확인 자료 | 남은 일 |
| --- | --- | --- |
| Desktop JavaScript | desktop/package-lock.json | 전이 의존성까지 원문·저작권·배포 포함 여부 검토 |
| Mobile JavaScript | mobile/package-lock.json | 전이 의존성 및 Android 번들 포함 여부 검토 |
| Rust / native | desktop/src-tauri/Cargo.lock | cargo metadata, 각 crate LICENSE/NOTICE 및 bundled SQLite/ring 등 검토 |
| Android | mobile/android/*.gradle, app/build.gradle, Gradle wrapper | Maven 의존성·생성 템플릿·wrapper 고지 검토 |
| Desktop icons | desktop/src-tauri/icons/ | 원작자·제작 방식·재배포 권한 확인 |
| Mobile icons and splash | mobile/public/icon.svg, mobile/android/app/src/main/res/ | 기본 템플릿/커스텀 에셋 출처 확인 |
| Product research | desktop/refer/ | 링크·요약의 출처와 인용 범위 검토; 제품명 사용이 제휴를 뜻하지 않음 |
| Real CLI fixtures | desktop/src-tauri/tests/fixtures/codex-*-real*.jsonl | 개인 경로·프롬프트·출력의 공개 가능 여부 확인 |

`scripts/dependency-inventory.py`는 두 npm lockfile의 라이선스 메타데이터를
`docs/dependency-inventory.json`으로 재생성합니다. `UNKNOWN`은 수동 확인 대상입니다.
`scripts/rust-dependency-inventory.py`는 Cargo.lock과 로컬 registry 캐시에서 Rust 목록을 재생성합니다.
메타데이터만으로 법적 호환성이나 고지 의무 충족을 보증할 수 없습니다.

배포 전 실제 설치 파일에 포함되는 모든 구성 요소의 원문과 필요한 NOTICE를 수집하고,
버전·출처·저작권·수정 여부를 기록해야 합니다. 자동 생성된 앱 아이콘도 출처 확인 대상입니다.
