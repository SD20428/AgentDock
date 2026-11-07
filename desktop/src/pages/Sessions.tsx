import { lazy, Suspense, useCallback, useEffect, useMemo, useState } from "react";
import { AiBadge } from "../components/AiBadge";
import { ProgressRing } from "../components/ProgressRing";
import { AgentTimeline, SubagentTree, TrainingPanel } from "../components/AgentViews";
import { LogActions } from "../components/LogActions";
import { ShellIcon } from "../components/ShellIcon";
import { ConfidenceTag, StateBadge } from "../components/StateBadge";
import { useNow } from "../hooks/useNow";
import { STATE_LABEL, formatBytes, formatDateTime, formatDuration, formatTime, sessionElapsed } from "../lib/status";
import { api, errorText } from "../services/api";
import { useApp } from "../stores/AppStore";
import {
  ALL_FILTER,
  CATEGORIES,
  CATEGORY_LABEL,
  STATUS_FILTER_LABEL,
  categoryCounts,
  categoryOf,
  filterForSelection,
  PERIOD_LABEL,
  type FilterContext,
  type PeriodFilter,
  filterSessions,
  selectionAfterFilter,
  type SessionFilter,
  type StatusFilter,
} from "../lib/sessionFilter";
import type { AgentDockEvent, EventEvidence, HookStatus, ProjectInfo, SessionCategory, SessionNotes, SessionSnapshot, TransitionRecord } from "../types";
import { ATTENTION_LABEL, ATTENTION_ORDER, attentionOf, lastSignal, replyMode, type AttentionKind } from "../lib/attention";
import { ResultReview } from "../components/ResultReview";
import { SessionNotesPanel } from "../components/SessionNotesPanel";

export const ATTENTION_TONE: Record<AttentionKind, string> = {
  approval: "rounded bg-amber-500/20 px-1.5 py-0.5 text-xs text-amber-200",
  input: "rounded bg-sky-500/20 px-1.5 py-0.5 text-xs text-sky-200",
  failed: "rounded bg-rose-500/20 px-1.5 py-0.5 text-xs text-rose-200",
  check: "rounded bg-slate-500/25 px-1.5 py-0.5 text-xs text-slate-200",
};

/** Stall threshold from the existing notification settings (default 15 min). */
function useStallSettings(): { settings: number } {
  const [secs, setSecs] = useState(900);
  useEffect(() => {
    api
      .getSettings()
      .then((st) => setSecs(st.notifications?.stall_after_secs ?? 900))
      .catch(() => {});
  }, []);
  return { settings: secs };
}

// xterm.js is only loaded when a terminal panel is opened.
const TerminalView = lazy(() => import("../components/TerminalView").then((m) => ({ default: m.TerminalView })));

export function Sessions() {
  const { sessions, selectedSessionId, navigate, supervisor } = useApp();
  const [filter, setFilter] = useState<SessionFilter>(ALL_FILTER);
  const [projects, setProjects] = useState<ProjectInfo[]>([]);
  const [notes, setNotes] = useState<Record<string, SessionNotes>>({});
  const [notesError, setNotesError] = useState<string | null>(null);
  const { settings: stallSecs } = useStallSettings();
  const now = useNow(5000);
  useEffect(() => {
    api.listProjects().then(setProjects).catch(() => {});
    api
      .listSessionNotes()
      .then(setNotes)
      .catch((e) => setNotesError(`메모를 불러오지 못했습니다 (메모 검색·보관 필터 제외): ${errorText(e)}`));
  }, []);
  const ctx: FilterContext = useMemo(() => ({ notes, now, stallSecs }), [notes, now, stallSecs]);

  // A session selected from elsewhere (dashboard, training, notification…)
  // must never be hidden by the filter: reset a filter that hides it.
  useEffect(() => {
    setFilter((f) => filterForSelection(sessions, f, selectedSessionId, ctx));
    // Only when the selection changes, not on every snapshot update.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [selectedSessionId]);

  const visible = useMemo(() => filterSessions(sessions, filter, ctx), [sessions, filter, ctx]);
  const counts = useMemo(() => categoryCounts(sessions, filter, ctx), [sessions, filter, ctx]);
  const attentionCounts = useMemo(() => {
    const base = filterSessions(sessions, { ...filter, attention: false }, ctx);
    const out: Record<AttentionKind, number> = { approval: 0, input: 0, failed: 0, check: 0 };
    for (const x of base) {
      const a = attentionOf(x, now, stallSecs);
      if (a) out[a.kind]++;
    }
    return out;
  }, [sessions, filter, ctx, now, stallSecs]);
  const attentionTotal = ATTENTION_ORDER.reduce((n, k) => n + attentionCounts[k], 0);
  const selected = sessions.find((s) => s.id === selectedSessionId) ?? null;

  // The user changed the filter: keep the selection if visible, else pick the first visible one.
  const changeFilter = (patch: Partial<SessionFilter>) => {
    const next = { ...filter, ...patch };
    setFilter(next);
    const id = selectionAfterFilter(filterSessions(sessions, next, ctx), selectedSessionId);
    if (id !== selectedSessionId) navigate("sessions", id);
  };
  const filtered = JSON.stringify(filter) !== JSON.stringify(ALL_FILTER);

  const tabs: Array<SessionCategory | "all"> = ["all", ...CATEGORIES];
  const emptyText =
    sessions.length === 0
      ? "세션이 없습니다. Dashboard에서 새 세션을 시작하세요."
      : filter.attention
        ? "확인이 필요한 세션이 없습니다."
        : `조건에 맞는 세션이 없습니다${filter.category !== "all" ? ` (${CATEGORY_LABEL[filter.category]})` : ""}. 필터를 바꾸거나 초기화하세요.`;
  const sel = "rounded-md border border-slate-700 bg-slate-950 px-2 py-1 text-sm text-slate-200";

  return (
    <div className="flex h-full min-h-0 flex-col gap-3">
      {supervisor && !supervisor.connected && (
        <div className="rounded border border-rose-800/60 bg-rose-950/40 px-3 py-1.5 text-xs text-rose-200" data-disconnected>
          Supervisor 연결 끊김 — 아래 상태는 마지막으로 받은 값이며 지금은 갱신되지 않습니다. 세션은 Supervisor에서 계속 수집되고, 재연결하면 다시 불러옵니다.
          {supervisor.error ? ` (${supervisor.error})` : ""}
        </div>
      )}
      <div className="flex flex-wrap items-center gap-2" data-session-filters>
        <div className="flex flex-wrap gap-1" role="tablist">
          {tabs.map((c) => (
            <button
              key={c}
              type="button"
              role="tab"
              aria-selected={filter.category === c}
              data-category-tab={c}
              onClick={() => changeFilter({ category: c })}
              className={`rounded-md px-2.5 py-1 text-sm ${filter.category === c ? "bg-slate-700 text-white" : "text-slate-400 hover:bg-slate-900"}`}
            >
              {c === "all" ? "전체" : CATEGORY_LABEL[c]} <span className="text-xs text-slate-500">{counts[c]}</span>
            </button>
          ))}
        </div>
        <button
          type="button"
          data-attention-filter
          aria-pressed={filter.attention}
          onClick={() => changeFilter({ attention: !filter.attention })}
          className={`rounded-md border px-2.5 py-1 text-sm ${filter.attention ? "border-amber-500 bg-amber-500/15 text-amber-200" : "border-slate-700 text-slate-300 hover:bg-slate-900"}`}
          title="승인 대기 · 입력 대기 · 실패 · 상태 확인 필요"
        >
          확인 필요 {attentionTotal}
          {attentionTotal > 0 && (
            <span className="ml-1 text-xs text-slate-400">
              ({ATTENTION_ORDER.filter((k) => attentionCounts[k] > 0)
                .map((k) => `${ATTENTION_LABEL[k]} ${attentionCounts[k]}`)
                .join(" · ")})
            </span>
          )}
        </button>
      </div>
      <div className="flex flex-wrap items-center gap-2">
        <input
          className={`${sel} w-64`}
          value={filter.text}
          onChange={(e) => changeFilter({ text: e.target.value })}
          placeholder="검색: 이름·명령·폴더·활동·메모·#태그"
          data-session-search
        />
        <select className={sel} value={filter.status} onChange={(e) => changeFilter({ status: e.target.value as StatusFilter })} data-status-filter>
          {(Object.keys(STATUS_FILTER_LABEL) as StatusFilter[]).map((k) => (
            <option key={k} value={k}>
              {STATUS_FILTER_LABEL[k]}
            </option>
          ))}
        </select>
        <select className={sel} value={filter.project} onChange={(e) => changeFilter({ project: e.target.value })} data-project-filter>
          <option value="">모든 프로젝트</option>
          <option value="none">프로젝트 없음</option>
          {projects.map((p) => (
            <option key={p.id} value={p.id}>
              {p.name}
            </option>
          ))}
        </select>
        <select className={sel} value={filter.period} onChange={(e) => changeFilter({ period: e.target.value as PeriodFilter })} data-period-filter>
          {(Object.keys(PERIOD_LABEL) as PeriodFilter[]).map((k) => (
            <option key={k} value={k}>
              {PERIOD_LABEL[k]}
            </option>
          ))}
        </select>
        <label className="flex items-center gap-1 text-xs text-slate-400">
          <input type="checkbox" checked={filter.archived} onChange={(e) => changeFilter({ archived: e.target.checked })} data-show-archived />
          보관된 세션 포함
        </label>
        {filtered && (
          <button type="button" className="text-xs text-slate-400 hover:underline" onClick={() => changeFilter(ALL_FILTER)}>
            초기화
          </button>
        )}
        <span className="ml-auto text-[11px] text-slate-500" title="실행 중인 세션 + 저장된 최근 세션 최대 500개">
          검색 범위: 현재 세션 + 저장된 최근 500개 세션
        </span>
      </div>
      {notesError && <div className="text-xs text-amber-300">{notesError}</div>}
      {filter.category === "ai" && <HooksBanner />}
      <div className="flex min-h-0 flex-1 gap-4">
        <aside className="flex w-80 shrink-0 flex-col gap-1.5 overflow-y-auto pr-1" data-session-list>
          {visible.length === 0 && <div className="text-sm text-slate-500" data-session-empty>{emptyText}</div>}
          {visible.map((s) => {
            const a = attentionOf(s, now, stallSecs);
            const preview = a?.reason && a.kind !== "check" ? s.last_activity ?? a.reason : s.last_activity;
            const last = lastSignal(s);
            return (
              <button
                key={s.id}
                type="button"
                data-session-item={s.id}
                onClick={() => navigate("sessions", s.id)}
                className={`flex items-start gap-2.5 rounded-lg border px-2.5 py-2 text-left transition ${
                  s.id === selectedSessionId ? "border-sky-600 bg-slate-800" : "border-transparent hover:bg-slate-900"
                }`}
              >
                <ProgressRing session={s} size={28} />
                <div className="min-w-0 flex-1">
                  <div className="flex items-center gap-1.5">
                    <ShellIcon shell={s.shell} agent={s.agent} />
                    <span className="truncate text-sm text-slate-200">{s.name}</span>
                    {notes[s.id]?.archived && <span className="shrink-0 text-[10px] text-slate-500">보관됨</span>}
                  </div>
                  <div className="text-[11px] text-slate-500">
                    {CATEGORY_LABEL[categoryOf(s)]} · {STATE_LABEL[s.state]} · {formatTime(s.created_at)}
                  </div>
                  {a && (
                    <div className="mt-0.5 flex items-center gap-1.5 text-[11px]" data-attention-item={a.kind}>
                      <span className={ATTENTION_TONE[a.kind]}>{a.label}</span>
                      <span className="truncate text-slate-400" title={a.reason}>
                        {a.kind === "check" ? a.reason : preview ?? a.reason}
                      </span>
                    </div>
                  )}
                  {!a && s.last_activity && <div className="truncate text-[11px] text-slate-400">{s.last_activity}</div>}
                  {(a || filter.attention) && (
                    <div className="text-[10px] text-slate-500">
                      발생 {a?.at ? formatTime(a.at) : "미수집"} · 마지막 수신 {last ? formatTime(last) : "미수집"}
                    </div>
                  )}
                </div>
              </button>
            );
          })}
        </aside>
        <div className="min-w-0 flex-1">
          {selected ? (
            <SessionDetail key={selected.id} s={selected} onNotes={(id, n) => setNotes((m) => ({ ...m, [id]: n }))} />
          ) : (
            <div className="pt-10 text-center text-sm text-slate-500">왼쪽에서 세션을 선택하세요.</div>
          )}
        </div>
      </div>
    </div>
  );
}

/** Claude Code hook / Codex collection state (how AI runs are observed). */
function HooksBanner() {
  const { navigate } = useApp();
  const [hooks, setHooks] = useState<HookStatus | null>(null);
  useEffect(() => {
    api.claudeHooksStatus().then(setHooks).catch(() => {});
  }, []);
  const ok = hooks && hooks.installed_events.length > 0 && !hooks.outdated;
  return (
    <div className="flex flex-wrap items-center gap-3 rounded-lg border border-slate-800 bg-slate-900/60 px-3 py-2 text-xs" data-hooks-state={ok ? "installed" : "missing"}>
      <span className="font-medium text-slate-200">Claude Code Hooks</span>
      {hooks?.error ? (
        <span className="text-rose-300">{hooks.error}</span>
      ) : ok ? (
        <span className="text-emerald-300">연결됨 ({hooks.installed_events.length}개 이벤트)</span>
      ) : (
        <span className="text-amber-300">{hooks?.outdated ? "실행 파일 경로가 바뀌어 다시 설치가 필요합니다" : "설치되지 않음"}</span>
      )}
      <span className="text-slate-500">Codex는 모드 "Codex — codex exec --json"으로 실행하면 이벤트로 수집합니다. 이벤트 없이 서브에이전트를 추정하지 않습니다.</span>
      <button type="button" onClick={() => navigate("settings")} className="ml-auto rounded border border-slate-700 px-2 py-0.5 text-slate-300 hover:bg-slate-800">
        연동 설정
      </button>
    </div>
  );
}

/** AI identity: shown from evidence; the user can correct it or detect again. Display only. */
function AiControl({ s }: { s: SessionSnapshot }) {
  const { upsertSession } = useApp();
  const [error, setError] = useState<string | null>(null);
  const run = async (runtime: string | null, retry: boolean) => {
    setError(null);
    try {
      upsertSession(await api.setAiIdentity(s.id, runtime, retry));
    } catch (e) {
      setError(errorText(e));
    }
  };
  return (
    <span className="inline-flex flex-wrap items-center gap-1.5 text-xs">
      {s.ai ? <AiBadge s={s} /> : <span className="text-slate-500">AI 근거 없음</span>}
      {s.ai?.detail && <span className="text-slate-500">{s.ai.detail}</span>}
      <select
        className="rounded border border-slate-700 bg-slate-950 px-1.5 py-0.5 text-xs text-slate-200"
        value=""
        onChange={(e) => {
          const v = e.target.value;
          if (v === "retry") run(null, true);
          else if (v === "none") run(null, false);
          else if (v) run(v, false);
        }}
        title="표시 정정용입니다. 실행·제어 권한은 바뀌지 않습니다."
        data-ai-select
      >
        <option value="">정정…</option>
        <option value="claude_code">Claude Code로 지정</option>
        <option value="codex">Codex로 지정</option>
        <option value="none">종류 미확인으로 지정</option>
        <option value="retry">자동 감지 다시 시도</option>
      </select>
      {error && <span className="text-rose-300">{error}</span>}
    </span>
  );
}

/** Category selector: metadata only, never restarts or changes the process. */
function CategoryControl({ s }: { s: SessionSnapshot }) {
  const { upsertSession } = useApp();
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const change = async (value: string) => {
    setBusy(true);
    setError(null);
    try {
      upsertSession(await api.setSessionCategory(s.id, value === "auto" ? null : (value as SessionCategory)));
    } catch (e) {
      setError(errorText(e));
    } finally {
      setBusy(false);
    }
  };
  return (
    <span className="inline-flex items-center gap-1.5">
      <select
        className="rounded border border-slate-700 bg-slate-950 px-1.5 py-0.5 text-xs text-slate-200"
        value={s.category_source === "user" ? categoryOf(s) : "auto"}
        disabled={busy}
        onChange={(e) => change(e.target.value)}
        data-category-select
        title="범주 변경은 표시·관리용입니다. 실행 중인 프로세스·명령·어댑터는 바뀌지 않습니다."
      >
        <option value="auto">{s.category_source === "user" ? "자동으로 되돌리기 (근거로 다시 판단)" : `자동: ${CATEGORY_LABEL[categoryOf(s)]}`}</option>
        {CATEGORIES.map((c) => (
          <option key={c} value={c}>
            {CATEGORY_LABEL[c]} (직접 지정)
          </option>
        ))}
      </select>
      {error && <span className="text-rose-300">{error}</span>}
    </span>
  );
}

function SessionDetail({ s, onNotes }: { s: SessionSnapshot; onNotes: (id: string, n: SessionNotes) => void }) {
  const { resource, dropSession, navigate, upsertSession } = useApp();
  const now = useNow(1000);
  const observed = s.kind === "observed";
  const [showTerminal, setShowTerminal] = useState(!observed && !s.agent);
  // With the terminal open the details are collapsed so the terminal gets the height.
  const [showInfo, setShowInfo] = useState(observed || !!s.agent);
  const [restarting, setRestarting] = useState(false);
  const [tab, setTab] = useState<"info" | "notes" | "review">("info");
  const [evidence, setEvidence] = useState<EventEvidence | null>(null);
  const [evidenceError, setEvidenceError] = useState<string | null>(null);
  const showEvidence = async (id: string) => {
    setEvidenceError(null);
    try {
      const [e] = await api.eventEvidence([id]);
      if (e) setEvidence(e);
      else setEvidenceError("근거 이벤트가 저장소에 없습니다 (삭제되었거나 보존 기간이 지남)");
    } catch (err) {
      setEvidenceError(errorText(err));
    }
  };
  const { settings } = useStallSettings();
  const attention = attentionOf(s, now, settings);
  const reply = replyMode(s);
  const [events, setEvents] = useState<AgentDockEvent[]>([]);
  const [transitions, setTransitions] = useState<TransitionRecord[]>([]);
  const [error, setError] = useState<string | null>(null);
  const usage = resource?.sessions.find((u) => u.session_id === s.id);

  const reload = useCallback(() => {
    api.listEvents({ sessionId: s.id, limit: 100 }).then(setEvents).catch(() => {});
    api.listTransitions(s.id).then(setTransitions).catch(() => {});
  }, [s.id]);
  useEffect(reload, [reload, s.state, s.live, s.last_event_at]);

  // Safe stop (PRD Phase 5): an agent session working in a Git folder with
  // uncommitted changes needs a second click. Stopping never touches files.
  const [stopWarning, setStopWarning] = useState<number | null>(null);
  useEffect(() => setStopWarning(null), [s.id]);
  const stop = async () => {
    setError(null);
    if (stopWarning === null && s.agent && s.cwd) {
      const pending = await api.gitChanges(s.cwd, 0).then((c) => c.total).catch(() => 0);
      if (pending > 0) {
        setStopWarning(pending);
        return;
      }
    }
    setStopWarning(null);
    try {
      await api.stopSession(s.id);
    } catch (e) {
      setError(errorText(e));
    }
  };
  const restart = async () => {
    setError(null);
    setRestarting(true);
    try {
      const n = await api.restartSession(s.id);
      upsertSession(n);
      navigate("sessions", n.id);
    } catch (e) {
      setError(errorText(e));
    } finally {
      setRestarting(false);
    }
  };
  const remove = async () => {
    setError(null);
    try {
      await api.removeSession(s.id);
      dropSession(s.id);
      navigate("sessions", null);
    } catch (e) {
      setError(errorText(e));
    }
  };

  const info: Array<[string, React.ReactNode]> = [
    ["범주", <CategoryControl s={s} />],
    ["AI", <AiControl s={s} />],
    ["유형", s.kind === "managed" ? "Managed Session (입출력 관리)" : "Observed Session (읽기 전용)"],
    ["터미널", s.shell_label],
    ["명령", s.command ? <code className="break-all text-slate-200">{s.command}</code> : "대화형 셸"],
    ["작업 폴더", s.cwd ?? "—"],
    ["모니터링", observed ? `이벤트 (${s.adapter ?? "external"})` : `${s.io_mode === "pipe" ? "파이프" : "PTY"}${s.adapter ? ` + ${s.adapter}` : ""}${s.adapter_errors ? ` · 파싱 오류 ${s.adapter_errors}줄` : ""}`],
    ["PID", s.pid ?? "—"],
    ["시작", formatDateTime(s.started_at ?? s.created_at)],
    ["마지막 이벤트 (발생)", s.last_event_at ? formatDateTime(s.last_event_at) : "미수집"],
    ["마지막 수신", s.last_received_at ? formatDateTime(s.last_received_at) : observed ? "미수집" : "— (이벤트 없음)"],
    ["마지막 출력", s.last_output_at ? formatDateTime(s.last_output_at) : observed ? "해당 없음 (관찰 전용)" : "없음"],
    ["종료", formatDateTime(s.ended_at)],
    ["실행 시간", formatDuration(sessionElapsed(s, now))],
    ["종료 코드", s.exit_code ?? "—"],
    ["수집한 출력", formatBytes(s.output_bytes)],
    ["CPU (프로세스 트리)", usage ? `${usage.cpu_percent.toFixed(1)}% · ${usage.process_count}개 프로세스` : s.live ? "측정 중…" : "—"],
    ["메모리 (프로세스 트리)", usage ? formatBytes(usage.memory_bytes) : "—"],
  ];

  return (
    <div className="flex h-full min-h-0 flex-col gap-4" data-session-detail={s.id}>
      <header className="flex items-center gap-4 rounded-xl border border-slate-800 bg-slate-900 p-4">
        <ProgressRing session={s} size={56} />
        <div className="min-w-0 flex-1">
          <div className="flex items-center gap-2">
            <ShellIcon shell={s.shell} agent={s.agent} />
            <h2 className="truncate text-lg font-semibold text-slate-100">{s.name}</h2>
          </div>
          <div className="mt-1 flex flex-wrap items-center gap-2 text-sm text-slate-400">
            <StateBadge state={s.state} />
            <ConfidenceTag confidence={s.confidence} />
            <span className="truncate">{s.state_reason}</span>
          </div>
          {s.error && <div className="mt-1 text-sm text-rose-300">{s.error}</div>}
          {attention && (
            <div className="mt-1 text-sm" data-attention={attention.kind}>
              <span className={ATTENTION_TONE[attention.kind]}>{attention.label}</span>
              <span className="ml-2 text-slate-400">{attention.reason}</span>
              {(attention.kind === "approval" || attention.kind === "input") && <span className="ml-2 text-xs text-slate-500">· {reply.text}</span>}
            </div>
          )}
          {stopWarning !== null && s.live && (
            <div className="mt-1 text-sm text-amber-300" data-stop-warning>
              ⚠ 작업 폴더에 커밋되지 않은 변경 {stopWarning}개가 있습니다. 중지해도 파일은 그대로 남지만, 에이전트가 작업 도중 멈출 수 있습니다.{" "}
              <button type="button" className="underline" onClick={() => setStopWarning(null)}>
                취소
              </button>
            </div>
          )}
        </div>
        <div className="flex shrink-0 gap-2">
          <button
            type="button"
            data-action="toggle-info"
            onClick={() => setShowInfo((v) => !v)}
            className="rounded-md border border-slate-700 px-3 py-1.5 text-sm text-slate-200 hover:bg-slate-800"
          >
            {showInfo ? "세부 정보 접기" : "세부 정보"}
          </button>
          {!observed && (
            <button
              type="button"
              data-action="toggle-terminal"
              onClick={() => setShowTerminal((v) => !v)}
              className="rounded-md border border-slate-700 px-3 py-1.5 text-sm text-slate-200 hover:bg-slate-800"
            >
              {showTerminal ? "터미널 숨기기" : "터미널 표시"}
            </button>
          )}
          {s.live && !observed ? (
            <button type="button" data-action="stop" onClick={stop} className="rounded-md bg-rose-700 px-3 py-1.5 text-sm text-white hover:bg-rose-600">
              {stopWarning !== null ? "그래도 중지" : "중지"}
            </button>
          ) : (
            <button type="button" data-action="remove" onClick={remove} className="rounded-md border border-slate-700 px-3 py-1.5 text-sm text-slate-400 hover:bg-slate-800">
              목록에서 제거
            </button>
          )}
        </div>
      </header>
      {error && <div className="rounded bg-rose-950/60 px-3 py-1.5 text-sm text-rose-300">{error}</div>}

      <div className={`grid min-h-0 flex-1 gap-4 ${showInfo ? (showTerminal ? "grid-rows-[minmax(0,auto)_minmax(320px,1fr)]" : "grid-rows-[auto_1fr]") : "grid-rows-[minmax(0,1fr)]"}`}>
        {showInfo && (
          <div className="flex min-h-0 flex-col rounded-xl border border-slate-800 bg-slate-900" data-detail-tabs>
            <div className="flex shrink-0 gap-1 border-b border-slate-800 px-3 pt-2" role="tablist">
              {(
                [
                  ["info", "세부 정보·근거"],
                  ["notes", "메모"],
                  ["review", "결과 검토"],
                ] as const
              ).map(([k, label]) => (
                <button
                  key={k}
                  type="button"
                  role="tab"
                  aria-selected={tab === k}
                  data-detail-tab={k}
                  onClick={() => setTab(k)}
                  className={`rounded-t-md px-3 py-1.5 text-sm ${tab === k ? "bg-slate-800 text-white" : "text-slate-400 hover:text-slate-200"}`}
                >
                  {label}
                </button>
              ))}
            </div>
            <div className={`min-h-0 overflow-y-auto p-4 ${showTerminal ? "max-h-[45vh]" : ""}`}>
              {tab === "notes" && <SessionNotesPanel sessionId={s.id} onSaved={(n) => onNotes(s.id, n)} />}
              {tab === "review" && <ResultReview s={s} />}
              {tab === "info" && (
                <div className="grid grid-cols-1 gap-4 xl:grid-cols-[minmax(0,1fr)_minmax(0,1fr)]">
                  <dl className="grid grid-cols-[auto_1fr] content-start gap-x-4 gap-y-1.5 text-sm">
                    {info.map(([k, v]) => (
                      <div key={k} className="contents">
                        <dt className="text-slate-500">{k}</dt>
                        <dd className="min-w-0 truncate tabular-nums text-slate-300">{v}</dd>
                      </div>
                    ))}
                  </dl>
                  <div className="flex min-w-0 flex-col">
                    <h3 className="mb-1 text-sm font-semibold text-slate-300">상태 변경과 근거</h3>
                    <div className="mb-1 text-[11px] text-slate-500">항목을 누르면 상태를 바꾼 근거 이벤트(출처·발생 시각·수신 시각)를 봅니다. 근거 이벤트가 없는 변경은 시간 경과 등으로 추론된 것입니다.</div>
                    <ol className="max-h-48 space-y-1 overflow-y-auto text-xs" data-timeline>
                      {transitions.map((t, i) => (
                        <li key={i}>
                          <button
                            type="button"
                            disabled={!t.event_id}
                            onClick={() => t.event_id && showEvidence(t.event_id)}
                            className={`flex w-full items-baseline gap-2 text-left ${t.event_id ? "hover:bg-slate-800" : "cursor-default"} ${evidence?.event.event_id === t.event_id && t.event_id ? "bg-slate-800" : ""}`}
                          >
                            <span className="shrink-0 tabular-nums text-slate-500">{formatTime(t.at)}</span>
                            <span className="text-slate-300">
                              {STATE_LABEL[t.from_state]} → <b className="text-slate-100">{STATE_LABEL[t.to_state]}</b>
                            </span>
                            <ConfidenceTag confidence={t.confidence} />
                            <span className="truncate text-slate-500">{t.reason}</span>
                            {!t.event_id && <span className="shrink-0 text-slate-600">근거 이벤트 없음</span>}
                          </button>
                        </li>
                      ))}
                    </ol>
                    {evidenceError && <div className="mt-1 text-xs text-rose-300">{evidenceError}</div>}
                    {evidence && (
                      <div className="mt-2 rounded border border-slate-800 bg-slate-950 p-2 text-[11px]" data-evidence>
                        <div className="grid grid-cols-[auto_1fr] gap-x-3 text-slate-400">
                          <span>이벤트</span>
                          <span className="font-mono text-slate-200">{evidence.event.event_type}</span>
                          <span>출처</span>
                          <span className="text-slate-200">{evidence.event.source} · 신뢰도 {evidence.event.confidence}</span>
                          <span>발생 시각</span>
                          <span className="text-slate-200">{formatDateTime(evidence.event.timestamp)} (이벤트가 보고한 시각)</span>
                          <span>수신 시각</span>
                          <span className="text-slate-200">{formatDateTime(evidence.received_at)} (AgentDock이 받은 시각)</span>
                        </div>
                        <pre className="mt-1 max-h-32 overflow-auto whitespace-pre-wrap font-mono text-slate-300 select-text">{JSON.stringify(evidence.event.payload, null, 2)}</pre>
                      </div>
                    )}
                    <div className="mb-1 mt-3 flex items-center justify-between gap-2">
                      <h3 className="text-sm font-semibold text-slate-300">최근 이벤트 ({events.length}, 최대 100개 표시)</h3>
                      <LogActions sessionId={s.id} label="세션 로그" onDeleted={reload} />
                    </div>
                    <ol className="max-h-32 space-y-1 overflow-y-auto font-mono text-[11px] text-slate-400">
                      {events.map((e) => (
                        <li key={e.event_id} className="truncate" title={JSON.stringify(e.payload)}>
                          {formatTime(e.timestamp)} [{e.source}] {e.event_type} {JSON.stringify(e.payload)}
                        </li>
                      ))}
                    </ol>
                  </div>
                </div>
              )}
            </div>
          </div>
        )}
        {showTerminal && !observed ? (
          <Suspense fallback={<div className="text-sm text-slate-500">터미널 로딩 중…</div>}>
            <TerminalView session={s} onRestart={restart} restarting={restarting} />
          </Suspense>
        ) : observed || s.agent ? (
          <div className="flex min-h-0 flex-col gap-3 overflow-y-auto rounded-xl border border-slate-800 bg-slate-900 p-4" data-agent-panel>
            {observed && <div className="text-xs text-amber-300/90">Observed Session — 외부 프로그램을 이벤트로만 관찰합니다. 터미널 출력·입력은 제공되지 않습니다 (읽기 전용).</div>}
            {s.training && <TrainingPanel s={s} />}
            {s.agent !== "training" && (
              <>
                <h3 className="text-sm font-semibold text-slate-300">서브에이전트</h3>
                <SubagentTree s={s} />
                <h3 className="text-sm font-semibold text-slate-300">에이전트 활동</h3>
                <AgentTimeline s={s} />
              </>
            )}
          </div>
        ) : (
          <div className="rounded-xl border border-dashed border-slate-800 p-4 text-sm text-slate-500" data-terminal-hidden>
            터미널 화면이 숨겨져 있습니다. 프로세스와 출력 수집은 계속 진행되며 상태는 위에서 실시간으로 갱신됩니다.
          </div>
        )}
      </div>
    </div>
  );
}
