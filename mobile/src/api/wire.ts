// Wire format of the computer's Remote API v1 as implemented in
// desktop/src-tauri/src/remote/ (doc: desktop/docs/REMOTE_API.md). Only what the phone reads.

export const WIRE_API_VERSION = 1;
export const DEFAULT_PORT = 47821;

export interface Envelope<T> {
  api_version: number;
  data?: T;
  error?: WireError;
}

export interface WireError {
  code: string;
  message: string;
  /** stale_state only: the task's current state. */
  current?: { status: string; current_run_id: string | null; updated_at: string };
}

/** QR payload (JSON string). */
export interface PairingPayload {
  app: "agentdock";
  v: number;
  hosts: string[];
  port: number;
  /** SHA-256 (hex) of the computer's self-signed certificate DER. */
  fp: string;
  code: string;
  exp: string;
}

export interface WireHello {
  app: string;
  api_versions: number[];
}

export interface WirePairResponse {
  device_id: string;
  token: string;
  permission: "read" | "operate";
  project_scope: "all" | "selected";
  project_ids: string[];
  computer: { host_id: string; name: string };
}

export interface WireStatus {
  computer: { host_id: string; name: string; os: string; app_version: string; running_sessions: number; server_time: string };
  device: { id: string; name: string; permission: "read" | "operate"; project_scope: "all" | "selected" };
  projects: WireProjectSummary[];
  cursor: string;
}

export interface WireProjectSummary {
  id: string;
  name: string;
  description: string;
  manager: { id: string; name: string; runtime: string } | null;
  manager_busy: boolean;
  manager_hold: string | null;
  tasks_by_status: Record<string, number>;
  active_runs: number;
  open_questions: number;
  needs_approval: number;
}

export interface WirePlacement {
  id: string;
  role: "manager" | "worker";
  name: string;
  role_description: string;
  runtime: string;
  model: string | null;
  generic: boolean;
  retired: boolean;
}

export interface WireTask {
  id: string;
  parent_task_id: string | null;
  depends_on: string[];
  placement_id: string | null;
  title: string;
  instructions: string;
  acceptance: string;
  constraints: string;
  status: string;
  status_reason: string;
  created_by: string;
  isolation: string;
  branch: string | null;
  depth: number;
  attempts: number;
  current_run_id: string | null;
  created_at: string;
  updated_at: string;
  started_at: string | null;
  ended_at: string | null;
  version: { current_run_id: string | null; updated_at: string };
}

export interface WireQuestion {
  id: string;
  text: string;
  asked_at: string;
  answer: string | null;
  answered_at: string | null;
}

export interface WireVerification {
  command: string;
  result: string;
  passed: boolean | null;
}

export interface WireRun {
  id: string;
  kind: "manager_turn" | "task";
  task_id: string | null;
  placement_id: string;
  agent: string;
  runtime: string;
  attempt: number;
  previous_run_id: string | null;
  trigger: string;
  status: string;
  status_reason: string;
  exit_code: number | null;
  session_id: string | null;
  branch: string | null;
  created_at: string;
  started_at: string | null;
  ended_at: string | null;
  plan: string[];
  questions: WireQuestion[];
  created_tasks: string[];
  ai_report: {
    outcome: "success" | "partial" | "failed" | null;
    summary: string;
    artifacts: string[];
    changed_files: string[];
    verification: WireVerification[];
    remaining_issues: string[];
  } | null;
  collected: {
    exit_code: number | null;
    session_state: string | null;
    runtime_error: boolean;
    changed_files: { status: string; path: string }[];
    commits: string[];
    tool_calls: number;
    tool_failures: number;
    commands: WireVerification[];
    final_text: string | null;
  } | null;
}

export interface WireProject {
  project: {
    id: string;
    name: string;
    description: string;
    default_runtime: string;
    manager_placement_id: string | null;
    manager_hold: string | null;
    git_root: string | null;
  };
  manager_busy: boolean;
  placements: WirePlacement[];
  tasks: WireTask[];
  runs: WireRun[];
  /** Older run attempts left out of the default (trimmed) snapshot; `?full=1` returns all. */
  omitted_runs?: number;
  inbox: {
    id: string;
    kind: string;
    task_id: string | null;
    run_id: string | null;
    text: string;
    from_user: boolean;
    dead: boolean;
    created_at: string;
    consumed_by: string | null;
    consumed_at: string | null;
  }[];
  cursor: string;
}

export interface WireLog {
  run_id: string;
  available?: boolean;
  note?: string;
  session_id?: string;
  events: { event_id: string; type: string; at: string; payload: Record<string, unknown> }[];
  stored_events?: number;
  older_available?: boolean;
  retention?: string;
  output_tail?: { available: boolean; truncated?: boolean; text?: string; note?: string } | null;
}

export interface WireFeed {
  cursor: string;
  resync: boolean;
  /** offline: state = shutdown (Supervisor exit) | remote_off | restart (address / port changed). */
  items: { seq: number; at: string; kind: "project" | "session" | "support" | "resync" | "offline"; project_id: string | null; id: string | null; state: string | null }[];
}

/** Write response `data` (also returned with a non-2xx status for rejected writes). */
export interface WireRequest {
  request_id: string;
  action: string;
  target: string;
  /** completed = accepted and processed (NOT run success); accepted = still processing. */
  status: "accepted" | "completed" | "rejected" | "unknown";
  accepted: boolean;
  result: Record<string, unknown> | null;
  error: { code: string; message: string } | null;
  message: string;
  created_at: string;
  finished_at: string | null;
}
