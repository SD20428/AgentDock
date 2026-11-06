import { useState } from "react";
import { api, errorText } from "../services/api";

/** Export (JSONL file in the data folder) and delete of stored event logs (PRD 8.3). */
export function LogActions({ sessionId, projectId, label, onDeleted }: { sessionId?: string; projectId?: string; label: string; onDeleted?: () => void }) {
  const [msg, setMsg] = useState<string | null>(null);
  const [confirm, setConfirm] = useState(false);
  const scope = { sessionId, projectId };
  const exportLog = async () => {
    try {
      const r = await api.exportEvents(scope);
      setMsg(`${r.count}개 이벤트 내보냄: ${r.path}`);
    } catch (e) {
      setMsg(errorText(e));
    }
  };
  const del = async () => {
    setConfirm(false);
    try {
      const n = await api.deleteEvents(scope);
      setMsg(`${n}개 이벤트 삭제됨`);
      onDeleted?.();
    } catch (e) {
      setMsg(errorText(e));
    }
  };
  const btn = "rounded border border-slate-700 px-2 py-0.5 text-xs text-slate-400 hover:bg-slate-800";
  return (
    <span className="flex flex-wrap items-center justify-end gap-1" data-log-actions>
      {msg && (
        <span className="max-w-[28rem] truncate text-[11px] text-slate-400" title={msg}>
          {msg}
        </span>
      )}
      <button type="button" className={btn} onClick={exportLog} data-action="export-log" title={`${label}를 AgentDock Event v1 JSONL 파일로 내보냅니다`}>
        내보내기
      </button>
      {confirm ? (
        <>
          <button type="button" className="rounded bg-rose-700 px-2 py-0.5 text-xs text-white hover:bg-rose-600" onClick={del} data-action="confirm-delete-log">
            {label} 삭제 확인
          </button>
          <button type="button" className={btn} onClick={() => setConfirm(false)}>
            취소
          </button>
        </>
      ) : (
        <button type="button" className={btn} onClick={() => setConfirm(true)} data-action="delete-log">
          삭제…
        </button>
      )}
    </span>
  );
}
