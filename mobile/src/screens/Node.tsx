// M-03 작업/실행 상세 + 로그, M-05 중지·재시도
import { useMemo } from "react";
import { useNav } from "../App";
import type { Run, Task } from "../api/contract";
import { ControlButton } from "../components/Control";
import { LogView } from "../components/LogView";
import { Empty, Section, StatusChip, relTime } from "../components/ui";
import { buildTree, findPath, placementName } from "../state/data";
import { useAppState, useAppStore } from "../state/useStore";

export function NodeScreen({ projectId, nodeId }: { projectId: string; nodeId: string }) {
  const nav = useNav();
  const project = useAppState((s) => s.data.projects[projectId]);
  const board = useAppState((s) => s.data.boards[projectId]);
  const path = useMemo(() => (project && board ? findPath(buildTree(project, board), nodeId) : null), [project, board, nodeId]);
  if (!project || !board) return <Empty>데이터가 없습니다. 프로젝트를 다시 여세요.</Empty>;
  if (!path) return <Empty>이 항목을 찾을 수 없습니다. 삭제됐거나 이 기기에 공유되지 않았습니다.</Empty>;
  const node = path[path.length - 1];
  const parents = path.slice(1, -1);

  return (
    <>
      <div className="small muted row wrap" style={{ marginBottom: 8 }}>
        <span className="chip tap" onClick={() => nav.push({ name: "project", projectId })}>{project.name}</span>
        {parents.map((p) => (
          <span key={p.id} className="chip" style={{ cursor: "pointer" }} onClick={() => nav.push({ name: "node", projectId, nodeId: p.id })}>
            ↑ {p.label}
          </span>
        ))}
      </div>
      {node.task && <TaskDetail task={node.task} />}
      {node.run && <RunDetail run={node.run} />}
    </>
  );
}

function TaskDetail({ task }: { task: Task }) {
  const nav = useNav();
  const store = useAppStore();
  const board = useAppState((s) => s.data.boards[task.project_id]);
  const caps = useAppState((s) => s.caps);
  const runs = Object.values(board?.runs ?? {})
    .filter((r) => r.task_id === task.id && !r.parent_run_id)
    .sort((a, b) => b.created_at.localeCompare(a.created_at));
  const subtasks = Object.values(board?.tasks ?? {}).filter((t) => t.parent_task_id === task.id);
  const current = task.current_run_id ? board?.runs[task.current_run_id] : undefined;

  return (
    <>
      <div className="card">
        <div className="row">
          <b className="grow">{task.title}</b>
          <StatusChip status={task.status} />
        </div>
        {task.status_reason && <div className="small muted">{task.status_reason}</div>}
        <dl className="kv small" style={{ marginTop: 8 }}>
          <dt>담당</dt>
          <dd>{placementName(board, task.placement_id)}</dd>
          <dt>생성</dt>
          <dd>{task.created_by === "user" ? "사용자" : task.created_by === "manager" ? "관리 AI" : "에이전트"} · {relTime(task.created_at)}</dd>
          <dt>시도</dt>
          <dd>{task.attempts}회</dd>
          <dt>갱신</dt>
          <dd>{relTime(task.updated_at)}</dd>
        </dl>
        <div className="row wrap" style={{ marginTop: 10 }}>
          {caps?.features.stop && current && (
            <ControlButton
              label="중지"
              danger
              projectId={task.project_id}
              disabledReason={current.controls.stop ? null : current.controls.reason ?? "중지할 수 없는 실행입니다"}
              describe={<>실행 <b className="mono">{current.id}</b> ({placementName(board, current.placement_id)})을 중지합니다. 하위 작업 처리 방식은 컴퓨터의 프로젝트 정책을 따릅니다.</>}
              build={() => {
                const r = store.getState().data.boards[task.project_id]?.runs[current.id];
                return r && r.controls.stop ? { kind: "stop", project_id: task.project_id, expected_version: r.version, body: { run_id: r.id } } : null;
              }}
            />
          )}
          {caps?.features.retry && (
            <ControlButton
              label="재시도"
              projectId={task.project_id}
              disabledReason={task.controls.retry ? null : task.controls.reason ?? "현재 상태에서는 재시도할 수 없습니다"}
              describe={<>작업 <b>{task.title}</b>을(를) 같은 담당({placementName(board, task.placement_id)})으로 새 실행(시도 {task.attempts + 1})으로 다시 시작합니다.</>}
              build={() => {
                const t = store.getState().data.boards[task.project_id]?.tasks[task.id];
                return t && t.controls.retry ? { kind: "retry", project_id: task.project_id, expected_version: t.version, body: { task_id: t.id, run_id: t.current_run_id } } : null;
              }}
            />
          )}
          {caps?.features.start_task && (
            <button className="btn small" disabled={!store.canControl} onClick={() => nav.push({ name: "start", projectId: task.project_id, parentTaskId: task.id })}>
              하위 작업 추가
            </button>
          )}
        </div>
      </div>

      <Section title="작업 지시">
        <div className="card small break">{task.instructions || "(없음)"}</div>
        {task.acceptance && <div className="card small break"><b>완료 조건</b>{"\n"}{task.acceptance}</div>}
        {task.constraints && <div className="card small break"><b>제약</b>{"\n"}{task.constraints}</div>}
      </Section>

      {subtasks.length > 0 && (
        <Section title={`하위 작업 ${subtasks.length}`}>
          {subtasks.map((t) => (
            <div key={t.id} className="card tap row" onClick={() => nav.push({ name: "node", projectId: t.project_id, nodeId: t.id })}>
              <span className="grow ellipsis">{t.title}</span>
              <StatusChip status={t.status} />
            </div>
          ))}
        </Section>
      )}

      <Section title={`실행 이력 ${runs.length}`}>
        {runs.length === 0 && <div className="small muted">아직 실행되지 않았습니다.</div>}
        {runs.map((r) => (
          <div key={r.id} className="card tap" onClick={() => nav.push({ name: "node", projectId: r.project_id, nodeId: r.id })}>
            <div className="row">
              <span className="grow">시도 {r.attempt} · {placementName(board, r.placement_id)}</span>
              <StatusChip status={r.status} />
            </div>
            <div className="small muted">{relTime(r.started_at ?? r.created_at)}{r.ended_at ? ` → ${relTime(r.ended_at)}` : ""}</div>
          </div>
        ))}
      </Section>

      {current && (
        <Section title="현재 실행 로그">
          <LogView run={current} />
        </Section>
      )}
    </>
  );
}

function RunDetail({ run }: { run: Run }) {
  const nav = useNav();
  const store = useAppStore();
  const board = useAppState((s) => s.data.boards[run.project_id]);
  const caps = useAppState((s) => s.caps);
  return (
    <>
      <div className="card">
        <div className="row">
          <b className="grow">{run.kind === "manager_turn" ? "관리 AI 턴" : run.parent_run_id ? "서브에이전트 실행" : `실행 시도 ${run.attempt}`}</b>
          <StatusChip status={run.status} />
        </div>
        {run.status_reason && <div className="small muted">{run.status_reason}</div>}
        <dl className="kv small" style={{ marginTop: 8 }}>
          <dt>에이전트</dt>
          <dd>{placementName(board, run.placement_id)}</dd>
          <dt>세션</dt>
          <dd>{run.session_kind === "managed" ? "AgentDock 실행" : "관찰 전용 (제어 불가)"}</dd>
          <dt>ID</dt>
          <dd className="mono">{run.id}</dd>
          <dt>시작</dt>
          <dd>{relTime(run.started_at)}</dd>
          <dt>종료</dt>
          <dd>{run.ended_at ? `${relTime(run.ended_at)} · 종료 코드 ${run.exit_code ?? "알 수 없음"}` : "-"}</dd>
        </dl>
        {run.status === "completed" && <div className="small muted" style={{ marginTop: 6 }}>프로세스 종료는 목표 달성과 다릅니다. 결과와 검증 기록을 확인하세요.</div>}
        <div className="row wrap" style={{ marginTop: 10 }}>
          {run.has_result && <button className="btn small primary" onClick={() => nav.push({ name: "result", projectId: run.project_id, runId: run.id })}>결과 보기</button>}
          {caps?.features.stop && (
            <ControlButton
              label="중지"
              danger
              projectId={run.project_id}
              disabledReason={run.controls.stop ? null : run.controls.reason ?? "중지할 수 없는 실행입니다"}
              describe={<>실행 <b className="mono">{run.id}</b>을 중지합니다.</>}
              build={() => {
                const r = store.getState().data.boards[run.project_id]?.runs[run.id];
                return r && r.controls.stop ? { kind: "stop", project_id: run.project_id, expected_version: r.version, body: { run_id: r.id } } : null;
              }}
            />
          )}
        </div>
        {!run.controls.stop && run.controls.reason && <div className="small muted">{run.controls.reason}</div>}
      </div>
      <Section title="로그">
        <LogView run={run} />
      </Section>
    </>
  );
}
