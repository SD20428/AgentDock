import { listen } from "@tauri-apps/api/event";
import { createContext, useCallback, useContext, useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { api } from "../services/api";
import type { AgentDockEvent, AppInfo, AppNotification, ResourceSample, SessionSnapshot, SupervisorStatus } from "../types";

export type Page = "dashboard" | "projects" | "sessions" | "agents" | "training" | "system" | "events" | "settings";

interface AppStore {
  sessions: SessionSnapshot[];
  sessionById: Map<string, SessionSnapshot>;
  resource: ResourceSample | null;
  appInfo: AppInfo | null;
  recentAlerts: AgentDockEvent[];
  notifications: AppNotification[];
  supervisor: SupervisorStatus | null;
  /** Increments on every (re)connection to the supervisor; views re-attach on change. */
  epoch: number;
  page: Page;
  selectedSessionId: string | null;
  navigate: (page: Page, sessionId?: string | null) => void;
  refreshSessions: () => Promise<void>;
  refreshNotifications: () => Promise<void>;
  upsertSession: (s: SessionSnapshot) => void;
  dropSession: (id: string) => void;
}

const Ctx = createContext<AppStore | null>(null);

export function AppStoreProvider({ children }: { children: ReactNode }) {
  const [sessions, setSessions] = useState<Map<string, SessionSnapshot>>(new Map());
  const [resource, setResource] = useState<ResourceSample | null>(null);
  const [appInfo, setAppInfo] = useState<AppInfo | null>(null);
  const [recentAlerts, setRecentAlerts] = useState<AgentDockEvent[]>([]);
  const [notifications, setNotifications] = useState<AppNotification[]>([]);
  const [supervisor, setSupervisor] = useState<SupervisorStatus | null>(null);
  const [epoch, setEpoch] = useState(0);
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

  const refreshNotifications = useCallback(async () => {
    setNotifications(await api.listNotifications(100));
  }, []);

  const loadAll = useCallback(() => {
    refreshSessions().catch(() => {});
    refreshNotifications().catch(() => {});
    api.appInfo().then(setAppInfo).catch(() => {});
    api.resourceSample().then(setResource).catch(() => {});
    api
      .listEvents({ limit: 200 })
      .then((evs) => setRecentAlerts(evs.filter((ev) => ev.event_type === "session.failed" || ev.event_type === "resource.warning").slice(0, 20)))
      .catch(() => {});
  }, [refreshSessions, refreshNotifications]);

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
    unlisten.push(listen<AppNotification>("notification", (e) => setNotifications((prev) => [e.payload, ...prev.filter((n) => n.id !== e.payload.id)].slice(0, 200))));
    unlisten.push(listen("resync", () => refreshSessions().catch(() => {})));
    unlisten.push(
      listen<SupervisorStatus>("supervisor-status", (e) => {
        setSupervisor(e.payload);
        if (e.payload.connected) {
          setEpoch((n) => n + 1);
          loadAll();
        }
      }),
    );
    unlisten.push(
      listen<AgentDockEvent>("agentdock-event", (e) => {
        const ev = e.payload;
        if (ev.event_type === "session.failed" || ev.event_type === "resource.warning" || ev.event_type.endsWith(".failed")) {
          setRecentAlerts((prev) => [ev, ...prev.filter((p) => p.event_id !== ev.event_id)].slice(0, 20));
        }
      }),
    );
    api
      .supervisorStatus()
      .then((st) => {
        setSupervisor(st);
        if (st.connected) {
          setEpoch((n) => n + 1);
          loadAll();
        }
      })
      .catch(() => {});
    return () => {
      unlisten.forEach((p) => p.then((f) => f()));
      if (frame.current !== null) cancelAnimationFrame(frame.current);
    };
  }, [refreshSessions, upsertSession, loadAll]);

  const value = useMemo<AppStore>(() => {
    const list = [...sessions.values()].sort((a, b) => b.created_at.localeCompare(a.created_at));
    return {
      sessions: list,
      sessionById: sessions,
      resource,
      appInfo,
      recentAlerts,
      notifications,
      supervisor,
      epoch,
      page,
      selectedSessionId,
      navigate: (p, id) => {
        setPage(p);
        if (id !== undefined) setSelected(id);
      },
      refreshSessions,
      refreshNotifications,
      upsertSession,
      dropSession,
    };
  }, [sessions, resource, appInfo, recentAlerts, notifications, supervisor, epoch, page, selectedSessionId, refreshSessions, refreshNotifications, upsertSession, dropSession]);

  return <Ctx.Provider value={value}>{children}</Ctx.Provider>;
}

export function useApp(): AppStore {
  const v = useContext(Ctx);
  if (!v) throw new Error("useApp outside provider");
  return v;
}
