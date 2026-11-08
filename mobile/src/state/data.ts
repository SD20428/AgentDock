// Client-side model of one computer's state. The computer's change feed only says *which*
// project changed, so the model is rebuilt from snapshots (status + per-project boards).
// Pure functions, unit-tested.

import { aiLabel } from "../api/ai";
import type { AttentionItem, Board, Placement, ProjectSummary, ProjectsSnapshot, Run, Task } from "../api/contract";
import { deriveAttention } from "../api/map";

export interface BoardState {
  placements: Placement[];
  tasks: Record<string, Task>;
  runs: Record<string, Run>;
  inbox: Board["inbox"];
  omittedRuns: number;
  attention: AttentionItem[];
  receivedAt: string;
}

export interface ComputerData {
  projects: Record<string, ProjectSummary>;
  /** Projects the user opened, or that report attention, have a loaded board. */
  boards: Record<string, BoardState>;
  cursor: string | null;
  /** When the last snapshot arrived from the computer. */
  receivedAt: string | null;
}

export const emptyData = (): ComputerData => ({ projects: {}, boards: {}, cursor: null, receivedAt: null });

export function applyStatus(d: ComputerData, s: ProjectsSnapshot, now: string): ComputerData {
  const projects: Record<string, ProjectSummary> = {};
  for (const p of s.projects) projects[p.id] = p;
  // Boards of projects that disappeared (deleted / no longer shared) are dropped.
  const boards = Object.fromEntries(Object.entries(d.boards).filter(([id]) => projects[id]));
  return { ...d, projects, boards, cursor: s.cursor, receivedAt: now };
}

export function applyBoard(d: ComputerData, b: Board, now: string): ComputerData {
  // Not in the latest status (deleted / no longer shared): ignore a late board answer.
  if (Object.keys(d.projects).length > 0 && !d.projects[b.project.id]) return d;
  const tasks: Record<string, Task> = {};
  for (const t of b.tasks) tasks[t.id] = t;
  const runs: Record<string, Run> = {};
  for (const r of b.runs) runs[r.id] = r;
  const prev = d.projects[b.project.id];
  return {
    ...d,
    // The board's counts are computed from the same snapshot as the tree → keep them consistent.
    projects: { ...d.projects, [b.project.id]: { ...b.project, description: b.project.description || prev?.description || "" } },
    boards: {
      ...d.boards,
      [b.project.id]: { placements: b.placements, tasks, runs, inbox: b.inbox, omittedRuns: b.omittedRuns, attention: deriveAttention(b.project.id, b.tasks, b.runs), receivedAt: now },
    },
    receivedAt: now,
  };
}

export function allAttention(d: ComputerData): AttentionItem[] {
  return Object.values(d.boards)
    .flatMap((b) => b.attention)
    .sort((a, b) => b.createdAt.localeCompare(a.createdAt));
}

// ---------- tree ----------

export interface TreeNode {
  kind: "manager" | "task" | "run";
  id: string;
  label: string;
  status: string;
  task?: Task;
  run?: Run;
  children: TreeNode[];
}

/**
 * Main manager AI as root → manager turns, top-level tasks → sub-tasks (incl. tasks created by
 * agents / sub-agents) → run attempts.
 */
export function buildTree(project: ProjectSummary, board: BoardState): TreeNode {
  const tasks = Object.values(board.tasks).sort((a, b) => a.createdAt.localeCompare(b.createdAt));
  const runs = Object.values(board.runs).sort((a, b) => a.createdAt.localeCompare(b.createdAt));
  const runNode = (r: Run): TreeNode => ({
    kind: "run",
    id: r.id,
    label: `${r.kind === "manager_turn" ? "관리 AI 턴" : `실행 #${r.attempt}`} · ${r.agent || placementName(board, r.placementId)}`,
    status: r.status,
    run: r,
    children: [],
  });
  const taskNode = (t: Task): TreeNode => ({
    kind: "task",
    id: t.id,
    label: t.createdBy === "agent" ? `${t.title} (서브에이전트)` : t.title,
    status: t.status,
    task: t,
    children: [...tasks.filter((c) => c.parentTaskId === t.id).map(taskNode), ...runs.filter((r) => r.taskId === t.id).map(runNode)],
  });
  const ids = new Set(tasks.map((t) => t.id));
  return {
    kind: "manager",
    id: `manager:${project.id}`,
    label: project.manager ? `${project.manager.name} (${aiLabel(project.manager.runtime).text})` : "관리 AI 없음",
    status: project.manager?.busy ? "running" : "idle",
    children: [
      ...runs.filter((r) => r.kind === "manager_turn").map(runNode),
      // Orphans (parent not visible) are shown at the root instead of hidden.
      ...tasks.filter((t) => !t.parentTaskId || !ids.has(t.parentTaskId)).map(taskNode),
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
