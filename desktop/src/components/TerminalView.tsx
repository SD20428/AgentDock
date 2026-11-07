import { listen } from "@tauri-apps/api/event";
import { FitAddon } from "@xterm/addon-fit";
import { Terminal } from "@xterm/xterm";
import "@xterm/xterm/css/xterm.css";
import { useEffect, useRef, useState } from "react";
import { clipboardAction, InputQueue } from "../lib/terminalInput";
import { api, errorText } from "../services/api";
import { useApp } from "../stores/AppStore";
import type { SessionSnapshot } from "../types";

interface Props {
  session: SessionSnapshot;
  /** Explicit restart of an ended session (creates a new session). */
  onRestart?: () => void;
  restarting?: boolean;
}

/** Connection of this view to the session's output stream. */
type Link =
  | { kind: "connecting" }
  | { kind: "attached" }
  /** Output stream unavailable (e.g. session from an earlier supervisor run). */
  | { kind: "failed"; message: string; savedTail: boolean };

/**
 * In-app terminal: xterm.js bound to the session's PTY.
 *
 * * One xterm instance per mounted view. Mounting attaches an output stream
 *   whose first message is the scrollback (replay); unmounting detaches it.
 *   Neither affects the shell process, which keeps running in the supervisor.
 * * After a supervisor reconnect (epoch) or an output overflow the stream is
 *   re-attached and the screen is rebuilt from the replay (no duplicates).
 * * Answers xterm.js generates while replaying old output (e.g. to cursor or
 *   device queries) are dropped so they never reach the shell as input.
 * * Input goes through an ordered queue (one write in flight).
 * * The PTY is resized only with real, visible dimensions and only on change.
 */
export function TerminalView({ session, onRestart, restarting }: Props) {
  const { id: sessionId, live, io_mode: ioMode } = session;
  const pipe = ioMode === "pipe";
  const host = useRef<HTMLDivElement>(null);
  const termRef = useRef<Terminal | null>(null);
  const fitRef = useRef<FitAddon | null>(null);
  const liveRef = useRef(live);
  const replaying = useRef(false);
  const queueRef = useRef<InputQueue | null>(null);
  const lastSize = useRef<string>("");
  const { epoch } = useApp();
  const [link, setLink] = useState<Link>({ kind: "connecting" });
  const [round, setRound] = useState(0);
  const [inputError, setInputError] = useState<string | null>(null);

  /** Fit xterm to the visible host and propagate a changed size to the PTY. */
  const syncSize = useRef(() => {});

  // xterm instance: lives as long as the view shows this session.
  useEffect(() => {
    const el = host.current;
    if (!el) return;
    const term = new Terminal({
      fontFamily: "'Cascadia Mono', Consolas, 'D2Coding', 'Noto Sans Mono CJK KR', monospace",
      fontSize: 13,
      scrollback: 10000,
      cursorBlink: liveRef.current,
      disableStdin: !liveRef.current || pipe,
      convertEol: false,
      allowProposedApi: false,
      theme: { background: "#020617", foreground: "#e2e8f0", cursor: "#38bdf8", selectionBackground: "#334155" },
    });
    const fit = new FitAddon();
    term.loadAddon(fit);
    term.open(el);
    termRef.current = term;
    fitRef.current = fit;
    lastSize.current = "";

    let resizeTimer: ReturnType<typeof setTimeout> | undefined;
    syncSize.current = () => {
      // A hidden or collapsed host has no real size: never fit to it or send it.
      if (el.clientWidth < 20 || el.clientHeight < 20) return;
      try {
        fit.fit();
      } catch {
        return;
      }
      if (!liveRef.current || pipe) return;
      const size = `${term.cols}x${term.rows}`;
      if (size === lastSize.current) return;
      clearTimeout(resizeTimer);
      resizeTimer = setTimeout(() => {
        lastSize.current = size;
        api.resizeSession(sessionId, term.cols, term.rows).catch(() => {
          lastSize.current = "";
        });
      }, 80);
    };

    const queue = new InputQueue(
      (data) => api.writeInput(sessionId, data),
      (e) => setInputError(`입력 전달 실패: ${errorText(e)}`),
    );
    queueRef.current = queue;
    const input = term.onData((data) => {
      if (replaying.current || !liveRef.current || pipe) return;
      queue.push(data);
    });

    // Clipboard: Ctrl+C copies a selection (otherwise SIGINT), Ctrl+Shift+C
    // always copies, Ctrl+V / Ctrl+Shift+V paste through the browser's paste
    // event (xterm.js applies bracketed paste when the shell asked for it).
    term.attachCustomKeyEventHandler((e) => {
      const action = clipboardAction(e, term.hasSelection());
      if (action === "copy") {
        e.preventDefault();
        copyText(term.getSelection());
        term.clearSelection();
        return false;
      }
      if (action === "paste") return false; // let the native paste event reach xterm
      return true;
    });

    const ro = new ResizeObserver(() => syncSize.current());
    ro.observe(el);
    syncSize.current();
    if (liveRef.current && !pipe) term.focus();

    return () => {
      clearTimeout(resizeTimer);
      ro.disconnect();
      input.dispose();
      queue.close();
      queueRef.current = null;
      syncSize.current = () => {};
      termRef.current = null;
      fitRef.current = null;
      term.dispose();
    };
  }, [sessionId, pipe]);

  // Live ↔ ended: switch to read-only in place, keeping the screen.
  useEffect(() => {
    liveRef.current = live;
    const term = termRef.current;
    if (!term) return;
    term.options.disableStdin = !live || pipe;
    term.options.cursorBlink = live;
    if (!live) queueRef.current?.close();
  }, [live, pipe]);

  // Output stream: (re)attached on mount, supervisor reconnect and overflow.
  useEffect(() => {
    const term = termRef.current;
    if (!term) return;
    let disposed = false;
    let key: string | null = null;
    setLink({ kind: "connecting" });
    setInputError(null);

    api
      .attachOutput(sessionId, (chunk) => {
        if (disposed) return;
        if (chunk.replay) {
          // Rebuild the screen from the scrollback, ignoring xterm's answers
          // to queries contained in old output.
          term.reset();
          replaying.current = true;
          term.write(chunk.data, () => {
            replaying.current = false;
          });
          lastSize.current = "";
          setLink({ kind: "attached" });
          syncSize.current();
        } else {
          term.write(chunk.data);
        }
      })
      .then((k) => {
        if (disposed) api.detachOutput(k).catch(() => {});
        else key = k;
      })
      .catch(async (e) => {
        if (disposed) return;
        // Not attachable: show the stored tail (if any), clearly labelled as a log.
        const tail = await api.sessionOutputText(sessionId).catch(() => null);
        if (disposed) return;
        term.reset();
        if (tail) term.write(tail.replace(/\r?\n/g, "\r\n"));
        setLink({ kind: "failed", message: errorText(e), savedTail: !!tail });
      });

    const overflow = listen<{ key: string }>("output-overflow", (e) => {
      if (e.payload.key === key) setRound((n) => n + 1);
    });

    return () => {
      disposed = true;
      replaying.current = false;
      overflow.then((f) => f());
      if (key !== null) api.detachOutput(key).catch(() => {});
    };
  }, [sessionId, epoch, round]);

  const status = statusOf(session, link);
  return (
    <div className="flex h-full min-h-0 flex-col overflow-hidden rounded-xl border border-slate-800 bg-[#020617]" data-terminal-view={sessionId}>
      <div className="flex shrink-0 items-center gap-2 border-b border-slate-800 bg-slate-900 px-3 py-1.5 text-xs" data-terminal-status={status.id}>
        <span className={`h-2 w-2 shrink-0 rounded-full ${status.dot}`} />
        <span className="font-medium text-slate-200">{status.label}</span>
        <span className="truncate text-slate-500">{status.detail}</span>
        <span className="ml-auto shrink-0 text-slate-500">
          {pipe ? "파이프 출력 — 대화형 터미널 아님" : `대화형 터미널 (PTY) · ${session.shell_label}`}
        </span>
        {!live && onRestart && session.kind === "managed" && (
          <button
            type="button"
            data-action="restart"
            disabled={restarting}
            onClick={onRestart}
            className="shrink-0 rounded border border-slate-700 px-2 py-0.5 text-slate-200 hover:bg-slate-800 disabled:opacity-50"
          >
            {restarting ? "재시작 중…" : "새 세션으로 재시작"}
          </button>
        )}
      </div>
      {inputError && live && <div className="shrink-0 bg-rose-950/60 px-3 py-1 text-xs text-rose-300">{inputError}</div>}
      {pipe && live && (
        <div className="shrink-0 px-3 py-1 text-xs text-slate-500">파이프 모드는 구조화 로그 수집용입니다. 키 입력은 전달되지 않으며 프롬프트·에코가 없습니다.</div>
      )}
      <div
        ref={host}
        className="min-h-0 flex-1 overflow-hidden p-1"
        data-terminal={sessionId}
        onMouseDown={() => termRef.current?.focus()}
      />
    </div>
  );
}

function statusOf(s: SessionSnapshot, link: Link): { id: string; label: string; detail: string; dot: string } {
  if (link.kind === "failed") {
    return {
      id: "failed",
      label: "연결 실패",
      detail: link.savedTail
        ? `실시간 터미널이 아닙니다 — 저장된 마지막 출력(마스킹된 16KB)만 표시합니다. (${link.message})`
        : `출력 스트림을 열 수 없습니다: ${link.message}`,
      dot: "bg-rose-500",
    };
  }
  if (!s.live) {
    if (s.error && !s.started_at) return { id: "spawn-failed", label: "실행 실패", detail: s.error, dot: "bg-rose-500" };
    const code = s.exit_code ?? null;
    return {
      id: "exited",
      label: "종료됨",
      detail: `${code === null ? "종료 코드 알 수 없음" : `종료 코드 ${code}`} · 읽기 전용`,
      dot: code === 0 ? "bg-slate-500" : "bg-amber-500",
    };
  }
  if (link.kind === "connecting") return { id: "connecting", label: "연결 중…", detail: "", dot: "bg-sky-500 animate-pulse" };
  return { id: "running", label: "실행 중", detail: s.pid ? `PID ${s.pid} · 선택 후 Ctrl+C 복사 / Ctrl+V 붙여넣기` : "", dot: "bg-emerald-500" };
}

function copyText(text: string) {
  if (!text) return;
  navigator.clipboard?.writeText(text).catch(() => fallbackCopy(text)) ?? fallbackCopy(text);
}

function fallbackCopy(text: string) {
  const ta = document.createElement("textarea");
  ta.value = text;
  ta.style.position = "fixed";
  ta.style.opacity = "0";
  document.body.appendChild(ta);
  ta.select();
  try {
    document.execCommand("copy");
  } finally {
    ta.remove();
  }
}
