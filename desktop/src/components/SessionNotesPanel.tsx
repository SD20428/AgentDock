import { useEffect, useState } from "react";
import { formatDateTime } from "../lib/status";
import { api, errorText } from "../services/api";
import type { SessionNotes } from "../types";

const EMPTY: SessionNotes = { goal: "", success_criteria: "", verify_command: "", memo: "", tags: [], archived: false, updated_at: "" };
const input =
  "w-full rounded-md border border-slate-700 bg-slate-950 px-2.5 py-1.5 text-sm text-slate-100 placeholder:text-slate-500 focus:border-sky-500 focus:outline-none";

/** User-written notes. Stored apart from collected data; nothing here runs. */
export function SessionNotesPanel({ sessionId, onSaved }: { sessionId: string; onSaved?: (n: SessionNotes) => void }) {
  const [n, setN] = useState<SessionNotes>(EMPTY);
  const [tags, setTags] = useState("");
  const [state, setState] = useState<{ busy: boolean; msg: string | null; err: boolean }>({ busy: false, msg: null, err: false });
  useEffect(() => {
    api
      .getSessionNotes(sessionId)
      .then((x) => {
        setN(x);
        setTags(x.tags.join(", "));
      })
      .catch((e) => setState({ busy: false, msg: `메모를 불러오지 못했습니다: ${errorText(e)}`, err: true }));
  }, [sessionId]);
  const save = async (patch: Partial<SessionNotes> = {}) => {
    setState({ busy: true, msg: null, err: false });
    try {
      const saved = await api.setSessionNotes(sessionId, { ...n, ...patch, tags: tags.split(",").map((t) => t.trim()).filter(Boolean) });
      setN(saved);
      setTags(saved.tags.join(", "));
      onSaved?.(saved);
      setState({ busy: false, msg: "저장했습니다", err: false });
    } catch (e) {
      setState({ busy: false, msg: errorText(e), err: true });
    }
  };
  const set = (k: keyof SessionNotes) => (e: React.ChangeEvent<HTMLInputElement | HTMLTextAreaElement>) => setN((x) => ({ ...x, [k]: e.target.value }));
  return (
    <form
      className="flex flex-col gap-2 text-sm"
      data-session-notes={sessionId}
      onSubmit={(e) => {
        e.preventDefault();
        void save();
      }}
    >
      <div className="text-xs text-slate-500">사용자가 작성하는 메모입니다. 수집된 실행 데이터와 따로 저장되며, 결과 검토에서도 "사용자 작성"으로 구분해 표시합니다.</div>
      <label className="text-xs text-slate-400">
        목적
        <input className={input} value={n.goal} onChange={set("goal")} placeholder="이 세션으로 하려는 일" name="goal" />
      </label>
      <label className="text-xs text-slate-400">
        성공 조건
        <textarea className={`${input} min-h-16`} value={n.success_criteria} onChange={set("success_criteria")} placeholder="무엇이 확인되면 완료인지" name="success_criteria" />
      </label>
      <label className="text-xs text-slate-400">
        검증 명령 <span className="text-amber-300">(저장만 합니다 — AgentDock이 실행하지 않습니다)</span>
        <input className={`${input} font-mono`} value={n.verify_command} onChange={set("verify_command")} placeholder="예: npm test" name="verify_command" />
      </label>
      <label className="text-xs text-slate-400">
        메모
        <textarea className={`${input} min-h-20`} value={n.memo} onChange={set("memo")} name="memo" />
      </label>
      <label className="text-xs text-slate-400">
        태그 (쉼표로 구분)
        <input className={input} value={tags} onChange={(e) => setTags(e.target.value)} placeholder="예: ci, bugfix" name="tags" />
      </label>
      <div className="flex flex-wrap items-center gap-2">
        <button type="submit" disabled={state.busy} className="rounded-md bg-sky-600 px-3 py-1.5 text-sm font-medium text-white hover:bg-sky-500 disabled:opacity-50">
          저장
        </button>
        <button
          type="button"
          disabled={state.busy}
          onClick={() => save({ archived: !n.archived })}
          className="rounded-md border border-slate-700 px-3 py-1.5 text-sm text-slate-200 hover:bg-slate-800 disabled:opacity-50"
          data-action="archive"
          title="보관은 목록에서 숨기기만 합니다. 프로세스를 멈추거나 데이터를 지우지 않습니다."
        >
          {n.archived ? "보관 해제" : "보관 (목록에서 숨기기)"}
        </button>
        {n.updated_at && <span className="text-xs text-slate-500">마지막 저장 {formatDateTime(n.updated_at)}</span>}
        {state.msg && <span className={`text-xs ${state.err ? "text-rose-300" : "text-emerald-300"}`}>{state.msg}</span>}
      </div>
    </form>
  );
}
