// AgentDock Remote API v1 — the contract the mobile client expects from the computer.
// Spec: docs/API_CONTRACT.md. Field names follow desktop/src/types (Task, Run, Placement, …)
// so the desktop side can map its existing orchestrator objects without renaming.
// NOTE: as of 2026-11-08 the computer does NOT implement this API yet.

export const API_VERSION = "1";
export const API_PREFIX = "/remote/v1";

// ---------- errors ----------

export const ERROR_CODES = [
  "unsupported_version",
  "unauthorized", // no / malformed / expired token
  "device_revoked", // device credential was revoked on the computer
  "forbidden_project", // device has no access to that project
  "forbidden_scope", // device is read-only, action needs "control"
  "pairing_code_invalid",
  "pairing_code_expired",
  "pairing_closed", // remote pairing is switched off on the computer
  "remote_disabled", // remote access switched off on the computer
  "not_found",
  "not_supported", // runtime / session does not support the action
  "stale_version", // expected_version no longer matches (someone else acted)
  "already_handled", // question / approval already answered or expired
  "request_id_conflict", // same request_id reused with a different body
  "rate_limited",
  "payload_too_large",
  "invalid_request",
  "computer_busy",
  "internal",
] as const;
export type ErrorCode = (typeof ERROR_CODES)[number];

export interface ApiErrorBody {
  error: { code: ErrorCode; message: string; retryable: boolean; retry_after_secs?: number };
}

// ---------- discovery & pairing ----------

/** GET /remote/v1/info — unauthenticated, no project data. */
export interface ServerInfo {
  api_versions: string[];
  computer_id: string;
  computer_name: string;
  pairing_open: boolean;
  /** "lan" | "relay" — how this address reaches the computer. */
  network: "lan" | "relay";
}

export type Scope = "read" | "control";

/** POST /remote/v1/pair */
export interface PairRequest {
  code: string;
  device_name: string;
  /** API version the client will speak. */
  api_version: string;
}

export interface PairResponse {
  device_id: string;
  /** Device-specific bearer token. Never the Supervisor management token. */
  token: string;
  token_expires_at: string | null;
  computer_id: string;
  computer_name: string;
  scopes: Scope[];
  /** "all" or the explicit list of project ids the device may see. */
  projects: "all" | string[];
}

/** GET /remote/v1/capabilities — validates the token and tells the client what it may show. */
export interface Capabilities {
  api_version: string;
  computer_id: string;
  computer_name: string;
  device: { id: string; name: string; scopes: Scope[]; projects: "all" | string[]; paired_at: string };
  features: {
    goal: boolean;
    start_task: boolean;
    stop: boolean;
    retry: boolean;
    answer: boolean;
    approve: boolean;
    diff: boolean;
    support_diagnosis: boolean;
  };
  runtimes: RuntimeSupport[];
  limits: { max_log_page: number; max_diff_bytes: number; max_goal_chars: number; event_retention: number };
  server_time: string;
}

export interface RuntimeSupport {
  id: string;
  label: string;
  available: boolean;
  delegation: boolean;
  note: string;
}

// ---------- snapshot ----------

export type TaskStatus =
  | "needs_approval"
  | "pending"
  | "blocked"
  | "running"
  | "needs_input"
  | "completed"
  | "failed"
  | "cancelled"
  | "unknown";

export type RunStatus = "starting" | "running" | "completed" | "failed" | "cancelled" | "unknown";

/** Which controls the computer actually allows for this entity right now. */
export interface Controls {
  stop: boolean;
  retry: boolean;
  answer: boolean;
  /** Why a control is missing (observed session, runtime limit, already finished …). */
  reason: string | null;
}

export interface ProjectSummary {
  id: string;
  name: string;
  description: string;
  manager: { placement_id: string; name: string; runtime: string; busy: boolean } | null;
  counts: { running: number; failed: number; attention: number; total: number };
  updated_at: string;
  version: number;
}

export interface Placement {
  id: string;
  project_id: string;
  role: "manager" | "worker";
  name: string;
  role_description: string;
  runtime: string;
  model: string | null;
  generic: boolean;
  retired: boolean;
}

export interface Task {
  id: string;
  project_id: string;
  parent_task_id: string | null;
  depends_on: string[];
  placement_id: string | null;
  title: string;
  instructions: string;
  acceptance: string;
  constraints: string;
  status: TaskStatus;
  status_reason: string;
  created_by: "user" | "manager" | "agent";
  attempts: number;
  current_run_id: string | null;
  created_at: string;
  updated_at: string;
  started_at: string | null;
  ended_at: string | null;
  controls: Controls;
  version: number;
}

export interface Verification {
  command: string;
  result: string;
  passed: boolean | null;
}

export interface RunResultSummary {
  reported: boolean;
  outcome: "success" | "partial" | "failed" | null;
  summary: string;
  changed_files: { status: string; path: string }[];
  verification: Verification[];
  remaining_issues: string[];
  /** Computer-collected evidence, separate from what the AI claims. */
  collected: { exit_code: number | null; commits: string[]; tool_failures: number; runtime_error: boolean };
}

export interface Run {
  id: string;
  project_id: string;
  kind: "manager_turn" | "task";
  task_id: string | null;
  placement_id: string;
  /** Sub-agent runs point at the run that spawned them. */
  parent_run_id: string | null;
  attempt: number;
  /** "managed" = started by AgentDock; "observed" = only watched (no control). */
  session_kind: "managed" | "observed";
  status: RunStatus;
  status_reason: string;
  created_at: string;
  started_at: string | null;
  ended_at: string | null;
  exit_code: number | null;
  has_result: boolean;
  controls: Controls;
  version: number;
}

export type AttentionKind = "question" | "approval" | "failure" | "needs_input";

export interface AttentionItem {
  id: string;
  project_id: string;
  kind: AttentionKind;
  task_id: string | null;
  run_id: string | null;
  title: string;
  /** The question / approval text exactly as the computer has it (masked). */
  text: string;
  /** What approving would allow (approval only). */
  scope: string | null;
  created_at: string;
  expires_at: string | null;
  /** Server-side allowed actions for this item. */
  actions: ("answer" | "approve" | "deny" | "retry" | "open")[];
  version: number;
}

/** GET /remote/v1/projects */
export interface ProjectsSnapshot {
  cursor: string;
  generated_at: string;
  projects: ProjectSummary[];
}

/** GET /remote/v1/projects/{id}/board */
export interface Board {
  cursor: string;
  generated_at: string;
  project: ProjectSummary;
  placements: Placement[];
  tasks: Task[];
  runs: Run[];
  attention: AttentionItem[];
}

// ---------- events ----------

/** State-carrying events: every event contains the full current entity, so a client
 *  can apply it without other context. `version` decides ordering per entity. */
export type RemoteEvent =
  | { seq: number; at: string; type: "project.upsert"; project: ProjectSummary }
  | { seq: number; at: string; type: "project.removed"; project_id: string }
  | { seq: number; at: string; type: "task.upsert"; task: Task }
  | { seq: number; at: string; type: "run.upsert"; run: Run }
  | { seq: number; at: string; type: "attention.upsert"; item: AttentionItem }
  | { seq: number; at: string; type: "attention.removed"; project_id: string; id: string; version: number }
  | { seq: number; at: string; type: "request.update"; request: RequestStatus }
  | { seq: number; at: string; type: "device.revoked"; device_id: string };

/** GET /remote/v1/events?cursor=…&wait=25 */
export interface EventPage {
  events: RemoteEvent[];
  next_cursor: string;
  /** true → the cursor fell outside retention; the client must reload snapshots. */
  reset: boolean;
}

// ---------- logs, results, diff ----------

export interface LogLine {
  seq: number;
  t: string;
  stream: "stdout" | "stderr" | "agent" | "agentdock";
  text: string;
}

/** GET /remote/v1/runs/{id}/log?after=…|before=…&limit=… */
export interface LogPage {
  run_id: string;
  lines: LogLine[];
  first_seq: number;
  last_seq: number;
  /** Older lines exist before `first_seq` that are still retained. */
  has_more_before: boolean;
  /** Lines were dropped by retention between pages. */
  gap: boolean;
  live: boolean;
  retention: "memory" | "persisted_tail" | "none";
}

/** GET /remote/v1/runs/{id}/result */
export interface RunResultView {
  run_id: string;
  task_id: string | null;
  status: RunStatus;
  result: RunResultSummary | null;
  diagnosis: { summary: string; evidence: string[]; suggestions: string[] } | null;
}

/** GET /remote/v1/runs/{id}/diff?path=…&offset=… */
export interface DiffChunk {
  run_id: string;
  path: string;
  text: string;
  offset: number;
  next_offset: number | null;
  total_bytes: number;
}

// ---------- requests (all state-changing actions) ----------

export type RequestKind = "goal" | "start_task" | "stop" | "retry" | "answer" | "approve" | "deny";

export interface RequestBodyMap {
  goal: { goal: string; acceptance: string; constraints: string };
  start_task: { title: string; instructions: string; acceptance: string; constraints: string; placement_id: string; parent_task_id: string | null };
  stop: { run_id: string };
  retry: { task_id: string; run_id: string | null };
  answer: { attention_id: string; answer: string };
  approve: { attention_id: string };
  deny: { attention_id: string; reason: string };
}

export interface RemoteRequest<K extends RequestKind = RequestKind> {
  /** Client-generated UUID. Same id + same body → same result; same id + other body → request_id_conflict. */
  request_id: string;
  kind: K;
  project_id: string;
  /** Version of the target entity the user saw; the computer rejects with stale_version on mismatch. */
  expected_version: number | null;
  body: RequestBodyMap[K];
}

/** accepted ≠ running ≠ completed. "unknown" = the computer cannot confirm the outcome. */
export type RequestState = "accepted" | "running" | "completed" | "failed" | "rejected" | "unknown";

/** POST /remote/v1/requests and GET /remote/v1/requests/{request_id} */
export interface RequestStatus {
  request_id: string;
  kind: RequestKind;
  project_id: string;
  state: RequestState;
  reason: string;
  error_code: ErrorCode | null;
  /** Entities the request created / affected, to navigate to. */
  task_id: string | null;
  run_id: string | null;
  received_at: string;
  updated_at: string;
}
