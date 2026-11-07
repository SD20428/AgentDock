import { describe, expect, it } from "vitest";
import { ApiError, RemoteClient, normalizeBaseUrl } from "./client";
import { MockComputer } from "./mock";
import { manualTarget, parsePairingPayload } from "./pairing";
import { transportFor } from "./transport";

const FP = "ab".repeat(32);

describe("client", () => {
  it("sends the token in a header only, never in the URL", async () => {
    const seen: { url: string; auth: string | null }[] = [];
    const c = new RemoteClient({
      baseUrl: "https://pc:47821",
      token: "dev.secret",
      fetch: async (url, init) => {
        seen.push({ url, auth: new Headers(init?.headers).get("Authorization") });
        return new Response(JSON.stringify({ api_version: 1, data: { cursor: "e.1", resync: false, items: [] } }));
      },
    });
    await c.events("e.0", 0);
    expect(seen[0].url).toBe("https://pc:47821/v1/events?cursor=e.0&wait=0");
    expect(seen[0].url).not.toContain("secret");
    expect(seen[0].auth).toBe("Bearer dev.secret");
  });

  it("maps server errors, stale_state details and network failures", async () => {
    const err = new RemoteClient({
      baseUrl: "https://pc",
      token: "t",
      fetch: async () =>
        new Response(JSON.stringify({ api_version: 1, error: { code: "stale_state", message: "m", current: { status: "running", current_run_id: "r2", updated_at: "x" } } }), { status: 409 }),
    });
    const e1 = await err.status("now").catch((x) => x);
    expect(e1).toMatchObject({ code: "stale_state", status: 409 });
    expect(e1.current.current_run_id).toBe("r2");
    const net = new RemoteClient({ baseUrl: "https://pc", token: "t", fetch: async () => { throw new TypeError("x"); } });
    const e2 = await net.status("now").catch((x) => x);
    expect(e2).toBeInstanceOf(ApiError);
    expect(e2.outcomeUnknown).toBe(true);
  });

  it("rejects an unexpected API version", async () => {
    const c = new RemoteClient({ baseUrl: "https://pc", token: "t", fetch: async () => new Response(JSON.stringify({ api_version: 2, data: {} })) });
    await expect(c.status("now")).rejects.toMatchObject({ code: "unsupported_version" });
  });

  it("returns a rejected write as a status, not an exception", async () => {
    const mock = new MockComputer({ pairingCode: "ABCD2345" });
    const anon = new RemoteClient({ baseUrl: "https://pc", fetch: mock.fetch });
    const { token } = await anon.pair("abcd-2345", "p", "test");
    const c = new RemoteClient({ baseUrl: "https://pc", token, fetch: mock.fetch });
    const t = mock.tasks.find((x) => x.status === "running" && x.current_run_id)!;
    const st = await c.submit({ request_id: "req-0001", kind: "retry", project_id: "proj-web", body: { task_id: t.id, expected_run_id: "old-run" } });
    expect(st.state).toBe("rejected");
    expect(st.errorCode).toBe("stale_state");
  });

  it("normalizes addresses to https with the default port", () => {
    expect(normalizeBaseUrl("192.168.0.10", 47821)).toBe("https://192.168.0.10:47821");
    expect(normalizeBaseUrl("https://pc:5000/")).toBe("https://pc:5000");
    expect(() => normalizeBaseUrl("http://pc")).toThrow();
    expect(() => normalizeBaseUrl("https://u:p@pc")).toThrow();
    expect(() => normalizeBaseUrl("https://pc/x")).toThrow();
  });

  it("the browser transport refuses real computers instead of connecting unpinned", async () => {
    const c = new RemoteClient({ baseUrl: "https://pc", fetch: transportFor(FP) });
    await expect(c.hello()).rejects.toMatchObject({ code: "pinning_unavailable" });
  });
});

describe("pairing payload", () => {
  const payload = (o: Record<string, unknown> = {}) =>
    JSON.stringify({ app: "agentdock", v: 1, hosts: ["192.168.0.10", "fd7a::1"], port: 47821, fp: FP.toUpperCase(), code: "ABCD-EF23", exp: "2099-01-01T00:00:00+09:00", ...o });

  it("parses the QR JSON (hosts in order, IPv6 bracketed)", () => {
    const t = parsePairingPayload(payload());
    expect(t.baseUrls).toEqual(["https://192.168.0.10:47821", "https://[fd7a::1]:47821"]);
    expect(t.code).toBe("ABCDEF23");
    expect(t.fingerprint).toBe(FP);
  });

  it("rejects foreign, expired or incomplete QR codes", () => {
    expect(() => parsePairingPayload("https://example.com")).toThrow();
    expect(() => parsePairingPayload(payload({ app: "x" }))).toThrow();
    expect(() => parsePairingPayload(payload({ exp: "2000-01-01T00:00:00Z" }))).toThrow(/만료/);
    expect(() => parsePairingPayload(payload({ fp: "abc" }))).toThrow();
  });

  it("manual entry needs address, code and fingerprint", () => {
    expect(manualTarget("10.0.0.2", "abcd-ef23", FP).baseUrls).toEqual(["https://10.0.0.2:47821"]);
    expect(() => manualTarget("10.0.0.2", "abcd-ef23", "")).toThrow();
  });
});

describe("uuid", () => {
  it("falls back when randomUUID is unavailable", async () => {
    const { uuid } = await import("../state/store");
    const orig = crypto.randomUUID;
    Object.defineProperty(crypto, "randomUUID", { value: undefined, configurable: true });
    try {
      expect(uuid()).toMatch(/^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/);
    } finally {
      Object.defineProperty(crypto, "randomUUID", { value: orig, configurable: true });
    }
  });
});
