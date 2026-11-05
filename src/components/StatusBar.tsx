import { formatBytes, needsAttention } from "../lib/status";
import { useApp } from "../stores/AppStore";

function Stat({ label, value, sub, tone = "text-slate-100", testId }: { label: string; value: string; sub?: string; tone?: string; testId?: string }) {
  return (
    <div className="min-w-0 flex-1 rounded-xl border border-slate-800 bg-slate-900 px-4 py-3" data-stat={testId}>
      <div className="text-[11px] uppercase tracking-wide text-slate-500">{label}</div>
      <div className={`mt-0.5 text-xl font-semibold tabular-nums ${tone}`}>{value}</div>
      {sub && <div className="truncate text-[11px] text-slate-500">{sub}</div>}
    </div>
  );
}

/** Top status strip (PRD 4.1.B). */
export function StatusBar() {
  const { sessions, resource, recentAlerts } = useApp();
  const running = sessions.filter((s) => s.live).length;
  const liveAgents = sessions.filter((s) => s.live && (s.agent === "claude_code" || s.agent === "codex"));
  const subs = liveAgents.reduce((n, s) => n + s.subagents.filter((a) => a.state === "RUNNING").length, 0);
  const attention = sessions.filter(needsAttention).length;
  const failed = sessions.filter((s) => s.state === "FAILED").length;
  const memPct = resource && resource.memory_total_bytes > 0 ? (resource.memory_used_bytes / resource.memory_total_bytes) * 100 : null;
  return (
    <div className="flex flex-wrap gap-3">
      <Stat testId="running" label="실행 중 세션" value={String(running)} sub={`전체 ${sessions.length}개`} tone={running ? "text-sky-300" : "text-slate-100"} />
      <Stat testId="agents" label="실행 중 AI 에이전트" value={String(liveAgents.length)} sub={`서브에이전트 실행 ${subs}개 · 이벤트 기준`} tone={liveAgents.length ? "text-orange-300" : "text-slate-100"} />
      <Stat testId="attention" label="사용자 개입 필요" value={String(attention)} sub="명시적 이벤트 기준" tone={attention ? "text-amber-300" : "text-slate-100"} />
      <Stat
        testId="cpu"
        label="CPU / RAM"
        value={resource ? `${resource.cpu_percent.toFixed(0)}% · ${memPct?.toFixed(0) ?? "—"}%` : "측정 중…"}
        sub={resource ? `${formatBytes(resource.memory_used_bytes)} / ${formatBytes(resource.memory_total_bytes)}` : undefined}
      />
      <Stat
        testId="alerts"
        label="오류 / 경고"
        value={`${failed} / ${recentAlerts.filter((a) => a.event_type === "resource.warning").length}`}
        sub={recentAlerts[0] ? `${recentAlerts[0].event_type} · ${String(recentAlerts[0].payload.error ?? (recentAlerts[0].payload.warnings as string[] | undefined)?.[0] ?? "")}` : "최근 알림 없음"}
        tone={failed ? "text-rose-300" : "text-slate-100"}
      />
    </div>
  );
}
