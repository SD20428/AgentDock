# Test Plan & Results

## Current summary (2026-11-06)

Rounds 1–5 below are **history**: each PASS refers to the code and environment of that round. This table is
the state of the latest commit `5ef1baf` (CI run
[42206868184](https://github.com/SD20428/AgentManageDock/actions/runs/42206868184)) and of the uncommitted
Round 6 fix on top of it.

| Check | `5ef1baf` (CI) | Round 6 working tree |
|---|---|---|
| Linux: `cargo fmt --check`, `clippy --no-default-features --all-targets -D warnings` | PASS | PASS (local WSL 2) |
| Linux: `cargo test --no-default-features` | PASS 89 | PASS 92 incl. real PyTorch test (local WSL 2; 1 unexplained `tc07` failure in 8 full runs, see Round 6) |
| `npm test` | PASS 19/19 (Linux, Windows) | PASS 19/19 (local, Node 22.11.0) |
| `npm run build` | PASS (Linux) | PASS (local) |
| Windows: `cargo clippy --all-targets -D warnings` (gui feature) | PASS | not run |
| Windows: `cargo test` (gui feature) | **FAIL** — lib 62/63 (`worktree_lifecycle_protects_original`); Windows-only integration binaries **not run** (cargo stopped) | not run — fix needs a CI run |
| Windows: `npx tauri build --no-bundle` | skipped (earlier step failed) | not run |
| GUI E2E (`scripts/e2e-cdp.mjs`), tray, toasts, installer | not run since round 2 (tray, installer never) | not run |
| Real Claude Code | last PASS round 2 (older code) | not run |
| Real Codex CLI | never run | adapter PASS on **recorded real** codex-cli 0.167.0 output (read-only run: start, tool, message, complete); file change / error **not** run |
| Real PyTorch `SummaryWriter` | never run | PASS (torch 2.15.0+cpu, tensorboard 2.21.0, live followed session) |
| Real TF2 `tf.summary` | never run | not run (TensorFlow not installed) |
| Event display p95 ≤ 1 s, app memory | not measured | not measured |

PRD scenario coverage (latest automated evidence):

| Scenario | Automated evidence | Gap |
|---|---|---|
| TC-01 … TC-06 | round 1–2 Windows tests and GUI E2E | not re-run on the latest commit |
| TC-07 worktrees | `workspace_tests` (round 3, 5 Linux) | Windows GUI not run |
| TC-08 event failures | malformed hook/JSONL input (`adapters::*::tests`), duplicates (`state::tests`, `event_integrity_tests`), lifecycle boundaries and restart (`event_integrity_tests::observed_restart_needs_a_newer_start`, `review_regression_tests::r02_*`, `r03_*`), reconnect after supervisor restart (`review_regression_tests::r04_*`), concurrent supervisor start (`supervisor_lock_tests`), RPC overload / slow consumer (`rpc_limits_tests`) | UI behaviour during reconnect only covered by round 2 GUI E2E |

Release gates: [RELEASE_CHECKLIST.md](RELEASE_CHECKLIST.md).

### CI job split

`.github/workflows/ci.yml` runs two separate jobs; a green Linux job is **not** Windows verification:

* `linux-headless` (ubuntu): `cargo fmt --check`, `cargo clippy --no-default-features --all-targets`,
  `cargo test --no-default-features`, `npm ci && npm test && npm run build`.
* `windows-gui` (windows): `npm ci && npm test`, `cargo test` (default `gui` feature — runs the Windows-only
  integration tests with real ConPTY/PowerShell/CMD), `npx tauri build --no-bundle`. GUI E2E, tray, toasts and
  installers stay manual (RELEASE_CHECKLIST.md).

A job reports how many tests ran per binary; a Windows-only binary with 0 tests in the Linux job is expected
and must not be counted as Windows coverage.

---

# Round 1 — Phase 0–2 (2026-11-06)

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

Manual: 당시 학습 로그 생성기의 `--format tensorboard` 실행(현재 테스트 전용 `src-tauri/tests/support/training_log_writer.py`) output read back with TensorBoard 2.21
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

---

# Round 5 — Review R-01…R-06: project attribution, lifecycle metadata, restore, reconnect, supervisor lock, RPC limits (2026-11-06)

Environment: **WSL 2 Linux 6.18.54.1-microsoft-standard-WSL2**, rustc 1.99.1, git. No Windows toolchain or
target, no Node.js. Review: [REVIEW_STATUS_AND_ACTIONS_2026-11-06.md](REVIEW_STATUS_AND_ACTIONS_2026-11-06.md).

## Fixes

| # | Issue | Fix |
|---|---|---|
| R-01 | Claude hook events were stored with `project_id = null`; only the session snapshot got the project, so project queries / export / log deletion missed them. | `SessionManager::attribute_project` before storage (explicit id kept; else the session's project; else cwd → project, incl. external linked worktrees). One shared filter `storage::EVENT_FILTER` for query, export and deletion that also attributes older `null` rows through the session snapshot. |
| R-02 | Previous-lifecycle events reached `meta::apply` with `latest = false`, which still added sub-agents (RUNNING) and tool counts. | Previous-lifecycle events skip metadata entirely; a new lifecycle clears per-run metadata; stop-before-start remembered (bounded) → late start is COMPLETED; start after the session ended → UNKNOWN. |
| R-03 | `StateEngine::restore` dropped progress and the stale floor; stored *live* snapshots were re-registered as CREATED. | `RestoredState` (state, progress, `last_applied_event_at` stale floor with fallback to `last_event_at`, lifecycle floor); every stored snapshot is restored. |
| R-04 | After a restart a DISCONNECTED observed session became RUNNING on new activity but stayed `live = false`. | Current activity that moves a DISCONNECTED observed session to a non-terminal state sets `live = true` in the same step. Managed / terminal / stale: unchanged. |
| R-05 | Single instance was a check-then-act on `supervisor.json`; simultaneous starts all initialised a core. | OS file lock `supervisor.lock` taken before the core and held for the process lifetime; losers wait ≤ 5 s for a live owner and exit 0. |
| R-06 | No frame limit / auth timeout, unbounded queue, output byte counter skewed by other messages, unlimited request tasks. | Frame limits, 5 s auth timeout, bounded `Outbox` with exact per-message byte accounting, output / push budgets with overflow / resync, 32 in-flight requests per connection, bounded flush at disconnect. |

## Automated (new)

| Area | Test | Result |
|---|---|---|
| R-01 | `review_regression_tests::r01_observed_events_follow_the_session_project` (real `AppCore` + RPC dispatcher + `ingest_hook`; project folder, **external linked worktree** (real git), other project, unregistered cwd; explicit id, legacy null row; query = export; project log deletion keeps other project / unattributed events and transitions) | PASS |
| R-02 | `review_regression_tests::r02_previous_lifecycle_events_do_not_touch_current_metadata` (old sub-agent start/stop, tool completed, plan after resume; same-lifecycle stop-before-start; start after end), `meta::tests::late_subagent_start_after_stop_or_end_is_not_running` | PASS |
| R-03 | `review_regression_tests::r03_progress_and_state_survive_reopening_the_database` (**file DB closed and reopened**; informational, duplicate, stale events; running session stale floor), `r03_snapshot_without_new_fields_is_compatible`, `state::tests::restore_keeps_progress_and_stale_floor` | PASS |
| R-04 | `review_regression_tests::r04_observed_session_reconnects_after_appcore_restart` (**real `AppCore` restart on a file DB**: DISCONNECTED → stale event ignored → current hook → RUNNING + live + active count 1; ended session not revived), `r04_managed_session_is_not_reconnected` | PASS |
| R-05 | `supervisor_lock_tests::concurrent_starts_leave_exactly_one_owner` (4 real `--supervisor` processes at once → 1 owner, 3 exit 0 "already running"; 3 more started while a managed session runs → session stays RUNNING in memory and DB), `killed_owner_leaves_no_stale_lock` (SIGKILL owner, stale runtime file → next start owns), `paths::tests::instance_lock_is_exclusive_and_released_on_drop` | PASS (Linux) |
| R-06 | `rpc_limits_tests::unauthenticated_connection_times_out`, `oversized_frames_close_the_connection` (before and after auth; others still served), `request_flood_keeps_other_clients_responsive` (3000 pipelined requests, none read → other clients answered < 2 s → all 3000 answered later), `non_reading_client_is_bounded` (≈400 MB output to a client that does not read → sink dropped, others responsive, `output-overflow` delivered), `rpc::server::tests::outbox_counts_every_message_exactly` (mixed stream), `frames_are_bounded` | PASS (Unix for the output test) |

Checked against the previous source (fixes stashed): all six `review_regression_tests` failed (event
`project_id` null, `old-agent` sub-agent added, progress `None` after reopen, stale event applied after
restore, RUNNING with `live = false`); `concurrent_starts_leave_exactly_one_owner` failed 3/3 (several
supervisors kept running); `unauthenticated_connection_times_out` and `oversized_frames_close_the_connection`
failed. `request_flood_*` and `non_reading_client_is_bounded` also pass on the old server (it already dropped
output above 32 MB); the counter skew is covered by the `Outbox` unit test.

Totals on Linux: Rust **89** (64 unit + 25 integration: event_integrity 4, review_regression 6, rpc_limits 4,
schema 3, supervisor_lock 2, training_log 4, workspace 2), all PASS. `cargo fmt --check`: clean.
`cargo clippy --no-default-features --all-targets`: 0 warnings.

## Policies decided in this round

* Events of an existing session are attributed to the session's project; a session is not re-attributed when
  a project is registered later. Older `null` rows are attributed at query time, not rewritten.
* A resumed observed session is a new run: per-run metadata is cleared (history stays in the event log).
* Reconnect needs an event that is current for the restored engine; no wall-clock window (a window would
  re-create the RUNNING + `live = false` mismatch for events that are current but older than the window).

## Not verified in this round

* Windows: `gui` build, Windows-only integration tests (incl. `supervisor_tests` — its sequential single-instance
  test now goes through the lock), `LockFileEx` behaviour of `File::try_lock`, ConPTY output through the new
  RPC queue. Only Linux was compiled; no Windows target was installed.
* Frontend: unchanged; `npm test` / `npm run build` not run (no Node.js). New snapshot fields
  (`last_applied_event_at`, `orphan_subagent_stops`) are optional and ignored by the UI.
* GUI reaction to `output-overflow` / `resync` under real load, and the 1 s p95 latency target.

---

# Round 6 — First Windows CI run, path alias fix (2026-11-06)

Inputs: [REMAINING_WORK.md](REMAINING_WORK.md) (A, F). Environment: CI run 42206868184 on `5ef1baf`
(`ubuntu-latest`; `windows-latest` image `windows-2025-vs2026` 20261030.294.1; rustc 1.99.1; Node 22.23.4) and
local WSL 2 Linux 6.18 for the fix. The Windows host of this machine has no Rust, Node.js or Build Tools, so
nothing was built on it locally.

## CI result on `5ef1baf`

linux-headless: all PASS (fmt, clippy, 89 Rust tests, vitest 19/19, `npm run build`). windows-gui: vitest
19/19 and `clippy --all-targets` PASS; `cargo test` FAIL:

```
thread 'workspace::git::tests::worktree_lifecycle_protects_original' panicked at src\workspace\git.rs:442:9:
assertion failed: path_within(&wt.path, &base.join("repo.worktrees").to_string_lossy())
test result: FAILED. 62 passed; 1 failed
```

## Cause and fix

| Item | Content |
|---|---|
| Cause | `git::path_within` / `norm` compared path **strings**. On the runner `TEMP` is an 8.3 short path (`C:\Users\RUNNER~1\…`), git reports the long path (`C:/Users/runneradmin/…`): same folder, different strings. |
| Product impact (reproduced on Linux with a symlink) | `create_worktree`'s guard "worktree must be outside the original repository" was bypassed by an alias of the repo path: a worktree was really created **inside** the repository. Worktree lookup for removal, "session uses this worktree" checks and project resolution (R-01) had the same blind spot. |
| Fix | `git::resolve` (canonicalize the path or its longest existing ancestor; resolves symlinks and 8.3 names; strips `\\?\`; leaves non-host paths such as WSL `/home/...` on Windows unchanged), `git::same_path`; `path_within` matches the plain or the resolved form; `remove_worktree` lookup uses `same_path`; the project resolver also accepts resolved matches. |
| Regression test | `workspace::git::tests::path_aliases_do_not_bypass_checks` (Unix, symlink): failed before the fix at the guard (`create_worktree` through the alias succeeded), passes after. On Windows the existing `worktree_lifecycle_protects_original` covers 8.3 names on CI runners. |
| CI | `cargo test --no-fail-fast` (both jobs) so one failure no longer hides the Windows-only binaries; release exe uploaded as artifact for GUI checks. |

## Real tools on Linux (same round)

Node.js v22.11.0 (in `~/.local/node/bin`, not on the default PATH — it was missed at first), PyTorch in another
project's venv, `codex` 0.167.0 in WSL.

| Check | Command / test | Result |
|---|---|---|
| Frontend | `npm test` (vitest 19/19), `npm run build` (vite, `tsc --noEmit`) | PASS |
| Real PyTorch writer | `AGENTDOCK_TORCH_PYTHON=<python with torch> cargo test --no-default-features --test training_log_tests real_pytorch_summarywriter_log_follow` — managed session runs a real `torch.utils.tensorboard.SummaryWriter` training loop (6 epochs, `Loss/train`, `Loss/val`, `Accuracy/train`, flush per step); torch 2.15.0+cpu, tensorboard 2.21.0 | PASS: 6 points, loss / val_loss / accuracy, step 6, no percentage, 0 adapter errors. Skipped without the env var (CI) |
| Real Codex CLI | `codex exec --json --skip-git-repo-check "Run the shell command 'cat note.txt' …"` (read-only sandbox), output kept as `tests/fixtures/codex-0.167-real.jsonl` (no secrets: thread id + token counts only) → `adapters::codex::tests::parses_real_codex_0_167_output` | PASS: `agent.started, task.started, agent.message, agent.tool.started, agent.tool.completed (exit 0), agent.message, task.completed`, all valid v1 |
| Codex file change / failure, `--full-auto` | not run — running Codex with write access was blocked by this session's permission policy; needs the user's go-ahead | NOT RUN |
| Real Claude Code hooks | not run (needs the user's go-ahead to start an agent session) | NOT RUN |
| TF2 `tf.summary` | TensorFlow not installed | NOT RUN |

Local result (WSL 2 Linux): fmt clean, clippy `-D warnings` 0 warnings, Rust **92** PASS (66 unit + 26
integration, with `AGENTDOCK_TORCH_PYTHON` set; 91 without, the PyTorch test then skips).

Observation: `workspace_tests::tc07_two_agents_in_separate_worktrees` failed **once in 8** full runs at
`workspace_tests.rs:201` (a worktree session not `COMPLETED`); the panic message was not captured and it did
not recur in 7 further runs (incl. 4 isolated). Not changed — recorded as a possible timing flake to watch in CI.

## Not verified in this round

* The fix on Windows (needs a new CI run), all Windows-only integration tests, `tauri build`, GUI E2E, tray,
  toasts, installer, performance (REMAINING_WORK B, D, E) — the GUI is Windows-only and this machine's Windows
  side has no toolchain. Real Claude hooks, Codex file change / failure, TF2 (C, partly).

# Round 7 — Project work: manager AI, delegation, Git (2026-11-07)

Input: `renew.md` (deleted 2026-11-13) (latest request). Environment: WSL 2 Linux 6.18, rustc 1.99.1, Node in
`~/.local/node/bin`, git, Claude Code 2.1.319 (`claude`, logged in), codex-cli 0.167.0. The GUI feature
(`tauri`) cannot be built here (no dbus/webkit dev libraries) — unchanged since round 6.

## Automated

| Check | Result |
|---|---|
| `cargo test --no-default-features` | PASS — lib 88 + all integration suites (incl. new `orchestrator::tests`, `git_ops` against a local bare remote, `claude_stream`, v3→v4 migration `library_tests::v3_database_with_projects_is_migrated_to_v4`) |
| `cargo clippy --no-default-features --all-targets -- -D warnings`, `cargo fmt --check` | PASS |
| `npm test` (vitest) / `npm run build` | PASS — 47 tests (new `projectTree.test.ts`), build OK |

`orchestrator::tests` run real processes (a stream-json fake runtime), real worktrees and the real session
manager: manager turn from the inbox only (nothing starts without input), token-authenticated tool calls,
duplicate `delegate_task` = same task, parent/dependency cycle refusal, two concurrent tasks in separate
worktrees with unmixed changed files and an untouched main checkout, dependency start order, batched follow-up
turn consuming 3 results exactly once with `--resume`, depth limit, failure → dependent blocked → retry (new run
linked to the previous one, same worktree) → dependent runs, cancel with child policy and stopped run, lost
session → `unknown` without re-run, approval mode, `ask_user` hold + answer turn, manager replacement while a
turn runs, token dead after the run.

## Real Claude Code, headless supervisor driven over RPC (`/tmp` repo, model `haiku`)

| Step | Result |
|---|---|
| `create_project` (existing repo, manager "PM"), worker placement "coder", `send_message` (add `sub(a,b)` via one delegated task, verify with `python3 -c …`) | manager turn ran `claude -p` with the AgentDock MCP server, called `list_assignees` / `delegate_task` / `report_plan`, ended its turn |
| Worker run | in `repo.worktrees/agentdock-calc-py-sub-a-b-…` on its own branch; edited `calc.py`, ran the check, committed `eda2d64`, called `report_result` (success, 3 verifications). Collected: exit 0, `M (커밋) calc.py`, 1 commit, 7 tool calls. Main checkout unchanged |
| Follow-up | result delivered once (`result:<run>` consumed by the 2nd turn), 2nd turn resumed the 1st turn's Claude session (`resumed_from` = `runtime_session_id`), reviewed the AI report against the collected facts, named the branch as integration candidate |
| Integration | `merge_preview` (1 commit, `calc.py`, no conflicts), `merge_branch` without confirm refused, with confirm `merge --no-ff` OK; `repo_overview` with a path outside the project refused |
| Restart | task "long" (`sleep 120`) running → supervisor `kill -9` (+ its own child processes) → restart: run and task `unknown` ("자동 재실행하지 않음"), no new process, the status delivered once and a follow-up turn explained it |

Cost: four haiku turns + two worker runs.

## UI

The built `dist/` was rendered in headless Chrome (Windows) from `file://` with RPC responses **recorded** from
the supervisor above (static mock, no live updates): project list, work tree (manager → tasks → runs, task vs
process state, attention chip), task detail (AI report vs AgentDock collected), manager turns, Git tab, 900 px
width (tree and detail stack). Two cosmetic issues found and fixed (wrapped button labels, manager-turn branch
label). Interactive flows (forms, buttons) were **not** clicked through in a real window.

## Not verified in this round

* Windows: everything (GUI build, Windows paths / `.cmd` CLIs via `Command`, UNC `\\wsl$` cwd, tray, installer).
* Codex runtime: launcher, `-c mcp_servers.*` wiring and event collection are implemented; a real Codex
  manager/worker run with delegation was **not** run. Marked "위임 흐름 미검증" in the UI.
* Git against a real hosted remote (auth failure path is covered by message classification + unit test only;
  push/pull/clone verified against a local bare repository).
* MCP tool assets attached to a real run (conversion unit-tested only).

# Round 8 — AI support system connected to the supervisor (2026-11-08)

Input: `renew.md` (deleted 2026-11-13) §9 (Supervisor 연동 AI 서포팅 시스템). Environment as round 7 (WSL 2, Claude Code
logged in with claude.ai). The GUI feature (`tauri`) is still not buildable here.

## Automated

| Check | Result |
|---|---|
| `cargo test --no-default-features` | PASS — lib 92 (new `support::tests` ×4) + all integration suites; new `library_tests::v4_database_with_work_is_migrated_to_v5`, v3 test now migrates to v5 |
| `cargo clippy --no-default-features --all-targets -- -D warnings`, `cargo fmt --check` | PASS |
| `npx tsc --noEmit`, `npm test` (vitest), `npm run build` | PASS — 47 tests, build OK |

`support::tests` use real processes (fake stream-json runtime), the real orchestrator and Git; the support AI's
MCP calls go through `tool_call` with the run token (as `agentdock mcp --role support` forwards them):

* failure → exactly one diagnosis however often the pump re-reads it; out-of-scope project never diagnosed; manual
  mode makes no AI call; double "분석" = one run; support run not in the project's runs.
* bad token refused; `list_tasks` / `get_task` / `propose_action` on another project refused; unknown tools and
  `run_shell`-style actions refused; evidence that does not exist is dropped (`dropped_evidence`); facts keep
  collected vs AI source; `accessed` records what was read; token dead after the run; tokens not in `support_state`.
* retry approved twice (same key) → one new attempt; check `pending` (executed ≠ resolved) → new attempt completes →
  `resolved`, `new_run_id` recorded, diagnosis resolved; reject after execution refused.
* stale proposal (user retried meanwhile) → `stale`, no extra attempt; `stop_session` not an action; manager-only
  actions refused without a manager; leftover `executing` action after a "crash" → `failed`, not repeated;
  diagnosis auto-resolved when the task later completed.
* auto mode: two failures → one automatic call per project per interval (second waits); policy forward executed
  once, second refused by the round-trip limit; delivery text carries source + correlation id; auth failure of the
  support AI → `analysis_failed` "인증 실패"; run without `submit_diagnosis` → "출력 형식 오류"; timeout → run
  stopped, `timeout`; support runs never create diagnoses; disabling cancels the running analysis, `analyze`
  refused, no new calls while a task keeps failing and being retried (project work unaffected).
* loop guard: a manager-turn diagnosis caused by a support delivery is never auto-forwarded; question with a
  project outside the scope refused; question scope fixed to the project; answered question listed per project.

## Real Claude Code as the support AI, headless supervisor driven over RPC (`scratchpad/e2e_support.py`)

Worker = fake `codex` (exit 1 with `ModuleNotFoundError: requests`, succeeds once `ok` exists); support AI = real
`claude` (default model).

| Step | Result |
|---|---|
| Task fails in the orchestrator | event diagnosis created (`new`, 3 collected facts), no AI call (manual mode) |
| `support_test` | `completed` — "실행·인증·도구 조회 모두 확인", tool `connection_check` called (`--tools=` + `dontAsk` + support MCP works) |
| `support_ask` "실패 이유 / 다시 실행해도 되는지" with the task as context | AI called `get_task`, `read_output_tail`, `read_session_events`, `check_environment`, `submit_diagnosis`; answer names the real cause, facts carry task/run/session/event/environment evidence, hypotheses and next steps separate; it **did not** propose a retry ("환경을 고치지 않고 재시도하면 같은 오류") — usage reported (cost $0.15, 2447 output tokens) |
| User proposal `retry_task`, approved twice with one key | `executed`, `executed`; one new attempt (attempts 2) |
| Verification | new attempt completed → check `resolved` "새 시도(실행 …)가 완료됨", diagnosis `resolved` |

## Not verified in this round

* The AI 지원 tab was type-checked and built but **not** clicked through in a real window (GUI not buildable here).
* Codex as the support AI (launcher path implemented: `-s read-only`, support MCP via `-c mcp_servers.*`).
* Automatic mode with a real AI (pacing / policy actions verified with the fake runtime only).
* Windows: everything.
* Resource-threshold and "waiting for input" triggers are not implemented (renew.md marks them optional);
  "no output" is deliberately never a trigger.

# Round 9 — Phone connection, desktop side (2026-11-08)

Input: [product.md](../product.md) D-04–D-06. New: `remote` module (HTTPS listener, pairing, devices,
idempotent writes, change feed), DB v6, Settings → 핸드폰 연결, [REMOTE_API.md](REMOTE_API.md). The repository was
reorganised into `desktop/` and `mobile/` in the same round (CI paths adjusted).

## Not run in this round (by request: build steps skipped)

* **Nothing was compiled or executed** — no `cargo build/check/test`, `npm test`, `npm run build`, `tsc`.
  New dependencies (rustls 0.23 + ring, tokio-rustls 0.26, rcgen 0.14, hyper 1, hyper-util, http-body-util,
  qrcode 0.14) were added with `cargo add`; the code was written against their APIs but not compiled.
* Written but not run: `remote::tests` (pairing burn-out, hash-only storage, scope 404, read-only 403,
  idempotent create / retry, `request_id_conflict`, `stale_state`, unknown-after-restart, revoke),
  `remote::feed::tests`, `remote::http::tests`.
* No TLS client test, no real phone, no LAN / Tailscale check, no Windows firewall / WSL port-forward check.
* External (internet) connection: not implemented — relay / private-network choice still open.
* The CI workflow paths were changed for `desktop/` and have not run yet.

# Round 10 — update_d.md follow-ups (2026-11-08, build steps skipped by request)

## D-01 cancel race (`failure_retry_cancel_and_recovery`: "timeout waiting for t2 run cancelled")

Root cause (static analysis, not reproduced by running — builds/tests skipped by request): in
`SessionManager::on_exit` the session is marked `live = false` (and the exit code stored) **before** the
`session.stopped` event moves its state to `Stopped`. The orchestrator pump treats `!live` as "ended"; when it
runs inside that window (more likely under parallel load), `finalize_run` sees a non-`Stopped` state with a
non-zero / missing exit code and records the stopped run as **failed**. A finalised run is never revisited, so
the test waits for `cancelled` forever. Product race, not only a test timing issue: a user cancel could be
reported as a failure (and delivered to the manager as one).

Fix: AgentDock records its own stop request on the run (`Run.stop_requested_at`, `stop_reason`) **before**
killing the process (`Orchestrator::stop_run_locked`, used by cancel, stop manager, manager replacement and
unregister). `finalize_run` maps a run with a recorded stop request to `cancelled` whatever exit state it
observes (except a lost / disconnected session → `unknown`), and logs task id, run id, stop time, observed
state, `live` and exit code when the two disagree. Not verified by running: the regression test is the
existing `failure_retry_cancel_and_recovery`, which needs repeated parallel runs.

## D-02 runtime "verified" scope

`RuntimeSupport.verified_scope` names where delegation was verified (Linux/WSL2 headless + Claude Code 2.1.x,
rounds 7–8); the runtime picker shows it instead of an unqualified "검증됨". Windows procedure:
[WINDOWS_VERIFY.md](WINDOWS_VERIFY.md) — **not run** (no Windows GUI here).

## D-03 phone base

Already in round 9 (listener keeps the supervisor alive while on; off stops it; device auth / revoke; persisted
request ids). Added: an `offline` feed notice (`shutdown` / `remote_off` / `restart`) sent before the listener
closes, so the phone can tell an intentional stop from a network loss. Real phone / LAN / external: **not run**.

## D-04 history and polling

* Pump: an active-run index per project (`Orchestrator::active_runs`, kept by `save_run`) replaces three full
  run-history reads every 700 ms (finalise, schedule, manager check).
* Views: `project_board` / `GET /v1/projects/{id}` return the latest 5 attempts per task, the latest 30 manager
  turns and all active runs with `omitted_runs`; `support_state` keeps open + latest 50 resolved diagnoses
  (`omitted_diagnoses`); "전체 기록 불러오기" loads everything.
* UI: responses are applied only if they are the newest request of the current project (no stale overwrite on
  project switch / slow answers); the 5 s polling became a 15 s safety net that is skipped while pushes arrive.
* **Not measured** (build/run skipped): before/after timings and sizes per history size are still to be taken.

## D-05 AI cost and context

* Manager turn context (`prompts::task_context`): unfinished, failed / unknown and inbox-related tasks (plus their
  parents and prerequisites) in full, with parent / prerequisite ids on each line; other completed / cancelled
  tasks as counts + 8 recent titles (`list_tasks` for the rest). Unit test `context_tests` written, **not run**.
* Usage: `Collected.usage` from the runtime's own report (Claude `total_cost_usd` + tokens, Codex tokens);
  `ProjectConfig.usage` accumulated once per finished run (manager vs worker); runs without a reported cost are
  counted (`runs_without_cost`), never added as $0. Shown under 위임 정책·설정 → AI 사용량.
* Budget: `Policy.budget_usd` (reported cost). Reached → no new runs / manager turns, manager hold explains it;
  raising / clearing the budget releases the hold. Running runs finish.
* Small tasks: "작업자에게 바로" in the goal box opens the task form pre-filled (no manager turn).
* **Not measured**: cost / time comparison before and after the context change.

## D-06 setup and maintenance

* Project list: "시작하기" guide (runtime → project → manager AI → first goal), hidden once all done.
* Task detail: "다음 행동" from AgentDock's facts (`nextAction`: approval, blocked prerequisite, unknown after
  restart, CLI auth failure, missing report, worker-reported failure, serial wait). vitest cases written, **not run**.
* Node: `engines.node >=22.12.0` and `.nvmrc` (Vite 8 needs ^20.19 || >=22.12); the local Node 22.11 was not
  upgraded (environment change left to the user). CI uses `node-version: 22` (latest 22.x).
* Splitting the large orchestrator / support modules and screens is **deferred** on purpose: update_d.md asks to
  do it only after the behaviour is verified, and nothing in this round was compiled or run.

## D-07 folder / file pickers

* Backend `workspace::fs_browse` (RPC `fs_roots`, `fs_list`, `fs_check`, `fs_search`, `paths_get/touch/favorite`):
  read-only listing (folders first, ≤ 3000 entries, symlinks marked, hidden flag, extension filter), check (exists,
  dir/file, readable, symlink, Git root; `not_found` / `permission_denied` / `invalid`), bounded name search from the
  current folder (≥ 2 chars, ≤ 500 results / 50 000 entries / depth 12 / ≤ 20 s, skips `.git` `node_modules`
  `target` `.venv` `__pycache__`, symlinked folders not followed, reports why it stopped), recent (20) and
  favourite (50) locations in `settings['paths']`. Locations are `{env: host|wsl, distro, path}`; on Windows WSL
  paths are read through `\\wsl.localhost\<distro>\…`, and Linux paths keep their case.
* UI `PathPicker`: Windows OS dialog (tauri-plugin-dialog 2, `dialog:default`) for host paths; in-app browser
  for host and every WSL distro with start locations, favourites, recents, registered projects, search with
  progress / cancel / limits; a `\\wsl.localhost\…` path opens in its distro. Cancelling keeps the field. Wired
  into: new project folder (also sets environment / distro, Git → "existing"), new session folder, training log
  file / TensorBoard folder, agent import file. Selecting never runs, writes or installs anything.
* Unit test `fs_browse::tests` written, **not run**. No Windows / WSL-share check was possible here.

## D-08 WSL / environment detection

* Locations: `workspace::normalize_location` — a `\\wsl.localhost\<distro>\…` / `\\wsl$\…` path becomes
  `wsl` + that distro + the Linux path (case kept); a Linux path for WSL without a distro is accepted only when one
  distro exists, otherwise refused with the candidates (the same `/home/...` can exist in several distros);
  Windows drive paths keep the chosen environment. WSL folders are checked through that distro's share on
  Windows. The project form converts a pasted share path and asks for the distro for a bare `/...` path.
* Runs of WSL projects on Windows: runtime CLI looked up **inside** the distro (`sh -lc 'command -v …'`, cached
  60 s) — the host installation no longer stands in for it; launched as `wsl.exe -d <distro> --cd <linux cwd> -e
  <cli> …` (structured args, `WSLENV` forwards the run variables); run files and the AgentDock executable are
  given to the Linux CLI through the distro's own `wslpath -u` (only confirmed mappings). Display checks use
  `wsl -l --running` and never boot a stopped distro ("중지됨" note); a run the user starts may boot it.
* **Not done**: environment switching inside an interactive terminal (detecting `wsl` started from PowerShell from
  process evidence); Git / worktrees for WSL projects on Windows still use the host view (such tasks run in the
  shared folder, serially) and collected Git changes are not read through the share yet.
* Tests `location_tests` written, **not run**; nothing was run on Windows.

## D-09 generic "AI" display, identified after launch

* `SessionSnapshot.ai` (`AiIdentity`: status detecting / connected / unknown / ended, runtime, evidence adapter /
  hook / exec / process / manual, environment host / wsl, pid, manual flag) — separate from category, adapter
  and `kind` (managed / observed control is unchanged by identification).
* Evidence: structured stream adapters, orchestrated exec and hooks name the runtime (`merged`); for plain
  terminals the resource monitor (every 2 s) walks the session's process tree and classifies a CLI by executable
  name or package path (`classify_ai`: `claude`, `codex`, node/bun/deno running `@anthropic-ai/claude-code` /
  `@openai/codex`) — never by session name or output text. A found CLI turns an auto-category terminal into "AI";
  its exit marks the identity "ended"; another CLI replaces it. "AI" sessions without evidence stay "감지 중" for
  30 s, then "종류 미확인" (terminal / log features only). Detection never restarts, renames or duplicates a session.
* WSL: `wsl.exe` in the tree marks the environment; processes inside the WSL VM are invisible from Windows, so
  such sessions are identified only through hooks / structured events (stated in the detail text).
* UI: "AI · 감지 중 / 연결됨 / 종류 미확인 / 종료됨" badge + product badge on session cards; session detail "AI" row
  with correction (Claude Code / Codex / 미확인) and "자동 감지 다시 시도" (RPC `set_ai_identity`).
* `classify_ai` unit test written, **not run**; no live terminal / Windows / WSL check.

## Round 10 summary

All of D-01 … D-09 were implemented or prepared **without compiling or running anything** (by request). The
first CI run on this branch is the first compile. D-02 (Windows GUI) and real-phone / LAN / external checks
need a person on those machines (see WINDOWS_VERIFY.md).
