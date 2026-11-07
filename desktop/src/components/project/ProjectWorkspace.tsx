import { listen } from "@tauri-apps/api/event";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { buildTree, pathTo, statusCounts, taskAttention, TASK_STATUS_LABEL, visibleRows, type TreeNode } from "../../lib/projectTree";
import { formatTime } from "../../lib/status";
import { api, errorText } from "../../services/api";
import { useApp } from "../../stores/AppStore";
import type { AgentDockEvent, Board, Diagnosis, EvidenceRef, Policy, ProjectInfo, ProjectUsage, SupportState, TaskStatus } from "../../types";
import { LogActions } from "../LogActions";
import { NewSessionForm } from "../NewSessionForm";
import { SessionCard } from "../SessionCard";
import { WorktreePanel } from "../WorktreePanel";
import { GitPanel } from "./GitPanel";
import { NodeDetail } from "./NodeDetail";
import { PlacementForm } from "./PlacementForm";
import { DIAG_LABEL, openDiagnosis, SupportPanel } from "./SupportPanel";
import { TaskForm } from "./TaskForm";
import { btn, btnPrimary, btnSm, Field, input, Msg, RunPill, RUNTIME_NAME, Section, short, TaskPill } from "./ui";

type Tab = "work" | "support" | "git" | "agents" | "settings" | "sessions";

export function ProjectWorkspace({ info, projects, onBack, onRemoved }: { info: ProjectInfo; projects: ProjectInfo[]; onBack: () => void; onRemoved: () => void }) {
  const [board, setBoard] = useState<Board | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [tab, setTab] = useState<Tab>("work");
  const timer = useRef<number | null>(null);
  const { epoch } = useApp();
  const [support, setSupport] = useState<SupportState | null>(null);
  const [supportError, setSupportError] = useState<string | null>(null);
  const [focusDiag, setFocusDiag] = useState<string | null>(null);
  const [supportCtx, setSupportCtx] = useState<{ task_id?: string | null; session_id?: string | null } | null>(null);
  const [selectRequest, setSelectRequest] = useState<{ id: string; n: number } | null>(null);
  // Full history on demand (default views leave old runs / diagnoses out).
  const [full, setFull] = useState(false);
  // Responses are applied only if they are the newest request of the current
  // project: a slow older answer never overwrites a newer state.
  const seq = useRef({ board: 0, support: 0 });
  const lastPush = useRef(0);
  const current = useRef(info.id);
  current.current = info.id;

  const reload = useCallback(() => {
    const pid = info.id;
    const nb = ++seq.current.board;
    api
      .projectBoard(pid, full)
      .then((b) => {
        if (current.current !== pid || nb !== seq.current.board) return;
        setBoard(b);
        setError(null);
      })
      .catch((e) => current.current === pid && nb === seq.current.board && setError(errorText(e)));
    // Support is separate: its failure never hides the project's work.
    const ns = ++seq.current.support;
    api
      .supportState(pid, full)
      .then((s) => {
        if (current.current !== pid || ns !== seq.current.support) return;
        setSupport(s);
        setSupportError(null);
      })
      .catch((e) => current.current === pid && ns === seq.current.support && setSupportError(errorText(e)));
  }, [info.id, full]);
  useEffect(() => {
    reload();
    // Pushed by the supervisor on every change of this project's work; the
    // interval only covers a missed push.
    const un = listen<{ project_id: string }>("orchestration-updated", (e) => {
      // "" = support items spanning every project (questions, settings).
      if (e.payload.project_id !== info.id && e.payload.project_id !== "") return;
      lastPush.current = Date.now();
      if (timer.current !== null) return;
      timer.current = window.setTimeout(() => {
        timer.current = null;
        reload();
      }, 250);
    });
    // Safety net for a missed push only: skipped while pushes keep arriving.
    const iv = window.setInterval(() => {
      if (Date.now() - lastPush.current > 15000) reload();
    }, 15000);
    return () => {
      un.then((f) => f());
      window.clearInterval(iv);
      if (timer.current !== null) window.clearTimeout(timer.current);
    };
  }, [reload, info.id, epoch]);

  const manager = board?.placements.find((p) => p.id === board.project.config.manager_placement_id) ?? null;
  const diagnoses = (support?.diagnoses ?? []).filter((d) => d.project_id === info.id);
  const openCount = diagnoses.filter(openDiagnosis).length;
  const openDiag = (id: string | null) => (setFocusDiag(id), setTab("support"));
  const askAbout = (ctx: { task_id?: string | null; session_id?: string | null }) => (setSupportCtx({ ...ctx }), setTab("support"));
  const projectName = (id: string | null) => (id === null ? "전체" : (projects.find((p) => p.id === id)?.name ?? short(id)));
  const openRef = (r: EvidenceRef) => {
    if (r.project_id && r.project_id !== info.id) return; // another project: shown with its name only
    if (r.kind === "task" || r.kind === "run") {
      setSelectRequest({ id: r.id, n: Date.now() });
      setTab("work");
    } else if (r.kind === "session" || r.kind === "log" || r.kind === "event") {
      const run = board?.runs.find((x) => x.session_id === r.id);
      if (run) {
        setSelectRequest({ id: run.id, n: Date.now() });
        setTab("work");
      } else setTab("sessions");
    } else if (r.kind === "environment") setTab("git");
  };
  const tabs: Array<[Tab, string]> = [
    ["work", "작업 트리"],
    ["support", openCount > 0 ? `AI 지원 (${openCount})` : "AI 지원"],
    ["git", "Git"],
    ["agents", "관리 AI·배치"],
    ["settings", "위임 정책·설정"],
    ["sessions", "세션·로그"],
  ];
  return (
    <div className="flex h-full min-h-0 flex-col gap-3" data-project-workspace={info.id}>
      <div className="flex flex-wrap items-center gap-3">
        <button type="button" className={btnSm} onClick={onBack}>
          ← 프로젝트 목록
        </button>
        <h2 className="text-lg font-semibold text-slate-100">{info.name}</h2>
        <span className="font-mono text-xs text-slate-400">{info.path}</span>
        {info.git ? (
          <span className="text-xs text-slate-400">
            ⎇ {info.git.branch ?? "?"} · 변경 {info.git.changed_files}
          </span>
        ) : (
          <span className="text-xs text-slate-600">Git 미연결</span>
        )}
        <span className="text-xs text-slate-400">관리 AI: {manager ? `${manager.name} (${RUNTIME_NAME[manager.runtime] ?? manager.runtime})` : <b className="text-amber-300">미지정</b>}</span>
      </div>
      <nav className="flex gap-1 border-b border-slate-800" role="tablist">
        {tabs.map(([id, label]) => (
          <button key={id} type="button" role="tab" aria-selected={tab === id} data-tab={id} onClick={() => setTab(id)} className={`-mb-px border-b-2 px-3 py-1.5 text-sm ${tab === id ? "border-sky-500 text-white" : "border-transparent text-slate-400 hover:text-slate-200"}`}>
            {label}
          </button>
        ))}
      </nav>
      {error && <Msg m={{ ok: false, text: error }} />}
      {board && !full && (board.omitted_runs > 0 || (support?.omitted_diagnoses ?? 0) > 0) && (
        <div className="text-xs text-slate-500">
          오래된 기록 일부를 생략했습니다 (실행 {board.omitted_runs}개
          {(support?.omitted_diagnoses ?? 0) > 0 ? ` · 해결된 진단 ${support?.omitted_diagnoses}개` : ""}).{" "}
          <button type="button" className={btnSm} onClick={() => setFull(true)}>
            전체 기록 불러오기
          </button>
        </div>
      )}
      <div className="min-h-0 flex-1 overflow-y-auto">
        {!board ? (
          <div className="text-sm text-slate-500">불러오는 중…</div>
        ) : tab === "work" ? (
          <WorkView board={board} reload={reload} goAgents={() => setTab("agents")} diagnoses={diagnoses} onDiag={openDiag} onAsk={askAbout} selectRequest={selectRequest} />
        ) : tab === "support" ? (
          <SupportPanel board={board} state={support} error={supportError} reload={reload} focus={focusDiag} context={supportCtx} onFocus={setFocusDiag} onOpenRef={openRef} projectName={projectName} />
        ) : tab === "git" ? (
          <GitPanel project={board.project} onChanged={reload} />
        ) : tab === "agents" ? (
          <AgentsView board={board} reload={reload} />
        ) : tab === "settings" ? (
          <SettingsView board={board} reload={reload} onRemoved={onRemoved} />
        ) : (
          <SessionsView info={info} projects={projects} />
        )}
      </div>
    </div>
  );
}

function Composer({ board, reload, goAgents, onDirect }: { board: Board; reload: () => void; goAgents: () => void; onDirect: (text: string) => void }) {
  const [text, setText] = useState("");
  const [acceptance, setAcceptance] = useState("");
  const [constraints, setConstraints] = useState("");
  const [more, setMore] = useState(false);
  const [busy, setBusy] = useState(false);
  const [msg, setMsg] = useState<{ ok: boolean; text: string } | null>(null);
  const cfg = board.project.config;
  if (!cfg.manager_placement_id) {
    return (
      <div className="rounded-lg border border-amber-800 bg-amber-950/20 p-3 text-sm text-amber-200">
        메인 관리 AI가 없습니다. 목표를 맡기려면 먼저 지정하세요.{" "}
        <button type="button" className={btnSm} onClick={goAgents}>
          관리 AI 지정
        </button>{" "}
        (작업은 관리 AI 없이도 직접 할당할 수 있습니다.)
      </div>
    );
  }
  const queued = board.inbox.filter((d) => !d.consumed_by && !d.dead).length;
  const send = async () => {
    setBusy(true);
    setMsg(null);
    try {
      await api.sendMessage(board.project.id, text, acceptance, constraints);
      setText("");
      setAcceptance("");
      setConstraints("");
      setMsg({ ok: true, text: board.manager_busy ? "관리 AI가 현재 턴을 마치면 전달됩니다." : "관리 AI에게 전달했습니다 — 턴이 시작됩니다." });
      reload();
    } catch (e) {
      setMsg({ ok: false, text: errorText(e) });
    } finally {
      setBusy(false);
    }
  };
  return (
    <div className="flex flex-col gap-2 rounded-lg border border-slate-800 bg-slate-900/60 p-3" data-testid="goal-composer">
      <div className="flex gap-2">
        <textarea className={`${input} min-h-16`} value={text} onChange={(e) => setText(e.target.value)} placeholder="관리 AI에게 목표·지시를 보내세요 (예: 로그인 API를 만들고 테스트까지 통과시켜)" name="goal" />
        <div className="flex shrink-0 flex-col gap-1">
          <button type="button" className={btnPrimary} disabled={busy || !text.trim()} onClick={send} title="관리 AI가 작업을 나누고 위임합니다 (복잡한 목표)">
            보내기
          </button>
          <button
            type="button"
            className={btnSm}
            disabled={!text.trim()}
            onClick={() => (onDirect(text), setText(""))}
            title="관리 AI 턴 없이 작업자 한 명에게 바로 맡깁니다 (작은 작업: 호출 비용·시간 절약)"
            data-action="direct-task"
          >
            작업자에게 바로
          </button>
          <button type="button" className={btnSm} onClick={() => setMore((m) => !m)}>
            {more ? "간단히" : "완료 조건·제약"}
          </button>
        </div>
      </div>
      {more && (
        <div className="grid grid-cols-1 gap-2 md:grid-cols-2">
          <Field label="완료 조건">
            <textarea className={`${input} min-h-12`} value={acceptance} onChange={(e) => setAcceptance(e.target.value)} name="acceptance" />
          </Field>
          <Field label="제약">
            <textarea className={`${input} min-h-12`} value={constraints} onChange={(e) => setConstraints(e.target.value)} name="constraints" />
          </Field>
        </div>
      )}
      <div className="flex flex-wrap gap-3 text-xs text-slate-400">
        <span>관리 AI {board.manager_busy ? <b className="text-sky-300">턴 실행 중</b> : "대기"}</span>
        {queued > 0 && <span>전달 대기 {queued}건</span>}
        <span>
          자동 위임: {cfg.policy.auto_delegate === "auto" ? "한도 안에서 실행" : cfg.policy.auto_delegate === "approve" ? "승인 후 실행" : "꺼짐"} · 동시 {cfg.policy.max_concurrency} · 깊이 {cfg.policy.max_depth}
        </span>
      </div>
      {cfg.manager_hold && (
        <div className="rounded border border-amber-700 bg-amber-950/30 px-2 py-1 text-xs text-amber-200" role="status">
          ⏸ {cfg.manager_hold}
        </div>
      )}
      <Msg m={msg} />
    </div>
  );
}

function Attention({ board, onSelect, diagnoses, onDiag }: { board: Board; onSelect: (id: string) => void; diagnoses: Diagnosis[]; onDiag: (id: string) => void }) {
  const items: Array<{ id: string; label: string; why: string }> = [];
  for (const t of board.tasks) {
    const runs = board.runs.filter((r) => r.task_id === t.id);
    const why = taskAttention(t, runs);
    if (why) items.push({ id: t.id, label: t.title, why });
  }
  for (const r of board.runs) {
    if (r.kind === "manager_turn" && r.questions.some((q) => !q.answer)) items.push({ id: board.project.config.manager_placement_id ?? r.id, label: "관리 AI", why: "질문 답변 필요" });
  }
  const diags = diagnoses.filter(openDiagnosis);
  if (items.length === 0 && diags.length === 0) return null;
  return (
    <div className="flex flex-wrap gap-2" data-testid="attention">
      {items.map((x, i) => (
        <button key={`${x.id}-${i}`} type="button" onClick={() => onSelect(x.id)} className="rounded border border-amber-700 bg-amber-950/30 px-2 py-0.5 text-xs text-amber-200 hover:bg-amber-900/40">
          ⚠ {x.label}: {x.why}
        </button>
      ))}
      {diags.map((d) => (
        <button key={d.id} type="button" onClick={() => onDiag(d.id)} className="rounded border border-sky-700 bg-sky-950/30 px-2 py-0.5 text-xs text-sky-200 hover:bg-sky-900/40" data-attention-diagnosis={d.id}>
          🩺 {d.title}: 진단 {DIAG_LABEL[d.status]}
        </button>
      ))}
    </div>
  );
}

const FILTERS: TaskStatus[] = ["needs_approval", "pending", "blocked", "running", "needs_input", "completed", "failed", "cancelled", "unknown"];

function rowLabel(n: TreeNode, diag?: Diagnosis, onDiag?: (id: string) => void) {
  switch (n.kind) {
    case "project":
      return (
        <>
          <span className="text-slate-500">프로젝트</span> <b className="text-slate-100">{n.label}</b>
        </>
      );
    case "manager":
      return (
        <>
          <span className="rounded bg-sky-900/70 px-1 text-[10px] text-sky-200">관리 AI</span> <b className="text-slate-100">{n.placement.name}</b>
          <span className="text-slate-500"> · 턴 {n.turns.length}</span>
        </>
      );
    case "task": {
      const latest = n.runs[n.runs.length - 1];
      const attention = taskAttention(n.task, n.runs);
      return (
        <>
          <span className="rounded bg-slate-700 px-1 text-[10px] text-slate-200">{n.task.parent_task_id ? "하위 작업" : "작업"}</span>
          <span className="min-w-0 truncate text-slate-100">{n.task.title}</span>
          <span className="text-slate-500">→ {n.assignee ? n.assignee.name : "미지정"}</span>
          <TaskPill status={n.task.status} />
          {n.task.depends_on.length > 0 && <span className="text-[10px] text-slate-500">선행 {n.task.depends_on.length}</span>}
          {attention && <span className="text-[10px] text-amber-300">⚠ {attention}</span>}
          {diag && onDiag && (
            <button type="button" className="text-[10px] text-sky-300 hover:underline" onClick={(e) => (e.stopPropagation(), onDiag(diag.id))} title="AI 지원 진단 보기">
              🩺 {DIAG_LABEL[diag.status]}
            </button>
          )}
          {latest && <span className="ml-auto shrink-0 text-[10px] text-slate-500">{formatTime(latest.ended_at ?? latest.started_at ?? latest.created_at)}</span>}
        </>
      );
    }
    case "run":
      return (
        <>
          <span className="rounded border border-violet-800 px-1 text-[10px] text-violet-300">실행</span>
          <span className="text-slate-300">
            {n.run.snapshot.name} · 시도 {n.run.attempt}
            {n.latest ? "" : " (이전)"}
          </span>
          <RunPill status={n.run.status} />
          {n.run.questions.some((q) => !q.answer) && <span className="text-[10px] text-amber-300">⚠ 질문</span>}
        </>
      );
  }
}

function WorkView({
  board,
  reload,
  goAgents,
  diagnoses,
  onDiag,
  onAsk,
  selectRequest,
}: {
  board: Board;
  reload: () => void;
  goAgents: () => void;
  diagnoses: Diagnosis[];
  onDiag: (id: string) => void;
  onAsk: (ctx: { task_id?: string | null; session_id?: string | null }) => void;
  selectRequest: { id: string; n: number } | null;
}) {
  const root = useMemo(() => buildTree(board), [board]);
  const [selected, setSelected] = useState<string>(board.project.config.manager_placement_id ?? board.project.id);
  const [collapsed, setCollapsed] = useState<Set<string>>(new Set());
  const [query, setQuery] = useState("");
  const [statuses, setStatuses] = useState<Set<string>>(new Set());
  const [assigning, setAssigning] = useState(false);
  // Goal-box text handed to a worker directly (small task, no manager turn).
  const [draft, setDraft] = useState<string | null>(null);
  const rows = visibleRows(root, collapsed, query, statuses);
  const counts = statusCounts(board.tasks);
  const path = pathTo(root, selected);
  const node = path[path.length - 1] ?? null;
  const select = (id: string) => {
    setSelected(id);
    // Reveal the node: expand its ancestors.
    const p = pathTo(root, id);
    setCollapsed((c) => {
      const n = new Set(c);
      p.forEach((x) => n.delete(x.id));
      return n;
    });
  };
  // Evidence links from the AI support tab select a node here.
  useEffect(() => {
    if (selectRequest) select(selectRequest.id);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [selectRequest]);
  const diagByTask = new Map<string, Diagnosis>();
  for (const d of diagnoses) if (d.task_id && openDiagnosis(d) && !diagByTask.has(d.task_id)) diagByTask.set(d.task_id, d);
  const askCtx = () => {
    if (!node) return {};
    if (node.kind === "task") return { task_id: node.task.id };
    if (node.kind === "run") return { task_id: node.run.task_id, session_id: node.run.session_id };
    return {};
  };
  const toggle = (id: string) =>
    setCollapsed((c) => {
      const n = new Set(c);
      if (n.has(id)) n.delete(id);
      else n.add(id);
      return n;
    });
  const allIds = () => {
    const ids: string[] = [];
    const walk = (n: TreeNode) => {
      if (n.children.length) ids.push(n.id);
      n.children.forEach(walk);
    };
    walk(root);
    return ids;
  };
  return (
    <div className="flex flex-col gap-3">
      <Composer board={board} reload={reload} goAgents={goAgents} onDirect={(text) => (setDraft(text), setAssigning(true))} />
      <Attention board={board} onSelect={select} diagnoses={diagnoses} onDiag={onDiag} />
      <div className="grid min-h-0 grid-cols-1 gap-3 xl:grid-cols-[minmax(22rem,1fr)_minmax(26rem,1.2fr)]">
        <div className="flex min-w-0 flex-col gap-2">
          <div className="flex flex-wrap items-center gap-1.5">
            <input className={`${input} max-w-56`} value={query} onChange={(e) => setQuery(e.target.value)} placeholder="검색 (제목·담당·브랜치)" aria-label="트리 검색" />
            <button type="button" className={btnSm} onClick={() => setCollapsed(new Set())}>
              모두 펼치기
            </button>
            <button type="button" className={btnSm} onClick={() => setCollapsed(new Set(allIds().filter((id) => id !== root.id)))}>
              모두 접기
            </button>
            <button type="button" className={btnSm} onClick={() => select(board.project.config.manager_placement_id ?? root.id)}>
              루트로
            </button>
            <button type="button" className={`${btnSm} ml-auto`} onClick={() => setAssigning((a) => !a)} data-action="assign-task">
              + 작업 할당
            </button>
          </div>
          <div className="flex flex-wrap gap-1">
            {FILTERS.filter((f) => counts[f]).map((f) => (
              <button
                key={f}
                type="button"
                onClick={() => setStatuses((s) => { const n = new Set(s); if (n.has(f)) n.delete(f); else n.add(f); return n; })}
                className={`rounded-full border px-2 text-[11px] ${statuses.has(f) ? "border-sky-500 bg-sky-900/40 text-sky-100" : "border-slate-700 text-slate-400"}`}
              >
                {TASK_STATUS_LABEL[f]} {counts[f]}
              </button>
            ))}
          </div>
          {assigning && (
            <Section title="작업 할당 (사용자)">
              <TaskForm
                key={draft ?? ""}
                board={board}
                initial={draft ? { title: draft.split("\n")[0].slice(0, 80), instructions: draft } : undefined}
                onCreated={(t) => (setAssigning(false), setDraft(null), reload(), select(t.id))}
                onCancel={() => (setAssigning(false), setDraft(null))}
              />
            </Section>
          )}
          {path.length > 1 && (
            <div className="truncate text-[11px] text-slate-500">
              {path.map((p, i) => (
                <span key={p.id}>
                  {i > 0 && " › "}
                  <button type="button" className="hover:text-slate-300" onClick={() => select(p.id)}>
                    {p.kind === "project" ? p.label : p.kind === "manager" ? p.placement.name : p.kind === "task" ? p.task.title : `실행 ${short(p.id)}`}
                  </button>
                </span>
              ))}
            </div>
          )}
          <ul className="rounded-lg border border-slate-800 bg-slate-950/50 py-1 text-sm" role="tree" data-testid="work-tree">
            {rows.map(({ node: n, depth, hasChildren }) => (
              <li
                key={n.id}
                role="treeitem"
                aria-selected={selected === n.id}
                aria-expanded={hasChildren ? !collapsed.has(n.id) : undefined}
                data-node-kind={n.kind}
                data-node-id={n.id}
                className={`flex cursor-pointer items-center gap-1.5 py-1 pr-2 hover:bg-slate-800/60 ${selected === n.id ? "bg-slate-800" : ""}`}
                style={{ paddingLeft: `${0.5 + depth * 1.1}rem` }}
                onClick={() => setSelected(n.id)}
              >
                {hasChildren ? (
                  <button type="button" className="w-4 shrink-0 text-slate-500" onClick={(e) => (e.stopPropagation(), toggle(n.id))} aria-label={collapsed.has(n.id) ? "펼치기" : "접기"}>
                    {collapsed.has(n.id) ? "▸" : "▾"}
                  </button>
                ) : (
                  <span className="w-4 shrink-0 text-slate-700">·</span>
                )}
                <span className="flex min-w-0 flex-1 items-center gap-1.5">{rowLabel(n, n.kind === "task" ? diagByTask.get(n.task.id) : undefined, onDiag)}</span>
              </li>
            ))}
            {board.tasks.length === 0 && <li className="px-3 py-2 text-xs text-slate-500">아직 작업이 없습니다. 관리 AI에게 목표를 보내거나 직접 작업을 할당하세요.</li>}
          </ul>
        </div>
        <div className="min-w-0 rounded-lg border border-slate-800 bg-slate-900/40 p-3" data-testid="node-detail">
          {(node?.kind === "task" || node?.kind === "run") && (
            <div className="mb-2 flex justify-end">
              <button type="button" className={btnSm} onClick={() => onAsk(askCtx())} data-action="ask-support">
                🩺 AI 지원에 묻기
              </button>
            </div>
          )}
          <NodeDetail board={board} node={node} reload={reload} onSelect={select} />
        </div>
      </div>
    </div>
  );
}

function AgentsView({ board, reload }: { board: Board; reload: () => void }) {
  const [mode, setMode] = useState<null | "manager" | "worker" | { edit: string }>(null);
  const [stopActive, setStopActive] = useState(false);
  const [msg, setMsg] = useState<{ ok: boolean; text: string } | null>(null);
  const cfg = board.project.config;
  const active = board.placements.filter((p) => !p.retired_at);
  const retired = board.placements.filter((p) => p.retired_at);
  const editing = mode && typeof mode === "object" ? board.placements.find((p) => p.id === mode.edit) : null;
  const usedBy = (id: string) => board.tasks.filter((t) => t.placement_id === id).length;
  const runningOf = (id: string) => board.runs.filter((r) => r.placement_id === id && (r.status === "running" || r.status === "starting")).length;
  return (
    <div className="flex flex-col gap-3">
      <Section title="런타임 지원 범위">
        <ul className="space-y-1 text-xs">
          {board.runtimes.map((r) => (
            <li key={r.id} className="flex flex-wrap gap-2">
              <b className={r.available ? "text-slate-200" : "text-slate-500"}>{RUNTIME_NAME[r.id] ?? r.label}</b>
              <span className={r.available ? "text-emerald-300" : "text-rose-300"}>{r.available ? `설치됨 (${r.program})` : "미설치"}</span>
              <span className="text-slate-400">{r.note}</span>
            </li>
          ))}
          <li className="text-slate-500">런타임 자체의 서브에이전트(예: Claude Code Task 도구)는 그 실행 안에서 동작하며 세션 이벤트로만 표시됩니다. AgentDock 작업자는 별도 세션으로 실행되는 다른 방식입니다.</li>
        </ul>
      </Section>
      <Msg m={msg} />
      <div className="flex gap-2">
        <button type="button" className={btnPrimary} onClick={() => setMode("manager")} data-action="set-manager">
          {cfg.manager_placement_id ? "관리 AI 교체" : "관리 AI 지정"}
        </button>
        <button type="button" className={btn} onClick={() => setMode("worker")} data-action="add-worker">
          작업자(서브에이전트) 배치
        </button>
      </div>
      {mode === "manager" && (
        <Section title={cfg.manager_placement_id ? "관리 AI 교체" : "관리 AI 지정"}>
          {cfg.manager_placement_id && board.manager_busy && (
            <label className="mb-2 flex items-center gap-2 text-xs text-amber-200">
              <input type="checkbox" checked={stopActive} onChange={(e) => setStopActive(e.target.checked)} /> 진행 중인 턴을 중지 (해제 시: 끝까지 실행되고 결과는 유지)
            </label>
          )}
          <PlacementForm
            role="manager"
            runtimes={board.runtimes}
            defaultRuntime={cfg.default_runtime}
            onSubmit={async (p) => {
              const r = await api.setManager(board.project.id, p, stopActive);
              setMsg({ ok: true, text: r.note });
              setMode(null);
              reload();
            }}
            onCancel={() => setMode(null)}
          />
        </Section>
      )}
      {mode === "worker" && (
        <Section title="작업자 배치">
          <PlacementForm
            role="worker"
            runtimes={board.runtimes}
            defaultRuntime={cfg.default_runtime}
            onSubmit={async (p) => {
              await api.createPlacement(board.project.id, p);
              setMsg({ ok: true, text: "배치했습니다. 배치는 실행이 아닙니다 — 작업을 할당하면 실행됩니다." });
              setMode(null);
              reload();
            }}
            onCancel={() => setMode(null)}
          />
        </Section>
      )}
      {editing && (
        <Section title={`배치 수정 · ${editing.name}`}>
          <PlacementForm
            role={editing.role}
            runtimes={board.runtimes}
            defaultRuntime={cfg.default_runtime}
            existing={editing}
            onSubmit={async (p) => {
              await api.updatePlacement(editing.id, p);
              setMode(null);
              reload();
            }}
            onCancel={() => setMode(null)}
          />
        </Section>
      )}
      <Section title={`배치 ${active.length}`}>
        <ul className="space-y-2">
          {active.map((p) => (
            <li key={p.id} className="flex flex-wrap items-center gap-2 rounded border border-slate-800 p-2 text-sm" data-placement={p.id}>
              <span className={`rounded px-1 text-[10px] ${p.role === "manager" ? "bg-sky-900/70 text-sky-200" : "bg-slate-700 text-slate-200"}`}>{p.role === "manager" ? "관리 AI" : p.generic ? "범용 작업자" : "작업자"}</span>
              <b className="text-slate-100">{p.name}</b>
              <span className="text-xs text-slate-400">
                {RUNTIME_NAME[p.runtime] ?? p.runtime}
                {p.model ? ` · ${p.model}` : ""} · {p.permission_mode} · {p.asset_id ? `보관함 정의 ${short(p.asset_id)}` : "직접 작성"}
              </span>
              <span className="text-xs text-slate-500">
                작업 {usedBy(p.id)} · 실행 중 {runningOf(p.id)}
              </span>
              <span className="ml-auto flex gap-1">
                <button type="button" className={btnSm} onClick={() => setMode({ edit: p.id })}>
                  수정
                </button>
                {p.role === "worker" && (
                  <button
                    type="button"
                    className={btnSm}
                    onClick={() =>
                      api
                        .retirePlacement(p.id)
                        .then(() => (setMsg({ ok: true, text: `${p.name} 배치를 해제했습니다 (이력 유지, 실행 중인 작업은 계속).` }), reload()))
                        .catch((e) => setMsg({ ok: false, text: errorText(e) }))
                    }
                  >
                    배치 해제
                  </button>
                )}
              </span>
              {p.role_description && <div className="w-full text-xs text-slate-400">{p.role_description}</div>}
            </li>
          ))}
          {active.length === 0 && <li className="text-xs text-slate-500">배치된 에이전트가 없습니다.</li>}
        </ul>
      </Section>
      {retired.length > 0 && (
        <Section title={`이전 배치 (교체·해제됨) ${retired.length}`}>
          <ul className="space-y-1 text-xs text-slate-500">
            {retired.map((p) => (
              <li key={p.id}>
                {p.role === "manager" ? "관리 AI" : "작업자"} {p.name} · 해제 {p.retired_at?.slice(0, 16)}
                {p.replaced_by ? ` · 교체 → ${board.placements.find((x) => x.id === p.replaced_by)?.name ?? short(p.replaced_by)}` : ""}
              </li>
            ))}
          </ul>
        </Section>
      )}
    </div>
  );
}

function SettingsView({ board, reload, onRemoved }: { board: Board; reload: () => void; onRemoved: () => void }) {
  const cfg = board.project.config;
  const [name, setName] = useState(board.project.name);
  const [description, setDescription] = useState(cfg.description);
  const [runtime, setRuntime] = useState(cfg.default_runtime);
  const [model, setModel] = useState(cfg.default_model ?? "");
  const [policy, setPolicy] = useState<Policy>(cfg.policy);
  const [msg, setMsg] = useState<{ ok: boolean; text: string } | null>(null);
  const [confirm, setConfirm] = useState(false);
  const set = <K extends keyof Policy>(k: K, v: Policy[K]) => setPolicy((p) => ({ ...p, [k]: v }));
  const num = (k: "max_concurrency" | "max_depth" | "max_retries" | "max_tasks_per_turn" | "max_auto_turns", label: string, hint?: string) => (
    <Field label={label} hint={hint}>
      <input type="number" className={input} value={policy[k]} min={0} onChange={(e) => set(k, Number(e.target.value))} name={k} />
    </Field>
  );
  const save = async () => {
    setMsg(null);
    try {
      await api.updateProject(board.project.id, { name, description, default_runtime: runtime, default_model: model, policy });
      setMsg({ ok: true, text: "저장했습니다." });
      reload();
    } catch (e) {
      setMsg({ ok: false, text: errorText(e) });
    }
  };
  return (
    <div className="flex flex-col gap-3">
      <Section title="프로젝트">
        <div className="grid grid-cols-1 gap-2 md:grid-cols-2">
          <Field label="이름">
            <input className={input} value={name} onChange={(e) => setName(e.target.value)} />
          </Field>
          <Field label="설명">
            <input className={input} value={description} onChange={(e) => setDescription(e.target.value)} />
          </Field>
          <Field label="기본 런타임">
            <select className={input} value={runtime} onChange={(e) => setRuntime(e.target.value as typeof runtime)}>
              {board.runtimes.map((r) => (
                <option key={r.id} value={r.id}>
                  {RUNTIME_NAME[r.id] ?? r.label}
                </option>
              ))}
            </select>
          </Field>
          <Field label="기본 모델">
            <input className={`${input} font-mono`} value={model} onChange={(e) => setModel(e.target.value)} />
          </Field>
        </div>
        <div className="mt-1 text-[11px] text-slate-500">
          저장소 연결: {cfg.repo_mode}
          {cfg.remote_url ? ` · ${cfg.remote_url}` : ""} {board.git_root ? `· ${board.git_root}` : "· Git 없음 (Git 탭에서 연결)"}
        </div>
      </Section>
      <Section title="자동 위임 정책">
        <div className="grid grid-cols-1 gap-2 md:grid-cols-3">
          <Field label="관리 AI 자동 위임">
            <select className={input} value={policy.auto_delegate} onChange={(e) => set("auto_delegate", e.target.value as Policy["auto_delegate"])} name="auto_delegate">
              <option value="auto">허용 범위 안에서 바로 실행</option>
              <option value="approve">작업마다 사용자 승인</option>
              <option value="off">끄기 (관리 AI는 작업을 만들 수 없음)</option>
            </select>
          </Field>
          {num("max_concurrency", "최대 동시 실행", "프로젝트 전체 작업 실행 수")}
          {num("max_depth", "최대 위임 깊이", "관리 AI 작업 = 1")}
          {num("max_retries", "관리 AI 재시도 한도 (작업당)", "사용자 재시도는 제한 없음")}
          {num("max_tasks_per_turn", "턴당 새 작업 수")}
          {num("max_auto_turns", "연속 자동 후속 턴", "넘으면 사용자 확인 대기")}
          <Field label="기본 격리">
            <select className={input} value={policy.default_isolation} onChange={(e) => set("default_isolation", e.target.value as Policy["default_isolation"])}>
              <option value="worktree">작업별 브랜치/worktree</option>
              <option value="shared">공유 폴더 (직렬)</option>
            </select>
          </Field>
          <Field label="상위 작업 취소 시 하위 작업">
            <select className={input} value={policy.child_cancel} onChange={(e) => set("child_cancel", e.target.value as Policy["child_cancel"])}>
              <option value="cancel">함께 취소</option>
              <option value="keep">유지</option>
            </select>
          </Field>
        </div>
        <div className="mt-2 flex flex-wrap gap-4 text-xs text-slate-300">
          <label>
            <input type="checkbox" checked={policy.allow_generic_worker} onChange={(e) => set("allow_generic_worker", e.target.checked)} /> 범용 작업자 허용
          </label>
          <label>
            <input type="checkbox" checked={policy.worker_commit} onChange={(e) => set("worker_commit", e.target.checked)} /> 작업자가 자기 작업 브랜치에 커밋 (push·merge 금지)
          </label>
          <label>
            <input type="checkbox" checked={policy.auto_followup} onChange={(e) => set("auto_followup", e.target.checked)} /> 결과 도착 시 관리 AI 후속 턴 자동 시작
          </label>
        </div>
        <div className="mt-2 grid grid-cols-1 gap-2 md:grid-cols-3">
          <Field label="프로젝트 예산 USD (런타임 보고 비용 기준, 비우면 없음)" hint="도달하면 새 실행을 시작하지 않습니다 (실행 중인 것은 끝까지). 비용을 보고하지 않는 실행은 0으로 계산하지 않고 따로 셉니다.">
            <input type="number" step="0.5" className={input} value={policy.budget_usd ?? ""} onChange={(e) => set("budget_usd", e.target.value ? Number(e.target.value) : null)} name="budget_usd" />
          </Field>
        </div>
      </Section>
      <UsageSection usage={cfg.usage} budget={cfg.policy.budget_usd} />
      <Msg m={msg} />
      <div className="flex gap-2">
        <button type="button" className={btnPrimary} onClick={save}>
          저장
        </button>
        {confirm ? (
          <button type="button" className="rounded-md bg-rose-700 px-3 py-1.5 text-sm text-white" onClick={() => api.unregisterProject(board.project.id).then(onRemoved).catch((e) => setMsg({ ok: false, text: errorText(e) }))}>
            등록 해제 확인 (실행 중지, 폴더·이력 유지)
          </button>
        ) : (
          <button type="button" className={btn} onClick={() => setConfirm(true)}>
            프로젝트 등록 해제…
          </button>
        )}
      </div>
    </div>
  );
}

/** The project's sessions, worktrees and event log (unchanged features). */
function SessionsView({ info, projects }: { info: ProjectInfo; projects: ProjectInfo[] }) {
  const { sessions, navigate } = useApp();
  const [events, setEvents] = useState<AgentDockEvent[]>([]);
  const mine = sessions.filter((s) => s.project_id === info.id);
  useEffect(() => {
    api.listEvents({ projectId: info.id, limit: 30 }).then(setEvents).catch(() => {});
  }, [info.id, mine.length]);
  return (
    <div className="flex flex-col gap-4">
      <WorktreePanel p={info} />
      <NewSessionForm projects={projects} defaultProjectId={info.id} />
      <div className="grid grid-cols-1 gap-3 lg:grid-cols-2">
        {mine.map((s) => (
          <SessionCard key={s.id} s={s} onOpen={() => navigate("sessions", s.id)} />
        ))}
      </div>
      <div>
        <div className="mb-1 flex items-center justify-between gap-2">
          <h3 className="text-sm font-semibold text-slate-300">최근 이벤트</h3>
          <LogActions projectId={info.id} label="프로젝트 로그" onDeleted={() => setEvents([])} />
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
    </div>
  );
}

const usd = (n: number) => "$" + n.toFixed(2);

function UsageSection({ usage, budget }: { usage: ProjectUsage | undefined; budget: number | null | undefined }) {
  const u = usage;
  if (!u) return null;
  const runs = u.manager_runs + u.worker_runs;
  return (
    <Section title="AI 사용량 (런타임이 보고한 값)">
      {runs === 0 ? (
        <div className="text-xs text-slate-500">아직 집계된 실행이 없습니다.</div>
      ) : (
        <div className="flex flex-col gap-1 text-xs text-slate-300" data-testid="project-usage">
          <div>
            보고 비용 <b>{usd(u.reported_cost_usd)}</b>
            {budget ? ` / 예산 ${usd(budget)}` : ""} · 입력 {u.input_tokens.toLocaleString()} · 출력 {u.output_tokens.toLocaleString()} 토큰
          </div>
          <div>
            관리 AI 턴 {u.manager_runs}회 ({usd(u.manager_cost_usd)}) · 작업자 실행 {u.worker_runs}회 ({usd(u.worker_cost_usd)})
          </div>
          {u.runs_without_cost > 0 && <div className="text-amber-300">비용을 보고하지 않은 실행 {u.runs_without_cost}회 — 실제 비용은 위 금액보다 클 수 있습니다 (예: Codex는 토큰만 보고).</div>}
          <div className="text-slate-500">집계 시작: {u.since ? formatTime(u.since) : "—"} (이전 실행은 포함되지 않음). AI 지원 사용량은 AI 지원 탭에 따로 표시됩니다.</div>
        </div>
      )}
    </Section>
  );
}
