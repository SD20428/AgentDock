# Test Plan & Results

Environment of the recorded run: Windows 11 Pro 10.0.26200, rustc 1.99.1, Node 24.18.1,
WebView2 156, WSL 2 with Ubuntu. Date: 2026-11-06.

## How to run

```powershell
npm test                                   # vitest: status logic + schema fixtures (Ajv)
cd src-tauri; cargo test                   # unit + integration tests (real ConPTY processes)
npx tauri build --no-bundle                # release build
# GUI end-to-end (drives the real window through WebView2 DevTools):
$env:WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS="--remote-debugging-port=9333"
.\src-tauri\target\release\agentdock.exe   # in another terminal:
node scripts/e2e-cdp.mjs e2e-screens
```

## Automated tests

| Requirement | Test | Result |
|---|---|---|
| Test 1 PowerShell execution | `session_tests::t1_powershell_execution` (pid, uuid id, output, exit, event log, transitions) | PASS |
| Test 2 Hidden terminal | `t2_hidden_terminal_monitoring` (no viewer attached, bus updates), `t2b_hide_panel_keeps_collecting` (attach → detach mid-run → output still collected → replay on re-attach) | PASS |
| Test 3 Multiple sessions | `t3_multiple_sessions` (3 PowerShell + 2 CMD, different exit codes, no log mixing) | PASS |
| Test 4 Process failure | `t4_process_failure` (`exit 7`, `throw`, `cmd exit /b 3`), `t4b_user_stop` (STOPPED, tree kill), `t4c_spawn_failure_and_validation` | PASS |
| Test 5 Event schema | `schema_tests` (generated events vs JSON schema, required fields, shared fixtures agree with Rust), `event::tests`, vitest `schema.test.ts` (Ajv) | PASS |
| Test 6 Resources | `resource_tests::t6_system_and_session_resources` (system vs session tree values, own process) | PASS |
| Test 7 Stability | `t7_stability_under_load` (5 × 4000-line sessions while 3 threads query/attach/detach) | PASS |
| State engine rules | `state::tests` (dedupe, sticky terminal, out-of-order, idle inferred, progress only explicit) | PASS |
| Idle inference | `idle_inference` (IDLE inferred, never WAITING_*) | PASS |
| Interactive PTY | `interactive_input_and_resize` | PASS |
| WSL (Phase 2) | `wsl_session_if_available` (Ubuntu, output + exit code 3) | PASS (ran, not skipped) |
| Storage | `storage::tests` (dedupe, prune, projects, settings) | PASS |
| Masking / ANSI | `security::tests` | PASS |
| UI ring logic | vitest `status.test.ts` (no % without progress, terminal icons) | PASS |

Totals: Rust 41 tests (26 unit + 15 integration), vitest 19 tests.

## GUI end-to-end (`scripts/e2e-cdp.mjs`, real release build) — 36/36 PASS

* All sidebar pages render; Agents/Training show "개발 예정" with no action buttons.
* IPC `app_info` round trip; SQLite initialised (db v1).
* TC-01: session started from the form → indeterminate ring (no %) → terminal opened (xterm shows
  output) → terminal hidden → dashboard switches to the completed icon; state COMPLETED, exit 0.
* TC-06: `exit 7` → FAILED card with "exit 7".
* TC-02: 6 concurrent sessions (3 PowerShell, 2 CMD, 1 WSL Ubuntu) with independent states/exit
  codes; logs not mixed. (5 of 6 cards were still running at the snapshot; the 6th had already exited.)
* Test 7: 30 000-line session (≈2.1 MB) while switching pages 46×: page switch + next frame
  p95 = 17 ms, max = 45 ms; session completed.
* Events persisted per session; duplicate ingest → "duplicate"; invalid JSON rejected.
* Project registration with Git branch info, project-scoped events, unregister keeps folder.

## Window lifecycle (manual script, Win32 `WM_CLOSE`)

* Close with a running session → window hidden (IsWindowVisible = false), process alive, session
  reached COMPLETED while hidden. PASS
* Close with no running sessions → process exits. PASS

## Not verified

* Tray menu clicks ("AgentDock 열기", "완전 종료") — not automatable here; code path shared with
  the verified `quit_app` command (stop_all + exit).
* Installer bundles (`tauri build` with NSIS/MSI) — only `--no-bundle` was built.
* Linux/macOS builds.
* 1 s p95 event-display latency was not measured end-to-end separately (snapshot flush interval is 500 ms).

---

# Round 2 — Supervisor, Claude Code, Codex, Training, Notifications (2026-11-06)

## Automated

| Area | Test | Result |
|---|---|---|
| Claude hook mapping | `adapters::claude::tests` (all hooks, masking, garbage input) | PASS |
| Hook installer | `adapters::claude_install::tests` (merge keeps user hooks/keys, backup, idempotent, moved exe, uninstall restores original, invalid JSON untouched, missing file) | PASS |
| Codex JSONL | `adapters::codex::tests` (recorded fixture), `agent_tests::codex_jsonl_session` (pipe session) | PASS |
| Training JSONL | `adapters::training::tests`, `meta::tests` (ETA, no ETA without data), `agent_tests::training_jsonl_stdout_50_epochs` (TC-05, real Python), `training_failure_reported`, `training_jsonl_file_follow` | PASS |
| Observed sessions / sub-agents | `meta::tests::subagent_tree`, `agent_tests::claude_hooks_observed_session` (TC-03 simulated, resume) | PASS |
| Notifications | `agent_tests::notifications_*` (failure, disabled kind, cooldown, approval, no first-prompt spam, workspace conflict, stall) | PASS |
| Supervisor | `supervisor_tests::gui_restart_keeps_sessions_running` (real process: client disconnect → session continues → reconnect → scrollback replay + live stream; hook forwarder binary; wrong token rejected; consent enforced; idle exit + runtime file cleanup), `shutdown_stops_sessions_and_single_instance` | PASS |
| Regression | all round-1 tests | PASS |

Totals: Rust 61 (37 unit + 24 integration), vitest 19. `cargo clippy --all-targets`: 0 warnings.

## GUI end-to-end (release build, `scripts/e2e-cdp.mjs`) — 40/40 PASS

Round-1 checks now run through the supervisor, plus: GUI ↔ supervisor connection (separate PID),
TC-05 determinate ring with real % and 50 tracked epochs / loss chart, TC-04 Codex fixture in the
Agents page timeline, in-app notifications for failure and completion.

## Manual / scripted on the real app

* **Real Claude Code 2.1.318** (`claude -p ... --settings <temp hooks file>`; user settings untouched):
  events `session.started → waiting_input → task.started → agent.tool.started:Agent →
  agent.subagent.started[general-purpose] → agent.subagent.stopped → agent.tool.completed →
  task.completed → waiting_input → session.completed`; Agents page shows the sub-agent under the
  parent. **PASS (TC-03 real)**
* **GUI restart**: 40 s session started, GUI process killed (`taskkill`), supervisor kept running; relaunched
  GUI reconnected, session still RUNNING, scrollback replayed, live output streamed until COMPLETED. **PASS**
* **Close with nothing live**: GUI exits; supervisor exited by itself after ~55–60 s; runtime file removed. **PASS**

## Not verified

* Windows toast pop-ups were triggered through the notification plugin but not visually confirmed.
* Hook installation into the real `~/.claude/settings.json` via the Settings button (tested on temp files only).
* Real Codex CLI (not installed) — fixture only.
* Tray menu items, installer bundles, Linux/macOS.
