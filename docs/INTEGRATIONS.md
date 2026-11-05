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
CSV and TensorBoard adapters are not implemented.
