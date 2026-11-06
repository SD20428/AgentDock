import { useApp, type Page } from "../stores/AppStore";

const ITEMS: Array<{ id: Page; label: string; icon: string; planned?: boolean }> = [
  { id: "dashboard", label: "Dashboard", icon: "M3 3h7v9H3zM14 3h7v5h-7zM14 12h7v9h-7zM3 16h7v5H3z" },
  { id: "projects", label: "Projects", icon: "M3 7a2 2 0 012-2h4l2 2h8a2 2 0 012 2v8a2 2 0 01-2 2H5a2 2 0 01-2-2z" },
  { id: "sessions", label: "Sessions", icon: "M4 5h16v14H4zM8 10l3 2-3 2M13 15h3" },
  { id: "agents", label: "Agents", icon: "M12 3v3M5 9h14v10H5zM9 13h.01M15 13h.01M9 17h6" },
  { id: "training", label: "Training", icon: "M4 19l5-6 4 3 7-9M4 5v14h16" },
  { id: "system", label: "System Monitor", icon: "M3 12h4l3-8 4 16 3-8h4" },
  { id: "events", label: "Event History", icon: "M12 7v5l3 3M21 12a9 9 0 11-18 0 9 9 0 0118 0z" },
  { id: "settings", label: "Settings", icon: "M12 15a3 3 0 100-6 3 3 0 000 6zM19.4 15a1.6 1.6 0 00.3 1.8l.1.1a2 2 0 11-2.8 2.8l-.1-.1a1.6 1.6 0 00-2.7 1.1V21a2 2 0 01-4 0v-.1A1.6 1.6 0 007 19.4l-.1.1a2 2 0 11-2.8-2.8l.1-.1A1.6 1.6 0 003 13.9H3a2 2 0 010-4h.1A1.6 1.6 0 004.6 7l-.1-.1a2 2 0 112.8-2.8l.1.1A1.6 1.6 0 0010 3.1V3a2 2 0 014 0v.1a1.6 1.6 0 002.7 1.1l.1-.1a2 2 0 112.8 2.8l-.1.1a1.6 1.6 0 001.1 2.7H21a2 2 0 010 4h-.1a1.6 1.6 0 00-1.5 1z" },
];

export function Sidebar() {
  const { page, navigate, sessions } = useApp();
  const running = sessions.filter((s) => s.live).length;
  // Agents is the definition library (no run count); Training counts running training sessions.
  const training = sessions.filter((s) => s.live && s.category === "training").length;
  return (
    <nav className="flex w-56 shrink-0 flex-col border-r border-slate-800 bg-slate-950 px-3 py-4">
      <div className="mb-6 flex items-center gap-2 px-2">
        <svg viewBox="0 0 512 512" className="h-7 w-7">
          <rect width="512" height="512" rx="96" fill="#0f172a" />
          <circle cx="256" cy="256" r="150" fill="none" stroke="#334155" strokeWidth="44" />
          <path d="M256 106 A150 150 0 1 1 106 256" fill="none" stroke="#38bdf8" strokeWidth="44" strokeLinecap="round" />
        </svg>
        <span className="text-lg font-semibold tracking-tight text-slate-100">AgentDock</span>
      </div>
      <ul className="flex flex-col gap-0.5">
        {ITEMS.map((it) => (
          <li key={it.id}>
            <button
              type="button"
              data-nav={it.id}
              onClick={() => navigate(it.id)}
              className={`flex w-full items-center gap-3 rounded-md px-2.5 py-2 text-sm transition ${
                page === it.id ? "bg-slate-800 text-white" : "text-slate-400 hover:bg-slate-900 hover:text-slate-200"
              }`}
            >
              <svg viewBox="0 0 24 24" className="h-4 w-4 shrink-0" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round">
                <path d={it.icon} />
              </svg>
              <span className="flex-1 text-left">{it.label}</span>
              {it.id === "sessions" && running > 0 && <span className="rounded-full bg-sky-600 px-1.5 text-[10px] font-semibold text-white">{running}</span>}
              {it.id === "training" && training > 0 && <span className="rounded-full bg-emerald-700 px-1.5 text-[10px] font-semibold text-white" title="실행 중인 학습 세션">{training}</span>}
              {it.planned && <span className="text-[10px] text-slate-600">예정</span>}
            </button>
          </li>
        ))}
      </ul>
      <div className="mt-auto px-2 text-[11px] leading-relaxed text-slate-600">
        세션은 Supervisor 프로세스에서 실행되므로 GUI를 닫아도 계속됩니다. 다시 열면 자동으로 재연결합니다.
      </div>
    </nav>
  );
}
