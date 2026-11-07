//! Remote (phone) connection documents (DB v6 tables + `settings['remote']`).

use serde::{Deserialize, Serialize};

pub const API_VERSION: u32 = 1;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct RemoteConfig {
    pub enabled: bool,
    /// Listen address: 0.0.0.0 (LAN / private network) or 127.0.0.1 (this computer only).
    pub bind_host: String,
    pub port: u16,
    /// Extra addresses put into the pairing QR (e.g. a Tailscale IP or a DNS
    /// name that reaches this computer). Detected LAN addresses are added.
    pub advertise_hosts: Vec<String>,
    /// Pairing code lifetime.
    pub pairing_ttl_secs: u64,
    /// Requests per device per minute (reads / writes).
    pub reads_per_minute: u32,
    pub writes_per_minute: u32,
    /// Audit entries older than this are removed (0: kept).
    pub audit_retention_days: u32,
}

impl Default for RemoteConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            bind_host: "0.0.0.0".into(),
            port: 47821,
            advertise_hosts: vec![],
            pairing_ttl_secs: 300,
            reads_per_minute: 240,
            writes_per_minute: 30,
            audit_retention_days: 90,
        }
    }
}

impl RemoteConfig {
    pub fn validated(mut self) -> Result<Self, String> {
        self.bind_host = self.bind_host.trim().to_string();
        if self.bind_host.parse::<std::net::IpAddr>().is_err() {
            return Err(format!("수신 주소가 IP가 아닙니다: {}", self.bind_host));
        }
        if self.port < 1024 {
            return Err("포트는 1024 이상이어야 합니다".into());
        }
        self.advertise_hosts = self
            .advertise_hosts
            .iter()
            .map(|h| h.trim().to_string())
            .filter(|h| {
                !h.is_empty()
                    && h.len() <= 253
                    && h.chars()
                        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | ':'))
            })
            .take(8)
            .collect();
        self.pairing_ttl_secs = self.pairing_ttl_secs.clamp(60, 1800);
        self.reads_per_minute = self.reads_per_minute.clamp(30, 2000);
        self.writes_per_minute = self.writes_per_minute.clamp(5, 300);
        self.audit_retention_days = self.audit_retention_days.min(3650);
        Ok(self)
    }
}

/// read: status, projects, logs | operate: + goals, tasks, stop/retry, answers.
pub const PERMISSIONS: [&str; 2] = ["read", "operate"];

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(default)]
pub struct Device {
    pub id: String,
    pub name: String,
    pub platform: String,
    pub permission: String,
    /// all | selected
    pub project_scope: String,
    pub project_ids: Vec<String>,
    /// SHA-256 (hex) of the device secret. The secret itself is never stored.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub token_hash: String,
    pub created_at: String,
    pub last_seen_at: Option<String>,
    pub last_ip: Option<String>,
    pub revoked_at: Option<String>,
}

impl Device {
    pub fn allows(&self, project_id: &str) -> bool {
        self.project_scope == "all" || self.project_ids.iter().any(|p| p == project_id)
    }

    pub fn can_operate(&self) -> bool {
        self.permission == "operate"
    }
}

/// A pending pairing (memory only: a restart invalidates every code).
#[derive(Debug, Clone, Serialize)]
pub struct Pairing {
    pub code: String,
    pub permission: String,
    pub project_scope: String,
    pub project_ids: Vec<String>,
    pub created_at: String,
    pub expires_at: String,
    #[serde(skip)]
    pub expires: std::time::Instant,
    pub failed_attempts: u32,
}

pub mod req_status {
    /// Accepted, effect not finished (or the process died meanwhile).
    pub const ACCEPTED: &str = "accepted";
    pub const COMPLETED: &str = "completed";
    pub const REJECTED: &str = "rejected";
    /// Accepted before a restart; whether it took effect is not known: never re-run.
    pub const UNKNOWN: &str = "unknown";
}

/// One remote write request (idempotency record).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(default)]
pub struct RemoteRequest {
    /// `<device>:<request id>`
    pub id: String,
    pub device_id: String,
    pub request_id: String,
    pub action: String,
    pub target: String,
    pub project_id: Option<String>,
    /// SHA-256 of action + target + canonical body: same id, other content → conflict.
    pub body_hash: String,
    pub status: String,
    pub http_status: u16,
    pub error_code: Option<String>,
    pub message: String,
    pub result: serde_json::Value,
    pub created_at: String,
    pub finished_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(default)]
pub struct AuditEntry {
    pub id: String,
    pub at: String,
    pub device_id: Option<String>,
    pub device_name: Option<String>,
    pub ip: Option<String>,
    /// pair | pair_failed | revoke | device_update | write action names | auth_failed
    pub action: String,
    pub target: String,
    pub request_id: Option<String>,
    /// ok | rejected | error
    pub outcome: String,
    /// Short reason. Never a secret, a token or a message body.
    pub detail: String,
}
