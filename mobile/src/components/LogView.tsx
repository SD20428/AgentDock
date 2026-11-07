// Paged log of ONE run (state keyed by run id, so logs of different runs never mix).
// Loads the latest page, older pages on demand, and follows new lines while visible and not paused.
import { useCallback, useEffect, useRef, useState } from "react";
import { describeError } from "../api/client";
import type { LogLine, Run } from "../api/contract";
import { useAppState, useAppStore } from "../state/useStore";

const PAGE = 100;
const MAX_LINES = 2000;

export function LogView({ run }: { run: Run }) {
  // Remount per run id → fresh state, no cross-run mixing.
  return <RunLog key={`${run.project_id}/${run.id}`} run={run} />;
}

function RunLog({ run }: { run: Run }) {
  const store = useAppStore();
  const online = useAppState((s) => s.conn.status === "online");
  const [lines, setLines] = useState<LogLine[]>([]);
  const [hasMore, setHasMore] = useState(false);
  const [gap, setGap] = useState(false);
  const [follow, setFollow] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [loaded, setLoaded] = useState(false);
  const [retention, setRetention] = useState<string | null>(null);
  const box = useRef<HTMLDivElement>(null);
  const last = useRef(0);
  const live = run.status === "running" || run.status === "starting";

  const loadLatest = useCallback(async () => {
    const api = store.api();
    if (!api) return;
    try {
      const p = await api.log(run.id, { limit: PAGE });
      setLines(p.lines);
      setHasMore(p.has_more_before);
      setGap(p.gap);
      setRetention(p.retention);
      last.current = p.last_seq;
      setError(null);
    } catch (e) {
      setError(describeError(e));
    } finally {
      setLoaded(true);
    }
  }, [store, run.id]);

  useEffect(() => {
    if (online) void loadLatest();
  }, [online, loadLatest]);

  // Follow: poll for new lines only while the page is visible, the run is live and not paused.
  useEffect(() => {
    if (!online || !follow || !live) return;
    const t = setInterval(async () => {
      if (document.visibilityState !== "visible") return;
      const api = store.api();
      if (!api) return;
      try {
        const p = await api.log(run.id, { after: last.current, limit: PAGE });
        if (p.lines.length) {
          last.current = p.last_seq;
          setLines((ls) => [...ls, ...p.lines].slice(-MAX_LINES));
        }
        if (p.gap) setGap(true);
      } catch (e) {
        setError(describeError(e));
      }
    }, 2000);
    return () => clearInterval(t);
  }, [online, follow, live, store, run.id]);

  useEffect(() => {
    if (follow && box.current) box.current.scrollTop = box.current.scrollHeight;
  }, [lines, follow]);

  const loadOlder = async () => {
    const api = store.api();
    if (!api || lines.length === 0) return;
    try {
      const p = await api.log(run.id, { before: lines[0].seq, limit: PAGE });
      setLines((ls) => [...p.lines, ...ls]);
      setHasMore(p.has_more_before);
    } catch (e) {
      setError(describeError(e));
    }
  };

  return (
    <div>
      <div className="row wrap" style={{ marginBottom: 6 }}>
        {live && (
          <button className="btn small" onClick={() => setFollow(!follow)}>{follow ? "⏸ 따라가기 일시 정지" : "▶ 따라가기"}</button>
        )}
        <button className="btn small" disabled={!online} onClick={() => void loadLatest()}>새로 고침</button>
        {retention && <span className="small muted">보존: {retention === "memory" ? "메모리" : retention === "persisted_tail" ? "저장된 마지막 부분" : "없음"}</span>}
      </div>
      {error && <div className="small" style={{ color: "var(--bad)" }}>{error}</div>}
      {!online && !loaded && <div className="small muted">로그는 연결된 상태에서만 불러옵니다.</div>}
      <div className="log" ref={box} onScroll={(e) => {
        const el = e.currentTarget;
        if (el.scrollHeight - el.scrollTop - el.clientHeight > 40 && follow && live) setFollow(false);
      }}>
        {hasMore && <button className="btn small" style={{ marginBottom: 6 }} onClick={() => void loadOlder()}>이전 로그 더 불러오기</button>}
        {gap && <div className="agentdock">… 보존 범위를 벗어나 일부 로그가 빠졌습니다 …</div>}
        {loaded && lines.length === 0 && <div className="agentdock">로그 없음</div>}
        {lines.map((l) => (
          <div key={l.seq} className={`l ${l.stream}`}>
            <span className="seq">{l.seq}</span>
            {l.text}
          </div>
        ))}
      </div>
    </div>
  );
}
