import type { SessionSnapshot } from "../types";

/**
 * "Needs attention" classification. Only explicit states count as approval /
 * input waits (they come from explicit events: Claude Code permission or idle
 * notifications, "Stop" → waiting for the next prompt, etc.). Silence is never
 * turned into "waiting for approval": it is reported as "check status" with
 * the threshold that was used.
 */
export type AttentionKind = "approval" | "input" | "failed" | "check";

export interface Attention {
  kind: AttentionKind;
  label: string;
  /** Why (evidence or rule) — shown next to the item. */
  reason: string;
  /** Event / output time that the item is based on. */
  at: string | null;
}

export const ATTENTION_LABEL: Record<AttentionKind, string> = {
  approval: "승인 대기",
  input: "입력 대기",
  failed: "실패",
  check: "상태 확인 필요",
};
export const ATTENTION_ORDER: AttentionKind[] = ["approval", "input", "failed", "check"];

/** Most recent of the event time, the receive time and the output time. */
export function lastSignal(s: Pick<SessionSnapshot, "last_event_at" | "last_output_at" | "last_received_at">): string | null {
  const ts = [s.last_event_at, s.last_output_at, s.last_received_at].filter((t): t is string => !!t);
  if (ts.length === 0) return null;
  return ts.reduce((a, b) => (Date.parse(a) >= Date.parse(b) ? a : b));
}

function mins(secs: number): string {
  return secs >= 120 ? `${Math.round(secs / 60)}분` : `${Math.round(secs)}초`;
}

export function attentionOf(s: SessionSnapshot, nowMs: number, stallSecs: number): Attention | null {
  const reason = s.state_reason || "";
  switch (s.state) {
    case "WAITING_APPROVAL":
      return { kind: "approval", label: ATTENTION_LABEL.approval, reason: reason || "승인 요청 이벤트", at: s.last_event_at };
    case "WAITING_INPUT":
      return { kind: "input", label: ATTENTION_LABEL.input, reason: reason || "입력 대기 이벤트", at: s.last_event_at };
    case "FAILED":
      return { kind: "failed", label: ATTENTION_LABEL.failed, reason: s.error || reason || "실패로 종료", at: s.ended_at ?? s.last_event_at };
  }
  if (!s.live) return null;
  if (s.state === "DISCONNECTED") {
    return { kind: "check", label: ATTENTION_LABEL.check, reason: `모니터링 연결 끊김 — ${reason || "이후 이력이 수집되지 않았을 수 있음"}`, at: lastSignal(s) };
  }
  if (s.state === "UNKNOWN") {
    return { kind: "check", label: ATTENTION_LABEL.check, reason: "상태를 판단할 이벤트가 없습니다", at: lastSignal(s) };
  }
  // Silence: only for AI / observed runs (an idle shell at its prompt is normal).
  const watched = s.kind === "observed" || !!s.agent;
  if (watched && (s.state === "RUNNING" || s.state === "IDLE")) {
    const last = lastSignal(s);
    const silent = last ? (nowMs - Date.parse(last)) / 1000 : 0;
    if (last && silent >= stallSecs) {
      return {
        kind: "check",
        label: ATTENTION_LABEL.check,
        reason: `${mins(silent)}간 이벤트·출력 없음 (기준: 알림 설정의 정체 감지 ${mins(stallSecs)}) — 승인/입력 대기 여부는 알 수 없음`,
        at: last,
      };
    }
  }
  return null;
}

export type ReplyMode = "terminal" | "stdin" | "external" | "none";

/** Can the user answer from AgentDock? Decided by the actual I/O connection. */
export function replyMode(s: Pick<SessionSnapshot, "kind" | "live" | "io_mode">): { mode: ReplyMode; text: string } {
  if (s.kind === "observed") return { mode: "external", text: "AgentDock에서 응답할 수 없습니다 — 원래 실행 중인 터미널/앱에서 응답하세요 (관찰 전용)" };
  if (!s.live) return { mode: "none", text: "종료된 세션 — 응답할 수 없습니다" };
  if (s.io_mode === "pty") return { mode: "terminal", text: "세션 상세의 터미널에서 직접 응답할 수 있습니다" };
  if (s.io_mode === "pipe") return { mode: "stdin", text: "파이프 세션 — 입력은 stdin으로만 전달됩니다 (프롬프트·에코 없음)" };
  return { mode: "none", text: "입력 연결이 없습니다" };
}
