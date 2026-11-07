import { describe, expect, it } from "vitest";
import { MockComputer } from "../api/mock";
import { MemorySecretStore } from "../auth/vault";
import { AppStore, displayState } from "./store";
import { MemoryKV } from "./storage";

const BASE = "https://pc.local:7443";

function setup(opts: { mock?: MockComputer; kv?: MemoryKV; secrets?: MemorySecretStore } = {}) {
  const mock = opts.mock ?? new MockComputer({ pairingCode: "111111" });
  const kv = opts.kv ?? new MemoryKV();
  const secrets = opts.secrets ?? new MemorySecretStore();
  let n = 0;
  const store = new AppStore({
    kv,
    secrets,
    fetch: mock.fetch,
    waitSecs: 0,
    backoff: [0],
    newId: () => `req-${++n}`,
    // Tests never wait on timers: each sleep yields once.
    sleep: () => new Promise((r) => setTimeout(r, 0)),
  });
  return { mock, kv, secrets, store };
}

const until = async (f: () => boolean, label = "condition") => {
  for (let i = 0; i < 200; i++) {
    if (f()) return;
    await new Promise((r) => setTimeout(r, 1));
  }
  throw new Error(`timeout waiting for ${label}`);
};

async function paired() {
  const s = setup();
  await s.store.pair({ baseUrl: BASE, code: "111111", computerName: null }, "test phone");
  await until(() => s.store.getState().conn.status === "online", "online");
  return s;
}

describe("pairing (M-01)", () => {
  it("stores the token only in the secret store and goes online", async () => {
    const { store, kv, secrets } = await paired();
    const rec = store.getState().computers[0];
    expect(rec.baseUrl).toBe(BASE);
    expect(await secrets.get(rec.id)).toMatch(/^tok-/);
    for (const v of kv.m.values()) expect(v).not.toMatch(/tok-/);
    expect(Object.keys(store.getState().data.projects)).toContain("proj-web");
    store.stop();
  });

  it("distinguishes wrong and expired codes", async () => {
    const { store } = setup();
    await expect(store.pair({ baseUrl: BASE, code: "999999", computerName: null }, "p")).rejects.toMatchObject({ code: "pairing_code_invalid" });
    let t = Date.now();
    const mock = new MockComputer({ pairingCode: "222222", now: () => new Date(t) });
    const s2 = setup({ mock });
    t += 11 * 60_000;
    await expect(s2.store.pair({ baseUrl: BASE, code: "222222", computerName: null }, "p")).rejects.toMatchObject({ code: "pairing_code_expired" });
  });

  it("disconnect clears token, cache, pending and drafts and revokes on the computer", async () => {
    const { store, kv, secrets, mock } = await paired();
    const id = store.getState().selectedId!;
    store.saveDraft("proj-web", { goal: "g", acceptance: "", constraints: "" });
    const r = await store.disconnect(id, true);
    expect(r.revokedOnComputer).toBe(true);
    expect(mock.devices[0].revoked).toBe(true);
    expect(await secrets.get(id)).toBeNull();
    expect([...kv.m.keys()].filter((k) => k.includes(id))).toEqual([]);
    expect(store.getState().computers).toEqual([]);
  });
});

describe("connection (M-07)", () => {
  it("goes offline when the computer is unreachable and blocks requests", async () => {
    const { store, mock } = await paired();
    mock.offline = true;
    await store.connect();
    await until(() => store.getState().conn.status === "offline", "offline");
    expect(store.canControl).toBe(false);
    expect(store.getState().fromCache).toBe(true);
    await expect(
      store.submit({ request_id: "x", kind: "goal", project_id: "proj-web", expected_version: null, body: { goal: "a", acceptance: "", constraints: "" } }),
    ).rejects.toBeTruthy();
    expect(mock.executions.size).toBe(0);
    mock.offline = false;
    await until(() => store.getState().conn.status === "online", "back online");
    store.stop();
  });

  it("shows a revoked device as revoked and stops", async () => {
    const { store, mock } = await paired();
    mock.revokeAll();
    await until(() => store.getState().conn.status === "revoked", "revoked");
    expect(store.canControl).toBe(false);
  });

  it("reloads the snapshot when the cursor fell out of retention", async () => {
    const mock = new MockComputer({ pairingCode: "111111", retention: 3 });
    const { store } = setup({ mock });
    await store.pair({ baseUrl: BASE, code: "111111", computerName: null }, "p");
    await until(() => store.getState().conn.status === "online");
    store.stop();
    await store.loadBoard("proj-web");
    for (let i = 0; i < 6; i++) mock.tick();
    await store.connect();
    await until(() => {
      const b = store.getState().data.boards["proj-web"];
      const run = mock.runs.find((r) => r.status === "running" && r.project_id === "proj-web");
      return !!b && !!run && b.runs[run.id]?.version === run.version;
    }, "fresh board after reset");
    store.stop();
  });
});

describe("requests (M-04/M-05)", () => {
  const goal = (id: string) => ({ request_id: id, kind: "goal" as const, project_id: "proj-web", expected_version: null, body: { goal: "결제 개편", acceptance: "테스트 통과", constraints: "" } });

  it("double tap creates one job", async () => {
    const { store, mock } = await paired();
    const [a, b] = await Promise.all([store.submit(goal("r1")), store.submit(goal("r1"))]);
    expect(a.request.request_id).toBe(b.request.request_id);
    await store.resend("r1");
    expect(mock.executions.get("r1")).toBe(1);
    store.stop();
  });

  it("lost response → status check by request id, no duplicate execution", async () => {
    const { store, mock } = await paired();
    mock.dropResponses = 1;
    const p = await store.submit(goal("r2"));
    expect(displayState(p)).toBe("처리 확인 필요");
    await until(() => store.pendingOf("r2")?.phase === "sent", "status recovered");
    expect(displayState(store.pendingOf("r2")!)).toBe("접수됨");
    expect(mock.executions.get("r2")).toBe(1);
    store.stop();
  });

  it("a request lost before reaching the computer is marked not received and not auto-resent", async () => {
    const { store, mock } = await paired();
    mock.offline = true;
    const p = await store.submit(goal("r3"));
    expect(p.phase).toBe("unknown");
    mock.offline = false;
    await until(() => store.pendingOf("r3")?.phase === "not_received", "not received");
    expect(mock.executions.get("r3")).toBeUndefined();
    await store.resend("r3");
    expect(mock.executions.get("r3")).toBe(1);
    store.stop();
  });

  it("after an app restart an in-flight request is re-checked, not re-sent", async () => {
    const s = await paired();
    // The computer processes the request but the phone never gets the answer, then the app is killed.
    s.mock.dropResponses = 1;
    await s.store.submit(goal("r4"));
    s.store.stop();
    s.kv.set(`pending:${s.store.getState().selectedId}`, s.store.getState().pending.map((p) => ({ ...p, phase: "sending" })));
    const again = setup({ mock: s.mock, kv: s.kv, secrets: s.secrets });
    expect(again.store.pendingOf("r4")?.phase).toBe("unknown");
    await again.store.connect();
    await until(() => again.store.pendingOf("r4")?.phase === "sent", "rechecked");
    expect(s.mock.executions.get("r4")).toBe(1);
    again.store.stop();
  });

  it("same request id with a different body is refused locally", async () => {
    const { store } = await paired();
    await store.submit(goal("r5"));
    await expect(store.submit({ ...goal("r5"), body: { goal: "다른 목표", acceptance: "", constraints: "" } })).rejects.toMatchObject({ code: "request_id_conflict" });
    store.stop();
  });

  it("a control based on an outdated version is rejected and the board refreshed", async () => {
    const { store, mock } = await paired();
    await store.loadBoard("proj-web");
    const failed = mock.tasks.find((t) => t.status === "failed")!;
    const seenVersion = failed.version;
    mock.bumpTaskExternally(failed.id, "failed"); // desktop acted in between
    const p = await store.submit({ request_id: "r6", kind: "retry", project_id: "proj-web", expected_version: seenVersion, body: { task_id: failed.id, run_id: null } });
    expect(p.phase).toBe("error");
    expect(p.error?.code).toBe("stale_version");
    expect(store.getState().data.boards["proj-web"].tasks[failed.id].version).toBe(failed.version);
    store.stop();
  });

  it("an already answered approval is rejected", async () => {
    const { store, mock } = await paired();
    const ap = mock.attention.find((a) => a.kind === "approval")!;
    const ok = await store.submit({ request_id: "r7", kind: "approve", project_id: "proj-web", expected_version: ap.version, body: { attention_id: ap.id } });
    expect(displayState(ok)).toBe("완료");
    const dup = await store.submit({ request_id: "r8", kind: "approve", project_id: "proj-web", expected_version: ap.version, body: { attention_id: ap.id } });
    expect(dup.error?.code).toBe("already_handled");
    store.stop();
  });

  it("observed sessions cannot be stopped", async () => {
    const { store, mock } = await paired();
    const obs = mock.runs.find((r) => r.session_kind === "observed")!;
    expect(obs.controls.stop).toBe(false);
    const p = await store.submit({ request_id: "r9", kind: "stop", project_id: "proj-web", expected_version: obs.version, body: { run_id: obs.id } });
    expect(p.error?.code).toBe("not_supported");
    expect(obs.status).toBe("running");
    store.stop();
  });

  it("follows the request until the run finishes", async () => {
    const { store, mock } = await paired();
    const p = await store.submit(goal("r10"));
    expect(displayState(p)).toBe("접수됨");
    for (let i = 0; i < 10; i++) mock.tick();
    await until(() => displayState(store.pendingOf("r10")!) === "완료", "completed via events");
    store.stop();
  });

  it("drafts survive offline and are never submitted automatically", async () => {
    const { store, mock } = await paired();
    mock.offline = true;
    await store.connect();
    await until(() => store.getState().conn.status === "offline");
    store.saveDraft("proj-web", { goal: "초안", acceptance: "", constraints: "" });
    mock.offline = false;
    await until(() => store.getState().conn.status === "online");
    expect(store.getDraft("proj-web")?.goal).toBe("초안");
    expect(mock.executions.size).toBe(0);
    store.stop();
  });
});
