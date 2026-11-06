# AgentDock Architecture

One executable, three roles (`src-tauri/src/main.rs`):

| Command | Role |
|---|---|
| `agentdock` | GUI (Tauri window). Thin client: no session state. |
| `agentdock --supervisor [--data-dir D]` | **Session Supervisor**: owns the Rust core (sessions, PTYs, SQLite, notifications, hook receiver). Started by the GUI, survives GUI exit. |
| `agentdock hook claude` | Claude Code command-hook forwarder (stdin JSON → supervisor). Prints nothing, always exits 0. |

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
* Single instance per data dir; a second `--supervisor` exits immediately.
* On Unix the data dir is made owner-only (0700) at supervisor start; `supervisor.json` (and its temp file) is
  created 0600 and replaced atomically by rename. Parent folders are not changed.
* The GUI keeps one subscribed connection and reconnects (respawning if needed) when it drops. After a
  reconnect the store reloads and terminal views re-attach (scrollback replayed atomically).
* Idle exit: no client, no running managed session and no observed session active in the last 10 min for
  60 s (`AGENTDOCK_SUPERVISOR_IDLE_SECS`). `shutdown{stop_sessions}` stops sessions first.
* GUI window close: hidden to tray while anything is live (keeps toasts coming), otherwise the GUI exits.
  Tray/Settings offer "GUI 종료 (세션 유지)" and "모두 종료 (세션 중지)".
* If the supervisor itself is killed, its sessions end; on the next start, non-terminal sessions are marked
  DISCONNECTED.

## RPC

Newline-delimited JSON over TCP on 127.0.0.1. First line `{"auth": token, "client": "...", "subscribe": bool}`.
Requests `{"id","method","params"}` → `{"id","result"|"error"}`. Pushes `{"event","data"}`:
`session-updated`, `state-changed`, `agentdock-event`, `resource-sample`, `notification`, `output`
(`{key, chunk}`; key chosen by the client at attach), `output-overflow`, `resync`. Methods: see `rpc::dispatch`
(+ `attach_output`, `detach_output`, `shutdown` in the server). Per-connection output budget 32 MB; on
overflow the sink is dropped and the view re-attaches.

## Session I/O modes

* **PTY** (default): ConPTY via portable-pty; interactive terminals; ConPTY cursor query answered by the core.
* **Pipe**: plain pipes, chosen automatically for adapter sessions. stdout is delivered as whole lines so
  JSONL is never split; stderr raw. PowerShell/CMD are forced to UTF-8, Python gets `PYTHONUNBUFFERED=1`.
* Optional **file follow** (`jsonl_file`): only lines appended after start; final read before the exit event.

## Event flow

`dispatch(event)`: payload secret masking (`security::mask_json`) → SQLite `INSERT OR IGNORE` (dedupe) →
create/revive observed session if unknown → lifecycle restart check for observed `session.started` →
`StateEngine::freshness` + `StateEngine::apply` → `meta::apply` (agent, sub-agents, tools, plan, training
metrics, ETA; "latest value" fields only for events the engine accepted as current) → transition persisted
→ bus → NotificationManager. Observed sessions (`kind: "observed"`) have no terminal and
are read-only in the UI. Their working directory is mapped to a registered project when it lies inside one.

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

## Workspace (Phase 5)

`workspace::git` holds every Git command AgentDock runs (see SECURITY.md). RPC: `project_worktrees`,
`git_changes`, `suggest_worktree_path`, `create_worktree`, `remove_worktree`; logs: `export_events`,
`delete_events`.
