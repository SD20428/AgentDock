import { FitAddon } from "@xterm/addon-fit";
import { Terminal } from "@xterm/xterm";
import "@xterm/xterm/css/xterm.css";
import { useEffect, useRef, useState } from "react";
import { api, errorText } from "../services/api";

interface Props {
  sessionId: string;
  live: boolean;
}

/**
 * xterm.js viewer. Mounting attaches an output channel; unmounting (hiding the
 * panel) detaches it. The process and the core's output collection are not
 * affected by either.
 */
export function TerminalView({ sessionId, live }: Props) {
  const host = useRef<HTMLDivElement>(null);
  const [note, setNote] = useState<string | null>(null);

  useEffect(() => {
    if (!host.current) return;
    const term = new Terminal({
      fontFamily: "Cascadia Mono, Consolas, 'D2Coding', monospace",
      fontSize: 13,
      scrollback: 10000,
      cursorBlink: live,
      disableStdin: !live,
      theme: { background: "#020617", foreground: "#e2e8f0", cursor: "#38bdf8", selectionBackground: "#334155" },
    });
    const fit = new FitAddon();
    term.loadAddon(fit);
    term.open(host.current);
    try {
      fit.fit();
    } catch {
      /* element not laid out yet */
    }

    let disposed = false;
    let attachId: number | null = null;
    let resizeTimer: ReturnType<typeof setTimeout> | undefined;

    const syncSize = () => {
      try {
        fit.fit();
      } catch {
        return;
      }
      if (!live) return;
      clearTimeout(resizeTimer);
      resizeTimer = setTimeout(() => {
        api.resizeSession(sessionId, term.cols, term.rows).catch(() => {});
      }, 120);
    };

    api
      .attachOutput(sessionId, (chunk) => {
        if (!disposed) term.write(chunk);
      })
      .then((id) => {
        if (disposed) api.detachOutput(sessionId, id).catch(() => {});
        else attachId = id;
        syncSize();
      })
      .catch(async (e) => {
        // Session from a previous run: show the persisted tail if any.
        const tail = await api.sessionOutputText(sessionId).catch(() => null);
        if (disposed) return;
        if (tail) {
          term.write(tail.replace(/\r?\n/g, "\r\n"));
          setNote("이전 실행에서 저장된 출력(마스킹된 마지막 16KB)입니다.");
        } else {
          setNote(`출력을 사용할 수 없습니다: ${errorText(e)} (원문 로그는 기본적으로 저장되지 않습니다)`);
        }
      });

    const input = live
      ? term.onData((data) => {
          api.writeInput(sessionId, data).catch((e) => setNote(`입력 실패: ${errorText(e)}`));
        })
      : null;

    const ro = new ResizeObserver(() => syncSize());
    ro.observe(host.current);

    return () => {
      disposed = true;
      clearTimeout(resizeTimer);
      ro.disconnect();
      input?.dispose();
      if (attachId !== null) api.detachOutput(sessionId, attachId).catch(() => {});
      term.dispose();
    };
  }, [sessionId, live]);

  return (
    <div className="flex h-full min-h-0 flex-col">
      {note && <div className="mb-2 rounded bg-slate-800 px-2 py-1 text-xs text-amber-300">{note}</div>}
      {!live && !note && <div className="mb-2 text-xs text-slate-500">종료된 세션 — 읽기 전용</div>}
      <div ref={host} className="min-h-0 flex-1 overflow-hidden rounded-lg border border-slate-800 bg-[#020617] p-1" data-terminal={sessionId} />
    </div>
  );
}
