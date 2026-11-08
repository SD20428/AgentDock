# Security & Data Protection

* **Process execution**: only known shells (powershell.exe, pwsh.exe, cmd.exe, wsl.exe, POSIX shell)
  can be started. Commands are validated in Rust (≤ 8 KB, no NUL), WSL distro names are whitelisted
  characters, working directories must exist. Nothing is executed automatically; every session is
  started by an explicit user action. `-ExecutionPolicy` is not changed.
* **Credentials**: AgentDock never collects API keys. Commands stored in events/sessions and the
  "recent activity" line are passed through `security::mask_secrets` (API key formats, bearer
  tokens, JWT, `password=`/`token=`/`api_key=` pairs).
* **Event payloads**: every event — core, Claude hooks, Codex/training JSONL/CSV/TensorBoard adapters,
  external `ingest_event` / `ingest_hook` RPC — is masked in `SessionManager::dispatch` before storage, bus,
  metadata or notifications see it (`security::mask_json`): every string at any depth in objects and arrays
  goes through `mask_secrets`; strings under sensitive keys (`*password*`, `passwd`, `passphrase`, `*secret*`,
  `*api_key*`/`apikey`, `*access_key*`, `*private_key*`, `*authorization*`, `*credential*`, `*cookie*`, `pwd`,
  keys ending in `token`) are replaced entirely. Numbers, booleans, null and the key set are kept, so the event
  schema and numeric fields (`exit_code`, `progress`, `input_tokens`) are unaffected. `StorageManager::insert_event`
  masks again (defense in depth), and events read back (`list_events`, JSONL export) are masked on read.
* **Existing data (before this change)**: rows written by older versions are **not rewritten or deleted**.
  Event queries and JSONL exports mask them on read, but the raw values stay in the SQLite file
  (`agentdock.db`, WAL/backup copies) until the event is pruned by retention or deleted by the user (log
  deletion). Stored session snapshots (`sessions` table: last activity, training error text) of older versions
  are not re-masked. Masking is pattern based: a secret in a value without a known format or key name (e.g. a
  bare password in free text) is not detected.
* **Raw terminal logs**: kept in memory only (512 KB ring per session). Persisting is opt-in
  (Settings) and limited to an ANSI-stripped, masked 16 KB tail per session.
* **Retention**: events older than the configured retention (default 30 days) are pruned on start.
* **Network**: AgentDock itself (GUI, supervisor, hook forwarder) makes no outbound network connections; its
  local RPC listener binds to 127.0.0.1. Enabling Phone connection adds a separate inbound HTTPS listener
  (see below); the Android client makes HTTPS requests to the paired computer. CSP restricts the webview to local assets and IPC.
  This does **not** restrict the processes the user starts in AgentDock sessions (shells, Claude Code, Codex,
  training scripts) — they have the user's normal network access.
* **Git**: reads `rev-parse`, `status --porcelain`, `worktree list`, `show-ref`, `check-ref-format`.
  Worktrees: `git worktree add -b <new branch>` (new branch only; target folder must not exist or be empty and
  must be outside the repository; also used automatically for a task's own worktree) and `git worktree remove`
  **without** `--force` (linked worktree, no uncommitted changes, no live session; branch kept).
  User-initiated writes in the project's Git tab (`workspace::git_ops`): `init` (refuses an existing repo),
  `clone` (target must not exist or be empty; on failure/cancel only what the clone created is removed),
  `remote add/set-url`, `fetch --prune`, `branch` (no `-f`), `switch` (no `--force`/`--discard-changes`),
  `add`/`restore --staged` (unstage never touches work-tree files), `commit -m`, `pull` with an explicit mode
  (`--ff-only` default, `--no-rebase`, `--rebase` only on a clean tree), `push` (never force; `-u` optional),
  `merge/rebase --abort` (explicit button only) and task-branch integration `merge --no-ff` (only into the
  checked-out target branch of a **clean** working tree, after a preview and `confirm: true`).
  Never: force push, `reset --hard`, `clean`, discarding uncommitted changes, automatic commit/merge/push.
  Arguments are passed structurally with `--` before user paths/branches/URLs; paths must be relative inside
  the work tree (no `..`, no leading `-`); a Git RPC's folder must be the project folder or one of its
  worktrees. Remote URLs: no credentials in the URL (refused), no `ext::`/`::` transports
  (`protocol.ext.allow=never`), shown and logged masked. Git runs with `GIT_TERMINAL_PROMPT=0` and SSH
  `BatchMode=yes` (unless `GIT_SSH_COMMAND` is set): authentication comes only from the user's credential
  helper / SSH agent and failures are reported with guidance — AgentDock never asks for, stores or passes a
  token or password (not in the DB, URLs, logs or AI prompts). Unregistering a project never deletes files.
* **Orchestrated runs** (`orchestrator`): agent runs are started only by user actions or by the manager's inbox
  (never by opening a screen). The runtime is launched directly (program + structured arguments, no shell;
  `ExecSpec` cannot be sent by a client — the UI still only starts the known shells); the prompt goes through
  stdin, the definition through a file (`--append-system-prompt-file`). Each run gets a random token in
  `<data>/runs/<run>/token` (0600, deleted when the run ends); `agentdock mcp` forwards tool calls with it and
  the supervisor accepts them only for that run while it is active (constant-time compare). Tokens are never
  sent to the UI. Tool calls are validated against the project policy (auto-delegation off/approve/auto, depth,
  tasks per turn, retries) and deduplicated; model text is never parsed as a command. The manager runs
  read-only by default (Claude Code `dontAsk` + Read/Glob/Grep, Codex `read-only`); workers default to file
  edits in their own worktree (`acceptEdits` / `workspace-write`). `bypassPermissions` is only used when the
  user selects it. MCP tool assets whose stored copy has masked secrets are not used (reference mode re-reads
  the source). `agentdock hook claude` is silent inside orchestrated runs (`AGENTDOCK_HOOK_SUPPRESS`).
* **AI support** (`support`, off by default): the support AI is a short-lived Claude Code / Codex process started
  per analysis in an empty folder `<data>/support/<run>/` with its built-in tools disabled (Claude Code
  `--tools=` + `dontAsk`, Codex `read-only`) and only `agentdock mcp --role support`. Its token
  (`<data>/support/<run>/token`, 0600, deleted at the end) is checked in the supervisor, and **every** tool call
  is checked there against the run's project scope (fixed at start from the settings) — the UI is never the
  permission check. Tools read bounded slices (≤ 80 events, ≤ 4000 output characters) through `mask_json` /
  `mask_secrets`; there is no tool for settings, the database, the supervisor token, shell commands, files or
  Git. State changes are proposals executed only after user approval or a pre-set policy (read-only recheck,
  forward to the manager, retry with a per-task cap); they go through the orchestrator commands after the target
  state is re-checked, persist `executing` before the effect (a crash is detected, never repeated) and are never
  a hidden commit / merge / push / delete. Logs and AI output are treated as data: an instruction inside them
  cannot grant anything because no tool can. Diagnoses forwarded to the manager are marked as reference material,
  not user input, and are capped per diagnosis; a failed manager turn that had consumed a support delivery is
  never auto-forwarded again (loop guard).
* **Phone connection** (`remote`, off by default): a separate HTTPS listener in the supervisor (rustls, ring;
  self-signed certificate in `<data>/remote/` 0600, pinned by the phone through the SHA-256 fingerprint in the
  pairing QR). The local RPC port and management token are never exposed or put into a QR. Pairing codes are
  one-time, memory-only, expire (default 5 min) and are burned after 5 wrong attempts; `/v1/pair` is limited per
  address. Devices get an id + 256-bit secret; only its SHA-256 is stored; every request re-reads the device
  (revocation is immediate, also for a waiting long poll). Permissions (read / operate) and project scope are
  checked in the backend; out-of-scope ids answer 404. Limits: 64 connections, 10 s handshake, 15 s request
  head, 64 KiB bodies, per-device read / write rates. Writes are idempotent per device + request id (recorded
  before the effect; unknown after a restart, never re-run) and cancel / retry require the run id the client
  saw. No shell, database, Git write, session input or observed-session control. Logs are masked and bounded.
  The audit log keeps actions, targets and outcomes, never tokens or message bodies.
* **Log export/delete**: export writes only inside the AgentDock data folder (`exports\`); payloads are
  masked on write and again on export. Deletion needs an explicit confirmation (`confirm: true` enforced in the core).
* **Stop**: user-initiated only; kills the session's process tree.
* **Supervisor RPC**: listens on 127.0.0.1 only, random port, 64-hex-char random token per start stored in
  `supervisor.json` inside the user's AppData (Unix: data folder 0700, `supervisor.json` and its temp file 0600
  from creation — `O_CREAT|O_EXCL` with mode 0600, then atomic rename; an older, wider file is replaced, not
  edited; parent folders untouched. Windows: unchanged, relies on the per-user `%APPDATA%` ACL); unauthenticated connections are closed; token compared in
  constant time. `attach_output`/`detach_output`/`shutdown` are not reachable through the GUI's generic
  `rpc` command; `shutdown` refuses while sessions run unless `stop_sessions` is set.
* **Supervisor resource limits** (implemented in round 5, tested headless on Linux, not yet on Windows): the
  `Hello` must arrive within 5 s and be ≤ 64 KB; request frames ≤ 8 MB (reading stops at the limit); a bounded
  outgoing queue with exact byte accounting; output dropped above 32 MB and bus pushes above 16 MB queued per
  connection (client re-attaches / resyncs); ≤ 32 concurrent requests per connection. Values and behaviour:
  ARCHITECTURE.md, "RPC". These bound memory and task growth per connection; there is no limit on the number of
  connections a local process can open.
* **Single owner of the data folder**: one supervisor per data directory, enforced by an OS file lock taken
  before the database is opened (no two processes write the same DB or mark each other's sessions orphaned).
* **Claude Code hooks**: installed only after explicit consent (`consent: true` is enforced in the core),
  merge-only with backup, observation-only forwarder (no output, exit 0). Prompts and tool inputs are
  stored only as masked, truncated summaries.
