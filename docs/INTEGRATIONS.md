# Integrations

## Claude Code (hooks)

Settings → "Claude Code 연동": preview the change, tick the consent box, install. AgentDock appends one
command hook per event to `~/.claude/settings.json` (`"<path>/agentdock.exe" hook claude`, timeout 5 s):

`SessionStart, SessionEnd, UserPromptSubmit, PreToolUse, PostToolUse, PostToolUseFailure, Stop, Notification, SubagentStart, SubagentStop`

* Existing keys and hooks are preserved; a timestamped backup `settings.json.agentdock-backup-*` is written
  before every change; invalid JSON is never modified; uninstall removes only AgentDock entries; re-install
  replaces entries whose executable path changed.
* The forwarder prints nothing and exits 0 even on errors — it cannot block tools or change permission
  decisions. Without a running supervisor events are dropped (no spooling).
* To try it without touching your settings: `claude --settings <file-with-these-hooks> -p "..."`.

| Hook | AgentDock events | State |
|---|---|---|
| SessionStart (startup/resume/clear) | `session.started`, `session.waiting_input` | WAITING_INPUT |
| SessionStart (compact) | `session.started` | — |
| UserPromptSubmit | `task.started` (masked prompt, 120 chars) | RUNNING |
| PreToolUse / PostToolUse / PostToolUseFailure | `agent.tool.started` / `agent.tool.completed` (`success`) | RUNNING |
| Notification `permission_prompt` | `session.waiting_approval` | WAITING_APPROVAL |
| Notification `idle_prompt` | `session.waiting_input` | WAITING_INPUT |
| Stop | `task.completed`, `session.waiting_input` | WAITING_INPUT |
| SubagentStart / SubagentStop | `agent.subagent.started` / `.stopped` (`agent_id`, `agent_type`) | sub-agent tree |
| SessionEnd | `session.completed` (`reason`) | COMPLETED |

Session id: `claude-<session_id>`. Tool calls carrying `agent_id` are attributed to that sub-agent.
Sub-agents whose parent ends without a stop event are shown as "종료 미확인" (UNKNOWN), never as completed.

## Codex CLI (`codex exec --json`)

Create a session with mode "Codex — codex exec --json" (pipe mode), command e.g.
`codex exec --json "fix the failing test"`. Mapping:

| Codex line | AgentDock event |
|---|---|
| `thread.started` | `agent.started` |
| `turn.started` / `turn.completed` / `turn.failed` | `task.started` / `task.completed` (usage) / `task.failed` |
| `item.started|completed` command_execution, file_change, mcp_tool_call, web_search | `agent.tool.started|completed` (exit code, success) |
| `todo_list` | `agent.plan` (`todo_done/todo_total`, shown as "계획 n/m", **not** as %) |
| `agent_message` | `agent.message` |
| `error` | `agent.error` |

Session completion/failure comes from the process exit code. Verified with a recorded fixture
(`src-tauri/tests/fixtures/codex-exec.jsonl`); the Codex CLI itself was not installed on the test machine.

## Training (JSONL)

Mode "학습 — Training JSONL": JSON lines on stdout, or a log file to follow. Accepted records:

```json
{"type":"training.started","total_epochs":50}
{"type":"training.progress","epoch":35,"total_epochs":50,"step":700,"total_steps":1000,"loss":0.024,"val_loss":0.03,"accuracy":0.95}
{"type":"training.completed"}
{"type":"training.failed","error":"CUDA out of memory"}
```

Full AgentDock Event v1 objects are accepted too (re-attached to the session). Progress = explicit
`progress`, else `step/total_steps`, else `epoch/total_epochs`; nothing else. ETA is an estimate shown only
with ≥ 3 progress points and ≥ 5 % done. `training.failed` sets FAILED. Example: `examples/train_demo.py`.

If the session ends while the log's last record is `started`/`progress`, the training status becomes
`ended_unconfirmed` ("종료 — 학습 완료 미확인"): a process exit is not a training result. A training session
that never receives a log record shows "학습 상태 UNKNOWN" and no progress.

## Training CSV log

Mode "학습 — CSV 로그 파일 추적" (`adapter: "training_csv"`, `log_file: "<file>.csv"`). The file is
followed while the session runs; stdout stays a plain terminal stream (it is never parsed as CSV).

* First line = header. If the file already exists at start, its header is reused and its rows are skipped.
  Truncation/rewrite restarts with a new header. A repeated header line is ignored.
* Column names are mapped by tokens (split at `/ _ - . space`, case-insensitive): `epoch`;
  `epochs/total_epochs/max_epochs`; `step/global_step/iteration`; `total_steps/max_steps`; a `loss` token →
  `loss` (`val_loss` with `val/valid/validation`); an `acc/accuracy` token → `accuracy`/`val_accuracy`;
  `lr/learning_rate`. `test_*` columns are not mapped. Every numeric cell is also kept in `payload.metrics`.
* Empty cells are skipped (PyTorch Lightning `CSVLogger` style); non-numeric cells are ignored; a row with
  more cells than the header counts as an adapter error. Quoted cells containing commas are not supported.
* Each row → `training.progress` (source `training_csv`). Completion/failure come from the exit code.

## TensorBoard event log

Mode "학습 — TensorBoard 로그 추적" (`adapter: "training_tensorboard"`, `log_file`: a log folder or one
`events.out.tfevents.*` file). Folders are scanned up to 4 levels (`runs/<run>/…`,
`lightning_logs/version_N/…`); the most recently modified event file is followed, a newer one takes over.

* Reads TFRecord framing (CRC32C checked; bad records are counted as adapter errors and skipped) and
  `tensorflow.Event` protobuf without TensorFlow. Scalars: `simple_value` (PyTorch `SummaryWriter`,
  tensorboardX) and TF2 `tensor` summaries holding exactly one float/double. Histograms, images, text are skipped.
* Only records written after the session started are read (existing files are followed from their size at start).
* Values are grouped by `step`: one `training.progress` (source `tensorboard`) per step, emitted when a later
  step arrives or the writer has been quiet for one poll (300 ms). Tag names use the CSV mapping
  (`Loss/train` → loss, `Loss/val` → val_loss, `Accuracy/train` → accuracy …).
* TensorBoard logs carry no total epoch/step count, so progress stays empty (indeterminate ring) unless a
  scalar such as `total_epochs` is logged.
* Writers buffer: PyTorch's `SummaryWriter` flushes every 120 s by default (`flush_secs`), so updates
  appear when the writer flushes.

Example without PyTorch: `py examples/train_log_demo.py --format tensorboard --log runs\tb` (also `--format csv`).
Verified against tensorboardX 2.6.5 output (fixture `tests/fixtures/tensorboardx.tfevents`); the demo writer's
files were read back with TensorBoard 2.21's `EventAccumulator`.

## Git worktrees (Workspace Safety)

Projects → select a Git project → "작업 공간 (Git Worktree)":

* Lists `git worktree list` entries with branch, uncommitted change count, and the live sessions whose
  working folder lies in each worktree (most specific worktree wins). Two or more live sessions with at least
  one AI agent in the same worktree are flagged as a conflict risk (plus the existing "동일 작업 폴더"
  notification).
* "Worktree 생성": `git worktree add -b <new branch> <path> <base>`. The branch must be new, the folder must not
  exist (or be empty) and must lie outside the repository; default `<repo>/../<repo>.worktrees/<branch>`.
* New sessions of the project can pick a worktree as working folder. Observed sessions (Claude Code) whose
  cwd lies in a worktree of a registered project are attributed to that project.
* "제거" runs `git worktree remove <path>` without `--force`, only for linked worktrees with no changes and
  no live session; the branch is kept.
* Stopping an AI session whose folder has uncommitted changes asks for a second click (files are never touched).
* Not provided: merging, rebasing, reset, push. Merge stays a manual, user-approved step.
* WSL-internal project paths (`/home/...` registered from Windows) are not supported for Git features yet.

## Log export / delete

Sessions, Projects and Event History offer "내보내기" (AgentDock Event v1 JSONL, oldest first, written to
`<data dir>\exports\agentdock-events-<scope>-<time>.jsonl`) and "삭제…" (two-step confirm; deletes the
stored events and state transitions of the session / project / everything; RPC requires `confirm: true`).
