// M-09: AI common display. The primary type is always "AI"; the concrete product is secondary.
// Remote API v1 only carries the runtime AgentDock was told to launch for a placement / run
// (`claude_code` | `codex`). It carries no detection state, version or execution environment
// (Windows / WSL distro), so those are reported as "not provided" instead of being guessed.

const PRODUCT: Record<string, string> = { claude_code: "Claude Code", codex: "Codex" };

export interface AiLabel {
  /** Always "AI". */
  type: "AI";
  /** Product name, or null when the computer did not say (never substituted). */
  product: string | null;
  /** "AI · Claude Code" / "AI · 종류 미확인" */
  text: string;
}

export function aiLabel(runtime: string | null | undefined): AiLabel {
  const r = (runtime ?? "").trim();
  // Unknown runtime ids are shown as sent, not mapped to a known product.
  const product = r ? PRODUCT[r] ?? r : null;
  return { type: "AI", product, text: `AI · ${product ?? "종류 미확인"}` };
}

/** Shown wherever the execution environment would appear (M-09). */
export const ENVIRONMENT_NOT_PROVIDED = "컴퓨터가 원격 API로 제공하지 않음 (컴퓨터에서 확인)";
