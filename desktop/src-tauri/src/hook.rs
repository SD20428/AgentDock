//! `agentdock hook claude` — Claude Code command-hook forwarder.
//!
//! Reads the hook JSON from stdin and forwards it to the supervisor. It never
//! prints anything and always exits 0 quickly, so Claude Code's behaviour and
//! permission decisions are never affected (observation only). If no
//! supervisor is running the event is dropped.

use std::io::Read;
use std::time::Duration;

use serde_json::{json, Value};

const MAX_INPUT: u64 = 4 * 1024 * 1024;

pub fn forward(source: &str, input: &str) -> Result<Value, String> {
    let payload: Value = serde_json::from_str(input).map_err(|e| e.to_string())?;
    let info =
        crate::paths::read_runtime(&crate::paths::data_dir()).ok_or("supervisor not running")?;
    crate::rpc::call_once(
        &info,
        "hook",
        "ingest_hook",
        json!({"source": source, "payload": payload}),
        Duration::from_millis(1500),
    )
}

pub fn run(args: &[String]) -> i32 {
    // Claude Code started by AgentDock itself (orchestrated run): its events
    // already arrive through the run's own stream — no duplicate observed session.
    if std::env::var_os("AGENTDOCK_HOOK_SUPPRESS").is_some() {
        let _ = std::io::stdin()
            .take(MAX_INPUT)
            .read_to_end(&mut Vec::new());
        return 0;
    }
    let source = args.first().map(String::as_str).unwrap_or("claude");
    let mut input = String::new();
    let _ = std::io::stdin().take(MAX_INPUT).read_to_string(&mut input);
    if let Err(e) = forward(source, &input) {
        if std::env::var_os("AGENTDOCK_HOOK_DEBUG").is_some() {
            eprintln!("[agentdock hook] {e}");
        }
    }
    0
}
