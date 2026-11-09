//! Change feed for remote clients: a bounded, ordered list of "something
//! changed" notices (project work, sessions) fed from the event bus.
//!
//! A cursor is `<epoch>.<seq>` (the last item the client has seen). A cursor
//! from another supervisor start (epoch) or older than the retained window
//! answers `resync`: the client must fetch a new snapshot. Items carry ids,
//! never content — clients re-read the snapshot of what changed, so a missed
//! item can never leave a wrong state behind, only a stale one until resync.

use std::collections::VecDeque;
use std::sync::Mutex;

use serde::Serialize;
use tokio::sync::Notify;

use crate::core::event::now_rfc3339;
use crate::core::event_bus::{BusMessage, EventBus};

const KEEP: usize = 2000;

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct FeedItem {
    pub seq: u64,
    pub at: String,
    /// project (tasks / runs / inbox changed) | session (state changed) |
    /// support (diagnoses changed) | resync (items were lost: refetch)
    pub kind: String,
    pub project_id: Option<String>,
    pub id: Option<String>,
    pub state: Option<String>,
}

pub struct Feed {
    pub epoch: String,
    inner: Mutex<(VecDeque<FeedItem>, u64)>,
    pub notify: Notify,
}

pub enum Since {
    Items(Vec<FeedItem>, String),
    Resync(String),
}

impl Feed {
    pub fn new() -> Self {
        Self {
            epoch: uuid::Uuid::new_v4().simple().to_string()[..12].to_string(),
            inner: Mutex::new((VecDeque::new(), 0)),
            notify: Notify::new(),
        }
    }

    pub fn cursor(&self) -> String {
        format!("{}.{}", self.epoch, self.inner.lock().unwrap().1)
    }

    pub fn push(
        &self,
        kind: &str,
        project_id: Option<String>,
        id: Option<String>,
        state: Option<String>,
    ) {
        {
            let mut g = self.inner.lock().unwrap();
            // Coalesce an identical notice right after itself.
            if let Some(last) = g.0.back() {
                if last.kind == kind
                    && last.project_id == project_id
                    && last.id == id
                    && last.state == state
                {
                    return;
                }
            }
            g.1 += 1;
            let seq = g.1;
            g.0.push_back(FeedItem {
                seq,
                at: now_rfc3339(),
                kind: kind.into(),
                project_id,
                id,
                state,
            });
            while g.0.len() > KEEP {
                g.0.pop_front();
            }
        }
        self.notify.notify_waiters();
    }

    /// Items after `cursor` (None / empty: no items, the current cursor and resync).
    pub fn since(&self, cursor: Option<&str>) -> Since {
        let g = self.inner.lock().unwrap();
        let now = format!("{}.{}", self.epoch, g.1);
        let Some((epoch, seq)) = cursor
            .filter(|c| !c.is_empty())
            .and_then(|c| c.split_once('.'))
            .and_then(|(e, s)| Some((e, s.parse::<u64>().ok()?)))
        else {
            return Since::Resync(now);
        };
        if epoch != self.epoch || seq > g.1 {
            return Since::Resync(now);
        }
        let oldest = g.0.front().map(|i| i.seq).unwrap_or(g.1 + 1);
        if seq + 1 < oldest && seq < g.1 {
            return Since::Resync(now);
        }
        if g.0.iter().any(|i| i.seq > seq && i.kind == "resync") {
            return Since::Resync(now);
        }
        Since::Items(g.0.iter().filter(|i| i.seq > seq).cloned().collect(), now)
    }

    /// Follow the bus (spawned on the supervisor runtime).
    pub async fn follow(self: std::sync::Arc<Self>, bus: EventBus) {
        let mut rx = bus.subscribe();
        loop {
            match rx.recv().await {
                Ok(BusMessage::Orchestration(v)) => {
                    let pid = v
                        .get("project_id")
                        .and_then(|p| p.as_str())
                        .filter(|p| !p.is_empty())
                        .map(str::to_string);
                    let kind = if v.get("support").is_some() {
                        "support"
                    } else {
                        "project"
                    };
                    self.push(kind, pid, None, None);
                }
                Ok(BusMessage::SessionUpdated(s)) => {
                    if s.project_id.is_some() {
                        self.push(
                            "session",
                            s.project_id.clone(),
                            Some(s.id.clone()),
                            Some(s.state.as_str().to_string()),
                        );
                    }
                }
                Ok(BusMessage::SessionRemoved { id, project_id }) => {
                    if project_id.is_some() {
                        self.push("session", project_id, Some(id), None);
                    }
                }
                Ok(_) => {}
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                    self.push("resync", None, None, None);
                }
                Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
            }
        }
    }
}

impl Default for Feed {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cursors() {
        let f = Feed::new();
        let c0 = f.cursor();
        f.push("project", Some("p".into()), None, None);
        f.push("project", Some("p".into()), None, None); // coalesced
        f.push(
            "session",
            Some("p".into()),
            Some("s".into()),
            Some("running".into()),
        );
        match f.since(Some(&c0)) {
            Since::Items(v, c) => {
                assert_eq!(v.len(), 2);
                assert_eq!(c, f.cursor());
            }
            Since::Resync(_) => panic!("unexpected resync"),
        }
        assert!(matches!(f.since(Some(&f.cursor())), Since::Items(v, _) if v.is_empty()));
        assert!(matches!(f.since(Some("other.1")), Since::Resync(_)));
        assert!(matches!(f.since(None), Since::Resync(_)));
        for i in 0..(KEEP + 10) {
            f.push("project", Some(format!("p{i}")), None, None);
        }
        assert!(
            matches!(f.since(Some(&c0)), Since::Resync(_)),
            "window passed"
        );
        let c1 = f.cursor();
        f.push("resync", None, None, None);
        assert!(matches!(f.since(Some(&c1)), Since::Resync(_)), "lagged bus");
    }
}
