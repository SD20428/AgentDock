// Log of ONE run (state keyed by run id, so logs of different runs never mix).
// The computer returns the run session's AgentDock events (masked, newest window, `before` pages
// back) and optionally the last ≤4000 characters of output. Following re-reads the newest window
// while visible and not paused.
import { useCallback, useEffect, useRef, useState } from "react";
import { describeError } from "../api/client";
import type { LogLine, LogPage, Run } from "../api/contract";
import { useAppState, useAppStore } from "../state/useStore";

const PAGE = 50;
const MAX_LINES = 1000;

export function LogView({ run }: { run: Run }) {
  // Remount per run id → fresh state, no cross-run mixing.
  return <RunLog key={`${run.projectId}/${run.id}`} run={run} />;
}

function merge(a: LogLine[], b: LogLine[]): LogLine[] {
  const m = new Map<string, LogLine>();
  for (const l of [...a, ...b]) m.set(l.id, l);
  return [...m.values()].sort((x, y) => x.at.localeCompare(y.at) || x.id.localeCompare(y.id)).slice(-MAX_LINES);
}

function RunLog({ run }: { run: Run }) {
  const store = useAppStore();
  const online = useAppState((s) => s.conn.status === "online");
  const [lines, setLines] = useState<LogLine[]>([]);
  const [meta, setMeta] = useState<Pick<LogPage, "available" | "note" | "retention" | "olderAvailable" | "tail"> | null>(null);
  const [follow, setFollow] = useState(true);
  const [showTail, setShowTail] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const box = useRef<HTMLDivElement>(null);
  const live = run.status === "running" || run.status === "starting";

  const loadLatest = useCallback(
    async (withTail: boolean) => {
      const api = store.api();
      if (!api) return;
      try {
        const p = await api.log(run.id, { limit: PAGE, tail: withTail });
        setLines((ls) => merge(ls, p.lines));
        setMeta((m) => ({ available: p.available, note: p.note, retention: p.retention, olderAvailable: m ? m.olderAvailable : p.olderAvailable, tail: p.tail ?? m?.tail ?? null }));
        setError(null);
      } catch (e) {
        setError(describeError(e));
      }
    },
    [store, run.id],
  );

  useEffect(() => {
    if (online) void loadLatest(false);
  }, [online, loadLatest]);

  // Follow: re-read the newest window only while visible, live and not paused.
  useEffect(() => {
    if (!online || !follow || !live) return;
    const t = setInterval(() => {
      if (document.visibilityState === "visible") void loadLatest(false);
    }, 3000);
    return () => clearInterval(t);
  }, [online, follow, live, loadLatest]);

  useEffect(() => {
    if (follow && box.current) box.current.scrollTop = box.current.scrollHeight;
  }, [lines, follow]);

  const loadOlder = async () => {
    const api = store.api();
    if (!api || lines.length === 0) return;
    try {
      const p = await api.log(run.id, { limit: PAGE, before: lines[0].at });
      setLines((ls) => merge(p.lines, ls));
      setMeta((m) => (m ? { ...m, olderAvailable: p.olderAvailable } : m));
    } catch (e) {
      setError(describeError(e));
    }
  };

  if (!run.hasSession) return <div className="small muted">이 실행에는 세션이 없어 로그가 없습니다.</div>;

  return (
    <div>
      <div className="row wrap" style={{ marginBottom: 6 }}>
        {live && <button className="btn small" onClick={() => setFollow(!follow)}>{follow ? "⏸ 따라가기 일시 정지" : "▶ 따라가기"}</button>}
        <button className="btn small" disabled={!online} onClick={() => void loadLatest(false)}>새로 고침</button>
        <button className="btn small" disabled={!online} onClick={() => { setShowTail(true); void loadLatest(true); }}>출력 끝부분</button>
      </div>
      {meta?.retention && <div className="small muted">{meta.retention}</div>}
      {error && <div className="small" style={{ color: "var(--bad)" }}>{error}</div>}
      {!online && !meta && <div className="small muted">로그는 연결된 상태에서만 불러옵니다.</div>}
      {showTail && meta?.tail && (
        <div className="log" style={{ marginBottom: 8 }}>
          {meta.tail.available ? (
            <>
              {meta.tail.truncated && <div className="agentdock">… 앞부분 생략 (마지막 4000자) …</div>}
              <div className="l">{meta.tail.text}</div>
            </>
          ) : (
            <div className="agentdock">{meta.tail.note ?? "출력이 보존되지 않았습니다"}</div>
          )}
        </div>
      )}
      <div
        className="log"
        ref={box}
        onScroll={(e) => {
          const el = e.currentTarget;
          if (el.scrollHeight - el.scrollTop - el.clientHeight > 40 && follow && live) setFollow(false);
        }}
      >
        {meta?.olderAvailable && <button className="btn small" style={{ marginBottom: 6 }} onClick={() => void loadOlder()}>이전 이벤트 더 불러오기</button>}
        {meta && !meta.available && <div className="agentdock">{meta.note ?? "로그 없음"}</div>}
        {meta?.available && lines.length === 0 && <div className="agentdock">이벤트 없음</div>}
        {lines.map((l) => (
          <div key={l.id} className={`l ${l.type.includes("error") || l.type.endsWith("failed") ? "stderr" : l.type.startsWith("agent.") ? "" : "agentdock"}`}>
            <span className="seq">{new Date(l.at).toLocaleTimeString("ko-KR")} {l.type}</span>
            {l.text}
          </div>
        ))}
      </div>
    </div>
  );
}
