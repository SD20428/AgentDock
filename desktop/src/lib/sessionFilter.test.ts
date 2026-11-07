import { describe, expect, it } from "vitest";
import type { SessionSnapshot } from "../types";
import { ALL_FILTER, categoryCounts, filterForSelection, filterSessions, isTrainingSession, selectionAfterFilter, statusGroup } from "./sessionFilter";

const mk = (id: string, over: Partial<SessionSnapshot>): SessionSnapshot =>
  ({
    id,
    name: id,
    kind: "managed",
    state: "RUNNING",
    live: true,
    project_id: null,
    category: "terminal",
    category_source: "auto",
    ...over,
  }) as SessionSnapshot;

const list = [
  mk("t1", {}),
  mk("a1", { category: "ai", project_id: "p1" }),
  mk("tr1", { category: "training", state: "FAILED", live: false }),
  mk("tr2", { category: "training", category_source: "user", state: "COMPLETED", live: false, project_id: "p1" }),
  mk("u1", { category: "uncategorized", state: "DISCONNECTED", live: false }),
  mk("old", { category: undefined as never }),
];

describe("session filters", () => {
  it("category and status are independent", () => {
    expect(filterSessions(list, { ...ALL_FILTER, category: "training" }).map((s) => s.id)).toEqual(["tr1", "tr2"]);
    expect(filterSessions(list, { ...ALL_FILTER, category: "training", status: "failed" }).map((s) => s.id)).toEqual(["tr1"]);
    expect(filterSessions(list, { ...ALL_FILTER, project: "p1" }).map((s) => s.id)).toEqual(["a1", "tr2"]);
    expect(filterSessions(list, { ...ALL_FILTER, project: "none" }).length).toBe(4);
  });
  it("snapshots without a category count as uncategorized", () => {
    expect(filterSessions(list, { ...ALL_FILTER, category: "uncategorized" }).map((s) => s.id)).toEqual(["u1", "old"]);
  });
  it("counts follow the status/project filter", () => {
    const c = categoryCounts(list, { ...ALL_FILTER, status: "running" });
    expect(c).toEqual({ all: 3, terminal: 1, ai: 1, training: 0, uncategorized: 1 });
  });
  it("status groups", () => {
    expect(statusGroup(mk("x", { state: "IDLE" }))).toBe("running");
    expect(statusGroup(mk("x", { state: "STOPPED", live: false }))).toBe("stopped");
    expect(statusGroup(mk("x", { state: "UNKNOWN", live: true }))).toBe("other");
  });
  it("selection rules", () => {
    const visible = filterSessions(list, { ...ALL_FILTER, category: "ai" });
    expect(selectionAfterFilter(visible, "t1")).toBe("a1");
    expect(selectionAfterFilter(visible, "a1")).toBe("a1");
    expect(selectionAfterFilter([], "a1")).toBeNull();
    // Navigating to a hidden session resets the filter; a visible one keeps it.
    const f = { ...ALL_FILTER, category: "ai" as const };
    expect(filterForSelection(list, f, "tr1")).toEqual(ALL_FILTER);
    expect(filterForSelection(list, f, "a1")).toBe(f);
  });
  it("training list uses the effective category (explicit wins)", () => {
    expect(list.filter(isTrainingSession).map((s) => s.id)).toEqual(["tr1", "tr2"]);
    expect(isTrainingSession(mk("x", { category: "terminal", category_source: "user", adapter: "training_jsonl" }))).toBe(false);
  });
});
