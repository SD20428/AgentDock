// M-03 작업/실행 상세 + 로그, M-05 취소·재시도·관리 AI 중지
import { useMemo } from "react";
import { useNav } from "../App";
import { ENVIRONMENT_NOT_PROVIDED, aiLabel } from "../api/ai";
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
  if (!path) return <Empty>이 항목을 찾을 수 없습니다. 삭제됐거나 이 기기에 허용되지 않았습니다.</Empty>;
  const node = path[path.length - 1];
  const parents = path.slice(1, -1);

  return (
    <>
      <div className="small muted row wrap" style={{ marginBottom: 8 }}>
        <span className="chip" style={{ cursor: "pointer" }} onClick={() => nav.push({ name: "project", projectId })}>{project.name}</span>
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
  const board = useAppState((s) => s.data.boards[task.projectId]);
  const caps = useAppState((s) => s.caps);
  const runs = Object.values(board?.runs ?? {})
    .filter((r) => r.taskId === task.id)
    .sort((a, b) => b.createdAt.localeCompare(a.createdAt));
  const subtasks = Object.values(board?.tasks ?? {}).filter((t) => t.parentTaskId === task.id);
  const current = task.currentRunId ? board?.runs[task.currentRunId] : undefined;
  const fresh = () => store.getState().data.boards[task.projectId]?.tasks[task.id];

  return (
    <>
      <div className="card">
        <div className="row">
          <b className="grow">{task.title}</b>
          <StatusChip status={task.status} />
        </div>
        {task.statusReason && <div className="small muted">{task.statusReason}</div>}
        <dl className="kv small" style={{ marginTop: 8 }}>
          <dt>담당</dt>
          <dd>{placementName(board, task.placementId)}</dd>
          <dt>생성</dt>
          <dd>{task.createdBy === "user" ? "사용자" : task.createdBy === "manager" ? "관리 AI" : "에이전트"} · {relTime(task.createdAt)}</dd>
          <dt>시도</dt>
          <dd>{task.attempts}회</dd>
          <dt>갱신</dt>
          <dd>{relTime(task.updatedAt)}</dd>
        </dl>
        <div className="row wrap" style={{ marginTop: 10 }}>
          {caps?.features.cancel && (
            <ControlButton
              label="작업 취소"
              danger
              projectId={task.projectId}
              disabledReason={task.controls.cancel ? null : task.controls.reason}
              describe={
                <>
                  작업 <b>{task.title}</b>을(를) 취소합니다{current ? <> — 실행 중인 <span className="mono">{current.id}</span>({placementName(board, current.placementId)})도 중지됩니다</> : null}. 하위 작업 처리는 컴퓨터의 프로젝트 정책을 따릅니다.
                </>
              }
              build={() => {
                const t = fresh();
                return t && t.controls.cancel ? { kind: "cancel", project_id: t.projectId, body: { task_id: t.id, expected_run_id: t.currentRunId, reason: "핸드폰에서 취소" } } : null;
              }}
            />
          )}
          {caps?.features.retry && (
            <ControlButton
              label="재시도"
              projectId={task.projectId}
              disabledReason={task.controls.retry ? null : task.controls.reason ?? "실패·취소된 작업만 재시도할 수 있습니다"}
              describe={<>작업 <b>{task.title}</b>을(를) 같은 담당({placementName(board, task.placementId)})의 새 실행 시도로 다시 시작합니다.</>}
              build={() => {
                const t = fresh();
                return t && t.controls.retry ? { kind: "retry", project_id: t.projectId, body: { task_id: t.id, expected_run_id: t.currentRunId } } : null;
              }}
            />
          )}
          {caps?.features.approve && task.status === "needs_approval" && (
            <ControlButton
              label="승인"
              projectId={task.projectId}
              describe={<>작업 <b>{task.title}</b>의 실행을 승인합니다. 담당: {placementName(board, task.placementId)}</>}
              build={() => {
                const t = fresh();
                return t && t.status === "needs_approval" ? { kind: "approve", project_id: t.projectId, body: { task_id: t.id } } : null;
              }}
            />
          )}
          {caps?.features.startTask && (
            <button className="btn small" disabled={!store.canControl} onClick={() => nav.push({ name: "start", projectId: task.projectId, parentTaskId: task.id })}>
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
            <div key={t.id} className="card tap row" onClick={() => nav.push({ name: "node", projectId: t.projectId, nodeId: t.id })}>
              <span className="grow ellipsis">{t.title}</span>
              <StatusChip status={t.status} />
            </div>
          ))}
        </Section>
      )}

      <Section title={`실행 이력 ${runs.length}`}>
        {runs.length === 0 && <div className="small muted">아직 실행되지 않았습니다.</div>}
        {runs.map((r) => (
          <div key={r.id} className="card tap" onClick={() => nav.push({ name: "node", projectId: r.projectId, nodeId: r.id })}>
            <div className="row">
              <span className="grow">시도 {r.attempt} · {r.agent || placementName(board, r.placementId)}</span>
              <StatusChip status={r.status} />
            </div>
            <div className="small muted">
              {relTime(r.startedAt ?? r.createdAt)}
              {r.endedAt ? ` → ${relTime(r.endedAt)}` : ""}
              {r.result.report || r.result.collected ? " · 결과 있음" : ""}
            </div>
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
  const board = useAppState((s) => s.data.boards[run.projectId]);
  const caps = useAppState((s) => s.caps);
  const task = run.taskId ? board?.tasks[run.taskId] : undefined;
  const isCurrent = !!task && task.currentRunId === run.id;
  const active = run.status === "running" || run.status === "starting";
  const hasResult = !!(run.result.report || run.result.collected);
  const openQuestions = run.questions.filter((q) => q.answer === null).length;

  return (
    <>
      <div className="card">
        <div className="row">
          <b className="grow">{run.kind === "manager_turn" ? "관리 AI 턴" : `실행 시도 ${run.attempt}`}</b>
          <StatusChip status={run.status} />
        </div>
        {run.statusReason && <div className="small muted">{run.statusReason}</div>}
        <dl className="kv small" style={{ marginTop: 8 }}>
          <dt>에이전트</dt>
          <dd>{run.agent || placementName(board, run.placementId)} · {aiLabel(run.runtime).text}</dd>
          <dt>실행 환경</dt>
          <dd className="muted">{ENVIRONMENT_NOT_PROVIDED}</dd>
          <dt>ID</dt>
          <dd className="mono">{run.id}</dd>
          <dt>시작</dt>
          <dd>{relTime(run.startedAt)}</dd>
          <dt>종료</dt>
          <dd>{run.endedAt ? `${relTime(run.endedAt)} · 종료 코드 ${run.exitCode ?? "알 수 없음"}` : "-"}</dd>
          {task && (<><dt>작업</dt><dd>{task.title}{isCurrent ? "" : " (현재 실행 아님)"}</dd></>)}
        </dl>
        {run.status === "completed" && <div className="small muted" style={{ marginTop: 6 }}>프로세스 종료는 목표 달성과 다릅니다. 결과와 검증 기록을 확인하세요.</div>}
        {openQuestions > 0 && <div className="small" style={{ marginTop: 6, color: "var(--warn)" }}>답변을 기다리는 질문 {openQuestions}개 — ‘확인 필요’ 탭에서 답할 수 있습니다.</div>}
        {run.plan.length > 0 && (
          <details style={{ marginTop: 6 }}>
            <summary className="small">계획 {run.plan.length}단계</summary>
            <ol className="small" style={{ paddingLeft: 18 }}>{run.plan.map((p, i) => <li key={i}>{p}</li>)}</ol>
          </details>
        )}
        <div className="row wrap" style={{ marginTop: 10 }}>
          {hasResult && <button className="btn small primary" onClick={() => nav.push({ name: "result", projectId: run.projectId, runId: run.id })}>결과 보기</button>}
          {task && <button className="btn small" onClick={() => nav.push({ name: "node", projectId: run.projectId, nodeId: task.id })}>작업으로</button>}
          {run.kind === "manager_turn" && caps?.features.stopManager && active && (
            <ControlButton
              label="관리 AI 중지"
              danger
              projectId={run.projectId}
              describe={<>이 프로젝트에서 실행 중인 관리 AI 턴을 모두 중지합니다. 이미 만든 작업은 그대로 남습니다.</>}
              build={() => ({ kind: "stop_manager", project_id: run.projectId, body: {} })}
            />
          )}
          {run.kind === "task" && task && caps?.features.cancel && isCurrent && (
            <ControlButton
              label="작업 취소"
              danger
              projectId={run.projectId}
              disabledReason={task.controls.cancel ? null : task.controls.reason}
              describe={<>API v1은 개별 실행이 아닌 작업 단위로 취소합니다. 작업 <b>{task.title}</b>과 이 실행을 중지합니다.</>}
              build={() => {
                const t = store.getState().data.boards[run.projectId]?.tasks[task.id];
                return t && t.controls.cancel && t.currentRunId === run.id ? { kind: "cancel", project_id: t.projectId, body: { task_id: t.id, expected_run_id: t.currentRunId, reason: "핸드폰에서 취소" } } : null;
              }}
            />
          )}
        </div>
      </div>
      <Section title="로그">
        <LogView run={run} />
      </Section>
    </>
  );
}
