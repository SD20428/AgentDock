# AgentDock — 컴퓨터 앱 (desktop/)

> 저장소 구조: 컴퓨터 앱은 이 `desktop/` 폴더, 핸드폰 앱은 [`../mobile/`](../mobile/)입니다. 아래 명령은 모두 이 폴더(Rust는 `src-tauri/`)에서 실행합니다. 원격(핸드폰) 연결 설계: [../mobile/docs/REMOTE_CONNECTION.md](../mobile/docs/REMOTE_CONNECTION.md). 개발 범위: [product.md](product.md).

Desktop dashboard (Tauri 2 + Rust + React) that shows the state of terminal jobs — PowerShell,
CMD, WSL — without having to look at the terminal. Product requirements: [`PRDV1.md`](PRDV1.md).

## Status

Features (all implemented):
* **Phase 0–2** — terminal sessions (PTY/pipe), state engine, projects, WSL, CPU/RAM,
* **Session Supervisor** — sessions run in a background process; the GUI can close/crash/restart and re-attach,
* **Claude Code hooks** — observed Claude sessions, sub-agent tree, waiting-for-input/approval states,
* **Codex `exec --json`** and **training JSONL** adapters (determinate progress, loss/accuracy charts, ETA estimate),
* **Notifications** — in-app list + Windows toasts, per-type toggles, cooldown,
* **Training CSV / TensorBoard** log adapters (file follow, no TensorFlow dependency),
* **Workspace Safety** — Git worktree list/create/remove (non-destructive), per-worktree sessions,
  conflict-risk display, safe stop warning; event log export (JSONL) and deletion.
* **Project work (2026-11-07)** — project creation with Git connect / clone / init / none, a manager AI per
  project, library definitions placed as workers, a manager-led task tree (delegation through the AgentDock
  MCP server, per-task worktrees, results delivered back exactly once, follow-up turns), approval / depth /
  concurrency / retry policy, in-app Git (diff, stage, commit, branch, remote, fetch, pull, push, task-branch
  merge with preview). See [docs/usage.md §6](docs/usage.md#6-프로젝트-작업-관리-ai와-git).
* **AI support (2026-11-08)** — a support AI connected to the supervisor: questions about runs/tasks answered
  from scoped, masked read-only tools (facts vs hypotheses, evidence links, what was read), failure diagnoses
  grouped per target (manual or paced automatic analysis), proposals executed once after approval or a
  pre-set policy and then verified. See [docs/usage.md §6 AI 지원 탭](docs/usage.md#ai-지원-탭).

Verification differs per feature and platform — "implemented" is not "verified on Windows":

| Area | Implemented | Windows 11 verified (round) | Headless Linux verified (round) |
|---|---|---|---|
| Phase 0–2 terminal / state / WSL / resources | yes | yes — GUI E2E (1) | core only (3–5) |
| Supervisor, Claude hooks, Codex, training JSONL, notifications | yes | yes — GUI E2E + real Claude Code (2); toasts not visually confirmed, real Codex CLI **not** | core only (3–5) |
| Training CSV / TensorBoard, Workspace Safety, log export/delete | yes | **no** (developed headless) | yes (3) |
| Review fixes: masking, runtime file 0600, ignored events, observed restart | yes | **no** | yes (4) |
| Review fixes: project attribution, lifecycle metadata, restore, reconnect, supervisor lock, RPC limits | yes | **no** (CI compile only, 6) | yes (5) |
| Project work: orchestrator, manager AI, placements, task tree, MCP delegation, Git ops, DB v4 | yes | **no** (GUI feature not built; UI rendered in headless Chrome from recorded data only) | yes (7) — incl. real Claude Code end to end; Codex runtime **not** verified |
| update_d.md D-01–D-09 (cancel race, usage/budget, pickers, WSL runs, AI identification, …) | yes | **no** | **no** — not compiled or tested (round 10) |
| Phone connection (remote API v1, pairing, devices, DB v6) | yes — desktop API and Android client implemented; APK/device verification pending | **no** | **no** — not compiled or tested yet (round 9) |
| AI support: diagnoses, support MCP tools, proposals / approval / verification, DB v5 | yes | **no** | yes (8) — incl. real Claude Code as support AI; UI not clicked through in a real window; Codex as support AI **not** verified |

"Windows 11 verified" refers to the code of that round. Since round 2 Windows has only been checked by CI
(round 6, commit `5ef1baf`): the GUI build compiles and passes clippy, vitest passes, but `cargo test` failed
(fixed in round 6, not yet re-run) and the Windows-only integration tests, GUI, tray, toasts and installer
have **not** been run on the latest code.

Rounds and exact results: [docs/TEST_PLAN.md](docs/TEST_PLAN.md). Open review items:
[docs/REVIEW_STATUS_AND_ACTIONS_2026-11-06.md](docs/REVIEW_STATUS_AND_ACTIONS_2026-11-06.md).
Release gates: [docs/RELEASE_CHECKLIST.md](docs/RELEASE_CHECKLIST.md).

See [docs/INTEGRATIONS.md](docs/INTEGRATIONS.md).

## Requirements

* Rust (stable, MSVC toolchain) + Visual Studio Build Tools
* Node.js 22.12+
* WebView2 runtime (bundled with Windows 11)
* Optional: WSL 2 with a distribution

## Commands

```powershell
npm ci
npm run tauri dev                 # development
npx tauri build --no-bundle       # release exe: src-tauri/target/release/agentdock.exe
npm test                          # frontend tests
cd src-tauri; cargo test          # Rust unit + integration tests (spawn real PowerShell/CMD/WSL)
cargo test --no-default-features  # headless core only (also runs on Linux/WSL)
```

## Layout

| Path | Role |
|---|---|
| `schemas/agentdock-event-v1.schema.json` | shared event contract (Rust ↔ Python prototype); validation fixtures in `src-tauri/tests/fixtures/schema/` |
| `src-tauri/src/core/` | Rust core: `event`, `state` (StateEngine), `event_bus`, `session` (SessionManager), `process` (PTY/pipe), `meta` (agents/training), `notify` (NotificationManager), `resource` |
| `src-tauri/src/supervisor.rs`, `rpc/` | Session Supervisor process and local RPC (server, client) |
| `src-tauri/src/commands/` | GUI side: supervisor connection + Tauri commands |
| `src-tauri/src/hook.rs` | `agentdock hook claude` forwarder |
| `src-tauri/src/storage/` | StorageManager (SQLite) |
| `src-tauri/src/workspace/` | WorkspaceManager (projects, WSL detection), `git` (status, worktrees) |
| `src-tauri/src/adapters/` | shell, Claude hooks (+ installer), Codex JSONL, training JSONL / CSV, TensorBoard |
| `src-tauri/src/security/` | secret masking, ANSI stripping |
| `src-tauri/tests/` | integration tests |
| `src/` | React UI (`pages/`, `components/`, `stores/`, `services/`, `types/`, `lib/`) |
| `scripts/e2e-cdp.mjs` | GUI end-to-end test through WebView2 DevTools |
| `docs/` | architecture, event schema, security, test plan/results |

Data is stored in `%APPDATA%\dev.agentdock.app\agentdock.db`.
