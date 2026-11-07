import { useEffect, useState } from "react";
import { api, errorText } from "../../services/api";
import { nextAction, RUN_STATUS_LABEL, type TreeNode } from "../../lib/projectTree";
import { formatDateTime } from "../../lib/status";
import { useApp } from "../../stores/AppStore";
import type { Board, MergePreview, Placement, Question, Run, Task } from "../../types";
import { AgentTimeline } from "../AgentViews";
import { TaskForm } from "./TaskForm";
import { btn, btnDanger, btnPrimary, btnSm, input, Msg, Pre, RunPill, Section, short, TaskPill } from "./ui";

type M = { ok: boolean; text: string } | null;

function useAct(reload: () => void) {
  const [busy, setBusy] = useState(false);
  const [msg, setMsg] = useState<M>(null);
  const act = async (label: string, f: () => Promise<unknown>) => {
    setBusy(true);
    setMsg(null);
    try {
      const r = await f();
      setMsg({ ok: true, text: typeof r === "string" && r ? `${label}: ${r}` : `${label} 완료` });
      reload();
    } catch (e) {
      setMsg({ ok: false, text: `${label} 실패: ${errorText(e)}` });
    } finally {
      setBusy(false);
    }
  };
  return { busy, msg, setMsg, act };
}

function QuestionBox({ run, q, reload }: { run: Run; q: Question; reload: () => void }) {
  const [a, setA] = useState("");
  const { busy, msg, act } = useAct(reload);
  return (
    <div className="rounded border border-amber-800 bg-amber-950/30 p-2 text-sm" data-question={q.id}>
      <div className="text-amber-200">❓ {q.text}</div>
      {q.answer ? (
        <div className="mt-1 text-xs text-slate-300">답변: {q.answer}</div>
      ) : (
        <div className="mt-1 flex gap-2">
          <input className={input} value={a} onChange={(e) => setA(e.target.value)} placeholder="답변" />
          <button type="button" className={btnPrimary} disabled={busy || !a.trim()} onClick={() => act("답변", () => api.answerQuestion(run.id, q.id, a))}>
            답변 보내기
          </button>
        </div>
      )}
      <Msg m={msg} />
    </div>
  );
}

/** AI report and what AgentDock collected, kept visibly apart. */
export function ResultView({ run }: { run: Run }) {
  const r = run.result;
  if (!r) return <div className="text-xs text-slate-500">아직 결과가 없습니다.</div>;
  const c = r.collected;
  return (
    <div className="grid grid-cols-1 gap-2 xl:grid-cols-2" data-run-result={run.id}>
      <div className="rounded border border-slate-800 p-2">
        <div className="mb-1 text-[11px] font-semibold text-violet-300">AI 보고 {r.reported ? `(${r.outcome})` : "— report_result 없음"}</div>
        {r.reported ? (
          <div className="space-y-1 text-xs text-slate-300">
            <p className="whitespace-pre-wrap">{r.summary}</p>
            {r.verification.map((v, i) => (
              <div key={i} className="font-mono text-[11px]">
                {v.passed === false ? "✗" : v.passed ? "✓" : "·"} {v.command} → {v.result}
              </div>
            ))}
            {r.artifacts.length > 0 && <div>산출물: {r.artifacts.join(", ")}</div>}
            {r.remaining_issues.map((x, i) => (
              <div key={i} className="text-amber-300">
                남은 문제: {x}
              </div>
            ))}
          </div>
        ) : (
          <p className="text-xs text-slate-500">작업자가 결과를 보고하지 않았습니다. 아래 수집 결과와 마지막 출력을 확인하세요.</p>
        )}
      </div>
      <div className="rounded border border-slate-800 p-2">
        <div className="mb-1 text-[11px] font-semibold text-sky-300">AgentDock 수집</div>
        <div className="space-y-1 text-xs text-slate-300">
          <div>
            종료 코드 {c.exit_code ?? "?"} · 세션 {c.session_state ?? "?"} · 도구 호출 {c.tool_calls} (실패 {c.tool_failures}){c.runtime_error ? " · 런타임 오류 보고" : ""}
          </div>
          {c.changed_files.length > 0 && (
            <div className="font-mono text-[11px]">
              {c.changed_files.map((f) => (
                <div key={f.path}>
                  {f.status} {f.path}
                </div>
              ))}
            </div>
          )}
          {c.commits.map((x) => (
            <div key={x} className="font-mono text-[11px] text-emerald-300">
              커밋 {x}
            </div>
          ))}
          {c.commands.length > 0 && (
            <details>
              <summary className="cursor-pointer text-slate-400">실행한 명령 {c.commands.length}개 (런타임 보고)</summary>
              {c.commands.map((v, i) => (
                <div key={i} className="font-mono text-[11px]">
                  {v.passed === false ? "✗" : "✓"} {v.command.slice(0, 300)} → {v.result}
                </div>
              ))}
            </details>
          )}
          {c.final_text && (
            <details open={!r.reported}>
              <summary className="cursor-pointer text-slate-400">마지막 출력</summary>
              <Pre text={c.final_text} />
            </details>
          )}
        </div>
      </div>
    </div>
  );
}

function RunBody({ run, board, reload, compact }: { run: Run; board: Board; reload: () => void; compact?: boolean }) {
  const { sessionById, navigate } = useApp();
  const s = run.session_id ? sessionById.get(run.session_id) : undefined;
  const { busy, msg, act } = useAct(reload);
  const prev = run.previous_run_id ? board.runs.find((r) => r.id === run.previous_run_id) : undefined;
  const active = run.status === "running" || run.status === "starting";
  return (
    <div className="flex flex-col gap-2" data-run={run.id}>
      <div className="flex flex-wrap items-center gap-2 text-xs text-slate-400">
        <RunPill status={run.status} />
        <span>
          실행 {short(run.id)} · 시도 {run.attempt} · {run.trigger}
        </span>
        {run.status_reason && <span className="text-slate-500">{run.status_reason}</span>}
        <span className="ml-auto flex gap-1">
          {run.session_id && (
            <button type="button" className={btnSm} onClick={() => navigate("sessions", run.session_id)}>
              세션 로그 열기
            </button>
          )}
          {active && run.session_id && (
            <button type="button" className={btnSm} disabled={busy} onClick={() => act("실행 중지", () => api.stopSession(run.session_id!))}>
              중지
            </button>
          )}
        </span>
      </div>
      <div className="grid grid-cols-[auto_1fr] gap-x-3 gap-y-0.5 text-xs">
        <span className="text-slate-500">작업 경로</span>
        <code className="truncate text-slate-300">{run.cwd ?? "—"}</code>
        <span className="text-slate-500">브랜치</span>
        <code className="text-slate-300">{run.kind === "manager_turn" ? "— (관리 AI: 프로젝트 폴더 읽기 전용)" : run.branch ?? "(공유 경로)"}</code>
        <span className="text-slate-500">시작 / 종료</span>
        <span className="text-slate-300">
          {run.started_at ? formatDateTime(run.started_at) : "—"} / {run.ended_at ? formatDateTime(run.ended_at) : "—"}
        </span>
        <span className="text-slate-500">정의 스냅샷</span>
        <span className="text-slate-300">
          {run.snapshot.name} · {run.snapshot.runtime}
          {run.snapshot.model ? ` · ${run.snapshot.model}` : ""} · 권한 {run.snapshot.permission_mode}
          {run.snapshot.asset_id ? ` · 보관함 정의 ${short(run.snapshot.asset_id)} (수정 ${run.snapshot.asset_updated_at ? formatDateTime(run.snapshot.asset_updated_at) : "?"})` : ""}
          {run.snapshot.conversion ? ` · ${run.snapshot.conversion}` : ""}
        </span>
        {run.resumed_from && (
          <>
            <span className="text-slate-500">대화</span>
            <span className="text-slate-300">이전 대화 {short(run.resumed_from)} 이어서 (--resume)</span>
          </>
        )}
        {prev && (
          <>
            <span className="text-slate-500">이전 시도</span>
            <span className="text-slate-300">
              {short(prev.id)} · {RUN_STATUS_LABEL[prev.status]} {prev.status_reason}
            </span>
          </>
        )}
      </div>
      {run.questions.map((q) => (
        <QuestionBox key={q.id} run={run} q={q} reload={reload} />
      ))}
      {run.plan.length > 0 && (
        <ol className="list-decimal pl-5 text-xs text-slate-300">
          {run.plan.map((p, i) => (
            <li key={i}>{p}</li>
          ))}
        </ol>
      )}
      {run.kind === "task" && <ResultView run={run} />}
      {run.kind === "manager_turn" && run.result?.collected.final_text && <Pre text={run.result.collected.final_text} max="max-h-96" />}
      {!compact && (
        <details>
          <summary className="cursor-pointer text-xs text-slate-400">런타임에 전달한 입력</summary>
          <Pre text={run.prompt} />
          {run.snapshot.definition && (
            <>
              <div className="mt-1 text-[11px] text-slate-500">정의 (스냅샷)</div>
              <Pre text={run.snapshot.definition} max="max-h-40" />
            </>
          )}
        </details>
      )}
      {s && !compact && (
        <details>
          <summary className="cursor-pointer text-xs text-slate-400">이벤트 타임라인</summary>
          <AgentTimeline s={s} limit={80} />
        </details>
      )}
      <Msg m={msg} />
    </div>
  );
}

function MergeReview({ board, task, reload }: { board: Board; task: Task; reload: () => void }) {
  const [target, setTarget] = useState("");
  const [pv, setPv] = useState<MergePreview | null>(null);
  const { busy, msg, setMsg, act } = useAct(reload);
  useEffect(() => {
    api.repoOverview(board.project.id).then((o) => setTarget((t) => t || o.branch || "main")).catch(() => {});
  }, [board.project.id]);
  if (!task.branch) return null;
  return (
    <Section title="통합 검토 (작업 브랜치 → 대상 브랜치)">
      <div className="flex gap-2">
        <input className={`${input} font-mono`} value={target} onChange={(e) => setTarget(e.target.value)} placeholder="대상 브랜치" />
        <button
          type="button"
          className={btn}
          disabled={busy || !target}
          onClick={async () => {
            setMsg(null);
            try {
              setPv(await api.mergePreview(board.project.id, task.branch!, target));
            } catch (e) {
              setMsg({ ok: false, text: errorText(e) });
            }
          }}
        >
          미리보기
        </button>
      </div>
      {pv && (
        <div className="mt-2 space-y-1 text-xs text-slate-300" data-merge-preview>
          <div>
            커밋 {pv.commits.length}개 · 파일 {pv.files.length}개 · 충돌 예측: {pv.conflicts === null ? "확인 불가 (git 2.38 미만)" : pv.conflicts.length === 0 ? "없음" : <b className="text-rose-300">{pv.conflicts.join(", ")}</b>}
          </div>
          <div className="font-mono text-[11px]">{pv.commits.join("\n")}</div>
          <div className="font-mono text-[11px] text-slate-400">{pv.files.map((f) => `${f.status} ${f.path}`).join("\n")}</div>
          {!pv.target_checked_out && <div className="text-amber-300">프로젝트 폴더에 '{pv.target}'가 체크아웃되어 있지 않아 통합할 수 없습니다 (Git 탭에서 전환).</div>}
          {pv.target_dirty > 0 && <div className="text-amber-300">프로젝트 폴더에 커밋되지 않은 변경 {pv.target_dirty}개 — 사용자 변경 보호를 위해 통합하지 않습니다.</div>}
          <button
            type="button"
            className={btnPrimary}
            disabled={busy || !pv.target_checked_out || pv.target_dirty > 0 || pv.commits.length === 0}
            onClick={() => act("통합(merge --no-ff)", () => api.mergeBranch(board.project.id, pv.branch, pv.target))}
          >
            {pv.branch} → {pv.target} 통합
          </button>
        </div>
      )}
      <Msg m={msg} />
    </Section>
  );
}

function TaskBody({ board, node, reload, onSelect }: { board: Board; node: Extract<TreeNode, { kind: "task" }>; reload: () => void; onSelect: (id: string) => void }) {
  const t = node.task;
  const { busy, msg, act } = useAct(reload);
  const [adding, setAdding] = useState(false);
  const [deps, setDeps] = useState<string[] | null>(null);
  const workers = board.placements.filter((p) => p.role === "worker" && !p.retired_at);
  const latest = node.runs[node.runs.length - 1];
  const others = board.tasks.filter((x) => x.id !== t.id);
  const canRetry = ["failed", "cancelled", "unknown", "needs_input", "blocked"].includes(t.status);
  const canCancel = !["completed", "failed", "cancelled"].includes(t.status);
  const creator = t.created_by === "manager" ? "관리 AI" : t.created_by === "agent" ? "작업자(하위 위임)" : "사용자";
  return (
    <div className="flex flex-col gap-3" data-task-detail={t.id}>
      <div className="flex flex-wrap items-center gap-2">
        <h2 className="text-base font-semibold text-slate-100">{t.title}</h2>
        <TaskPill status={t.status} />
        <span className="text-xs text-slate-500">{t.status_reason}</span>
      </div>
      {nextAction(t, node.runs) && (
        <div className="rounded border border-sky-900 bg-sky-950/20 px-2 py-1 text-xs text-sky-200" data-testid="next-action">
          다음 행동: {nextAction(t, node.runs)}
        </div>
      )}
      <div className="flex flex-wrap gap-2">
        {t.status === "needs_approval" && (
          <button type="button" className={btnPrimary} disabled={busy} onClick={() => act("승인", () => api.approveTask(t.id))}>
            승인하고 실행
          </button>
        )}
        {canRetry && (
          <button type="button" className={btn} disabled={busy} onClick={() => act("재시도", () => api.retryTask(t.id))}>
            재시도 (새 실행)
          </button>
        )}
        {canCancel && (
          <button
            type="button"
            className={btnDanger}
            disabled={busy}
            onClick={() =>
              act("취소", async () => {
                const r = await api.cancelTask(t.id);
                return `취소 ${r.cancelled.length} · 중지한 실행 ${r.stopped_runs.length} · 유지한 하위 작업 ${r.kept.length} · 이미 종료 ${r.already_finished.length}`;
              })
            }
          >
            취소
          </button>
        )}
        <button type="button" className={btn} onClick={() => setAdding((x) => !x)}>
          하위 작업 추가
        </button>
      </div>
      <Msg m={msg} />
      {adding && (
        <Section title="하위 작업">
          <TaskForm board={board} parentId={t.id} onCreated={(nt) => (setAdding(false), reload(), onSelect(nt.id))} onCancel={() => setAdding(false)} />
        </Section>
      )}
      <div className="grid grid-cols-[auto_1fr] gap-x-3 gap-y-1 text-xs">
        <span className="text-slate-500">담당</span>
        <span className="flex items-center gap-2 text-slate-300">
          {node.assignee ? `${node.assignee.name}${node.assignee.generic ? " (범용)" : ""} · ${node.assignee.runtime}` : "미지정"}
          {!["running", "completed"].includes(t.status) && workers.length > 0 && (
            <select className="rounded border border-slate-700 bg-slate-950 px-1 text-xs" value="" onChange={(e) => e.target.value && act("담당 변경", () => api.assignTask(t.id, e.target.value))}>
              <option value="">담당 변경…</option>
              {workers.map((w) => (
                <option key={w.id} value={w.id}>
                  {w.name}
                </option>
              ))}
            </select>
          )}
        </span>
        <span className="text-slate-500">생성</span>
        <span className="text-slate-300">
          {creator}
          {t.created_by_run ? ` · 실행 ${short(t.created_by_run)}` : ""} · {formatDateTime(t.created_at)} · 깊이 {t.depth}
        </span>
        <span className="text-slate-500">격리</span>
        <span className="text-slate-300">
          {t.isolation === "worktree" ? "작업 전용 worktree" : "공유 경로 (직렬 실행)"}
          {t.branch && (
            <>
              {" "}
              · <code>{t.branch}</code>
            </>
          )}
          {t.worktree_path && (
            <>
              {" "}
              · <code className="break-all">{t.worktree_path}</code>
            </>
          )}
        </span>
        <span className="text-slate-500">선행 작업</span>
        <span className="text-slate-300">
          {deps === null ? (
            <>
              {t.depends_on.length === 0
                ? "없음"
                : t.depends_on.map((d) => {
                    const x = board.tasks.find((y) => y.id === d);
                    return (
                      <button key={d} type="button" className="mr-2 underline" onClick={() => onSelect(d)}>
                        {x ? `${x.title} (${x.status})` : short(d)}
                      </button>
                    );
                  })}
              {t.status !== "running" && t.status !== "completed" && (
                <button type="button" className={btnSm} onClick={() => setDeps(t.depends_on)}>
                  편집
                </button>
              )}
            </>
          ) : (
            <span className="flex flex-col gap-1">
              {others.map((o) => (
                <label key={o.id} className="flex items-center gap-1">
                  <input type="checkbox" checked={deps.includes(o.id)} onChange={(e) => setDeps((d) => (e.target.checked ? [...(d ?? []), o.id] : (d ?? []).filter((x) => x !== o.id)))} />
                  {o.title}
                </label>
              ))}
              <span className="flex gap-1">
                <button type="button" className={btnSm} onClick={() => act("선행 작업 저장", () => api.setTaskDependencies(t.id, deps)).then(() => setDeps(null))}>
                  저장
                </button>
                <button type="button" className={btnSm} onClick={() => setDeps(null)}>
                  취소
                </button>
              </span>
            </span>
          )}
        </span>
        <span className="text-slate-500">시도</span>
        <span className="text-slate-300">
          {t.attempts}회{t.manager_retries > 0 ? ` (관리 AI 재시도 ${t.manager_retries})` : ""}
        </span>
      </div>
      <Section title="지시">
        <Pre text={t.instructions} max="max-h-48" />
        {t.acceptance && (
          <>
            <div className="mt-2 text-[11px] text-slate-500">완료 조건</div>
            <Pre text={t.acceptance} max="max-h-32" />
          </>
        )}
        {t.constraints && (
          <>
            <div className="mt-2 text-[11px] text-slate-500">제약</div>
            <Pre text={t.constraints} max="max-h-32" />
          </>
        )}
      </Section>
      {latest && (
        <Section title={`최근 실행 (시도 ${latest.attempt})`}>
          <RunBody run={latest} board={board} reload={reload} compact />
          <button type="button" className={`${btnSm} mt-2`} onClick={() => onSelect(latest.id)}>
            실행 상세
          </button>
        </Section>
      )}
      <MergeReview board={board} task={t} reload={reload} />
    </div>
  );
}

function ManagerBody({ board, placement, turns, reload }: { board: Board; placement: Placement; turns: Run[]; reload: () => void }) {
  const { busy, msg, act } = useAct(reload);
  const list = [...turns].reverse();
  return (
    <div className="flex flex-col gap-3" data-manager-detail={placement.id}>
      <div className="flex flex-wrap items-center gap-2">
        <h2 className="text-base font-semibold text-slate-100">{placement.name}</h2>
        <span className="text-xs text-slate-400">
          메인 관리 AI · {placement.runtime}
          {placement.model ? ` · ${placement.model}` : ""} · {board.manager_busy ? "턴 실행 중" : "대기"}
        </span>
        {board.manager_busy && (
          <button type="button" className={`${btnSm} ml-auto`} disabled={busy} onClick={() => act("관리 AI 중지", () => api.stopManager(board.project.id))}>
            현재 턴 중지
          </button>
        )}
      </div>
      {placement.role_description && <p className="text-sm text-slate-400">{placement.role_description}</p>}
      <div className="text-[11px] text-slate-500">
        관리 AI 정의와 실행은 분리되어 있습니다: 이 배치는 프로세스가 아니며, 턴은 목표·답변·결과가 도착할 때만 실행됩니다.
        {placement.runtime_session_id ? ` 대화 ${short(placement.runtime_session_id)}를 이어갑니다.` : ""}
      </div>
      <Msg m={msg} />
      {list.length === 0 && <div className="text-sm text-slate-500">아직 턴이 없습니다. 위에서 목표를 보내세요.</div>}
      {list.map((r) => (
        <Section key={r.id} title={`턴 ${formatDateTime(r.created_at)} · ${r.trigger === "message" ? "사용자 메시지" : r.trigger === "answer" ? "답변" : "결과 후속 처리"}`}>
          <RunBody run={r} board={board} reload={reload} />
        </Section>
      ))}
    </div>
  );
}

function ProjectBody({ board, reload }: { board: Board; reload: () => void }) {
  const { busy, msg, act } = useAct(reload);
  const pending = board.inbox.filter((d) => !d.consumed_by);
  const dead = pending.filter((d) => d.dead);
  return (
    <div className="flex flex-col gap-3">
      <h2 className="text-base font-semibold text-slate-100">{board.project.name}</h2>
      {board.project.config.description && <p className="text-sm text-slate-400">{board.project.config.description}</p>}
      <Section
        title={`관리 AI 받은 편지함 (미전달 ${pending.length})`}
        actions={
          dead.length > 0 && (
            <button type="button" className={btnSm} disabled={busy} onClick={() => act("다시 전달", () => api.requeueInbox(board.project.id))}>
              실패 항목 다시 전달 ({dead.length})
            </button>
          )
        }
      >
        <ul className="max-h-96 space-y-1 overflow-y-auto text-xs">
          {board.inbox.length === 0 && <li className="text-slate-600">없음</li>}
          {[...board.inbox].reverse().map((d) => (
            <li key={d.id} className="rounded border border-slate-800 p-1.5">
              <div className="flex gap-2 text-slate-400">
                <span>{d.kind === "result" ? "작업 결과" : d.kind === "answer" ? "답변" : d.kind === "support" ? "AI 지원 진단 (참고)" : "사용자 메시지"}</span>
                <span>{formatDateTime(d.created_at)}</span>
                <span className="ml-auto">
                  {d.consumed_by ? `전달됨 → 턴 ${short(d.consumed_by)}` : d.dead ? `전달 실패 ${d.failed_attempts}회 (중단)` : board.project.config.manager_placement_id ? "전달 대기" : "관리 AI 없음 — 보관"}
                </span>
              </div>
              <div className="line-clamp-3 whitespace-pre-wrap text-slate-300">{d.text}</div>
            </li>
          ))}
        </ul>
      </Section>
      <Msg m={msg} />
    </div>
  );
}

export function NodeDetail({ board, node, reload, onSelect }: { board: Board; node: TreeNode | null; reload: () => void; onSelect: (id: string) => void }) {
  if (!node) return <div className="text-sm text-slate-500">트리에서 노드를 선택하세요.</div>;
  switch (node.kind) {
    case "project":
      return <ProjectBody board={board} reload={reload} />;
    case "manager":
      return <ManagerBody board={board} placement={node.placement} turns={node.turns} reload={reload} />;
    case "task":
      return <TaskBody board={board} node={node} reload={reload} onSelect={onSelect} />;
    case "run": {
      const t = board.tasks.find((x) => x.id === node.run.task_id);
      return (
        <div className="flex flex-col gap-2">
          <h2 className="text-base font-semibold text-slate-100">
            실행 {short(node.run.id)} {t && <span className="text-sm font-normal text-slate-400">· 작업 {t.title}</span>}
          </h2>
          <RunBody run={node.run} board={board} reload={reload} />
        </div>
      );
    }
  }
}
