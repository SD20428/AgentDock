import { describe, expect, it } from "vitest";
import { RemoteClient } from "../api/client";
import { mapProject } from "../api/map";
import { MockComputer } from "../api/mock";
import { allAttention, applyBoard, applyStatus, buildTree, emptyData, findPath } from "./data";

const NOW = "2026-11-08T00:00:00Z";

async function client(mock: MockComputer) {
  const anon = new RemoteClient({ baseUrl: "https://pc", fetch: mock.fetch });
  const { token } = await anon.pair(mock.pairingCode, "t", "test");
  return new RemoteClient({ baseUrl: "https://pc", token, fetch: mock.fetch });
}

async function loaded() {
  const mock = new MockComputer();
  const c = await client(mock);
  let d = applyStatus(emptyData(), await c.status(NOW), NOW);
  d = applyBoard(d, await c.project("proj-web", true, NOW), NOW);
  return { mock, c, d };
}

describe("snapshots", () => {
  it("summaries count questions, approvals and failures as attention", async () => {
    const { d } = await loaded();
    const p = d.projects["proj-web"];
    expect(p.counts.questions).toBe(1);
    expect(p.counts.approvals).toBe(1);
    expect(p.counts.failed).toBe(1);
    expect(p.counts.attention).toBe(3);
  });

  it("derives attention items from the board", async () => {
    const { d } = await loaded();
    const kinds = allAttention(d).map((a) => a.kind).sort();
    expect(kinds).toEqual(["approval", "failure", "question"]);
  });

  it("drops boards of projects that are no longer in the status (un-shared / deleted)", async () => {
    const { mock, c, d } = await loaded();
    mock.projects.splice(mock.projects.findIndex((p) => p.id === "proj-web"), 1);
    const d2 = applyStatus(d, await c.status(NOW), NOW);
    expect(d2.boards["proj-web"]).toBeUndefined();
    // a late board answer for it is ignored
    const mock2 = new MockComputer();
    expect(applyBoard(d2, mapProject(mock2.project("proj-web"), true, NOW), NOW).boards["proj-web"]).toBeUndefined();
  });

  it("controls follow task state and permission", async () => {
    const { mock } = await loaded();
    const ro = mapProject(mock.project("proj-web"), false, NOW);
    expect(ro.tasks.every((t) => !t.controls.cancel && !t.controls.retry)).toBe(true);
    const rw = mapProject(mock.project("proj-web"), true, NOW);
    const failed = rw.tasks.find((t) => t.status === "failed")!;
    expect(failed.controls).toMatchObject({ cancel: false, retry: true });
    const running = rw.tasks.find((t) => t.status === "running" && t.currentRunId)!;
    expect(running.controls).toMatchObject({ cancel: true, retry: false });
  });
});

describe("tree (M-03)", () => {
  it("roots at the manager, nests sub-tasks (incl. agent-created) and run attempts", async () => {
    const { d } = await loaded();
    const tree = buildTree(d.projects["proj-web"], d.boards["proj-web"]);
    expect(tree.kind).toBe("manager");
    const root = tree.children.find((c) => c.label === "로그인 개편")!;
    const fe = root.children.find((c) => c.label === "로그인 폼 검증")!;
    const sub = fe.children.find((c) => c.kind === "task")!;
    expect(sub.label).toContain("서브에이전트");
    const run = fe.children.find((c) => c.kind === "run")!;
    expect(findPath(tree, run.id)!.map((n) => n.kind)).toEqual(["manager", "task", "task", "run"]);
  });
});
