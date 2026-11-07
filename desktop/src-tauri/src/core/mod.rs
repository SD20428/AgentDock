//! AgentDock Rust Core. Independent of Tauri so it can be tested headless and
//! later moved into a standalone Session Supervisor process.

pub mod category;
pub mod event;
pub mod event_bus;
pub mod logbook;
pub mod meta;
pub mod notify;
pub mod process;
pub mod resource;
pub mod review;
pub mod session;
pub mod state;

use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::storage::StorageManager;
use crate::workspace::WorkspaceManager;
use event::{sources, types, AgentDockEvent, Confidence};
use event_bus::{BusMessage, EventBus};
use notify::{NotificationManager, NotificationSettings};
use process::ProcessManager;
use resource::ResourceMonitor;
use session::{CoreSettings, SessionManager};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AppSettings {
    /// Seconds without output before a RUNNING session is shown as IDLE (inferred).
    pub idle_after_secs: u64,
    /// Store a masked 16 KB output tail per session in SQLite (off by default).
    pub persist_output_tail: bool,
    /// Event retention in days.
    pub retention_days: i64,
    #[serde(default)]
    pub notifications: NotificationSettings,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            idle_after_secs: 10,
            persist_output_tail: false,
            retention_days: 30,
            notifications: NotificationSettings::default(),
        }
    }
}

impl AppSettings {
    pub fn validated(mut self) -> Self {
        self.idle_after_secs = self.idle_after_secs.clamp(2, 3600);
        self.retention_days = self.retention_days.clamp(1, 3650);
        self.notifications = self.notifications.validated();
        self
    }
}

pub struct AppCore {
    pub host_id: String,
    pub bus: EventBus,
    pub storage: Arc<StorageManager>,
    pub sessions: SessionManager,
    pub resources: Arc<ResourceMonitor>,
    pub workspace: WorkspaceManager,
    pub notifier: Arc<NotificationManager>,
    pub orchestrator: Arc<crate::orchestrator::Orchestrator>,
    pub support: Arc<crate::support::Support>,
    /// Phone connection (listener started by the supervisor).
    pub remote: Arc<crate::remote::Remote>,
}

pub fn default_host_id() -> String {
    let os = if cfg!(windows) {
        "windows"
    } else if cfg!(target_os = "macos") {
        "macos"
    } else {
        "linux"
    };
    match ResourceMonitor::host_name() {
        Some(h) => format!("{os}-{}", h.to_lowercase()),
        None => format!("{os}-local"),
    }
}

impl AppCore {
    /// `db_path = None` uses an in-memory database (tests).
    pub fn new(db_path: Option<&Path>) -> Result<Self, String> {
        let storage = Arc::new(
            match db_path {
                Some(p) => StorageManager::open(p),
                None => StorageManager::open_in_memory(),
            }
            .map_err(|e| e.to_string())?,
        );
        let settings = Self::load_settings_from(&storage);
        let _ = storage.prune_events(settings.retention_days);
        if let Ok(orphans) = storage.mark_orphans_disconnected() {
            if !orphans.is_empty() {
                eprintln!(
                    "[agentdock] {} session(s) from a previous run marked DISCONNECTED",
                    orphans.len()
                );
            }
        }
        let host_id = default_host_id();
        let bus = EventBus::default();
        let sessions = SessionManager::new(
            &host_id,
            bus.clone(),
            storage.clone(),
            ProcessManager::native(),
            CoreSettings {
                idle_after: Duration::from_secs(settings.idle_after_secs),
                persist_output_tail: settings.persist_output_tail,
                ..CoreSettings::default()
            },
        );
        let notifier = Arc::new(NotificationManager::new(
            storage.clone(),
            bus.clone(),
            settings.notifications.clone(),
        ));
        sessions.set_notifier(notifier.clone());
        // Observed sessions (e.g. Claude Code) are attached to the registered
        // project whose folder contains their working directory.
        let resolver_storage = storage.clone();
        // Worktrees of a registered Git project count as part of that project.
        sessions.set_project_resolver(Box::new(move |cwd: &str| {
            let norm = |p: &str| p.replace('\\', "/").trim_end_matches('/').to_lowercase();
            let c = norm(cwd);
            let projects = resolver_storage.list_projects().ok()?;
            // Plain string match first (also for paths of other hosts, e.g. WSL), then
            // the same with symlinks / Windows 8.3 short names resolved.
            let inside = |root: &str| {
                let pp = norm(root);
                c == pp
                    || c.starts_with(&format!("{pp}/"))
                    || crate::workspace::git::path_within(cwd, root)
            };
            if let Some(p) = projects
                .iter()
                .filter(|p| inside(&p.path))
                .max_by_key(|p| p.path.len())
            {
                return Some(p.id.clone());
            }
            projects
                .iter()
                .filter(|p| crate::workspace::is_host_path(&p.path) && Path::new(&p.path).is_dir())
                .find(|p| {
                    crate::workspace::git::list_worktrees(Path::new(&p.path), false)
                        .map(|l| l.iter().any(|w| inside(&w.path)))
                        .unwrap_or(false)
                })
                .map(|p| p.id.clone())
        }));
        let orchestrator = Arc::new(crate::orchestrator::Orchestrator::new(
            storage.clone(),
            sessions.clone(),
            bus.clone(),
        ));
        let support = Arc::new(crate::support::Support::new(
            storage.clone(),
            sessions.clone(),
            orchestrator.clone(),
            bus.clone(),
        ));
        let remote = Arc::new(crate::remote::Remote::new(
            storage.clone(),
            sessions.clone(),
            orchestrator.clone(),
            bus.clone(),
            host_id.clone(),
        ));
        Ok(Self {
            host_id,
            bus,
            notifier,
            orchestrator,
            support,
            remote,
            workspace: WorkspaceManager::new(storage.clone()),
            storage,
            sessions,
            resources: Arc::new(ResourceMonitor::new()),
        })
    }

    fn load_settings_from(storage: &StorageManager) -> AppSettings {
        storage
            .get_setting("app")
            .ok()
            .flatten()
            .and_then(|s| serde_json::from_str::<AppSettings>(&s).ok())
            .unwrap_or_default()
            .validated()
    }

    pub fn settings(&self) -> AppSettings {
        Self::load_settings_from(&self.storage)
    }

    pub fn save_settings(&self, s: AppSettings) -> Result<AppSettings, String> {
        let s = s.validated();
        self.storage
            .set_setting(
                "app",
                &serde_json::to_string(&s).map_err(|e| e.to_string())?,
            )
            .map_err(|e| e.to_string())?;
        self.sessions.update_settings(|c| {
            c.idle_after = Duration::from_secs(s.idle_after_secs);
            c.persist_output_tail = s.persist_output_tail;
        });
        self.notifier.set_settings(s.notifications.clone());
        Ok(s)
    }

    /// Sample resources every `interval` on a dedicated thread and publish them.
    /// Threshold warnings become `resource.warning` events, at most once per minute.
    pub fn start_resource_loop(self: &Arc<Self>, interval: Duration) {
        let core = Arc::downgrade(self);
        std::thread::Builder::new()
            .name("agentdock-resource-monitor".into())
            .spawn(move || {
                let mut last_warning: Option<Instant> = None;
                loop {
                    std::thread::sleep(interval);
                    let Some(core) = core.upgrade() else { break };
                    let sample = core.resources.sample(&core.sessions.live_pids());
                    for u in &sample.sessions {
                        core.sessions.observe_ai(
                            &u.session_id,
                            u.ai_process
                                .as_ref()
                                .map(|a| (a.runtime.as_str(), a.pid, a.name.as_str())),
                            u.wsl,
                        );
                    }
                    if !sample.warnings.is_empty() && last_warning.is_none_or(|t| t.elapsed() > Duration::from_secs(60)) {
                        last_warning = Some(Instant::now());
                        core.sessions.dispatch(AgentDockEvent::new(
                            &core.host_id,
                            None,
                            "system",
                            sources::RESOURCE_MONITOR,
                            types::RESOURCE_WARNING,
                            Confidence::Observed,
                            json!({"warnings": sample.warnings, "cpu_percent": sample.cpu_percent, "memory_used_bytes": sample.memory_used_bytes, "memory_total_bytes": sample.memory_total_bytes}),
                        ));
                    }
                    core.bus.publish(BusMessage::Resource(sample));
                }
            })
            .expect("spawn resource thread");
    }
}
