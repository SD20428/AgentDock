import { useEffect, useMemo, useState } from "react";
import { api, errorText } from "../services/api";
import { PathPicker } from "./PathPicker";
import { useApp } from "../stores/AppStore";
import { CATEGORIES, CATEGORY_LABEL } from "../lib/sessionFilter";
import type { AdapterId, ProjectInfo, SessionCategory, ShellKind, ShellOption, WorktreeView } from "../types";

const key = (s: ShellKind) => (s.type === "wsl" ? `wsl:${s.distro ?? ""}` : s.type);

interface Props {
  projects?: ProjectInfo[];
  defaultProjectId?: string | null;
  onCreated?: (id: string) => void;
  compact?: boolean;
}

export function NewSessionForm({ projects = [], defaultProjectId = null, onCreated, compact }: Props) {
  const { upsertSession } = useApp();
  const [shells, setShells] = useState<ShellOption[]>([]);
  const [shellKey, setShellKey] = useState("powershell");
  const [name, setName] = useState("");
  const [command, setCommand] = useState("");
  const [cwd, setCwd] = useState("");
  const [projectId, setProjectId] = useState<string>(defaultProjectId ?? "");
  const [mode, setMode] = useState<"" | AdapterId>("");
  const [category, setCategory] = useState<"" | SessionCategory>("");
  const [logFile, setLogFile] = useState("");
  const [worktrees, setWorktrees] = useState<WorktreeView[]>([]);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    api.listShells().then(setShells).catch((e) => setError(errorText(e)));
  }, []);

  const project = useMemo(() => projects.find((p) => p.id === projectId) ?? null, [projects, projectId]);

  // Worktrees of a Git project can be chosen as the working folder (one session per worktree).
  useEffect(() => {
    setWorktrees([]);
    if (!project?.git) return;
    api.projectWorktrees(project.id).then(setWorktrees).catch(() => {});
  }, [project]);

  // Selecting a project pre-fills its environment and folder.
  useEffect(() => {
    if (!project) return;
    setCwd(project.path);
    if (project.environment === "wsl") {
      const distro = project.wsl_distro ?? shells.find((s) => s.shell.type === "wsl")?.shell;
      if (distro) setShellKey(typeof distro === "string" ? `wsl:${distro}` : key(distro));
    }
  }, [project, shells]);

  const submit = async (e: React.FormEvent) => {
    e.preventDefault();
    const opt = shells.find((s) => key(s.shell) === shellKey);
    if (!opt) return;
    setBusy(true);
    setError(null);
    try {
      const s = await api.createSession({
        name: name || null,
        shell: opt.shell,
        command: command || null,
        cwd: cwd || null,
        project_id: projectId || null,
        adapter: mode || null,
        log_file: isTraining && logFile ? logFile : null,
        category: category || null,
      });
      upsertSession(s);
      setCommand("");
      setName("");
      onCreated?.(s.id);
    } catch (err) {
      setError(errorText(err));
    } finally {
      setBusy(false);
    }
  };

  const isTraining = mode === "training_jsonl" || mode === "training_csv" || mode === "training_tensorboard";
  const logPlaceholder =
    mode === "training_csv"
      ? "추적할 CSV 로그 파일 (필수) — 첫 줄은 헤더, 예: runs\\train.csv"
      : mode === "training_tensorboard"
        ? "TensorBoard 로그 폴더 또는 events.out.tfevents 파일 (필수) — 예: runs"
        : "(선택) 추적할 JSONL 로그 파일 — 비우면 stdout의 JSON 줄을 해석";
  const input = "rounded-md border border-slate-700 bg-slate-950 px-2.5 py-1.5 text-sm text-slate-100 placeholder:text-slate-500 focus:border-sky-500 focus:outline-none";
  return (
    <form onSubmit={submit} className="flex flex-col gap-2" data-testid="new-session-form">
      <div className={`grid gap-2 ${compact ? "grid-cols-1 md:grid-cols-[150px_1fr_auto]" : "grid-cols-1 md:grid-cols-[170px_1fr]"}`}>
        <select className={input} value={shellKey} onChange={(e) => setShellKey(e.target.value)} name="shell">
          {shells.map((s) => (
            <option key={key(s.shell)} value={key(s.shell)} disabled={!s.available}>
              {s.label}
              {!s.available ? " (설치 안 됨)" : ""}
            </option>
          ))}
        </select>
        <input
          className={`${input} font-mono`}
          name="command"
          value={command}
          onChange={(e) => setCommand(e.target.value)}
          placeholder="실행할 명령 (비우면 대화형 셸) — 예: npm test"
        />
        {compact && (
          <button type="submit" disabled={busy || shells.length === 0} className="rounded-md bg-sky-600 px-4 py-1.5 text-sm font-medium text-white hover:bg-sky-500 disabled:opacity-50">
            {busy ? "시작 중…" : "세션 시작"}
          </button>
        )}
      </div>
      {!compact && (
        <div className="grid grid-cols-1 gap-2 md:grid-cols-3">
          <input className={input} name="name" value={name} onChange={(e) => setName(e.target.value)} placeholder="세션 이름 (선택)" />
          {worktrees.length > 1 ? (
            <select className={`${input} font-mono`} name="worktree" value={cwd} onChange={(e) => setCwd(e.target.value)} title="작업 위치 (Git Worktree)">
              {!worktrees.some((w) => w.path.replace(/\\/g, "/") === cwd.replace(/\\/g, "/")) && <option value={cwd}>{cwd || "작업 폴더"}</option>}
              {worktrees.map((w) => (
                <option key={w.path} value={w.path}>
                  {w.is_main ? "원본" : "worktree"} · ⎇ {w.branch ?? "detached"}
                  {w.sessions.length > 0 ? ` · 실행 중 ${w.sessions.length}` : ""} — {w.path}
                </option>
              ))}
            </select>
          ) : (
            <span className="flex gap-1">
              <input className={`${input} font-mono`} name="cwd" value={cwd} onChange={(e) => setCwd(e.target.value)} placeholder="작업 폴더 (선택)" />
              <PathPicker mode="dir" value={cwd} projects={projects} onPick={(x) => setCwd(x.path)} />
            </span>
          )}
          <select className={input} value={projectId} onChange={(e) => setProjectId(e.target.value)} name="project">
            <option value="">프로젝트 없음</option>
            {projects.map((p) => (
              <option key={p.id} value={p.id}>
                {p.name}
              </option>
            ))}
          </select>
        </div>
      )}
      {!compact && (
        <div className="grid grid-cols-1 gap-2 md:grid-cols-[260px_1fr]">
          <select className={input} value={mode} onChange={(e) => setMode(e.target.value as typeof mode)} name="mode" title="출력 해석 방식">
            <option value="">일반 터미널 (PTY)</option>
            <option value="codex_jsonl">Codex — codex exec --json (파이프)</option>
            <option value="training_jsonl">학습 — Training JSONL (파이프)</option>
            <option value="training_csv">학습 — CSV 로그 파일 추적</option>
            <option value="training_tensorboard">학습 — TensorBoard 로그 추적</option>
            <option value="agentdock_jsonl">AgentDock Event JSONL (파이프)</option>
          </select>
          {isTraining ? (
            <span className="flex gap-1">
              <input
                className={`${input} font-mono`}
                name="log_file"
                value={logFile}
                onChange={(e) => setLogFile(e.target.value)}
                placeholder={logPlaceholder}
                required={mode !== "training_jsonl"}
              />
              <PathPicker
                mode={mode === "training_tensorboard" ? "dir" : "file"}
                value={logFile}
                exts={mode === "training_csv" ? ["csv"] : mode === "training_jsonl" ? ["jsonl", "json", "log"] : []}
                onPick={(x) => setLogFile(x.path)}
                label={mode === "training_tensorboard" ? "로그 폴더 찾기" : "로그 파일 찾기"}
              />
            </span>
          ) : (
            <span className="self-center text-xs text-slate-500">
              {mode === "codex_jsonl"
                ? "예: codex exec --json \"테스트 수정\" — 이벤트로 도구 실행·파일 변경·턴 종료를 표시합니다."
                : mode === "agentdock_jsonl"
                  ? "stdout의 AgentDock Event v1 JSON 줄을 그대로 수집합니다."
                  : "구조화된 이벤트가 없으면 진행률(%)은 표시하지 않습니다."}
            </span>
          )}
        </div>
      )}
      {!compact && (
        <div className="flex flex-wrap items-center gap-3">
          <select className={input} value={category} onChange={(e) => setCategory(e.target.value as typeof category)} name="category" title="세션 범주 (표시·관리용)">
            <option value="">범주: 자동 (모드·어댑터 기준)</option>
            {CATEGORIES.map((c) => (
              <option key={c} value={c}>
                범주: {CATEGORY_LABEL[c]}
              </option>
            ))}
          </select>
          <button type="submit" disabled={busy || shells.length === 0} className="rounded-md bg-sky-600 px-4 py-1.5 text-sm font-medium text-white hover:bg-sky-500 disabled:opacity-50">
            {busy ? "시작 중…" : "세션 시작"}
          </button>
          <span className="text-xs text-slate-500">명령은 Rust Core에서 검증 후 선택한 셸에서만 실행됩니다.</span>
        </div>
      )}
      {error && <div className="rounded bg-rose-950/60 px-2 py-1 text-xs text-rose-300">{error}</div>}
    </form>
  );
}
