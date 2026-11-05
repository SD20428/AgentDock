import type { ReactNode } from "react";

/** Honest placeholder for features that are not implemented yet (no fake buttons). */
export function Planned({ title, phase, children }: { title: string; phase: string; children?: ReactNode }) {
  return (
    <div className="rounded-xl border border-dashed border-slate-700 bg-slate-900/50 p-5">
      <div className="flex items-center gap-2">
        <span className="rounded bg-slate-700 px-2 py-0.5 text-[11px] font-semibold text-slate-200">개발 예정 · {phase}</span>
        <h3 className="font-medium text-slate-200">{title}</h3>
      </div>
      {children && <div className="mt-3 text-sm text-slate-400">{children}</div>}
    </div>
  );
}
