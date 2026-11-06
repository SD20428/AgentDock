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
  only socket is the supervisor's RPC listener on 127.0.0.1. CSP restricts the webview to local assets and IPC.
  This does **not** restrict the processes the user starts in AgentDock sessions (shells, Claude Code, Codex,
  training scripts) — they have the user's normal network access.
* **Git**: reads `rev-parse`, `status --porcelain`, `worktree list`, `show-ref`, `check-ref-format`.
  The only writes are user-initiated: `git worktree add -b <new branch>` (new branch only; target folder must
  not exist or be empty and must be outside the repository) and `git worktree remove` **without** `--force`
  (linked worktree, no uncommitted changes, no live session; branch kept). Never reset, checkout of existing
  work, clean, merge, rebase or push. Branch/base names starting with `-` are rejected; git runs with
  `GIT_TERMINAL_PROMPT=0`. Unregistering a project never deletes files.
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
