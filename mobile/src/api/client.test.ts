import { describe, expect, it } from "vitest";
import { ApiError, RemoteClient, normalizeBaseUrl } from "./client";
import { parsePairingLink } from "./pairing";

describe("client", () => {
  it("sends the token in a header only, never in the URL", async () => {
    const seen: { url: string; auth: string | null }[] = [];
    const c = new RemoteClient({
      baseUrl: "https://pc:1",
      token: "secret-token",
      fetch: async (url, init) => {
        seen.push({ url, auth: new Headers(init?.headers).get("Authorization") });
        return new Response(JSON.stringify({ events: [], next_cursor: "1", reset: false }));
      },
    });
    await c.events("0", 0);
    expect(seen[0].url).not.toContain("secret-token");
    expect(seen[0].auth).toBe("Bearer secret-token");
  });

  it("maps server errors and network failures", async () => {
    const err = new RemoteClient({
      baseUrl: "https://pc:1",
      token: "t",
      fetch: async () => new Response(JSON.stringify({ error: { code: "stale_version", message: "m", retryable: false } }), { status: 409 }),
    });
    await expect(err.capabilities()).rejects.toMatchObject({ code: "stale_version", status: 409 });
    const net = new RemoteClient({ baseUrl: "https://pc:1", token: "t", fetch: async () => { throw new TypeError("x"); } });
    const e = await net.capabilities().catch((x) => x);
    expect(e).toBeInstanceOf(ApiError);
    expect(e.outcomeUnknown).toBe(true);
    expect(e.message).not.toContain("t");
  });

  it("rejects URLs with credentials or other schemes", () => {
    expect(() => normalizeBaseUrl("https://u:p@pc")).toThrow();
    expect(() => normalizeBaseUrl("ftp://pc")).toThrow();
    expect(normalizeBaseUrl("https://pc:7443/")).toBe("https://pc:7443");
  });
});

describe("pairing link", () => {
  it("parses the QR payload", () => {
    const t = parsePairingLink("agentdock://pair?url=https%3A%2F%2F192.168.0.5%3A7443&code=483-921&name=%EC%A7%91PC");
    expect(t).toEqual({ baseUrl: "https://192.168.0.5:7443", code: "483921", computerName: "집PC" });
  });
  it("rejects other QR codes", () => {
    expect(() => parsePairingLink("https://example.com")).toThrow();
    expect(() => parsePairingLink("agentdock://pair?url=https%3A%2F%2Fpc")).toThrow();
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
