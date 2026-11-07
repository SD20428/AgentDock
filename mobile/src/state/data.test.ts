import { describe, expect, it } from "vitest";
import type { RemoteEvent, Task } from "../api/contract";
import { MockComputer } from "../api/mock";
import { applyBoard, applyEvents, buildTree, emptyData, findPath } from "./data";

const NOW = "2026-11-08T00:00:00Z";

function withBoard() {
  const mock = new MockComputer();
  return { mock, d: applyBoard(emptyData(), mock.board("proj-web"), NOW) };
}

describe("event application", () => {
  it("ignores an older entity version arriving late", () => {
    const { d } = withBoard();
    const t = Object.values(d.boards["proj-web"].tasks)[0];
    const newer: Task = { ...t, status: "completed", version: t.version + 2 };
    const older: Task = { ...t, status: "running", version: t.version + 1 };
    const ev = (seq: number, task: Task): RemoteEvent => ({ seq, at: NOW, type: "task.upsert", task });
    const out = applyEvents(d, [ev(2, older), ev(1, newer)], "9", NOW);
    // Applied in seq order: newer (seq 1) first, then the older version (seq 2) must be ignored.
    expect(out.boards["proj-web"].tasks[t.id].status).toBe("completed");
    expect(out.cursor).toBe("9");
  });

  it("keeps projects separate: an event for another project does not touch this board", () => {
    const { d } = withBoard();
    const t = Object.values(d.boards["proj-web"].tasks)[0];
    const foreign: Task = { ...t, id: "x", project_id: "proj-ml", version: 99 };
    const out = applyEvents(d, [{ seq: 1, at: NOW, type: "task.upsert", task: foreign }], "1", NOW);
    expect(out.boards["proj-web"].tasks.x).toBeUndefined();
  });

  it("a removed attention item is not resurrected by a stale upsert", () => {
    const { d } = withBoard();
    const a = Object.values(d.attention)[0];
    const out = applyEvents(
      d,
      [
        { seq: 1, at: NOW, type: "attention.removed", project_id: a.project_id, id: a.id, version: a.version + 1 },
        { seq: 2, at: NOW, type: "attention.upsert", item: a },
      ],
      "2",
      NOW,
    );
    expect(out.attention[a.id]).toBeUndefined();
  });

  it("marks the device revoked", () => {
    const out = applyEvents(emptyData(), [{ seq: 1, at: NOW, type: "device.revoked", device_id: "d" }], "1", NOW);
    expect(out.revoked).toBe(true);
  });
});

describe("tree (M-03)", () => {
  it("roots at the manager, nests sub-tasks, runs and sub-agent runs", () => {
    const { d } = withBoard();
    const tree = buildTree(d.projects["proj-web"], d.boards["proj-web"]);
    expect(tree.kind).toBe("manager");
    const root = tree.children.find((c) => c.label === "로그인 개편")!;
    const fe = root.children.find((c) => c.label === "로그인 폼 검증")!;
    const run = fe.children.find((c) => c.kind === "run")!;
    expect(run.children[0].label).toContain("서브에이전트");
    expect(findPath(tree, run.children[0].id)!.map((n) => n.kind)).toEqual(["manager", "task", "task", "run", "run"]);
  });
});
