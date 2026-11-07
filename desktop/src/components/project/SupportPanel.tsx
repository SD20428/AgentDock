import { useEffect, useMemo, useRef, useState } from "react";
import { formatTime } from "../../lib/status";
import { api, errorText } from "../../services/api";
import type { Board, Diagnosis, DiagnosisStatus, EvidenceRef, SupportAction, SupportConfig, SupportRun, SupportState } from "../../types";
import { btn, btnPrimary, btnSm, Field, input, Msg, Pre, RUNTIME_NAME, Section, short } from "./ui";

export const DIAG_LABEL: Record<DiagnosisStatus, string> = {
  new: "신규",
  analyzing: "분석 중",
  answered: "답변됨",
  proposed: "조치 제안됨",
  acting: "조치 중",
  resolved: "해결",
  on_hold: "보류",
  analysis_failed: "분석 실패",
};

const DIAG_TONE: Record<DiagnosisStatus, string> = {
  new: "border-amber-600 text-amber-200",
  analyzing: "border-sky-500 text-sky-200",
  answered: "border-slate-500 text-slate-200",
  proposed: "border-amber-500 text-amber-100",
  acting: "border-sky-600 text-sky-100",
  resolved: "border-emerald-700 text-emerald-300",
  on_hold: "border-slate-600 text-slate-400",
  analysis_failed: "border-rose-700 text-rose-300",
};

/** Diagnoses that still want the user's attention (attention list / tree). */
export const openDiagnosis = (d: Diagnosis) => ["new", "proposed", "acting", "analysis_failed"].includes(d.status);

const ACTION_LABEL: Record<string, string> = {
  recheck: "재점검 (읽기 전용)",
  forward_to_manager: "관리 AI에 진단 전달",
  retry_task: "작업 재시도 (새 실행 시도)",
  cancel_task: "작업 취소",
  stop_manager: "관리 AI 턴 중지",
  requeue_inbox: "멈춘 전달 다시 보내기",
};

const ACTION_STATUS: Record<string, string> = {
  proposed: "승인 대기",
  on_hold: "보류",
  rejected: "거절됨",
  executing: "실행 중",
  executed: "조치 완료",
  failed: "실행 실패",
  stale: "실행 안 함 (상태 변경)",
};

const CHECK_LABEL: Record<string, string> = {
  pending: "해결 확인 필요",
  resolved: "해결 확인됨",
  not_resolved: "해결 안 됨",
  delivered: "전달 확인됨",
  unverifiable: "확인 불가",
};

const REF_KIND: Record<string, string> = { project: "프로젝트", task: "작업", run: "실행", session: "세션", event: "이벤트", log: "출력", environment: "환경" };

function DiagPill({ status }: { status: DiagnosisStatus }) {
  return (
    <span className={`shrink-0 rounded border px-1.5 py-px text-[10px] ${DIAG_TONE[status] ?? ""}`} data-diag-status={status}>
      진단 {DIAG_LABEL[status] ?? status}
    </span>
  );
}

function RefChip({ r, onOpen, projectName }: { r: EvidenceRef; onOpen: (r: EvidenceRef) => void; projectName: (id: string | null) => string }) {
  const gone = r.available === false;
  return (
    <button
      type="button"
      onClick={() => onOpen(r)}
      title={gone ? "원본이 보존되지 않아 근거를 다시 열 수 없습니다" : `${REF_KIND[r.kind] ?? r.kind} ${r.id}`}
      className={`rounded border px-1.5 text-[10px] ${gone ? "border-slate-800 text-slate-600 line-through" : "border-slate-600 text-slate-300 hover:bg-slate-800"}`}
      data-ref-kind={r.kind}
    >
      {REF_KIND[r.kind] ?? r.kind}: {r.label || short(r.id)}
      {r.project_id && <span className="text-slate-500"> · {projectName(r.project_id)}</span>}
    </button>
  );
}

function ConfigEditor({ state, board, onSaved }: { state: SupportState; board: Board; onSaved: () => void }) {
  const [c, setC] = useState<SupportConfig>(state.config);
  const [busy, setBusy] = useState(false);
  const [msg, setMsg] = useState<{ ok: boolean; text: string } | null>(null);
  useEffect(() => setC(state.config), [state.config]);
  const pid = board.project.id;
  const num = (k: keyof SupportConfig) => (e: React.ChangeEvent<HTMLInputElement>) => setC({ ...c, [k]: Number(e.target.value) });
  const toggleIn = <T extends string>(list: T[], v: T) => (list.includes(v) ? list.filter((x) => x !== v) : [...list, v]);
  const save = async () => {
    setBusy(true);
    setMsg(null);
    try {
      await api.supportSetConfig(c);
      setMsg({ ok: true, text: "저장했습니다 (모든 프로젝트에 적용)" });
      onSaved();
    } catch (e) {
      setMsg({ ok: false, text: errorText(e) });
    } finally {
      setBusy(false);
    }
  };
  const test = async () => {
    setBusy(true);
    setMsg(null);
    try {
      const r = await api.supportTest(c);
      setMsg({ ok: r.status !== "failed", text: r.status === "failed" ? `연결 테스트 실패: ${r.status_reason}` : "연결 테스트를 시작했습니다 — 결과는 위 상태에 표시됩니다" });
      onSaved();
    } catch (e) {
      setMsg({ ok: false, text: errorText(e) });
    } finally {
      setBusy(false);
    }
  };
  return (
    <div className="flex flex-col gap-2 text-xs" data-testid="support-config">
      <label className="flex items-center gap-2 text-sm text-slate-200">
        <input type="checkbox" checked={c.enabled} onChange={(e) => setC({ ...c, enabled: e.target.checked })} name="support-enabled" /> AI 지원 사용
      </label>
      <div className="grid grid-cols-1 gap-2 md:grid-cols-3">
        <Field label="런타임">
          <select className={input} value={c.runtime} onChange={(e) => setC({ ...c, runtime: e.target.value })}>
            {board.runtimes.map((r) => (
              <option key={r.id} value={r.id}>
                {r.label} {r.available ? "" : "(없음)"}
              </option>
            ))}
          </select>
        </Field>
        <Field label="모델 (비우면 런타임 기본값)">
          <input className={input} value={c.model ?? ""} onChange={(e) => setC({ ...c, model: e.target.value || null })} />
        </Field>
        <Field label="모드" hint={c.mode === "auto" ? "실패 이벤트를 한도 안에서 자동 분석" : "실패는 모으기만 하고, 분석은 요청할 때만"}>
          <select className={input} value={c.mode} onChange={(e) => setC({ ...c, mode: e.target.value as SupportConfig["mode"] })}>
            <option value="manual">수동 진단</option>
            <option value="auto">자동 진단</option>
          </select>
        </Field>
        <Field label="범위">
          <select className={input} value={c.scope} onChange={(e) => setC({ ...c, scope: e.target.value as SupportConfig["scope"] })}>
            <option value="all">모든 프로젝트</option>
            <option value="selected">선택한 프로젝트만</option>
          </select>
        </Field>
        {c.scope === "selected" && (
          <label className="flex items-center gap-2 self-end text-slate-300">
            <input type="checkbox" checked={c.project_ids.includes(pid)} onChange={() => setC({ ...c, project_ids: toggleIn(c.project_ids, pid) })} /> 이 프로젝트 포함 (다른 프로젝트 {c.project_ids.filter((x) => x !== pid).length}개)
          </label>
        )}
      </div>
      <div className="flex flex-wrap gap-3 text-slate-300">
        <span className="text-slate-500">진단 대상 이벤트:</span>
        {(
          [
            ["run_failed", "작업 실행 실패"],
            ["run_unknown", "연결 끊김·상태 미확인"],
            ["manager_failed", "관리 AI 턴 실패"],
          ] as const
        ).map(([k, l]) => (
          <label key={k} className="flex items-center gap-1">
            <input type="checkbox" checked={c.triggers.includes(k)} onChange={() => setC({ ...c, triggers: toggleIn(c.triggers, k) })} /> {l}
          </label>
        ))}
      </div>
      <div className="grid grid-cols-2 gap-2 md:grid-cols-4">
        <Field label="자동 분석 간격(초, 프로젝트별)">
          <input className={input} type="number" value={c.min_interval_secs} onChange={num("min_interval_secs")} />
        </Field>
        <Field label="자동 분석 / 시간 (프로젝트별)">
          <input className={input} type="number" value={c.max_auto_per_hour} onChange={num("max_auto_per_hour")} />
        </Field>
        <Field label="24시간 호출 한도">
          <input className={input} type="number" value={c.daily_request_limit} onChange={num("daily_request_limit")} />
        </Field>
        <Field label="24시간 비용 한도 $ (보고값 기준, 비우면 없음)">
          <input className={input} type="number" step="0.1" value={c.daily_cost_limit_usd ?? ""} onChange={(e) => setC({ ...c, daily_cost_limit_usd: e.target.value ? Number(e.target.value) : null })} />
        </Field>
        <Field label="동시 실행">
          <input className={input} type="number" value={c.max_concurrent} onChange={num("max_concurrent")} />
        </Field>
        <Field label="시간 제한(초)">
          <input className={input} type="number" value={c.timeout_secs} onChange={num("timeout_secs")} />
        </Field>
        <Field label="진단당 자동 분석 횟수">
          <input className={input} type="number" value={c.max_analyses_per_diagnosis} onChange={num("max_analyses_per_diagnosis")} />
        </Field>
        <Field label="답변 보존 일수 (0: 계속)">
          <input className={input} type="number" value={c.retain_days} onChange={num("retain_days")} />
        </Field>
      </div>
      <div className="flex flex-wrap gap-3 text-slate-300">
        <span className="text-slate-500">승인 없이 실행할 조치:</span>
        <label className="flex items-center gap-1">
          <input type="checkbox" checked={c.auto_actions.includes("recheck")} onChange={() => setC({ ...c, auto_actions: toggleIn(c.auto_actions, "recheck") })} /> 재점검 (읽기 전용)
        </label>
        <label className="flex items-center gap-1">
          <input type="checkbox" checked={c.auto_actions.includes("forward_to_manager")} onChange={() => setC({ ...c, auto_actions: toggleIn(c.auto_actions, "forward_to_manager") })} /> 관리 AI에 진단 전달 (진단당 {c.max_forwards_per_diagnosis}회)
        </label>
        <label className="flex items-center gap-1">
          <input type="checkbox" checked={c.auto_actions.includes("retry_task")} onChange={() => setC({ ...c, auto_actions: toggleIn(c.auto_actions, "retry_task") })} /> 실패 작업 재시도 (작업당
          <input className="w-10 rounded border border-slate-700 bg-slate-950 px-1" type="number" value={c.auto_retry_max} onChange={num("auto_retry_max")} />
          회)
        </label>
      </div>
      <p className="text-[11px] text-slate-500">취소·관리 AI 중지·전달 재시도는 항상 승인이 필요합니다. Git commit·merge·push, 파일 삭제는 조치 목록에 없습니다 — Git 탭의 검토 흐름을 쓰세요.</p>
      <div className="flex gap-2">
        <button type="button" className={btnPrimary} disabled={busy} onClick={save}>
          저장
        </button>
        <button type="button" className={btn} disabled={busy} onClick={test}>
          연결 테스트
        </button>
      </div>
      <Msg m={msg} />
    </div>
  );
}

function testSummary(r: SupportRun | null) {
  if (!r) return "연결 테스트 기록 없음";
  if (r.status === "running") return "연결 테스트 진행 중…";
  const exe = !r.status_reason.startsWith("실행 파일 없음");
  const auth = r.auth_error ? "실패" : r.status === "completed" ? "확인" : exe ? "미확인" : "—";
  const tools = r.tool_calls.some((c) => c.name === "connection_check") ? "확인" : r.status === "completed" ? "호출 안 함" : "—";
  return `실행 ${exe ? "가능" : "불가"} · 인증 ${auth} · 도구 조회 ${tools} (${formatTime(r.ended_at ?? r.created_at)})`;
}

function ActionCard({ a, onDone, onOpenRef }: { a: SupportAction; onDone: () => void; onOpenRef: (r: EvidenceRef) => void }) {
  // One key per card: a repeated click / reconnect re-sends the same request.
  const key = useRef(crypto.randomUUID());
  const [busy, setBusy] = useState(false);
  const [msg, setMsg] = useState<{ ok: boolean; text: string } | null>(null);
  const decide = async (d: "approve" | "hold" | "reject") => {
    setBusy(true);
    setMsg(null);
    try {
      const r = await api.supportDecide(a.id, d, key.current);
      if (r.status === "stale") setMsg({ ok: false, text: r.status_reason });
      onDone();
    } catch (e) {
      setMsg({ ok: false, text: errorText(e) });
    } finally {
      setBusy(false);
    }
  };
  const open = a.status === "proposed" || a.status === "on_hold";
  return (
    <div className="flex flex-col gap-1 rounded border border-slate-700 bg-slate-950/60 p-2 text-xs" data-action-id={a.id} data-action-status={a.status}>
      <div className="flex flex-wrap items-center gap-2">
        <b className="text-slate-100">{ACTION_LABEL[a.action] ?? a.action}</b>
        <span className="rounded border border-slate-600 px-1 text-[10px] text-slate-300">{ACTION_STATUS[a.status] ?? a.status}</span>
        {a.check && <span className={`text-[10px] ${a.check.status === "resolved" || a.check.status === "delivered" ? "text-emerald-300" : a.check.status === "pending" ? "text-amber-300" : "text-rose-300"}`}>{CHECK_LABEL[a.check.status] ?? a.check.status}</span>}
        <span className="ml-auto text-[10px] text-slate-500">제안: {a.proposed_by === "ai" ? "지원 AI" : "사용자"}</span>
      </div>
      {a.task_id && (
        <div className="text-slate-400">
          대상:{" "}
          <button type="button" className="underline hover:text-slate-200" onClick={() => onOpenRef({ kind: "task", id: a.task_id!, project_id: a.project_id, label: "", available: null })}>
            작업 {short(a.task_id)}
          </button>{" "}
          · 제안 시점 상태 {a.basis.task_status ?? "-"} · 실행 {short(a.basis.current_run_id)} ({a.basis.run_status ?? "-"}) · 시도 {a.basis.attempts}회
        </div>
      )}
      {a.rationale && <div className="text-slate-300">근거: {a.rationale}</div>}
      {a.expected_impact && <div className="text-slate-400">예상 영향: {a.expected_impact}</div>}
      {a.verify_how && <div className="text-slate-400">확인 방법: {a.verify_how}</div>}
      {a.related_files.length > 0 && <div className="text-slate-400">관련 변경 파일: {a.related_files.slice(0, 8).join(", ")}{a.related_files.length > 8 ? ` 외 ${a.related_files.length - 8}` : ""} (worktree에 남아 있음)</div>}
      {a.action === "forward_to_manager" && a.text && <Pre text={a.text} max="max-h-32" />}
      {a.approval && (
        <div className="text-slate-500">
          승인: {a.approval.by === "policy" ? `정책 — ${a.approval.policy ?? ""}` : "사용자"} · {formatTime(a.approval.at)}
        </div>
      )}
      {a.execution && (
        <div className={a.execution.ok === false ? "text-rose-300" : "text-slate-300"}>
          실행: {a.execution.detail || "…"}
          {a.execution.new_run_id && <> · 새 실행 {short(a.execution.new_run_id)}</>}
        </div>
      )}
      {a.status_reason && a.status !== "executed" && <div className="text-slate-400">{a.status_reason}</div>}
      {a.check && a.check.note && <div className="text-slate-400">확인: {a.check.note}</div>}
      {open && (
        <div className="flex gap-1.5">
          <button type="button" className={btnPrimary} disabled={busy} onClick={() => decide("approve")} data-action="approve">
            실행
          </button>
          {a.status === "proposed" && (
            <button type="button" className={btnSm} disabled={busy} onClick={() => decide("hold")}>
              보류
            </button>
          )}
          <button type="button" className={btnSm} disabled={busy} onClick={() => decide("reject")}>
            거절
          </button>
          <span className="self-center text-[10px] text-slate-500">실행 직전에 대상 상태를 다시 확인합니다</span>
        </div>
      )}
      <Msg m={msg} />
    </div>
  );
}

function DiagnosisDetail({
  d,
  state,
  board,
  reload,
  onOpenRef,
  projectName,
}: {
  d: Diagnosis;
  state: SupportState;
  board: Board;
  reload: () => void;
  onOpenRef: (r: EvidenceRef) => void;
  projectName: (id: string | null) => string;
}) {
  const [msg, setMsg] = useState<{ ok: boolean; text: string } | null>(null);
  const [busy, setBusy] = useState(false);
  const actions = state.actions.filter((a) => a.diagnosis_id === d.id);
  const runs = state.runs.filter((r) => r.diagnosis_id === d.id);
  const run = async (f: () => Promise<unknown>, ok?: string) => {
    setBusy(true);
    setMsg(null);
    try {
      await f();
      if (ok) setMsg({ ok: true, text: ok });
      reload();
    } catch (e) {
      setMsg({ ok: false, text: errorText(e) });
    } finally {
      setBusy(false);
    }
  };
  const hasManager = !!board.project.config.manager_placement_id;
  const collected = d.facts.filter((f) => f.source !== "ai");
  const aiFacts = d.facts.filter((f) => f.source === "ai");
  return (
    <div className="flex flex-col gap-3 text-sm" data-testid="diagnosis-detail" data-diagnosis-id={d.id}>
      <div className="flex flex-wrap items-center gap-2">
        <DiagPill status={d.status} />
        <b className="text-slate-100">{d.title}</b>
        <span className="text-xs text-slate-500">
          {d.kind === "question" ? "사용자 질문" : `이벤트: ${d.trigger?.kind ?? ""} · ${d.trigger?.occurrences ?? 1}회`} · {formatTime(d.created_at)}
          {d.project_id === null && " · 모든 범위 프로젝트"}
        </span>
      </div>
      {d.status_reason && <div className="text-xs text-slate-400">{d.status_reason}</div>}
      {d.question && <div className="rounded bg-slate-800/60 p-2 text-slate-200">Q. {d.question}</div>}
      {d.answer && <div className="whitespace-pre-wrap rounded border border-sky-900 bg-sky-950/20 p-2 text-slate-100">{d.answer}</div>}
      <div className="flex flex-wrap gap-1.5">
        <button type="button" className={btnSm} disabled={busy || d.status === "analyzing" || !state.status.enabled} onClick={() => run(() => api.supportAnalyze(d.id), "분석을 요청했습니다")} data-action="analyze">
          {d.analyses > 0 ? "다시 분석" : "분석"}
        </button>
        <button type="button" className={btnSm} disabled={busy} onClick={() => run(() => api.supportPropose(d.id, "recheck", d.task_id).then((a) => api.supportDecide(a.id, "approve", crypto.randomUUID())))}>
          재점검
        </button>
        {hasManager && d.project_id && (
          <button type="button" className={btnSm} disabled={busy} onClick={() => run(() => api.supportPropose(d.id, "forward_to_manager", null), "전달 제안을 만들었습니다 — 아래에서 실행하세요")}>
            관리 AI에 전달…
          </button>
        )}
        {d.status !== "on_hold" && d.status !== "resolved" && (
          <button type="button" className={btnSm} disabled={busy || d.status === "analyzing"} onClick={() => run(() => api.supportSetStatus(d.id, "on_hold"))}>
            보류
          </button>
        )}
        {d.status !== "resolved" ? (
          <button type="button" className={btnSm} disabled={busy || d.status === "analyzing"} onClick={() => run(() => api.supportSetStatus(d.id, "resolved"))}>
            해결로 표시
          </button>
        ) : (
          <button type="button" className={btnSm} disabled={busy} onClick={() => run(() => api.supportSetStatus(d.id, "new"))}>
            다시 열기
          </button>
        )}
      </div>
      <Msg m={msg} />
      <Section title="관찰된 사실">
        {collected.length === 0 && aiFacts.length === 0 && <div className="text-xs text-slate-500">없음</div>}
        <ul className="flex flex-col gap-1 text-xs">
          {collected.map((f, i) => (
            <li key={`c${i}`} className="text-slate-300">
              <span className="mr-1 rounded bg-slate-700 px-1 text-[10px]">AgentDock 수집</span>
              {f.text} {f.refs.map((r, j) => <RefChip key={j} r={r} onOpen={onOpenRef} projectName={projectName} />)}
            </li>
          ))}
          {aiFacts.map((f, i) => (
            <li key={`a${i}`} className="text-slate-300">
              <span className="mr-1 rounded bg-sky-900 px-1 text-[10px]">지원 AI 조회</span>
              {f.text} {f.refs.length === 0 ? <span className="text-[10px] text-amber-400">(근거 없음)</span> : f.refs.map((r, j) => <RefChip key={j} r={r} onOpen={onOpenRef} projectName={projectName} />)}
            </li>
          ))}
        </ul>
      </Section>
      {(d.hypotheses.length > 0 || d.impact) && (
        <Section title="추정 원인 (가설)">
          <ul className="list-disc pl-5 text-xs text-slate-300">
            {d.hypotheses.map((h, i) => (
              <li key={i}>{h}</li>
            ))}
          </ul>
          {d.impact && <div className="mt-1 text-xs text-slate-400">영향: {d.impact}</div>}
        </Section>
      )}
      {d.next_steps.length > 0 && (
        <Section title="다음 조치">
          <ol className="list-decimal pl-5 text-xs text-slate-300">
            {d.next_steps.map((h, i) => (
              <li key={i}>{h}</li>
            ))}
          </ol>
        </Section>
      )}
      {d.evidence.length > 0 && (
        <Section title="인용한 근거">
          <div className="flex flex-wrap gap-1">{d.evidence.map((r, i) => <RefChip key={i} r={r} onOpen={onOpenRef} projectName={projectName} />)}</div>
        </Section>
      )}
      {actions.length > 0 && (
        <Section title="조치">
          <div className="flex flex-col gap-2">
            {actions.map((a) => (
              <ActionCard key={a.id} a={a} onDone={reload} onOpenRef={onOpenRef} />
            ))}
          </div>
        </Section>
      )}
      <Section title="지원 AI가 조회한 범위">
        {d.accessed.length === 0 ? (
          <div className="text-xs text-slate-500">조회 기록 없음 (분석 전이거나 도구를 호출하지 않음)</div>
        ) : (
          <div className="flex flex-wrap gap-1">{d.accessed.map((r, i) => <RefChip key={i} r={r} onOpen={onOpenRef} projectName={projectName} />)}</div>
        )}
        {d.forwarded.length > 0 && <div className="mt-1 text-xs text-slate-400">관리 AI 전달: {d.forwarded.join(", ")}</div>}
      </Section>
      {runs.length > 0 && (
        <Section title="지원 AI 실행">
          <ul className="flex flex-col gap-1 text-xs">
            {runs.map((r) => (
              <li key={r.id} className="flex flex-wrap gap-2 text-slate-400" data-support-run={r.status}>
                <span className="font-mono">{short(r.id)}</span>
                <span className={r.status === "completed" ? "text-emerald-300" : r.status === "running" ? "text-sky-300" : "text-rose-300"}>{r.status}</span>
                <span>{r.requested_by === "auto" ? "자동" : "요청"}</span>
                <span>{RUNTIME_NAME[r.runtime] ?? r.runtime}</span>
                <span>도구 호출 {r.tool_calls.length}</span>
                <span>
                  {r.usage.source === "reported"
                    ? `사용량(런타임 보고) 입력 ${r.usage.input_tokens ?? "?"} · 출력 ${r.usage.output_tokens ?? "?"}${r.usage.cost_usd != null ? ` · $${r.usage.cost_usd.toFixed(4)}` : ""}`
                    : r.status === "running"
                      ? ""
                      : "사용량 미보고"}
                </span>
                {r.status_reason && <span>{r.status_reason}</span>}
                <span className="ml-auto">{formatTime(r.ended_at ?? r.created_at)}</span>
              </li>
            ))}
          </ul>
        </Section>
      )}
    </div>
  );
}

export function SupportPanel({
  board,
  state,
  error,
  reload,
  focus,
  context,
  onFocus,
  onOpenRef,
  projectName,
}: {
  board: Board;
  state: SupportState | null;
  error: string | null;
  reload: () => void;
  focus: string | null;
  context: { task_id?: string | null; session_id?: string | null } | null;
  onFocus: (id: string | null) => void;
  onOpenRef: (r: EvidenceRef) => void;
  projectName: (id: string | null) => string;
}) {
  const [question, setQuestion] = useState("");
  const [taskId, setTaskId] = useState<string>(context?.task_id ?? "");
  const [sessionId, setSessionId] = useState<string>(context?.session_id ?? "");
  const [allProjects, setAllProjects] = useState(false);
  const [showAll, setShowAll] = useState(false);
  const [showConfig, setShowConfig] = useState(false);
  const [busy, setBusy] = useState(false);
  const [msg, setMsg] = useState<{ ok: boolean; text: string } | null>(null);
  useEffect(() => {
    if (context) {
      setTaskId(context.task_id ?? "");
      setSessionId(context.session_id ?? "");
    }
  }, [context]);
  const sessions = useMemo(() => {
    const runs = board.runs.filter((r) => r.session_id && (!taskId || r.task_id === taskId));
    return runs.map((r) => ({ id: r.session_id!, label: `${r.kind === "manager_turn" ? "관리 AI 턴" : `${r.snapshot.name} 시도 ${r.attempt}`} · ${r.status} · ${short(r.session_id)}` }));
  }, [board.runs, taskId]);
  if (error && !state) return <Msg m={{ ok: false, text: `AI 지원 상태를 불러오지 못했습니다: ${error}` }} />;
  if (!state) return <div className="text-sm text-slate-500">불러오는 중…</div>;
  const st = state.status;
  const list = state.diagnoses.filter((d) => showAll || d.status !== "resolved");
  const current = state.diagnoses.find((d) => d.id === focus) ?? list[0] ?? null;
  const ask = async () => {
    setBusy(true);
    setMsg(null);
    try {
      const d = await api.supportAsk({
        project_id: allProjects ? null : board.project.id,
        question,
        task_id: allProjects ? null : taskId || null,
        session_id: allProjects ? null : sessionId || null,
      });
      setQuestion("");
      onFocus(d.id);
      setMsg(d.status === "analyzing" ? { ok: true, text: "지원 AI가 분석 중입니다" } : { ok: false, text: d.status_reason });
      reload();
    } catch (e) {
      setMsg({ ok: false, text: errorText(e) });
    } finally {
      setBusy(false);
    }
  };
  return (
    <div className="flex flex-col gap-3" data-testid="support-panel">
      <div className="flex flex-wrap items-center gap-3 rounded-lg border border-slate-800 bg-slate-900/60 p-3 text-xs text-slate-300">
        <span className={st.enabled ? "text-emerald-300" : "text-slate-500"}>● AI 지원 {st.enabled ? "켜짐" : "꺼짐"}</span>
        <span>
          {st.runtime.label}
          {st.runtime.available ? "" : " — 실행 파일 없음"} · {state.config.mode === "auto" ? "자동 진단" : "수동 진단"}
        </span>
        {st.in_scope === false && <span className="text-amber-300">이 프로젝트는 지원 범위 밖</span>}
        <span>실행 중 {st.running}</span>
        <span>
          24시간 호출 {st.requests_24h}/{state.config.daily_request_limit}
          {st.reported_cost_24h > 0 && ` · 보고 비용 $${st.reported_cost_24h.toFixed(3)}`}
        </span>
        <span className="text-slate-500">{testSummary(st.last_test)}</span>
        <button type="button" className={`${btnSm} ml-auto`} onClick={() => setShowConfig((s) => !s)} data-action="support-config">
          {showConfig ? "설정 닫기" : "설정"}
        </button>
      </div>
      {error && <Msg m={{ ok: false, text: `Supervisor 연결 문제: ${error} — 표시된 내용은 마지막으로 받은 상태입니다` }} />}
      {showConfig && (
        <Section title="AI 지원 설정 (모든 프로젝트 공통)">
          <ConfigEditor state={state} board={board} onSaved={reload} />
        </Section>
      )}
      <div className="flex flex-col gap-2 rounded-lg border border-slate-800 bg-slate-900/60 p-3" data-testid="support-ask">
        <div className="flex gap-2">
          <textarea className={`${input} min-h-14`} value={question} onChange={(e) => setQuestion(e.target.value)} placeholder="예: 지금 어떤 작업이 막혀 있어? / 이 에이전트가 실패한 이유를 설명해 줘 / 다시 실행해도 괜찮은지 확인해 줘" name="support-question" />
          <button type="button" className={btnPrimary} disabled={busy || !question.trim() || !st.enabled} onClick={ask}>
            질문
          </button>
        </div>
        <div className="flex flex-wrap items-center gap-2 text-xs text-slate-400">
          <span>참조 범위:</span>
          <label className="flex items-center gap-1">
            <input type="checkbox" checked={allProjects} onChange={(e) => setAllProjects(e.target.checked)} /> 지원 범위의 모든 프로젝트
          </label>
          {!allProjects && (
            <>
              <select className={`${input} max-w-60 py-0.5 text-xs`} value={taskId} onChange={(e) => (setTaskId(e.target.value), setSessionId(""))} aria-label="질문할 작업">
                <option value="">작업 선택 안 함</option>
                {board.tasks.map((t) => (
                  <option key={t.id} value={t.id}>
                    {t.title} ({t.status})
                  </option>
                ))}
              </select>
              <select className={`${input} max-w-72 py-0.5 text-xs`} value={sessionId} onChange={(e) => setSessionId(e.target.value)} aria-label="질문할 세션">
                <option value="">세션 선택 안 함</option>
                {sessions.map((s) => (
                  <option key={s.id} value={s.id}>
                    {s.label}
                  </option>
                ))}
              </select>
            </>
          )}
        </div>
        <div className="text-[11px] text-slate-500">
          전송 범위: {allProjects ? "지원 범위의 모든 프로젝트" : `프로젝트 '${board.project.name}'`}
          {taskId && !allProjects ? " · 선택한 작업" : ""}
          {sessionId && !allProjects ? " · 선택한 세션" : ""}. 지원 AI는 조회 도구로 필요한 구간만 읽고(로그는 마스킹), 읽은 대상은 답변 아래 ‘조회한 범위’에 표시됩니다. 저장소 파일·전체 터미널 기록은 자동으로 보내지 않습니다.
        </div>
        <Msg m={msg} />
      </div>
      <div className="grid grid-cols-1 gap-3 xl:grid-cols-[minmax(18rem,0.8fr)_minmax(26rem,1.4fr)]">
        <div className="flex flex-col gap-1">
          <div className="flex items-center gap-2 text-xs text-slate-400">
            <span>진단 {list.length}</span>
            <label className="ml-auto flex items-center gap-1">
              <input type="checkbox" checked={showAll} onChange={(e) => setShowAll(e.target.checked)} /> 해결된 항목 포함
            </label>
          </div>
          <ul className="rounded-lg border border-slate-800 bg-slate-950/50 py-1 text-sm" data-testid="diagnosis-list">
            {list.length === 0 && <li className="px-3 py-2 text-xs text-slate-500">{st.enabled ? "진단 항목이 없습니다." : "AI 지원이 꺼져 있습니다 — 설정에서 켜세요."}</li>}
            {list.map((d) => (
              <li key={d.id}>
                <button type="button" onClick={() => onFocus(d.id)} className={`flex w-full items-center gap-2 px-2 py-1 text-left hover:bg-slate-800/60 ${current?.id === d.id ? "bg-slate-800" : ""}`} data-diagnosis={d.id}>
                  <DiagPill status={d.status} />
                  <span className="min-w-0 flex-1 truncate text-slate-200">{d.title}</span>
                  {d.trigger && d.trigger.occurrences > 1 && <span className="text-[10px] text-rose-300">×{d.trigger.occurrences}</span>}
                  {d.project_id === null && <span className="text-[10px] text-slate-500">전체</span>}
                  <span className="shrink-0 text-[10px] text-slate-500">{formatTime(d.updated_at)}</span>
                </button>
              </li>
            ))}
          </ul>
        </div>
        <div className="min-w-0 rounded-lg border border-slate-800 bg-slate-900/40 p-3">
          {current ? <DiagnosisDetail d={current} state={state} board={board} reload={reload} onOpenRef={onOpenRef} projectName={projectName} /> : <div className="text-sm text-slate-500">진단을 선택하세요.</div>}
        </div>
      </div>
    </div>
  );
}
