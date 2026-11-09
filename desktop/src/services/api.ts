import { Channel, invoke } from "@tauri-apps/api/core";
import type {
  AdapterInfo,
  AgentAsset,
  AssetInput,
  AssetKind,
  ImportOutcome,
  EventEvidence,
  FileDiff,
  SessionCategory,
  SessionLogView,
  SessionNotes,
  SessionReview,
  SourceCandidate,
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
  Board,
  CancelReport,
  Diagnosis,
  SupportAction,
  SupportAskInput,
  SupportConfig,
  SupportRun,
  SupportState,
  RemoteConfig,
  FsCheck,
  FsListing,
  FsLoc,
  FsSearch,
  SavedPaths,
  RemoteDevice,
  RemotePairing,
  RemoteState,
  CloneJob,
  CreateProjectInput,
  Delivery,
  MergePreview,
  Placement,
  PlacementInput,
  Policy,
  RepoOverview,
  Run,
  RuntimeSupport,
  Task,
  TaskInput,
  RestartBatch,
  RestartPlan,
} from "../types";

export interface OutputChunk {
  data: string;
  replay: boolean;
}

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
  restartSession: (id: string) => rpc<SessionSnapshot>("restart_session", { id }),
  /** Sessions of the scope (all, or one project's) and whether each can be restarted. Read-only. */
  restartPlan: (projectId: string | null) => rpc<RestartPlan>("restart_plan", { project_id: projectId }),
  /** Start a bulk restart; idempotent on `batchId` (a resend starts nothing new). */
  restartSessions: (batchId: string, projectId: string | null, targets: Array<{ id: string; live: boolean }>, allowRunning: boolean) =>
    rpc<RestartBatch>("restart_sessions", { batch_id: batchId, project_id: projectId, targets, allow_running: allowRunning }),
  restartBatch: (batchId: string) => rpc<RestartBatch | null>("restart_batch", { batch_id: batchId }),
  restartBatches: () => rpc<RestartBatch[]>("restart_batches"),
  cancelRestartBatch: (batchId: string) => rpc<RestartBatch>("cancel_restart_batch", { batch_id: batchId }),
  /** null = back to automatic. Metadata only; the process is untouched. */
  setSessionCategory: (id: string, category: SessionCategory | null) => rpc<SessionSnapshot>("set_session_category", { id, category }),
  setAiIdentity: (id: string, runtime: string | null, retry = false) => rpc<SessionSnapshot>("set_ai_identity", { id, runtime, retry }),
  getSessionNotes: (id: string) => rpc<SessionNotes>("get_session_notes", { id }),
  /** Stored only — a verification command is never executed. */
  setSessionNotes: (id: string, notes: Partial<SessionNotes>) => rpc<SessionNotes>("set_session_notes", { id, notes }),
  listSessionNotes: () => rpc<Record<string, SessionNotes>>("list_session_notes"),
  sessionReview: (id: string) => rpc<SessionReview>("session_review", { id }),
  /** Read-only diff of one file in the session's working folder. */
  sessionFileDiff: (id: string, path: string) => rpc<FileDiff>("session_file_diff", { id, path }),
  eventEvidence: (ids: string[]) => rpc<EventEvidence[]>("event_evidence", { ids }),
  sessionLog: (id: string, after: number, limit = 2000) => rpc<SessionLogView>("session_log", { id, after, limit }),
  listAssets: (query?: string, kind?: AssetKind | "") => rpc<AgentAsset[]>("list_assets", { query: query ?? null, kind: kind || null }),
  getAsset: (id: string) => rpc<AgentAsset>("get_asset", { id }),
  createAsset: (asset: AssetInput) => rpc<AgentAsset>("create_asset", { asset }),
  updateAsset: (id: string, asset: AssetInput) => rpc<AgentAsset>("update_asset", { id, asset }),
  deleteAsset: (id: string) => rpc<boolean>("delete_asset", { id }),
  importAssets: (path: string, mode: "copy" | "reference", projectId?: string | null) =>
    rpc<ImportOutcome[]>("import_assets", { path, mode, project_id: projectId ?? null }),
  refreshAsset: (id: string) => rpc<AgentAsset>("refresh_asset", { id }),
  scanAssetSources: (projectId?: string | null) => rpc<SourceCandidate[]>("scan_asset_sources", { project_id: projectId ?? null }),
  /**
   * Stream terminal output. The first message (`replay: true`) is the current
   * scrollback, possibly empty; later messages are live output. Returns a key
   * used to detach.
   */
  attachOutput: (id: string, onChunk: (chunk: OutputChunk) => void) => {
    const channel = new Channel<OutputChunk>();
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
  // ---- project work ----
  runtimes: () => rpc<RuntimeSupport[]>("runtimes"),
  createProject: (project: CreateProjectInput) => rpc<{ project: Project | null; clone_job: CloneJob | null }>("create_project", { project }),
  cloneJob: (id: string) => rpc<CloneJob>("clone_job", { id }),
  cancelClone: (id: string) => rpc<void>("cancel_clone", { id }),
  updateProject: (id: string, patch: { name?: string; description?: string; default_runtime?: string; default_model?: string; policy?: Policy }) =>
    rpc<Project>("update_project", { id, patch }),
  connectGit: (id: string, branch: string | null, remoteUrl: string | null) => rpc<Project>("connect_git", { id, branch, remote_url: remoteUrl }),
  projectBoard: (projectId: string, full = false) => rpc<Board>("project_board", { project_id: projectId, full }),
  createPlacement: (projectId: string, placement: PlacementInput) => rpc<Placement>("create_placement", { project_id: projectId, placement }),
  updatePlacement: (id: string, placement: PlacementInput) => rpc<Placement>("update_placement", { id, placement }),
  retirePlacement: (id: string) => rpc<Placement>("retire_placement", { id }),
  setManager: (projectId: string, placement: PlacementInput, stopActive: boolean) =>
    rpc<{ placement: Placement; note: string }>("set_manager", { project_id: projectId, placement, stop_active: stopActive }),
  assetPlacements: (assetId: string) => rpc<Placement[]>("asset_placements", { asset_id: assetId }),
  createTask: (projectId: string, task: TaskInput) => rpc<Task>("create_task", { project_id: projectId, task }),
  assignTask: (id: string, placementId: string) => rpc<Task>("assign_task", { id, placement_id: placementId }),
  setTaskDependencies: (id: string, dependsOn: string[]) => rpc<Task>("set_task_dependencies", { id, depends_on: dependsOn }),
  approveTask: (id: string) => rpc<Task>("approve_task", { id }),
  cancelTask: (id: string, reason?: string) => rpc<CancelReport>("cancel_task", { id, reason: reason ?? null }),
  retryTask: (id: string) => rpc<Task>("retry_task", { id }),
  sendMessage: (projectId: string, text: string, acceptance: string, constraints: string) =>
    rpc<Delivery>("send_message", { project_id: projectId, text, acceptance, constraints }),
  answerQuestion: (runId: string, questionId: string, answer: string) => rpc<Run>("answer_question", { run_id: runId, question_id: questionId, answer }),
  stopManager: (projectId: string) => rpc<number>("stop_manager", { project_id: projectId }),
  requeueInbox: (projectId: string) => rpc<number>("requeue_inbox", { project_id: projectId }),
  // ---- git (project repository; path = project folder or one of its worktrees) ----
  repoOverview: (projectId: string, path?: string | null) => rpc<RepoOverview>("repo_overview", { project_id: projectId, path: path ?? null }),
  gitAddRemote: (projectId: string, name: string, url: string) => rpc<void>("git_add_remote", { project_id: projectId, name, url }),
  gitSetRemoteUrl: (projectId: string, name: string, url: string) => rpc<void>("git_set_remote_url", { project_id: projectId, name, url }),
  gitCheckRemote: (projectId: string, name: string) => rpc<{ heads: number }>("git_check_remote", { project_id: projectId, name }),
  gitFetch: (projectId: string, remote: string, path?: string | null) => rpc<string>("git_fetch", { project_id: projectId, remote, path: path ?? null }),
  gitCreateBranch: (projectId: string, name: string, base: string | null, sw: boolean, path?: string | null) =>
    rpc<void>("git_create_branch", { project_id: projectId, name, base, switch: sw, path: path ?? null }),
  gitSwitchBranch: (projectId: string, name: string, path?: string | null) => rpc<void>("git_switch_branch", { project_id: projectId, name, path: path ?? null }),
  gitStage: (projectId: string, files: string[], path?: string | null) => rpc<void>("git_stage", { project_id: projectId, files, path: path ?? null }),
  gitUnstage: (projectId: string, files: string[], path?: string | null) => rpc<void>("git_unstage", { project_id: projectId, files, path: path ?? null }),
  gitDiff: (projectId: string, cached: boolean, file: string | null, path?: string | null) =>
    rpc<{ text: string; truncated: boolean }>("git_diff", { project_id: projectId, cached, file, path: path ?? null }),
  gitCommit: (projectId: string, message: string, path?: string | null) => rpc<string>("git_commit", { project_id: projectId, message, path: path ?? null }),
  gitPull: (projectId: string, remote: string, branch: string, mode: "ff-only" | "merge" | "rebase", path?: string | null) =>
    rpc<string>("git_pull", { project_id: projectId, remote, branch, mode, path: path ?? null }),
  gitPush: (projectId: string, remote: string, branch: string, setUpstream: boolean, path?: string | null) =>
    rpc<string>("git_push", { project_id: projectId, remote, branch, set_upstream: setUpstream, path: path ?? null }),
  gitAbort: (projectId: string, path?: string | null) => rpc<string>("git_abort", { project_id: projectId, path: path ?? null }),
  mergePreview: (projectId: string, branch: string, target: string) => rpc<MergePreview>("merge_preview", { project_id: projectId, branch, target }),
  mergeBranch: (projectId: string, branch: string, target: string) => rpc<string>("merge_branch", { project_id: projectId, branch, target, confirm: true }),
  // ---- AI support (diagnoses, proposals; the support AI's tools run in the supervisor) ----
  supportState: (projectId: string | null, full = false) => rpc<SupportState>("support_state", { project_id: projectId, full }),
  supportSetConfig: (config: SupportConfig) => rpc<SupportConfig>("support_set_config", { config }),
  supportTest: (config: SupportConfig | null) => rpc<SupportRun>("support_test", { config }),
  supportAsk: (input: SupportAskInput) => rpc<Diagnosis>("support_ask", { input }),
  supportAnalyze: (id: string) => rpc<Diagnosis>("support_analyze", { id }),
  supportSetStatus: (id: string, status: "on_hold" | "resolved" | "new") => rpc<Diagnosis>("support_set_status", { id, status }),
  supportPropose: (diagnosisId: string, action: string, taskId: string | null, text?: string) =>
    rpc<SupportAction>("support_propose", { diagnosis_id: diagnosisId, action, task_id: taskId, text: text ?? null }),
  supportDecide: (id: string, decision: "approve" | "hold" | "reject", key: string) => rpc<SupportAction>("support_decide", { id, decision, key }),
  // ---- path picker (read-only browsing, host or WSL) ----
  fsRoots: (env: string, distro: string | null) => rpc<Array<{ label: string; path: string }>>("fs_roots", { env, distro }),
  fsList: (loc: FsLoc, files: boolean, exts: string[] = []) => rpc<FsListing>("fs_list", { loc, files, exts }),
  fsCheck: (loc: FsLoc) => rpc<FsCheck>("fs_check", { loc }),
  fsSearch: (loc: FsLoc, query: string, files: boolean) => rpc<FsSearch>("fs_search", { loc, query, files }),
  pathsGet: () => rpc<SavedPaths>("paths_get"),
  pathsTouch: (loc: FsLoc, kind: "dir" | "file") => rpc<SavedPaths>("paths_touch", { loc, kind }),
  pathsFavorite: (loc: FsLoc, kind: "dir" | "file", on: boolean) => rpc<SavedPaths>("paths_favorite", { loc, kind, on }),
  // ---- phone connection (owner side) ----
  remoteState: () => rpc<RemoteState>("remote_state"),
  remoteSetConfig: (config: RemoteConfig) => rpc<RemoteState>("remote_set_config", { config }),
  remotePairStart: (permission: string, projectScope: string, projectIds: string[]) =>
    rpc<RemotePairing>("remote_pair_start", { permission, project_scope: projectScope, project_ids: projectIds }),
  remotePairCancel: (code: string) => rpc<boolean>("remote_pair_cancel", { code }),
  remoteDeviceUpdate: (id: string, permission: string, projectScope: string, projectIds: string[], name?: string) =>
    rpc<RemoteDevice>("remote_device_update", { id, permission, project_scope: projectScope, project_ids: projectIds, name: name ?? null }),
  remoteRevoke: (id: string) => rpc<RemoteDevice>("remote_revoke", { id }),
  supervisorStatus: () => invoke<SupervisorStatus>("supervisor_status"),
  quitApp: (mode: "gui" | "all") => invoke<void>("quit_app", { mode }),
};

export function errorText(e: unknown): string {
  if (typeof e === "string") return e;
  if (e instanceof Error) return e.message;
  return JSON.stringify(e);
}
