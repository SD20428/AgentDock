// M-05 확인 요청(입력 대기·승인·실패)과 응답
import { useEffect, useMemo, useState } from "react";
import { useNav } from "../App";
import type { AttentionItem } from "../api/contract";
import { ControlButton } from "../components/Control";
import { Empty, relTime } from "../components/ui";
import { useAppState, useAppStore } from "../state/useStore";

const KIND: Record<AttentionItem["kind"], [string, string]> = {
  question: ["질문", "warn"],
  needs_input: ["입력 대기", "warn"],
  approval: ["승인 요청", "warn"],
  failure: ["실패", "bad"],
};

export function AttentionScreen() {
  const store = useAppStore();
  const attention = useAppState((s) => s.data.attention);
  const projects = useAppState((s) => s.data.projects);
  const online = useAppState((s) => s.conn.status === "online");

  // Load boards of projects that report attention so items carry current task versions.
  useEffect(() => {
    if (!online) return;
    for (const p of Object.values(projects)) if (p.counts.attention > 0 && !store.getState().data.boards[p.id]) void store.loadBoard(p.id);
  }, [online, projects, store]);

  const items = useMemo(() => Object.values(attention).sort((a, b) => b.created_at.localeCompare(a.created_at)), [attention]);
  if (items.length === 0) return <Empty>확인이 필요한 항목이 없습니다.</Empty>;
  return (
    <>
      {items.map((a) => (
        <AttentionCard key={a.id} item={a} projectName={projects[a.project_id]?.name ?? a.project_id} />
      ))}
    </>
  );
}

function AttentionCard({ item, projectName }: { item: AttentionItem; projectName: string }) {
  const store = useAppStore();
  const nav = useNav();
  const [answer, setAnswer] = useState("");
  const [denyReason, setDenyReason] = useState("");
  const [label, tone] = KIND[item.kind];
  const expired = !!item.expires_at && Date.parse(item.expires_at) < Date.now();
  const current = () => store.getState().data.attention[item.id];
  const expiredReason = expired ? "만료된 요청입니다" : null;

  return (
    <div className="card">
      <div className="row">
        <span className={`chip ${tone}`}>{label}</span>
        <span className="grow small muted ellipsis">{projectName}</span>
        <span className="small muted">{relTime(item.created_at)}</span>
      </div>
      <b style={{ display: "block", marginTop: 6 }}>{item.title}</b>
      <div className="small break" style={{ marginTop: 4 }}>{item.text}</div>
      {item.scope && <div className="small" style={{ marginTop: 4 }}><b>범위:</b> {item.scope}</div>}
      {item.expires_at && <div className="small muted">만료: {new Date(item.expires_at).toLocaleString("ko-KR")}</div>}
      <div className="row wrap" style={{ marginTop: 8 }}>
        {item.actions.includes("answer") && (
          <ControlButton
            label="답변"
            projectId={item.project_id}
            disabledReason={expiredReason}
            describe={<>‘{item.title}’ 질문에 아래 답변을 보냅니다.</>}
            build={() => {
              const a = current();
              return a && answer.trim() ? { kind: "answer", project_id: a.project_id, expected_version: a.version, body: { attention_id: a.id, answer: answer.trim() } } : null;
            }}
          >
            <textarea className="text" style={{ marginTop: 8 }} value={answer} onChange={(e) => setAnswer(e.target.value)} placeholder="답변" />
          </ControlButton>
        )}
        {item.actions.includes("approve") && (
          <ControlButton
            label="승인"
            projectId={item.project_id}
            disabledReason={expiredReason}
            describe={<>‘{item.title}’을(를) 승인합니다.{item.scope && <><br />허용 범위: <b>{item.scope}</b></>}</>}
            build={() => {
              const a = current();
              return a ? { kind: "approve", project_id: a.project_id, expected_version: a.version, body: { attention_id: a.id } } : null;
            }}
          />
        )}
        {item.actions.includes("deny") && (
          <ControlButton
            label="거부"
            danger
            projectId={item.project_id}
            disabledReason={expiredReason}
            describe={<>‘{item.title}’을(를) 거부합니다.</>}
            build={() => {
              const a = current();
              return a ? { kind: "deny", project_id: a.project_id, expected_version: a.version, body: { attention_id: a.id, reason: denyReason.trim() } } : null;
            }}
          >
            <input className="text" style={{ marginTop: 8 }} value={denyReason} onChange={(e) => setDenyReason(e.target.value)} placeholder="거부 이유 (선택)" />
          </ControlButton>
        )}
        {item.actions.includes("retry") && item.task_id && (
          <ControlButton
            label="재시도"
            projectId={item.project_id}
            describe={<>실패한 작업을 새 실행으로 다시 시작합니다.</>}
            build={() => {
              const t = store.getState().data.boards[item.project_id]?.tasks[item.task_id!];
              return t && t.controls.retry ? { kind: "retry", project_id: t.project_id, expected_version: t.version, body: { task_id: t.id, run_id: t.current_run_id } } : null;
            }}
          />
        )}
        {(item.task_id || item.run_id) && (
          <button className="btn small" onClick={() => nav.push({ name: "node", projectId: item.project_id, nodeId: (item.task_id ?? item.run_id)! })}>관련 작업</button>
        )}
        {item.run_id && item.kind === "failure" && (
          <button className="btn small" onClick={() => nav.push({ name: "result", projectId: item.project_id, runId: item.run_id! })}>실패 원인</button>
        )}
      </div>
    </div>
  );
}
