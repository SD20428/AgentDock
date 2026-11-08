# 라이선스 결정 기록

상태: **소유자 결정 대기**. 이 문서는 라이선스가 아닙니다.

| 방향 | 후보 | 확인할 점 |
| --- | --- | --- |
| 상용·비공개 파생 제품 허용, 간단한 조건 | MIT | 저작권·허가문 고지 유지 |
| 상용 활용 허용, 명시적 특허 조항 | Apache-2.0 | 라이선스, 변경 표시 및 적용되는 NOTICE 고지 조건 |
| 배포하는 파생 저작물의 소스 공개 유지 | GPL-3.0 | 배포 방식과 의존성의 호환성 검토 |

원문: [MIT](https://choosealicense.com/licenses/mit/),
[Apache-2.0](https://www.apache.org/licenses/LICENSE-2.0),
[GPL-3.0](https://www.gnu.org/licenses/gpl-3.0.html).

확정 절차:

1. 권리자가 누구인지, 업무·계약으로 작성한 코드의 공개 권한이 있는지 확인합니다.
2. 의존성·복사한 코드·에셋의 조건과 선택한 라이선스의 호환성을 검토합니다.
3. 권리자 이름과 연도를 확인하여 루트 `LICENSE`에 정확한 원문을 추가합니다.
4. 두 `package.json` 및 lockfile 루트 메타데이터, Cargo.toml의 `license`를 일치시킵니다.
5. README의 결정 대기 문구와 이 문서를 갱신합니다.
6. 외부 기여의 라이선스 조건을 CONTRIBUTING에 명시합니다. 별도 CLA 도입 여부는 필요에 따라 결정합니다.

npm의 `private: true`는 우발적인 npm 배포를 막는 설정이므로 소스 공개를 위해 제거할 필요가 없습니다.
