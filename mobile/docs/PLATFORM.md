# 플랫폼 결정: Android 앱(Capacitor) + 지문 고정 HTTPS

결정일: 2026-11-08. [product.md](../product.md) §2의 "구현 전 플랫폼 결정" 기록입니다. 처음에는 PWA로 시작했지만, 컴퓨터 측 구현을 읽어 보니 브라우저로는 연결할 수 없어서 아래와 같이 바꿨습니다.

## 결정

- **실제 연결: Android 앱.** 같은 React 웹 빌드(`dist/`)를 Capacitor 8 셸로 감싸고, 컴퓨터와의 통신·인증 저장만 직접 작성한 네이티브 플러그인으로 처리합니다.
- **컴퓨터(desktop) 변경 없음.** 원격 API v1의 보안 모델(자체 서명 인증서 + QR 지문 고정)을 그대로 사용합니다.
- **브라우저/PWA:** 화면 확인과 목업 컴퓨터 전용입니다. 실제 컴퓨터에는 연결하지 않습니다.
- **iOS:** 같은 구조(Capacitor iOS + URLSession 지문 고정 + Keychain)로 확장할 수 있습니다. 하지만 Mac과 Xcode가 필요해 이번 범위에서 제외합니다.

## 근거: 컴퓨터 측 구현 (`desktop/src-tauri/src/remote/`)

| 사실 | 위치 | 브라우저에서의 결과 |
| --- | --- | --- |
| `rcgen` 자체 서명 인증서(SAN `agentdock.local`, `localhost`), 클라이언트는 DER SHA-256을 QR `fp`와 비교 | `tls.rs` | `fetch`는 인증서를 볼 수 없고 자체 서명 인증서를 거부함 |
| HTTP/1.1, 응답에 CORS 헤더 없음, `OPTIONS` 미처리, `/v1/*` 외 404 | `http.rs` | `Authorization` 헤더를 쓰는 교차 출처 요청은 사전 요청에서 실패. 컴퓨터가 웹 앱을 제공하지도 않음 |
| 주소는 LAN·사설망 IP, 호스트 이름 검증 안 함 | `REMOTE_API.md` §1 | 공인 인증서를 받을 수 없음 |

검토한 다른 선택지와 버린 이유:

- **B. 컴퓨터가 PWA를 제공:** desktop 변경이 필요합니다. 그래도 자체 서명 인증서라 브라우저 경고가 뜨고, 지문을 확인할 방법이 없습니다.
- **C. 공인 인증서와 CORS:** 중계 서버나 Tailscale HTTPS 같은 외부 구성과 desktop 변경이 필요합니다.
- **브라우저 경고를 수동으로 넘기기:** 같은 네트워크의 중간자를 막지 못해 쓰지 않습니다.

## 구조

| 부분 | 파일 | 내용 |
| --- | --- | --- |
| 지문 고정 HTTPS | `android/app/src/main/java/dev/agentdock/mobile/PinnedHttpPlugin.java` | `HttpsURLConnection`과 연결별 `X509TrustManager`. 서버 첫 인증서 DER의 SHA-256이 QR 지문과 정확히 같을 때만 연결합니다(상수 시간 비교). 공인 CA는 보지 않고 호스트 이름 검증도 생략합니다(API 규약). https·GET/POST만 허용하고, 리다이렉트를 따르지 않으며, 응답은 최대 8 MiB입니다. 오류는 `CERT_MISMATCH`/`TIMEOUT`/`NETWORK`/`BAD_REQUEST` 코드만 반환하고 헤더·본문을 담지 않습니다. 25초 long poll이 다른 호출을 막지 않도록 전용 스레드 풀을 씁니다 |
| 인증 저장 | `.../SecureStorePlugin.java` | Android Keystore의 추출 불가 AES-256-GCM 키로 기기 토큰을 암호화합니다(키 이름을 AAD로 결합). 앱 전용 SharedPreferences에는 암호문만 저장합니다. 복호화에 실패하면(키 소실) 미등록으로 처리합니다 |
| 백업 제외 | `AndroidManifest.xml`, `res/xml/data_extraction_rules.xml` | `allowBackup=false`, 클라우드 백업·기기 이전 모두 제외, 평문 HTTP 금지 |
| JS 브리지 | `src/native/android.ts` | `pinnedFetch(fp)`는 `FetchLike`이고, `KeystoreSecretStore`는 `SecretStore`입니다. 취소 신호가 오면 JS 쪽은 바로 끝나고, 네이티브 요청은 자체 시간 제한(40초) 뒤 결과가 버려집니다 |
| 등록 | `src/main.tsx` | Android 앱에서 `registerPinnedTransport`, Keystore 저장소를 쓰고 `platform: "android"`로 등록합니다. 서비스 워커는 등록하지 않습니다 |
| QR | `src/screens/Computers.tsx` | `BarcodeDetector`가 있으면 그것을, 없으면(Android WebView, iOS) jsQR로 카메라 화면을 인식합니다. 카메라 권한은 Capacitor가 요청합니다 |

인증서 지문이 다르면 `certificate_mismatch` 오류를 냅니다. 네트워크 오류와 구분해 "다시 등록 필요"로 표시하고 재시도하지 않습니다. 등록 중에는 QR의 다음 주소를 시도합니다.

## 빌드 (이 폴더에서)

필요한 것: JDK 21, Android SDK(platform 36, build-tools), `ANDROID_HOME`.

```sh
npm install
npm run android:apk      # = build → cap sync android → gradlew assembleDebug
# 결과: android/app/build/outputs/apk/debug/app-debug.apk
```

Android Studio를 쓰는 경우: `npm run android:sync` 후 `android/` 폴더를 엽니다.

## 검증 상태 (2026-11-08)

| 항목 | 결과 |
| --- | --- |
| JS 브리지 단위 테스트(가짜 플러그인) | 통과: 지문 정규화·전달, 오류 코드 변환, 401 전달, 잘못된 지문 차단, 취소 |
| Android 프로젝트 생성(`cap add android`) | 완료 |
| Java 플러그인 컴파일 / APK 빌드 | **미검증**: 이 환경에 Android SDK가 없고, SDK 설치(라이선스 동의)를 진행하지 않았습니다 |
| 실제 핸드폰 + 실제 컴퓨터 (LAN / Tailscale) | **미검증** |

## PWA로 실행할 때 (참고)

| 항목 | 처리 |
| --- | --- |
| 실제 컴퓨터 | 연결하지 않음(`pinning_unavailable`), Android 앱 안내 |
| 인증 저장 | 추출 불가 WebCrypto 키 + IndexedDB (`src/auth/vault.ts`). 목업 확인용 |
| 백그라운드 | 숨겨지면 연결을 끊고, 다시 보이면 인증·스냅샷·커서를 재확인(Android 앱도 같음). 푸시는 후속 범위 |
