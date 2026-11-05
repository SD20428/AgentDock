import type { ShellKind } from "../types";

const MAP: Record<Exclude<ShellKind["type"], "external">, [string, string]> = {
  powershell: ["PS", "bg-blue-600/80"],
  pwsh: ["P7", "bg-blue-500/80"],
  cmd: ["C:", "bg-slate-600"],
  wsl: ["WSL", "bg-orange-600/80"],
  posix: ["$_", "bg-emerald-700"],
};

const AGENT: Record<string, [string, string]> = {
  claude_code: ["CC", "bg-[#c96442]"],
  codex: ["CX", "bg-zinc-600"],
  training: ["TR", "bg-violet-600/90"],
};

/** Program icon: agent badge when the session belongs to an agent/training run. */
export function ShellIcon({ shell, agent }: { shell: ShellKind; agent?: string | null }) {
  const [text, cls] = (agent && AGENT[agent]) || (shell.type === "external" ? ["EXT", "bg-slate-500"] : MAP[shell.type]);
  return (
    <span className={`inline-flex h-5 min-w-5 items-center justify-center rounded px-1 font-mono text-[10px] font-bold text-white ${cls}`} title={agent ?? shell.type}>
      {text}
    </span>
  );
}
