import { Fragment, useEffect, useState } from "react";
import { Planned } from "../components/Planned";
import { ConfidenceTag } from "../components/StateBadge";
import { formatDateTime } from "../lib/status";
import { api, errorText } from "../services/api";
import { useApp } from "../stores/AppStore";
import type { AdapterInfo, AgentDockEvent, AppSettings } from "../types";

function useAdapters() {
  const [a, setA] = useState<AdapterInfo[]>([]);
  useEffect(() => {
    api.adapters().then(setA).catch(() => {});
  }, []);
  return a;
}

export function Agents() {
  const adapters = useAdapters().filter((a) => a.id === "claude_code" || a.id === "codex_cli");
  return (
    <div className="flex flex-col gap-4">
      <p className="text-sm text-slate-400">
        AI 에이전트 상태는 구조화된 이벤트(Claude Code Hooks, Codex <code>exec --json</code>)가 연결된 뒤에만 표시합니다. 이벤트 없이 에이전트·서브에이전트를 추정하여 만들지 않습니다.
      </p>
      {adapters.map((a) => (
        <Planned key={a.id} title={a.name} phase="Phase 3">
          예정 이벤트: {a.planned_events.join(", ")}
        </Planned>
      ))}
      <Planned title="서브에이전트 계층 트리" phase="Phase 3">
        Agent ID, Agent Type, Parent Session ID, 시작/종료 시간, 현재 상태, 마지막 활동을 부모 세션 아래 표시합니다.
      </Planned>
    </div>
  );
}

export function Training() {
  const adapters = useAdapters().filter((a) => a.id === "training");
  return (
    <div className="flex flex-col gap-4">
      <p className="text-sm text-slate-400">
        학습 진행률은 JSONL/CSV/TensorBoard 로그가 연결된 경우에만 표시합니다. 일반 프로세스 관찰만으로 Epoch·Loss를 알 수 있다고 가정하지 않습니다.
      </p>
      {adapters.map((a) => (
        <Planned key={a.id} title={a.name} phase="Phase 4">
          예정 이벤트: {a.planned_events.join(", ")}
        </Planned>
      ))}
      <Planned title="Loss / Accuracy 그래프, 예상 잔여 시간(추정치)" phase="Phase 4" />
    </div>
  );
}

export function EventHistory() {
  const { sessionById } = useApp();
  const [events, setEvents] = useState<AgentDockEvent[]>([]);
  const [filter, setFilter] = useState("");
  const [open, setOpen] = useState<string | null>(null);
  const reload = () => api.listEvents({ limit: 500 }).then(setEvents).catch(() => {});
  useEffect(() => {
    reload();
  }, []);
  const shown = events.filter((e) => !filter || e.event_type.includes(filter) || e.session_id.includes(filter));
  return (
    <div className="flex flex-col gap-3">
      <div className="flex items-center gap-2">
        <input
          value={filter}
          onChange={(e) => setFilter(e.target.value)}
          placeholder="event_type 또는 session_id 필터"
          className="w-80 rounded-md border border-slate-700 bg-slate-950 px-2.5 py-1.5 text-sm text-slate-100 placeholder:text-slate-500"
        />
        <button type="button" onClick={reload} className="rounded-md border border-slate-700 px-3 py-1.5 text-sm text-slate-300 hover:bg-slate-800">
          새로고침
        </button>
        <span className="text-xs text-slate-500">
          {shown.length} / {events.length} (최근 500개, SQLite 저장분)
        </span>
      </div>
      <table className="w-full text-sm" data-table="events">
        <thead className="text-left text-xs text-slate-500">
          <tr>
            <th className="py-1">시각</th>
            <th>이벤트</th>
            <th>세션</th>
            <th>출처</th>
            <th>근거</th>
          </tr>
        </thead>
        <tbody className="text-slate-300">
          {shown.map((e) => (
            <Fragment key={e.event_id}>
              <tr className="cursor-pointer border-t border-slate-800 hover:bg-slate-900" onClick={() => setOpen(open === e.event_id ? null : e.event_id)}>
                <td className="py-1 text-xs tabular-nums text-slate-400">{formatDateTime(e.timestamp)}</td>
                <td className="font-mono text-xs">{e.event_type}</td>
                <td className="max-w-56 truncate text-xs">{sessionById.get(e.session_id)?.name ?? e.session_id}</td>
                <td className="text-xs text-slate-400">{e.source}</td>
                <td>
                  <ConfidenceTag confidence={e.confidence} />
                </td>
              </tr>
              {open === e.event_id && (
                <tr>
                  <td colSpan={5}>
                    <pre className="overflow-x-auto rounded bg-slate-950 p-2 text-[11px] text-slate-300">{JSON.stringify(e, null, 2)}</pre>
                  </td>
                </tr>
              )}
            </Fragment>
          ))}
        </tbody>
      </table>
    </div>
  );
}

export function Settings() {
  const { appInfo, sessions } = useApp();
  const [s, setS] = useState<AppSettings | null>(null);
  const [msg, setMsg] = useState<string | null>(null);
  const [confirmQuit, setConfirmQuit] = useState(false);
  useEffect(() => {
    api.getSettings().then(setS).catch((e) => setMsg(errorText(e)));
  }, []);
  const save = async () => {
    if (!s) return;
    try {
      setS(await api.saveSettings(s));
      setMsg("저장되었습니다.");
    } catch (e) {
      setMsg(errorText(e));
    }
  };
  const running = sessions.filter((x) => x.live);
  const input = "w-28 rounded-md border border-slate-700 bg-slate-950 px-2 py-1 text-sm text-slate-100";
  return (
    <div className="flex max-w-3xl flex-col gap-5">
      <section className="rounded-xl border border-slate-800 bg-slate-900 p-4 text-sm">
        <h2 className="mb-3 font-semibold text-slate-200">모니터링</h2>
        {s && (
          <div className="flex flex-col gap-3 text-slate-300">
            <label className="flex items-center justify-between gap-4">
              <span>
                유휴(IDLE) 판단 기준 (초)
                <span className="block text-xs text-slate-500">출력이 없을 때 추정 상태로 표시합니다. 입력 대기로 확정하지 않습니다.</span>
              </span>
              <input type="number" className={input} value={s.idle_after_secs} min={2} max={3600} onChange={(e) => setS({ ...s, idle_after_secs: Number(e.target.value) })} />
            </label>
            <label className="flex items-center justify-between gap-4">
              <span>
                세션 종료 시 출력 마지막 16KB 저장
                <span className="block text-xs text-slate-500">기본 꺼짐. 켜면 ANSI 제거 + 민감정보 마스킹 후 SQLite에 저장합니다.</span>
              </span>
              <input type="checkbox" checked={s.persist_output_tail} onChange={(e) => setS({ ...s, persist_output_tail: e.target.checked })} className="h-4 w-4" />
            </label>
            <label className="flex items-center justify-between gap-4">
              <span>이벤트 보존 기간 (일)</span>
              <input type="number" className={input} value={s.retention_days} min={1} max={3650} onChange={(e) => setS({ ...s, retention_days: Number(e.target.value) })} />
            </label>
            <div className="flex items-center gap-3">
              <button type="button" onClick={save} className="rounded-md bg-sky-600 px-4 py-1.5 font-medium text-white hover:bg-sky-500">
                저장
              </button>
              {msg && <span className="text-xs text-slate-400">{msg}</span>}
            </div>
          </div>
        )}
      </section>

      <section className="rounded-xl border border-slate-800 bg-slate-900 p-4 text-sm text-slate-300">
        <h2 className="mb-2 font-semibold text-slate-200">애플리케이션 정보</h2>
        {appInfo && (
          <dl className="grid grid-cols-[auto_1fr] gap-x-4 gap-y-1" data-app-info>
            <dt className="text-slate-500">버전</dt>
            <dd>{appInfo.version}</dd>
            <dt className="text-slate-500">Host ID</dt>
            <dd>{appInfo.host_id}</dd>
            <dt className="text-slate-500">플랫폼</dt>
            <dd>{appInfo.platform}</dd>
            <dt className="text-slate-500">DB 스키마</dt>
            <dd>v{appInfo.db_version}</dd>
            <dt className="text-slate-500">이벤트 스키마</dt>
            <dd>AgentDock Event v{appInfo.event_schema_version}</dd>
          </dl>
        )}
        <p className="mt-3 text-xs text-slate-500">
          창 닫기: 실행 중 세션이 있으면 시스템 트레이로 숨겨지고 모니터링이 계속됩니다. 완전 종료 후 세션 유지(별도 Supervisor 프로세스)는 아직 지원하지 않습니다.
        </p>
      </section>

      <section className="rounded-xl border border-rose-900/60 bg-slate-900 p-4 text-sm">
        <h2 className="mb-2 font-semibold text-slate-200">완전 종료</h2>
        {!confirmQuit ? (
          <button type="button" onClick={() => setConfirmQuit(true)} className="rounded-md border border-rose-700 px-3 py-1.5 text-rose-300 hover:bg-rose-950">
            AgentDock 종료…
          </button>
        ) : (
          <div className="flex flex-col gap-2">
            <div className="text-slate-300">
              {running.length > 0
                ? `실행 중인 세션 ${running.length}개(${running.map((r) => r.name).join(", ")})가 중지됩니다.`
                : "실행 중인 세션이 없습니다."}
            </div>
            <div className="flex gap-2">
              <button type="button" onClick={() => api.quitApp()} className="rounded-md bg-rose-700 px-3 py-1.5 text-white hover:bg-rose-600">
                세션 중지 후 종료
              </button>
              <button type="button" onClick={() => setConfirmQuit(false)} className="rounded-md border border-slate-700 px-3 py-1.5 text-slate-300">
                취소
              </button>
            </div>
          </div>
        )}
      </section>
    </div>
  );
}
