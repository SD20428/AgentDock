# AgentDock Architecture

One executable, three roles (`src-tauri/src/main.rs`):

| Command | Role |
|---|---|
| `agentdock` | GUI (Tauri window). Thin client: no session state. |
| `agentdock --supervisor [--data-dir D]` | **Session Supervisor**: owns the Rust core (sessions, PTYs, SQLite, notifications, hook receiver). Started by the GUI, survives GUI exit. |
| `agentdock hook claude` | Claude Code command-hook forwarder (stdin JSON → supervisor). Prints nothing, always exits 0. |
| `agentdock mcp --data-dir D --run R` | AgentDock MCP server (stdio) given to orchestrated runs; forwards tool calls with the run's token. |

```
┌──────────── GUI process ────────────┐        ┌────────────── Supervisor process ──────────────┐
│ React (src/)                         │        │ rpc::server (tokio, 127.0.0.1, token auth)      │
│  pages, components, AppStore         │        │   dispatch() ─▶ core::AppCore                   │
│      │ invoke('rpc'|attach_output)   │ JSONL  │     SessionManager ─ ProcessManager (PTY|pipe)  │
│ commands::Gui ── rpc::client ────────┼──TCP──▶│     StateEngine · meta (agents/training)        │
│      ▲ Tauri events / Channels       │◀─push──│     NotificationManager · ResourceMonitor       │
│      └ OS toasts (notification plugin)│        │     StorageManager (SQLite) · WorkspaceManager  │
└──────────────────────────────────────┘        │   adapters: shell, claude, codex, training      │
                                                 └────────────────────▲───────────────────────────┘
   Claude Code ── hook ── `agentdock hook claude` ──── call_once ───────┘
```

## Supervisor lifecycle

* The GUI calls `supervisor::ensure_running`: reuse the instance in `%APPDATA%\dev.agentdock.app\supervisor.json`
  (pid, port, token) if it answers `ping`; otherwise spawn `--supervisor` detached
  (`CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP | CREATE_BREAKAWAY_FROM_JOB`).
  A supervisor of another version with no running session is replaced.
* Single instance per data dir, also for simultaneous starts: before the core (DB, orphan marking, hook
  receiver) is initialised, the supervisor takes an OS file lock on `supervisor.lock` in the data dir
  (`flock` / `LockFileEx`, `paths::try_lock_instance`) and holds it until it exits. A process that does not
  get the lock waits up to 5 s (the holder may be a replaced supervisor that is shutting down) and exits 0 as
  soon as a live supervisor answers `ping`. The OS releases the lock when the holder dies (crash, kill), so
  there is no stale lock; a stale `supervisor.json` left by a crash is simply overwritten. After taking the lock
  the `ping` check of `supervisor.json` is kept for older builds that do not lock.
* On Unix the data dir is made owner-only (0700) at supervisor start; `supervisor.json` (and its temp file) is
  created 0600 and replaced atomically by rename. Parent folders are not changed.
* The GUI keeps one subscribed connection and reconnects (respawning if needed) when it drops. After a
  reconnect the store reloads and terminal views re-attach (scrollback replayed atomically).
* Idle exit: no client, no running managed session and no observed session active in the last 10 min for
  60 s (`AGENTDOCK_SUPERVISOR_IDLE_SECS`). `shutdown{stop_sessions}` stops sessions first.
* GUI window close: hidden to tray while anything is live (keeps toasts coming), otherwise the GUI exits.
  Tray/Settings offer "GUI 종료 (세션 유지)" and "모두 종료 (세션 중지)".
* If the supervisor itself is killed, its sessions end; on the next start, non-terminal sessions are marked
  DISCONNECTED (`live = false`). Managed sessions stay DISCONNECTED (their process cannot be re-attached). An
  observed session is reconnected by the next event that the restored engine accepts as current (see
  "Restore and reconnect").

## RPC

Newline-delimited JSON over TCP on 127.0.0.1. First line `{"auth": token, "client": "...", "subscribe": bool}`.
Requests `{"id","method","params"}` → `{"id","result"|"error"}`. Pushes `{"event","data"}`:
`session-updated`, `state-changed`, `agentdock-event`, `resource-sample`, `notification`, `output`
(`{key, chunk}`; key chosen by the client at attach), `output-overflow`, `resync`. Methods: see `rpc::dispatch`
(+ `attach_output`, `detach_output`, `shutdown` in the server).

Per-connection limits (`rpc::server`):

| Limit | Value | On violation |
|---|---|---|
| `Hello` deadline / size | 5 s / 64 KB | connection closed without a reply |
| Request frame size | 8 MB (stops reading at the limit, newline or not) | `{"error":"frame too large"}`, connection closed |
| Outgoing queue | bounded (16 384 messages); every message's bytes counted when queued and subtracted when written | — |
| Terminal output | dropped above 32 MB queued (any message kind counts) or when only reserved slots are left | sink removed, `output-overflow` pushed, the view re-attaches (scrollback replayed) |
| Bus pushes | skipped above 16 MB queued | one `resync` once there is room (snapshots are idempotent) |
| Concurrent requests | 32 | further requests are not read until one finishes (backpressure) |
| Flush at disconnect | 5 s | writer aborted (a peer that stopped reading cannot pin the client count) |

The last 1 024 queue slots are reserved for responses and control messages (`output-overflow`, `resync`).

## Session I/O modes

* **PTY** (default): ConPTY via portable-pty; interactive terminals; ConPTY cursor query answered by the core.
* **Pipe**: plain pipes, chosen automatically for adapter sessions. stdout is delivered as whole lines so
  JSONL is never split; stderr raw. PowerShell/CMD are forced to UTF-8, Python gets `PYTHONUNBUFFERED=1`.
* Optional **file follow** (`jsonl_file`): only lines appended after start; final read before the exit event.

## Event flow

`dispatch(event)`: payload secret masking (`security::mask_json`) → **project attribution** (below) → SQLite
`INSERT OR IGNORE` (dedupe) → create/revive observed session if unknown (restored from its stored snapshot)
→ lifecycle restart check for observed `session.started` → `StateEngine::freshness` + `StateEngine::apply` →
`meta::apply` (agent, sub-agents, tools, plan, training metrics, ETA; "latest value" fields only for events the
engine accepted as current; **nothing** for events of a previous lifecycle) → reconnect check → transition
persisted → bus → NotificationManager. Observed sessions (`kind: "observed"`) have no terminal and are
read-only in the UI.

Project attribution (`SessionManager::attribute_project`, before storage): an explicit `project_id` is kept;
otherwise the event gets the project of its session (in memory, else the stored snapshot); for a new session,
the registered project whose folder contains `payload.cwd` — or whose Git worktree list contains it (linked
worktrees outside the project folder). The new session's snapshot gets the same project. An existing
session's attribution is not re-resolved later (a project registered afterwards does not adopt it). Project
queries, exports and log deletion share one filter (`storage::EVENT_FILTER`): `project_id = P`, or
`project_id IS NULL` and the session's snapshot belongs to P (rows stored before attribution existed).

## Lifecycles

* An observed session that ended starts a new lifecycle on a `session.started` not older than its end. The new
  lifecycle starts with empty per-run metadata: sub-agents, tool call count, plan, training info, metric
  history, exit code and error are cleared; name, agent, cwd and project are kept. Progress is cleared by the
  engine. Older events are stored history only (no state, no metadata).
* Within a lifecycle, out-of-order delivery: a sub-agent stop that arrives before its start is remembered
  (bounded, 64) and the late start is recorded as COMPLETED; a start that arrives after the session ended is
  recorded as UNKNOWN, never RUNNING.

## Restore and reconnect

A session loaded from storage (event after a supervisor restart) is restored into the engine with its state,
confidence, reason, exit code, **progress**, **stale floor** (`last_applied_event_at`, the time of the last
event the engine applied; older snapshots fall back to `last_event_at`) and lifecycle floor
(`lifecycle_started_at`). So informational, stale, duplicate and previous-lifecycle events behave exactly as
before the restart. A DISCONNECTED **observed** session whose next event is current (not older than the
floor) and moves it to a non-terminal state gets `live = true` again in the same step, so state, `live`,
live-based filters/notifications and `active_observed_count` (supervisor idle check) agree. Terminal sessions,
stale events and managed sessions are never reconnected.

## Extension points

* New structured source: implement `adapters::IngestAdapter` (line → events) and add it to `line_adapter`,
  or translate a push source (like hooks) into events and call `dispatch`.
* File-followed logs (`SessionSpec.log_file` + `log_format`): `jsonl` (line adapter, also applied to stdout),
  `csv` (`training_csv`, file only), `tensorboard` (`TensorBoardFollower`, binary records, file only).
* Linux/macOS: PTY and pipe layers are portable; `kill_tree`, detached spawn and data dir have unix branches.
  The headless part builds and is tested on Linux with `cargo test --no-default-features` (WSL Ubuntu 26.04);
  the GUI on Linux/macOS is not built/tested.

## Cargo features

`gui` (default) = Tauri GUI (`commands`, tray, window). `--no-default-features` builds only the core,
supervisor (`--supervisor`) and hook forwarder, without WebView/GTK dependencies.

## Project work (orchestrator, DB v4)

`orchestrator` turns a project into a manager-led task tree (see the module docs):

| Document (table) | What it is |
|---|---|
| `projects.data` → `ProjectConfig` | description, default runtime/model, repo connection, current manager placement, delegation policy |
| `placements` | an agent definition placed in a project as **manager** or **worker** (not a process; reused by many tasks; retired on replacement, kept for history) |
| `tasks` | work item: `parent_task_id` (tree), `depends_on` (ordering, cycle-checked), assignee placement, isolation, branch/worktree, status (work state) |
| `runs` | one attempt (manager turn or task attempt): definition **snapshot**, prompt, session id, cwd/branch, process status, AI report + collected result, questions, plan, `previous_run_id` |
| `deliveries` | the manager's inbox (user message, answer, task result); `consumed_by` is claimed atomically (exactly once) |

Flow: `send_message` → inbox → pump starts a manager turn (`runtime::build` → `SessionSpec.exec`, adapter
`claude_stream` / `codex_jsonl`) → the model calls `mcp__agentdock__*` (`agentdock mcp` → RPC `orch_tool` with the
run token) → `delegate_task` stores a task → pump creates its worktree (`agentdock/<slug>-<id>`) and starts a
worker run → worker `report_result` → on exit `finalize_run` collects exit code, events, Git changes/commits →
`result:<run>` delivery → next manager turn (Claude: `--resume` of the manager's runtime session; otherwise a new
run with the state handed over). The pump (700 ms, one lock) is the only place that changes run/task status.
Limits: concurrency, depth, tasks per turn, manager retries, consecutive automatic turns (then
`manager_hold`). Recovery: a run whose session is gone/DISCONNECTED after a supervisor restart becomes `unknown`
(never re-run); a manager turn that fails gives its inbox items back (3 tries, then parked until "다시 전달").
Bus push `orchestration-updated {project_id}` refreshes the project screen.

## AI support (support, DB v5)

`support` connects a support AI to the supervisor (see the module docs). It has its own lock and pump thread
(1 s); the orchestrator never calls it, so a slow or failing support AI cannot stall sessions, events or task
runs.

| Document (table) | What it is |
|---|---|
| `settings['support']` → `SupportConfig` | on/off, runtime/model, scope (all / selected projects), manual / auto mode, triggers, pacing (interval, per hour, concurrency, 24 h calls and reported cost), timeout, automatic actions, retention |
| `diagnoses` | one problem or one user question: collected facts vs the AI's facts (with evidence refs), hypotheses, impact, next steps, what the AI read (`accessed`), linked actions / runs / forwards; status `new → analyzing → answered / proposed → acting → resolved` (+ `on_hold`, `analysis_failed`). Failures are grouped per target (`task:<id>`, `manager:<project>`) and deduplicated by run id |
| `support_actions` | a proposal (`recheck`, `forward_to_manager`, `retry_task`, `cancel_task`, `stop_manager`, `requeue_inbox`) with the target state it was based on, approval (user / policy), execution and the follow-up check (`pending → resolved / not_resolved / delivered`) |
| `support_runs` | one support AI process (analysis or connection test): scope, session, tool calls, submitted, usage as reported by the runtime |

Flow: a task run fails / becomes unknown, or a manager turn fails → the pump creates or extends a diagnosis
with the facts AgentDock collected → (auto mode, paced per project; or the user presses 분석 / asks a question)
a support run starts (`runtime::build` with `mcp_role: support`, `builtin_tools: ""`) → the AI calls the
support tools (`system_status`, `list_tasks`, `get_task`, `get_run`, `read_session_events`, `read_output_tail`,
`check_environment`, `submit_diagnosis`, `propose_action`, `forward_to_manager`) → on exit the run's result,
error class (auth / timeout / no `submit_diagnosis` = format error) and reported usage are recorded → the user
approves / holds / rejects proposals → `execute` re-checks the target and calls the orchestrator → the pump
follows the effect (new attempt completed, delivery consumed…) and marks the diagnosis resolved only then.
Support runs are not orchestrator runs (not in the task tree, never diagnosed). A support delivery in the
manager inbox is `kind: "support"`, shown to the manager as reference material.

## Phone connection (remote, DB v6)

`remote` is an authenticated layer in front of the supervisor for the mobile client (contract:
[REMOTE_API.md](REMOTE_API.md)). The listener (`remote::http`, hyper http1 over tokio-rustls) runs on the
supervisor runtime only while `settings['remote'].enabled`; while it runs the supervisor does not idle-exit.
Tables: `remote_devices` (token hash, permission, scope, last seen, revoked), `remote_requests` (idempotency
records `<device>:<request id>` with body hash and stored result), `remote_audit`. `remote::feed` turns bus
messages (`Orchestration`, `SessionUpdated`) into an ordered, bounded notice list with `<epoch>.<seq>` cursors
for the long poll; clients re-read snapshots. Writes call the same orchestrator methods as the GUI.

## Workspace (Phase 5)

`workspace::git` (read, worktrees) and `workspace::git_ops` (user-initiated writes) hold every Git command
AgentDock runs (see SECURITY.md). RPC: `project_worktrees`,
`git_changes`, `suggest_worktree_path`, `create_worktree`, `remove_worktree`; logs: `export_events`,
`delete_events`.
