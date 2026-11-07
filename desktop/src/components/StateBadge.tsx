import { CONFIDENCE_LABEL, STATE_LABEL, stateTone, type Tone } from "../lib/status";
import type { Confidence, SessionState } from "../types";

const TONE: Record<Tone, string> = {
  run: "bg-sky-500/15 text-sky-300 ring-sky-500/30",
  ok: "bg-emerald-500/15 text-emerald-300 ring-emerald-500/30",
  bad: "bg-rose-500/15 text-rose-300 ring-rose-500/30",
  warn: "bg-amber-500/15 text-amber-300 ring-amber-500/30",
  info: "bg-indigo-500/15 text-indigo-300 ring-indigo-500/30",
  muted: "bg-slate-500/15 text-slate-300 ring-slate-500/30",
};

export function StateBadge({ state, confidence }: { state: SessionState; confidence?: Confidence }) {
  return (
    <span className="inline-flex items-center gap-1.5">
      <span className={`rounded-md px-2 py-0.5 text-xs font-medium ring-1 ring-inset ${TONE[stateTone(state)]}`} data-state={state}>
        {STATE_LABEL[state]}
      </span>
      {confidence && confidence !== "observed" && (
        <span className="rounded px-1.5 py-0.5 text-[10px] text-slate-400 ring-1 ring-inset ring-slate-600" title="상태 판단 근거 유형 (확률 아님)">
          {CONFIDENCE_LABEL[confidence]}
        </span>
      )}
    </span>
  );
}

export function ConfidenceTag({ confidence }: { confidence: Confidence }) {
  const cls =
    confidence === "observed"
      ? "text-emerald-300 ring-emerald-600/40"
      : confidence === "inferred"
        ? "text-amber-300 ring-amber-600/40"
        : "text-slate-400 ring-slate-600";
  return (
    <span className={`rounded px-1.5 py-0.5 text-[10px] ring-1 ring-inset ${cls}`} title={`판단 근거: ${confidence} (observed=실제 확인 / inferred=규칙 기반 추정 / unknown=정보 부족)`} data-confidence={confidence}>
      {CONFIDENCE_LABEL[confidence]}
    </span>
  );
}
