#![allow(dead_code)]

use std::sync::Arc;
use std::time::{Duration, Instant};

use agentdock_lib::adapters::shell::ShellKind;
use agentdock_lib::core::event_bus::EventBus;
use agentdock_lib::core::process::ProcessManager;
use agentdock_lib::core::session::{CoreSettings, SessionManager, SessionSnapshot, SessionSpec};
use agentdock_lib::core::state::SessionState;
use agentdock_lib::storage::StorageManager;

pub struct Harness {
    pub mgr: SessionManager,
    pub storage: Arc<StorageManager>,
    pub bus: EventBus,
}

pub fn harness() -> Harness {
    harness_with(CoreSettings::default())
}

pub fn harness_with(settings: CoreSettings) -> Harness {
    let storage = Arc::new(StorageManager::open_in_memory().unwrap());
    let bus = EventBus::new(4096);
    let mgr = SessionManager::new(
        "test-host",
        bus.clone(),
        storage.clone(),
        ProcessManager::native(),
        settings,
    );
    Harness { mgr, storage, bus }
}

pub fn spec(shell: ShellKind, command: &str) -> SessionSpec {
    SessionSpec {
        name: None,
        shell,
        command: if command.is_empty() {
            None
        } else {
            Some(command.to_string())
        },
        cwd: None,
        project_id: None,
        cols: Some(120),
        rows: Some(30),
        ..Default::default()
    }
}

pub fn ps(command: &str) -> SessionSpec {
    spec(ShellKind::Powershell, command)
}

pub fn wait_for(
    mgr: &SessionManager,
    id: &str,
    timeout: Duration,
    pred: impl Fn(&SessionSnapshot) -> bool,
) -> SessionSnapshot {
    let start = Instant::now();
    loop {
        let s = mgr.snapshot(id).expect("session exists");
        if pred(&s) {
            return s;
        }
        if start.elapsed() > timeout {
            panic!(
                "timeout waiting for session {id}; last snapshot: {s:#?}\noutput:\n{}",
                mgr.output_text(id).unwrap_or_default()
            );
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

pub fn wait_terminal(mgr: &SessionManager, id: &str, timeout: Duration) -> SessionSnapshot {
    wait_for(mgr, id, timeout, |s| s.state.is_terminal() && !s.live)
}

pub fn is_state(s: &SessionSnapshot, st: SessionState) -> bool {
    s.state == st
}
