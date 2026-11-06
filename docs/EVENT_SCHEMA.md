# AgentDock Event Schema v1.0

Contract file: [`schemas/agentdock-event-v1.schema.json`](../schemas/agentdock-event-v1.schema.json) (JSON Schema 2020-12).
Shared by the Rust/Tauri app and the Python prototype. Fixtures in `schemas/examples/` are the
compatibility test set: every `valid-*.json` must be accepted and every `invalid-*.json` rejected
by **all** implementations (Rust: `src-tauri/tests/schema_tests.rs`, TypeScript/Ajv: `src/lib/schema.test.ts`).

## Fields (all required)

| Field | Type | Notes |
|---|---|---|
| `schema_version` | `"1.0"` | constant |
| `event_id` | string (1–128) | unique; used for de-duplication |
| `timestamp` | string | RFC 3339 **with offset** (`Z` or `+09:00`) |
| `host_id` | string (1–128) | e.g. `windows-desktop-01`, `wsl-ubuntu` |
| `project_id` | string \| null | key must be present, value may be null |
| `session_id` | string (1–128) | `"system"` for host-wide events (resource warnings) |
| `parent_session_id` | string \| null | key must be present, value may be null |
| `source` | `^[a-z][a-z0-9_]{0,63}$` | `agentdock_core`, `resource_monitor`, `claude_hook`, `codex_jsonl`, `training_jsonl`, `python_prototype`, … |
| `event_type` | dotted lower-case, ≥ 2 segments | see taxonomy |
| `confidence` | `observed` \| `inferred` \| `unknown` | kind of evidence, **not** a probability |
| `payload` | object | `payload.progress`, if present, is a number in [0,1] or null |

No other top-level keys are allowed.

## Taxonomy

From the PRD (§6.1): `session.started|stopped|failed`, `process.started|exited`,
`agent.started`, `agent.tool.started|completed`, `agent.subagent.started|stopped`,
`task.started|progress|completed|failed`, `training.started|progress|completed|failed`,
`resource.sample|warning`, `monitor.disconnected|reconnected`.

v1 additions (proposed, needed to express PRD states explicitly):
`session.waiting_input`, `session.waiting_approval`, `session.completed` (an observed session ended normally).

Informational types (stored, no state change): `agent.message`, `agent.plan`, `agent.error`,
`agent.notification`, `agent.compact`, `agent.hook`, `agent.codex.*`. Sources added: `claude_hook`,
`codex_jsonl`, `training_jsonl`, `training_csv`, `tensorboard`. Adapter mappings: [INTEGRATIONS.md](INTEGRATIONS.md).

Unknown event types are **stored** but never change session state.

## Payloads emitted by the Rust core today

| event_type | payload |
|---|---|
| `session.started` | `{shell, command (masked), cwd, managed: true}` |
| `process.started` | `{pid, program}` |
| `process.exited` | `{exit_code, pid, duration_ms}` — `confidence` is `unknown` if no exit code |
| `session.failed` | `{error, exit_code?}` (spawn error or non-zero exit) |
| `session.stopped` | `{reason: "stopped by user", exit_code}` |
| `resource.warning` | `{warnings[], cpu_percent, memory_used_bytes, memory_total_bytes}` (max 1/min) |

## State mapping (State Engine)

| Event | State | Notes |
|---|---|---|
| `session.started` | STARTING | a finished *observed* session restarts its lifecycle only if the start is not older than its end (see below) |
| `session.completed` | COMPLETED | |
| `training.failed` | FAILED | explicit report from the training log |
| `process.started` | RUNNING | process confirmed alive — not "goal progressing" |
| `process.exited` code 0 | COMPLETED | process exit ≠ user goal achieved |
| `process.exited` code ≠ 0 | FAILED | |
| `process.exited` after user stop | STOPPED | |
| `process.exited` without code | UNKNOWN | |
| `session.waiting_input/approval` | WAITING_INPUT / WAITING_APPROVAL | only from explicit events |
| `monitor.disconnected` | DISCONNECTED | |
| `monitor.reconnected` | UNKNOWN (inferred) | until new evidence arrives |
| `agent.*`, `task.started/progress`, `training.started/progress` | RUNNING | |
| no output for N s (rule) | IDLE (inferred) | never WAITING_* |

Ordering rules: duplicate `event_id` → ignored; terminal states are sticky; a non-terminal event
older than the last applied one is stored but ignored for state; a terminal event always applies.

Ignored events have no side effects:

* `progress` (state) is taken only from `task.progress` / `training.progress` events that are applied — a
  late 20 % event after 80 %, or progress after the session ended, keeps the last value.
* `exit_code` is set by an applied `process.exited`. If the session had already ended through a report
  (`training.failed`, `session.failed`, `session.completed`) the **first** `process.exited` afterwards still
  records the real exit code without changing the state; later exit events never overwrite a recorded code.
* Session metadata (`last_activity`, `last_event_at`, `plan`, `training.*`, metric history) is updated only
  by events the engine treats as current. Stale or post-end events still record order-independent facts:
  sub-agent start/stop and tool call counts. Terminal reports right after the end (e.g. `session.stopped`
  following `process.exited`) count as current.

Observed session lifecycle: a `session.started` for an ended observed session starts a new lifecycle only
when its timestamp is ≥ the stored `ended_at` (and not stale). A start created before the end and delivered
late is stored and ignored. After a restart, events older than the new start belong to the previous
lifecycle and are ignored — terminal ones included. The new start time is kept in the snapshot
(`lifecycle_started_at`), so the rule survives a supervisor restart. Without comparable timestamps an
explicit start still restarts (previous behaviour).

Secret masking: every event's `payload` is masked before it is stored or published (see SECURITY.md).
Keys, numbers, booleans and null are unchanged, so masked events still validate against this schema; only
string values can become `***MASKED***` or contain it.
