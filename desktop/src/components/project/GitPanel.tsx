import { useCallback, useEffect, useState } from "react";
import { api, errorText } from "../../services/api";
import type { Project, RepoOverview, WorktreeView } from "../../types";
import { btn, btnPrimary, btnSm, Field, input, Msg, Pre, Section } from "./ui";

/** Staged = index column (X) set; unstaged = work-tree column (Y) set or untracked. */
const staged = (st: string) => st[0] !== " " && st[0] !== "?";
const unstagedPart = (st: string) => st[1] !== " " || st === "??";

export function GitPanel({ project, onChanged }: { project: Project; onChanged?: () => void }) {
  const [worktrees, setWorktrees] = useState<WorktreeView[]>([]);
  const [target, setTarget] = useState<string>("");
  const [ov, setOv] = useState<RepoOverview | null>(null);
  const [sel, setSel] = useState<Set<string>>(new Set());
  const [diff, setDiff] = useState<{ title: string; text: string } | null>(null);
  const [message, setMessage] = useState("");
  const [remote, setRemote] = useState("origin");
  const [branch, setBranch] = useState("");
  const [pullMode, setPullMode] = useState<"ff-only" | "merge" | "rebase">("ff-only");
  const [upstream, setUpstream] = useState(false);
  const [confirmPush, setConfirmPush] = useState(false);
  const [newBranch, setNewBranch] = useState("");
  const [remoteName, setRemoteName] = useState("origin");
  const [remoteUrl, setRemoteUrl] = useState("");
  const [initBranch, setInitBranch] = useState("main");
  const [busy, setBusy] = useState(false);
  const [msg, setMsg] = useState<{ ok: boolean; text: string } | null>(null);
  const path = target || null;

  const reload = useCallback(() => {
    api
      .repoOverview(project.id, path)
      .then((o) => {
        setOv(o);
        setBranch((b) => b || o.branch || "");
        if (o.remotes.length > 0) setRemote((r) => (o.remotes.some((x) => x.name === r) ? r : o.remotes[0].name));
      })
      .catch((e) => setMsg({ ok: false, text: errorText(e) }));
    api.projectWorktrees(project.id).then(setWorktrees).catch(() => setWorktrees([]));
  }, [project.id, path]);
  useEffect(() => {
    setSel(new Set());
    setDiff(null);
    setBranch("");
    reload();
  }, [reload]);

  const act = async (label: string, f: () => Promise<unknown>, after?: () => void) => {
    setBusy(true);
    setMsg(null);
    try {
      const r = await f();
      setMsg({ ok: true, text: `${label}: ${typeof r === "string" && r.trim() ? r.trim() : "완료"}` });
      after?.();
      reload();
      onChanged?.();
    } catch (e) {
      setMsg({ ok: false, text: `${label} 실패\n${errorText(e)}` });
      reload();
    } finally {
      setBusy(false);
    }
  };

  if (ov && !ov.is_repo) {
    return (
      <Section title="Git 연결">
        <p className="mb-2 text-sm text-slate-400">{ov.error ?? "Git 저장소가 아닙니다."}</p>
        <div className="grid grid-cols-1 gap-2 md:grid-cols-[auto_1fr_auto]">
          <Field label="초기 브랜치">
            <input className={`${input} font-mono`} value={initBranch} onChange={(e) => setInitBranch(e.target.value)} />
          </Field>
          <Field label="원격 URL (선택)" hint="연결만 등록합니다. 원격 저장소 생성은 지원하지 않습니다.">
            <input className={`${input} font-mono`} value={remoteUrl} onChange={(e) => setRemoteUrl(e.target.value)} placeholder="git@github.com:me/app.git" />
          </Field>
          <div className="self-end">
            <button type="button" className={btnPrimary} disabled={busy} onClick={() => act("git init", () => api.connectGit(project.id, initBranch, remoteUrl || null))}>
              이 폴더에 git init
            </button>
          </div>
        </div>
        <Msg m={msg} />
      </Section>
    );
  }
  const ch = ov?.changes;
  const files = ch?.files ?? [];
  const selected = [...sel];
  const stagedFiles = files.filter((f) => staged(f.status));
  const showDiff = async (p: string, cached: boolean) => {
    try {
      const d = await api.gitDiff(project.id, cached, p, path);
      setDiff({ title: `${cached ? "staged" : "작업 트리"} · ${p}`, text: d.text || "(차이 없음 — 새 파일이면 stage 후 staged diff를 확인하세요)" });
    } catch (e) {
      setDiff({ title: p, text: errorText(e) });
    }
  };

  return (
    <div className="flex flex-col gap-3" data-testid="git-panel">
      <div className="flex flex-wrap items-end gap-2">
        <Field label="대상 작업 트리">
          <select className={input} value={target} onChange={(e) => setTarget(e.target.value)} data-testid="git-target">
            <option value="">프로젝트 폴더 ({project.path})</option>
            {worktrees
              .filter((w) => !w.is_main)
              .map((w) => (
                <option key={w.path} value={w.path}>
                  worktree · {w.branch ?? "detached"} · {w.path}
                </option>
              ))}
          </select>
        </Field>
        <button type="button" className={btn} onClick={reload} disabled={busy}>
          새로고침
        </button>
      </div>
      {ov && (
        <div className="flex flex-wrap gap-x-4 gap-y-1 text-xs text-slate-400">
          <span>
            저장소 <code className="text-slate-300">{ov.toplevel}</code>
          </span>
          <span>
            브랜치 <b className="text-slate-200">{ov.branch ?? "detached"}</b> @ {ov.head ?? "(커밋 없음)"}
          </span>
          {ch?.upstream && (
            <span>
              upstream {ch.upstream} · ↑{ch.ahead} ↓{ch.behind}
            </span>
          )}
        </div>
      )}
      {ov?.operation && (
        <div className="rounded border border-amber-700 bg-amber-950/40 p-2 text-sm text-amber-200" role="alert">
          {ov.operation} 진행 중 (중단 상태){ov.conflicted.length > 0 && <> — 충돌 파일: {ov.conflicted.join(", ")}</>}. 충돌을 해결한 뒤 stage·commit 하거나
          <button type="button" className={`${btnSm} ml-2`} disabled={busy} onClick={() => act(`${ov.operation} 중단`, () => api.gitAbort(project.id, path))}>
            진행 중 작업 중단 (--abort)
          </button>
        </div>
      )}
      <Msg m={msg} />
      <Section
        title={`변경 파일 ${ch?.total ?? 0}${ch?.truncated ? "+" : ""}`}
        actions={
          <>
            <button type="button" className={btnSm} disabled={busy || selected.length === 0} onClick={() => act("stage", () => api.gitStage(project.id, selected, path), () => setSel(new Set()))}>
              선택 stage
            </button>
            <button type="button" className={btnSm} disabled={busy || selected.length === 0} onClick={() => act("unstage", () => api.gitUnstage(project.id, selected, path), () => setSel(new Set()))}>
              선택 unstage
            </button>
          </>
        }
      >
        <ul className="max-h-56 overflow-y-auto font-mono text-xs" data-testid="git-files">
          {files.length === 0 && <li className="text-slate-600">변경 없음</li>}
          {files.map((f) => (
            <li key={f.path} className="flex items-center gap-2 py-0.5">
              <input type="checkbox" checked={sel.has(f.path)} onChange={(e) => setSel((s) => { const n = new Set(s); if (e.target.checked) n.add(f.path); else n.delete(f.path); return n; })} />
              <span className={`w-6 shrink-0 ${staged(f.status) ? "text-emerald-300" : "text-amber-300"}`} title="porcelain XY (X=staged, Y=작업 트리)">
                {f.status}
              </span>
              <span className="min-w-0 flex-1 truncate text-slate-300">{f.path}</span>
              {staged(f.status) && (
                <button type="button" className={btnSm} onClick={() => showDiff(f.path, true)}>
                  staged diff
                </button>
              )}
              {unstagedPart(f.status) && (
                <button type="button" className={btnSm} onClick={() => showDiff(f.path, false)}>
                  diff
                </button>
              )}
            </li>
          ))}
        </ul>
        {diff && (
          <div className="mt-2">
            <div className="mb-1 flex items-center text-xs text-slate-400">
              {diff.title}
              <button type="button" className={`${btnSm} ml-auto`} onClick={() => setDiff(null)}>
                닫기
              </button>
            </div>
            <Pre text={diff.text} max="max-h-80" />
          </div>
        )}
      </Section>
      <Section title="커밋">
        <div className="mb-1 text-xs text-slate-400">
          커밋 대상 (staged {stagedFiles.length}): {stagedFiles.map((f) => f.path).join(", ") || "없음"}
          {stagedFiles.length > 0 && (
            <button
              type="button"
              className={`${btnSm} ml-2`}
              onClick={async () => {
                const d = await api.gitDiff(project.id, true, null, path).catch((e) => ({ text: errorText(e), truncated: false }));
                setDiff({ title: "커밋될 전체 diff (staged)", text: d.text || "(없음)" });
              }}
            >
              전체 staged diff 보기
            </button>
          )}
        </div>
        <div className="flex gap-2">
          <input className={input} value={message} onChange={(e) => setMessage(e.target.value)} placeholder="커밋 메시지" name="commit_message" />
          <button type="button" className={btnPrimary} disabled={busy || !message.trim() || stagedFiles.length === 0} onClick={() => act("commit", () => api.gitCommit(project.id, message, path), () => setMessage(""))}>
            커밋
          </button>
        </div>
      </Section>
      <Section title="브랜치">
        <div className="flex flex-wrap items-center gap-2 text-xs">
          {(ov?.branches ?? []).map((b) => (
            <button key={b.name} type="button" className={`${btnSm} ${b.current ? "border-sky-600 text-sky-200" : ""}`} disabled={busy || b.current} title={b.upstream ? `upstream ${b.upstream}` : "upstream 없음"} onClick={() => act(`switch ${b.name}`, () => api.gitSwitchBranch(project.id, b.name, path), () => setBranch(b.name))}>
              {b.current ? "● " : ""}
              {b.name}
            </button>
          ))}
        </div>
        <div className="mt-2 flex gap-2">
          <input className={`${input} font-mono`} value={newBranch} onChange={(e) => setNewBranch(e.target.value)} placeholder="새 브랜치 이름" />
          <button type="button" className={btn} disabled={busy || !newBranch.trim()} onClick={() => act(`branch ${newBranch}`, () => api.gitCreateBranch(project.id, newBranch.trim(), null, true, path), () => (setBranch(newBranch.trim()), setNewBranch("")))}>
            만들고 전환
          </button>
        </div>
        <p className="mt-1 text-[11px] text-slate-500">전환 시 커밋되지 않은 변경은 Git이 허용하는 경우에만 함께 이동합니다 (덮어쓰게 되면 Git이 거부합니다).</p>
      </Section>
      <Section title="원격 (remote)">
        <ul className="mb-2 space-y-1 text-xs">
          {(ov?.remotes ?? []).length === 0 && <li className="text-slate-600">등록된 remote 없음</li>}
          {(ov?.remotes ?? []).map((r) => (
            <li key={r.name} className="flex items-center gap-2">
              <b className="text-slate-200">{r.name}</b>
              <code className="min-w-0 flex-1 truncate text-slate-400">{r.fetch_url}</code>
              <button type="button" className={btnSm} disabled={busy} onClick={() => act(`접근 확인 ${r.name}`, async () => `원격 접근 가능 (브랜치 ${(await api.gitCheckRemote(project.id, r.name)).heads}개)`)}>
                접근 확인
              </button>
              <button type="button" className={btnSm} disabled={busy} onClick={() => act(`fetch ${r.name}`, () => api.gitFetch(project.id, r.name, path))}>
                fetch
              </button>
            </li>
          ))}
        </ul>
        <div className="grid grid-cols-1 gap-2 md:grid-cols-[8rem_1fr_auto_auto]">
          <input className={`${input} font-mono`} value={remoteName} onChange={(e) => setRemoteName(e.target.value)} placeholder="이름" />
          <input className={`${input} font-mono`} value={remoteUrl} onChange={(e) => setRemoteUrl(e.target.value)} placeholder="URL (토큰 넣지 말 것)" />
          <button type="button" className={btn} disabled={busy || !remoteUrl.trim()} onClick={() => act(`remote add ${remoteName}`, () => api.gitAddRemote(project.id, remoteName, remoteUrl), () => setRemoteUrl(""))}>
            추가
          </button>
          <button type="button" className={btn} disabled={busy || !remoteUrl.trim()} onClick={() => act(`remote set-url ${remoteName}`, () => api.gitSetRemoteUrl(project.id, remoteName, remoteUrl), () => setRemoteUrl(""))}>
            URL 수정
          </button>
        </div>
        <p className="mt-1 text-[11px] text-slate-500">로컬 등록과 원격 접근 가능 여부는 별개입니다 — "접근 확인"으로 실제 접근을 확인하세요. 인증은 Git credential helper / SSH 키를 사용하며 AgentDock은 토큰을 저장하지 않습니다.</p>
      </Section>
      <Section title="pull / push">
        <div className="grid grid-cols-1 gap-2 md:grid-cols-4">
          <Field label="remote">
            <select className={input} value={remote} onChange={(e) => setRemote(e.target.value)}>
              {(ov?.remotes ?? []).map((r) => (
                <option key={r.name}>{r.name}</option>
              ))}
            </select>
          </Field>
          <Field label="브랜치">
            <input className={`${input} font-mono`} value={branch} onChange={(e) => setBranch(e.target.value)} />
          </Field>
          <Field label="pull 방식">
            <select className={input} value={pullMode} onChange={(e) => setPullMode(e.target.value as typeof pullMode)}>
              <option value="ff-only">fast-forward만 (--ff-only)</option>
              <option value="merge">merge (--no-rebase)</option>
              <option value="rebase">rebase (--rebase, 깨끗한 작업 트리만)</option>
            </select>
          </Field>
          <div className="flex items-end gap-2">
            <button type="button" className={btn} disabled={busy || !remote || !branch} onClick={() => act(`pull ${remote} ${branch} (${pullMode})`, () => api.gitPull(project.id, remote, branch, pullMode, path))}>
              pull
            </button>
            <button type="button" className={btn} disabled={busy || !remote || !branch} onClick={() => setConfirmPush(true)}>
              push…
            </button>
          </div>
        </div>
        {confirmPush && (
          <div className="mt-2 rounded border border-sky-800 bg-sky-950/30 p-2 text-sm text-slate-200" data-testid="push-confirm">
            <b>{branch}</b> → <b>{remote}</b> ({ov?.remotes.find((r) => r.name === remote)?.push_url}) 로 push합니다. force push는 하지 않습니다.
            <label className="ml-3 text-xs">
              <input type="checkbox" checked={upstream} onChange={(e) => setUpstream(e.target.checked)} /> upstream 설정 (-u)
            </label>
            <div className="mt-2 flex gap-2">
              <button type="button" className={btnPrimary} disabled={busy} onClick={() => act(`push ${remote} ${branch}`, () => api.gitPush(project.id, remote, branch, upstream, path), () => setConfirmPush(false))}>
                push 실행
              </button>
              <button type="button" className={btn} onClick={() => setConfirmPush(false)}>
                취소
              </button>
            </div>
          </div>
        )}
      </Section>
    </div>
  );
}
