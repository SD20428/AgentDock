import { useEffect, useMemo, useState } from "react";
import { useNow } from "../hooks/useNow";
import { formatDuration, formatTime } from "../lib/status";
import { api } from "../services/api";
import type { AgentDockEvent, MetricPoint, SessionSnapshot } from "../types";

const SUB_TONE: Record<string, string> = {
  RUNNING: "bg-sky-500/15 text-sky-300",
  COMPLETED: "bg-emerald-500/15 text-emerald-300",
  UNKNOWN: "bg-slate-500/20 text-slate-400",
};
const SUB_LABEL: Record<string, string> = { RUNNING: "실행 중", COMPLETED: "종료 보고됨", UNKNOWN: "종료 미확인" };

/** Sub-agents under their parent session (PRD FR-06). Only agents reported by events. */
export function SubagentTree({ s }: { s: SessionSnapshot }) {
  const now = useNow(1000);
  if (s.subagents.length === 0) {
    return <div className="text-xs text-slate-500">보고된 서브에이전트 없음 (SubagentStart 이벤트가 있을 때만 표시)</div>;
  }
  return (
    <ul className="space-y-1.5 border-l border-slate-700 pl-3" data-subagent-tree={s.id}>
      <li className="text-[11px] text-slate-500">
        부모: 이 세션 <span className="font-mono">{s.id.slice(0, 12)}</span> · 서브에이전트는 별도 프로세스 세션이 아니며 SubagentStart/Stop 이벤트로만 표시합니다
      </li>
      {s.subagents.map((a) => {
        const end = a.ended_at ? Date.parse(a.ended_at) : now;
        return (
          <li key={a.agent_id} className="relative text-xs" data-subagent={a.agent_id}>
            <span className="absolute -left-3 top-2 h-px w-2.5 bg-slate-700" />
            <div className="flex flex-wrap items-center gap-2">
              <span className="font-medium text-slate-200">{a.agent_type ?? "subagent"}</span>
              <span className={`rounded px-1.5 py-0.5 text-[10px] ${SUB_TONE[a.state] ?? SUB_TONE.UNKNOWN}`}>{SUB_LABEL[a.state] ?? a.state}</span>
              <span className="font-mono text-[10px] text-slate-500" title="Agent ID">
                {a.agent_id.slice(0, 12)}
              </span>
              <span className="tabular-nums text-slate-500">
                {formatTime(a.started_at)}
                {a.ended_at ? ` → ${formatTime(a.ended_at)}` : ""} · {formatDuration(end - Date.parse(a.started_at))}
              </span>
              {a.tool_calls > 0 && <span className="text-slate-500">도구 {a.tool_calls}회</span>}
            </div>
            {a.task && <div className="truncate text-[11px] text-slate-300" title={a.task}>전달된 작업: {a.task}</div>}
            {a.last_activity && <div className="truncate font-mono text-[11px] text-slate-400">마지막 활동: {a.last_activity}</div>}
            {a.result_summary && <div className="truncate text-[11px] text-emerald-200/80" title={a.result_summary}>완료 요약: {a.result_summary}</div>}
            {a.state === "UNKNOWN" && <div className="text-[11px] text-amber-300/80">부모 세션은 끝났지만 이 서브에이전트의 종료 이벤트가 없어 결과를 알 수 없습니다</div>}
          </li>
        );
      })}
    </ul>
  );
}

/** Recent tool / task events for an agent session. */
export function AgentTimeline({ s, limit = 40 }: { s: SessionSnapshot; limit?: number }) {
  const [events, setEvents] = useState<AgentDockEvent[]>([]);
  useEffect(() => {
    api.listEvents({ sessionId: s.id, limit }).then(setEvents).catch(() => {});
  }, [s.id, s.last_event_at, limit]);
  return (
    <ol className="max-h-72 space-y-1 overflow-y-auto font-mono text-[11px]" data-agent-timeline={s.id}>
      {events.length === 0 && <li className="text-slate-600">이벤트 없음</li>}
      {events.map((e) => {
        const p = e.payload as Record<string, unknown>;
        const failed = p.success === false || e.event_type.endsWith("failed");
        const text = (p.summary as string) ?? (p.message as string) ?? (p.reason as string) ?? (p.agent_type as string) ?? "";
        return (
          <li key={e.event_id} className="flex gap-2">
            <span className="shrink-0 tabular-nums text-slate-500">{formatTime(e.timestamp)}</span>
            <span className={`shrink-0 ${failed ? "text-rose-300" : e.event_type.startsWith("session.waiting") ? "text-amber-300" : "text-sky-300"}`}>{e.event_type}</span>
            {typeof p.agent_id === "string" && <span className="shrink-0 text-violet-300">[{String(p.agent_type ?? p.agent_id).slice(0, 14)}]</span>}
            <span className="truncate text-slate-300">{text}</span>
          </li>
        );
      })}
    </ol>
  );
}

function LineChart({ title, series, testId }: { title: string; series: Array<{ name: string; color: string; points: Array<[number, number]> }>; testId: string }) {
  const W = 420;
  const H = 150;
  const P = { l: 40, r: 10, t: 10, b: 22 };
  const all = series.flatMap((s) => s.points);
  if (all.length < 2) {
    return (
      <div className="rounded-lg border border-slate-800 p-3 text-xs text-slate-500" data-chart={testId}>
        {title}: 데이터 부족
      </div>
    );
  }
  const xs = all.map((p) => p[0]);
  const ys = all.map((p) => p[1]);
  const [x0, x1] = [Math.min(...xs), Math.max(...xs)];
  let [y0, y1] = [Math.min(...ys), Math.max(...ys)];
  if (y0 === y1) [y0, y1] = [y0 - 1, y1 + 1];
  const sx = (x: number) => P.l + ((x - x0) / (x1 - x0 || 1)) * (W - P.l - P.r);
  const sy = (y: number) => P.t + (1 - (y - y0) / (y1 - y0)) * (H - P.t - P.b);
  const fmt = (v: number) => (Math.abs(v) >= 100 ? v.toFixed(0) : v.toFixed(3));
  return (
    <figure className="rounded-lg border border-slate-800 p-2" data-chart={testId}>
      <figcaption className="mb-1 flex gap-3 px-1 text-[11px] text-slate-400">
        <span className="font-medium text-slate-300">{title}</span>
        {series.map((s) => (
          <span key={s.name} className="inline-flex items-center gap-1">
            <span className="inline-block h-0.5 w-3" style={{ background: s.color }} />
            {s.name}
          </span>
        ))}
      </figcaption>
      <svg viewBox={`0 0 ${W} ${H}`} className="w-full" role="img" aria-label={title}>
        {[0, 0.5, 1].map((f) => {
          const y = y0 + f * (y1 - y0);
          return (
            <g key={f}>
              <line x1={P.l} x2={W - P.r} y1={sy(y)} y2={sy(y)} stroke="#1e293b" />
              <text x={P.l - 4} y={sy(y) + 3} textAnchor="end" fontSize="9" fill="#64748b">
                {fmt(y)}
              </text>
            </g>
          );
        })}
        <text x={P.l} y={H - 6} fontSize="9" fill="#64748b">
          {x0}
        </text>
        <text x={W - P.r} y={H - 6} fontSize="9" fill="#64748b" textAnchor="end">
          {x1} (epoch/step)
        </text>
        {series.map((s) => (
          <polyline key={s.name} fill="none" stroke={s.color} strokeWidth="1.8" points={s.points.map(([x, y]) => `${sx(x).toFixed(1)},${sy(y).toFixed(1)}`).join(" ")} />
        ))}
      </svg>
    </figure>
  );
}

const TRAINING_STATUS: Record<string, string> = {
  started: "시작됨",
  progress: "진행 중",
  completed: "완료 (로그 보고)",
  failed: "실패 (로그 보고)",
  ended_unconfirmed: "종료 — 학습 완료 미확인",
};

/** Training metrics: counters, ETA estimate and loss/accuracy charts (PRD FR-07). */
export function TrainingPanel({ s }: { s: SessionSnapshot }) {
  const [hist, setHist] = useState<MetricPoint[]>([]);
  useEffect(() => {
    let alive = true;
    const load = () => api.trainingMetrics(s.id).then((h) => alive && setHist(h)).catch(() => {});
    load();
    const t = s.live ? setInterval(load, 2000) : undefined;
    return () => {
      alive = false;
      if (t) clearInterval(t);
    };
  }, [s.id, s.live]);
  const t = s.training;
  const pick = (k: keyof MetricPoint) =>
    hist.flatMap((h, i): Array<[number, number]> => (typeof h[k] === "number" ? [[(h.step ?? h.epoch ?? i + 1) as number, h[k] as number]] : []));
  const lossSeries = useMemo(
    () => [
      { name: "loss", color: "#38bdf8", points: pick("loss") },
      { name: "val_loss", color: "#f59e0b", points: pick("val_loss") },
    ],
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [hist],
  );
  const accSeries = useMemo(
    () => [
      { name: "accuracy", color: "#34d399", points: pick("accuracy") },
      { name: "val_accuracy", color: "#a78bfa", points: pick("val_accuracy") },
    ],
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [hist],
  );
  if (!t) {
    return (
      <div className="text-sm text-slate-500" data-training-unknown>
        <span className="mr-1 rounded bg-slate-700 px-1.5 py-0.5 text-xs text-slate-200">학습 상태 UNKNOWN</span>
        {s.live ? "아직 학습 로그 이벤트가 없습니다." : "학습 로그가 수신되지 않았습니다 (프로세스 종료 상태만 알 수 있음)."} 로그가 없으면 Epoch·Loss를 알 수 없으므로 표시하지 않습니다.
      </div>
    );
  }
  const cells: Array<[string, string]> = [
    ["상태", TRAINING_STATUS[t.status] ?? t.status],
    ["Epoch", t.epoch !== null ? `${t.epoch}${t.total_epochs ? ` / ${t.total_epochs}` : ""}` : "—"],
    ["Step", t.step !== null ? `${t.step}${t.total_steps ? ` / ${t.total_steps}` : ""}` : "—"],
    ["진행률", s.progress !== null ? `${(s.progress * 100).toFixed(1)}% (보고된 카운터 기준)` : "알 수 없음"],
    ["Train loss", t.loss?.toFixed(5) ?? "—"],
    ["Val loss", t.val_loss?.toFixed(5) ?? "—"],
    ["Accuracy", t.accuracy?.toFixed(4) ?? "—"],
    ["Val accuracy", t.val_accuracy?.toFixed(4) ?? "—"],
    ["예상 잔여 시간", t.eta_secs !== null ? `약 ${formatDuration(t.eta_secs * 1000)} (추정치)` : "데이터 부족 — 표시 안 함"],
  ];
  return (
    <div className="flex flex-col gap-3" data-training-panel={s.id}>
      {t.error && <div className="rounded bg-rose-950/60 px-2 py-1 text-sm text-rose-300">학습 실패: {t.error}</div>}
      <dl className="grid grid-cols-2 gap-x-4 gap-y-1 text-sm md:grid-cols-3">
        {cells.map(([k, v]) => (
          <div key={k} className="flex justify-between gap-2 border-b border-slate-800/60 py-0.5">
            <dt className="text-slate-500">{k}</dt>
            <dd className="tabular-nums text-slate-200" data-metric={k}>
              {v}
            </dd>
          </div>
        ))}
      </dl>
      <div className="grid grid-cols-1 gap-3 xl:grid-cols-2">
        <LineChart title="Loss" series={lossSeries} testId="loss" />
        <LineChart title="Accuracy" series={accSeries} testId="accuracy" />
      </div>
      <div className="text-[11px] text-slate-500">{hist.length}개 측정점 · 진행률과 잔여 시간은 별개입니다 (잔여 시간은 경과 시간 기반 추정).</div>
    </div>
  );
}
