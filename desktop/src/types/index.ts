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
  /** Orchestrator run executed by this session (project task / manager turn). */
  run_id?: string | null;
  /** Ended session this one was restarted from (explicit restart). */
  restarted_from?: string | null;
  /** New session started from this one (set once; never restarted twice). */
  restarted_to?: string | null;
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
  /** What AI runs here, from evidence (display only; control is `kind`). */
  ai?: AiIdentity | null;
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
  config: ProjectConfig;
}

// ---- project work (orchestrator) ----

export type RuntimeId = "claude_code" | "codex";

export interface Policy {
  auto_delegate: "off" | "approve" | "auto";
  max_concurrency: number;
  max_depth: number;
  max_retries: number;
  max_tasks_per_turn: number;
  max_auto_turns: number;
  allow_generic_worker: boolean;
  default_isolation: "worktree" | "shared";
  child_cancel: "cancel" | "keep";
  worker_commit: boolean;
  auto_followup: boolean;
  /** Reported-cost budget (USD); null = none. */
  budget_usd: number | null;
}

export interface ProjectUsage {
  reported_cost_usd: number;
  input_tokens: number;
  output_tokens: number;
  manager_runs: number;
  worker_runs: number;
  manager_cost_usd: number;
  worker_cost_usd: number;
  runs_without_cost: number;
  since: string | null;
}

export interface ProjectConfig {
  description: string;
  default_runtime: RuntimeId;
  default_model: string | null;
  repo_mode: "existing" | "clone" | "init" | "none";
  remote_url: string | null;
  manager_placement_id: string | null;
  policy: Policy;
  auto_turns: number;
  manager_hold: string | null;
  usage: ProjectUsage;
}

export interface Placement {
  id: string;
  project_id: string;
  role: "manager" | "worker";
  asset_id: string | null;
  name: string;
  role_description: string;
  instructions: string;
  runtime: RuntimeId;
  model: string | null;
  work_path: string | null;
  allowed_tools: string[];
  permission_mode: string;
  tool_asset_ids: string[];
  runtime_session_id: string | null;
  retired_at: string | null;
  replaced_by: string | null;
  generic: boolean;
  created_at: string;
  updated_at: string;
}

export interface PlacementInput {
  role?: "manager" | "worker";
  asset_id?: string | null;
  name?: string;
  role_description?: string;
  instructions?: string;
  runtime?: RuntimeId;
  model?: string;
  work_path?: string;
  allowed_tools?: string[];
  permission_mode?: string;
  tool_asset_ids?: string[];
}

export type TaskStatus = "needs_approval" | "pending" | "blocked" | "running" | "needs_input" | "completed" | "failed" | "cancelled" | "unknown";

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
  created_by_run: string | null;
  isolation: "worktree" | "shared";
  base_ref: string | null;
  branch: string | null;
  worktree_path: string | null;
  depth: number;
  attempts: number;
  manager_retries: number;
  current_run_id: string | null;
  created_at: string;
  updated_at: string;
  started_at: string | null;
  ended_at: string | null;
}

export interface TaskInput {
  title: string;
  instructions: string;
  acceptance?: string;
  constraints?: string;
  placement_id?: string | null;
  parent_task_id?: string | null;
  depends_on?: string[];
  isolation?: "worktree" | "shared";
  base_ref?: string | null;
}

export interface Verification {
  command: string;
  result: string;
  passed: boolean | null;
}

export interface RunResult {
  reported: boolean;
  outcome: "success" | "partial" | "failed" | null;
  summary: string;
  artifacts: string[];
  changed_files: string[];
  verification: Verification[];
  remaining_issues: string[];
  reported_at: string | null;
  collected: {
    exit_code: number | null;
    session_state: string | null;
    changed_files: ChangedFile[];
    commits: string[];
    tool_calls: number;
    tool_failures: number;
    commands: Verification[];
    final_text: string | null;
    runtime_error: boolean;
    usage?: { input_tokens: number | null; output_tokens: number | null; cost_usd: number | null } | null;
  };
}

export interface Question {
  id: string;
  text: string;
  asked_at: string;
  answer: string | null;
  answered_at: string | null;
}

export type RunStatus = "starting" | "running" | "completed" | "failed" | "cancelled" | "unknown";

export interface Run {
  id: string;
  project_id: string;
  kind: "manager_turn" | "task";
  task_id: string | null;
  placement_id: string;
  attempt: number;
  previous_run_id: string | null;
  session_id: string | null;
  snapshot: {
    placement_id: string;
    asset_id: string | null;
    asset_updated_at: string | null;
    asset_hash: string | null;
    name: string;
    definition: string;
    runtime: string;
    model: string | null;
    allowed_tools: string[];
    permission_mode: string;
    conversion: string | null;
  };
  prompt: string;
  trigger: string;
  cwd: string | null;
  branch: string | null;
  status: RunStatus;
  status_reason: string;
  runtime_session_id: string | null;
  resumed_from: string | null;
  exit_code: number | null;
  result: RunResult | null;
  consumed: string[];
  plan: string[];
  questions: Question[];
  created_tasks: string[];
  created_at: string;
  started_at: string | null;
  ended_at: string | null;
}

export interface Delivery {
  id: string;
  project_id: string;
  kind: "result" | "message" | "answer" | "support";
  run_id: string | null;
  task_id: string | null;
  text: string;
  from_user: boolean;
  failed_attempts: number;
  dead: boolean;
  created_at: string;
  consumed_by: string | null;
  consumed_at: string | null;
}

export interface RuntimeSupport {
  id: string;
  label: string;
  program: string | null;
  available: boolean;
  delegation: boolean;
  resume: boolean;
  verified: boolean;
  /** Environment / version / date of that verification (not "all OS"). */
  verified_scope: string;
  permission_modes: string[];
  note: string;
}

export interface Board {
  project: Project;
  placements: Placement[];
  tasks: Task[];
  runs: Run[];
  inbox: Delivery[];
  runtimes: RuntimeSupport[];
  manager_busy: boolean;
  git_root: string | null;
  /** Older runs left out of this view (load with `full`). */
  omitted_runs: number;
}

export interface CreateProjectInput {
  name: string;
  description: string;
  path: string;
  environment: "windows" | "wsl";
  wsl_distro: string | null;
  repo_mode: "existing" | "clone" | "init" | "none";
  remote_url?: string | null;
  branch?: string | null;
  default_runtime: RuntimeId;
  default_model?: string | null;
  manager?: PlacementInput | null;
}

export interface CloneJob {
  id: string;
  url: string;
  target: string;
  status: "running" | "completed" | "failed" | "cancelled";
  progress: string;
  error: string | null;
  project_id: string | null;
  started_at: string;
  ended_at: string | null;
}

export interface CancelReport {
  cancelled: string[];
  stopped_runs: string[];
  kept: string[];
  already_finished: string[];
}

export interface RemoteInfo {
  name: string;
  fetch_url: string;
  push_url: string;
}

export interface BranchInfo {
  name: string;
  upstream: string | null;
  current: boolean;
}

export interface RepoOverview {
  toplevel: string;
  is_repo: boolean;
  branch: string | null;
  head: string | null;
  remotes: RemoteInfo[];
  branches: BranchInfo[];
  changes: GitChanges | null;
  operation: string | null;
  conflicted: string[];
  error: string | null;
}

export interface MergePreview {
  branch: string;
  target: string;
  commits: string[];
  files: ChangedFile[];
  conflicts: string[] | null;
  target_dirty: number;
  target_checked_out: boolean;
  note: string | null;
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

// ---- AI support system (support/*) ----

export type SupportTrigger = "run_failed" | "run_unknown" | "manager_failed";
export type SupportActionKind = "recheck" | "forward_to_manager" | "retry_task" | "cancel_task" | "stop_manager" | "requeue_inbox";

export interface SupportConfig {
  enabled: boolean;
  runtime: string;
  model: string | null;
  scope: "all" | "selected";
  project_ids: string[];
  mode: "manual" | "auto";
  triggers: SupportTrigger[];
  min_interval_secs: number;
  max_auto_per_hour: number;
  max_concurrent: number;
  daily_request_limit: number;
  daily_cost_limit_usd: number | null;
  timeout_secs: number;
  max_analyses_per_diagnosis: number;
  auto_actions: SupportActionKind[];
  auto_retry_max: number;
  max_forwards_per_diagnosis: number;
  retain_days: number;
  enabled_at: string | null;
}

export interface EvidenceRef {
  kind: "project" | "task" | "run" | "session" | "event" | "log" | "environment";
  id: string;
  project_id: string | null;
  label: string;
  available: boolean | null;
}

export interface SupportFact {
  text: string;
  source: "collected" | "ai";
  refs: EvidenceRef[];
}

export type DiagnosisStatus = "new" | "analyzing" | "answered" | "proposed" | "acting" | "resolved" | "on_hold" | "analysis_failed";

export interface Diagnosis {
  id: string;
  project_id: string | null;
  kind: "question" | "event";
  fingerprint: string | null;
  title: string;
  status: DiagnosisStatus;
  status_reason: string;
  question: string | null;
  task_id: string | null;
  run_id: string | null;
  session_id: string | null;
  trigger: { kind: SupportTrigger; task_id: string | null; run_ids: string[]; occurrences: number; first_at: string; last_at: string; caused_by_support: boolean } | null;
  facts: SupportFact[];
  hypotheses: string[];
  impact: string;
  next_steps: string[];
  answer: string;
  evidence: EvidenceRef[];
  accessed: EvidenceRef[];
  support_runs: string[];
  actions: string[];
  forwarded: string[];
  analyses: number;
  requested_by_user: boolean;
  created_at: string;
  updated_at: string;
  resolved_at: string | null;
}

export type SupportActionStatus = "proposed" | "on_hold" | "rejected" | "executing" | "executed" | "failed" | "stale";

export interface SupportAction {
  id: string;
  project_id: string;
  diagnosis_id: string;
  action: SupportActionKind;
  task_id: string | null;
  run_id: string | null;
  basis: { task_status: string | null; current_run_id: string | null; run_status: string | null; attempts: number; manager_busy: boolean; dead_deliveries: number };
  rationale: string;
  expected_impact: string;
  verify_how: string;
  related_files: string[];
  text: string;
  proposed_by: "ai" | "user" | "system";
  status: SupportActionStatus;
  status_reason: string;
  approval: { by: "user" | "policy"; policy: string | null; at: string } | null;
  execution: { key: string | null; started_at: string; ended_at: string | null; ok: boolean | null; detail: string; new_run_id: string | null } | null;
  check: { status: "pending" | "resolved" | "not_resolved" | "delivered" | "unverifiable"; note: string; checked_at: string } | null;
  created_at: string;
  updated_at: string;
}

export interface SupportRun {
  id: string;
  kind: "analysis" | "test";
  diagnosis_id: string | null;
  projects: string[];
  requested_by: "user" | "auto";
  runtime: string;
  model: string | null;
  session_id: string | null;
  status: "running" | "completed" | "failed" | "timeout" | "cancelled";
  status_reason: string;
  tool_calls: { name: string; ok: boolean; at: string; note: string }[];
  submitted: boolean;
  usage: { input_tokens: number | null; output_tokens: number | null; cost_usd: number | null; source: "reported" | "none" | "" };
  final_text: string | null;
  auth_error: boolean;
  created_at: string;
  deadline_at: string;
  ended_at: string | null;
}

export interface SupportState {
  config: SupportConfig;
  status: {
    enabled: boolean;
    runtime: RuntimeSupport;
    in_scope: boolean | null;
    running: number;
    requests_24h: number;
    reported_cost_24h: number;
    last_test: SupportRun | null;
  };
  diagnoses: Diagnosis[];
  actions: SupportAction[];
  runs: SupportRun[];
  omitted_diagnoses: number;
}

export interface SupportAskInput {
  project_id: string | null;
  question: string;
  task_id?: string | null;
  run_id?: string | null;
  session_id?: string | null;
}

// ---- Phone connection (remote/*) ----

export interface RemoteConfig {
  enabled: boolean;
  bind_host: string;
  port: number;
  advertise_hosts: string[];
  pairing_ttl_secs: number;
  reads_per_minute: number;
  writes_per_minute: number;
  audit_retention_days: number;
}

export interface RemoteDevice {
  id: string;
  name: string;
  platform: string;
  permission: "read" | "operate";
  project_scope: "all" | "selected";
  project_ids: string[];
  created_at: string;
  last_seen_at: string | null;
  last_ip: string | null;
  revoked_at: string | null;
}

export interface RemoteAudit {
  id: string;
  at: string;
  device_id: string | null;
  device_name: string | null;
  ip: string | null;
  action: string;
  target: string;
  request_id: string | null;
  outcome: "ok" | "rejected" | "error";
  detail: string;
}

export interface RemoteState {
  config: RemoteConfig;
  status: {
    running: boolean;
    listening: string | null;
    started_at: string | null;
    error: string | null;
    fingerprint: string | null;
    hosts: string[];
    pending_pairings: number;
  };
  devices: RemoteDevice[];
  audit: RemoteAudit[];
}

export interface RemotePairing {
  code: string;
  expires_at: string;
  permission: string;
  project_scope: string;
  project_ids: string[];
  hosts: string[];
  port: number;
  fingerprint: string;
  payload: string;
  qr_svg: string;
}

// ---- path picker (workspace/fs_browse) ----

export interface FsLoc {
  env: "host" | "wsl";
  distro: string | null;
  path: string;
}

export interface FsEntry {
  name: string;
  path: string;
  kind: "dir" | "file" | "symlink_dir" | "symlink_file" | "other";
  size: number | null;
  hidden: boolean;
}

export interface FsListing {
  loc: FsLoc;
  parent: string | null;
  entries: FsEntry[];
  truncated: boolean;
}

export interface FsCheck {
  loc: FsLoc;
  exists: boolean;
  kind: "dir" | "file" | "none";
  readable: boolean;
  symlink: boolean;
  git_root: string | null;
  error: string | null;
}

export interface FsSearch {
  loc: FsLoc;
  query: string;
  results: FsEntry[];
  scanned: number;
  truncated: boolean;
  stopped_by: "results" | "entries" | "time" | null;
  skipped_dirs: string[];
}

export interface SavedPath {
  loc: FsLoc;
  kind: "dir" | "file";
  at: string;
}

export interface SavedPaths {
  recent: SavedPath[];
  favorites: SavedPath[];
}

export interface AiIdentity {
  status: "detecting" | "connected" | "unknown" | "ended";
  runtime: string | null;
  evidence: "adapter" | "hook" | "exec" | "process" | "manual" | "";
  detail: string;
  environment: "host" | "wsl" | null;
  pid: number | null;
  manual: boolean;
  updated_at: string;
}

// ---- session restart (single / bulk) ----

export type RestartBlockKind = "observed" | "orchestrated" | "no_spec" | "restarted" | "busy" | "cwd_missing" | "shell_missing";

export interface RestartCandidate {
  id: string;
  name: string;
  kind: "managed" | "observed";
  project_id: string | null;
  shell_label: string;
  command: string | null;
  cwd: string | null;
  state: SessionState;
  live: boolean;
  created_at: string;
  /** null: can be restarted. */
  blocked: string | null;
  block_kind: RestartBlockKind | null;
  restarted_to: string | null;
}

export interface RestartPlan {
  project_id: string | null;
  items: RestartCandidate[];
  /** Older stored sessions of the scope not listed (never restartable). */
  omitted_history: number;
}

export type RestartItemStatus = "pending" | "stopping" | "starting" | "started" | "failed" | "excluded" | "check" | "cancelled";

export interface RestartItem {
  source_id: string;
  name: string;
  project_id: string | null;
  was_live: boolean;
  status: RestartItemStatus;
  reason: string | null;
  new_id: string | null;
  updated_at: string;
}

export interface RestartBatch {
  id: string;
  project_id: string | null;
  created_at: string;
  allow_running: boolean;
  cancel_requested: boolean;
  done: boolean;
  items: RestartItem[];
}
