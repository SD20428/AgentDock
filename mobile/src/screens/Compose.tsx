// M-04 목표 전달 / 작업 시작
import { useEffect, useState, type ReactNode } from "react";
import { useNav } from "../App";
import { aiLabel } from "../api/ai";
import { describeError } from "../api/client";
import type { RemoteRequest, RequestKind } from "../api/contract";
import { RequestLine } from "../components/Control";
import { Empty } from "../components/ui";
import { useAppState, useAppStore } from "../state/useStore";

export function GoalScreen({ projectId }: { projectId: string }) {
  const store = useAppStore();
  const project = useAppState((s) => s.data.projects[projectId]);
  const caps = useAppState((s) => s.caps);
  const draft = store.getDraft(projectId);
  const [goal, setGoal] = useState(draft?.goal ?? "");
  const [acceptance, setAcceptance] = useState(draft?.acceptance ?? "");
  const [constraints, setConstraints] = useState(draft?.constraints ?? "");
  // Request bodies are limited to 64 KiB on the computer; keep text well below (UTF-8 Korean ≈ 3 bytes/char).
  const max = Math.floor((caps?.limits.maxBodyBytes ?? 65536) / 3 / 3);

  // Drafts are kept locally (also offline) and never submitted automatically.
  useEffect(() => {
    store.saveDraft(projectId, { goal, acceptance, constraints });
  }, [store, projectId, goal, acceptance, constraints]);

  if (!project) return <Empty>프로젝트를 찾을 수 없습니다.</Empty>;
  if (!project.manager) return <Empty>이 프로젝트에는 메인 관리 AI가 지정돼 있지 않습니다. 컴퓨터에서 지정하세요.</Empty>;

  return (
    <ComposeFlow
      projectId={projectId}
      valid={goal.trim().length > 0 && goal.length <= max}
      onSent={() => store.saveDraft(projectId, { goal: "", acceptance: "", constraints: "" })}
      onReset={() => {
        setGoal("");
        setAcceptance("");
        setConstraints("");
      }}
      build={() => ({ kind: "goal", project_id: projectId, body: { text: goal.trim(), acceptance: acceptance.trim(), constraints: constraints.trim() } })}
      summary={
        <>
          <dt>대상</dt>
          <dd>{project.manager.name} ({aiLabel(project.manager.runtime).text}){project.manager.busy ? " — 현재 작업 중, inbox에 대기" : ""}</dd>
          <dt>목표</dt>
          <dd className="break">{goal}</dd>
          {acceptance && (<><dt>완료 조건</dt><dd className="break">{acceptance}</dd></>)}
          {constraints && (<><dt>제약</dt><dd className="break">{constraints}</dd></>)}
        </>
      }
    >
      <label className="field">
        <span>목표 ({goal.length}/{max})</span>
        <textarea className="text" value={goal} maxLength={max} onChange={(e) => setGoal(e.target.value)} placeholder="관리 AI가 달성할 목표" />
      </label>
      <label className="field">
        <span>완료 조건</span>
        <textarea className="text" value={acceptance} onChange={(e) => setAcceptance(e.target.value)} placeholder="예: 테스트 통과, 화면에서 확인 가능" />
      </label>
      <label className="field">
        <span>제약</span>
        <textarea className="text" value={constraints} onChange={(e) => setConstraints(e.target.value)} placeholder="예: main 브랜치 직접 수정 금지" />
      </label>
    </ComposeFlow>
  );
}

export function StartTaskScreen({ projectId, parentTaskId }: { projectId: string; parentTaskId: string | null }) {
  const store = useAppStore();
  const project = useAppState((s) => s.data.projects[projectId]);
  const board = useAppState((s) => s.data.boards[projectId]);
  const [title, setTitle] = useState("");
  const [instructions, setInstructions] = useState("");
  const [acceptance, setAcceptance] = useState("");
  const [constraints, setConstraints] = useState("");
  const [placementId, setPlacementId] = useState("");

  const online = useAppState((s) => s.conn.status === "online");
  useEffect(() => {
    if (online) void store.loadBoard(projectId);
  }, [online, store, projectId]);

  if (!project) return <Empty>프로젝트를 찾을 수 없습니다.</Empty>;
  if (!board) return <Empty>작업자 목록을 불러오는 중…</Empty>;
  const workers = board.placements.filter((p) => p.role === "worker" && !p.retired);
  // M-09: a single candidate is used as is; the choice is only asked for when there are several.
  const chosen = workers.find((w) => w.id === placementId) ?? (workers.length === 1 ? workers[0] : undefined);
  const parent = parentTaskId ? board.tasks[parentTaskId] : null;

  return (
    <ComposeFlow
      projectId={projectId}
      valid={!!title.trim() && !!instructions.trim() && !!chosen}
      onReset={() => {
        setTitle("");
        setInstructions("");
        setAcceptance("");
        setConstraints("");
      }}
      build={() => ({
        kind: "start_task",
        project_id: projectId,
        body: { title: title.trim(), instructions: instructions.trim(), acceptance: acceptance.trim(), constraints: constraints.trim(), placement_id: chosen?.id ?? "", parent_task_id: parentTaskId },
      })}
      summary={
        <>
          <dt>작업자</dt>
          <dd>{chosen?.name} ({aiLabel(chosen?.runtime).text}{chosen?.generic ? " · 임시 작업자" : ""})</dd>
          {parent && (<><dt>상위 작업</dt><dd>{parent.title}</dd></>)}
          <dt>제목</dt>
          <dd>{title}</dd>
          <dt>지시</dt>
          <dd className="break">{instructions}</dd>
          {acceptance && (<><dt>완료 조건</dt><dd className="break">{acceptance}</dd></>)}
          {constraints && (<><dt>제약</dt><dd className="break">{constraints}</dd></>)}
        </>
      }
    >
      {parent && <div className="small muted" style={{ marginBottom: 8 }}>상위 작업: {parent.title}</div>}
      <label className="field">
        <span>작업자 (컴퓨터에 등록된 배치)</span>
        <select className="text" value={chosen?.id ?? ""} onChange={(e) => setPlacementId(e.target.value)}>
          <option value="">선택</option>
          {workers.map((w) => (
            <option key={w.id} value={w.id}>
              {w.name} · {aiLabel(w.runtime).text}{w.model ? ` · ${w.model}` : ""}{w.generic ? " · 임시" : ""}
            </option>
          ))}
        </select>
      </label>
      {workers.length === 0 && <div className="small muted">이 프로젝트에 배치된 작업자가 없습니다. 컴퓨터에서 배치하거나 관리 AI에 목표를 전달하세요.</div>}
      {chosen && <div className="small muted">AI 종류는 컴퓨터의 배치 설정입니다. 사용 가능 여부와 실행 환경(Windows·WSL)은 컴퓨터가 실행할 때 확인합니다(원격 API v1은 감지 결과를 제공하지 않음).</div>}
      {chosen && <div className="small muted" style={{ marginBottom: 8 }}>{chosen.roleDescription}</div>}
      <label className="field">
        <span>제목</span>
        <input className="text" value={title} onChange={(e) => setTitle(e.target.value)} />
      </label>
      <label className="field">
        <span>작업 지시</span>
        <textarea className="text" value={instructions} onChange={(e) => setInstructions(e.target.value)} />
      </label>
      <label className="field">
        <span>완료 조건</span>
        <textarea className="text" value={acceptance} onChange={(e) => setAcceptance(e.target.value)} />
      </label>
      <label className="field">
        <span>제약</span>
        <textarea className="text" value={constraints} onChange={(e) => setConstraints(e.target.value)} />
      </label>
    </ComposeFlow>
  );
}

/**
 * edit → confirm (computer · project · target · content) → send.
 * The request id is fixed at the first send; retries and double taps reuse it. While the outcome
 * is unknown the form is locked so the same id can never carry different content.
 */
function ComposeFlow<K extends RequestKind>({
  projectId,
  valid,
  build,
  summary,
  onSent,
  onReset,
  children,
}: {
  projectId: string;
  valid: boolean;
  build: () => Omit<RemoteRequest<K>, "request_id">;
  summary: ReactNode;
  onSent?: () => void;
  onReset: () => void;
  children: ReactNode;
}) {
  const store = useAppStore();
  const nav = useNav();
  const computers = useAppState((s) => s.computers);
  const selectedId = useAppState((s) => s.selectedId);
  const project = useAppState((s) => s.data.projects[projectId]);
  const online = useAppState((s) => s.conn.status === "online");
  const canControl = useAppState(() => store.canControl);
  const [step, setStep] = useState<"edit" | "confirm">("edit");
  const [requestId, setRequestId] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const pending = useAppState((s) => (requestId ? s.pending.find((p) => p.request.request_id === requestId) ?? null : null));
  const rec = computers.find((c) => c.id === selectedId);

  const send = async () => {
    if (busy) return;
    const id = requestId ?? store.newRequestId();
    setRequestId(id);
    setBusy(true);
    try {
      const p = await store.submit({ ...build(), request_id: id } as RemoteRequest);
      if (p.phase === "sent") onSent?.();
    } catch (e) {
      store.notify(describeError(e), "error");
    } finally {
      setBusy(false);
    }
  };

  if (pending && pending.phase !== "error")
    return (
      <>
        <h2>요청 상태</h2>
        <RequestLine p={pending} />
        <p className="small muted">‘접수됨’은 컴퓨터가 요청을 받았다는 뜻이며 실행 완료가 아닙니다. 진행 상황은 작업 트리에서 확인하세요.</p>
        <div className="row wrap">
          <button className="btn" onClick={() => nav.push({ name: "project", projectId })}>작업 트리</button>
          {(pending.phase === "sent" || pending.phase === "not_received") && (
            <button
              className="btn"
              onClick={() => {
                if (pending.phase === "not_received") store.dismissPending(pending.request.request_id);
                setRequestId(null);
                setStep("edit");
                onReset();
              }}
            >
              {pending.phase === "not_received" ? "보내지 않고 새로 작성" : "새로 작성"}
            </button>
          )}
        </div>
      </>
    );

  if (step === "confirm")
    return (
      <div className="card confirm">
        <h2 style={{ marginTop: 0 }}>보내기 전 확인</h2>
        <dl className="kv">
          <dt>컴퓨터</dt>
          <dd>{rec?.name}{rec?.mock ? " (목업)" : ""}</dd>
          <dt>프로젝트</dt>
          <dd>{project?.name}</dd>
          {summary}
        </dl>
        {pending?.phase === "error" && <p style={{ color: "var(--bad)" }}>{pending.error?.message}</p>}
        {!online && <p className="small" style={{ color: "var(--warn)" }}>오프라인입니다. 연결된 뒤 직접 보내야 하며 자동으로 전송되지 않습니다.</p>}
        <div className="row" style={{ marginTop: 10 }}>
          <button className="btn" onClick={() => { setStep("edit"); setRequestId(null); }}>수정</button>
          <button className="btn primary grow" disabled={!canControl || busy} onClick={() => void send()}>{busy ? "보내는 중…" : "보내기"}</button>
        </div>
      </div>
    );

  return (
    <>
      {children}
      {!online && <p className="small muted">오프라인: 입력 내용은 이 핸드폰에 초안으로 저장됩니다.</p>}
      {online && !canControl && <p className="small muted">조회 전용 기기라 보낼 수 없습니다.</p>}
      <button className="btn primary block" disabled={!valid} onClick={() => setStep("confirm")}>다음: 확인</button>
    </>
  );
}
