// M-05 확인 요청(질문·승인 대기·실패)과 응답.
// Items are derived from the computer's snapshots (unanswered run questions, tasks in
// needs_approval / failed). Only actions that exist in API v1 are offered (no "deny").
import { useMemo, useState } from "react";
import { useNav } from "../App";
import type { AttentionItem } from "../api/contract";
import { ControlButton } from "../components/Control";
import { Empty, relTime } from "../components/ui";
import { allAttention } from "../state/data";
import { useAppState, useAppStore } from "../state/useStore";

const KIND: Record<AttentionItem["kind"], [string, string]> = {
  question: ["질문", "warn"],
  approval: ["승인 대기", "warn"],
  failure: ["실패", "bad"],
};

export function AttentionScreen() {
  const data = useAppState((s) => s.data);
  const items = useMemo(() => allAttention(data), [data]);
  const notLoaded = Object.values(data.projects).filter((p) => p.counts.attention > 0 && !data.boards[p.id]);
  return (
    <>
      {notLoaded.length > 0 && <div className="small muted" style={{ marginBottom: 8 }}>상세를 아직 받지 못한 프로젝트 {notLoaded.length}개가 있습니다(연결 후 자동으로 불러옴).</div>}
      {items.length === 0 && notLoaded.length === 0 && <Empty>확인이 필요한 항목이 없습니다.</Empty>}
      {items.map((a) => (
        <AttentionCard key={a.id} item={a} projectName={data.projects[a.projectId]?.name ?? a.projectId} />
      ))}
    </>
  );
}

function AttentionCard({ item, projectName }: { item: AttentionItem; projectName: string }) {
  const store = useAppStore();
  const nav = useNav();
  const caps = useAppState((s) => s.caps);
  const [answer, setAnswer] = useState("");
  const [label, tone] = KIND[item.kind];
  const board = () => store.getState().data.boards[item.projectId];

  return (
    <div className="card">
      <div className="row">
        <span className={`chip ${tone}`}>{label}</span>
        <span className="grow small muted ellipsis">{projectName}</span>
        <span className="small muted">{relTime(item.createdAt)}</span>
      </div>
      <b style={{ display: "block", marginTop: 6 }}>{item.title}</b>
      <div className="small break" style={{ marginTop: 4 }}>{item.text}</div>
      {item.kind === "question" && caps?.features.answer && (
        <textarea className="text" style={{ marginTop: 8 }} value={answer} onChange={(e) => setAnswer(e.target.value)} placeholder="답변" />
      )}
      <div className="row wrap" style={{ marginTop: 8 }}>
        {item.kind === "question" && caps?.features.answer && (
          <ControlButton
            label="답변"
            projectId={item.projectId}
            disabledReason={answer.trim() ? undefined : "답변을 입력하세요"}
            describe={<>이 질문에 답변 “{answer.trim()}”을(를) 보냅니다. 컴퓨터에서 이미 답했다면 거부됩니다.</>}
            build={() => {
              const r = board()?.runs[item.runId!];
              const q = r?.questions.find((x) => x.id === item.questionId);
              return r && q && q.answer === null && answer.trim()
                ? { kind: "answer", project_id: item.projectId, body: { run_id: r.id, question_id: q.id, answer: answer.trim() } }
                : null;
            }}
          />
        )}
        {item.kind === "approval" && caps?.features.approve && (
          <ControlButton
            label="승인"
            projectId={item.projectId}
            describe={
              <>
                작업 <b>{item.title.replace(/^승인 대기: /, "")}</b>의 실행을 승인합니다. 담당 작업자가 아래 지시대로 실행합니다.
                <div className="break muted" style={{ marginTop: 4 }}>{item.text}</div>
                <div className="muted" style={{ marginTop: 4 }}>거부는 API v1에 없으므로 필요하면 ‘작업 보기’에서 작업을 취소하세요.</div>
              </>
            }
            build={() => {
              const t = board()?.tasks[item.taskId!];
              return t && t.status === "needs_approval" ? { kind: "approve", project_id: item.projectId, body: { task_id: t.id } } : null;
            }}
          />
        )}
        {item.kind === "failure" && caps?.features.retry && (
          <ControlButton
            label="재시도"
            projectId={item.projectId}
            describe={<>실패한 작업을 새 실행 시도로 다시 시작합니다.</>}
            build={() => {
              const t = board()?.tasks[item.taskId!];
              return t && t.controls.retry ? { kind: "retry", project_id: item.projectId, body: { task_id: t.id, expected_run_id: t.currentRunId } } : null;
            }}
          />
        )}
        {item.taskId && <button className="btn small" onClick={() => nav.push({ name: "node", projectId: item.projectId, nodeId: item.taskId! })}>작업 보기</button>}
        {item.runId && item.kind === "failure" && <button className="btn small" onClick={() => nav.push({ name: "result", projectId: item.projectId, runId: item.runId! })}>실패 원인</button>}
      </div>
    </div>
  );
}
