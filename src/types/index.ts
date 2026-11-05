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
  | { type: "posix" };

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
}

export interface SessionSpec {
  name?: string | null;
  shell: ShellKind;
  command?: string | null;
  cwd?: string | null;
  project_id?: string | null;
  cols?: number;
  rows?: number;
}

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
}

export interface AdapterInfo {
  id: string;
  name: string;
  status: "available" | "planned";
  planned_events: string[];
}
