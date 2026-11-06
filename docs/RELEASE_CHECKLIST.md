# Release Checklist

A release is decided on **one commit**. Every gate is run on that commit and recorded below with its
environment, command, evidence and result. A gate that is not run is recorded as `NOT RUN` with the reason —
never left blank, never carried over from an older commit. PASS results of earlier rounds in
[TEST_PLAN.md](TEST_PLAN.md) are history, not evidence for a release.

Copy the record table for each release candidate.

## Gates

| # | Gate | Command / procedure | Pass criterion |
|---|---|---|---|
| G1 | Headless core (Linux) | `cd src-tauri && cargo fmt --check && cargo clippy --no-default-features --all-targets -- -D warnings && cargo test --no-default-features` | all PASS, 0 warnings |
| G2 | Frontend | `npm ci && npm test && npm run build` | all PASS, `tsc` 0 errors |
| G3 | Windows default-feature build | `cd src-tauri && cargo clippy --all-targets -- -D warnings`; `npx tauri build --no-bundle` | builds, 0 warnings |
| G4 | Windows Rust tests | `cd src-tauri && cargo test` on Windows 11 (real ConPTY, PowerShell, CMD; WSL if installed) | all PASS; the Windows-only binaries report > 0 tests |
| G5 | GUI end-to-end | release exe with `WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS=--remote-debugging-port=9333`, then `node scripts/e2e-cdp.mjs e2e-screens` | all checks PASS |
| G6 | Supervisor / GUI lifecycle | kill the GUI during a 40 s session → relaunch → re-attached, scrollback replayed; close with nothing live → supervisor exits after the idle limit; start the GUI twice at once → one supervisor (`supervisor.lock`) | as described |
| G7 | Tray | "AgentDock 열기", "GUI 종료 (세션 유지)", "모두 종료 (세션 중지)" clicked by hand | each does what it says |
| G8 | Toasts | failure / completion / approval notification visible as Windows toast; disabled kind not shown | visually confirmed |
| G9 | Installer | `npx tauri build` (NSIS / MSI) → install on a clean user → start → uninstall | installs, runs, uninstalls; data dir kept unless removed by the user |
| G10 | Real Claude Code | hooks installed through Settings into a test profile; session with a sub-agent; resume; SessionEnd | TC-03: sub-agent under the parent, states WAITING_INPUT → RUNNING → COMPLETED, events in the project log |
| G11 | Real Codex CLI | `codex exec --json` session through the Codex adapter | TC-04: start, tool, end events shown |
| G12 | Real training writers | PyTorch `torch.utils.tensorboard` and TF2 `tf.summary` logs followed; training JSONL demo with 50 epochs | TC-05: points, loss chart, progress only with totals |
| G13 | Event failures | TC-08 on the GUI: malformed JSON lines, duplicate events, supervisor killed and restarted while a Claude session runs (session reconnects on the next hook) | UI keeps working, states as in EVENT_SCHEMA.md |
| G14 | Performance | 5 sessions × high output + hook events; measure event → UI display latency and memory of GUI + supervisor | p95 ≤ 1 s; memory recorded |
| G15 | Security spot checks | `supervisor.json` / data dir permissions (Unix 0600/0700; Windows per-user AppData); secrets in a test hook payload are masked in DB, export and UI; no outbound connection from AgentDock processes during a session | as in SECURITY.md |

## Record (per release candidate)

| Field | Value |
|---|---|
| Commit | |
| Date | |
| Release decision | GO / NO-GO, by whom |

| # | Environment (OS build, toolchain, versions) | Evidence (log, screenshot, file) | Result (PASS / FAIL / NOT RUN) | Reason if not PASS |
|---|---|---|---|---|
| G1 | | | | |
| G2 | | | | |
| G3 | | | | |
| G4 | | | | |
| G5 | | | | |
| G6 | | | | |
| G7 | | | | |
| G8 | | | | |
| G9 | | | | |
| G10 | | | | |
| G11 | | | | |
| G12 | | | | |
| G13 | | | | |
| G14 | | | | |
| G15 | | | | |

## Status of the latest commit (2026-11-06, Round 5)

| # | Result | Reason |
|---|---|---|
| G1 | PASS (89 tests, fmt, clippy) | WSL 2 Linux, rustc 1.99.1 |
| G2 | NOT RUN | no Node.js in the environment |
| G3–G9 | NOT RUN | no Windows toolchain in the environment |
| G10–G12 | NOT RUN | real CLIs / writers not available; Claude Code last run in round 2 on older code |
| G13 | partial | automated parts PASS on Linux (`review_regression_tests`, `supervisor_lock_tests`, `rpc_limits_tests`); GUI part NOT RUN |
| G14 | NOT RUN | not measured |
| G15 | partial | Unix permissions and masking covered by tests; Windows and outbound check NOT RUN |

Release decision: **NO-GO** until G2–G14 are run on one commit.
