import { useCallback, useEffect, useState, type ReactNode } from "react";
import { CreateProjectForm } from "../components/project/CreateProjectForm";
import { ProjectWorkspace } from "../components/project/ProjectWorkspace";
import { btnPrimary } from "../components/project/ui";
import { api, errorText } from "../services/api";
import { useApp } from "../stores/AppStore";
import type { ProjectInfo, RuntimeSupport, WslStatus } from "../types";

export function Projects() {
  const [projects, setProjects] = useState<ProjectInfo[]>([]);
  const [wsl, setWsl] = useState<WslStatus | null>(null);
  const [runtimes, setRuntimes] = useState<RuntimeSupport[]>([]);
  const [selected, setSelected] = useState<string | null>(null);
  const [creating, setCreating] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const reload = useCallback(() => {
    api
      .listProjects()
      .then((p) => (setProjects(p), setError(null)))
      .catch((e) => setError(errorText(e)));
  }, []);
  useEffect(() => {
    reload();
    api.wslStatus().then(setWsl).catch(() => {});
    api.runtimes().then(setRuntimes).catch(() => {});
  }, [reload]);

  const current = projects.find((p) => p.id === selected) ?? null;
  if (current) {
    return <ProjectWorkspace key={current.id} info={current} projects={projects} onBack={() => (setSelected(null), reload())} onRemoved={() => (setSelected(null), reload())} />;
  }
  return (
    <div className="flex h-full flex-col gap-5 overflow-y-auto">
      {creating ? (
        <CreateProjectForm
          wsl={wsl}
          runtimes={runtimes}
          onCreated={(id) => {
            setCreating(false);
            api.listProjects().then((p) => (setProjects(p), setSelected(id)));
          }}
          onCancel={() => setCreating(false)}
        />
      ) : (
        <div className="flex items-center gap-3">
          <button type="button" className={btnPrimary} onClick={() => setCreating(true)} data-action="new-project">
            + 새 프로젝트
          </button>
          <span className="text-xs text-slate-500">프로젝트 생성 → Git 연결 → 메인 관리 AI 지정 → 목표 전달 → 작업 분해·위임 → 결과 검토 → Git 반영</span>
        </div>
      )}
      {error && <div className="text-sm text-rose-300">{error}</div>}
      <SetupGuide runtimes={runtimes} projects={projects} onNew={() => setCreating(true)} onOpen={setSelected} />
      <div className="grid grid-cols-1 gap-3 lg:grid-cols-2 2xl:grid-cols-3">
        {projects.length === 0 && <div className="text-sm text-slate-500">등록된 프로젝트가 없습니다.</div>}
        {projects.map((p) => (
          <ProjectCard key={p.id} p={p} onSelect={() => setSelected(p.id)} />
        ))}
      </div>
    </div>
  );
}

function ProjectCard({ p, onSelect }: { p: ProjectInfo; onSelect: () => void }) {
  const { sessions } = useApp();
  const mine = sessions.filter((s) => s.project_id === p.id);
  const running = mine.filter((s) => s.live);
  const failed = mine.filter((s) => s.state === "FAILED").length;
  const sameDirWarning = running.filter((s) => s.cwd && s.cwd === p.path).length > 1;
  return (
    <button type="button" onClick={onSelect} data-project-id={p.id} className="rounded-xl border border-slate-800 bg-slate-900 p-4 text-left transition hover:border-sky-600/60">
      <div className="flex items-center justify-between gap-2">
        <span className="truncate font-medium text-slate-100">{p.name}</span>
        <span className={`rounded px-1.5 text-[10px] font-semibold ${p.environment === "wsl" ? "bg-orange-700/70 text-orange-100" : "bg-blue-700/70 text-blue-100"}`}>
          {p.environment === "wsl" ? `WSL${p.wsl_distro ? ` · ${p.wsl_distro}` : ""}` : "Windows"}
        </span>
      </div>
      {p.config?.description && <div className="mt-1 line-clamp-2 text-xs text-slate-400">{p.config.description}</div>}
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
        <span>{p.config?.manager_placement_id ? "관리 AI 지정됨" : <span className="text-amber-300/80">관리 AI 없음</span>}</span>
        {p.config?.manager_hold && <span className="text-amber-300">⏸ 확인 필요</span>}
        {p.path_exists === false && <span className="text-rose-300">폴더 없음</span>}
        {failed > 0 && <span className="text-rose-300">실패 {failed}</span>}
        {sameDirWarning && <span className="text-amber-300">⚠ 동일 폴더에서 여러 세션 실행 중</span>}
      </div>
      {running[0] && <div className="mt-2 truncate text-xs text-slate-500">현재 작업: {running[0].name}</div>}
    </button>
  );
}

/** First-run steps: runtime → project → manager AI → first goal (hidden once done). */
function SetupGuide({ runtimes, projects, onNew, onOpen }: { runtimes: RuntimeSupport[]; projects: ProjectInfo[]; onNew: () => void; onOpen: (id: string) => void }) {
  const runtimeOk = runtimes.some((r) => r.available);
  const withManager = projects.find((p) => p.config?.manager_placement_id);
  const firstWithout = projects.find((p) => !p.config?.manager_placement_id);
  const goalSent = projects.some((p) => (p.config?.usage?.manager_runs ?? 0) > 0 || (p.config?.auto_turns ?? 0) > 0);
  const steps: Array<{ done: boolean; label: string; action?: ReactNode }> = [
    {
      done: runtimeOk,
      label: runtimeOk
        ? `AI 런타임 확인: ${runtimes.filter((r) => r.available).map((r) => r.label).join(", ")}`
        : "AI 런타임 설치·로그인 필요 (Claude Code 또는 Codex CLI를 설치한 뒤 앱을 다시 여세요)",
    },
    {
      done: projects.length > 0,
      label: "프로젝트 연결 (기존 저장소·clone·init·Git 없이)",
      action: projects.length === 0 ? (
        <button type="button" className="underline" onClick={onNew}>
          새 프로젝트
        </button>
      ) : undefined,
    },
    {
      done: !!withManager,
      label: "메인 관리 AI 지정 (프로젝트 → 관리 AI·배치 탭)",
      action: !withManager && firstWithout ? (
        <button type="button" className="underline" onClick={() => onOpen(firstWithout.id)}>
          {firstWithout.name} 열기
        </button>
      ) : undefined,
    },
    {
      done: goalSent,
      label: "첫 목표 전달 (작업 트리 탭 위쪽 입력란) — 작은 일은 '작업자에게 바로'",
      action: withManager && !goalSent ? (
        <button type="button" className="underline" onClick={() => onOpen(withManager.id)}>
          {withManager.name} 열기
        </button>
      ) : undefined,
    },
  ];
  if (steps.every((s) => s.done)) return null;
  return (
    <section className="rounded-lg border border-sky-900 bg-sky-950/20 p-3 text-sm" data-testid="setup-guide">
      <h3 className="mb-1 text-xs font-semibold text-sky-200">시작하기</h3>
      <ol className="flex flex-col gap-1 text-xs">
        {steps.map((s, i) => (
          <li key={i} className={s.done ? "text-slate-500 line-through" : "text-slate-200"}>
            {s.done ? "✓" : `${i + 1}.`} {s.label} {s.action}
          </li>
        ))}
      </ol>
    </section>
  );
}
