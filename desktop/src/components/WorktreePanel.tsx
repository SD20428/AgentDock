import { useCallback, useEffect, useState } from "react";
import { api, errorText } from "../services/api";
import { useApp } from "../stores/AppStore";
import type { GitChanges, ProjectInfo, WorktreeView } from "../types";
import { StateBadge } from "./StateBadge";

const input =
  "rounded-md border border-slate-700 bg-slate-950 px-2.5 py-1.5 text-sm text-slate-100 placeholder:text-slate-500 focus:border-sky-500 focus:outline-none";

/** Git worktrees of a project: per-worktree sessions, changes and conflict risk (PRD FR-09). */
export function WorktreePanel({ p }: { p: ProjectInfo }) {
  const { sessions, navigate } = useApp();
  const [list, setList] = useState<WorktreeView[]>([]);
  const [error, setError] = useState<string | null>(null);
  const [open, setOpen] = useState<string | null>(null);
  const [changes, setChanges] = useState<GitChanges | null>(null);
  const [confirmRemove, setConfirmRemove] = useState<string | null>(null);
  const liveKey = sessions
    .filter((s) => s.live)
    .map((s) => `${s.id}:${s.cwd}`)
    .join("|");

  const reload = useCallback(() => {
    api
      .projectWorktrees(p.id)
      .then((l) => {
        setList(l);
        setError(null);
      })
      .catch((e) => setError(errorText(e)));
  }, [p.id]);
  useEffect(reload, [reload, liveKey]);

  useEffect(() => {
    setChanges(null);
    if (open) api.gitChanges(open).then(setChanges).catch((e) => setError(errorText(e)));
  }, [open, liveKey]);

  const remove = async (path: string) => {
    setConfirmRemove(null);
    try {
      await api.removeWorktree(p.id, path);
      reload();
    } catch (e) {
      setError(errorText(e));
    }
  };

  if (!p.git) {
    return <div className="text-xs text-slate-500">Git 저장소가 아니거나 WSL 내부 경로라서 Worktree 기능을 사용할 수 없습니다.</div>;
  }
  const conflicts = list.filter((w) => w.conflict);
  return (
    <div className="flex flex-col gap-3" data-worktree-panel={p.id}>
      <div className="flex items-center justify-between">
        <h3 className="text-sm font-semibold text-slate-300">작업 공간 (Git Worktree)</h3>
        <button type="button" onClick={reload} className="rounded-md border border-slate-700 px-2 py-0.5 text-xs text-slate-400 hover:bg-slate-800">
          새로고침
        </button>
      </div>
      {conflicts.length > 0 && (
        <div className="rounded bg-amber-950/60 px-3 py-2 text-sm text-amber-200" data-conflict>
          ⚠ 충돌 위험: {conflicts.map((w) => w.branch ?? w.path).join(", ")} 작업 공간에서 AI 세션을 포함한 여러 세션이 동시에 실행 중입니다. 세션마다 별도 Worktree를 사용하세요.
        </div>
      )}
      {error && <div className="rounded bg-rose-950/60 px-2 py-1 text-xs text-rose-300">{error}</div>}
      <table className="w-full text-sm" data-table="worktrees">
        <thead className="text-left text-xs text-slate-500">
          <tr>
            <th className="py-1">브랜치</th>
            <th>경로</th>
            <th>변경</th>
            <th>세션</th>
            <th />
          </tr>
        </thead>
        <tbody className="text-slate-300">
          {list.map((w) => (
            <tr key={w.path} className={`border-t border-slate-800 align-top ${w.conflict ? "bg-amber-950/20" : ""}`} data-worktree={w.branch ?? w.path}>
              <td className="py-1.5 pr-2">
                <span className="font-mono text-xs">⎇ {w.branch ?? (w.detached ? "detached" : "?")}</span>
                <div className="mt-0.5 flex gap-1">
                  {w.is_main && <span className="rounded bg-slate-700 px-1 text-[10px] text-slate-200">원본</span>}
                  {w.locked && <span className="rounded bg-slate-700 px-1 text-[10px] text-slate-200">잠김</span>}
                  {(w.prunable || !w.exists) && <span className="rounded bg-rose-900 px-1 text-[10px] text-rose-200">폴더 없음</span>}
                </div>
              </td>
              <td className="max-w-72 truncate pr-2 font-mono text-[11px] text-slate-400" title={w.path}>
                {w.path}
              </td>
              <td className="pr-2">
                {w.changed_files === null ? (
                  <span className="text-xs text-slate-600">—</span>
                ) : (
                  <button
                    type="button"
                    onClick={() => setOpen(open === w.path ? null : w.path)}
                    className={`text-xs underline-offset-2 hover:underline ${w.changed_files > 0 ? "text-amber-300" : "text-slate-400"}`}
                  >
                    {w.changed_files}개
                  </button>
                )}
              </td>
              <td className="pr-2">
                <div className="flex flex-col gap-0.5">
                  {w.sessions.length === 0 && <span className="text-xs text-slate-600">없음</span>}
                  {w.sessions.map((s) => (
                    <button key={s.id} type="button" onClick={() => navigate("sessions", s.id)} className="flex items-center gap-1 text-left text-xs hover:text-sky-300">
                      <StateBadge state={s.state} />
                      <span className="truncate">{s.name}</span>
                    </button>
                  ))}
                  {w.conflict && <span className="text-[11px] text-amber-300">⚠ 같은 작업 공간</span>}
                </div>
              </td>
              <td className="text-right">
                {!w.is_main &&
                  (confirmRemove === w.path ? (
                    <span className="flex justify-end gap-1">
                      <button type="button" onClick={() => remove(w.path)} className="rounded bg-rose-700 px-2 py-0.5 text-xs text-white hover:bg-rose-600">
                        제거
                      </button>
                      <button type="button" onClick={() => setConfirmRemove(null)} className="rounded border border-slate-700 px-2 py-0.5 text-xs text-slate-400">
                        취소
                      </button>
                    </span>
                  ) : (
                    <button
                      type="button"
                      disabled={w.sessions.length > 0 || (w.changed_files ?? 0) > 0 || w.locked}
                      title={w.sessions.length > 0 ? "실행 중인 세션이 있습니다" : (w.changed_files ?? 0) > 0 ? "커밋되지 않은 변경이 있어 제거할 수 없습니다" : "폴더를 제거합니다 (브랜치는 유지)"}
                      onClick={() => setConfirmRemove(w.path)}
                      className="rounded border border-slate-700 px-2 py-0.5 text-xs text-slate-400 hover:bg-slate-800 disabled:opacity-40"
                    >
                      제거…
                    </button>
                  ))}
              </td>
            </tr>
          ))}
        </tbody>
      </table>
      {open && changes && (
        <div className="rounded-lg border border-slate-800 bg-slate-950 p-2" data-changes>
          <div className="mb-1 text-xs text-slate-400">
            {changes.branch ?? "detached"}
            {changes.upstream ? ` → ${changes.upstream}` : ""}
            {changes.ahead || changes.behind ? ` (ahead ${changes.ahead}, behind ${changes.behind})` : ""} · 변경 {changes.total}개
          </div>
          <ul className="max-h-48 overflow-y-auto font-mono text-[11px] text-slate-300">
            {changes.files.length === 0 && <li className="text-slate-600">변경 사항 없음</li>}
            {changes.files.map((f) => (
              <li key={f.path}>
                <span className="inline-block w-6 text-amber-300">{f.status}</span>
                {f.path}
              </li>
            ))}
            {changes.truncated && <li className="text-slate-500">… 일부만 표시</li>}
          </ul>
        </div>
      )}
      <CreateWorktreeForm p={p} onCreated={reload} />
    </div>
  );
}

function CreateWorktreeForm({ p, onCreated }: { p: ProjectInfo; onCreated: () => void }) {
  const [branch, setBranch] = useState("");
  const [path, setPath] = useState("");
  const [suggested, setSuggested] = useState("");
  const [base, setBase] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [created, setCreated] = useState<string | null>(null);

  useEffect(() => {
    setSuggested("");
    if (!branch.trim()) return;
    const t = setTimeout(() => api.suggestWorktreePath(p.id, branch.trim()).then(setSuggested).catch(() => {}), 250);
    return () => clearTimeout(t);
  }, [branch, p.id]);

  const submit = async (e: React.FormEvent) => {
    e.preventDefault();
    setBusy(true);
    setError(null);
    setCreated(null);
    try {
      const w = await api.createWorktree(p.id, branch.trim(), path.trim() || null, base.trim() || null);
      setCreated(w.path);
      setBranch("");
      setPath("");
      onCreated();
    } catch (err) {
      setError(errorText(err));
    } finally {
      setBusy(false);
    }
  };
  return (
    <form onSubmit={submit} className="flex flex-col gap-2 rounded-lg border border-slate-800 p-3" data-testid="worktree-form">
      <div className="grid grid-cols-1 gap-2 md:grid-cols-[1fr_2fr_140px_auto]">
        <input className={`${input} font-mono`} value={branch} onChange={(e) => setBranch(e.target.value)} placeholder="새 브랜치 이름 (예: agent/claude-1)" name="branch" required />
        <input className={`${input} font-mono`} value={path} onChange={(e) => setPath(e.target.value)} placeholder={suggested || "Worktree 폴더 (비우면 기본 위치)"} name="path" />
        <input className={`${input} font-mono`} value={base} onChange={(e) => setBase(e.target.value)} placeholder="기준 (기본 HEAD)" name="base" />
        <button type="submit" disabled={busy || !branch.trim()} className="rounded-md bg-sky-600 px-4 py-1.5 text-sm font-medium text-white hover:bg-sky-500 disabled:opacity-50">
          {busy ? "생성 중…" : "Worktree 생성"}
        </button>
      </div>
      {created && <div className="text-xs text-emerald-300">생성됨: {created} — 새 세션의 작업 위치로 선택할 수 있습니다.</div>}
      {error && <div className="rounded bg-rose-950/60 px-2 py-1 text-xs text-rose-300">{error}</div>}
      <p className="text-[11px] text-slate-500">
        새 브랜치로만 생성합니다 (기존 브랜치·폴더는 사용하지 않음). 원본 작업 공간의 파일과 변경 사항은 건드리지 않으며, 병합·reset·강제 삭제는 수행하지 않습니다. 제거는 변경 사항이 없을 때만 가능하고 브랜치는 남습니다.
      </p>
    </form>
  );
}
