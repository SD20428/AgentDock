# AgentDock Architecture (Phase 0–2)

```
React + TypeScript (src/)                 Tauri IPC                    Rust Core (src-tauri/src/)
───────────────────────────               ─────────                    ───────────────────────────
pages/ Dashboard, Sessions, Projects,  ── invoke (commands/) ──────▶   core::AppCore
       SystemMonitor, EventHistory,                                     ├─ SessionManager  (core/session.rs)
       Settings, Agents*, Training*    ◀─ events: session-updated,      │   ├─ ProcessManager / PtyBackend (core/process.rs, ConPTY via portable-pty)
components/ ProgressRing, SessionCard,    state-changed, agentdock-     │   ├─ StateEngine     (core/state.rs)
       TerminalView (xterm.js)            event, resource-sample        │   └─ EventBus        (core/event_bus.rs, tokio broadcast)
stores/AppStore (rAF-batched updates)  ◀─ Channel<String> per open      ├─ ResourceMonitor   (core/resource.rs, sysinfo, 2 s)
                                          terminal (attach/detach)      ├─ StorageManager    (storage/, SQLite WAL)
                                                                        ├─ WorkspaceManager  (workspace/, projects, WSL, read-only git)
                                                                        └─ adapters/ shell (PowerShell, pwsh, CMD, WSL) + IngestAdapter trait
* = "개발 예정" placeholder pages                                        security/ (secret masking, ANSI strip)
```

## Data flow

1. `create_session` → `adapters::shell::build_spawn` validates shell/command/cwd (only known shells).
2. `SessionManager` registers the session, dispatches `session.started`, spawns the PTY and
   dispatches `process.started`.
3. Two OS threads per session — **independent of the UI**:
   * reader: drains the PTY, answers ConPTY's cursor-position query (so hidden sessions never stall),
     decodes UTF-8 incrementally, appends to a 512 KB ring buffer, updates "recent activity"
     (ANSI-stripped, masked), forwards to attached output sinks if any;
   * waiter: waits for exit, closes the PTY, dispatches `process.exited` (+ `session.failed` / `session.stopped`).
4. Every event goes through one function, `SessionManager::dispatch`: SQLite `INSERT OR IGNORE`
   (dedupe) → `StateEngine::apply` → transition persisted → bus publish.
5. A 500 ms ticker flushes throttled snapshot updates and applies the IDLE inference rule.
6. The UI bridge (async task) forwards bus messages as Tauri events. Lagging is safe because
   messages are idempotent snapshots. Terminal output never travels on the bus: a `Channel` is
   attached only while a terminal panel is open; the scrollback is replayed atomically on attach.

## Lifecycle

* Window close with running sessions → window hidden, tray icon keeps the app alive (verified).
* Window close with no running sessions → app exits.
* Tray "완전 종료" / Settings "AgentDock 종료" → running sessions are stopped first (tree kill via
  `taskkill /T /F`), then exit. Sessions do **not** survive a full quit (no standalone supervisor yet);
  on next start, sessions left non-terminal are marked DISCONNECTED.

## Extension points

* New terminal: implement a branch in `adapters::shell::build_spawn` (+ `ShellKind`).
* New structured source (Claude Code hooks, Codex JSONL, training JSONL/CSV): implement
  `adapters::IngestAdapter` and feed events into `SessionManager::ingest_event`. No change to
  SessionManager/StateEngine is required for new event producers.
* Supervisor split: `core` has no Tauri dependency, so it can move into a separate process; the
  UI already consumes it only through commands + events.
* WSL internals: today WSL sessions are measured as the `wsl.exe` process tree on Windows. A
  Linux-side monitor adapter (agent inside the distro emitting `resource.sample` events with
  `host_id = wsl-<distro>`) is the planned path.
