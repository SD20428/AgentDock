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

---

# Round 3 — Training CSV/TensorBoard, Workspace Safety, log export/delete (2026-11-06)

Environment of this run: **WSL 2 Ubuntu 26.04 (Linux 6.18)**, rustc/cargo 1.99.1, Node 22.11.0, git, Python 3.
No Windows toolchain was available in this run, so the GUI build and Windows-only tests were **not** run
(see "Not verified").

## How to run (headless, any OS)

```bash
cd src-tauri && cargo test --no-default-features   # core, supervisor, adapters (no WebView/GTK needed)
cargo clippy --no-default-features --all-targets
npm test && npx tsc --noEmit && npx vite build
```

## Automated

| Area | Test | Result |
|---|---|---|
| CSV adapter | `adapters::training_csv::tests` (column mapping, fixture `training-log.csv`, empty cells, no counters ⇒ no progress, bad rows counted, reset/re-header) | PASS |
| TensorBoard reader | `adapters::tensorboard::tests` (CRC32C check value, incremental TFRecord + corrupt record recovery, simple_value + TF2 tensor scalars, **real tensorboardX 2.6.5 file**, follower: only new records, grouping by step, partial record, newer run file takes over) | PASS |
| CSV session (real Python) | `training_log_tests::training_csv_log_follow` (existing header reused, old row skipped, stdout not parsed as CSV, progress 8/8, status `ended_unconfirmed`) | PASS |
| TensorBoard session (real Python) | `training_log_tests::tensorboard_log_dir_follow` (log folder, 6 steps → 6 points, no % without totals, source `tensorboard`) | PASS |
| No log ⇒ UNKNOWN | `training_log_tests::training_without_log_shows_no_progress` | PASS |
| Spec validation | `training_log_tests::log_spec_validation` (TB without log, CSV folder, adapter/format mismatch, unknown format, both fields) | PASS |
| Git helpers | `workspace::git::tests` (porcelain parsers, path helpers, real repo: create/list/remove, refusals for existing branch / non-empty folder / folder inside repo / bad names / `--orphan` base, dirty + main worktree not removed, branch kept, original uncommitted edits intact) | PASS |
| **TC-07** | `workspace_tests::tc07_two_agents_in_separate_worktrees` (RPC dispatcher, two Codex-adapter sessions in two worktrees, third session ⇒ conflict flag, remove refused while in use / dirty / main, original checkout unchanged, export + confirm-gated delete) | PASS |
| Observed session in worktree | `workspace_tests::observed_session_in_worktree_maps_to_project` (Claude hook cwd inside a worktree outside the project folder ⇒ project id) | PASS |
| Export / delete storage | `storage::tests::export_and_delete_events` (exported lines are valid v1 events; delete by session / project / all) | PASS |
| Regression (headless) | all other unit tests + `schema_tests` | PASS |
| Frontend | vitest 19/19, `tsc --noEmit` 0 errors, `vite build` OK | PASS |

Totals on Linux: Rust 59 (50 unit + 9 integration: schema 3, training_log 4, workspace 2), vitest 19.
`cargo clippy --no-default-features --all-targets`: 0 warnings. `cargo fmt --check`: clean.

Manual: `examples/train_log_demo.py --format tensorboard` output read back with TensorBoard 2.21
`EventAccumulator` (tags `Loss/train, Loss/val, Accuracy/train, epoch`, values match). PASS

## Not verified in this round

* Windows build with the GUI (`npx tauri build --no-bundle`) after the `gui` feature split — the Tauri code
  itself is unchanged, only gated by `#[cfg(feature = "gui")]`, but it was not compiled here.
* Windows-only integration tests (`session_tests`, `agent_tests`, `resource_tests`, `supervisor_tests`;
  `#![cfg(windows)]`) — compiled out on Linux, not run. `agent_tests::training_jsonl_file_follow` covers the
  `jsonl_file` compatibility path that was refactored.
* GUI end-to-end (`scripts/e2e-cdp.mjs`) and the new UI (Worktree panel, CSV/TensorBoard modes, log
  export/delete buttons, safe-stop warning) — type-checked and bundled, not clicked through.
* Real PyTorch `torch.utils.tensorboard` and TF2 writers (tensorboardX file and synthetic TF2 tensor records only).
* Git features for WSL-internal project paths (not supported).

---

# Round 4 — Review fixes: payload masking, runtime file permissions, ignored-event side effects, observed restart (2026-11-06)

Environment of this run: **WSL 2 Ubuntu (Linux 6.18)**, rustc/cargo 1.99.1, Python 3. No Windows toolchain and
no Node.js in this environment. The frontend was not changed, so `npm test` / `npm run build` were not needed
and **not run**.

## Fixes

| # | Issue (verified as real) | Fix |
|---|---|---|
| 1 | Payloads were stored and published unmasked: `dispatch` / `insert_event` wrote `ev.payload` as received, so `ingest_event` and training JSONL records (all extra keys are kept) could put passwords/tokens into SQLite, queries, exports and the bus. | `security::mask_json` (recursive, sensitive keys, schema-preserving) at the top of `dispatch`, again in `insert_event`, and on read in `row_to_event` (queries + export). |
| 2 | `write_runtime` created the data dir and `supervisor.json` (with the RPC token) using default modes (usually 0755 / 0644 on Unix). | Data dir 0700 (`ensure_private_dir`, also at supervisor start before the DB), temp file `create_new` + mode 0600, `fsync`, atomic rename; unique temp names; parents untouched; Windows path unchanged. |
| 3 | `StateEngine::apply` wrote `progress` and `exit_code` before the stale/terminal checks; `dispatch` ran `meta::apply` before the engine, so ignored events overwrote training metrics, last activity and plan. | Progress/exit code only from applied events; first exit after a reported end recorded once; engine runs before metadata and stale/ignored events skip "latest value" fields. |
| 4 | Any `session.started` revived an ended observed session, including a start delivered late; after a restart, late terminal events of the old lifecycle could end the new one. | Restart only when start ≥ stored `ended_at`; lifecycle floor (`StateEngine::restart`, `lifecycle_started_at` in the snapshot, restored after supervisor restart). |

## Automated

| Area | Test | Result |
|---|---|---|
| Payload masking | `security::tests::masks_json_payload_recursively` (nested objects/arrays, sensitive keys, numbers/bools/null/keys kept, idempotent) | PASS |
| Storage masking | `storage::tests::payload_secrets_never_stored_or_returned_raw` (raw SQLite row, `list_events`, JSONL export valid v1; legacy unmasked row masked on read, not deleted) | PASS |
| All event paths | `event_integrity_tests::secrets_masked_on_every_event_path` (`ingest_event`, real training JSONL adapter; SQLite query, export, snapshots, stored sessions, bus) | PASS |
| Runtime file | `paths::tests::write_and_replace_runtime_file`, `paths::tests::unix_runtime_permissions` (new dir 0700, existing 0755 dir → 0700, old 0644 `supervisor.json` → 0600, temp file has no group/other bits at creation, stale temp name skipped, parent mode unchanged, non-directory rejected) | PASS (Linux) |
| Ignored events (engine) | `state::tests::ignored_events_do_not_touch_progress` (80 % then 20 %, duplicate, after end), `exit_code_not_overwritten_by_ignored_exit`, `exit_code_collected_after_training_failed`, `restart_ignores_previous_lifecycle_events` | PASS |
| Ignored events (metadata) | `meta::tests::not_latest_events_keep_latest_values`, `event_integrity_tests::ignored_events_keep_latest_progress_and_metadata` | PASS |
| Observed restart | `event_integrity_tests::observed_restart_needs_a_newer_start` (delayed start, duplicate start, resume, old-lifecycle terminal/start events, two simulated supervisor restarts on the same DB) | PASS |
| Managed exit after `training.failed` | `event_integrity_tests::managed_training_failed_then_exit_code` (real POSIX process: FAILED from the log, exit code 4 collected, no secret stored) | PASS (Unix only) |

The four `event_integrity_tests` were also run against the previous source (fixes stashed): all 4 failed
(secrets leaked, progress went back to 0.2, delayed start revived the session), confirming they cover the bugs.

Totals on Linux: Rust 72 (59 unit + 13 integration: event_integrity 4, schema 3, training_log 4, workspace 2;
Windows-only test binaries compile to 0 tests), all PASS. `cargo fmt --check`: clean. `cargo clippy --no-default-features --all-targets`: 0 warnings.

## Not verified in this round

* Windows build with the `gui` feature and Windows-only integration tests (`session_tests`, `agent_tests`,
  `resource_tests`, `supervisor_tests`) — not compiled or run here. They use no changed signature
  (`meta::apply` and the `SessionSnapshot` literals are internal to `session.rs`), but this is not proven by a run.
* Windows behaviour of `write_runtime` (same write + rename as before, plus `create_new` / `sync_all`) — not run.
* Frontend (`npm test`, `npm run build`) — unchanged and not run (Node.js not installed in this environment).
