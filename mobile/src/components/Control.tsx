// Confirm-then-submit for state-changing actions. Re-reads the current state when the confirmation
// opens and builds the request from it (e.g. expected_run_id), so the computer rejects it if
// something changed meanwhile.
import { useEffect, useState, type ReactNode } from "react";
import { useNav } from "../App";
import { describeError } from "../api/client";
import type { RemoteRequest, RequestKind } from "../api/contract";
import { displayState, type PendingRequest } from "../state/store";
import { useAppState, useAppStore } from "../state/useStore";

export function RequestLine({ p }: { p: PendingRequest }) {
  const store = useAppStore();
  const nav = useNav();
  const online = useAppState((s) => s.conn.status === "online");
  const data = useAppState((s) => s.data);
  const st = displayState(p, data);
  const tone = st === "완료" ? "ok" : st === "실패" || st === "거부됨" ? "bad" : st === "처리 확인 필요" || st === "미전송" ? "warn" : "info";
  const taskId = p.status?.taskId ?? (p.request.body as { task_id?: string }).task_id ?? null;
  return (
    <div className="card small">
      <div className="row">
        <span className={`chip ${tone}`}>{st}</span>
        <span className="grow muted mono ellipsis">{p.request.request_id.slice(0, 8)}</span>
      </div>
      {p.status?.message && <div style={{ marginTop: 4 }}>{p.status.message}</div>}
      {p.error && <div style={{ marginTop: 4, color: "var(--bad)" }}>{p.error.message}</div>}
      {p.phase === "unknown" && p.status?.state !== "unknown" && (
        <div style={{ marginTop: 4 }}>처리 결과를 아직 받지 못했습니다. 컴퓨터에 연결되면 같은 요청 번호로 처리 여부를 확인합니다. 새로 보내지 마세요.</div>
      )}
      {p.status?.state === "unknown" && (
        <div style={{ marginTop: 4 }}>컴퓨터가 처리 중에 재시작돼 효과를 확인할 수 없습니다. 다시 실행되지 않으니 작업 상태를 확인하세요.</div>
      )}
      {p.phase === "not_received" && <div style={{ marginTop: 4 }}>컴퓨터가 이 요청을 받지 못했습니다. 현재 상태를 확인한 뒤 필요하면 같은 요청을 다시 보내세요.</div>}
      {st === "접수됨" && p.request.kind === "goal" && <div className="muted" style={{ marginTop: 4 }}>관리 AI inbox에 들어갔습니다. 관리 AI 턴이 시작되면 ‘실행 중’으로 바뀝니다.</div>}
      <div className="row wrap" style={{ marginTop: 6 }}>
        {p.phase === "unknown" && <button className="btn small" disabled={!online} onClick={() => void store.checkPending()}>상태 확인</button>}
        {p.phase === "not_received" && (
          <button className="btn small primary" disabled={!online} onClick={() => void store.resend(p.request.request_id).catch((e) => store.notify(describeError(e), "error"))}>
            같은 요청 다시 보내기
          </button>
        )}
        {taskId && <button className="btn small" onClick={() => nav.push({ name: "node", projectId: p.request.project_id, nodeId: taskId })}>작업 보기</button>}
        {p.request.kind === "goal" && <button className="btn small" onClick={() => nav.push({ name: "project", projectId: p.request.project_id })}>작업 트리</button>}
      </div>
    </div>
  );
}

/**
 * Two-step control: [label] → confirmation card (target + effect) → submit.
 * `build` runs at submit time against the freshest store state; null = target gone / no longer valid.
 */
export function ControlButton<K extends RequestKind>({
  label,
  danger,
  projectId,
  describe,
  build,
  disabledReason,
  children,
}: {
  label: string;
  danger?: boolean;
  projectId: string;
  describe: ReactNode;
  build: () => Omit<RemoteRequest<K>, "request_id"> | null;
  disabledReason?: string | null;
  children?: ReactNode;
}) {
  const store = useAppStore();
  const canControl = useAppState(() => store.canControl);
  const online = useAppState((s) => s.conn.status === "online");
  const [open, setOpen] = useState(false);
  const [busy, setBusy] = useState(false);
  const [requestId, setRequestId] = useState<string | null>(null);
  const pending = useAppState((s) => (requestId ? s.pending.find((p) => p.request.request_id === requestId) ?? null : null));

  // Re-check the current state when the confirmation opens.
  useEffect(() => {
    if (open && online) void store.loadBoard(projectId);
  }, [open, online, projectId, store]);

  const reason = disabledReason ?? (!online ? "오프라인 상태에서는 보낼 수 없습니다" : !canControl ? "조회 전용 기기입니다" : null);
  const rejected = pending && (pending.phase === "error" || pending.status?.state === "rejected");

  const submit = async (fresh: boolean) => {
    const req = build();
    if (!req) {
      store.notify("대상이 더 이상 존재하지 않거나 이미 처리됐습니다.", "error");
      setOpen(false);
      return;
    }
    // A rejected request is final; a new decision after re-checking gets a new request id.
    const id = (!fresh && requestId) || store.newRequestId();
    setRequestId(id);
    setBusy(true);
    try {
      await store.submit({ ...req, request_id: id } as RemoteRequest);
    } catch (e) {
      store.notify(describeError(e), "error");
    } finally {
      setBusy(false);
    }
  };

  if (pending && !rejected)
    return (
      <div style={{ width: "100%" }}>
        <RequestLine p={pending} />
      </div>
    );

  return (
    <>
      <button className={`btn small ${danger ? "danger" : ""}`} disabled={!!reason || busy} title={reason ?? undefined} onClick={() => setOpen(!open)}>
        {label}
      </button>
      {open && (
        <div className="card confirm" style={{ width: "100%" }}>
          <div className="small">{describe}</div>
          {children}
          {rejected && <div className="small" style={{ color: "var(--bad)", marginTop: 6 }}>{pending.error?.message ?? pending.status?.message}</div>}
          <div className="row" style={{ marginTop: 8 }}>
            <button className="btn small" onClick={() => setOpen(false)}>취소</button>
            <button className={`btn small grow ${danger ? "danger" : "primary"}`} disabled={!!reason || busy} onClick={() => void submit(!!rejected)}>
              {busy ? "보내는 중…" : `${label} 확인`}
            </button>
          </div>
          {reason && <div className="small muted">{reason}</div>}
        </div>
      )}
    </>
  );
}
