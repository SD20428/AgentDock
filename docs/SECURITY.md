# Security & Data Protection

* **Process execution**: only known shells (powershell.exe, pwsh.exe, cmd.exe, wsl.exe, POSIX shell)
  can be started. Commands are validated in Rust (≤ 8 KB, no NUL), WSL distro names are whitelisted
  characters, working directories must exist. Nothing is executed automatically; every session is
  started by an explicit user action. `-ExecutionPolicy` is not changed.
* **Credentials**: AgentDock never collects API keys. Commands stored in events/sessions and the
  "recent activity" line are passed through `security::mask_secrets` (API key formats, bearer
  tokens, JWT, `password=`/`token=`/`api_key=` pairs).
* **Raw terminal logs**: kept in memory only (512 KB ring per session). Persisting is opt-in
  (Settings) and limited to an ANSI-stripped, masked 16 KB tail per session.
* **Retention**: events older than the configured retention (default 30 days) are pruned on start.
* **Network**: no outbound network traffic. CSP restricts the webview to local assets and IPC.
* **Git**: reads `rev-parse`, `status --porcelain`, `worktree list`, `show-ref`, `check-ref-format`.
  The only writes are user-initiated: `git worktree add -b <new branch>` (new branch only; target folder must
  not exist or be empty and must be outside the repository) and `git worktree remove` **without** `--force`
  (linked worktree, no uncommitted changes, no live session; branch kept). Never reset, checkout of existing
  work, clean, merge, rebase or push. Branch/base names starting with `-` are rejected; git runs with
  `GIT_TERMINAL_PROMPT=0`. Unregistering a project never deletes files.
* **Log export/delete**: export writes only inside the AgentDock data folder (`exports\`); stored payloads are
  already masked. Deletion needs an explicit confirmation (`confirm: true` enforced in the core).
* **Stop**: user-initiated only; kills the session's process tree.
* **Supervisor RPC**: listens on 127.0.0.1 only, random port, 64-hex-char random token per start stored in
  `supervisor.json` inside the user's AppData; unauthenticated connections are closed; token compared in
  constant time. `attach_output`/`detach_output`/`shutdown` are not reachable through the GUI's generic
  `rpc` command; `shutdown` refuses while sessions run unless `stop_sessions` is set.
* **Claude Code hooks**: installed only after explicit consent (`consent: true` is enforced in the core),
  merge-only with backup, observation-only forwarder (no output, exit 0). Prompts and tool inputs are
  stored only as masked, truncated summaries.
