import { useCallback, useEffect, useState } from "react";
import { TrainingPanel } from "../components/AgentViews";
import { SessionCard } from "../components/SessionCard";
import { ConfidenceTag, StateBadge } from "../components/StateBadge";
import { TrainingLog } from "../components/TrainingLog";
import { formatDateTime } from "../lib/status";
import { isTrainingSession } from "../lib/sessionFilter";
import { api, errorText } from "../services/api";
import { useApp } from "../stores/AppStore";
import { PlacementForm } from "../components/project/PlacementForm";
import { PathPicker } from "../components/PathPicker";
import type { AgentAsset, AssetInput, AssetKind, AssetRuntime, ImportOutcome, Placement, ProjectInfo, RuntimeSupport, SourceCandidate } from "../types";

const KIND_LABEL: Record<AssetKind, string> = { agent: "에이전트·서브에이전트 정의", tool: "에이전트 도구" };
const RUNTIME_LABEL: Record<AssetRuntime, string> = { claude_code: "Claude Code", codex: "Codex", mcp: "MCP 클라이언트", generic: "범용" };
const STORAGE_LABEL: Record<AgentAsset["storage"], string> = {
  manual: "직접 작성",
  copy: "사본 보관 (가져온 시점의 마스킹된 사본)",
  reference: "원본 참조 (원본 파일이 정의, 마지막으로 읽은 내용 표시)",
};
const SOURCE_STATUS: Record<AgentAsset["source_status"], { label: string; tone: string }> = {
  manual: { label: "원본 없음 (직접 작성)", tone: "text-slate-400" },
  ok: { label: "원본과 일치", tone: "text-emerald-300" },
  changed: { label: "원본이 변경됨", tone: "text-amber-300" },
  missing: { label: "원본 파일 없음", tone: "text-rose-300" },
  unreadable: { label: "원본을 읽을 수 없음", tone: "text-rose-300" },
  entry_missing: { label: "원본에서 항목이 사라짐", tone: "text-rose-300" },
};
const input =
  "rounded-md border border-slate-700 bg-slate-950 px-2.5 py-1.5 text-sm text-slate-100 placeholder:text-slate-500 focus:border-sky-500 focus:outline-none";
const btn = "rounded-md border border-slate-700 px-3 py-1.5 text-sm text-slate-200 hover:bg-slate-800 disabled:opacity-50";

/**
 * Agents: library of reusable agent definitions and agent tools. Not runs —
 * running agents and their observed sub-agents live in Sessions.
 */
export function Agents() {
  const { navigate } = useApp();
  const [assets, setAssets] = useState<AgentAsset[]>([]);
  const [query, setQuery] = useState("");
  const [kind, setKind] = useState<AssetKind | "">("");
  const [selected, setSelected] = useState<string | null>(null);
  const [mode, setMode] = useState<"view" | "create" | "import">("view");
  const [error, setError] = useState<string | null>(null);
  const [projects, setProjects] = useState<ProjectInfo[]>([]);

  const reload = useCallback(async () => {
    try {
      setAssets(await api.listAssets(query, kind));
      setError(null);
    } catch (e) {
      setError(`보관함을 불러오지 못했습니다: ${errorText(e)}`);
    }
  }, [query, kind]);
  useEffect(() => {
    const t = setTimeout(reload, 150);
    return () => clearTimeout(t);
  }, [reload]);
  useEffect(() => {
    api.listProjects().then(setProjects).catch(() => {});
  }, []);

  const current = assets.find((a) => a.id === selected) ?? null;

  return (
    <div className="flex h-full min-h-0 flex-col gap-4" data-agent-library>
      <div className="flex flex-wrap items-center gap-2">
        <input className={`${input} w-64`} value={query} onChange={(e) => setQuery(e.target.value)} placeholder="이름·설명·내용·경로 검색" data-asset-search />
        <select className={input} value={kind} onChange={(e) => setKind(e.target.value as AssetKind | "")} data-asset-kind-filter>
          <option value="">모든 유형</option>
          <option value="agent">{KIND_LABEL.agent}</option>
          <option value="tool">{KIND_LABEL.tool}</option>
        </select>
        <div className="ml-auto flex gap-2">
          <button type="button" className={btn} onClick={() => setMode("create")} data-action="asset-create">
            직접 작성
          </button>
          <button type="button" className={btn} onClick={() => setMode("import")} data-action="asset-import">
            파일에서 가져오기
          </button>
        </div>
      </div>
      <p className="text-xs text-slate-500">
        재사용할 에이전트 정의와 도구를 보관합니다. 실행 중 관찰된 에이전트·서브에이전트와 도구 호출은 실행 이력이므로{" "}
        <button type="button" className="text-sky-400 hover:underline" onClick={() => navigate("sessions")}>
          Sessions
        </button>
        의 세션 상세에 표시되며, 여기에 자동으로 추가되지 않습니다. 가져오기는 파일을 읽기만 하고 명령을 실행하거나 의존성을 설치하지 않습니다.
      </p>
      {error && <div className="rounded bg-rose-950/60 px-3 py-1.5 text-sm text-rose-300">{error}</div>}

      <div className="grid min-h-0 flex-1 grid-cols-1 gap-4 xl:grid-cols-[340px_minmax(0,1fr)]">
        <div className="flex min-h-0 flex-col gap-1.5 overflow-y-auto pr-1" data-asset-list>
          {assets.length === 0 && (
            <div className="rounded-xl border border-dashed border-slate-800 p-6 text-center text-sm text-slate-500">
              {query || kind ? "조건에 맞는 자산이 없습니다." : "보관된 자산이 없습니다. 직접 작성하거나 파일에서 가져오세요."}
            </div>
          )}
          {assets.map((a) => (
            <button
              key={a.id}
              type="button"
              data-asset={a.id}
              onClick={() => {
                setSelected(a.id);
                setMode("view");
              }}
              className={`rounded-lg border px-3 py-2 text-left ${a.id === selected && mode === "view" ? "border-sky-600 bg-slate-800" : "border-slate-800 hover:bg-slate-900"}`}
            >
              <div className="flex items-center gap-2">
                <span className={`rounded px-1.5 py-0.5 text-[10px] ${a.kind === "tool" ? "bg-violet-500/15 text-violet-300" : "bg-sky-500/15 text-sky-300"}`}>
                  {a.kind === "tool" ? "도구" : "에이전트"}
                </span>
                <span className="truncate text-sm text-slate-100">{a.name}</span>
              </div>
              <div className="mt-0.5 truncate text-xs text-slate-500">
                {RUNTIME_LABEL[a.runtime] ?? a.runtime} · {a.storage === "manual" ? "직접 작성" : a.storage === "copy" ? "사본" : "원본 참조"}
                {a.source_status !== "manual" && a.source_status !== "ok" && <span className={`ml-1 ${SOURCE_STATUS[a.source_status].tone}`}>· {SOURCE_STATUS[a.source_status].label}</span>}
              </div>
            </button>
          ))}
        </div>
        <div className="min-h-0 overflow-y-auto rounded-xl border border-slate-800 bg-slate-900 p-4">
          {mode === "create" && (
            <AssetEditor
              projects={projects}
              onCancel={() => setMode("view")}
              onSaved={(a) => {
                setMode("view");
                setSelected(a.id);
                reload();
              }}
            />
          )}
          {mode === "import" && (
            <ImportPanel
              projects={projects}
              onDone={(id) => {
                reload();
                if (id) {
                  setSelected(id);
                }
              }}
              onClose={() => setMode("view")}
            />
          )}
          {mode === "view" &&
            (current ? (
              <AssetDetail key={current.id} a={current} projects={projects} onChanged={reload} onDeleted={() => (setSelected(null), reload())} />
            ) : (
              <div className="pt-10 text-center text-sm text-slate-500">왼쪽에서 자산을 선택하세요.</div>
            ))}
        </div>
      </div>
    </div>
  );
}

function AssetEditor({ a, projects, onCancel, onSaved }: { a?: AgentAsset; projects: ProjectInfo[]; onCancel: () => void; onSaved: (a: AgentAsset) => void }) {
  const [form, setForm] = useState<AssetInput>({
    kind: a?.kind ?? "agent",
    name: a?.name ?? "",
    description: a?.description ?? "",
    runtime: a?.runtime ?? "generic",
    content: a?.content ?? "",
    project_id: a?.project_id ?? "",
  });
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const contentLocked = a?.storage === "reference";
  const save = async (e: React.FormEvent) => {
    e.preventDefault();
    setBusy(true);
    setError(null);
    try {
      const body = { ...form };
      if (contentLocked) delete body.content;
      onSaved(a ? await api.updateAsset(a.id, body) : await api.createAsset(body));
    } catch (err) {
      setError(errorText(err));
    } finally {
      setBusy(false);
    }
  };
  const set = (k: keyof AssetInput) => (e: React.ChangeEvent<HTMLInputElement | HTMLTextAreaElement | HTMLSelectElement>) => setForm((f) => ({ ...f, [k]: e.target.value }));
  return (
    <form onSubmit={save} className="flex flex-col gap-2" data-asset-editor>
      <h2 className="font-semibold text-slate-100">{a ? "자산 수정" : "자산 직접 작성"}</h2>
      <div className="grid grid-cols-1 gap-2 md:grid-cols-3">
        <select className={input} value={form.kind} onChange={set("kind")} name="kind">
          <option value="agent">{KIND_LABEL.agent}</option>
          <option value="tool">{KIND_LABEL.tool}</option>
        </select>
        <select className={input} value={form.runtime} onChange={set("runtime")} name="runtime" title="적용 대상 AI/런타임">
          {Object.entries(RUNTIME_LABEL).map(([k, v]) => (
            <option key={k} value={k}>
              대상: {v}
            </option>
          ))}
        </select>
        <select className={input} value={form.project_id} onChange={set("project_id")} name="project">
          <option value="">범위: 전체 (프로젝트 없음)</option>
          {projects.map((p) => (
            <option key={p.id} value={p.id}>
              범위: {p.name}
            </option>
          ))}
        </select>
      </div>
      <input className={input} value={form.name} onChange={set("name")} placeholder="이름 (필수)" name="name" required />
      <input className={input} value={form.description} onChange={set("description")} placeholder="설명" name="description" />
      <textarea
        className={`${input} min-h-60 font-mono text-xs`}
        value={form.content}
        onChange={set("content")}
        placeholder="정의 내용 — 시스템 프롬프트, 서브에이전트 정의, 도구 설정 등"
        name="content"
        disabled={contentLocked}
        required={!contentLocked}
      />
      {contentLocked && <div className="text-xs text-slate-500">원본 참조 자산의 내용은 원본 파일에서만 바뀝니다. 상세 화면의 "원본에서 다시 읽기"를 사용하세요.</div>}
      <div className="text-xs text-slate-500">비밀 값(토큰·API 키 등)으로 보이는 부분은 마스킹되어 저장됩니다.</div>
      {error && <div className="rounded bg-rose-950/60 px-2 py-1 text-xs text-rose-300">{error}</div>}
      <div className="flex gap-2">
        <button type="submit" disabled={busy} className="rounded-md bg-sky-600 px-4 py-1.5 text-sm font-medium text-white hover:bg-sky-500 disabled:opacity-50">
          {busy ? "저장 중…" : "저장"}
        </button>
        <button type="button" className={btn} onClick={onCancel}>
          취소
        </button>
      </div>
    </form>
  );
}

function AssetDetail({ a, projects, onChanged, onDeleted }: { a: AgentAsset; projects: ProjectInfo[]; onChanged: () => void; onDeleted: () => void }) {
  const [editing, setEditing] = useState(false);
  const [confirmDelete, setConfirmDelete] = useState(false);
  const [busy, setBusy] = useState(false);
  const [msg, setMsg] = useState<{ ok: boolean; text: string } | null>(null);
  if (editing) {
    return (
      <AssetEditor
        a={a}
        projects={projects}
        onCancel={() => setEditing(false)}
        onSaved={() => {
          setEditing(false);
          onChanged();
        }}
      />
    );
  }
  const refresh = async () => {
    setBusy(true);
    setMsg(null);
    try {
      await api.refreshAsset(a.id);
      setMsg({ ok: true, text: "원본에서 다시 읽었습니다." });
      onChanged();
    } catch (e) {
      setMsg({ ok: false, text: errorText(e) });
    } finally {
      setBusy(false);
    }
  };
  const remove = async () => {
    setBusy(true);
    try {
      await api.deleteAsset(a.id);
      onDeleted();
    } catch (e) {
      setMsg({ ok: false, text: errorText(e) });
      setBusy(false);
    }
  };
  const st = SOURCE_STATUS[a.source_status];
  const project = projects.find((p) => p.id === a.project_id);
  const rows: Array<[string, React.ReactNode]> = [
    ["유형", KIND_LABEL[a.kind]],
    ["대상 AI/런타임", RUNTIME_LABEL[a.runtime] ?? a.runtime],
    ["형식 / 지원", a.support],
    ["AgentDock 연동", a.agentdock_support],
    ["보관 방식", STORAGE_LABEL[a.storage]],
    ["출처", a.source_path ? <code className="break-all">{a.source_path}{a.source_item ? ` → ${a.source_item}` : ""}</code> : "—"],
    ["원본 상태", <span className={st.tone}>{st.label}{a.source_error ? ` — ${a.source_error}` : ""}</span>],
    ["프로젝트 범위", project ? project.name : a.project_id ? `알 수 없는 프로젝트 (${a.project_id})` : "전체"],
    ["자산 ID", <code className="text-slate-400">{a.id}</code>],
    ["생성 / 수정", `${formatDateTime(a.created_at)} / ${formatDateTime(a.updated_at)}`],
  ];
  return (
    <div className="flex flex-col gap-3" data-asset-detail={a.id}>
      <div className="flex items-center gap-2">
        <h2 className="truncate text-lg font-semibold text-slate-100">{a.name}</h2>
        <div className="ml-auto flex shrink-0 gap-2">
          {a.source_path && (
            <button type="button" className={btn} onClick={refresh} disabled={busy} data-action="asset-refresh">
              원본에서 다시 읽기
            </button>
          )}
          <button type="button" className={btn} onClick={() => setEditing(true)} data-action="asset-edit">
            수정
          </button>
          {confirmDelete ? (
            <button type="button" className="rounded-md bg-rose-700 px-3 py-1.5 text-sm text-white hover:bg-rose-600" onClick={remove} disabled={busy} data-action="asset-delete-confirm">
              보관함에서 삭제
            </button>
          ) : (
            <button type="button" className={btn} onClick={() => setConfirmDelete(true)} data-action="asset-delete">
              삭제
            </button>
          )}
        </div>
      </div>
      {confirmDelete && (
        <div className="text-xs text-amber-300">
          보관함 항목만 삭제됩니다. {a.source_path ? "원본 파일은 삭제되지 않습니다. " : ""}
          <button type="button" className="underline" onClick={() => setConfirmDelete(false)}>
            취소
          </button>
        </div>
      )}
      {a.description && <p className="text-sm text-slate-300">{a.description}</p>}
      {msg && <div className={`rounded px-2 py-1 text-xs ${msg.ok ? "bg-emerald-950/60 text-emerald-300" : "bg-rose-950/60 text-rose-300"}`}>{msg.text}</div>}
      <dl className="grid grid-cols-[auto_1fr] gap-x-4 gap-y-1.5 text-sm">
        {rows.map(([k, v]) => (
          <div key={k} className="contents">
            <dt className="text-slate-500">{k}</dt>
            <dd className="min-w-0 text-slate-300">{v}</dd>
          </div>
        ))}
      </dl>
      <PlaceInProject a={a} projects={projects} />
      <h3 className="text-sm font-semibold text-slate-300">정의 내용{a.storage === "reference" ? " (마지막으로 읽은 원본, 마스킹됨)" : " (마스킹됨)"}</h3>
      <pre className="max-h-[50vh] overflow-auto whitespace-pre-wrap rounded-lg border border-slate-800 bg-slate-950 p-3 font-mono text-xs text-slate-200 select-text" data-asset-content>
        {a.content}
      </pre>
    </div>
  );
}

/**
 * Put this definition into a project (as worker or manager). Placing is not
 * running: runs start from tasks or manager input in the project screen, and
 * each run records a snapshot of the definition it used.
 */
function PlaceInProject({ a, projects }: { a: AgentAsset; projects: ProjectInfo[] }) {
  const [placements, setPlacements] = useState<Placement[]>([]);
  const [runtimes, setRuntimes] = useState<RuntimeSupport[]>([]);
  const [open, setOpen] = useState(false);
  const [projectId, setProjectId] = useState(a.project_id ?? projects[0]?.id ?? "");
  const [role, setRole] = useState<"worker" | "manager">("worker");
  const [msg, setMsg] = useState<{ ok: boolean; text: string } | null>(null);
  const reload = useCallback(() => {
    api.assetPlacements(a.id).then(setPlacements).catch(() => {});
  }, [a.id]);
  useEffect(() => {
    reload();
    api.runtimes().then(setRuntimes).catch(() => {});
  }, [reload]);
  const name = (pid: string) => projects.find((p) => p.id === pid)?.name ?? pid.slice(0, 8);
  if (a.kind === "tool") {
    return (
      <div className="rounded-lg border border-slate-800 p-3 text-xs text-slate-400" data-asset-placement>
        도구는 에이전트로 실행되지 않습니다. 프로젝트의 작업자/관리 AI 배치에서 &apos;연결할 도구&apos;로 선택하면 그 실행에 MCP 서버로 연결됩니다
        {a.format === "mcp_json" ? "." : " (현재 실행 연결은 mcpServers JSON 형식만 지원)."}
      </div>
    );
  }
  const project = projects.find((p) => p.id === projectId);
  return (
    <div className="flex flex-col gap-2 rounded-lg border border-slate-800 p-3" data-asset-placement>
      <div className="flex items-center gap-2">
        <h3 className="text-sm font-semibold text-slate-300">프로젝트 배치</h3>
        <button type="button" className={`${btn} ml-auto`} onClick={() => setOpen((o) => !o)} data-action="place-in-project" disabled={projects.length === 0}>
          프로젝트에 배치
        </button>
      </div>
      {projects.length === 0 && <div className="text-xs text-slate-500">먼저 Projects에서 프로젝트를 만드세요.</div>}
      <ul className="text-xs text-slate-400">
        {placements.length === 0 && <li className="text-slate-600">아직 배치되지 않았습니다 (등록만 된 정의).</li>}
        {placements.map((p) => (
          <li key={p.id}>
            {name(p.project_id)} · {p.role === "manager" ? "관리 AI" : "작업자"} {p.name} · {p.runtime}
            {p.retired_at ? " · 해제됨" : ""}
          </li>
        ))}
      </ul>
      {open && project && (
        <div className="flex flex-col gap-2 border-t border-slate-800 pt-2">
          <div className="flex gap-2">
            <select className={input} value={projectId} onChange={(e) => setProjectId(e.target.value)} name="place_project">
              {projects.map((p) => (
                <option key={p.id} value={p.id}>
                  {p.name}
                </option>
              ))}
            </select>
            <select className={input} value={role} onChange={(e) => setRole(e.target.value as "worker" | "manager")} name="place_role">
              <option value="worker">작업자(서브에이전트)로</option>
              <option value="manager">메인 관리 AI로 (기존 관리 AI 교체)</option>
            </select>
          </div>
          <PlacementForm
            key={`${projectId}-${role}`}
            role={role}
            runtimes={runtimes}
            defaultRuntime={project.config?.default_runtime ?? "claude_code"}
            assetId={a.id}
            onSubmit={async (p) => {
              if (role === "manager") {
                const r = await api.setManager(projectId, p, false);
                setMsg({ ok: true, text: r.note });
              } else {
                await api.createPlacement(projectId, p);
                setMsg({ ok: true, text: `${name(projectId)}에 배치했습니다. 작업을 할당하면 실행됩니다.` });
              }
              setOpen(false);
              reload();
            }}
            onCancel={() => setOpen(false)}
          />
        </div>
      )}
      {msg && <div className={`rounded px-2 py-1 text-xs ${msg.ok ? "bg-emerald-950/60 text-emerald-300" : "bg-rose-950/60 text-rose-300"}`}>{msg.text}</div>}
    </div>
  );
}

function ImportPanel({ projects, onDone, onClose }: { projects: ProjectInfo[]; onDone: (id: string | null) => void; onClose: () => void }) {
  const [path, setPath] = useState("");
  const [mode, setMode] = useState<"copy" | "reference">("copy");
  const [projectId, setProjectId] = useState("");
  const [candidates, setCandidates] = useState<SourceCandidate[]>([]);
  const [results, setResults] = useState<ImportOutcome[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  useEffect(() => {
    api
      .scanAssetSources(projectId || null)
      .then(setCandidates)
      .catch((e) => setError(`위치 탐색 실패: ${errorText(e)}`));
  }, [projectId]);
  const run = async (e: React.FormEvent) => {
    e.preventDefault();
    setBusy(true);
    setError(null);
    setResults(null);
    try {
      const r = await api.importAssets(path, mode, projectId || null);
      setResults(r);
      onDone(r.find((o) => o.asset_id)?.asset_id ?? null);
    } catch (err) {
      setError(errorText(err));
    } finally {
      setBusy(false);
    }
  };
  const ACTION: Record<ImportOutcome["action"], string> = { created: "새로 보관", updated: "갱신", unchanged: "변경 없음", error: "실패" };
  return (
    <form onSubmit={run} className="flex flex-col gap-3" data-asset-import-panel>
      <div className="flex items-center">
        <h2 className="font-semibold text-slate-100">파일에서 가져오기</h2>
        <button type="button" className="ml-auto text-xs text-slate-400 hover:underline" onClick={onClose}>
          닫기
        </button>
      </div>
      <div className="rounded-lg border border-slate-800 bg-slate-950 p-3 text-xs leading-relaxed text-slate-400">
        <div className="mb-1 font-medium text-slate-300">지원 형식</div>
        <ul className="list-disc pl-4">
          <li>
            <code>*.md</code> + YAML front matter(name, description) — Claude Code 서브에이전트 (<code>.claude/agents/</code>)
          </li>
          <li>
            <code>AGENTS.md</code> — Codex 등이 읽는 에이전트 지침 · 그 외 <code>*.md</code>/<code>*.txt</code> — 범용 프롬프트
          </li>
          <li>
            <code>*.json</code>의 <code>mcpServers</code> (Claude Code <code>.mcp.json</code>, Claude Desktop 설정) — MCP 서버별 도구
          </li>
          <li>
            <code>*.toml</code>의 <code>[mcp_servers.이름]</code> (Codex <code>config.toml</code>) — MCP 서버별 도구
          </li>
        </ul>
        <div className="mt-1">
          같은 파일의 같은 항목을 다시 가져오면 새로 만들지 않고, 내용이 같으면 "변경 없음", 달라졌으면 기존 자산을 갱신합니다. 1MB 이하 UTF-8 파일만 지원합니다.
        </div>
      </div>
      <div className="flex gap-1">
        <input className={`${input} font-mono`} value={path} onChange={(e) => setPath(e.target.value)} placeholder="가져올 파일 경로 — 예: C:\proj\.claude\agents\reviewer.md" required data-import-path />
        <PathPicker mode="file" value={path} exts={["md", "json", "toml", "txt"]} onPick={(x) => setPath(x.path)} />
      </div>
      <div className="flex flex-wrap items-center gap-4 text-sm text-slate-300">
        <label className="flex items-center gap-1.5">
          <input type="radio" checked={mode === "copy"} onChange={() => setMode("copy")} />
          사본 저장 — 원본이 바뀌거나 사라져도 보관본 유지
        </label>
        <label className="flex items-center gap-1.5">
          <input type="radio" checked={mode === "reference"} onChange={() => setMode("reference")} />
          원본 참조 — 원본 파일을 정의로 사용 (내용은 원본에서만 수정)
        </label>
      </div>
      <div className="flex flex-wrap items-center gap-2">
        <select className={input} value={projectId} onChange={(e) => setProjectId(e.target.value)} name="project">
          <option value="">프로젝트 범위 없음 · 사용자 위치만 탐색</option>
          {projects.map((p) => (
            <option key={p.id} value={p.id}>
              {p.name} — 프로젝트 위치도 탐색
            </option>
          ))}
        </select>
        <button type="submit" disabled={busy || !path.trim()} className="rounded-md bg-sky-600 px-4 py-1.5 text-sm font-medium text-white hover:bg-sky-500 disabled:opacity-50">
          {busy ? "가져오는 중…" : "가져오기"}
        </button>
      </div>
      {error && <div className="rounded bg-rose-950/60 px-2 py-1 text-xs text-rose-300" data-import-error>가져오기 실패: {error}</div>}
      {results && (
        <ul className="space-y-1 text-xs" data-import-results>
          {results.map((r, i) => (
            <li key={i} className={r.action === "error" ? "text-rose-300" : r.action === "unchanged" ? "text-slate-400" : "text-emerald-300"}>
              [{ACTION[r.action]}] {r.name ?? ""} — {r.message}
            </li>
          ))}
        </ul>
      )}
      <div>
        <div className="mb-1 text-xs font-medium text-slate-300">알려진 위치 (읽기 전용 탐색 — 클릭하면 경로에 입력)</div>
        <ul className="space-y-0.5 text-xs" data-import-candidates>
          {candidates.map((c) => (
            <li key={c.path}>
              <button
                type="button"
                disabled={!c.exists}
                onClick={() => setPath(c.path)}
                className={`w-full truncate text-left font-mono ${c.exists ? "text-sky-300 hover:underline" : "text-slate-600"}`}
                title={c.path}
              >
                [{c.scope === "project" ? "프로젝트" : "사용자"}] {c.label}: {c.path} {c.exists ? "" : "(없음)"}
              </button>
            </li>
          ))}
        </ul>
      </div>
    </form>
  );
}

/** Training: pick a training session, read its log; metrics are auxiliary. */
export function Training() {
  const { sessions, navigate, selectedSessionId } = useApp();
  const runs = sessions.filter(isTrainingSession);
  const [selected, setSelected] = useState<string | null>(null);
  const [showMetrics, setShowMetrics] = useState(true);
  const preferred = selected ?? (selectedSessionId && runs.some((r) => r.id === selectedSessionId) ? selectedSessionId : null);
  const current = runs.find((r) => r.id === preferred) ?? runs[0] ?? null;
  return (
    <div className="flex h-full min-h-0 flex-col gap-3">
      <p className="text-xs text-slate-500">
        학습 범주의 세션입니다 (자동 감지: 학습 어댑터·학습 이벤트 / 직접 지정: Sessions에서 범주를 "학습"으로 변경 — 직접 지정이 항상 우선). 로그는 실행 중인 세션의 출력과 연결된 로그 파일을 실시간으로 표시하며, 이 화면은 프로세스를 시작하지 않습니다.
      </p>
      {runs.length === 0 ? (
        <div className="rounded-xl border border-dashed border-slate-800 p-8 text-center text-sm text-slate-500">
          학습 세션이 없습니다. 세션 생성 시 범주 "학습" 또는 학습 모드를 선택하거나, Sessions에서 기존 세션의 범주를 바꾸세요.
        </div>
      ) : (
        <div className="grid min-h-0 flex-1 grid-cols-1 gap-4 xl:grid-cols-[320px_minmax(0,1fr)]">
          <div className="flex min-h-0 flex-col gap-2 overflow-y-auto pr-1" data-training-list>
            {runs.map((s) => (
              <SessionCard key={s.id} s={s} selected={current?.id === s.id} onOpen={() => setSelected(s.id)} />
            ))}
          </div>
          {current && (
            <div className="flex min-h-0 flex-col gap-3 rounded-xl border border-slate-800 bg-slate-900 p-4" data-training-detail={current.id}>
              <div className="flex flex-wrap items-center gap-2">
                <h2 className="truncate font-semibold text-slate-100">{current.name}</h2>
                <StateBadge state={current.state} />
                <ConfidenceTag confidence={current.confidence} />
                <div className="ml-auto flex gap-2 text-xs">
                  <button type="button" className="text-slate-400 hover:underline" onClick={() => setShowMetrics((v) => !v)}>
                    {showMetrics ? "지표 접기" : "지표 보기"}
                  </button>
                  <button type="button" className="text-sky-400 hover:underline" onClick={() => navigate("sessions", current.id)}>
                    세션 상세 →
                  </button>
                </div>
              </div>
              {showMetrics && (
                <div className="max-h-[40%] shrink-0 overflow-y-auto">
                  <TrainingPanel s={current} />
                </div>
              )}
              <TrainingLog key={current.id} s={current} />
            </div>
          )}
        </div>
      )}
    </div>
  );
}
