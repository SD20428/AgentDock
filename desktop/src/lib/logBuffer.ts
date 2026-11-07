import type { LogLine, SessionLogView } from "../types";

/** Lines kept in the viewer (the core keeps at most 5000 per session too). */
export const VIEW_MAX_LINES = 5000;

export interface LogBuffer {
  sessionId: string;
  lines: LogLine[];
  /** Next seq to request. */
  next: number;
  /** Lines were evicted before this viewer could read them. */
  gap: boolean;
  /** Lines dropped by the viewer's own cap. */
  trimmed: number;
}

export function emptyBuffer(sessionId: string): LogBuffer {
  return { sessionId, lines: [], next: 0, gap: false, trimmed: 0 };
}

/**
 * Merge one poll result. Only lines with `seq >= next` of the same session are
 * appended, so a late or repeated response never duplicates or mixes lines.
 */
export function mergeLog(buf: LogBuffer, sessionId: string, view: SessionLogView, max = VIEW_MAX_LINES): LogBuffer {
  if (sessionId !== buf.sessionId) return buf;
  const fresh = view.lines.filter((l) => l.seq >= buf.next);
  if (fresh.length === 0 && !view.gap) return buf;
  let lines = buf.lines.concat(fresh);
  let trimmed = buf.trimmed;
  if (lines.length > max) {
    trimmed += lines.length - max;
    lines = lines.slice(lines.length - max);
  }
  const last = fresh.length ? fresh[fresh.length - 1].seq + 1 : buf.next;
  return { sessionId, lines, next: Math.max(last, buf.next), gap: buf.gap || view.gap, trimmed };
}

export interface LogQuery {
  text: string;
  sources: Set<LogLine["source"]>;
}

export function filterLines(lines: LogLine[], q: LogQuery): LogLine[] {
  const t = q.text.trim().toLowerCase();
  return lines.filter((l) => (q.sources.size === 0 || q.sources.has(l.source)) && (!t || l.text.toLowerCase().includes(t)));
}
