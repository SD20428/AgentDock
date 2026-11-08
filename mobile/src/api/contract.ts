// Internal view model used by the screens and the store. Built from the computer's
// Remote API v1 (wire.ts) by map.ts, so the UI does not depend on wire details.

export const API_VERSION = 1;

// ---------- errors ----------

/** Server codes (desktop/docs/REMOTE_API.md) + client-side codes. */
export const ERROR_CODES = [
  "unauthorized",
  "device_revoked",
  "forbidden", // read-only device tried to write
  "pairing_invalid", // wrong or expired code (the computer does not distinguish)
  "not_found", // missing or outside this device's scope
  "bad_request",
  "payload_too_large",
  "request_id_conflict",
  "request_in_progress",
  "stale_state", // expected_run_id no longer current
  "already_handled",
  "rejected", // refused by the orchestrator
  "rate_limited",
  "internal",
  // client side
  "unsupported_version",
  "pairing_expired", // QR `exp` already passed (checked before contacting the computer)
  "pinning_unavailable", // this runtime cannot verify the certificate fingerprint
  "certificate_mismatch", // the server certificate is not the one in the QR (wrong computer or re-created certificate)
] as const;
export type ErrorCode = (typeof ERROR_CODES)[number];

// ---------- device / computer ----------

export type Permission = "read" | "operate";

export interface Capabilities {
  computer: { id: string; name: string; os: string; appVersion: string; serverTime: string };
  device: { id: string; name: string; permission: Permission; projectScope: "all" | "selected" };
  /** What the phone may offer. Fixed by API v1; false = endpoint does not exist. */
  features: { goal: boolean; startTask: boolean; cancel: boolean; retry: boolean; answer: boolean; approve: boolean; deny: boolean; stopManager: boolean; diff: boolean; diagnosis: boolean };
  limits: { maxLogPage: number; maxBodyBytes: number };
}

// ---------- snapshot ----------

export type TaskStatus = "needs_approval" | "pending" | "blocked" | "running" | "needs_input" | "completed" | "failed" | "cancelled" | "unknown";
export type RunStatus = "starting" | "running" | "completed" | "failed" | "cancelled" | "unknown";

export interface Controls {
  cancel: boolean;
  retry: boolean;
  /** Why a control is missing (finished, read-only device, …). */
  reason: string | null;
}

export interface ProjectSummary {
  id: string;
  name: string;
  description: string;
  manager: { placementId: string; name: string; runtime: string; busy: boolean; hold: string | null } | null;
  counts: { running: number; failed: number; questions: number; approvals: number; attention: number; total: number };
  /** Kept so the summary of a newly received status can be compared. */
  receivedAt: string;
}

export interface Placement {
  id: string;
  role: "manager" | "worker";
  name: string;
  roleDescription: string;
  runtime: string;
  model: string | null;
  /** Ad-hoc worker AgentDock created for the manager (`allow_generic_worker`). */
  generic: boolean;
  retired: boolean;
}

export interface Task {
  id: string;
  projectId: string;
  parentTaskId: string | null;
  dependsOn: string[];
  placementId: string | null;
  title: string;
  instructions: string;
  acceptance: string;
  constraints: string;
  status: TaskStatus;
  statusReason: string;
  createdBy: string;
  attempts: number;
  /** State version for cancel / retry (sent back as expected_run_id). */
  currentRunId: string | null;
  createdAt: string;
  updatedAt: string;
  startedAt: string | null;
  endedAt: string | null;
  controls: Controls;
}

export interface Question {
  id: string;
  text: string;
  askedAt: string;
  answer: string | null;
  answeredAt: string | null;
}

export interface Verification {
  command: string;
  result: string;
  passed: boolean | null;
}

export interface RunResult {
  /** What the AI reported (a claim). null = no report. */
  report: { outcome: "success" | "partial" | "failed" | null; summary: string; changedFiles: string[]; verification: Verification[]; remainingIssues: string[] } | null;
  /** What AgentDock collected itself (evidence). */
  collected: { exitCode: number | null; runtimeError: boolean; changedFiles: { status: string; path: string }[]; commits: string[]; toolCalls: number; toolFailures: number; commands: Verification[]; finalText: string | null } | null;
}

export interface Run {
  id: string;
  projectId: string;
  kind: "manager_turn" | "task";
  taskId: string | null;
  placementId: string;
  agent: string;
  runtime: string;
  attempt: number;
  status: RunStatus;
  statusReason: string;
  exitCode: number | null;
  hasSession: boolean;
  createdAt: string;
  startedAt: string | null;
  endedAt: string | null;
  plan: string[];
  questions: Question[];
  createdTasks: string[];
  result: RunResult;
}

export type AttentionKind = "question" | "approval" | "failure";

/** Derived on the phone from tasks (needs_approval / failed) and runs (unanswered questions). */
export interface AttentionItem {
  id: string;
  projectId: string;
  kind: AttentionKind;
  taskId: string | null;
  runId: string | null;
  questionId: string | null;
  title: string;
  text: string;
  createdAt: string;
}

export interface ProjectsSnapshot {
  cursor: string;
  capabilities: Capabilities;
  projects: ProjectSummary[];
}

export interface Board {
  cursor: string;
  project: ProjectSummary;
  placements: Placement[];
  tasks: Task[];
  runs: Run[];
  /** Older run attempts not included in this (trimmed) snapshot. */
  omittedRuns: number;
  inbox: { id: string; text: string; fromUser: boolean; consumedBy: string | null; createdAt: string; dead: boolean }[];
}

// ---------- change feed ----------

export interface FeedPage {
  cursor: string;
  resync: boolean;
  /** Projects that changed (null entries = unknown → refetch all). */
  changedProjects: (string | null)[];
  /** The computer announced it is going away: shutdown | remote_off | restart. */
  offline: string | null;
}

// ---------- logs ----------

export interface LogLine {
  id: string;
  at: string;
  type: string;
  text: string;
}

export interface LogPage {
  runId: string;
  available: boolean;
  note: string | null;
  /** Oldest first. */
  lines: LogLine[];
  olderAvailable: boolean;
  retention: string | null;
  tail: { available: boolean; truncated: boolean; text: string; note: string | null } | null;
}

// ---------- requests (all state-changing actions) ----------

export interface RequestBodyMap {
  goal: { text: string; acceptance: string; constraints: string };
  start_task: { title: string; instructions: string; acceptance: string; constraints: string; placement_id: string; parent_task_id: string | null };
  cancel: { task_id: string; expected_run_id: string | null; reason: string };
  retry: { task_id: string; expected_run_id: string | null };
  answer: { run_id: string; question_id: string; answer: string };
  approve: { task_id: string };
  stop_manager: Record<string, never>;
}
export type RequestKind = keyof RequestBodyMap;

export interface RemoteRequest<K extends RequestKind = RequestKind> {
  /** Client-generated UUID, reused for every re-send of the same request. */
  request_id: string;
  kind: K;
  project_id: string;
  body: RequestBodyMap[K];
}

/**
 * The computer's answer about the request itself:
 * accepted = received, still processing · completed = received and processed (NOT run success) ·
 * rejected = refused · unknown = received before a restart, effect unknown (never re-run).
 */
export type RequestState = "accepted" | "completed" | "rejected" | "unknown";

export interface RequestStatus {
  request_id: string;
  state: RequestState;
  message: string;
  errorCode: string | null;
  /** Entities the request created / affected, to follow their real state. */
  taskId: string | null;
  runId: string | null;
  deliveryId: string | null;
  finishedAt: string | null;
}
