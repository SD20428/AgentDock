import { useEffect, useState } from "react";
import { formatBytes } from "../lib/status";
import { api } from "../services/api";
import { useApp } from "../stores/AppStore";
import type { WslStatus } from "../types";

function Gauge({ label, pct, sub }: { label: string; pct: number | null; sub: string }) {
  const v = pct === null ? 0 : Math.max(0, Math.min(100, pct));
  const color = v >= 90 ? "bg-rose-500" : v >= 70 ? "bg-amber-500" : "bg-sky-500";
  return (
    <div className="rounded-xl border border-slate-800 bg-slate-900 p-4" data-gauge={label}>
      <div className="flex items-baseline justify-between">
        <span className="text-sm text-slate-400">{label}</span>
        <span className="text-2xl font-semibold tabular-nums text-slate-100">{pct === null ? "—" : `${v.toFixed(0)}%`}</span>
      </div>
      <div className="mt-3 h-2 overflow-hidden rounded-full bg-slate-800">
        <div className={`h-full ${color} transition-[width] duration-500`} style={{ width: `${v}%` }} />
      </div>
      <div className="mt-2 text-xs text-slate-500">{sub}</div>
    </div>
  );
}

export function SystemMonitor() {
  const { resource: r, sessions } = useApp();
  const [wsl, setWsl] = useState<WslStatus | null>(null);
  useEffect(() => {
    api.wslStatus().then(setWsl).catch(() => {});
  }, []);
  const name = (id: string) => sessions.find((s) => s.id === id)?.name ?? id.slice(0, 8);
  const memPct = r && r.memory_total_bytes ? (r.memory_used_bytes / r.memory_total_bytes) * 100 : null;
  const running = sessions.filter((s) => s.live).length;

  return (
    <div className="flex flex-col gap-5">
      <div className="grid grid-cols-1 gap-3 md:grid-cols-3">
        <Gauge label="CPU (시스템 전체)" pct={r ? r.cpu_percent : null} sub={r ? `${r.cpu_count} 논리 코어 · 2초 주기 측정` : "측정 중…"} />
        <Gauge label="RAM (시스템 전체)" pct={memPct} sub={r ? `${formatBytes(r.memory_used_bytes)} / ${formatBytes(r.memory_total_bytes)}` : "측정 중…"} />
        <div className="rounded-xl border border-slate-800 bg-slate-900 p-4">
          <div className="text-sm text-slate-400">AgentDock Core 프로세스</div>
          <div className="mt-1 text-2xl font-semibold tabular-nums text-slate-100">{r?.app ? formatBytes(r.app.memory_bytes) : "—"}</div>
          <div className="mt-1 text-xs text-slate-500">
            CPU {r?.app ? `${r.app.cpu_percent.toFixed(1)}%` : "—"} · PID {r?.app?.pid ?? "—"} · 실행 중 세션 {running}
          </div>
          <div className="mt-1 text-[11px] text-slate-600">WebView2 렌더러 프로세스는 별도로 집계되지 않습니다.</div>
        </div>
      </div>

      {r && r.warnings.length > 0 && (
        <div className="rounded-xl border border-amber-800 bg-amber-950/40 p-3 text-sm text-amber-200">
          {r.warnings.map((w) => (
            <div key={w}>⚠ {w}</div>
          ))}
        </div>
      )}

      <section className="rounded-xl border border-slate-800 bg-slate-900 p-4">
        <h2 className="mb-2 text-sm font-semibold text-slate-300">세션별 자원 (프로세스 트리 합계)</h2>
        <p className="mb-2 text-[11px] text-slate-500">세션별 값은 시스템 전체 값과 별개이며, 합계가 시스템 사용량과 일치한다고 가정하지 않습니다.</p>
        <table className="w-full text-sm" data-table="session-usage">
          <thead className="text-left text-xs text-slate-500">
            <tr>
              <th className="py-1">세션</th>
              <th>루트 PID</th>
              <th>프로세스</th>
              <th>CPU</th>
              <th>메모리</th>
            </tr>
          </thead>
          <tbody className="tabular-nums text-slate-300">
            {(r?.sessions ?? []).map((u) => (
              <tr key={u.session_id} className="border-t border-slate-800">
                <td className="py-1">{name(u.session_id)}</td>
                <td>{u.root_pid}</td>
                <td>{u.process_count}</td>
                <td>{u.cpu_percent.toFixed(1)}%</td>
                <td>{formatBytes(u.memory_bytes)}</td>
              </tr>
            ))}
            {(r?.sessions.length ?? 0) === 0 && (
              <tr>
                <td colSpan={5} className="py-2 text-slate-500">
                  실행 중인 세션 없음
                </td>
              </tr>
            )}
          </tbody>
        </table>
      </section>

      <section className="rounded-xl border border-slate-800 bg-slate-900 p-4">
        <h2 className="mb-2 text-sm font-semibold text-slate-300">CPU 상위 프로세스</h2>
        <table className="w-full text-sm">
          <thead className="text-left text-xs text-slate-500">
            <tr>
              <th className="py-1">이름</th>
              <th>PID</th>
              <th>CPU</th>
              <th>메모리</th>
            </tr>
          </thead>
          <tbody className="tabular-nums text-slate-300">
            {(r?.top_processes ?? []).map((p) => (
              <tr key={p.pid} className="border-t border-slate-800">
                <td className="py-1">{p.name}</td>
                <td>{p.pid}</td>
                <td>{p.cpu_percent.toFixed(1)}%</td>
                <td>{formatBytes(p.memory_bytes)}</td>
              </tr>
            ))}
          </tbody>
        </table>
      </section>

      <section className="rounded-xl border border-slate-800 bg-slate-900 p-4 text-sm" data-section="wsl">
        <h2 className="mb-2 font-semibold text-slate-300">WSL 환경</h2>
        {!wsl ? (
          <div className="text-slate-500">확인 중…</div>
        ) : wsl.installed ? (
          <div className="text-slate-300">
            설치됨 · 배포판: {wsl.distros.length ? wsl.distros.join(", ") : "없음"} {wsl.default_distro && <span className="text-slate-500">(기본: {wsl.default_distro})</span>}
            {wsl.error && <div className="text-amber-300">{wsl.error}</div>}
            <div className="mt-1 text-[11px] text-slate-500">WSL 내부 개별 프로세스 자원은 Linux 측 모니터링 어댑터(개발 예정)가 필요합니다. 현재는 wsl.exe 프로세스 트리 기준으로 측정합니다.</div>
          </div>
        ) : (
          <div className="text-slate-400">WSL 사용 불가: {wsl.error} — Windows 기능은 정상 동작합니다.</div>
        )}
      </section>
    </div>
  );
}
