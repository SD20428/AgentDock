import type { Confidence, SessionSnapshot, SessionState } from "../types";

/** How the circular indicator must be drawn. Never invents a percentage. */
export type RingMode =
  | { kind: "indeterminate" }
  | { kind: "determinate"; value: number }
  | { kind: "terminal"; outcome: "completed" | "failed" | "stopped" }
  | { kind: "static"; tone: "idle" | "attention" | "unknown" | "pending" };

export function ringMode(s: Pick<SessionSnapshot, "state" | "progress">): RingMode {
  switch (s.state) {
    case "COMPLETED":
      return { kind: "terminal", outcome: "completed" };
    case "FAILED":
      return { kind: "terminal", outcome: "failed" };
    case "STOPPED":
      return { kind: "terminal", outcome: "stopped" };
    default:
      break;
  }
  const p = s.progress;
  if (typeof p === "number" && Number.isFinite(p) && p >= 0 && p <= 1) {
    return { kind: "determinate", value: p };
  }
  switch (s.state) {
    case "RUNNING":
    case "STARTING":
      return { kind: "indeterminate" };
    case "IDLE":
      return { kind: "static", tone: "idle" };
    case "WAITING_INPUT":
    case "WAITING_APPROVAL":
      return { kind: "static", tone: "attention" };
    case "CREATED":
      return { kind: "static", tone: "pending" };
    default:
      return { kind: "static", tone: "unknown" };
  }
}

export const STATE_LABEL: Record<SessionState, string> = {
  CREATED: "생성됨",
  STARTING: "시작 중",
  RUNNING: "실행 중",
  IDLE: "유휴 (출력 없음)",
  WAITING_INPUT: "입력 대기",
  WAITING_APPROVAL: "승인 대기",
  COMPLETED: "완료",
  FAILED: "실패",
  STOPPED: "중단됨",
  DISCONNECTED: "연결 끊김",
  UNKNOWN: "알 수 없음",
};

export const CONFIDENCE_LABEL: Record<Confidence, string> = {
  observed: "확인됨",
  inferred: "추정",
  unknown: "불확실",
};

export type Tone = "run" | "ok" | "bad" | "warn" | "muted" | "info";

export function stateTone(state: SessionState): Tone {
  switch (state) {
    case "RUNNING":
    case "STARTING":
      return "run";
    case "COMPLETED":
      return "ok";
    case "FAILED":
      return "bad";
    case "WAITING_INPUT":
    case "WAITING_APPROVAL":
    case "DISCONNECTED":
      return "warn";
    case "IDLE":
    case "CREATED":
      return "info";
    default:
      return "muted";
  }
}

export function needsAttention(s: Pick<SessionSnapshot, "state">): boolean {
  return s.state === "WAITING_INPUT" || s.state === "WAITING_APPROVAL";
}

export function isActive(s: Pick<SessionSnapshot, "live">): boolean {
  return s.live;
}

export function formatDuration(ms: number): string {
  if (!Number.isFinite(ms) || ms < 0) return "—";
  const total = Math.floor(ms / 1000);
  const h = Math.floor(total / 3600);
  const m = Math.floor((total % 3600) / 60);
  const sec = total % 60;
  if (h > 0) return `${h}h ${m}m ${sec}s`;
  if (m > 0) return `${m}m ${sec}s`;
  return `${sec}s`;
}

export function sessionElapsed(s: Pick<SessionSnapshot, "started_at" | "ended_at" | "created_at">, now: number): number {
  const start = Date.parse(s.started_at ?? s.created_at);
  const end = s.ended_at ? Date.parse(s.ended_at) : now;
  // Clamp small clock skew between the core timestamp and the UI clock.
  return Math.max(0, end - start);
}

export function formatBytes(n: number): string {
  if (!Number.isFinite(n) || n < 0) return "—";
  const units = ["B", "KB", "MB", "GB", "TB"];
  let i = 0;
  let v = n;
  while (v >= 1024 && i < units.length - 1) {
    v /= 1024;
    i++;
  }
  return `${v.toFixed(v >= 100 || i === 0 ? 0 : 1)} ${units[i]}`;
}

const pad = (n: number) => String(n).padStart(2, "0");

/** HH:MM:SS in local time. */
export function formatTime(ts: string | null | undefined): string {
  if (!ts) return "—";
  const d = new Date(ts);
  if (Number.isNaN(d.getTime())) return ts;
  return `${pad(d.getHours())}:${pad(d.getMinutes())}:${pad(d.getSeconds())}`;
}

export function formatDateTime(ts: string | null | undefined): string {
  if (!ts) return "—";
  const d = new Date(ts);
  if (Number.isNaN(d.getTime())) return ts;
  return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())} ${formatTime(ts)}`;
}

export function relativeTime(ts: string | null | undefined, now: number): string {
  if (!ts) return "—";
  const diff = now - Date.parse(ts);
  if (!Number.isFinite(diff)) return "—";
  if (diff < 5000) return "방금";
  if (diff < 60_000) return `${Math.floor(diff / 1000)}초 전`;
  if (diff < 3_600_000) return `${Math.floor(diff / 60_000)}분 전`;
  return `${Math.floor(diff / 3_600_000)}시간 전`;
}
