import { listen } from "@tauri-apps/api/event";
import { createContext, useCallback, useContext, useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { api } from "../services/api";
import type { AgentDockEvent, AppInfo, ResourceSample, SessionSnapshot } from "../types";

export type Page = "dashboard" | "projects" | "sessions" | "agents" | "training" | "system" | "events" | "settings";

interface AppStore {
  sessions: SessionSnapshot[];
  sessionById: Map<string, SessionSnapshot>;
  resource: ResourceSample | null;
  appInfo: AppInfo | null;
  recentAlerts: AgentDockEvent[];
  page: Page;
  selectedSessionId: string | null;
  navigate: (page: Page, sessionId?: string | null) => void;
  refreshSessions: () => Promise<void>;
  upsertSession: (s: SessionSnapshot) => void;
  dropSession: (id: string) => void;
}

const Ctx = createContext<AppStore | null>(null);

export function AppStoreProvider({ children }: { children: ReactNode }) {
  const [sessions, setSessions] = useState<Map<string, SessionSnapshot>>(new Map());
  const [resource, setResource] = useState<ResourceSample | null>(null);
  const [appInfo, setAppInfo] = useState<AppInfo | null>(null);
  const [recentAlerts, setRecentAlerts] = useState<AgentDockEvent[]>([]);
  const [page, setPage] = useState<Page>("dashboard");
  const [selectedSessionId, setSelected] = useState<string | null>(null);

  // Batch high-frequency snapshot updates into one render per animation frame.
  const pending = useRef<Map<string, SessionSnapshot>>(new Map());
  const frame = useRef<number | null>(null);
  const flush = useCallback(() => {
    frame.current = null;
    const batch = pending.current;
    pending.current = new Map();
    setSessions((prev) => {
      const next = new Map(prev);
      batch.forEach((s, id) => next.set(id, s));
      return next;
    });
  }, []);
  const upsertSession = useCallback(
    (s: SessionSnapshot) => {
      pending.current.set(s.id, s);
      if (frame.current === null) frame.current = requestAnimationFrame(flush);
    },
    [flush],
  );

  const refreshSessions = useCallback(async () => {
    const list = await api.listSessions();
    setSessions(new Map(list.map((s) => [s.id, s])));
  }, []);

  const dropSession = useCallback((id: string) => {
    setSessions((prev) => {
      const next = new Map(prev);
      next.delete(id);
      return next;
    });
  }, []);

  useEffect(() => {
    const unlisten: Array<Promise<() => void>> = [];
    unlisten.push(listen<SessionSnapshot>("session-updated", (e) => upsertSession(e.payload)));
    unlisten.push(listen<ResourceSample>("resource-sample", (e) => setResource(e.payload)));
    unlisten.push(
      listen<AgentDockEvent>("agentdock-event", (e) => {
        const ev = e.payload;
        if (ev.event_type === "session.failed" || ev.event_type === "resource.warning" || ev.event_type.endsWith(".failed")) {
          setRecentAlerts((prev) => [ev, ...prev.filter((p) => p.event_id !== ev.event_id)].slice(0, 20));
        }
      }),
    );
    refreshSessions().catch(console.error);
    api.appInfo().then(setAppInfo).catch(console.error);
    api.resourceSample().then(setResource).catch(console.error);
    api
      .listEvents({ limit: 200 })
      .then((evs) =>
        setRecentAlerts(
          evs.filter((ev) => ev.event_type === "session.failed" || ev.event_type === "resource.warning").slice(0, 20),
        ),
      )
      .catch(console.error);
    return () => {
      unlisten.forEach((p) => p.then((f) => f()));
      if (frame.current !== null) cancelAnimationFrame(frame.current);
    };
  }, [refreshSessions, upsertSession]);

  const value = useMemo<AppStore>(() => {
    const list = [...sessions.values()].sort((a, b) => b.created_at.localeCompare(a.created_at));
    return {
      sessions: list,
      sessionById: sessions,
      resource,
      appInfo,
      recentAlerts,
      page,
      selectedSessionId,
      navigate: (p, id) => {
        setPage(p);
        if (id !== undefined) setSelected(id);
      },
      refreshSessions,
      upsertSession,
      dropSession,
    };
  }, [sessions, resource, appInfo, recentAlerts, page, selectedSessionId, refreshSessions, upsertSession, dropSession]);

  return <Ctx.Provider value={value}>{children}</Ctx.Provider>;
}

export function useApp(): AppStore {
  const v = useContext(Ctx);
  if (!v) throw new Error("useApp outside provider");
  return v;
}
