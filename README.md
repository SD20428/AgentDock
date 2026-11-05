# AgentDock

Desktop dashboard (Tauri 2 + Rust + React) that shows the state of terminal jobs — PowerShell,
CMD, WSL — without having to look at the terminal. Product requirements: [`PRDV1.md`](PRDV1.md).

Status: **Phase 0 (foundation), Phase 1 (terminal monitoring MVP) and Phase 2 (projects, system
monitor, WSL) implemented and tested on Windows 11.** AI agent integration (Claude Code, Codex)
and training monitoring are designed as adapter interfaces and shown as "개발 예정" in the UI.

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
```

## Layout

| Path | Role |
|---|---|
| `schemas/agentdock-event-v1.schema.json` | shared event contract (Rust ↔ Python prototype) + `examples/` fixtures |
| `src-tauri/src/core/` | Rust core: `event`, `state` (StateEngine), `event_bus`, `session` (SessionManager), `process` (ProcessManager + PTY abstraction), `resource` (ResourceMonitor) |
| `src-tauri/src/storage/` | StorageManager (SQLite) |
| `src-tauri/src/workspace/` | WorkspaceManager (projects, WSL detection, read-only Git) |
| `src-tauri/src/adapters/` | shell adapters + `IngestAdapter` extension point |
| `src-tauri/src/security/` | secret masking, ANSI stripping |
| `src-tauri/src/commands/` | Tauri IPC commands |
| `src-tauri/tests/` | integration tests |
| `src/` | React UI (`pages/`, `components/`, `stores/`, `services/`, `types/`, `lib/`) |
| `scripts/e2e-cdp.mjs` | GUI end-to-end test through WebView2 DevTools |
| `docs/` | architecture, event schema, security, test plan/results |

Data is stored in `%APPDATA%\dev.agentdock.app\agentdock.db`.
