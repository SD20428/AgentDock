// M-04 보낸 요청의 처리 상태 (응답 유실 복구 포함)
import { RequestLine } from "../components/Control";
import { Empty } from "../components/ui";
import { useAppState, useAppStore } from "../state/useStore";

const KIND: Record<string, string> = {
  goal: "목표 전달",
  start_task: "작업 시작",
  cancel: "작업 취소",
  retry: "재시도",
  answer: "답변",
  approve: "승인",
  stop_manager: "관리 AI 중지",
};

export function RequestsScreen() {
  const store = useAppStore();
  const pending = useAppState((s) => s.pending);
  const projects = useAppState((s) => s.data.projects);
  const online = useAppState((s) => s.conn.status === "online");
  const list = [...pending].sort((a, b) => b.createdAt.localeCompare(a.createdAt));
  if (list.length === 0) return <Empty>최근 24시간 동안 보낸 요청이 없습니다.</Empty>;
  return (
    <>
      <div className="row" style={{ marginBottom: 8 }}>
        <span className="grow small muted">최근 24시간 동안 이 핸드폰에서 보낸 요청</span>
        <button className="btn small" disabled={!online} onClick={() => void store.checkPending()}>상태 확인</button>
      </div>
      {list.map((p) => (
        <div key={p.request.request_id}>
          <div className="small row">
            <b>{KIND[p.request.kind] ?? p.request.kind}</b>
            <span className="grow muted ellipsis">{projects[p.request.project_id]?.name ?? p.request.project_id}</span>
            <span className="muted">{new Date(p.createdAt).toLocaleTimeString("ko-KR")}</span>
          </div>
          <RequestLine p={p} />
        </div>
      ))}
    </>
  );
}
