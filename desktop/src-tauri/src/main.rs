// Prevents an additional console window on Windows in release builds.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        // Background Session Supervisor (started by the GUI).
        Some("--supervisor") => {
            let dir = args
                .iter()
                .position(|a| a == "--data-dir")
                .and_then(|i| args.get(i + 1))
                .map(std::path::PathBuf::from)
                .unwrap_or_else(agentdock_lib::paths::data_dir);
            std::process::exit(agentdock_lib::supervisor::run(dir));
        }
        // Claude Code hook forwarder: `agentdock hook claude`.
        Some("hook") => std::process::exit(agentdock_lib::hook::run(&args[1..])),
        // AgentDock MCP server for orchestrated runs: `agentdock mcp --data-dir D --run R`.
        Some("mcp") => std::process::exit(agentdock_lib::mcp::run(&args[1..])),
        _ => agentdock_lib::run(),
    }
}
