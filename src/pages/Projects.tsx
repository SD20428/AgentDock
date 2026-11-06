import { useCallback, useEffect, useState } from "react";
import { NewSessionForm } from "../components/NewSessionForm";
import { SessionCard } from "../components/SessionCard";
import { LogActions } from "../components/LogActions";
import { WorktreePanel } from "../components/WorktreePanel";
import { formatTime } from "../lib/status";
import { api, errorText } from "../services/api";
import { useApp } from "../stores/AppStore";
import type { AgentDockEvent, ProjectInfo, WslStatus } from "../types";

export function Projects() {
  const [projects, setProjects] = useState<ProjectInfo[]>([]);
  const [wsl, setWsl] = useState<WslStatus | null>(null);
  const [selected, setSelected] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);

  const reload = useCallback(() => {
    api.listProjects().then(setProjects).catch((e) => setError(errorText(e)));
  }, []);
  useEffect(() => {
    reload();
    api.wslStatus().then(setWsl).catch(() => {});
  }, [reload]);

  const current = projects.find((p) => p.id === selected) ?? null;

  return (
    <div className="flex flex-col gap-5">
      <RegisterForm wsl={wsl} onDone={reload} />
      {error && <div className="text-sm text-rose-300">{error}</div>}
      <div className="grid grid-cols-1 gap-3 lg:grid-cols-2 2xl:grid-cols-3">
        {projects.length === 0 && <div className="text-sm text-slate-500">등록된 프로젝트가 없습니다.</div>}
        {projects.map((p) => (
          <ProjectCard key={p.id} p={p} selected={p.id === selected} onSelect={() => setSelected(p.id === selected ? null : p.id)} />
        ))}
      </div>
      {current && <ProjectDetail p={current} projects={projects} onRemoved={() => { setSelected(null); reload(); }} />}
    </div>
  );
}

function RegisterForm({ wsl, onDone }: { wsl: WslStatus | null; onDone: () => void }) {
  const [name, setName] = useState("");
  const [path, setPath] = useState("");
  const [env, setEnv] = useState<"windows" | "wsl">("windows");
  const [distro, setDistro] = useState("");
  const [error, setError] = useState<string | null>(null);
  const input = "rounded-md border border-slate-700 bg-slate-950 px-2.5 py-1.5 text-sm text-slate-100 placeholder:text-slate-500 focus:border-sky-500 focus:outline-none";
  const submit = async (e: React.FormEvent) => {
    e.preventDefault();
    setError(null);
    try {
      await api.registerProject(name, path, env, env === "wsl" ? distro || wsl?.default_distro || null : null);
      setName("");
      setPath("");
      onDone();
    } catch (err) {
      setError(errorText(err));
    }
  };
  return (
    <form onSubmit={submit} className="rounded-xl border border-slate-800 bg-slate-900/60 p-4" data-testid="project-form">
      <h2 className="mb-3 text-sm font-semibold text-slate-300">프로젝트 등록</h2>
      <div className="grid grid-cols-1 gap-2 md:grid-cols-[1fr_2fr_auto_auto_auto]">
        <input className={input} value={name} onChange={(e) => setName(e.target.value)} placeholder="프로젝트 이름" name="name" />
        <input className={`${input} font-mono`} value={path} onChange={(e) => setPath(e.target.value)} placeholder="폴더 경로 (예: C:\\work\\app 또는 /home/me/app)" name="path" />
        <select className={input} value={env} onChange={(e) => setEnv(e.target.value as "windows" | "wsl")} name="environment">
          <option value="windows">Windows</option>
          <option value="wsl" disabled={!wsl?.installed || wsl.distros.length === 0}>
            WSL{wsl && (!wsl.installed || wsl.distros.length === 0) ? " (사용 불가)" : ""}
          </option>
        </select>
        {env === "wsl" ? (
          <select className={input} value={distro} onChange={(e) => setDistro(e.target.value)}>
            {wsl?.distros.map((d) => (
              <option key={d} value={d}>
                {d}
              </option>
            ))}
          </select>
        ) : (
          <span />
        )}
        <button type="submit" className="rounded-md bg-sky-600 px-4 py-1.5 text-sm font-medium text-white hover:bg-sky-500">
          등록
        </button>
      </div>
      {error && <div className="mt-2 text-xs text-rose-300">{error}</div>}
      <p className="mt-2 text-[11px] text-slate-500">등록 해제는 목록에서만 제거하며 실제 폴더는 삭제하지 않습니다. Git 정보는 읽기 전용으로 조회합니다.</p>
    </form>
  );
}

function ProjectCard({ p, selected, onSelect }: { p: ProjectInfo; selected: boolean; onSelect: () => void }) {
  const { sessions } = useApp();
  const mine = sessions.filter((s) => s.project_id === p.id);
  const running = mine.filter((s) => s.live);
  const failed = mine.filter((s) => s.state === "FAILED").length;
  const sameDirWarning = running.filter((s) => s.cwd && s.cwd === p.path).length > 1;
  return (
    <button
      type="button"
      onClick={onSelect}
      data-project-id={p.id}
      className={`rounded-xl border p-4 text-left transition hover:border-sky-600/60 ${selected ? "border-sky-500 bg-slate-800/70" : "border-slate-800 bg-slate-900"}`}
    >
      <div className="flex items-center justify-between gap-2">
        <span className="truncate font-medium text-slate-100">{p.name}</span>
        <span className={`rounded px-1.5 text-[10px] font-semibold ${p.environment === "wsl" ? "bg-orange-700/70 text-orange-100" : "bg-blue-700/70 text-blue-100"}`}>
          {p.environment === "wsl" ? `WSL${p.wsl_distro ? ` · ${p.wsl_distro}` : ""}` : "Windows"}
        </span>
      </div>
      <div className="mt-1 truncate font-mono text-xs text-slate-400" title={p.path}>
        {p.path}
      </div>
      {p.wsl_path && p.wsl_path !== p.path && <div className="truncate font-mono text-[11px] text-slate-500">WSL: {p.wsl_path}</div>}
      <div className="mt-3 flex flex-wrap gap-x-4 gap-y-1 text-xs text-slate-400">
        <span>
          실행 중 <b className="text-sky-300">{running.length}</b> / 세션 {mine.length}
        </span>
        {p.git ? (
          <span>
            ⎇ {p.git.branch ?? "?"} · 변경 {p.git.changed_files}
            {p.git.is_linked_worktree ? " · worktree" : ""}
          </span>
        ) : (
          <span className="text-slate-600">Git 정보 없음</span>
        )}
        {p.path_exists === false && <span className="text-rose-300">폴더 없음</span>}
        {failed > 0 && <span className="text-rose-300">실패 {failed}</span>}
        {sameDirWarning && <span className="text-amber-300">⚠ 동일 폴더에서 여러 세션 실행 중</span>}
      </div>
      {running[0] && <div className="mt-2 truncate text-xs text-slate-500">현재 작업: {running[0].name}</div>}
    </button>
  );
}

function ProjectDetail({ p, projects, onRemoved }: { p: ProjectInfo; projects: ProjectInfo[]; onRemoved: () => void }) {
  const { sessions, navigate } = useApp();
  const [events, setEvents] = useState<AgentDockEvent[]>([]);
  const mine = sessions.filter((s) => s.project_id === p.id);
  useEffect(() => {
    api.listEvents({ projectId: p.id, limit: 30 }).then(setEvents).catch(() => {});
  }, [p.id, mine.length]);
  const unregister = async () => {
    await api.unregisterProject(p.id);
    onRemoved();
  };
  return (
    <section className="flex flex-col gap-4 rounded-xl border border-slate-800 bg-slate-900/40 p-4" data-project-detail={p.id}>
      <div className="flex items-center justify-between">
        <h2 className="font-semibold text-slate-200">{p.name}</h2>
        <button type="button" onClick={unregister} className="rounded-md border border-slate-700 px-3 py-1 text-xs text-slate-400 hover:bg-slate-800">
          등록 해제 (폴더 유지)
        </button>
      </div>
      <WorktreePanel p={p} />
      <NewSessionForm projects={projects} defaultProjectId={p.id} />
      <div className="grid grid-cols-1 gap-3 lg:grid-cols-2">
        {mine.map((s) => (
          <SessionCard key={s.id} s={s} onOpen={() => navigate("sessions", s.id)} />
        ))}
      </div>
      <div>
        <div className="mb-1 flex items-center justify-between gap-2">
          <h3 className="text-sm font-semibold text-slate-300">최근 이벤트</h3>
          <LogActions projectId={p.id} label="프로젝트 로그" onDeleted={() => setEvents([])} />
        </div>
        <ol className="max-h-48 space-y-0.5 overflow-y-auto font-mono text-[11px] text-slate-400">
          {events.length === 0 && <li className="text-slate-600">이벤트 없음</li>}
          {events.map((e) => (
            <li key={e.event_id} className="truncate">
              {formatTime(e.timestamp)} {e.event_type} {JSON.stringify(e.payload)}
            </li>
          ))}
        </ol>
      </div>
    </section>
  );
}
