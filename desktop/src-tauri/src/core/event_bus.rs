//! EventBus: fan-out of core notifications to any number of subscribers
//! (the Tauri UI bridge, future adapters, tests).
//!
//! Bulk terminal output does NOT travel over the bus; it is streamed per
//! session through output sinks (see `session.rs`). The bus only carries
//! low-frequency, idempotent messages, so a lagging subscriber can safely
//! skip messages.

use serde::Serialize;
use tokio::sync::broadcast;

use super::event::AgentDockEvent;
use super::notify::Notification;
use super::resource::ResourceSample;
use super::session::SessionSnapshot;
use super::state::Transition;

// Snapshots dominate the size; messages are short-lived broadcast clones.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "kind", content = "data", rename_all = "snake_case")]
pub enum BusMessage {
    Event(AgentDockEvent),
    SessionUpdated(SessionSnapshot),
    StateChanged(Transition),
    Resource(ResourceSample),
    Notification(Notification),
    /// Project work changed (tasks, runs, placements, inbox): `{project_id}`.
    Orchestration(serde_json::Value),
    /// A session was deleted from the list (`remove_session`): views drop it.
    SessionRemoved {
        id: String,
        project_id: Option<String>,
    },
    /// Progress of a bulk restart (`RestartBatch` as JSON).
    Restart(serde_json::Value),
}

#[derive(Clone)]
pub struct EventBus {
    tx: broadcast::Sender<BusMessage>,
}

impl EventBus {
    pub fn new(capacity: usize) -> Self {
        let (tx, _) = broadcast::channel(capacity);
        Self { tx }
    }

    pub fn publish(&self, msg: BusMessage) {
        // No subscribers is not an error: the core keeps working without a UI.
        let _ = self.tx.send(msg);
    }

    pub fn subscribe(&self) -> broadcast::Receiver<BusMessage> {
        self.tx.subscribe()
    }
}

impl Default for EventBus {
    fn default() -> Self {
        Self::new(1024)
    }
}
