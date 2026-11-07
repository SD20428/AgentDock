/**
 * Terminal input helpers (pure, unit-tested).
 *
 * Keystrokes must reach the PTY in the order they were typed. Each write is
 * an independent IPC/RPC request and those are handled concurrently, so
 * firing one request per keystroke can reorder fast typing or a paste.
 * `InputQueue` keeps at most one write in flight and batches whatever was
 * typed meanwhile into the next one.
 */

/** Largest single write (the core rejects inputs above 64 KB). */
export const MAX_INPUT_CHUNK = 16 * 1024;

/** Split text into chunks of at most `max` UTF-16 units without breaking surrogate pairs. */
export function splitInput(data: string, max = MAX_INPUT_CHUNK): string[] {
  const out: string[] = [];
  let i = 0;
  while (i < data.length) {
    let end = Math.min(i + max, data.length);
    const last = data.charCodeAt(end - 1);
    if (end < data.length && last >= 0xd800 && last <= 0xdbff) end -= 1;
    out.push(data.slice(i, end));
    i = end;
  }
  return out;
}

export class InputQueue {
  private pending = "";
  private busy = false;
  private closed = false;

  constructor(
    private readonly send: (data: string) => Promise<unknown>,
    private readonly onError: (e: unknown) => void,
  ) {}

  push(data: string) {
    if (this.closed || data === "") return;
    this.pending += data;
    void this.pump();
  }

  /** Drop pending input and ignore further pushes (session ended / view disposed). */
  close() {
    this.closed = true;
    this.pending = "";
  }

  private async pump() {
    if (this.busy) return;
    this.busy = true;
    try {
      while (this.pending && !this.closed) {
        const [chunk] = splitInput(this.pending);
        this.pending = this.pending.slice(chunk.length);
        try {
          await this.send(chunk);
        } catch (e) {
          this.pending = "";
          this.onError(e);
        }
      }
    } finally {
      this.busy = false;
    }
  }
}

export type ClipboardAction = "copy" | "paste" | null;

interface KeyLike {
  type: string;
  key: string;
  ctrlKey: boolean;
  shiftKey: boolean;
  altKey: boolean;
  metaKey: boolean;
}

/**
 * Clipboard policy (like VS Code / Windows Terminal):
 * - Ctrl+C copies when text is selected, otherwise it is sent to the shell (SIGINT).
 * - Ctrl+Shift+C always copies, Ctrl+V and Ctrl+Shift+V paste.
 * Everything else goes to the shell unchanged.
 */
export function clipboardAction(e: KeyLike, hasSelection: boolean): ClipboardAction {
  if (e.type !== "keydown" || !e.ctrlKey || e.altKey || e.metaKey) return null;
  const k = e.key.toLowerCase();
  if (k === "c" && (e.shiftKey || hasSelection)) return "copy";
  if (k === "v") return "paste";
  return null;
}
