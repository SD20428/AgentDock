import type { SessionSnapshot } from "../types";

export const AI_RUNTIME_LABEL: Record<string, string> = { claude_code: "Claude Code", codex: "Codex" };

const STATUS: Record<string, string> = { detecting: "감지 중", connected: "연결됨", unknown: "종류 미확인", ended: "종료됨" };

const EVIDENCE: Record<string, string> = {
  adapter: "구조화 이벤트",
  hook: "훅",
  exec: "AgentDock 실행",
  process: "프로세스",
  manual: "사용자 지정",
};

/** "AI · 연결됨" + the identified product as a secondary badge. */
export function AiBadge({ s }: { s: SessionSnapshot }) {
  const ai = s.ai;
  if (!ai) return null;
  const tone = ai.status === "connected" ? "border-sky-700 text-sky-200" : ai.status === "unknown" ? "border-amber-700 text-amber-200" : "border-slate-600 text-slate-400";
  return (
    <span className="inline-flex items-center gap-1" data-ai-status={ai.status} title={`근거: ${EVIDENCE[ai.evidence] ?? "-"}${ai.detail ? ` · ${ai.detail}` : ""}`}>
      <span className={`rounded border px-1 text-[10px] ${tone}`}>AI · {STATUS[ai.status] ?? ai.status}</span>
      {ai.runtime && <span className="rounded bg-slate-800 px-1 text-[10px] text-slate-300">{AI_RUNTIME_LABEL[ai.runtime] ?? ai.runtime}</span>}
      {ai.environment === "wsl" && <span className="rounded bg-slate-800 px-1 text-[10px] text-slate-400">WSL</span>}
    </span>
  );
}
