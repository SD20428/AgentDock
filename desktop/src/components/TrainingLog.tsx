import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { emptyBuffer, filterLines, mergeLog, type LogBuffer } from "../lib/logBuffer";
import { api, errorText } from "../services/api";
import { useApp } from "../stores/AppStore";
import type { LogLine, SessionLogView, SessionSnapshot } from "../types";

const ROW = 18;
const POLL_MS = 700;

const SOURCE_LABEL: Record<LogLine["source"], string> = {
  stdout: "stdout",
  stderr: "stderr",
  terminal: "터미널",
  file: "로그 파일",
  tensorboard: "TensorBoard",
  agentdock: "AgentDock",
};
const SOURCE_TONE: Record<LogLine["source"], string> = {
  stdout: "text-slate-500",
  stderr: "text-rose-400",
  terminal: "text-slate-500",
  file: "text-sky-400",
  tensorboard: "text-violet-300",
  agentdock: "text-slate-500",
};
const FILE_STATUS: Record<string, string> = {
  waiting: "대기 — 파일이 아직 없습니다",
  ok: "읽는 중",
  missing: "파일 없음 — 사라졌습니다 (다시 생기면 이어서 읽음)",
  read_error: "읽기 실패",
};

/**
 * Log of one training session. Polls the core's per-session log buffer
 * (`session_log`) from the last seq it has; it never starts or restarts the
 * process. One poll loop per mounted view and session; switching sessions or
 * leaving the page stops it, and responses of another session are ignored.
 */
export function TrainingLog({ s }: { s: SessionSnapshot }) {
  const { epoch, supervisor } = useApp();
  const [buf, setBuf] = useState<LogBuffer>(() => emptyBuffer(s.id));
  const [meta, setMeta] = useState<SessionLogView | null>(null);
  const [pollError, setPollError] = useState<string | null>(null);
  const [query, setQuery] = useState("");
  const [hidden, setHidden] = useState<Set<LogLine["source"]>>(new Set());
  const [follow, setFollow] = useState(true);
  const [picked, setPicked] = useState<LogLine | null>(null);
  const [copied, setCopied] = useState<string | null>(null);
  const bufRef = useRef(buf);
  bufRef.current = buf;
  const liveRef = useRef(s.live);
  liveRef.current = s.live;

  useEffect(() => {
    let alive = true;
    let timer: ReturnType<typeof setTimeout> | undefined;
    const start = emptyBuffer(s.id);
    bufRef.current = start;
    setBuf(start);
    setMeta(null);
    setPollError(null);
    setPicked(null);
    setFollow(true);
    const poll = async () => {
      if (!alive) return;
      try {
        const v = await api.sessionLog(s.id, bufRef.current.next, 2000);
        if (!alive) return;
        const merged = mergeLog(bufRef.current, s.id, v);
        bufRef.current = merged;
        setBuf(merged);
        setMeta(v);
        setPollError(null);
        // Catch up quickly while there is a backlog; slow down when idle.
        if (v.available && (v.lines.length >= 2000 || liveRef.current)) {
          timer = setTimeout(poll, v.lines.length >= 2000 ? 0 : POLL_MS);
        } else if (v.available && !liveRef.current) {
          // Ended: one more read picks up the final lines, then stop.
          timer = setTimeout(async () => {
            if (!alive) return;
            const last = await api.sessionLog(s.id, bufRef.current.next, 5000).catch(() => null);
            if (alive && last) {
              const m = mergeLog(bufRef.current, s.id, last);
              bufRef.current = m;
              setBuf(m);
              setMeta(last);
            }
          }, POLL_MS);
        }
      } catch (e) {
        if (!alive) return;
        setPollError(errorText(e));
        timer = setTimeout(poll, 2000);
      }
    };
    void poll();
    return () => {
      alive = false;
      clearTimeout(timer);
    };
    // Re-run on session change and supervisor reconnect (epoch) only; the
    // end of the session is picked up by the running loop (final read).
  }, [s.id, epoch]);

  const visible = useMemo(() => {
    const sources = new Set((Object.keys(SOURCE_LABEL) as LogLine["source"][]).filter((k) => !hidden.has(k)));
    return filterLines(buf.lines, { text: query, sources: hidden.size ? sources : new Set() });
  }, [buf.lines, query, hidden]);
  const presentSources = useMemo(() => [...new Set(buf.lines.map((l) => l.source))], [buf.lines]);

  // Virtualized list.
  const box = useRef<HTMLDivElement>(null);
  const [scrollTop, setScrollTop] = useState(0);
  const [height, setHeight] = useState(400);
  useEffect(() => {
    const el = box.current;
    if (!el) return;
    const ro = new ResizeObserver(() => setHeight(el.clientHeight));
    ro.observe(el);
    return () => ro.disconnect();
  }, []);
  useEffect(() => {
    const el = box.current;
    if (el && follow) el.scrollTop = el.scrollHeight;
  }, [visible.length, follow, meta?.partial]);
  const onScroll = useCallback(() => {
    const el = box.current;
    if (!el) return;
    setScrollTop(el.scrollTop);
    const atBottom = el.scrollHeight - el.scrollTop - el.clientHeight < ROW * 2;
    // Scrolling up to read older lines pauses following; reaching the end resumes it.
    setFollow(atBottom);
  }, []);
  const first = Math.max(0, Math.floor(scrollTop / ROW) - 20);
  const last = Math.min(visible.length, Math.ceil((scrollTop + height) / ROW) + 20);

  const copy = async (text: string, what: string) => {
    try {
      await navigator.clipboard.writeText(text);
      setCopied(`${what} 복사됨`);
    } catch (e) {
      setCopied(`복사 실패: ${errorText(e)}`);
    }
    setTimeout(() => setCopied(null), 2000);
  };

  const status = collectionStatus(s, meta, pollError, supervisor?.connected ?? false);

  if (meta && !meta.available) {
    return (
      <div className="flex min-h-0 flex-1 flex-col gap-2" data-training-log={s.id} data-log-state={meta.retention === "persisted_tail" ? "persisted" : "not-retained"}>
        <StatusRow status={status} meta={meta} s={s} />
        {meta.retention === "persisted_tail" && meta.tail ? (
          <>
            <div className="text-xs text-amber-300">
              실시간 로그가 아닙니다 — 이 세션은 이전 Supervisor 실행에서 끝났고, 설정(출력 끝부분 저장)에 따라 저장된 마스킹된 마지막 16KB만 남아 있습니다.
            </div>
            <pre className="min-h-0 flex-1 overflow-auto whitespace-pre-wrap rounded-lg border border-slate-800 bg-[#020617] p-2 font-mono text-[11px] text-slate-300 select-text">
              {meta.tail}
            </pre>
          </>
        ) : (
          <div className="rounded-lg border border-dashed border-slate-800 p-6 text-center text-sm text-slate-500" data-log-empty="not-retained">
            보존된 로그가 없습니다. 원문 출력은 기본적으로 저장하지 않으며, 이 세션은 현재 Supervisor가 실행한 세션이 아니라 메모리 로그도 없습니다.
            (Settings에서 "출력 끝부분 저장"을 켜면 이후 종료되는 세션의 마지막 16KB가 마스킹되어 보존됩니다.)
          </div>
        )}
      </div>
    );
  }

  return (
    <div className="flex min-h-0 flex-1 flex-col gap-2" data-training-log={s.id}>
      <StatusRow status={status} meta={meta} s={s} />
      <div className="flex flex-wrap items-center gap-2 text-xs">
        <input
          value={query}
          onChange={(e) => setQuery(e.target.value)}
          placeholder="로그 검색"
          data-log-search
          className="w-48 rounded-md border border-slate-700 bg-slate-950 px-2 py-1 text-slate-100 placeholder:text-slate-500 focus:border-sky-500 focus:outline-none"
        />
        {presentSources.map((src) => (
          <button
            key={src}
            type="button"
            onClick={() =>
              setHidden((h) => {
                const n = new Set(h);
                if (n.has(src)) n.delete(src);
                else n.add(src);
                return n;
              })
            }
            className={`rounded border px-1.5 py-0.5 ${hidden.has(src) ? "border-slate-800 text-slate-600 line-through" : "border-slate-700 text-slate-300"}`}
          >
            {SOURCE_LABEL[src]}
          </button>
        ))}
        <span className="text-slate-500" title="검색은 이 화면에 불러온 줄(최대 5000줄)만 대상으로 합니다. 전체 기록 검색이 아닙니다.">
          {query || hidden.size ? `${visible.length.toLocaleString()}줄 일치 / ` : ""}불러온 {buf.lines.length.toLocaleString()}줄 (검색 범위: 불러온 줄만)
        </span>
        <div className="ml-auto flex items-center gap-2">
          {copied && <span className="text-emerald-300">{copied}</span>}
          <button type="button" onClick={() => copy(visible.map((l) => l.text).join("\n"), `${visible.length}줄`)} className="rounded border border-slate-700 px-2 py-0.5 text-slate-300 hover:bg-slate-800" data-log-copy>
            보이는 로그 복사
          </button>
          <label className="flex items-center gap-1 text-slate-300">
            <input type="checkbox" checked={follow} onChange={(e) => setFollow(e.target.checked)} data-log-follow />
            자동 스크롤
          </label>
        </div>
      </div>
      {(buf.gap || buf.trimmed > 0) && (
        <div className="text-[11px] text-amber-300">
          {buf.gap ? "보관 한도(세션당 5000줄·2MB)를 넘어 앞부분 일부를 읽기 전에 버려졌습니다. " : ""}
          {buf.trimmed > 0 ? `화면 보관 한도로 오래된 ${buf.trimmed.toLocaleString()}줄이 빠졌습니다.` : ""}
        </div>
      )}
      <div ref={box} onScroll={onScroll} className="relative min-h-0 flex-1 overflow-y-auto rounded-lg border border-slate-800 bg-[#020617] font-mono text-[11px]" data-log-lines>
        {buf.lines.length === 0 ? (
          <div className="p-4 text-slate-500" data-log-empty={status.id}>
            {emptyText(status.id, meta)}
          </div>
        ) : (
          <div style={{ height: visible.length * ROW + (meta?.partial ? ROW : 0) }}>
            {visible.slice(first, last).map((l, i) => (
              <div
                key={l.seq}
                onClick={() => setPicked(l.fields ? l : null)}
                style={{ position: "absolute", top: (first + i) * ROW, height: ROW, left: 0, right: 0 }}
                className={`flex gap-2 whitespace-pre px-2 leading-[18px] select-text ${l.fields ? "cursor-pointer hover:bg-slate-900" : ""} ${picked?.seq === l.seq ? "bg-slate-800" : ""}`}
              >
                <span className={`w-16 shrink-0 truncate ${SOURCE_TONE[l.source]}`}>{SOURCE_LABEL[l.source]}</span>
                {l.kind !== "text" && <span className={`shrink-0 ${l.kind === "notice" ? "text-amber-300" : "text-emerald-400"}`}>{l.kind}</span>}
                <span className={`truncate ${l.kind === "notice" ? "text-amber-200" : l.source === "stderr" ? "text-rose-200" : "text-slate-200"}`}>{l.text}</span>
              </div>
            ))}
            {meta?.partial && (
              <div style={{ position: "absolute", top: visible.length * ROW, height: ROW, left: 0, right: 0 }} className="flex gap-2 whitespace-pre px-2 leading-[18px] text-slate-400">
                <span className="w-16 shrink-0">진행 중</span>
                <span className="truncate">{meta.partial}</span>
              </div>
            )}
          </div>
        )}
      </div>
      {picked?.fields && (
        <div className="max-h-40 overflow-auto rounded-lg border border-slate-800 bg-slate-900 p-2 text-[11px]" data-log-fields>
          <div className="mb-1 flex items-center gap-2 text-slate-400">
            <span>파싱 결과 ({picked.kind}) · seq {picked.seq}</span>
            <button type="button" className="ml-auto text-sky-400 hover:underline" onClick={() => copy(picked.text, "원문")}>
              원문 복사
            </button>
            <button type="button" className="text-slate-400 hover:underline" onClick={() => setPicked(null)}>
              닫기
            </button>
          </div>
          <pre className="whitespace-pre-wrap font-mono text-slate-200 select-text">{JSON.stringify(picked.fields, null, 2)}</pre>
        </div>
      )}
    </div>
  );
}

interface Status {
  id: string;
  label: string;
  tone: string;
}

function collectionStatus(s: SessionSnapshot, meta: SessionLogView | null, pollError: string | null, connected: boolean): Status {
  if (!connected || pollError) return { id: "disconnected", label: `연결 끊김${pollError ? ` — ${pollError}` : ""} (재연결 시 이어서 읽습니다)`, tone: "text-rose-300" };
  if (!meta) return { id: "loading", label: "불러오는 중…", tone: "text-slate-400" };
  if (s.state === "FAILED" || s.training?.status === "failed") {
    return { id: "failed", label: `학습 실패${s.training?.error ? ` — ${s.training.error}` : s.exit_code !== null ? ` (종료 코드 ${s.exit_code})` : ""}`, tone: "text-rose-300" };
  }
  if (!s.live) {
    if (s.state === "COMPLETED") return { id: "completed", label: `정상 종료${s.exit_code !== null ? ` (종료 코드 ${s.exit_code})` : ""}`, tone: "text-emerald-300" };
    if (s.state === "STOPPED") return { id: "stopped", label: "사용자가 중지", tone: "text-slate-300" };
    return { id: "ended", label: `종료됨 (${s.state})`, tone: "text-slate-300" };
  }
  if (meta.file?.status === "read_error") return { id: "read-error", label: `로그 파일 읽기 실패: ${meta.file.error ?? ""}`, tone: "text-rose-300" };
  if (meta.lines.length === 0 && meta.next_seq === 0) return { id: "waiting", label: "실행 중 — 로그 대기", tone: "text-sky-300" };
  return { id: "running", label: "실행 중 — 실시간 수집", tone: "text-emerald-300" };
}

function emptyText(id: string, meta: SessionLogView | null): string {
  if (id === "disconnected") return "Supervisor 연결이 끊겨 로그를 읽을 수 없습니다.";
  if (id === "loading") return "불러오는 중…";
  if (meta?.file?.status === "waiting") return "로그 대기 중 — 프로세스 출력도, 로그 파일도 아직 없습니다.";
  if (meta?.file?.status === "missing") return "로그 파일이 없습니다.";
  if (id === "waiting") return "로그 대기 중 — 아직 출력이 없습니다.";
  return "수집된 로그가 없습니다 (프로세스가 아무것도 출력하지 않았습니다).";
}

function StatusRow({ status, meta, s }: { status: Status; meta: SessionLogView | null; s: SessionSnapshot }) {
  return (
    <div className="flex flex-wrap items-center gap-x-4 gap-y-1 rounded-lg border border-slate-800 bg-slate-900 px-3 py-2 text-xs" data-log-status={status.id}>
      <span className={`font-medium ${status.tone}`}>{status.label}</span>
      {meta?.available && (
        <>
          <span className="text-slate-400">
            프로세스 출력: {meta.process_stream === "pty" ? "터미널(PTY)" : meta.process_stream === "pipe" ? "stdout/stderr (파이프)" : "—"}
          </span>
          {meta.file ? (
            <span className={meta.file.status === "ok" ? "text-slate-400" : meta.file.status === "read_error" ? "text-rose-300" : "text-amber-300"} data-log-file={meta.file.status}>
              로그 파일 ({meta.file.format}): {FILE_STATUS[meta.file.status]}
              {meta.file.error ? ` — ${meta.file.error}` : ""} · <span className="font-mono">{meta.file.path}</span>
            </span>
          ) : (
            <span className="text-slate-500" data-log-file="none">
              로그 파일 미설정 — 프로세스 출력만 수집
            </span>
          )}
          {meta.deduped > 0 && <span className="text-slate-500">중복 제외 {meta.deduped}줄 (출력과 파일에 같은 줄)</span>}
          <span className="text-slate-500">보존: 메모리 (Supervisor 재시작 시 사라짐{s.live ? "" : ", 종료 후에도 현재 실행 중에는 조회 가능"})</span>
        </>
      )}
    </div>
  );
}
