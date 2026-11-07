import { describe, expect, it } from "vitest";
import type { FetchLike } from "../api/client";
import { MockComputer } from "../api/mock";
import { MemorySecretStore } from "../auth/vault";
import { AppStore, displayState } from "./store";
import { MemoryKV } from "./storage";

const FP = "cd".repeat(32);
const LAN = "https://192.168.0.10:47821";
const TS = "https://100.64.0.10:47821";

function setup(opts: { mock?: MockComputer; kv?: MemoryKV; secrets?: MemorySecretStore; reachable?: (url: string) => boolean } = {}) {
  const mock = opts.mock ?? new MockComputer({ pairingCode: "ABCD2345" });
  const kv = opts.kv ?? new MemoryKV();
  const secrets = opts.secrets ?? new MemorySecretStore();
  const pins: string[] = [];
  let n = 0;
  const store = new AppStore({
    kv,
    secrets,
    // Stands in for a pinned native transport; records which fingerprint it was asked to pin.
    transport: (fp, url): FetchLike => {
      pins.push(fp ?? "");
      return async (input, init) => {
        if (opts.reachable && !opts.reachable(url)) throw new TypeError("Failed to fetch");
        return mock.fetch(input, init);
      };
    },
    waitSecs: 0,
    backoff: [0],
    newId: () => `req-${String(++n).padStart(4, "0")}`,
    sleep: () => new Promise((r) => setTimeout(r, 0)),
  });
  return { mock, kv, secrets, store, pins };
}

const target = (code = "ABCD2345") => ({ baseUrls: [LAN, TS], code, fingerprint: FP, expiresAt: null });

const until = async (f: () => boolean, label = "condition") => {
  for (let i = 0; i < 300; i++) {
    if (f()) return;
    await new Promise((r) => setTimeout(r, 1));
  }
  throw new Error(`timeout waiting for ${label}`);
};

async function paired(o: Parameters<typeof setup>[0] = {}) {
  const s = setup(o);
  await s.store.pair(target(s.mock.pairingCode), "test phone");
  await until(() => s.store.getState().conn.status === "online", "online");
  return s;
}

const goal = (id: string, text = "결제 개편") => ({ request_id: id, kind: "goal" as const, project_id: "proj-web", body: { text, acceptance: "테스트 통과", constraints: "" } });

describe("pairing (M-01)", () => {
  it("pins the QR fingerprint, stores the token only in the secret store and goes online", async () => {
    const { store, kv, secrets, pins } = await paired();
    const rec = store.getState().computers[0];
    expect(rec.baseUrl).toBe(LAN);
    expect(pins.every((p) => p === FP)).toBe(true);
    const token = await secrets.get(rec.id);
    expect(token).toMatch(/^dev\d+\./);
    for (const v of kv.m.values()) expect(v).not.toContain(token!);
    expect(Object.keys(store.getState().data.projects)).toEqual(["proj-web", "proj-ml"]);
    store.stop();
  });

  it("falls back to the next QR address when the first is unreachable", async () => {
    const { store } = await paired({ reachable: (u) => u === TS });
    expect(store.getState().computers[0].baseUrl).toBe(TS);
    store.stop();
  });

  it("reports a wrong code and an expired QR", async () => {
    const { store } = setup();
    await expect(store.pair(target("ZZZZ9999"), "p")).rejects.toMatchObject({ code: "pairing_invalid" });
    await expect(store.pair({ ...target(), expiresAt: "2000-01-01T00:00:00Z" }, "p")).rejects.toMatchObject({ code: "pairing_expired" });
  });

  it("forget clears token, cache, pending and drafts on the phone", async () => {
    const { store, kv, secrets } = await paired();
    const id = store.getState().selectedId!;
    store.saveDraft("proj-web", { goal: "g", acceptance: "", constraints: "" });
    await store.forget(id);
    expect(await secrets.get(id)).toBeNull();
    expect([...kv.m.keys()].filter((k) => k.includes(id))).toEqual([]);
    expect(store.getState().computers).toEqual([]);
  });

  it("a read-only device cannot send requests", async () => {
    const { store, mock } = await paired({ mock: new MockComputer({ pairingCode: "ABCD2345", permission: "read" }) });
    expect(store.canControl).toBe(false);
    await expect(store.submit(goal("req-ro01"))).rejects.toMatchObject({ code: "forbidden" });
    expect(mock.executions.size).toBe(0);
    store.stop();
  });
});

describe("connection (M-07)", () => {
  it("goes offline when the computer is unreachable, blocks requests, recovers", async () => {
    const { store, mock } = await paired();
    mock.offline = true;
    await store.connect();
    await until(() => store.getState().conn.status === "offline", "offline");
    expect(store.canControl).toBe(false);
    expect(store.getState().fromCache).toBe(true);
    await expect(store.submit(goal("req-off1"))).rejects.toBeTruthy();
    mock.offline = false;
    await until(() => store.getState().conn.status === "online", "back online");
    expect(mock.executions.size).toBe(0);
    store.stop();
  });

  it("shows a revoked device as revoked and stops", async () => {
    const { store, mock } = await paired();
    mock.revokeAll();
    await store.connect();
    await until(() => store.getState().conn.status === "revoked", "revoked");
    expect(store.canControl).toBe(false);
  });

  it("follows change notices by refetching the changed project", async () => {
    const { store, mock } = await paired();
    await store.loadBoard("proj-web");
    const run = mock.runs.find((r) => r.status === "running" && r.kind === "task")!;
    mock.finishRun(run.id, "completed");
    await until(() => store.getState().data.boards["proj-web"].runs[run.id]?.status === "completed", "board refreshed");
    store.stop();
  });

  it("shows an announced shutdown differently from silence and reconnects when back", async () => {
    const { store, mock } = await paired();
    mock.announceOffline("shutdown"); // delivered on the next long poll, then the computer is gone
    await until(() => store.getState().conn.status === "offline", "offline");
    expect(store.getState().conn.message).toContain("종료");
    mock.offline = false;
    await until(() => store.getState().conn.status === "online", "back");
    store.stop();
  });

  it("resyncs after a supervisor restart (new cursor epoch)", async () => {
    const { store, mock } = await paired();
    store.stop();
    mock.restart();
    const t = mock.tasks.find((x) => x.status === "needs_approval")!;
    t.status = "pending";
    await store.connect();
    await until(() => store.getState().data.cursor?.startsWith(mock.epoch) === true && store.getState().data.projects["proj-web"].counts.approvals === 0, "resynced");
    store.stop();
  });
});

describe("requests (M-04/M-05)", () => {
  it("double tap creates one job", async () => {
    const { store, mock } = await paired();
    const [a, b] = await Promise.all([store.submit(goal("req-0101")), store.submit(goal("req-0101"))]);
    expect(a.request.request_id).toBe(b.request.request_id);
    expect([...mock.executions.values()]).toEqual([1]);
    store.stop();
  });

  it("lost response → status check by request id, no duplicate execution", async () => {
    const { store, mock } = await paired();
    mock.dropResponses = 1;
    const p = await store.submit(goal("req-0102"));
    expect(displayState(p)).toBe("처리 확인 필요");
    await until(() => store.pendingOf("req-0102")?.phase === "sent", "status recovered");
    expect(store.pendingOf("req-0102")!.status!.state).toBe("completed");
    expect([...mock.executions.values()]).toEqual([1]);
    store.stop();
  });

  it("a request that never reached the computer is marked not received and not auto-resent", async () => {
    const { store, mock } = await paired();
    mock.offline = true;
    const p = await store.submit(goal("req-0103"));
    expect(p.phase).toBe("unknown");
    mock.offline = false;
    await until(() => store.pendingOf("req-0103")?.phase === "not_received", "not received");
    expect(mock.executions.size).toBe(0);
    await until(() => store.canControl);
    await store.resend("req-0103");
    expect([...mock.executions.values()]).toEqual([1]);
    store.stop();
  });

  it("after an app restart an in-flight request is re-checked, not re-sent", async () => {
    const s = await paired();
    s.mock.dropResponses = 1;
    await s.store.submit(goal("req-0104"));
    s.store.stop();
    // The app died while the request was in flight.
    const sel = s.store.getState().selectedId!;
    s.kv.set(`pending:${sel}`, s.store.getState().pending.map((p) => ({ ...p, phase: "sending", status: null })));
    const again = setup({ mock: s.mock, kv: s.kv, secrets: s.secrets });
    expect(again.store.pendingOf("req-0104")?.phase).toBe("unknown");
    await again.store.connect();
    await until(() => again.store.pendingOf("req-0104")?.phase === "sent", "rechecked");
    expect([...s.mock.executions.values()]).toEqual([1]);
    again.store.stop();
  });

  it("same request id with a different body is refused locally and by the computer", async () => {
    const { store } = await paired();
    await store.submit(goal("req-0105"));
    await expect(store.submit(goal("req-0105", "다른 목표"))).rejects.toMatchObject({ code: "request_id_conflict" });
    store.stop();
  });

  it("cancel based on an outdated run is rejected (stale_state) and the board refreshed", async () => {
    const { store, mock } = await paired();
    await store.loadBoard("proj-web");
    const failed = mock.tasks.find((t) => t.status === "failed")!;
    const seenRun = failed.current_run_id;
    mock.retryOnDesktop(failed.id); // desktop acted in between
    const p = await store.submit({ request_id: "req-0106", kind: "cancel", project_id: "proj-web", body: { task_id: failed.id, expected_run_id: seenRun, reason: "x" } });
    expect(displayState(p)).toBe("거부됨");
    expect(p.status?.errorCode).toBe("stale_state");
    expect(store.getState().data.boards["proj-web"].tasks[failed.id].currentRunId).toBe(failed.current_run_id);
    expect(failed.status).toBe("running");
    store.stop();
  });

  it("an already answered question / handled approval is rejected", async () => {
    const { store, mock } = await paired();
    const run = mock.runs.find((r) => r.questions.length)!;
    const ok = await store.submit({ request_id: "req-0107", kind: "answer", project_id: "proj-web", body: { run_id: run.id, question_id: "q1", answer: "7일" } });
    expect(displayState(ok)).toBe("완료");
    const dup = await store.submit({ request_id: "req-0108", kind: "answer", project_id: "proj-web", body: { run_id: run.id, question_id: "q1", answer: "30일" } });
    expect(dup.status?.errorCode).toBe("already_handled");
    expect(run.questions[0].answer).toBe("7일");
    const ap = mock.tasks.find((t) => t.status === "needs_approval")!;
    await store.submit({ request_id: "req-0109", kind: "approve", project_id: "proj-web", body: { task_id: ap.id } });
    const again = await store.submit({ request_id: "req-0110", kind: "approve", project_id: "proj-web", body: { task_id: ap.id } });
    expect(again.status?.errorCode).toBe("already_handled");
    store.stop();
  });

  it("follows a started task from 접수됨 to 실행 중 to 완료 through its real state", async () => {
    const { store, mock } = await paired();
    const p = await store.submit({ request_id: "req-0111", kind: "start_task", project_id: "proj-web", body: { title: "t", instructions: "i", acceptance: "", constraints: "", placement_id: "pl-fe", parent_task_id: null } });
    expect(p.status?.state).toBe("completed"); // = received and processed, not done
    const taskId = p.status!.taskId!;
    await until(() => displayState(store.pendingOf("req-0111")!, store.getState().data) === "실행 중", "running");
    for (let i = 0; i < 20; i++) mock.tick();
    await until(() => store.getState().data.boards["proj-web"].tasks[taskId]?.status === "completed", "task completed");
    expect(displayState(store.pendingOf("req-0111")!, store.getState().data)).toBe("완료");
    store.stop();
  });

  it("server-side 'unknown' (restart mid-request) is shown as needing a check, never re-run", async () => {
    const { store, mock } = await paired();
    await store.submit(goal("req-0112"));
    const rec = [...mock.requests.values()].find((r) => r.request_id === "req-0112")!;
    rec.status = "unknown";
    // The phone lost its record (e.g. reinstall) and sends the same request again: the computer
    // answers with the stored "unknown" (HTTP 202) instead of running it a second time.
    const p = store.pendingOf("req-0112")!;
    store.dismissPending("req-0112");
    const again = await store.submit({ ...p.request });
    expect(again.status?.state).toBe("unknown");
    expect(displayState(again)).toBe("처리 확인 필요");
    expect([...mock.executions.values()]).toEqual([1]);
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
