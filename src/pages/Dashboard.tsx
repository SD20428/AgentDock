import { useEffect, useState } from "react";
import { NewSessionForm } from "../components/NewSessionForm";
import { SessionCard } from "../components/SessionCard";
import { StatusBar } from "../components/StatusBar";
import { api } from "../services/api";
import { useApp } from "../stores/AppStore";
import type { ProjectInfo } from "../types";

export function Dashboard() {
  const { sessions, navigate } = useApp();
  const [projects, setProjects] = useState<ProjectInfo[]>([]);
  useEffect(() => {
    api.listProjects().then(setProjects).catch(() => {});
  }, []);

  const active = sessions.filter((s) => s.live);
  const recent = sessions.filter((s) => !s.live).slice(0, 12);
  const open = (id: string) => navigate("sessions", id);

  return (
    <div className="flex flex-col gap-6">
      <StatusBar />

      <section className="rounded-xl border border-slate-800 bg-slate-900/60 p-4">
        <h2 className="mb-3 text-sm font-semibold text-slate-300">새 Managed Session</h2>
        <NewSessionForm projects={projects} />
      </section>

      <section>
        <h2 className="mb-3 flex items-center gap-2 text-sm font-semibold text-slate-300">
          실행 중 <span className="rounded bg-slate-800 px-1.5 text-xs text-slate-400">{active.length}</span>
        </h2>
        {active.length === 0 ? (
          <div className="rounded-xl border border-dashed border-slate-800 p-6 text-center text-sm text-slate-500">실행 중인 세션이 없습니다.</div>
        ) : (
          <div className="grid grid-cols-1 gap-3 lg:grid-cols-2 2xl:grid-cols-3" data-section="active-sessions">
            {active.map((s) => (
              <SessionCard key={s.id} s={s} onOpen={() => open(s.id)} />
            ))}
          </div>
        )}
      </section>

      {recent.length > 0 && (
        <section>
          <h2 className="mb-3 text-sm font-semibold text-slate-300">최근 종료</h2>
          <div className="grid grid-cols-1 gap-3 lg:grid-cols-2 2xl:grid-cols-3" data-section="recent-sessions">
            {recent.map((s) => (
              <SessionCard key={s.id} s={s} onOpen={() => open(s.id)} />
            ))}
          </div>
        </section>
      )}
    </div>
  );
}
