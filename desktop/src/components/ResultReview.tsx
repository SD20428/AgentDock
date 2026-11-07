import { useCallback, useEffect, useState } from "react";
import { formatDateTime, formatTime } from "../lib/status";
import { api, errorText } from "../services/api";
import { useApp } from "../stores/AppStore";
import type { CommandRun, FileDiff, SessionReview, SessionSnapshot } from "../types";

const VERIFY: Record<SessionReview["verification"]["status"], { label: string; tone: string }> = {
  pass: { label: "통과", tone: "bg-emerald-500/15 text-emerald-300" },
  fail: { label: "실패", tone: "bg-rose-500/15 text-rose-300" },
  not_run: { label: "미실행", tone: "bg-amber-500/15 text-amber-300" },
  unknown: { label: "알 수 없음", tone: "bg-slate-500/20 text-slate-300" },
  not_set: { label: "검증 명령 없음", tone: "bg-slate-500/20 text-slate-400" },
};
const RUN_TONE: Record<CommandRun["status"], string> = { pass: "text-emerald-300", fail: "text-rose-300", unknown: "text-slate-400" };
const RUN_LABEL: Record<CommandRun["status"], string> = { pass: "통과", fail: "실패", unknown: "결과 미수집" };
const ATTR: Record<SessionReview["files"][number]["attribution"], { label: string; tone: string; title: string }> = {
  after_start: { label: "시작 후 변경", tone: "text-sky-300", title: "세션 시작 시점에는 변경이 없던 파일 (같은 작업 공간의 다른 작업이 바꿨을 수도 있음)" },
  before_start: { label: "시작 전부터 변경", tone: "text-slate-500", title: "세션 시작 시 이미 미커밋 변경이 있던 파일 — 이 세션의 성과로 단정하지 않음" },
  unknown: { label: "귀속 불명", tone: "text-amber-300", title: "시작 시점 기록이 잘려 판단할 수 없음" },
  no_baseline: { label: "현재 작업 트리 변경", tone: "text-amber-300", title: "세션 시작 기준점이 없어 이 세션의 변경인지 알 수 없음" },
};
const SOURCE_LABEL: Record<string, string> = { codex_jsonl: "Codex 이벤트", claude_hook: "Claude Code Hook", session_process: "세션 프로세스" };

/** Read-only result review: collected facts vs the user's notes. */
export function ResultReview({ s }: { s: SessionSnapshot }) {
  const { navigate } = useApp();
  const [r, setR] = useState<SessionReview | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [diff, setDiff] = useState<FileDiff | null>(null);
  const [diffErr, setDiffErr] = useState<string | null>(null);
  const load = useCallback(() => {
    setError(null);
    api
      .sessionReview(s.id)
      .then(setR)
      .catch((e) => setError(errorText(e)));
  }, [s.id]);
  useEffect(load, [load, s.state, s.live]);
  const openDiff = async (path: string) => {
    setDiffErr(null);
    setDiff(null);
    try {
      setDiff(await api.sessionFileDiff(s.id, path));
    } catch (e) {
      setDiffErr(errorText(e));
    }
  };
  if (error) return <div className="rounded bg-rose-950/60 px-3 py-1.5 text-sm text-rose-300">결과 검토를 불러오지 못했습니다: {error}</div>;
  if (!r) return <div className="text-sm text-slate-500">불러오는 중…</div>;
  const v = VERIFY[r.verification.status];
  return (
    <div className="flex flex-col gap-4 text-sm" data-result-review={s.id}>
      <div className="flex items-center gap-2">
        <span className="text-xs text-slate-500">읽기 전용 — 저장소를 수정하지 않습니다 (커밋·되돌리기 기능 없음)</span>
        <button type="button" onClick={load} className="ml-auto rounded border border-slate-700 px-2 py-0.5 text-xs text-slate-300 hover:bg-slate-800">
          새로 고침
        </button>
      </div>

      <section className="grid grid-cols-[auto_1fr] gap-x-4 gap-y-1">
        <span className="text-slate-500">작업 경로</span>
        <code className="break-all text-slate-300">{r.cwd ?? "미수집"}</code>
        <span className="text-slate-500">Git</span>
        <span className="text-slate-300">
          {r.toplevel ? (
            <>
              ⎇ {r.branch ?? "detached"} · {r.is_worktree === true ? "연결된 worktree" : r.is_worktree === false ? "원본 작업 트리" : "worktree 여부 미확인"}
            </>
          ) : (
            <span className="text-slate-500">{r.git_error ?? "Git 정보 없음"}</span>
          )}
        </span>
        <span className="text-slate-500">종료 상태</span>
        <span className="text-slate-300">
          {r.live ? "실행 중" : `${r.state} · 종료 코드 ${r.exit_code ?? "미수집"} · ${formatDateTime(r.ended_at)}`}
          <span className="ml-2 text-xs text-slate-500">(종료 코드는 프로세스 결과이며 작업 목표 달성 여부가 아닙니다)</span>
        </span>
        <span className="text-slate-500">기준점</span>
        <span className="text-slate-300">
          {r.baseline
            ? `세션 시작 시 ${formatDateTime(r.baseline.captured_at)} · HEAD ${r.baseline.head?.slice(0, 8) ?? "없음"} · 당시 미커밋 변경 ${r.baseline.dirty.length}개${r.baseline.truncated ? "+" : ""}`
            : "없음 — 아래 변경은 현재 작업 트리 전체이며 이 세션의 변경인지 알 수 없습니다"}
        </span>
      </section>

      {r.shared_sessions.length > 0 && (
        <div className="rounded border border-amber-800/60 bg-amber-950/30 px-3 py-2 text-xs text-amber-200" data-shared-sessions>
          같은 작업 트리에서 같은 시간대에 실행된 다른 세션이 있습니다 — 변경을 이 세션의 성과로 단정할 수 없습니다:{" "}
          {r.shared_sessions.map((o, i) => (
            <button key={o.id} type="button" className="underline" onClick={() => navigate("sessions", o.id)}>
              {i > 0 ? ", " : ""}
              {o.name}
              {o.live ? " (실행 중)" : ""}
            </button>
          ))}
        </div>
      )}

      <section>
        <h3 className="mb-1 font-semibold text-slate-300">검증</h3>
        <div className="flex flex-wrap items-center gap-2">
          <span className={`rounded px-2 py-0.5 text-xs ${v.tone}`} data-verify-status={r.verification.status}>
            {v.label}
          </span>
          {r.verification.command && <code className="text-slate-300">{r.verification.command}</code>}
          <span className="text-xs text-slate-400">{r.verification.reason}</span>
        </div>
        {(r.notes.goal || r.notes.success_criteria) && (
          <div className="mt-2 rounded border border-slate-800 bg-slate-950 p-2 text-xs">
            <div className="mb-1 text-slate-500">사용자 작성 (수집된 결과 아님)</div>
            {r.notes.goal && <div className="text-slate-300">목적: {r.notes.goal}</div>}
            {r.notes.success_criteria && <div className="whitespace-pre-wrap text-slate-300">성공 조건: {r.notes.success_criteria}</div>}
          </div>
        )}
      </section>

      <section>
        <h3 className="mb-1 font-semibold text-slate-300">수집된 명령 실행 ({r.commands.length})</h3>
        {r.commands.length === 0 ? (
          <div className="text-xs text-slate-500">
            {r.collects_commands ? "수집된 명령 실행이 없습니다." : "이 세션은 명령 실행을 수집하지 않습니다 (대화형 터미널 입력은 명령 단위로 기록되지 않음)."}
          </div>
        ) : (
          <ul className="space-y-1 font-mono text-[11px]">
            {r.commands.map((c, i) => (
              <li key={c.event_id ?? i} className="flex gap-2" title={c.evidence}>
                <span className="w-14 shrink-0 tabular-nums text-slate-500">{c.at ? formatTime(c.at) : "—"}</span>
                <span className={`w-20 shrink-0 ${RUN_TONE[c.status]}`}>{RUN_LABEL[c.status]}</span>
                <span className="w-28 shrink-0 truncate text-slate-500">{SOURCE_LABEL[c.source] ?? c.source}</span>
                <span className="truncate text-slate-200">
                  {c.command}
                  {c.truncated ? " (잘림)" : ""}
                </span>
              </li>
            ))}
          </ul>
        )}
      </section>

      <section>
        <h3 className="mb-1 font-semibold text-slate-300">
          변경 파일 ({r.files.length}
          {r.files_truncated ? "+" : ""}){" "}
          <span className="text-xs font-normal text-slate-500">— 현재 작업 트리 기준, 클릭하면 읽기 전용 diff</span>
        </h3>
        {r.files.length === 0 ? (
          <div className="text-xs text-slate-500">{r.toplevel ? "미커밋 변경이 없습니다." : "—"}</div>
        ) : (
          <ul className="max-h-56 space-y-0.5 overflow-y-auto font-mono text-[11px]" data-review-files>
            {r.files.map((f) => (
              <li key={f.path}>
                <button type="button" className="flex w-full gap-2 text-left hover:bg-slate-800" onClick={() => openDiff(f.path)}>
                  <span className="w-6 shrink-0 text-slate-400">{f.status}</span>
                  <span className={`w-32 shrink-0 ${ATTR[f.attribution].tone}`} title={ATTR[f.attribution].title}>
                    {ATTR[f.attribution].label}
                  </span>
                  <span className="truncate text-slate-200">{f.path}</span>
                  {f.reported_by_session && <span className="shrink-0 text-violet-300" title="이 세션의 이벤트가 이 파일 변경을 보고함">이벤트 보고</span>}
                </button>
              </li>
            ))}
          </ul>
        )}
        {diffErr && <div className="mt-1 text-xs text-rose-300">diff를 불러오지 못했습니다: {diffErr}</div>}
        {diff && (
          <div className="mt-2 rounded-lg border border-slate-800 bg-slate-950" data-file-diff>
            <div className="flex items-center gap-2 border-b border-slate-800 px-2 py-1 text-xs text-slate-400">
              <span className="font-mono">{diff.path}</span>
              <span>{diff.mode === "untracked" ? "추적되지 않는 새 파일 (내용 미리보기)" : diff.mode === "none" ? "HEAD와 차이 없음" : "HEAD 대비 diff"}</span>
              {diff.truncated && <span className="text-amber-300">256KB에서 잘림</span>}
              <button type="button" className="ml-auto hover:underline" onClick={() => setDiff(null)}>
                닫기
              </button>
            </div>
            <pre className="max-h-80 overflow-auto p-2 font-mono text-[11px] leading-4 select-text">
              {diff.text.split("\n").map((l, i) => (
                <div key={i} className={diff.mode === "diff" ? (l.startsWith("+") && !l.startsWith("+++") ? "text-emerald-300" : l.startsWith("-") && !l.startsWith("---") ? "text-rose-300" : l.startsWith("@@") ? "text-sky-300" : "text-slate-400") : "text-slate-300"}>
                  {l || " "}
                </div>
              ))}
            </pre>
          </div>
        )}
      </section>

      {r.commits_since_start.length > 0 && (
        <section>
          <h3 className="mb-1 font-semibold text-slate-300">세션 시작 이후 커밋 ({r.commits_since_start.length})</h3>
          <ul className="font-mono text-[11px] text-slate-300">
            {r.commits_since_start.map((c) => (
              <li key={c}>{c}</li>
            ))}
          </ul>
        </section>
      )}

      <section>
        <h3 className="mb-1 font-semibold text-slate-300">이벤트가 보고한 파일 변경 ({r.file_events.length})</h3>
        {r.file_events.length === 0 ? (
          <div className="text-xs text-slate-500">보고된 파일 변경 이벤트 없음 (어댑터가 파일 정보를 주지 않으면 미수집)</div>
        ) : (
          <ul className="max-h-40 space-y-0.5 overflow-y-auto font-mono text-[11px]">
            {r.file_events.map((f, i) => (
              <li key={`${f.event_id}-${i}`} className="flex gap-2">
                <span className="w-14 shrink-0 text-slate-500">{formatTime(f.at)}</span>
                <span className="w-14 shrink-0 text-slate-400">{f.kind}</span>
                <span className="truncate text-slate-200">{f.path}</span>
              </li>
            ))}
          </ul>
        )}
      </section>
    </div>
  );
}
