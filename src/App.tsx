import { Sidebar } from "./components/Sidebar";
import { Dashboard } from "./pages/Dashboard";
import { Agents, EventHistory, Settings, Training } from "./pages/Other";
import { Projects } from "./pages/Projects";
import { Sessions } from "./pages/Sessions";
import { SystemMonitor } from "./pages/SystemMonitor";
import { AppStoreProvider, useApp, type Page } from "./stores/AppStore";

const TITLES: Record<Page, string> = {
  dashboard: "Dashboard",
  projects: "Projects",
  sessions: "Sessions",
  agents: "Agents",
  training: "Training",
  system: "System Monitor",
  events: "Event History",
  settings: "Settings",
};

function Shell() {
  const { page } = useApp();
  return (
    <div className="flex h-screen overflow-hidden bg-slate-950 text-slate-200">
      <Sidebar />
      <main className="flex min-w-0 flex-1 flex-col">
        <header className="border-b border-slate-800 px-6 py-3">
          <h1 className="text-base font-semibold text-slate-100" data-page-title>
            {TITLES[page]}
          </h1>
        </header>
        <div className={`min-h-0 flex-1 px-6 py-5 ${page === "sessions" ? "overflow-hidden" : "overflow-y-auto"}`} data-page={page}>
          {page === "dashboard" && <Dashboard />}
          {page === "projects" && <Projects />}
          {page === "sessions" && <Sessions />}
          {page === "agents" && <Agents />}
          {page === "training" && <Training />}
          {page === "system" && <SystemMonitor />}
          {page === "events" && <EventHistory />}
          {page === "settings" && <Settings />}
        </div>
      </main>
    </div>
  );
}

export default function App() {
  return (
    <AppStoreProvider>
      <Shell />
    </AppStoreProvider>
  );
}
