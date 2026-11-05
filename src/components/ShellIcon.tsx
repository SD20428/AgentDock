import type { ShellKind } from "../types";

const MAP: Record<ShellKind["type"], [string, string]> = {
  powershell: ["PS", "bg-blue-600/80"],
  pwsh: ["P7", "bg-blue-500/80"],
  cmd: ["C:", "bg-slate-600"],
  wsl: ["WSL", "bg-orange-600/80"],
  posix: ["$_", "bg-emerald-700"],
};

export function ShellIcon({ shell }: { shell: ShellKind }) {
  const [text, cls] = MAP[shell.type];
  return (
    <span className={`inline-flex h-5 min-w-5 items-center justify-center rounded px-1 font-mono text-[10px] font-bold text-white ${cls}`}>{text}</span>
  );
}
