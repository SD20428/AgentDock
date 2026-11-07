// Client-side model of one computer's state, built from snapshots + events.
// Pure functions so ordering/version rules are unit-tested.

import type {
  AttentionItem,
  Board,
  Placement,
  ProjectSummary,
  ProjectsSnapshot,
  RemoteEvent,
  RequestStatus,
  Run,
  Task,
} from "../api/contract";

export interface BoardState {
  placements: Placement[];
  tasks: Record<string, Task>;
  runs: Record<string, Run>;
  receivedAt: string;
}

export interface ComputerData {
  projects: Record<string, ProjectSummary>;
  /** Only projects the user opened (or that have attention) have a loaded board. */
  boards: Record<string, BoardState>;
  attention: Record<string, AttentionItem>;
  /** id → version of removed attention items, so a late upsert cannot resurrect them. */
  removedAttention: Record<string, number>;
  requests: Record<string, RequestStatus>;
  cursor: string | null;
  /** When the last snapshot or event page arrived from the computer. */
  receivedAt: string | null;
  revoked: boolean;
}

export const emptyData = (): ComputerData => ({
  projects: {},
  boards: {},
  attention: {},
  removedAttention: {},
  requests: {},
  cursor: null,
  receivedAt: null,
  revoked: false,
});

const newer = (incoming: { version: number }, current: { version: number } | undefined) =>
  !current || incoming.version >= current.version;

export function applyProjects(d: ComputerData, s: ProjectsSnapshot, now: string): ComputerData {
  const projects: Record<string, ProjectSummary> = {};
  for (const p of s.projects) projects[p.id] = p;
  // Boards / attention of projects that disappeared (or were un-shared) are dropped.
  const boards = Object.fromEntries(Object.entries(d.boards).filter(([id]) => projects[id]));
  const attention = Object.fromEntries(Object.entries(d.attention).filter(([, a]) => projects[a.project_id]));
  return { ...d, projects, boards, attention, cursor: d.cursor ?? s.cursor, receivedAt: now };
}

export function applyBoard(d: ComputerData, b: Board, now: string): ComputerData {
  const tasks: Record<string, Task> = {};
  for (const t of b.tasks) tasks[t.id] = t;
  const runs: Record<string, Run> = {};
  for (const r of b.runs) runs[r.id] = r;
  const attention = Object.fromEntries(Object.entries(d.attention).filter(([, a]) => a.project_id !== b.project.id));
  for (const a of b.attention) attention[a.id] = a;
  return {
    ...d,
    projects: { ...d.projects, [b.project.id]: newer(b.project, d.projects[b.project.id]) ? b.project : d.projects[b.project.id] },
    boards: { ...d.boards, [b.project.id]: { placements: b.placements, tasks, runs, receivedAt: now } },
    attention,
    receivedAt: now,
  };
}

/** Applies a page of events in seq order. Entities are replaced only by an equal-or-newer version. */
export function applyEvents(d: ComputerData, events: RemoteEvent[], nextCursor: string, now: string): ComputerData {
  let out: ComputerData = { ...d, projects: { ...d.projects }, boards: { ...d.boards }, attention: { ...d.attention }, removedAttention: { ...d.removedAttention }, requests: { ...d.requests } };
  for (const e of [...events].sort((a, b) => a.seq - b.seq)) out = applyEvent(out, e);
  return { ...out, cursor: nextCursor, receivedAt: now };
}

function patchBoard(d: ComputerData, projectId: string, f: (b: BoardState) => BoardState) {
  const b = d.boards[projectId];
  if (b) d.boards[projectId] = f(b);
}

function applyEvent(d: ComputerData, e: RemoteEvent): ComputerData {
  switch (e.type) {
    case "project.upsert":
      if (newer(e.project, d.projects[e.project.id])) d.projects[e.project.id] = e.project;
      break;
    case "project.removed":
      delete d.projects[e.project_id];
      delete d.boards[e.project_id];
      for (const [id, a] of Object.entries(d.attention)) if (a.project_id === e.project_id) delete d.attention[id];
      break;
    case "task.upsert":
      patchBoard(d, e.task.project_id, (b) => (newer(e.task, b.tasks[e.task.id]) ? { ...b, tasks: { ...b.tasks, [e.task.id]: e.task } } : b));
      break;
    case "run.upsert":
      patchBoard(d, e.run.project_id, (b) => (newer(e.run, b.runs[e.run.id]) ? { ...b, runs: { ...b.runs, [e.run.id]: e.run } } : b));
      break;
    case "attention.upsert": {
      const gone = d.removedAttention[e.item.id];
      if (gone !== undefined && gone > e.item.version) break;
      if (newer(e.item, d.attention[e.item.id])) d.attention[e.item.id] = e.item;
      break;
    }
    case "attention.removed": {
      const cur = d.attention[e.id];
      if (!cur || e.version >= cur.version) {
        delete d.attention[e.id];
        d.removedAttention[e.id] = e.version;
      }
      break;
    }
    case "request.update":
      d.requests[e.request.request_id] = e.request;
      break;
    case "device.revoked":
      d.revoked = true;
      break;
  }
  return d;
}

// ---------- derived views ----------

export interface TreeNode {
  kind: "manager" | "task" | "run";
  id: string;
  label: string;
  status: string;
  task?: Task;
  run?: Run;
  children: TreeNode[];
}

/** Main manager AI as root → tasks (by parent) → runs (attempts) → sub-agent runs (by parent_run_id). */
export function buildTree(project: ProjectSummary, board: BoardState): TreeNode {
  const tasks = Object.values(board.tasks).sort((a, b) => a.created_at.localeCompare(b.created_at));
  const runs = Object.values(board.runs).sort((a, b) => a.created_at.localeCompare(b.created_at));
  const runNode = (r: Run): TreeNode => ({
    kind: "run",
    id: r.id,
    label: `${r.kind === "manager_turn" ? "관리 AI 턴" : r.parent_run_id ? "서브에이전트" : `실행 #${r.attempt}`} · ${placementName(board, r.placement_id)}${r.session_kind === "observed" ? " (관찰)" : ""}`,
    status: r.status,
    run: r,
    children: runs.filter((c) => c.parent_run_id === r.id).map(runNode),
  });
  const taskNode = (t: Task): TreeNode => ({
    kind: "task",
    id: t.id,
    label: t.title,
    status: t.status,
    task: t,
    children: [
      ...tasks.filter((c) => c.parent_task_id === t.id).map(taskNode),
      ...runs.filter((r) => r.task_id === t.id && !r.parent_run_id).map(runNode),
    ],
  });
  const taskIds = new Set(tasks.map((t) => t.id));
  return {
    kind: "manager",
    id: `manager:${project.id}`,
    label: project.manager ? `${project.manager.name} (${project.manager.runtime})` : "관리 AI 없음",
    status: project.manager?.busy ? "running" : "idle",
    children: [
      ...runs.filter((r) => r.kind === "manager_turn" && !r.parent_run_id).map(runNode),
      // Orphans (parent not visible to this device) are shown at the root instead of hidden.
      ...tasks.filter((t) => !t.parent_task_id || !taskIds.has(t.parent_task_id)).map(taskNode),
    ],
  };
}

export function placementName(board: BoardState | undefined, id: string | null): string {
  if (!id) return "미배정";
  return board?.placements.find((p) => p.id === id)?.name ?? id;
}

export function findPath(root: TreeNode, id: string): TreeNode[] | null {
  if (root.id === id) return [root];
  for (const c of root.children) {
    const p = findPath(c, id);
    if (p) return [root, ...p];
  }
  return null;
}
