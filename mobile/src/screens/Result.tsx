// M-06 결과·변경 파일·읽기 전용 diff·검증·진단
import { useEffect, useState } from "react";
import { describeError } from "../api/client";
import type { DiffChunk, RunResultView } from "../api/contract";
import { Empty, Section, StatusChip } from "../components/ui";
import { useAppState, useAppStore } from "../state/useStore";

export function ResultScreen({ runId }: { projectId: string; runId: string }) {
  const store = useAppStore();
  const online = useAppState((s) => s.conn.status === "online");
  const caps = useAppState((s) => s.caps);
  const [view, setView] = useState<RunResultView | null>(null);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    const api = store.api();
    if (!online || !api) return;
    api.result(runId).then(setView, (e) => setError(describeError(e)));
  }, [online, store, runId]);

  if (error) return <Empty>{error}</Empty>;
  if (!view) return <Empty>{online ? "결과를 불러오는 중…" : "결과는 연결된 상태에서만 볼 수 있습니다."}</Empty>;
  const r = view.result;

  return (
    <>
      <div className="card">
        <div className="row">
          <b className="grow">실행 결과</b>
          <StatusChip status={view.status} />
        </div>
        {!r && <div className="small muted">아직 결과가 보고되지 않았습니다.</div>}
        {r && (
          <>
            <div className="small muted" style={{ marginTop: 4 }}>
              AI 보고: {r.reported ? (r.outcome === "success" ? "성공" : r.outcome === "partial" ? "일부 완료" : r.outcome === "failed" ? "실패" : "결과 없음") : "보고 없음"}
              {" · "}컴퓨터 확인: 종료 코드 {r.collected.exit_code ?? "알 수 없음"}{r.collected.runtime_error ? " · 런타임 오류" : ""}
              {r.collected.tool_failures > 0 ? ` · 도구 실패 ${r.collected.tool_failures}회` : ""}
            </div>
            <div className="break" style={{ marginTop: 8 }}>{r.summary || "(요약 없음)"}</div>
          </>
        )}
      </div>

      {r && (
        <>
          <Section title="검증 결과">
            {r.verification.length === 0 && <div className="card small" style={{ color: "var(--warn)" }}>실행된 검증이 없습니다 — 미검증</div>}
            {r.verification.map((v, i) => (
              <div key={i} className="card small">
                <div className="row">
                  <span className="mono grow ellipsis">{v.command}</span>
                  <span className={`chip ${v.passed === true ? "ok" : v.passed === false ? "bad" : "warn"}`}>{v.passed === true ? "통과" : v.passed === false ? "실패" : "판단 불가"}</span>
                </div>
                <div className="muted break">{v.result}</div>
              </div>
            ))}
          </Section>

          {r.remaining_issues.length > 0 && (
            <Section title="남은 문제 / 미검증 항목">
              <div className="card small">
                <ul style={{ margin: 0, paddingLeft: 18 }}>
                  {r.remaining_issues.map((x, i) => <li key={i} className="break">{x}</li>)}
                </ul>
              </div>
            </Section>
          )}

          <Section title={`변경 파일 ${r.changed_files.length}`}>
            {r.collected.commits.length > 0 && <div className="small muted">커밋 {r.collected.commits.length}개</div>}
            {r.changed_files.map((f) => (
              // Paths are computer-local: shown as text, never as links the phone could try to open.
              <FileRow key={f.path} runId={runId} status={f.status} path={f.path} diffEnabled={!!caps?.features.diff} />
            ))}
          </Section>
        </>
      )}

      {view.diagnosis && (
        <Section title="지원 AI 진단">
          <div className="card small">
            <div className="break">{view.diagnosis.summary}</div>
            {view.diagnosis.evidence.length > 0 && (
              <>
                <b>근거</b>
                <ul style={{ margin: "4px 0", paddingLeft: 18 }}>{view.diagnosis.evidence.map((e, i) => <li key={i} className="mono break">{e}</li>)}</ul>
              </>
            )}
            {view.diagnosis.suggestions.length > 0 && (
              <>
                <b>조치 제안</b>
                <ul style={{ margin: "4px 0", paddingLeft: 18 }}>{view.diagnosis.suggestions.map((e, i) => <li key={i} className="break">{e}</li>)}</ul>
              </>
            )}
          </div>
        </Section>
      )}
    </>
  );
}

function FileRow({ runId, status, path, diffEnabled }: { runId: string; status: string; path: string; diffEnabled: boolean }) {
  const store = useAppStore();
  const [chunks, setChunks] = useState<DiffChunk[] | null>(null);
  const [open, setOpen] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const last = chunks?.[chunks.length - 1];

  const load = async (offset: number) => {
    const api = store.api();
    if (!api) return setError("오프라인입니다");
    try {
      const c = await api.diff(runId, path, offset);
      setChunks((cs) => [...(cs ?? []), c]);
    } catch (e) {
      setError(describeError(e));
    }
  };

  return (
    <div className="card small">
      <div className="row">
        <span className="chip mono">{status}</span>
        <span className="mono grow break">{path}</span>
        {diffEnabled && (
          <button className="btn small" onClick={() => { setOpen(!open); if (!chunks) void load(0); }}>{open ? "닫기" : "diff"}</button>
        )}
      </div>
      {open && (
        <div style={{ marginTop: 8 }}>
          {error && <div style={{ color: "var(--bad)" }}>{error}</div>}
          {chunks && (
            <div className="diff">
              {chunks.map((c) => c.text).join("").split("\n").map((l, i) => (
                <div key={i} className={l.startsWith("@@") ? "hunk" : l.startsWith("+") ? "add" : l.startsWith("-") ? "del" : ""}>{l || " "}</div>
              ))}
            </div>
          )}
          {last?.next_offset != null && (
            <button className="btn small" style={{ marginTop: 6 }} onClick={() => void load(last.next_offset!)}>
              더 불러오기 ({Math.round((last.next_offset / last.total_bytes) * 100)}% 표시됨)
            </button>
          )}
        </div>
      )}
    </div>
  );
}
