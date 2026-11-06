# AgentDock

Desktop dashboard (Tauri 2 + Rust + React) that shows the state of terminal jobs — PowerShell,
CMD, WSL — without having to look at the terminal. Product requirements: [`PRDV1.md`](PRDV1.md).

Status (Windows 11, tested): Phase 0–2 plus
* **Session Supervisor** — sessions run in a background process; the GUI can close/crash/restart and re-attach,
* **Claude Code hooks** — observed Claude sessions, sub-agent tree, waiting-for-input/approval states,
* **Codex `exec --json`** and **training JSONL** adapters (determinate progress, loss/accuracy charts, ETA estimate),
* **Notifications** — in-app list + Windows toasts, per-type toggles, cooldown,
* **Training CSV / TensorBoard** log adapters (file follow, no TensorFlow dependency),
* **Workspace Safety** — Git worktree list/create/remove (non-destructive), per-worktree sessions,
  conflict-risk display, safe stop warning; event log export (JSONL) and deletion.

See [docs/INTEGRATIONS.md](docs/INTEGRATIONS.md).

## Requirements

* Rust (stable, MSVC toolchain) + Visual Studio Build Tools
* Node.js 20+
* WebView2 runtime (bundled with Windows 11)
* Optional: WSL 2 with a distribution

## Commands

```powershell
npm install
npm run tauri dev                 # development
npx tauri build --no-bundle       # release exe: src-tauri/target/release/agentdock.exe
npm test                          # frontend tests
cd src-tauri; cargo test          # Rust unit + integration tests (spawn real PowerShell/CMD/WSL)
cargo test --no-default-features  # headless core only (also runs on Linux/WSL)
```

## Layout

| Path | Role |
|---|---|
| `schemas/agentdock-event-v1.schema.json` | shared event contract (Rust ↔ Python prototype) + `examples/` fixtures |
| `src-tauri/src/core/` | Rust core: `event`, `state` (StateEngine), `event_bus`, `session` (SessionManager), `process` (PTY/pipe), `meta` (agents/training), `notify` (NotificationManager), `resource` |
| `src-tauri/src/supervisor.rs`, `rpc/` | Session Supervisor process and local RPC (server, client) |
| `src-tauri/src/commands/` | GUI side: supervisor connection + Tauri commands |
| `src-tauri/src/hook.rs` | `agentdock hook claude` forwarder |
| `examples/train_demo.py` | demo training script emitting training JSONL |
| `examples/train_log_demo.py` | demo training script writing a CSV log or TensorBoard event log |
| `src-tauri/src/storage/` | StorageManager (SQLite) |
| `src-tauri/src/workspace/` | WorkspaceManager (projects, WSL detection), `git` (status, worktrees) |
| `src-tauri/src/adapters/` | shell, Claude hooks (+ installer), Codex JSONL, training JSONL / CSV, TensorBoard |
| `src-tauri/src/security/` | secret masking, ANSI stripping |
| `src-tauri/tests/` | integration tests |
| `src/` | React UI (`pages/`, `components/`, `stores/`, `services/`, `types/`, `lib/`) |
| `scripts/e2e-cdp.mjs` | GUI end-to-end test through WebView2 DevTools |
| `docs/` | architecture, event schema, security, test plan/results |

Data is stored in `%APPDATA%\dev.agentdock.app\agentdock.db`.
