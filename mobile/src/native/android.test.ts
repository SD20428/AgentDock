import { describe, expect, it } from "vitest";
import { ApiError, RemoteClient } from "../api/client";
import { KeystoreSecretStore, pinnedFetch, type PinnedHttpPlugin, type SecureStorePlugin } from "./android";

const FP = "AB:".repeat(31) + "AB"; // 64 hex chars with separators
const okEnvelope = JSON.stringify({ api_version: 1, data: { app: "agentdock", api_versions: [1], pairing: "" } });

function plugin(impl: PinnedHttpPlugin["request"]): PinnedHttpPlugin & { calls: Parameters<PinnedHttpPlugin["request"]>[0][] } {
  const calls: Parameters<PinnedHttpPlugin["request"]>[0][] = [];
  return { calls, request: (o) => (calls.push(o), impl(o)) };
}

describe("pinned native transport", () => {
  it("sends the normalized fingerprint, method, headers and body to the plugin", async () => {
    const p = plugin(async () => ({ status: 200, headers: { "content-type": "application/json" }, body: okEnvelope }));
    const c = new RemoteClient({ baseUrl: "https://192.168.0.10:47821", token: "t0k", fetch: pinnedFetch(FP, p) });
    await c.hello();
    expect(p.calls[0].fingerprint).toBe("ab".repeat(32));
    expect(p.calls[0].url).toBe("https://192.168.0.10:47821/v1/hello");
    expect(p.calls[0].method).toBe("GET");
    expect(p.calls[0].body).toBeNull();
    await c.pair("ABCD-EF23", "폰", "android");
    expect(p.calls[1].method).toBe("POST");
    expect(JSON.parse(p.calls[1].body!)).toEqual({ code: "ABCD-EF23", device_name: "폰", platform: "android" });
    expect(p.calls[1].headers["content-type"]).toBe("application/json");
  });

  it("maps a certificate mismatch to its own error, not a network error", async () => {
    const p = plugin(async () => Promise.reject(Object.assign(new Error("x"), { code: "CERT_MISMATCH" })));
    const c = new RemoteClient({ baseUrl: "https://10.0.0.2:47821", fetch: pinnedFetch(FP, p) });
    const e = await c.hello().catch((x) => x);
    expect(e).toBeInstanceOf(ApiError);
    expect(e.code).toBe("certificate_mismatch");
    expect(e.outcomeUnknown).toBe(false);
  });

  it("maps network / timeout failures so outcomes stay unknown", async () => {
    for (const [code, want] of [["NETWORK", "network"], ["TIMEOUT", "timeout"]] as const) {
      const c = new RemoteClient({ baseUrl: "https://10.0.0.2", fetch: pinnedFetch(FP, plugin(async () => Promise.reject({ code }))) });
      const e = await c.hello().catch((x) => x);
      expect(e.code).toBe(want);
      expect(e.outcomeUnknown).toBe(true);
    }
  });

  it("passes HTTP error envelopes through (e.g. 401 device_revoked)", async () => {
    const body = JSON.stringify({ api_version: 1, error: { code: "device_revoked", message: "취소됨" } });
    const c = new RemoteClient({ baseUrl: "https://10.0.0.2", token: "t", fetch: pinnedFetch(FP, plugin(async () => ({ status: 401, headers: {}, body }))) });
    const e = await c.status("2026-11-08T00:00:00Z").catch((x) => x);
    expect(e.code).toBe("device_revoked");
  });

  it("refuses an invalid fingerprint without calling the computer", async () => {
    const p = plugin(async () => ({ status: 200, headers: {}, body: okEnvelope }));
    const e = await pinnedFetch("not-a-fingerprint", p)("https://10.0.0.2/v1/hello").catch((x) => x);
    expect(e.code).toBe("certificate_mismatch");
    expect(p.calls.length).toBe(0);
  });

  it("settles on abort even though the native call keeps running", async () => {
    const p = plugin(() => new Promise(() => {}));
    const ctrl = new AbortController();
    const r = pinnedFetch(FP, p)("https://10.0.0.2/v1/events", { signal: ctrl.signal }).catch((x) => x);
    ctrl.abort();
    expect((await r).name).toBe("AbortError");
  });
});

describe("Keystore secret store bridge", () => {
  it("round-trips through the plugin", async () => {
    const m = new Map<string, string>();
    const p: SecureStorePlugin = {
      get: async ({ key }) => ({ value: m.get(key) ?? null }),
      set: async ({ key, value }) => void m.set(key, value),
      remove: async ({ key }) => void m.delete(key),
    };
    const s = new KeystoreSecretStore(p);
    expect(await s.get("h1")).toBeNull();
    await s.set("h1", "secret");
    expect(await s.get("h1")).toBe("secret");
    await s.delete("h1");
    expect(await s.get("h1")).toBeNull();
  });
});
