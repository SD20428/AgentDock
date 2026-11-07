import { describe, expect, it } from "vitest";
import type { Board, Placement, Run, Task } from "../types";
import { buildTree, nextAction, pathTo, taskAttention, visibleRows } from "./projectTree";

const pl = (id: string, role: "manager" | "worker", name: string): Placement =>
  ({ id, project_id: "p", role, name, role_description: "", runtime: "claude_code", allowed_tools: [], tool_asset_ids: [] }) as unknown as Placement;
const task = (id: string, over: Partial<Task> = {}): Task =>
  ({ id, project_id: "p", parent_task_id: null, depends_on: [], placement_id: "w", title: id, instructions: "", status: "pending", status_reason: "", branch: null, ...over }) as Task;
const run = (id: string, taskId: string | null, attempt: number, over: Partial<Run> = {}): Run =>
  ({ id, project_id: "p", kind: taskId ? "task" : "manager_turn", task_id: taskId, placement_id: "w", attempt, status: "completed", questions: [], created_at: `2026-01-0${attempt}`, snapshot: { name: "w" }, ...over }) as unknown as Run;

const board = (tasks: Task[], runs: Run[], manager = true): Board =>
  ({
    project: { id: "p", name: "svc", config: { manager_placement_id: manager ? "m" : null } },
    placements: [pl("m", "manager", "PM"), pl("w", "worker", "backend")],
    tasks,
    runs,
    inbox: [],
    runtimes: [],
    manager_busy: false,
    git_root: null,
  }) as unknown as Board;

describe("project tree", () => {
  const b = board(
    [task("api"), task("verify", { parent_task_id: "api", status: "failed" }), task("ui", { depends_on: ["api"], status: "running" })],
    [run("r1", "api", 1, { status: "failed" }), run("r2", "api", 2), run("t1", null, 1)],
  );

  it("manager is the root; tasks, sub-tasks and runs are distinct node kinds from stored parents", () => {
    const root = buildTree(b);
    expect(root.kind).toBe("project");
    const m = root.children[0];
    expect(m.kind).toBe("manager");
    if (m.kind !== "manager") return;
    expect(m.turns.map((r) => r.id)).toEqual(["t1"]);
    expect(m.children.map((c) => c.id)).toEqual(["api", "ui"]);
    const api = m.children[0];
    if (api.kind !== "task") throw new Error("task");
    expect(api.assignee?.name).toBe("backend");
    expect(api.children.map((c) => `${c.kind}:${c.id}`)).toEqual(["run:r1", "run:r2", "task:verify"]);
    const latest = api.children.filter((c) => c.kind === "run" && c.latest).map((c) => c.id);
    expect(latest).toEqual(["r2"]);
    // A dependency is not hierarchy.
    expect(m.children.find((c) => c.id === "ui")?.children).toEqual([]);
  });

  it("without a manager tasks hang under the project", () => {
    expect(buildTree(board([task("a")], [], false)).children.map((c) => c.kind)).toEqual(["task"]);
  });

  it("collapse, search and status filter keep ancestors", () => {
    const root = buildTree(b);
    expect(visibleRows(root, new Set()).length).toBe(7);
    expect(visibleRows(root, new Set(["api"])).map((r) => r.node.id)).toEqual(["p", "m", "api", "ui"]);
    const failed = visibleRows(root, new Set(["api"]), "", new Set(["failed"])).map((r) => r.node.id);
    expect(failed).toEqual(["p", "m", "api", "r1", "verify"]);
    expect(visibleRows(root, new Set(), "verify").map((r) => r.node.id)).toEqual(["p", "m", "api", "verify"]);
    expect(pathTo(root, "verify").map((n) => n.id)).toEqual(["p", "m", "api", "verify"]);
  });

  it("orphaned parent references never hide a task; parent cycles cannot loop", () => {
    const root = buildTree(board([task("x", { parent_task_id: "missing" }), task("a", { parent_task_id: "b" }), task("b", { parent_task_id: "a" })], []));
    const ids = visibleRows(root, new Set()).map((r) => r.node.id);
    expect(ids).toContain("x");
    expect(ids).toContain("a");
    expect(ids).toContain("b");
  });

  it("attention: approval, input, failure, open questions", () => {
    expect(taskAttention(task("a", { status: "needs_approval" }), [])).toBe("승인 필요");
    expect(taskAttention(task("a", { status: "completed" }), [])).toBeNull();
    const q = run("r", "a", 1, { questions: [{ id: "q", text: "?", asked_at: "", answer: null, answered_at: null }] });
    expect(taskAttention(task("a", { status: "running" }), [q])).toBe("질문 답변 필요");
  });
});

describe("next action", () => {
  const task = (status: string, reason = ""): Task => ({ id: "t", status, status_reason: reason } as unknown as Task);
  it("explains blocked, unknown and approval states", () => {
    expect(nextAction(task("blocked"), [])).toContain("선행");
    expect(nextAction(task("unknown"), [])).toContain("자동 재실행하지 않음");
    expect(nextAction(task("needs_approval"), [])).toContain("승인");
    expect(nextAction(task("completed"), [])).toBeNull();
  });
  it("tells an auth failure apart from a missing report", () => {
    const run = (collected: object, reported: boolean) =>
      ({ questions: [], status_reason: "", result: { reported, outcome: null, collected } }) as unknown as Run;
    expect(nextAction(task("failed"), [run({ runtime_error: true, final_text: "Invalid API key · Please run /login" }, false)])).toContain("인증");
    expect(nextAction(task("failed"), [run({ runtime_error: false, final_text: null }, false)])).toContain("보고하지 않고");
  });
});
