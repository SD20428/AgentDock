import { describe, expect, it } from "vitest";
import type { SessionNotes, SessionSnapshot } from "../types";
import { attentionOf, replyMode } from "./attention";
import { ALL_FILTER, filterForSelection, filterSessions } from "./sessionFilter";

const NOW = Date.parse("2026-11-07T12:00:00Z");
const ago = (secs: number) => new Date(NOW - secs * 1000).toISOString();
const mk = (id: string, over: Partial<SessionSnapshot>): SessionSnapshot =>
  ({
    id,
    name: id,
    kind: "managed",
    state: "RUNNING",
    live: true,
    agent: null,
    io_mode: "pty",
    project_id: null,
    category: "terminal",
    category_source: "auto",
    state_reason: "",
    created_at: ago(100),
    started_at: ago(100),
    last_event_at: null,
    last_output_at: null,
    last_received_at: null,
    ...over,
  }) as SessionSnapshot;

describe("attention", () => {
  it("explicit waits come only from explicit states", () => {
    expect(attentionOf(mk("a", { state: "WAITING_APPROVAL", state_reason: "Claude needs your permission" }), NOW, 600)?.kind).toBe("approval");
    expect(attentionOf(mk("b", { state: "WAITING_INPUT" }), NOW, 600)?.kind).toBe("input");
    expect(attentionOf(mk("c", { state: "FAILED", live: false }), NOW, 600)?.kind).toBe("failed");
    expect(attentionOf(mk("d", { state: "COMPLETED", live: false }), NOW, 600)).toBeNull();
  });
  it("silence is 'check status', never approval, and only for AI/observed runs", () => {
    const silent = mk("e", { agent: "codex", last_event_at: ago(1200) });
    const a = attentionOf(silent, NOW, 600);
    expect(a?.kind).toBe("check");
    expect(a?.reason).toContain("알 수 없음");
    expect(attentionOf(mk("f", { agent: "codex", last_event_at: ago(60) }), NOW, 600)).toBeNull();
    expect(attentionOf(mk("g", { last_output_at: ago(5000) }), NOW, 600), "idle shell is normal").toBeNull();
    expect(attentionOf(mk("h", { state: "DISCONNECTED", kind: "observed" }), NOW, 600)?.kind).toBe("check");
  });
  it("reply capability follows the actual connection", () => {
    expect(replyMode(mk("x", { kind: "observed" })).mode).toBe("external");
    expect(replyMode(mk("x", {})).mode).toBe("terminal");
    expect(replyMode(mk("x", { io_mode: "pipe" })).mode).toBe("stdin");
    expect(replyMode(mk("x", { live: false })).mode).toBe("none");
  });
});

describe("search, period, archive, attention filter", () => {
  const notes: Record<string, SessionNotes> = {
    old: { goal: "fix flaky test", success_criteria: "", verify_command: "npm test", memo: "", tags: ["ci"], archived: false, updated_at: "" },
    arch: { goal: "", success_criteria: "", verify_command: "", memo: "", tags: [], archived: true, updated_at: "" },
  };
  const list = [
    mk("old", { created_at: ago(10 * 86400), started_at: ago(10 * 86400), live: false, state: "COMPLETED" }),
    mk("arch", { live: false, state: "FAILED" }),
    mk("wait", { state: "WAITING_INPUT", name: "agent run" }),
  ];
  const ctx = { notes, now: NOW, stallSecs: 600 };
  it("archived sessions are hidden unless requested", () => {
    expect(filterSessions(list, ALL_FILTER, ctx).map((s) => s.id)).toEqual(["old", "wait"]);
    expect(filterSessions(list, { ...ALL_FILTER, archived: true }, ctx).length).toBe(3);
  });
  it("text search covers notes and tags", () => {
    expect(filterSessions(list, { ...ALL_FILTER, text: "#ci" }, ctx).map((s) => s.id)).toEqual(["old"]);
    expect(filterSessions(list, { ...ALL_FILTER, text: "flaky FIX" }, ctx).map((s) => s.id)).toEqual(["old"]);
  });
  it("period and attention", () => {
    expect(filterSessions(list, { ...ALL_FILTER, period: "7d" }, ctx).map((s) => s.id)).toEqual(["wait"]);
    expect(filterSessions(list, { ...ALL_FILTER, attention: true, archived: true }, ctx).map((s) => s.id)).toEqual(["arch", "wait"]);
  });
  it("navigating to an archived session reveals it", () => {
    expect(filterForSelection(list, ALL_FILTER, "arch", ctx)).toEqual({ ...ALL_FILTER, archived: true });
  });
});
