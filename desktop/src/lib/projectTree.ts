import type { Board, Placement, Run, Task, TaskStatus, RunStatus } from "../types";

/**
 * Work tree of one project, built only from stored relations:
 * project → manager AI (placement) → tasks (parent_task_id) → sub-tasks,
 * with each task's execution attempts (runs) as their own node kind.
 * Dependencies (depends_on) are shown as a property, never as hierarchy.
 */
export type TreeNode =
  | { kind: "project"; id: string; label: string; children: TreeNode[] }
  | { kind: "manager"; id: string; placement: Placement; turns: Run[]; children: TreeNode[] }
  | { kind: "task"; id: string; task: Task; assignee: Placement | null; runs: Run[]; children: TreeNode[] }
  | { kind: "run"; id: string; run: Run; latest: boolean; children: TreeNode[] };

export const TASK_STATUS_LABEL: Record<TaskStatus, string> = {
  needs_approval: "승인 필요",
  pending: "대기",
  blocked: "선행 실패로 보류",
  running: "실행 중",
  needs_input: "입력 필요",
  completed: "완료",
  failed: "실패",
  cancelled: "취소",
  unknown: "상태 미확인",
};

export const RUN_STATUS_LABEL: Record<RunStatus, string> = {
  starting: "시작 중",
  running: "실행 중",
  completed: "종료(성공)",
  failed: "종료(실패)",
  cancelled: "중지됨",
  unknown: "상태 미확인",
};

/** A node needs the user's attention (approval, input, failure, unknown state). */
export function taskAttention(t: Task, runs: Run[]): string | null {
  const open = runs.some((r) => r.questions.some((q) => !q.answer));
  if (open) return "질문 답변 필요";
  switch (t.status) {
    case "needs_approval":
      return "승인 필요";
    case "needs_input":
      return "입력 필요";
    case "failed":
      return "실패 — 재시도/검토";
    case "unknown":
      return "상태 미확인";
    case "blocked":
      return "선행 작업 실패";
    default:
      return null;
  }
}

/**
 * What the user can do next about a task, from AgentDock's own facts (status,
 * collected exit / runtime error, open questions) — so the cause does not
 * have to be read out of the logs. null: nothing to do.
 */
export function nextAction(t: Task, runs: Run[]): string | null {
  const latest = runs[runs.length - 1];
  if (runs.some((r) => r.questions.some((q) => !q.answer))) return "실행 상세의 질문에 답하면 새 시도로 이어집니다.";
  switch (t.status) {
    case "needs_approval":
      return "관리 AI가 만든 작업입니다. 내용을 확인하고 '승인하고 실행'을 누르세요.";
    case "blocked":
      return "선행 작업이 실패·취소되었습니다. 선행 작업을 재시도하거나 선행 관계를 바꾸세요.";
    case "unknown":
      return "Supervisor 재시작 등으로 실행 결과를 확인할 수 없습니다. 변경 파일을 확인한 뒤 재시도하세요 (자동 재실행하지 않음).";
    case "pending":
      return t.status_reason.includes("직렬") ? "같은 폴더를 쓰는 작업이 끝나면 시작합니다." : null;
    case "failed": {
      const c = latest?.result?.collected;
      const reported = latest?.result?.reported;
      if (!latest) return "실행 기록이 없습니다. 재시도하세요.";
      if (c?.runtime_error && /auth|login|api key|401|로그인|인증/i.test(c.final_text ?? latest.status_reason))
        return "AI CLI 인증 문제로 보입니다. 터미널에서 CLI 로그인 상태를 확인한 뒤 재시도하세요.";
      if (latest.status_reason.includes("작업 경로") || latest.status_reason.includes("찾을 수 없습니다"))
        return "실행 경로나 런타임을 찾지 못했습니다. 프로젝트 폴더·런타임 설치를 확인하세요.";
      if (latest.result?.outcome === "failed") return "작업자가 실패를 보고했습니다. 결과의 남은 문제를 보고 지시를 고쳐 재시도하거나 관리 AI에 맡기세요.";
      if (!reported) return "작업자가 결과를 보고하지 않고 끝났습니다. 세션 로그를 보거나 'AI 지원에 묻기'로 원인을 확인하세요.";
      return "실패 원인을 'AI 지원에 묻기'로 진단하거나 지시를 고쳐 재시도하세요.";
    }
    default:
      return null;
  }
}

export function buildTree(b: Board): TreeNode {
  const placements = new Map(b.placements.map((p) => [p.id, p]));
  const runsByTask = new Map<string, Run[]>();
  for (const r of b.runs) {
    if (r.kind === "task" && r.task_id) {
      const l = runsByTask.get(r.task_id) ?? [];
      l.push(r);
      runsByTask.set(r.task_id, l);
    }
  }
  for (const l of runsByTask.values()) l.sort((a, z) => a.attempt - z.attempt || a.created_at.localeCompare(z.created_at));
  const ids = new Set(b.tasks.map((t) => t.id));
  const childrenOf = new Map<string | null, Task[]>();
  for (const t of b.tasks) {
    // A parent that is missing (should not happen) puts the task at the top, never hides it.
    const key = t.parent_task_id && ids.has(t.parent_task_id) ? t.parent_task_id : null;
    const l = childrenOf.get(key) ?? [];
    l.push(t);
    childrenOf.set(key, l);
  }
  const seen = new Set<string>();
  const taskNode = (t: Task): TreeNode => {
    seen.add(t.id);
    const runs = runsByTask.get(t.id) ?? [];
    const subs = (childrenOf.get(t.id) ?? []).filter((c) => !seen.has(c.id)).map(taskNode);
    const runNodes: TreeNode[] = runs.map((r, i) => ({ kind: "run", id: r.id, run: r, latest: i === runs.length - 1, children: [] }));
    return {
      kind: "task",
      id: t.id,
      task: t,
      assignee: t.placement_id ? placements.get(t.placement_id) ?? null : null,
      runs,
      children: [...runNodes, ...subs],
    };
  };
  const roots = (childrenOf.get(null) ?? []).map(taskNode);
  // Tasks not reachable from a root (a parent cycle the backend refuses, kept
  // here defensively) are shown at the top instead of disappearing.
  for (const t of b.tasks) if (!seen.has(t.id)) roots.push(taskNode(t));
  const managerId = b.project.config.manager_placement_id;
  const manager = managerId ? placements.get(managerId) : undefined;
  const top: TreeNode[] = manager
    ? [
        {
          kind: "manager",
          id: manager.id,
          placement: manager,
          turns: b.runs.filter((r) => r.kind === "manager_turn"),
          children: roots,
        },
      ]
    : roots;
  return { kind: "project", id: b.project.id, label: b.project.name, children: top };
}

export interface Row {
  node: TreeNode;
  depth: number;
  hasChildren: boolean;
}

export function nodeText(n: TreeNode): string {
  switch (n.kind) {
    case "project":
      return n.label;
    case "manager":
      return `${n.placement.name} ${n.placement.role_description}`;
    case "task":
      return `${n.task.title} ${n.task.instructions} ${n.assignee?.name ?? ""} ${n.task.branch ?? ""} ${n.task.id}`;
    case "run":
      return `${n.run.id} ${n.run.snapshot.name}`;
  }
}

export function nodeStatus(n: TreeNode): string | null {
  if (n.kind === "task") return n.task.status;
  if (n.kind === "run") return n.run.status;
  return null;
}

/**
 * Visible rows: depth-first, collapsed nodes hide their children. With a
 * search query or status filter only matching nodes and their ancestors
 * stay (ancestors are shown expanded so the match is visible).
 */
export function visibleRows(root: TreeNode, collapsed: Set<string>, query = "", statuses: Set<string> = new Set()): Row[] {
  const q = query.trim().toLowerCase();
  const filtering = q.length > 0 || statuses.size > 0;
  const matches = (n: TreeNode) => {
    if (!filtering) return true;
    const st = nodeStatus(n);
    const okStatus = statuses.size === 0 || (st !== null && statuses.has(st));
    const okText = q.length === 0 || nodeText(n).toLowerCase().includes(q);
    return okStatus && okText;
  };
  const keep = new Map<string, boolean>();
  const mark = (n: TreeNode): boolean => {
    let any = matches(n) && (n.kind === "task" || n.kind === "run" || !filtering);
    for (const c of n.children) any = mark(c) || any;
    keep.set(n.id, any);
    return any;
  };
  mark(root);
  const out: Row[] = [];
  const walk = (n: TreeNode, depth: number) => {
    if (filtering && !keep.get(n.id) && n.kind !== "project") return;
    out.push({ node: n, depth, hasChildren: n.children.length > 0 });
    if (!filtering && collapsed.has(n.id)) return;
    for (const c of n.children) walk(c, depth + 1);
  };
  walk(root, 0);
  return out;
}

/** Counts per task status (for the filter chips). */
export function statusCounts(tasks: Task[]): Record<string, number> {
  const c: Record<string, number> = {};
  for (const t of tasks) c[t.status] = (c[t.status] ?? 0) + 1;
  return c;
}

/** Path from the root to a node id (for "back to root" / breadcrumbs). */
export function pathTo(root: TreeNode, id: string): TreeNode[] {
  const stack: TreeNode[] = [];
  const dfs = (n: TreeNode): boolean => {
    stack.push(n);
    if (n.id === id) return true;
    for (const c of n.children) if (dfs(c)) return true;
    stack.pop();
    return false;
  };
  return dfs(root) ? stack : [];
}
