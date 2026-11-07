// M-06 결과: AI 보고(주장)와 AgentDock 수집 근거를 나눠 표시, 변경 파일, 검증, 미검증 항목.
// Comes from the run in the project snapshot. API v1 has no diff or support-diagnosis endpoint,
// so those are shown as not available instead of being faked.
import { useEffect } from "react";
import { Empty, Section, StatusChip } from "../components/ui";
import { useAppState, useAppStore } from "../state/useStore";

export function ResultScreen({ projectId, runId }: { projectId: string; runId: string }) {
  const store = useAppStore();
  const online = useAppState((s) => s.conn.status === "online");
  const run = useAppState((s) => s.data.boards[projectId]?.runs[runId]);
  const receivedAt = useAppState((s) => s.data.boards[projectId]?.receivedAt);

  useEffect(() => {
    if (online) void store.loadBoard(projectId);
  }, [online, store, projectId]);

  if (!run) return <Empty>{online ? "결과를 불러오는 중…" : "이 실행의 결과를 받은 적이 없습니다."}</Empty>;
  const { report, collected } = run.result;
  const verification = [...(report?.verification ?? []).map((v) => ({ ...v, by: "AI 보고" })), ...(collected?.commands ?? []).map((v) => ({ ...v, by: "AgentDock 수집" }))];
  const files = collected?.changedFiles ?? (report?.changedFiles ?? []).map((path) => ({ status: "?", path }));

  return (
    <>
      <div className="card">
        <div className="row">
          <b className="grow">실행 결과 · {run.agent}</b>
          <StatusChip status={run.status} />
        </div>
        {!report && !collected && <div className="small muted">아직 결과가 수집·보고되지 않았습니다.</div>}
        {report && (
          <>
            <div className="small muted" style={{ marginTop: 4 }}>
              AI 보고: {report.outcome === "success" ? "성공" : report.outcome === "partial" ? "일부 완료" : report.outcome === "failed" ? "실패" : "결과 미표시"} (AI의 주장)
            </div>
            <div className="break" style={{ marginTop: 6 }}>{report.summary || "(요약 없음)"}</div>
          </>
        )}
        {!report && collected && <div className="small" style={{ marginTop: 4, color: "var(--warn)" }}>AI가 결과를 보고하지 않았습니다. 아래는 AgentDock이 수집한 근거만입니다.</div>}
        {collected && (
          <div className="small muted" style={{ marginTop: 6 }}>
            AgentDock 수집: 종료 코드 {collected.exitCode ?? "알 수 없음"}
            {collected.runtimeError ? " · 런타임 오류" : ""} · 도구 호출 {collected.toolCalls}회{collected.toolFailures ? ` (실패 ${collected.toolFailures})` : ""}
            {collected.commits.length ? ` · 커밋 ${collected.commits.length}개` : ""}
          </div>
        )}
        <div className="small muted">수신 {receivedAt ? new Date(receivedAt).toLocaleString("ko-KR") : "-"}</div>
      </div>

      <Section title="검증 결과">
        {verification.length === 0 && <div className="card small" style={{ color: "var(--warn)" }}>기록된 검증이 없습니다 — 미검증</div>}
        {verification.map((v, i) => (
          <div key={i} className="card small">
            <div className="row">
              <span className="mono grow ellipsis">{v.command}</span>
              <span className={`chip ${v.passed === true ? "ok" : v.passed === false ? "bad" : "warn"}`}>{v.passed === true ? "통과" : v.passed === false ? "실패" : "판단 불가"}</span>
            </div>
            <div className="muted break">{v.result}</div>
            <div className="muted">{v.by}</div>
          </div>
        ))}
      </Section>

      {report && report.remainingIssues.length > 0 && (
        <Section title="남은 문제 / 미검증 항목 (AI 보고)">
          <div className="card small">
            <ul style={{ margin: 0, paddingLeft: 18 }}>{report.remainingIssues.map((x, i) => <li key={i} className="break">{x}</li>)}</ul>
          </div>
        </Section>
      )}

      <Section title={`변경 파일 ${files.length}`}>
        {/* Paths are computer-local: plain text, never links the phone would try to open. */}
        {files.map((f) => (
          <div key={f.path} className="card small row">
            <span className="chip mono">{f.status}</span>
            <span className="mono grow break">{f.path}</span>
          </div>
        ))}
        <div className="small muted">파일 diff는 컴퓨터 원격 API(v1)에서 아직 제공하지 않습니다 — 컴퓨터에서 확인하세요.</div>
      </Section>

      {collected?.finalText && (
        <Section title="마지막 출력 (AgentDock 수집)">
          <div className="log"><div className="l">{collected.finalText}</div></div>
        </Section>
      )}
    </>
  );
}
