// M-03 작업 트리 (메인 관리 AI → 작업 → 하위 작업 / 실행 → 서브에이전트)
import { useEffect, useMemo, useState } from "react";
import { useNav } from "../App";
import { Empty, StatusChip, relTime } from "../components/ui";
import { buildTree, type TreeNode } from "../state/data";
import { useAppState, useAppStore } from "../state/useStore";

export function ProjectScreen({ projectId }: { projectId: string }) {
  const store = useAppStore();
  const nav = useNav();
  const project = useAppState((s) => s.data.projects[projectId]);
  const board = useAppState((s) => s.data.boards[projectId]);
  const online = useAppState((s) => s.conn.status === "online");
  const caps = useAppState((s) => s.caps);
  const [open, setOpen] = useState<Record<string, boolean>>({});

  useEffect(() => {
    if (online) void store.loadBoard(projectId);
  }, [online, projectId, store]);

  const tree = useMemo(() => (project && board ? buildTree(project, board) : null), [project, board]);
  if (!project) return <Empty>프로젝트를 찾을 수 없습니다. 권한이 없거나 삭제됐을 수 있습니다.</Empty>;

  const canControl = store.canControl;
  return (
    <>
      <div className="card">
        <b>{project.name}</b>
        <div className="small muted">{project.description}</div>
        <div className="small muted">작업 트리 수신 {relTime(board?.receivedAt)}{board?.omittedRuns ? ` · 오래된 실행 시도 ${board.omittedRuns}개는 생략됨` : ""}</div>
        <div className="row wrap" style={{ marginTop: 8 }}>
          {caps?.features.goal && (
            <button className="btn small primary" disabled={!project.manager} onClick={() => nav.push({ name: "goal", projectId })}>
              관리 AI에 목표 전달
            </button>
          )}
          {caps?.features.startTask && (
            <button className="btn small" disabled={!canControl} onClick={() => nav.push({ name: "start", projectId, parentTaskId: null })}>
              작업 시작
            </button>
          )}
        </div>
        {!canControl && <div className="small muted" style={{ marginTop: 6 }}>{online ? "조회 전용 기기입니다." : "오프라인: 목표는 초안으로 저장만 할 수 있습니다."}</div>}
      </div>
      {!tree && <Empty>{online ? "작업 트리를 불러오는 중…" : "이 프로젝트의 작업 트리를 받은 적이 없습니다. 연결 후 다시 여세요."}</Empty>}
      {tree && (
        <div className="card" style={{ padding: "0 8px" }}>
          <Node node={tree} depth={0} open={open} setOpen={setOpen} onOpen={(n) => n.kind !== "manager" && nav.push({ name: "node", projectId, nodeId: n.id })} />
        </div>
      )}
    </>
  );
}

function Node({
  node,
  depth,
  open,
  setOpen,
  onOpen,
}: {
  node: TreeNode;
  depth: number;
  open: Record<string, boolean>;
  setOpen: (f: (o: Record<string, boolean>) => Record<string, boolean>) => void;
  onOpen: (n: TreeNode) => void;
}) {
  // Default: first two levels expanded.
  const isOpen = open[node.id] ?? depth < 2;
  const has = node.children.length > 0;
  return (
    <>
      <div className="tree-node" style={{ paddingLeft: Math.min(depth, 6) * 14 }}>
        <button className="tw" aria-label={isOpen ? "접기" : "펼치기"} disabled={!has} onClick={() => setOpen((o) => ({ ...o, [node.id]: !isOpen }))}>
          {has ? (isOpen ? "▾" : "▸") : "·"}
        </button>
        <div className="lbl" onClick={() => onOpen(node)}>
          <div className="ellipsis">{node.kind === "manager" ? <b>{node.label}</b> : node.label}</div>
          {node.task?.statusReason && <div className="small muted ellipsis">{node.task.statusReason}</div>}
        </div>
        <StatusChip status={node.status} />
      </div>
      {isOpen && node.children.map((c) => <Node key={c.id} node={c} depth={depth + 1} open={open} setOpen={setOpen} onOpen={onOpen} />)}
    </>
  );
}
