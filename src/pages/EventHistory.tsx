import { Fragment, useEffect, useState } from "react";
import { LogActions } from "../components/LogActions";
import { ConfidenceTag } from "../components/StateBadge";
import { formatDateTime } from "../lib/status";
import { api } from "../services/api";
import { useApp } from "../stores/AppStore";
import type { AgentDockEvent } from "../types";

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
        <span className="ml-auto">
          <LogActions label="전체 로그" onDeleted={reload} />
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
