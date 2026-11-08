// Wire (desktop Remote API v1) → internal view model.
import type {
  AttentionItem,
  Board,
  Capabilities,
  LogPage,
  Placement,
  ProjectSummary,
  ProjectsSnapshot,
  RequestStatus,
  Run,
  RunStatus,
  Task,
  TaskStatus,
} from "./contract";
import type { WireLog, WireProject, WireProjectSummary, WireRequest, WireRun, WireStatus, WireTask } from "./wire";

const TASK_STATUSES: TaskStatus[] = ["needs_approval", "pending", "blocked", "running", "needs_input", "completed", "failed", "cancelled", "unknown"];
const RUN_STATUSES: RunStatus[] = ["starting", "running", "completed", "failed", "cancelled", "unknown"];
const TERMINAL_TASK: TaskStatus[] = ["completed", "failed", "cancelled"];

const taskStatus = (s: string): TaskStatus => (TASK_STATUSES.includes(s as TaskStatus) ? (s as TaskStatus) : "unknown");
const runStatus = (s: string): RunStatus => (RUN_STATUSES.includes(s as RunStatus) ? (s as RunStatus) : "unknown");

export function mapSummary(p: WireProjectSummary, now: string): ProjectSummary {
  const failed = p.tasks_by_status.failed ?? 0;
  return {
    id: p.id,
    name: p.name,
    description: p.description,
    manager: p.manager ? { placementId: p.manager.id, name: p.manager.name, runtime: p.manager.runtime, busy: p.manager_busy, hold: p.manager_hold } : null,
    counts: {
      running: p.active_runs,
      failed,
      questions: p.open_questions,
      approvals: p.needs_approval,
      attention: p.open_questions + p.needs_approval + failed,
      total: Object.values(p.tasks_by_status).reduce((a, b) => a + b, 0),
    },
    receivedAt: now,
  };
}

export function mapStatus(s: WireStatus, now: string): ProjectsSnapshot {
  const caps: Capabilities = {
    computer: { id: s.computer.host_id, name: s.computer.name, os: s.computer.os, appVersion: s.computer.app_version, serverTime: s.computer.server_time },
    device: { id: s.device.id, name: s.device.name, permission: s.device.permission, projectScope: s.device.project_scope },
    features: { goal: true, startTask: true, cancel: true, retry: true, answer: true, approve: true, deny: false, stopManager: true, diff: false, diagnosis: false },
    limits: { maxLogPage: 100, maxBodyBytes: 64 * 1024 },
  };
  return { cursor: s.cursor, capabilities: caps, projects: s.projects.map((p) => mapSummary(p, now)) };
}

export function mapTask(t: WireTask, projectId: string, canOperate: boolean): Task {
  const status = taskStatus(t.status);
  const terminal = TERMINAL_TASK.includes(status);
  return {
    id: t.id,
    projectId,
    parentTaskId: t.parent_task_id,
    dependsOn: t.depends_on,
    placementId: t.placement_id,
    title: t.title,
    instructions: t.instructions,
    acceptance: t.acceptance,
    constraints: t.constraints,
    status,
    statusReason: t.status_reason,
    createdBy: t.created_by,
    attempts: t.attempts,
    currentRunId: t.version?.current_run_id ?? t.current_run_id,
    createdAt: t.created_at,
    updatedAt: t.updated_at,
    startedAt: t.started_at,
    endedAt: t.ended_at,
    controls: {
      // The computer re-checks everything (state version, terminal state); these only decide what to offer.
      cancel: canOperate && !terminal,
      retry: canOperate && (status === "failed" || status === "cancelled" || status === "unknown"),
      reason: !canOperate ? "조회 전용 기기입니다" : terminal ? "종료된 작업입니다" : null,
    },
  };
}

export function mapRun(r: WireRun, projectId: string): Run {
  return {
    id: r.id,
    projectId,
    kind: r.kind,
    taskId: r.task_id,
    placementId: r.placement_id,
    agent: r.agent,
    runtime: r.runtime,
    attempt: r.attempt,
    status: runStatus(r.status),
    statusReason: r.status_reason,
    exitCode: r.exit_code,
    hasSession: !!r.session_id,
    createdAt: r.created_at,
    startedAt: r.started_at,
    endedAt: r.ended_at,
    plan: r.plan ?? [],
    questions: (r.questions ?? []).map((q) => ({ id: q.id, text: q.text, askedAt: q.asked_at, answer: q.answer, answeredAt: q.answered_at })),
    createdTasks: r.created_tasks ?? [],
    result: {
      report: r.ai_report
        ? { outcome: r.ai_report.outcome, summary: r.ai_report.summary, changedFiles: r.ai_report.changed_files, verification: r.ai_report.verification, remainingIssues: r.ai_report.remaining_issues }
        : null,
      collected: r.collected
        ? {
            exitCode: r.collected.exit_code,
            runtimeError: r.collected.runtime_error,
            changedFiles: r.collected.changed_files,
            commits: r.collected.commits,
            toolCalls: r.collected.tool_calls,
            toolFailures: r.collected.tool_failures,
            commands: r.collected.commands,
            finalText: r.collected.final_text,
          }
        : null,
    },
  };
}

export function mapPlacement(p: WireProject["placements"][number]): Placement {
  return { id: p.id, role: p.role, name: p.name, roleDescription: p.role_description, runtime: p.runtime, model: p.model, generic: !!p.generic, retired: p.retired };
}

/** Counts are recomputed from the snapshot itself so the board header matches the tree. */
export function mapProject(w: WireProject, canOperate: boolean, now: string): Board {
  const pid = w.project.id;
  const placements = w.placements.map(mapPlacement);
  const mgr = placements.find((p) => p.id === w.project.manager_placement_id) ?? null;
  const tasks = w.tasks.map((t) => mapTask(t, pid, canOperate));
  const runs = w.runs.map((r) => mapRun(r, pid));
  const by = (s: TaskStatus) => tasks.filter((t) => t.status === s).length;
  const questions = runs.reduce((n, r) => n + r.questions.filter((q) => q.answer === null).length, 0);
  const project: ProjectSummary = {
    id: pid,
    name: w.project.name,
    description: w.project.description,
    manager: mgr ? { placementId: mgr.id, name: mgr.name, runtime: mgr.runtime, busy: w.manager_busy, hold: w.project.manager_hold } : null,
    counts: {
      running: runs.filter((r) => r.status === "running" || r.status === "starting").length,
      failed: by("failed"),
      questions,
      approvals: by("needs_approval"),
      attention: questions + by("needs_approval") + by("failed"),
      total: tasks.length,
    },
    receivedAt: now,
  };
  return {
    cursor: w.cursor,
    project,
    placements,
    tasks,
    runs,
    omittedRuns: w.omitted_runs ?? 0,
    inbox: w.inbox.map((d) => ({ id: d.id, text: d.text, fromUser: d.from_user, consumedBy: d.consumed_by, createdAt: d.created_at, dead: d.dead })),
  };
}

/** Items that need the user: unanswered questions, approvals, failed tasks. */
export function deriveAttention(projectId: string, tasks: Task[], runs: Run[]): AttentionItem[] {
  const out: AttentionItem[] = [];
  for (const r of runs)
    for (const q of r.questions)
      if (q.answer === null) {
        const task = tasks.find((t) => t.id === r.taskId);
        out.push({ id: `q:${r.id}:${q.id}`, projectId, kind: "question", taskId: r.taskId, runId: r.id, questionId: q.id, title: task ? `질문: ${task.title}` : `질문: ${r.agent}`, text: q.text, createdAt: q.askedAt });
      }
  for (const t of tasks) {
    if (t.status === "needs_approval")
      out.push({ id: `a:${t.id}`, projectId, kind: "approval", taskId: t.id, runId: null, questionId: null, title: `승인 대기: ${t.title}`, text: t.instructions, createdAt: t.updatedAt });
    if (t.status === "failed")
      out.push({ id: `f:${t.id}`, projectId, kind: "failure", taskId: t.id, runId: t.currentRunId, questionId: null, title: `실패: ${t.title}`, text: t.statusReason || "작업이 실패했습니다", createdAt: t.endedAt ?? t.updatedAt });
  }
  return out;
}

export function mapLog(w: WireLog): LogPage {
  return {
    runId: w.run_id,
    available: w.available !== false,
    note: w.note ?? null,
    lines: (w.events ?? []).map((e) => ({ id: e.event_id, at: e.at, type: e.type, text: describeEvent(e.payload) })),
    olderAvailable: !!w.older_available,
    retention: w.retention ?? null,
    tail: w.output_tail ? { available: w.output_tail.available, truncated: !!w.output_tail.truncated, text: w.output_tail.text ?? "", note: w.output_tail.note ?? null } : null,
  };
}

/** One readable line per AgentDock event (payloads are already masked by the computer). */
export function describeEvent(p: Record<string, unknown>): string {
  const str = (k: string) => (typeof p[k] === "string" ? (p[k] as string) : null);
  const text = str("text") ?? str("command") ?? str("result") ?? str("error") ?? str("reason") ?? str("message");
  if (text) return text.length > 2000 ? `${text.slice(0, 2000)}…` : text;
  if (typeof p.exit_code === "number") return `exit ${p.exit_code}`;
  const keys = Object.keys(p).slice(0, 4);
  return keys.length ? keys.map((k) => `${k}=${JSON.stringify(p[k]).slice(0, 80)}`).join(" ") : "";
}

export function mapRequest(w: WireRequest): RequestStatus {
  const r = (w.result ?? {}) as Record<string, unknown>;
  const s = (k: string) => (typeof r[k] === "string" ? (r[k] as string) : null);
  return {
    request_id: w.request_id,
    state: w.status,
    message: w.message || w.error?.message || "",
    errorCode: w.error?.code ?? null,
    taskId: s("task_id"),
    runId: s("run_id"),
    deliveryId: s("delivery_id"),
    finishedAt: w.finished_at,
  };
}
