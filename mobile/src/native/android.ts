// Native (Capacitor Android) side of the transport and the credential store.
//
// The computer serves HTTPS with a self-signed certificate that must match the SHA-256 fingerprint
// from the pairing QR (desktop/docs/REMOTE_API.md §1) and sends no CORS headers. Inside the
// Capacitor WebView, requests therefore go through the `PinnedHttp` plugin
// (android/app/src/main/java/dev/agentdock/mobile/PinnedHttpPlugin.kt), which accepts the
// connection only when the leaf certificate DER hashes to the expected fingerprint. Tokens are
// kept by the `SecureStore` plugin, encrypted with a non-exportable Android Keystore key.

import { Capacitor, registerPlugin } from "@capacitor/core";
import { ApiError, type FetchLike } from "../api/client";
import { normalizeFingerprint } from "../api/pairing";
import type { SecretStore } from "../auth/vault";

interface NativeResponse {
  status: number;
  headers: Record<string, string>;
  body: string;
}
export interface PinnedHttpPlugin {
  request(o: { url: string; method: string; headers: Record<string, string>; body: string | null; fingerprint: string; timeoutMs: number }): Promise<NativeResponse>;
}
export interface SecureStorePlugin {
  get(o: { key: string }): Promise<{ value: string | null }>;
  set(o: { key: string; value: string }): Promise<void>;
  remove(o: { key: string }): Promise<void>;
}

const PinnedHttp = registerPlugin<PinnedHttpPlugin>("PinnedHttp");
const SecureStore = registerPlugin<SecureStorePlugin>("SecureStore");

export function isNativeAndroid(): boolean {
  return Capacitor.isNativePlatform() && Capacitor.getPlatform() === "android";
}

function plainHeaders(h: HeadersInit | undefined): Record<string, string> {
  const out: Record<string, string> = {};
  if (!h) return out;
  new Headers(h).forEach((v, k) => (out[k] = v));
  return out;
}

/** Plugin errors carry a `code` set by the Kotlin side. */
function toApiError(e: unknown): ApiError {
  const code = (e as { code?: string })?.code;
  const msg = (e as { message?: string })?.message ?? "";
  if (code === "CERT_MISMATCH") return new ApiError("certificate_mismatch", "인증서 지문 불일치", null);
  if (code === "TIMEOUT") return new ApiError("timeout", "컴퓨터 응답 시간이 초과됐습니다", null);
  if (code === "BAD_REQUEST") return new ApiError("bad_response", msg || "요청을 만들 수 없습니다", null);
  return new ApiError("network", "컴퓨터에 연결할 수 없습니다", null);
}

/**
 * A FetchLike bound to one certificate fingerprint. The native call cannot be cancelled, so an
 * abort (screen hidden, client timeout) settles the JS promise right away and the native request
 * ends at its own timeout; its late result is ignored.
 */
export function pinnedFetch(fingerprint: string, plugin: PinnedHttpPlugin = PinnedHttp): FetchLike {
  let fp: string | null = null;
  try {
    fp = normalizeFingerprint(fingerprint);
  } catch {
    fp = null; // malformed → fail closed below
  }
  return (input, init = {}) => {
    if (!fp) return Promise.reject(new ApiError("certificate_mismatch", "QR의 인증서 지문 형식이 올바르지 않습니다", null));
    const signal = init.signal;
    if (signal?.aborted) return Promise.reject(new DOMException("aborted", "AbortError"));
    // Generous native timeout: the client's own timer decides first (long poll: wait + 10 s).
    const call = plugin.request({
      url: input,
      method: init.method ?? "GET",
      headers: plainHeaders(init.headers),
      body: typeof init.body === "string" ? init.body : null,
      fingerprint: fp,
      timeoutMs: 40_000,
    });
    return new Promise<Response>((resolve, reject) => {
      const onAbort = () => reject(new DOMException("aborted", "AbortError"));
      signal?.addEventListener("abort", onAbort, { once: true });
      call.then(
        (r) => {
          signal?.removeEventListener("abort", onAbort);
          resolve(new Response(r.status === 204 || r.status === 304 ? null : r.body, { status: r.status, headers: r.headers }));
        },
        (e) => {
          signal?.removeEventListener("abort", onAbort);
          reject(toApiError(e));
        },
      );
    });
  };
}

export class KeystoreSecretStore implements SecretStore {
  constructor(private plugin: SecureStorePlugin = SecureStore) {}
  async get(id: string) {
    return (await this.plugin.get({ key: id })).value ?? null;
  }
  async set(id: string, secret: string) {
    await this.plugin.set({ key: id, value: secret });
  }
  async delete(id: string) {
    await this.plugin.remove({ key: id });
  }
}
