import { Channel, invoke } from "@tauri-apps/api/core";
import type {
  AdapterInfo,
  AgentDockEvent,
  AppInfo,
  AppNotification,
  AppSettings,
  GitChanges,
  HookStatus,
  MetricPoint,
  Project,
  ProjectInfo,
  ResourceSample,
  SessionSnapshot,
  SessionSpec,
  ShellOption,
  SupervisorStatus,
  TransitionRecord,
  WorktreeView,
  WslStatus,
} from "../types";

/** Every core call goes through the GUI process to the Session Supervisor. */
export function rpc<T>(method: string, params: Record<string, unknown> = {}): Promise<T> {
  return invoke<T>("rpc", { method, params });
}

export const api = {
  appInfo: () => rpc<AppInfo>("app_info"),
  wslStatus: () => rpc<WslStatus>("wsl_status"),
  listShells: () => rpc<ShellOption[]>("list_shells"),
  createSession: (spec: SessionSpec) => rpc<SessionSnapshot>("create_session", { spec }),
  listSessions: () => rpc<SessionSnapshot[]>("list_sessions"),
  getSession: (id: string) => rpc<SessionSnapshot | null>("get_session", { id }),
  stopSession: (id: string) => rpc<void>("stop_session", { id }),
  removeSession: (id: string) => rpc<void>("remove_session", { id }),
  writeInput: (id: string, data: string) => rpc<void>("write_input", { id, data }),
  resizeSession: (id: string, cols: number, rows: number) => rpc<void>("resize_session", { id, cols, rows }),
  /** Returns a key used to detach. */
  attachOutput: (id: string, onChunk: (chunk: string) => void) => {
    const channel = new Channel<string>();
    channel.onmessage = onChunk;
    return invoke<string>("attach_output", { id, channel });
  },
  detachOutput: (key: string) => invoke<void>("detach_output", { key }),
  sessionOutputText: (id: string) => rpc<string | null>("session_output_text", { id }),
  trainingMetrics: (sessionId: string) => rpc<MetricPoint[]>("training_metrics", { session_id: sessionId }),
  listEvents: (opts: { sessionId?: string; projectId?: string; limit?: number } = {}) =>
    rpc<AgentDockEvent[]>("list_events", { session_id: opts.sessionId ?? null, project_id: opts.projectId ?? null, limit: opts.limit ?? 200 }),
  listTransitions: (sessionId: string) => rpc<TransitionRecord[]>("list_transitions", { session_id: sessionId }),
  ingestEvent: (json: string) => rpc<string>("ingest_event", { json }),
  getSettings: () => rpc<AppSettings>("get_settings"),
  saveSettings: (settings: AppSettings) => rpc<AppSettings>("save_settings", { settings }),
  listProjects: () => rpc<ProjectInfo[]>("list_projects"),
  registerProject: (name: string, path: string, environment: string, wslDistro: string | null) =>
    rpc<Project>("register_project", { name, path, environment, wsl_distro: wslDistro }),
  unregisterProject: (id: string) => rpc<boolean>("unregister_project", { id }),
  projectWorktrees: (projectId: string) => rpc<WorktreeView[]>("project_worktrees", { project_id: projectId }),
  gitChanges: (path: string, limit = 200) => rpc<GitChanges>("git_changes", { path, limit }),
  suggestWorktreePath: (projectId: string, branch: string) => rpc<string>("suggest_worktree_path", { project_id: projectId, branch }),
  createWorktree: (projectId: string, branch: string, path: string | null, base: string | null) =>
    rpc<WorktreeView>("create_worktree", { project_id: projectId, branch, path, base }),
  removeWorktree: (projectId: string, path: string) => rpc<void>("remove_worktree", { project_id: projectId, path }),
  exportEvents: (opts: { sessionId?: string; projectId?: string } = {}) =>
    rpc<{ path: string; count: number }>("export_events", { session_id: opts.sessionId ?? null, project_id: opts.projectId ?? null }),
  deleteEvents: (opts: { sessionId?: string; projectId?: string } = {}) =>
    rpc<number>("delete_events", { session_id: opts.sessionId ?? null, project_id: opts.projectId ?? null, confirm: true }),
  resourceSample: () => rpc<ResourceSample>("resource_sample"),
  adapters: () => rpc<AdapterInfo[]>("adapters"),
  listNotifications: (limit = 100) => rpc<AppNotification[]>("list_notifications", { limit }),
  markNotificationsRead: (ids?: string[]) => rpc<number>("mark_notifications_read", ids ? { ids } : {}),
  clearNotifications: () => rpc<number>("clear_notifications"),
  claudeHooksStatus: () => rpc<HookStatus>("claude_hooks_status"),
  claudeHooksPreview: () => rpc<{ before: unknown; after: unknown; settings_path: string }>("claude_hooks_preview"),
  claudeHooksInstall: () => rpc<{ backup_path: string | null; changed_events: string[]; status: HookStatus }>("claude_hooks_install", { consent: true }),
  claudeHooksUninstall: () => rpc<{ backup_path: string | null; changed_events: string[]; status: HookStatus }>("claude_hooks_uninstall"),
  supervisorStatus: () => invoke<SupervisorStatus>("supervisor_status"),
  quitApp: (mode: "gui" | "all") => invoke<void>("quit_app", { mode }),
};

export function errorText(e: unknown): string {
  if (typeof e === "string") return e;
  if (e instanceof Error) return e.message;
  return JSON.stringify(e);
}
