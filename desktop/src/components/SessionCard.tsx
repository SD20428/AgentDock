import { useNow } from "../hooks/useNow";
import { AiBadge } from "./AiBadge";
import { formatDuration, relativeTime, sessionElapsed } from "../lib/status";
import type { SessionSnapshot } from "../types";
import { ProgressRing } from "./ProgressRing";
import { ShellIcon } from "./ShellIcon";
import { StateBadge } from "./StateBadge";

export function SessionCard({ s, onOpen, selected }: { s: SessionSnapshot; onOpen: () => void; selected?: boolean }) {
  const now = useNow(1000);
  const hasError = s.state === "FAILED" || !!s.error;
  const runningSubs = s.subagents.filter((a) => a.state === "RUNNING").length;
  return (
    <button
      type="button"
      onClick={onOpen}
      data-session-id={s.id}
      className={`group flex w-full flex-col gap-3 rounded-xl border p-4 text-left transition hover:border-sky-500/60 hover:bg-slate-800/70 ${
        selected ? "border-sky-500 bg-slate-800/80" : hasError ? "border-rose-900/70 bg-slate-900" : "border-slate-800 bg-slate-900"
      }`}
    >
      <div className="flex items-start gap-3">
        <ProgressRing session={s} />
        <div className="min-w-0 flex-1">
          <div className="flex items-center gap-2">
            <ShellIcon shell={s.shell} agent={s.agent} />
            <span className="truncate font-medium text-slate-100" title={s.name}>
              {s.name}
            </span>
          </div>
          <div className="mt-1 flex flex-wrap items-center gap-2 text-xs text-slate-400">
            <StateBadge state={s.state} confidence={s.confidence} />
            <span>{s.shell_label}</span>
            {s.kind === "observed" && <span className="rounded bg-slate-800 px-1 text-[10px] text-slate-400">observed</span>}
            <AiBadge s={s} />
            {s.pid !== null && <span className="tabular-nums">PID {s.pid}</span>}
          </div>
        </div>
        <div className="text-right text-xs tabular-nums text-slate-400">
          <div className="text-slate-200">{formatDuration(sessionElapsed(s, now))}</div>
          {s.exit_code !== null && <div className={s.exit_code === 0 ? "text-emerald-400" : "text-rose-400"}>exit {s.exit_code}</div>}
        </div>
      </div>
      {(s.subagents.length > 0 || s.plan || s.training || s.tool_calls > 0) && (
        <div className="flex flex-wrap gap-x-3 gap-y-1 text-[11px] text-slate-400" data-agent-summary>
          {s.subagents.length > 0 && (
            <span data-subagents={s.subagents.length}>
              서브에이전트 {s.subagents.length}
              {runningSubs > 0 && <span className="text-sky-300"> (실행 {runningSubs})</span>}
            </span>
          )}
          {s.tool_calls > 0 && <span>도구 {s.tool_calls}회</span>}
          {s.plan && (
            <span>
              계획 {s.plan.done}/{s.plan.total}
            </span>
          )}
          {s.training && s.training.epoch !== null && (
            <span>
              epoch {s.training.epoch}
              {s.training.total_epochs ? `/${s.training.total_epochs}` : ""}
              {s.training.loss !== null && ` · loss ${s.training.loss.toFixed(4)}`}
            </span>
          )}
        </div>
      )}
      <div className="min-h-[2.25rem] rounded-md bg-slate-950/60 px-2.5 py-1.5 font-mono text-xs text-slate-300">
        <div className="truncate" title={s.last_activity ?? ""}>
          {s.error ? <span className="text-rose-300">{s.error}</span> : (s.last_activity ?? <span className="text-slate-500">활동 없음</span>)}
        </div>
        <div className="mt-0.5 truncate text-[10px] text-slate-500">
          최근 활동 {relativeTime(s.last_event_at && s.last_output_at ? (s.last_event_at > s.last_output_at ? s.last_event_at : s.last_output_at) : (s.last_event_at ?? s.last_output_at), now)} · {s.state_reason}
        </div>
      </div>
    </button>
  );
}
