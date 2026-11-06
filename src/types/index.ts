// TypeScript mirror of the Rust core types and the AgentDock Event Schema v1.0
// (schemas/agentdock-event-v1.schema.json). Keep in sync with src-tauri/src/core.

export type Confidence = "observed" | "inferred" | "unknown";

export interface AgentDockEvent {
  schema_version: "1.0";
  event_id: string;
  timestamp: string;
  host_id: string;
  project_id: string | null;
  session_id: string;
  parent_session_id: string | null;
  source: string;
  event_type: string;
  confidence: Confidence;
  payload: Record<string, unknown>;
}

export const SESSION_STATES = [
  "CREATED",
  "STARTING",
  "RUNNING",
  "IDLE",
  "WAITING_INPUT",
  "WAITING_APPROVAL",
  "COMPLETED",
  "FAILED",
  "STOPPED",
  "DISCONNECTED",
  "UNKNOWN",
] as const;
export type SessionState = (typeof SESSION_STATES)[number];

export type ShellKind =
  | { type: "powershell" }
  | { type: "pwsh" }
  | { type: "cmd" }
  | { type: "wsl"; distro: string | null }
  | { type: "posix" }
  | { type: "external"; label: string };

export interface ShellOption {
  shell: ShellKind;
  label: string;
  available: boolean;
  note: string | null;
}

export interface SessionSnapshot {
  id: string;
  name: string;
  kind: "managed" | "observed";
  shell: ShellKind;
  shell_label: string;
  command: string | null;
  cwd: string | null;
  project_id: string | null;
  host_id: string;
  state: SessionState;
  confidence: Confidence;
  state_reason: string;
  pid: number | null;
  created_at: string;
  started_at: string | null;
  ended_at: string | null;
  exit_code: number | null;
  last_activity: string | null;
  last_output_at: string | null;
  progress: number | null;
  error: string | null;
  output_bytes: number;
  live: boolean;
  agent: string | null;
  parent_session_id: string | null;
  subagents: SubagentInfo[];
  training: TrainingInfo | null;
  plan: { done: number; total: number } | null;
  tool_calls: number;
  last_event_at: string | null;
  io_mode: "pty" | "pipe" | "none";
  adapter: string | null;
  adapter_errors: number;
  /** Display category (separate from `agent` / `adapter`). */
  category: SessionCategory;
  /** "auto" = derived from adapter/agent/I-O mode, "user" = chosen by the user. */
  category_source: "auto" | "user";
  /** When AgentDock last received an event (event time itself: last_event_at). */
  last_received_at: string | null;
  git_baseline: GitBaseline | null;
}

export interface GitBaseline {
  toplevel: string;
  head: string | null;
  branch: string | null;
  dirty: string[];
  truncated: boolean;
  captured_at: string;
}

export interface SessionNotes {
  goal: string;
  success_criteria: string;
  verify_command: string;
  memo: string;
  tags: string[];
  archived: boolean;
  updated_at: string;
}

export interface CommandRun {
  event_id: string | null;
  at: string | null;
  source: string;
  command: string;
  truncated: boolean;
  status: "pass" | "fail" | "unknown";
  exit_code: number | null;
  evidence: string;
}

export interface SessionReview {
  session_id: string;
  cwd: string | null;
  state: SessionState;
  live: boolean;
  exit_code: number | null;
  ended_at: string | null;
  toplevel: string | null;
  branch: string | null;
  is_worktree: boolean | null;
  git_error: string | null;
  baseline: GitBaseline | null;
  files: Array<{ status: string; path: string; attribution: "after_start" | "before_start" | "unknown" | "no_baseline"; reported_by_session: boolean }>;
  files_truncated: boolean;
  commits_since_start: string[];
  shared_sessions: Array<{ id: string; name: string; live: boolean }>;
  file_events: Array<{ event_id: string; at: string; path: string; kind: string; source: string }>;
  commands: CommandRun[];
  collects_commands: boolean;
  verification: { command: string | null; status: "pass" | "fail" | "not_run" | "unknown" | "not_set"; reason: string; matched: CommandRun | null };
  notes: SessionNotes;
}

export interface FileDiff {
  path: string;
  mode: "diff" | "untracked" | "none";
  text: string;
  truncated: boolean;
}

export interface EventEvidence {
  event: AgentDockEvent;
  received_at: string;
}

export type SessionCategory = "terminal" | "ai" | "training" | "uncategorized";

export interface LogLine {
  seq: number;
  t: string;
  source: "stdout" | "stderr" | "terminal" | "file" | "tensorboard" | "agentdock";
  kind: "text" | "json" | "csv" | "metrics" | "notice";
  text: string;
  fields?: Record<string, unknown>;
}

export interface LogFileStatus {
  path: string;
  format: "jsonl" | "csv" | "tensorboard";
  status: "waiting" | "ok" | "missing" | "read_error";
  error: string | null;
}

export interface SessionLogView {
  available: boolean;
  live: boolean;
  process_stream: string | null;
  file: LogFileStatus | null;
  lines: LogLine[];
  partial: string | null;
  first_seq: number;
  next_seq: number;
  gap: boolean;
  dropped: number;
  deduped: number;
  retention: "memory" | "persisted_tail" | "none";
  tail: string | null;
}

export type AssetKind = "agent" | "tool";
export type AssetRuntime = "claude_code" | "codex" | "mcp" | "generic";

export interface AgentAsset {
  id: string;
  kind: AssetKind;
  name: string;
  description: string;
  runtime: AssetRuntime;
  format: string;
  content: string;
  storage: "manual" | "copy" | "reference";
  source_path: string | null;
  source_item: string | null;
  source_hash: string | null;
  project_id: string | null;
  meta: Record<string, unknown>;
  created_at: string;
  updated_at: string;
  source_status: "manual" | "ok" | "changed" | "missing" | "unreadable" | "entry_missing";
  source_error: string | null;
  support: string;
  agentdock_support: string;
}

export interface AssetInput {
  kind?: AssetKind;
  name?: string;
  description?: string;
  runtime?: AssetRuntime;
  content?: string;
  project_id?: string;
}

export interface ImportOutcome {
  action: "created" | "updated" | "unchanged" | "error";
  name: string | null;
  asset_id: string | null;
  message: string;
}

export interface SourceCandidate {
  path: string;
  exists: boolean;
  format: string;
  label: string;
  scope: "project" | "user";
}

export interface SubagentInfo {
  agent_id: string;
  agent_type: string | null;
  started_at: string;
  ended_at: string | null;
  state: "RUNNING" | "COMPLETED" | "UNKNOWN";
  last_activity: string | null;
  tool_calls: number;
  /** Delegated task — only when the start event carried it. */
  task?: string | null;
  /** Completion summary — only when the stop event carried it. */
  result_summary?: string | null;
}

export interface TrainingInfo {
  /** started | progress | completed | failed | ended_unconfirmed (session ended without a completion record) */
  status: string;
  epoch: number | null;
  total_epochs: number | null;
  step: number | null;
  total_steps: number | null;
  loss: number | null;
  val_loss: number | null;
  accuracy: number | null;
  val_accuracy: number | null;
  started_at: string | null;
  updated_at: string | null;
  eta_secs: number | null;
  error: string | null;
}

export interface MetricPoint {
  t: string;
  elapsed_secs: number;
  epoch: number | null;
  step: number | null;
  progress: number | null;
  loss: number | null;
  val_loss: number | null;
  accuracy: number | null;
  val_accuracy: number | null;
}

export interface AppNotification {
  id: string;
  kind: string;
  title: string;
  body: string;
  session_id: string | null;
  created_at: string;
  read: boolean;
  toast: boolean;
}

export interface SupervisorStatus {
  connected: boolean;
  pid: number | null;
  port: number | null;
  version: string | null;
  error: string | null;
  connections: number;
}

export interface HookStatus {
  settings_path: string;
  settings_exists: boolean;
  command: string;
  installed_events: string[];
  missing_events: string[];
  outdated: boolean;
  error: string | null;
}

export interface NotificationSettings {
  completed: boolean;
  failed: boolean;
  waiting_approval: boolean;
  waiting_input: boolean;
  stalled: boolean;
  resource: boolean;
  disconnected: boolean;
  workspace_conflict: boolean;
  os_toast: boolean;
  stall_after_secs: number;
  cooldown_secs: number;
}

export interface SessionSpec {
  name?: string | null;
  shell: ShellKind;
  command?: string | null;
  cwd?: string | null;
  project_id?: string | null;
  cols?: number;
  rows?: number;
  io_mode?: "pty" | "pipe" | null;
  adapter?: AdapterId | null;
  jsonl_file?: string | null;
  /** Log file (TensorBoard: file or log folder) followed while the session runs. */
  log_file?: string | null;
  log_format?: "jsonl" | "csv" | "tensorboard" | null;
  /** Explicit category; omitted/null = automatic. */
  category?: SessionCategory | null;
}

export type AdapterId = "codex_jsonl" | "training_jsonl" | "agentdock_jsonl" | "training_csv" | "training_tensorboard";

export interface Transition {
  session_id: string;
  from: SessionState;
  to: SessionState;
  confidence: Confidence;
  reason: string;
  event_id: string | null;
}

export interface TransitionRecord {
  session_id: string;
  from_state: SessionState;
  to_state: SessionState;
  confidence: Confidence;
  reason: string;
  event_id: string | null;
  at: string;
}

export interface ProcessUsage {
  pid: number;
  name: string;
  cpu_percent: number;
  memory_bytes: number;
}

export interface SessionUsage {
  session_id: string;
  root_pid: number;
  process_count: number;
  cpu_percent: number;
  memory_bytes: number;
}

export interface ResourceSample {
  timestamp: string;
  cpu_percent: number;
  cpu_count: number;
  memory_used_bytes: number;
  memory_total_bytes: number;
  app: ProcessUsage | null;
  sessions: SessionUsage[];
  top_processes: ProcessUsage[];
  warnings: string[];
}

export interface GitInfo {
  branch: string | null;
  changed_files: number;
  is_linked_worktree: boolean;
}

export interface Project {
  id: string;
  name: string;
  path: string;
  environment: "windows" | "wsl";
  wsl_distro: string | null;
  created_at: string;
}

export interface ProjectInfo extends Project {
  path_exists: boolean | null;
  wsl_path: string | null;
  git: GitInfo | null;
}

export interface WorktreeSession {
  id: string;
  name: string;
  state: SessionState;
  agent: string | null;
}

export interface WorktreeView {
  path: string;
  head: string | null;
  branch: string | null;
  detached: boolean;
  is_main: boolean;
  locked: boolean;
  prunable: boolean;
  bare: boolean;
  exists: boolean;
  changed_files: number | null;
  sessions: WorktreeSession[];
  /** two or more live sessions (at least one AI agent) share this worktree */
  conflict: boolean;
}

export interface ChangedFile {
  status: string;
  path: string;
}

export interface GitChanges {
  branch: string | null;
  upstream: string | null;
  ahead: number;
  behind: number;
  total: number;
  files: ChangedFile[];
  truncated: boolean;
}

export interface WslStatus {
  installed: boolean;
  distros: string[];
  default_distro: string | null;
  error: string | null;
}

export interface AppSettings {
  idle_after_secs: number;
  persist_output_tail: boolean;
  retention_days: number;
  notifications: NotificationSettings;
}

export interface AppInfo {
  name: string;
  version: string;
  host_id: string;
  platform: string;
  db_version: string;
  event_schema_version: string;
  running_sessions: number;
  sessions_survive_quit: boolean;
  supervisor_pid: number;
  data_dir: string;
}

export interface AdapterInfo {
  id: string;
  name: string;
  status: "available" | "planned";
  planned_events: string[];
}
