import type { ReactNode } from "react";
import { RUN_STATUS_LABEL, TASK_STATUS_LABEL } from "../../lib/projectTree";
import type { RunStatus, TaskStatus } from "../../types";

export const input =
  "w-full rounded-md border border-slate-700 bg-slate-950 px-2.5 py-1.5 text-sm text-slate-100 placeholder:text-slate-500 focus:border-sky-500 focus:outline-none disabled:opacity-50";
export const btn = "shrink-0 whitespace-nowrap rounded-md border border-slate-700 px-3 py-1.5 text-sm text-slate-200 hover:bg-slate-800 disabled:cursor-not-allowed disabled:opacity-40";
export const btnSm = "shrink-0 whitespace-nowrap rounded border border-slate-700 px-2 py-0.5 text-xs text-slate-300 hover:bg-slate-800 disabled:cursor-not-allowed disabled:opacity-40";
export const btnPrimary = "shrink-0 whitespace-nowrap rounded-md bg-sky-600 px-3 py-1.5 text-sm font-medium text-white hover:bg-sky-500 disabled:cursor-not-allowed disabled:opacity-40";
export const btnDanger = "shrink-0 whitespace-nowrap rounded-md bg-rose-700 px-3 py-1.5 text-sm text-white hover:bg-rose-600 disabled:opacity-40";

const TASK_TONE: Record<TaskStatus, string> = {
  needs_approval: "bg-amber-800/70 text-amber-100",
  pending: "bg-slate-700 text-slate-200",
  blocked: "bg-orange-900/70 text-orange-200",
  running: "bg-sky-700 text-white",
  needs_input: "bg-amber-700 text-white",
  completed: "bg-emerald-800 text-emerald-100",
  failed: "bg-rose-800 text-rose-100",
  cancelled: "bg-slate-800 text-slate-400",
  unknown: "bg-violet-900/70 text-violet-200",
};

const RUN_TONE: Record<RunStatus, string> = {
  starting: "border-sky-600 text-sky-300",
  running: "border-sky-500 text-sky-200",
  completed: "border-emerald-700 text-emerald-300",
  failed: "border-rose-700 text-rose-300",
  cancelled: "border-slate-600 text-slate-400",
  unknown: "border-violet-700 text-violet-300",
};

export function TaskPill({ status }: { status: TaskStatus }) {
  return (
    <span className={`shrink-0 rounded px-1.5 py-px text-[10px] font-semibold ${TASK_TONE[status] ?? "bg-slate-700"}`} data-task-status={status}>
      {TASK_STATUS_LABEL[status] ?? status}
    </span>
  );
}

/** Process state of a run (outlined, to keep it apart from the task state). */
export function RunPill({ status }: { status: RunStatus }) {
  return (
    <span className={`shrink-0 rounded border px-1.5 py-px text-[10px] ${RUN_TONE[status] ?? ""}`} data-run-status={status}>
      프로세스 {RUN_STATUS_LABEL[status] ?? status}
    </span>
  );
}

export function Field({ label, hint, children }: { label: string; hint?: ReactNode; children: ReactNode }) {
  return (
    <label className="flex flex-col gap-1 text-xs text-slate-400">
      <span>{label}</span>
      {children}
      {hint && <span className="text-[11px] text-slate-500">{hint}</span>}
    </label>
  );
}

export function Section({ title, actions, children }: { title: string; actions?: ReactNode; children: ReactNode }) {
  return (
    <section className="rounded-lg border border-slate-800 bg-slate-900/50 p-3">
      <div className="mb-2 flex items-center gap-2">
        <h3 className="text-xs font-semibold uppercase tracking-wide text-slate-400">{title}</h3>
        <div className="ml-auto flex gap-1.5">{actions}</div>
      </div>
      {children}
    </section>
  );
}

export function Msg({ m }: { m: { ok: boolean; text: string } | null }) {
  if (!m) return null;
  return (
    <div className={`whitespace-pre-wrap rounded px-2 py-1 text-xs ${m.ok ? "bg-emerald-950/60 text-emerald-300" : "bg-rose-950/60 text-rose-300"}`} role={m.ok ? "status" : "alert"}>
      {m.text}
    </div>
  );
}

export function Pre({ text, max = "max-h-64" }: { text: string; max?: string }) {
  return <pre className={`${max} overflow-auto whitespace-pre-wrap break-words rounded bg-slate-950 p-2 font-mono text-[11px] text-slate-300`}>{text}</pre>;
}

export const short = (id: string | null | undefined) => (id ? id.slice(0, 8) : "—");

export const RUNTIME_NAME: Record<string, string> = { claude_code: "Claude Code", codex: "Codex" };
