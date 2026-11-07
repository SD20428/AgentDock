// How requests reach a computer. The computer's TLS certificate is self-signed and must be
// verified against the fingerprint from the QR (certificate pinning, REMOTE_API.md §1).
//
// A browser/PWA cannot do this: fetch() offers no access to the server certificate, rejects
// self-signed certificates, and the computer does not answer CORS preflights. So the default
// browser transport refuses real computers with a clear reason instead of connecting unverified.
// A native shell (e.g. Capacitor with a pinning HTTP plugin) provides a pinned FetchLike via
// `registerPinnedTransport`. See docs/PLATFORM.md.

import { ApiError, type FetchLike } from "./client";

export type PinnedFetchFactory = (fingerprint: string) => FetchLike;

let pinned: PinnedFetchFactory | null = null;

/** Called by a native shell at startup. */
export function registerPinnedTransport(f: PinnedFetchFactory | null) {
  pinned = f;
}

export function canPinCertificates(): boolean {
  return pinned !== null;
}

export function transportFor(fingerprint: string | null): FetchLike {
  if (pinned && fingerprint) return pinned(fingerprint);
  return async () => {
    throw new ApiError(
      "pinning_unavailable",
      "브라우저(PWA)에서는 컴퓨터의 자체 서명 인증서를 지문으로 확인할 수 없어 실제 컴퓨터에 연결하지 않습니다.",
      null,
    );
  };
}
