import { Channel, invoke } from "@tauri-apps/api/core";
import type {
  AdapterInfo,
  AgentDockEvent,
  AppInfo,
  AppSettings,
  Project,
  ProjectInfo,
  ResourceSample,
  SessionSnapshot,
  SessionSpec,
  ShellOption,
  TransitionRecord,
  WslStatus,
} from "../types";

export const api = {
  appInfo: () => invoke<AppInfo>("app_info"),
  wslStatus: () => invoke<WslStatus>("wsl_status"),
  listShells: () => invoke<ShellOption[]>("list_shells"),
  createSession: (spec: SessionSpec) => invoke<SessionSnapshot>("create_session", { spec }),
  listSessions: () => invoke<SessionSnapshot[]>("list_sessions"),
  getSession: (id: string) => invoke<SessionSnapshot | null>("get_session", { id }),
  stopSession: (id: string) => invoke<void>("stop_session", { id }),
  removeSession: (id: string) => invoke<void>("remove_session", { id }),
  writeInput: (id: string, data: string) => invoke<void>("write_input", { id, data }),
  resizeSession: (id: string, cols: number, rows: number) => invoke<void>("resize_session", { id, cols, rows }),
  attachOutput: (id: string, onChunk: (chunk: string) => void) => {
    const channel = new Channel<string>();
    channel.onmessage = onChunk;
    return invoke<number>("attach_output", { id, channel });
  },
  detachOutput: (id: string, attachId: number) => invoke<void>("detach_output", { id, attachId }),
  sessionOutputText: (id: string) => invoke<string | null>("session_output_text", { id }),
  listEvents: (opts: { sessionId?: string; projectId?: string; limit?: number } = {}) =>
    invoke<AgentDockEvent[]>("list_events", {
      sessionId: opts.sessionId ?? null,
      projectId: opts.projectId ?? null,
      limit: opts.limit ?? 200,
    }),
  listTransitions: (sessionId: string) => invoke<TransitionRecord[]>("list_transitions", { sessionId }),
  ingestEvent: (json: string) => invoke<string>("ingest_event", { json }),
  getSettings: () => invoke<AppSettings>("get_settings"),
  saveSettings: (settings: AppSettings) => invoke<AppSettings>("save_settings", { settings }),
  listProjects: () => invoke<ProjectInfo[]>("list_projects"),
  registerProject: (name: string, path: string, environment: string, wslDistro: string | null) =>
    invoke<Project>("register_project", { name, path, environment, wslDistro }),
  unregisterProject: (id: string) => invoke<boolean>("unregister_project", { id }),
  resourceSample: () => invoke<ResourceSample>("resource_sample"),
  adapters: () => invoke<AdapterInfo[]>("adapters"),
  quitApp: () => invoke<void>("quit_app"),
};

export function errorText(e: unknown): string {
  if (typeof e === "string") return e;
  if (e instanceof Error) return e.message;
  return JSON.stringify(e);
}
