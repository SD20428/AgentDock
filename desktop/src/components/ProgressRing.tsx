import { ringMode, type RingMode } from "../lib/status";
import type { SessionSnapshot } from "../types";

interface Props {
  session: Pick<SessionSnapshot, "state" | "progress">;
  size?: number;
}

const R = 18;
const C = 2 * Math.PI * R;

/**
 * Circular status indicator (PRD 4.2):
 *  - indeterminate: rotating arc, no number
 *  - determinate: real progress arc + percentage
 *  - terminal: completed / failed / stopped icon
 */
export function ProgressRing({ session, size = 44 }: Props) {
  const mode = ringMode(session);
  return (
    <div
      className="relative shrink-0"
      style={{ width: size, height: size }}
      data-ring={mode.kind}
      aria-label={label(mode)}
      title={label(mode)}
    >
      <svg viewBox="0 0 44 44" width={size} height={size} className={mode.kind === "indeterminate" ? "animate-spin" : undefined} style={mode.kind === "indeterminate" ? { animationDuration: "1.1s" } : undefined}>
        <circle cx="22" cy="22" r={R} fill="none" stroke="currentColor" strokeWidth="4" className="text-slate-700/70" />
        {mode.kind === "indeterminate" && (
          <circle
            cx="22"
            cy="22"
            r={R}
            fill="none"
            stroke="currentColor"
            strokeWidth="4"
            strokeLinecap="round"
            strokeDasharray={`${C * 0.28} ${C}`}
            className="text-sky-400"
          />
        )}
        {mode.kind === "determinate" && (
          <circle
            cx="22"
            cy="22"
            r={R}
            fill="none"
            stroke="currentColor"
            strokeWidth="4"
            strokeLinecap="round"
            strokeDasharray={`${C * mode.value} ${C}`}
            transform="rotate(-90 22 22)"
            className="text-sky-400 transition-[stroke-dasharray] duration-500"
          />
        )}
        {mode.kind === "terminal" && <TerminalIcon outcome={mode.outcome} />}
        {mode.kind === "static" && <StaticIcon tone={mode.tone} />}
      </svg>
      {mode.kind === "determinate" && (
        <span className="absolute inset-0 flex items-center justify-center text-[10px] font-semibold tabular-nums text-sky-200">
          {Math.round(mode.value * 100)}%
        </span>
      )}
    </div>
  );
}

function label(m: RingMode): string {
  switch (m.kind) {
    case "indeterminate":
      return "실행 중 (진행률 미확인)";
    case "determinate":
      return `진행률 ${Math.round(m.value * 100)}%`;
    case "terminal":
      return m.outcome === "completed" ? "완료" : m.outcome === "failed" ? "실패" : "중단됨";
    case "static":
      return { idle: "유휴", attention: "사용자 개입 필요", unknown: "상태 불확실", pending: "대기" }[m.tone];
  }
}

function TerminalIcon({ outcome }: { outcome: "completed" | "failed" | "stopped" }) {
  if (outcome === "completed")
    return (
      <>
        <circle cx="22" cy="22" r={R} fill="none" stroke="currentColor" strokeWidth="4" className="text-emerald-500" />
        <path d="M14.5 22.5l5 5 10-11" fill="none" stroke="currentColor" strokeWidth="3.2" strokeLinecap="round" strokeLinejoin="round" className="text-emerald-400" />
      </>
    );
  if (outcome === "failed")
    return (
      <>
        <circle cx="22" cy="22" r={R} fill="none" stroke="currentColor" strokeWidth="4" className="text-rose-500" />
        <path d="M16 16l12 12M28 16L16 28" fill="none" stroke="currentColor" strokeWidth="3.2" strokeLinecap="round" className="text-rose-400" />
      </>
    );
  return (
    <>
      <circle cx="22" cy="22" r={R} fill="none" stroke="currentColor" strokeWidth="4" className="text-slate-400" />
      <rect x="16" y="16" width="12" height="12" rx="2" fill="currentColor" className="text-slate-300" />
    </>
  );
}

function StaticIcon({ tone }: { tone: "idle" | "attention" | "unknown" | "pending" }) {
  if (tone === "attention")
    return (
      <>
        <circle cx="22" cy="22" r={R} fill="none" stroke="currentColor" strokeWidth="4" className="animate-pulse text-amber-400" />
        <path d="M22 14v10M22 29v.5" fill="none" stroke="currentColor" strokeWidth="3.4" strokeLinecap="round" className="text-amber-300" />
      </>
    );
  if (tone === "idle")
    return (
      <>
        <circle cx="22" cy="22" r={R} fill="none" stroke="currentColor" strokeWidth="4" strokeDasharray="3 5" className="text-sky-700" />
        <path d="M18.5 16v12M25.5 16v12" stroke="currentColor" strokeWidth="3" strokeLinecap="round" className="text-sky-300/70" />
      </>
    );
  if (tone === "pending") return <circle cx="22" cy="22" r="3" fill="currentColor" className="text-slate-400" />;
  return (
    <text x="22" y="27.5" textAnchor="middle" fontSize="15" fontWeight="700" fill="currentColor" className="text-slate-400">
      ?
    </text>
  );
}
