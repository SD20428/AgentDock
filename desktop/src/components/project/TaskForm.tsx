import { useState } from "react";
import { api, errorText } from "../../services/api";
import type { Board, Task } from "../../types";
import { btn, btnPrimary, Field, input, Msg } from "./ui";

/** A task assigned by the user. Same task / run model as manager delegation. */
export function TaskForm({
  board,
  parentId,
  onCreated,
  onCancel,
  initial,
}: {
  board: Board;
  parentId?: string | null;
  onCreated: (t: Task) => void;
  onCancel?: () => void;
  /** Pre-filled from the goal box ("작업자에게 바로"). */
  initial?: { title?: string; instructions?: string };
}) {
  const workers = board.placements.filter((p) => p.role === "worker" && !p.retired_at);
  const [title, setTitle] = useState(initial?.title ?? "");
  const [instructions, setInstructions] = useState(initial?.instructions ?? "");
  const [acceptance, setAcceptance] = useState("");
  const [constraints, setConstraints] = useState("");
  const [assignee, setAssignee] = useState(workers[0]?.id ?? "");
  const [deps, setDeps] = useState<string[]>([]);
  const [isolation, setIsolation] = useState(board.project.config.policy.default_isolation);
  const [busy, setBusy] = useState(false);
  const [msg, setMsg] = useState<{ ok: boolean; text: string } | null>(null);
  const submit = async (e: React.FormEvent) => {
    e.preventDefault();
    setBusy(true);
    setMsg(null);
    try {
      const t = await api.createTask(board.project.id, {
        title,
        instructions,
        acceptance,
        constraints,
        placement_id: assignee || null,
        parent_task_id: parentId ?? null,
        depends_on: deps,
        isolation,
      });
      onCreated(t);
    } catch (err) {
      setMsg({ ok: false, text: errorText(err) });
    } finally {
      setBusy(false);
    }
  };
  return (
    <form onSubmit={submit} className="flex flex-col gap-2" data-testid="task-form">
      <Field label="작업 제목">
        <input className={input} value={title} onChange={(e) => setTitle(e.target.value)} name="title" />
      </Field>
      <Field label="구체적인 작업 지시">
        <textarea className={`${input} min-h-20`} value={instructions} onChange={(e) => setInstructions(e.target.value)} name="instructions" />
      </Field>
      <div className="grid grid-cols-1 gap-2 md:grid-cols-2">
        <Field label="완료 조건">
          <textarea className={`${input} min-h-14`} value={acceptance} onChange={(e) => setAcceptance(e.target.value)} name="acceptance" />
        </Field>
        <Field label="제약">
          <textarea className={`${input} min-h-14`} value={constraints} onChange={(e) => setConstraints(e.target.value)} name="constraints" />
        </Field>
      </div>
      <div className="grid grid-cols-1 gap-2 md:grid-cols-2">
        <Field label="담당 작업자" hint={workers.length === 0 ? "배치된 작업자가 없습니다 — '배치' 탭에서 보관함 정의를 배치하세요." : "배치만으로는 실행되지 않습니다. 작업을 만들면 대기열에 들어가 한도 안에서 실행됩니다."}>
          <select className={input} value={assignee} onChange={(e) => setAssignee(e.target.value)} name="assignee">
            <option value="">(미지정 — 나중에 지정)</option>
            {workers.map((w) => (
              <option key={w.id} value={w.id}>
                {w.name} · {w.runtime}
              </option>
            ))}
          </select>
        </Field>
        <Field label="격리">
          <select className={input} value={isolation} onChange={(e) => setIsolation(e.target.value as "worktree" | "shared")} name="isolation">
            <option value="worktree">작업 전용 브랜치/worktree</option>
            <option value="shared">프로젝트 폴더 공유 (직렬 실행)</option>
          </select>
        </Field>
      </div>
      {board.tasks.length > 0 && (
        <Field label="선행 작업 (완료 후 시작)">
          <div className="flex max-h-24 flex-wrap gap-2 overflow-y-auto">
            {board.tasks.map((t) => (
              <label key={t.id} className="flex items-center gap-1 text-xs text-slate-300">
                <input type="checkbox" checked={deps.includes(t.id)} onChange={(e) => setDeps((d) => (e.target.checked ? [...d, t.id] : d.filter((x) => x !== t.id)))} />
                {t.title}
              </label>
            ))}
          </div>
        </Field>
      )}
      <Msg m={msg} />
      <div className="flex gap-2">
        <button type="submit" className={btnPrimary} disabled={busy || !title.trim() || !instructions.trim()}>
          작업 할당
        </button>
        {onCancel && (
          <button type="button" className={btn} onClick={onCancel}>
            취소
          </button>
        )}
      </div>
    </form>
  );
}
