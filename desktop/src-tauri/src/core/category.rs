//! Session categories: how a run is filed in the UI (terminal / AI / training /
//! uncategorized). Separate from `agent` (which runtime produced the events),
//! `adapter` (how output is parsed) and `kind` (managed vs observed).
//!
//! * `category_source = "auto"`: derived from the adapter / agent / I/O mode
//!   whenever the snapshot is produced, so it follows new evidence (e.g. an
//!   observed session that turns out to be Claude Code).
//! * `category_source = "user"`: chosen by the user; never overwritten.
//!
//! Changing a category is display metadata only: it never touches the
//! command, the adapter or the process.

use crate::core::session::SessionSnapshot;

pub const TERMINAL: &str = "terminal";
pub const AI: &str = "ai";
pub const TRAINING: &str = "training";
pub const UNCATEGORIZED: &str = "uncategorized";
pub const ALL: [&str; 4] = [TERMINAL, AI, TRAINING, UNCATEGORIZED];

pub const SOURCE_AUTO: &str = "auto";
pub const SOURCE_USER: &str = "user";

pub fn validate(c: &str) -> Result<&'static str, String> {
    ALL.iter()
        .find(|x| **x == c)
        .copied()
        .ok_or_else(|| format!("unknown category '{c}' (terminal | ai | training | uncategorized)"))
}

/// Default category from evidence the core actually has. Names and command
/// strings are deliberately not used.
pub fn default_category(s: &SessionSnapshot) -> &'static str {
    let adapter = s.adapter.as_deref().unwrap_or("");
    if adapter.starts_with("training_")
        || s.agent.as_deref() == Some("training")
        || s.training.is_some()
    {
        return TRAINING;
    }
    if adapter == "codex_jsonl" || matches!(s.agent.as_deref(), Some("claude_code" | "codex")) {
        return AI;
    }
    if s.kind == "managed" && s.io_mode == "pty" && adapter.is_empty() {
        // A shell (interactive or running a command) in AgentDock's terminal.
        return TERMINAL;
    }
    UNCATEGORIZED
}

/// Fill `category` / `category_source` (idempotent). Snapshots stored before
/// categories existed come in with empty fields and get the default.
pub fn apply(s: &mut SessionSnapshot) {
    if s.category_source == SOURCE_USER && validate(&s.category).is_ok() {
        return;
    }
    s.category_source = SOURCE_AUTO.into();
    s.category = default_category(s).into();
}
