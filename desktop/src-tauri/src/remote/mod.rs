//! Phone connection: an authenticated remote layer in front of the existing
//! Supervisor / orchestrator, for the AgentDock mobile client.
//!
//! * Separate from the local RPC: its own listener (HTTPS, self-signed
//!   certificate pinned by fingerprint from the pairing QR), its own per-device
//!   credentials. The supervisor's management token and RPC port are never
//!   exposed, copied into a QR or given to a phone.
//! * Pairing: the computer owner creates a short-lived one-time code (QR);
//!   the phone exchanges it for a device id + secret (only the SHA-256 of the
//!   secret is stored). Devices can be read-only or operate, all projects or
//!   selected ones; revoking takes effect on the next request (every request
//!   re-reads the device).
//! * Reads: status / project snapshots with a feed cursor, a long-poll change
//!   feed (`feed`), masked and bounded run logs.
//! * Writes go through the orchestrator commands only (goal → manager inbox,
//!   start / approve / cancel / retry a task, answer a question, stop the
//!   manager). Each carries a client request id: the same id with the same
//!   content returns the stored result, with other content is refused; the
//!   record is written (`accepted`) before the effect, and an `accepted` record
//!   found after a restart becomes `unknown` — never re-run. Cancel / retry
//!   require the run id the client saw (state version).
//! * No shell, no database access, no Git writes, no session input; observed
//!   sessions are not controllable at all.
//! * Turning remote off stops the listener and its connections; local work
//!   continues. Audit entries never contain secrets or message bodies.

pub mod feed;
pub mod http;
pub mod model;
pub mod tls;

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

use serde::Serialize;
use serde_json::{json, Value};

use crate::core::event::now_rfc3339;
use crate::core::event_bus::EventBus;
use crate::core::session::SessionManager;
use crate::orchestrator::model::{run_status, task_status, Placement, Run, Task};
use crate::orchestrator::{Orchestrator, TaskInput};
use crate::security::{mask_json, mask_secrets, strip_ansi};
use crate::storage::StorageManager;
use model::*;

/// An API answer: HTTP status + JSON body.
#[derive(Debug, Clone)]
pub struct Resp {
    pub status: u16,
    pub body: Value,
}

pub fn ok(data: Value) -> Resp {
    Resp {
        status: 200,
        body: json!({"api_version": API_VERSION, "data": data}),
    }
}

pub fn err(status: u16, code: &str, message: impl Into<String>) -> Resp {
    Resp {
        status,
        body: json!({"api_version": API_VERSION, "error": {"code": code, "message": message.into()}}),
    }
}

struct Bucket {
    tokens: f64,
    at: Instant,
}

/// Running listener.
struct Server {
    stop: tokio::sync::watch::Sender<bool>,
    addr: std::net::SocketAddr,
    started_at: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct RemoteStatus {
    pub running: bool,
    pub listening: Option<String>,
    pub started_at: Option<String>,
    pub error: Option<String>,
    pub fingerprint: Option<String>,
    /// Addresses put into the pairing QR.
    pub hosts: Vec<String>,
    pub pending_pairings: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct RemoteState {
    pub config: RemoteConfig,
    pub status: RemoteStatus,
    pub devices: Vec<Device>,
    pub audit: Vec<AuditEntry>,
}

#[derive(Debug, Clone, Serialize)]
pub struct PairingView {
    pub code: String,
    pub expires_at: String,
    pub permission: String,
    pub project_scope: String,
    pub project_ids: Vec<String>,
    pub hosts: Vec<String>,
    pub port: u16,
    pub fingerprint: String,
    /// What the QR encodes (JSON).
    pub payload: String,
    pub qr_svg: String,
}

/// Authenticated caller.
#[derive(Debug, Clone)]
pub struct Caller {
    pub device: Device,
    pub ip: String,
}

pub struct Remote {
    storage: Arc<StorageManager>,
    sessions: SessionManager,
    orch: Arc<Orchestrator>,
    bus: EventBus,
    host_id: String,
    pub feed: Arc<feed::Feed>,
    data_dir: RwLock<Option<PathBuf>>,
    rt: Mutex<Option<tokio::runtime::Handle>>,
    server: Mutex<Option<Server>>,
    last_error: Mutex<Option<String>>,
    fingerprint: Mutex<Option<String>>,
    pairings: Mutex<HashMap<String, Pairing>>,
    buckets: Mutex<HashMap<String, Bucket>>,
    inflight: Mutex<HashSet<String>>,
    last_prune: Mutex<Option<Instant>>,
}

const CODE_ALPHABET: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";

fn random_hex(n_uuid: usize) -> String {
    (0..n_uuid)
        .map(|_| uuid::Uuid::new_v4().simple().to_string())
        .collect()
}

fn pairing_code() -> String {
    let b = uuid::Uuid::new_v4();
    let s: String = b.as_bytes()[..8]
        .iter()
        .map(|x| CODE_ALPHABET[(*x as usize) % CODE_ALPHABET.len()] as char)
        .collect();
    format!("{}-{}", &s[..4], &s[4..])
}

fn norm_code(c: &str) -> String {
    c.chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_uppercase())
        .collect()
}

fn ct_eq(a: &str, b: &str) -> bool {
    a.len() == b.len()
        && a.bytes()
            .zip(b.bytes())
            .fold(0u8, |acc, (x, y)| acc | (x ^ y))
            == 0
}

fn clip(s: &str, max: usize) -> String {
    let t: String = s.chars().take(max).collect();
    if t.len() < s.len() {
        format!("{t}…")
    } else {
        t
    }
}

fn s(v: &Value, k: &str) -> Option<String> {
    v.get(k)
        .and_then(Value::as_str)
        .map(|x| x.trim().to_string())
        .filter(|x| !x.is_empty())
}

/// Request ids: 8–100 characters of [A-Za-z0-9_-] (a UUID works).
fn valid_request_id(r: &str) -> bool {
    (8..=100).contains(&r.len())
        && r.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

fn primary_ip() -> Option<String> {
    let sock = std::net::UdpSocket::bind("0.0.0.0:0").ok()?;
    // UDP connect sends nothing; it only selects the outgoing interface.
    sock.connect("8.8.8.8:80").ok()?;
    let ip = sock.local_addr().ok()?.ip();
    (!ip.is_loopback() && !ip.is_unspecified()).then(|| ip.to_string())
}

impl Remote {
    pub fn new(
        storage: Arc<StorageManager>,
        sessions: SessionManager,
        orch: Arc<Orchestrator>,
        bus: EventBus,
        host_id: String,
    ) -> Self {
        Self {
            storage,
            sessions,
            orch,
            bus,
            host_id,
            feed: Arc::new(feed::Feed::new()),
            data_dir: RwLock::new(None),
            rt: Mutex::new(None),
            server: Mutex::new(None),
            last_error: Mutex::new(None),
            fingerprint: Mutex::new(None),
            pairings: Mutex::new(HashMap::new()),
            buckets: Mutex::new(HashMap::new()),
            inflight: Mutex::new(HashSet::new()),
            last_prune: Mutex::new(None),
        }
    }

    // ------------------------------------------------------------ lifecycle

    /// Called by the supervisor inside its tokio runtime.
    pub fn start(self: &Arc<Self>, data_dir: PathBuf) {
        *self.data_dir.write().unwrap() = Some(data_dir);
        *self.rt.lock().unwrap() = tokio::runtime::Handle::try_current().ok();
        if let Some(rt) = self.rt.lock().unwrap().clone() {
            rt.spawn(self.feed.clone().follow(self.bus.clone()));
        }
        // Requests accepted before a crash / restart: their effect is unknown.
        for mut r in self.list::<RemoteRequest>("remote_requests") {
            if r.status == req_status::ACCEPTED {
                r.status = req_status::UNKNOWN.into();
                r.message = "Supervisor 재시작 전에 접수된 요청 — 실행 여부를 확인할 수 없어 다시 실행하지 않습니다. 작업 상태를 조회하세요".into();
                r.finished_at = Some(now_rfc3339());
                self.save("remote_requests", &r.id.clone(), &r.device_id.clone(), &r);
            }
        }
        self.apply();
    }

    /// The listener keeps the supervisor alive (a phone must be able to connect).
    pub fn is_running(&self) -> bool {
        self.server.lock().unwrap().is_some()
    }

    pub fn config(&self) -> RemoteConfig {
        self.storage
            .get_setting("remote")
            .ok()
            .flatten()
            .and_then(|s| serde_json::from_str::<RemoteConfig>(&s).ok())
            .and_then(|c| c.validated().ok())
            .unwrap_or_default()
    }

    pub fn set_config(self: &Arc<Self>, cfg: RemoteConfig) -> Result<RemoteState, String> {
        let cfg = cfg.validated()?;
        self.storage
            .set_setting(
                "remote",
                &serde_json::to_string(&cfg).map_err(|e| e.to_string())?,
            )
            .map_err(|e| e.to_string())?;
        self.audit(
            None,
            None,
            "config",
            if cfg.enabled { "on" } else { "off" },
            None,
            "ok",
            &format!("{}:{}", cfg.bind_host, cfg.port),
        );
        // Address / port change: restart the listener.
        self.announce_offline(if cfg.enabled { "restart" } else { "remote_off" });
        self.stop_server();
        self.apply();
        self.state()
    }

    /// Supervisor exit: tell waiting phones, then close the listener
    /// (settings unchanged).
    pub fn shutdown(&self) {
        self.announce_offline("shutdown");
        self.stop_server();
    }

    /// An explicit "going offline" notice on the feed (long polls return it),
    /// so a phone can tell a computer that shut down / turned remote off from
    /// a network loss (no answer at all). Waits briefly for delivery.
    fn announce_offline(&self, why: &str) {
        if !self.is_running() {
            return;
        }
        self.feed.push("offline", None, None, Some(why.to_string()));
        std::thread::sleep(Duration::from_millis(300));
    }

    fn stop_server(&self) {
        if let Some(s) = self.server.lock().unwrap().take() {
            let _ = s.stop.send(true);
        }
        self.pairings.lock().unwrap().clear();
    }

    /// Start or stop the listener to match the settings.
    pub fn apply(self: &Arc<Self>) {
        let cfg = self.config();
        if !cfg.enabled {
            self.stop_server();
            *self.last_error.lock().unwrap() = None;
            return;
        }
        if self.is_running() {
            return;
        }
        let res = (|| -> Result<Server, String> {
            let rt = self
                .rt
                .lock()
                .unwrap()
                .clone()
                .ok_or("Supervisor 실행 환경이 없습니다")?;
            let dir = self
                .data_dir
                .read()
                .unwrap()
                .clone()
                .ok_or("데이터 폴더가 없습니다")?
                .join("remote");
            let id = tls::load_or_create(&dir)?;
            let tls_cfg = tls::server_config(&id)?;
            *self.fingerprint.lock().unwrap() = Some(id.fingerprint.clone());
            let std_listener = std::net::TcpListener::bind((cfg.bind_host.as_str(), cfg.port))
                .map_err(|e| {
                    format!("{}:{}에서 수신할 수 없습니다: {e}", cfg.bind_host, cfg.port)
                })?;
            std_listener
                .set_nonblocking(true)
                .map_err(|e| e.to_string())?;
            let addr = std_listener.local_addr().map_err(|e| e.to_string())?;
            let (tx, rx) = tokio::sync::watch::channel(false);
            let me = self.clone();
            let _guard = rt.enter();
            let listener =
                tokio::net::TcpListener::from_std(std_listener).map_err(|e| e.to_string())?;
            rt.spawn(http::serve(listener, tls_cfg, me, rx));
            Ok(Server {
                stop: tx,
                addr,
                started_at: now_rfc3339(),
            })
        })();
        match res {
            Ok(s) => {
                *self.server.lock().unwrap() = Some(s);
                *self.last_error.lock().unwrap() = None;
            }
            Err(e) => {
                eprintln!("[agentdock] remote: {e}");
                *self.last_error.lock().unwrap() = Some(e);
            }
        }
    }

    fn hosts(&self, cfg: &RemoteConfig) -> Vec<String> {
        let mut out = vec![];
        let ip: std::net::IpAddr = cfg
            .bind_host
            .parse()
            .unwrap_or(std::net::IpAddr::from([0, 0, 0, 0]));
        if ip.is_unspecified() {
            if let Some(p) = primary_ip() {
                out.push(p);
            }
        } else {
            out.push(cfg.bind_host.clone());
        }
        for h in &cfg.advertise_hosts {
            if !out.contains(h) {
                out.push(h.clone());
            }
        }
        out
    }

    // ------------------------------------------------------------ persistence

    fn list<T: serde::de::DeserializeOwned>(&self, table: &str) -> Vec<T> {
        self.storage
            .list_docs(table, None)
            .unwrap_or_default()
            .into_iter()
            .filter_map(|d| serde_json::from_str(&d).ok())
            .collect()
    }

    fn load<T: serde::de::DeserializeOwned>(&self, table: &str, id: &str) -> Option<T> {
        self.storage
            .get_doc(table, id)
            .ok()
            .flatten()
            .and_then(|d| serde_json::from_str(&d).ok())
    }

    fn save<T: Serialize>(&self, table: &str, id: &str, key: &str, v: &T) {
        if let Ok(d) = serde_json::to_string(v) {
            let _ = self.storage.put_doc(table, id, key, &d);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn audit(
        &self,
        device: Option<&Device>,
        ip: Option<&str>,
        action: &str,
        target: &str,
        request_id: Option<&str>,
        outcome: &str,
        detail: &str,
    ) {
        let e = AuditEntry {
            id: uuid::Uuid::new_v4().to_string(),
            at: now_rfc3339(),
            device_id: device.map(|d| d.id.clone()),
            device_name: device.map(|d| d.name.clone()),
            ip: ip.map(str::to_string),
            action: action.into(),
            target: clip(target, 120),
            request_id: request_id.map(str::to_string),
            outcome: outcome.into(),
            detail: clip(&mask_secrets(detail), 300),
        };
        let key = e.device_id.clone().unwrap_or_default();
        self.save("remote_audit", &e.id.clone(), &key, &e);
    }

    fn prune(&self) {
        let mut last = self.last_prune.lock().unwrap();
        if last.is_some_and(|t| t.elapsed() < Duration::from_secs(3600)) {
            return;
        }
        *last = Some(Instant::now());
        let days = self.config().audit_retention_days;
        if days > 0 {
            let before = (chrono::Local::now() - chrono::Duration::days(days as i64))
                .to_rfc3339_opts(chrono::SecondsFormat::Micros, false);
            let _ = self.storage.delete_docs_before("remote_audit", &before);
            let _ = self.storage.delete_docs_before("remote_requests", &before);
        }
    }

    // ------------------------------------------------------------ desktop (owner) side

    pub fn state(&self) -> Result<RemoteState, String> {
        let cfg = self.config();
        let server = self.server.lock().unwrap();
        let now = Instant::now();
        let pending = self
            .pairings
            .lock()
            .unwrap()
            .values()
            .filter(|p| p.expires > now)
            .count();
        let mut devices: Vec<Device> = self.list("remote_devices");
        devices.sort_by(|a, b| b.created_at.cmp(&a.created_at));
        for d in devices.iter_mut() {
            d.token_hash.clear();
        }
        let audit = self
            .storage
            .recent_docs("remote_audit", 100)
            .map_err(|e| e.to_string())?
            .into_iter()
            .filter_map(|d| serde_json::from_str(&d).ok())
            .collect();
        Ok(RemoteState {
            status: RemoteStatus {
                running: server.is_some(),
                listening: server.as_ref().map(|s| s.addr.to_string()),
                started_at: server.as_ref().map(|s| s.started_at.clone()),
                error: self.last_error.lock().unwrap().clone(),
                fingerprint: self.fingerprint.lock().unwrap().clone(),
                hosts: self.hosts(&cfg),
                pending_pairings: pending,
            },
            config: cfg,
            devices,
            audit,
        })
    }

    fn check_scope(permission: &str, scope: &str, projects: &[String]) -> Result<(), String> {
        if !PERMISSIONS.contains(&permission) {
            return Err(format!("권한은 read 또는 operate입니다: {permission}"));
        }
        if !["all", "selected"].contains(&scope) {
            return Err(format!("범위는 all 또는 selected입니다: {scope}"));
        }
        if scope == "selected" && projects.is_empty() {
            return Err("선택한 프로젝트가 없습니다".into());
        }
        Ok(())
    }

    /// New one-time pairing code (QR). Only while the listener runs.
    pub fn pair_start(
        &self,
        permission: &str,
        project_scope: &str,
        project_ids: Vec<String>,
    ) -> Result<PairingView, String> {
        Self::check_scope(permission, project_scope, &project_ids)?;
        let cfg = self.config();
        let addr = self
            .server
            .lock()
            .unwrap()
            .as_ref()
            .map(|s| s.addr)
            .ok_or("원격 연결이 켜져 있지 않습니다 — 먼저 켜세요")?;
        let fp = self
            .fingerprint
            .lock()
            .unwrap()
            .clone()
            .ok_or("인증서가 없습니다")?;
        let code = pairing_code();
        let now = chrono::Local::now();
        let expires_at = (now + chrono::Duration::seconds(cfg.pairing_ttl_secs as i64))
            .to_rfc3339_opts(chrono::SecondsFormat::Secs, false);
        let hosts = self.hosts(&cfg);
        let payload = json!({
            "app": "agentdock",
            "v": API_VERSION,
            "hosts": hosts,
            "port": addr.port(),
            "fp": fp,
            "code": code,
            "exp": expires_at,
        })
        .to_string();
        let qr_svg = qrcode::QrCode::new(payload.as_bytes())
            .map(|q| {
                q.render::<qrcode::render::svg::Color>()
                    .min_dimensions(240, 240)
                    .build()
            })
            .map_err(|e| format!("QR을 만들 수 없습니다: {e}"))?;
        let mut pairings = self.pairings.lock().unwrap();
        let t = Instant::now();
        pairings.retain(|_, p| p.expires > t);
        pairings.insert(
            norm_code(&code),
            Pairing {
                code: code.clone(),
                permission: permission.into(),
                project_scope: project_scope.into(),
                project_ids: project_ids.clone(),
                created_at: now_rfc3339(),
                expires_at: expires_at.clone(),
                expires: t + Duration::from_secs(cfg.pairing_ttl_secs),
                failed_attempts: 0,
            },
        );
        drop(pairings);
        self.audit(
            None,
            None,
            "pair_start",
            &code[..4],
            None,
            "ok",
            &format!("{permission}/{project_scope}"),
        );
        Ok(PairingView {
            code,
            expires_at,
            permission: permission.into(),
            project_scope: project_scope.into(),
            project_ids,
            hosts,
            port: addr.port(),
            fingerprint: fp,
            payload,
            qr_svg,
        })
    }

    pub fn pair_cancel(&self, code: &str) -> bool {
        self.pairings
            .lock()
            .unwrap()
            .remove(&norm_code(code))
            .is_some()
    }

    pub fn revoke(&self, id: &str) -> Result<Device, String> {
        let mut d: Device = self
            .load("remote_devices", id)
            .ok_or("기기를 찾을 수 없습니다")?;
        if d.revoked_at.is_none() {
            d.revoked_at = Some(now_rfc3339());
            self.save("remote_devices", &d.id.clone(), &d.id.clone(), &d);
            self.audit(Some(&d), None, "revoke", &d.name, None, "ok", "");
        }
        d.token_hash.clear();
        Ok(d)
    }

    pub fn update_device(
        &self,
        id: &str,
        name: Option<String>,
        permission: &str,
        project_scope: &str,
        project_ids: Vec<String>,
    ) -> Result<Device, String> {
        Self::check_scope(permission, project_scope, &project_ids)?;
        let mut d: Device = self
            .load("remote_devices", id)
            .ok_or("기기를 찾을 수 없습니다")?;
        if d.revoked_at.is_some() {
            return Err("취소된 기기입니다 — 다시 등록하세요".into());
        }
        if let Some(n) = name.map(|n| clip(n.trim(), 60)).filter(|n| !n.is_empty()) {
            d.name = n;
        }
        d.permission = permission.into();
        d.project_scope = project_scope.into();
        d.project_ids = project_ids;
        self.save("remote_devices", &d.id.clone(), &d.id.clone(), &d);
        self.audit(
            Some(&d),
            None,
            "device_update",
            &d.name,
            None,
            "ok",
            &format!("{permission}/{project_scope}"),
        );
        d.token_hash.clear();
        Ok(d)
    }

    // ------------------------------------------------------------ limits / auth

    /// Token bucket; false = over the limit.
    fn take(&self, key: &str, per_minute: u32) -> bool {
        let mut b = self.buckets.lock().unwrap();
        if b.len() > 10_000 {
            b.clear();
        }
        let now = Instant::now();
        let cap = per_minute as f64;
        let e = b.entry(key.to_string()).or_insert(Bucket {
            tokens: cap,
            at: now,
        });
        let refill = now.duration_since(e.at).as_secs_f64() * cap / 60.0;
        e.tokens = (e.tokens + refill).min(cap);
        e.at = now;
        if e.tokens >= 1.0 {
            e.tokens -= 1.0;
            true
        } else {
            false
        }
    }

    /// `Authorization: Bearer <device id>.<secret>`.
    pub fn authenticate(&self, header: Option<&str>, ip: &str) -> Result<Caller, Resp> {
        let tok = header
            .and_then(|h| h.strip_prefix("Bearer "))
            .map(str::trim)
            .ok_or_else(|| err(401, "unauthorized", "기기 인증이 필요합니다"))?;
        let (id, secret) = tok
            .split_once('.')
            .ok_or_else(|| err(401, "unauthorized", "인증 정보 형식이 올바르지 않습니다"))?;
        if id.len() > 64 || secret.len() > 128 {
            return Err(err(
                401,
                "unauthorized",
                "인증 정보 형식이 올바르지 않습니다",
            ));
        }
        let Some(mut d) = self.load::<Device>("remote_devices", id) else {
            return Err(err(401, "unauthorized", "등록되지 않은 기기입니다"));
        };
        if !ct_eq(&d.token_hash, &tls::sha256_hex(secret.as_bytes())) {
            if self.take(&format!("authfail:{ip}"), 10) {
                self.audit(
                    Some(&d),
                    Some(ip),
                    "auth_failed",
                    id,
                    None,
                    "rejected",
                    "잘못된 기기 비밀값",
                );
            }
            return Err(err(401, "unauthorized", "기기 인증에 실패했습니다"));
        }
        if d.revoked_at.is_some() {
            return Err(err(
                401,
                "device_revoked",
                "이 기기의 연결 권한이 취소되었습니다 — 컴퓨터에서 다시 등록하세요",
            ));
        }
        let stale = d
            .last_seen_at
            .as_deref()
            .and_then(|t| chrono::DateTime::parse_from_rfc3339(t).ok())
            .is_none_or(|t| (chrono::Local::now().fixed_offset() - t).num_seconds() > 30);
        if stale || d.last_ip.as_deref() != Some(ip) {
            d.last_seen_at = Some(now_rfc3339());
            d.last_ip = Some(ip.to_string());
            self.save("remote_devices", &d.id.clone(), &d.id.clone(), &d);
        }
        Ok(Caller {
            device: d,
            ip: ip.to_string(),
        })
    }

    pub fn rate(&self, c: &Caller, write: bool) -> Result<(), Resp> {
        let cfg = self.config();
        let (k, n) = if write {
            (format!("w:{}", c.device.id), cfg.writes_per_minute)
        } else {
            (format!("r:{}", c.device.id), cfg.reads_per_minute)
        };
        if self.take(&k, n) {
            Ok(())
        } else {
            Err(err(
                429,
                "rate_limited",
                "요청이 너무 많습니다 — 잠시 후 다시 시도하세요",
            ))
        }
    }

    // ------------------------------------------------------------ pairing (phone side)

    pub fn pair(&self, body: &Value, ip: &str) -> Resp {
        if !self.take(&format!("pair:{ip}"), 10) {
            return err(429, "rate_limited", "등록 시도가 너무 많습니다");
        }
        let code = norm_code(&s(body, "code").unwrap_or_default());
        let name = clip(
            &s(body, "device_name").unwrap_or_else(|| "핸드폰".into()),
            60,
        );
        let platform = clip(&s(body, "platform").unwrap_or_default(), 30);
        let mut pairings = self.pairings.lock().unwrap();
        let now = Instant::now();
        pairings.retain(|_, p| p.expires > now);
        let Some(p) = pairings.remove(&code) else {
            // Wrong code: count against every pending code (guessing).
            let mut burned = vec![];
            for (k, p) in pairings.iter_mut() {
                p.failed_attempts += 1;
                if p.failed_attempts >= 5 {
                    burned.push(k.clone());
                }
            }
            for k in burned {
                pairings.remove(&k);
            }
            drop(pairings);
            self.audit(
                None,
                Some(ip),
                "pair_failed",
                "",
                None,
                "rejected",
                "잘못되었거나 만료된 코드",
            );
            return err(
                403,
                "pairing_invalid",
                "등록 코드가 잘못되었거나 만료되었습니다 — 컴퓨터에서 새 코드를 만드세요",
            );
        };
        drop(pairings);
        let secret = random_hex(2);
        let d = Device {
            id: uuid::Uuid::new_v4().simple().to_string(),
            name,
            platform,
            permission: p.permission.clone(),
            project_scope: p.project_scope.clone(),
            project_ids: p.project_ids.clone(),
            token_hash: tls::sha256_hex(secret.as_bytes()),
            created_at: now_rfc3339(),
            last_seen_at: Some(now_rfc3339()),
            last_ip: Some(ip.to_string()),
            revoked_at: None,
        };
        self.save("remote_devices", &d.id.clone(), &d.id.clone(), &d);
        self.audit(
            Some(&d),
            Some(ip),
            "pair",
            &d.name,
            None,
            "ok",
            &format!("{}/{}", d.permission, d.project_scope),
        );
        Resp {
            status: 201,
            body: json!({"api_version": API_VERSION, "data": {
                "device_id": d.id,
                // Shown once. Send as `Authorization: Bearer <token>`.
                "token": format!("{}.{}", d.id, secret),
                "permission": d.permission,
                "project_scope": d.project_scope,
                "project_ids": d.project_ids,
                "computer": {"host_id": self.host_id, "name": crate::core::resource::ResourceMonitor::host_name()},
            }}),
        }
    }

    // ------------------------------------------------------------ reads

    fn projects_for(&self, c: &Caller) -> Vec<crate::storage::Project> {
        self.storage
            .list_projects()
            .unwrap_or_default()
            .into_iter()
            .filter(|p| c.device.allows(&p.id))
            .collect()
    }

    fn project_in_scope(&self, c: &Caller, pid: &str) -> Result<crate::storage::Project, Resp> {
        if !c.device.allows(pid) {
            // Same answer as a missing project: no existence leak.
            return Err(err(404, "not_found", "프로젝트를 찾을 수 없습니다"));
        }
        self.orch
            .project(pid)
            .map_err(|_| err(404, "not_found", "프로젝트를 찾을 수 없습니다"))
    }

    fn task_in_scope(&self, c: &Caller, tid: &str) -> Result<Task, Resp> {
        let t = self
            .orch
            .task(tid)
            .map_err(|_| err(404, "not_found", "작업을 찾을 수 없습니다"))?;
        if !c.device.allows(&t.project_id) {
            return Err(err(404, "not_found", "작업을 찾을 수 없습니다"));
        }
        Ok(t)
    }

    fn run_in_scope(&self, c: &Caller, rid: &str) -> Result<Run, Resp> {
        let r = self
            .orch
            .run(rid)
            .map_err(|_| err(404, "not_found", "실행을 찾을 수 없습니다"))?;
        if !c.device.allows(&r.project_id) {
            return Err(err(404, "not_found", "실행을 찾을 수 없습니다"));
        }
        Ok(r)
    }

    fn run_view(r: &Run) -> Value {
        let res = r.result.as_ref();
        json!({
            "id": r.id,
            "kind": r.kind,
            "task_id": r.task_id,
            "placement_id": r.placement_id,
            "agent": r.snapshot.name,
            "runtime": r.snapshot.runtime,
            "attempt": r.attempt,
            "previous_run_id": r.previous_run_id,
            "trigger": r.trigger,
            "status": r.status,
            "status_reason": r.status_reason,
            "exit_code": r.exit_code,
            "session_id": r.session_id,
            "branch": r.branch,
            "created_at": r.created_at,
            "started_at": r.started_at,
            "ended_at": r.ended_at,
            "plan": r.plan,
            "questions": r.questions,
            "created_tasks": r.created_tasks,
            // AI claim and AgentDock-collected facts stay separate.
            "ai_report": res.filter(|x| x.reported).map(|x| json!({
                "outcome": x.outcome,
                "summary": clip(&mask_secrets(&x.summary), 4000),
                "artifacts": x.artifacts,
                "changed_files": x.changed_files,
                "verification": x.verification,
                "remaining_issues": x.remaining_issues,
            })),
            "collected": res.map(|x| json!({
                "exit_code": x.collected.exit_code,
                "session_state": x.collected.session_state,
                "runtime_error": x.collected.runtime_error,
                "changed_files": x.collected.changed_files,
                "commits": x.collected.commits,
                "tool_calls": x.collected.tool_calls,
                "tool_failures": x.collected.tool_failures,
                "commands": x.collected.commands,
                "final_text": x.collected.final_text.as_deref().map(|t| clip(&mask_secrets(t), 4000)),
            })),
        })
    }

    fn task_view(t: &Task) -> Value {
        json!({
            "id": t.id,
            "parent_task_id": t.parent_task_id,
            "depends_on": t.depends_on,
            "placement_id": t.placement_id,
            "title": t.title,
            "instructions": t.instructions,
            "acceptance": t.acceptance,
            "constraints": t.constraints,
            "status": t.status,
            "status_reason": t.status_reason,
            "created_by": t.created_by,
            "isolation": t.isolation,
            "branch": t.branch,
            "depth": t.depth,
            "attempts": t.attempts,
            "current_run_id": t.current_run_id,
            "created_at": t.created_at,
            "updated_at": t.updated_at,
            "started_at": t.started_at,
            "ended_at": t.ended_at,
            // State version for stop / retry: send it back as `expected_run_id`.
            "version": {"current_run_id": t.current_run_id, "updated_at": t.updated_at},
        })
    }

    fn placement_view(p: &Placement) -> Value {
        json!({
            "id": p.id, "role": p.role, "name": p.name, "role_description": p.role_description,
            "runtime": p.runtime, "model": p.model, "generic": p.generic, "retired": p.retired_at.is_some(),
        })
    }

    pub fn status(&self, c: &Caller) -> Resp {
        let cursor = self.feed.cursor();
        let projects: Vec<Value> = self
            .projects_for(c)
            .iter()
            .map(|p| {
                let tasks: Vec<Task> = self.orch.list("tasks", Some(&p.id)).unwrap_or_default();
                let runs: Vec<Run> = self.orch.list("runs", Some(&p.id)).unwrap_or_default();
                let mut by: std::collections::BTreeMap<String, u32> = Default::default();
                for t in &tasks {
                    *by.entry(t.status.clone()).or_default() += 1;
                }
                let manager = p
                    .config
                    .manager_placement_id
                    .as_deref()
                    .and_then(|m| self.orch.placement(m).ok());
                json!({
                    "id": p.id,
                    "name": p.name,
                    "description": p.config.description,
                    "manager": manager.map(|m| json!({"id": m.id, "name": m.name, "runtime": m.runtime})),
                    "manager_busy": runs.iter().any(|r| r.kind == "manager_turn" && run_status::is_active(&r.status)),
                    "manager_hold": p.config.manager_hold,
                    "tasks_by_status": by,
                    "active_runs": runs.iter().filter(|r| run_status::is_active(&r.status)).count(),
                    "open_questions": runs.iter().map(|r| r.questions.iter().filter(|q| q.answer.is_none()).count()).sum::<usize>(),
                    "needs_approval": tasks.iter().filter(|t| t.status == task_status::NEEDS_APPROVAL).count(),
                })
            })
            .collect();
        ok(json!({
            "computer": {
                "host_id": self.host_id,
                "name": crate::core::resource::ResourceMonitor::host_name(),
                "os": std::env::consts::OS,
                "app_version": env!("CARGO_PKG_VERSION"),
                "running_sessions": self.sessions.running_count(),
                "server_time": now_rfc3339(),
            },
            "device": {"id": c.device.id, "name": c.device.name, "permission": c.device.permission, "project_scope": c.device.project_scope},
            "projects": projects,
            "cursor": cursor,
        }))
    }

    /// `full`: every run (default: latest attempts, see `board_view`).
    pub fn project(&self, c: &Caller, pid: &str, full: bool) -> Resp {
        let p = match self.project_in_scope(c, pid) {
            Ok(p) => p,
            Err(r) => return r,
        };
        let cursor = self.feed.cursor();
        let b = match self.orch.board_view(&p.id, full) {
            Ok(b) => b,
            Err(e) => return err(500, "internal", e),
        };
        ok(json!({
            "project": {
                "id": p.id, "name": p.name, "description": p.config.description,
                "default_runtime": p.config.default_runtime,
                "manager_placement_id": p.config.manager_placement_id,
                "manager_hold": p.config.manager_hold,
                "policy": p.config.policy,
                "git_root": b.git_root,
            },
            "manager_busy": b.manager_busy,
            "placements": b.placements.iter().map(Self::placement_view).collect::<Vec<_>>(),
            "tasks": b.tasks.iter().map(Self::task_view).collect::<Vec<_>>(),
            "runs": b.runs.iter().map(Self::run_view).collect::<Vec<_>>(),
            "omitted_runs": b.omitted_runs,
            "inbox": b.inbox.iter().map(|d| json!({
                "id": d.id, "kind": d.kind, "task_id": d.task_id, "run_id": d.run_id,
                "text": clip(&d.text, 600), "from_user": d.from_user, "dead": d.dead,
                "created_at": d.created_at, "consumed_by": d.consumed_by, "consumed_at": d.consumed_at,
            })).collect::<Vec<_>>(),
            "cursor": cursor,
        }))
    }

    pub fn task(&self, c: &Caller, tid: &str) -> Resp {
        let t = match self.task_in_scope(c, tid) {
            Ok(t) => t,
            Err(r) => return r,
        };
        let runs: Vec<Run> = self
            .orch
            .list::<Run>("runs", Some(&t.project_id))
            .unwrap_or_default()
            .into_iter()
            .filter(|r| r.task_id.as_deref() == Some(tid))
            .collect();
        ok(json!({
            "project_id": t.project_id,
            "task": Self::task_view(&t),
            "runs": runs.iter().map(Self::run_view).collect::<Vec<_>>(),
            "cursor": self.feed.cursor(),
        }))
    }

    /// Events of a run's session (masked, ≤ 100, newest window; `before` pages
    /// back) and optionally the output tail (≤ 4000 characters).
    pub fn run_log(&self, c: &Caller, rid: &str, q: &HashMap<String, String>) -> Resp {
        let r = match self.run_in_scope(c, rid) {
            Ok(r) => r,
            Err(x) => return x,
        };
        let Some(sid) = r.session_id.clone() else {
            return ok(
                json!({"run_id": r.id, "available": false, "note": "실행 세션이 없습니다", "events": []}),
            );
        };
        let limit = q
            .get("limit")
            .and_then(|x| x.parse::<usize>().ok())
            .unwrap_or(50)
            .clamp(1, 100);
        let before = q.get("before").cloned();
        let all = self
            .storage
            .list_events(Some(&sid), None, 2000)
            .unwrap_or_default();
        let stored = all.len();
        let mut evs: Vec<_> = all
            .into_iter()
            .filter(|e| before.as_deref().is_none_or(|b| e.timestamp.as_str() < b))
            .take(limit)
            .collect();
        let more = evs.len() == limit;
        evs.reverse();
        let events: Vec<Value> = evs
            .into_iter()
            .map(|e| {
                let mut p = e.payload.clone();
                mask_json(&mut p);
                json!({"event_id": e.event_id, "type": e.event_type, "at": e.timestamp, "payload": p})
            })
            .collect();
        let tail = if q.get("tail").is_some_and(|v| v == "1" || v == "true") {
            Some(match self.sessions.output_text(&sid) {
                Some(t) => {
                    let plain = mask_secrets(&strip_ansi(&t));
                    let chars: Vec<char> = plain.chars().collect();
                    let start = chars.len().saturating_sub(4000);
                    json!({"available": true, "truncated": start > 0, "text": chars[start..].iter().collect::<String>()})
                }
                None => {
                    json!({"available": false, "note": "출력이 보존되지 않았습니다 (종료된 세션이며 '출력 보존' 설정이 꺼져 있음)"})
                }
            })
        } else {
            None
        };
        ok(json!({
            "run_id": r.id,
            "session_id": sid,
            "events": events,
            "stored_events": stored,
            "older_available": more,
            "retention": "이벤트는 설정한 보존 기간 동안만 남습니다",
            "output_tail": tail,
        }))
    }

    /// Feed items after `cursor` for this device (non-blocking part of the long poll).
    pub fn feed_since(&self, c: &Caller, cursor: Option<&str>) -> Option<Resp> {
        match self.feed.since(cursor) {
            feed::Since::Resync(now) => {
                Some(ok(json!({"cursor": now, "resync": true, "items": []})))
            }
            feed::Since::Items(items, now) => {
                let items: Vec<_> = items
                    .into_iter()
                    .filter(|i| i.project_id.as_deref().is_none_or(|p| c.device.allows(p)))
                    .collect();
                if items.is_empty() {
                    None
                } else {
                    Some(ok(json!({"cursor": now, "resync": false, "items": items})))
                }
            }
        }
    }

    pub fn request_status(&self, c: &Caller, request_id: &str) -> Resp {
        match self
            .load::<RemoteRequest>("remote_requests", &format!("{}:{request_id}", c.device.id))
        {
            Some(r) => Self::request_resp(&r),
            None => err(404, "not_found", "이 기기에서 받은 적 없는 요청 ID입니다"),
        }
    }

    pub fn device_alive(&self, id: &str) -> bool {
        self.load::<Device>("remote_devices", id)
            .is_some_and(|d| d.revoked_at.is_none())
    }

    // ------------------------------------------------------------ writes

    fn request_resp(r: &RemoteRequest) -> Resp {
        let view = json!({
            "request_id": r.request_id,
            "action": r.action,
            "target": r.target,
            "status": r.status,
            // Accepted ≠ executed ≠ goal reached: follow the task / run state.
            "accepted": r.status == req_status::COMPLETED,
            "result": r.result,
            "error": r.error_code.as_ref().map(|c| json!({"code": c, "message": r.message})),
            "message": r.message,
            "created_at": r.created_at,
            "finished_at": r.finished_at,
        });
        Resp {
            status: if r.status == req_status::UNKNOWN {
                202
            } else {
                r.http_status
            },
            body: json!({"api_version": API_VERSION, "data": view}),
        }
    }

    /// Idempotent execution of one write (see the module docs).
    pub fn write(
        &self,
        c: &Caller,
        action: &str,
        target: &str,
        project_id: Option<String>,
        body: &Value,
        f: impl FnOnce() -> Result<Value, Resp>,
    ) -> Resp {
        self.prune();
        if !c.device.can_operate() {
            return err(403, "forbidden", "이 기기는 조회 전용입니다");
        }
        let Some(request_id) = s(body, "request_id").filter(|r| valid_request_id(r)) else {
            return err(
                400,
                "bad_request",
                "request_id(8–100자, 영문·숫자·-·_)가 필요합니다",
            );
        };
        let mut canon = body.clone();
        if let Some(o) = canon.as_object_mut() {
            o.remove("request_id");
        }
        let hash = tls::sha256_hex(format!("{action}\n{target}\n{canon}").as_bytes());
        let key = format!("{}:{request_id}", c.device.id);
        let mut rec = RemoteRequest {
            id: key.clone(),
            device_id: c.device.id.clone(),
            request_id: request_id.clone(),
            action: action.into(),
            target: target.into(),
            project_id: project_id.clone(),
            body_hash: hash.clone(),
            status: req_status::ACCEPTED.into(),
            http_status: 202,
            created_at: now_rfc3339(),
            result: Value::Null,
            ..Default::default()
        };
        // Claim the request id atomically (exactly-once per device + id).
        let claimed = serde_json::to_string(&rec)
            .ok()
            .map(|d| {
                self.storage
                    .insert_doc_if_absent("remote_requests", &key, &c.device.id, &d)
                    .unwrap_or(false)
            })
            .unwrap_or(false);
        if !claimed {
            let Some(old) = self.load::<RemoteRequest>("remote_requests", &key) else {
                return err(500, "internal", "요청 기록을 읽을 수 없습니다");
            };
            if old.body_hash != hash {
                return err(
                    409,
                    "request_id_conflict",
                    "같은 request_id로 다른 요청을 보냈습니다 — 새 요청에는 새 ID를 쓰세요",
                );
            }
            if old.status == req_status::ACCEPTED && self.inflight.lock().unwrap().contains(&key) {
                return err(
                    409,
                    "request_in_progress",
                    "같은 요청을 처리하는 중입니다 — 잠시 후 요청 결과를 조회하세요",
                );
            }
            return Self::request_resp(&old);
        }
        self.inflight.lock().unwrap().insert(key.clone());
        let res = f();
        self.inflight.lock().unwrap().remove(&key);
        match res {
            Ok(v) => {
                rec.status = req_status::COMPLETED.into();
                rec.http_status = 200;
                rec.result = v;
                rec.message =
                    "접수되어 처리했습니다 — 실제 실행 결과는 작업·실행 상태로 확인하세요".into();
            }
            Err(e) => {
                rec.status = req_status::REJECTED.into();
                rec.http_status = e.status;
                rec.error_code = e.body["error"]["code"].as_str().map(str::to_string);
                rec.message = e.body["error"]["message"]
                    .as_str()
                    .unwrap_or("")
                    .to_string();
            }
        }
        rec.finished_at = Some(now_rfc3339());
        self.save("remote_requests", &key, &c.device.id.clone(), &rec);
        self.audit(
            Some(&c.device),
            Some(&c.ip),
            action,
            target,
            Some(&request_id),
            if rec.status == req_status::COMPLETED {
                "ok"
            } else {
                "rejected"
            },
            rec.error_code.as_deref().unwrap_or(""),
        );
        Self::request_resp(&rec)
    }

    fn orch_err(e: String) -> Resp {
        err(422, "rejected", e)
    }

    /// Cancel / retry: the client must send the run id it saw.
    fn check_version(t: &Task, body: &Value) -> Result<(), Resp> {
        let Some(exp) = body.get("expected_run_id") else {
            return Err(err(
                400,
                "bad_request",
                "expected_run_id(조회한 작업의 current_run_id, 없으면 null)가 필요합니다",
            ));
        };
        let exp = exp.as_str().map(str::to_string);
        if exp != t.current_run_id {
            return Err(Resp {
                status: 409,
                body: json!({"api_version": API_VERSION, "error": {
                    "code": "stale_state",
                    "message": "그사이 작업의 실행이 바뀌었습니다 — 새로 조회한 뒤 다시 요청하세요",
                    "current": {"status": t.status, "current_run_id": t.current_run_id, "updated_at": t.updated_at},
                }}),
            });
        }
        Ok(())
    }

    pub fn send_goal(&self, c: &Caller, pid: &str, body: &Value) -> Resp {
        if let Err(r) = self.project_in_scope(c, pid) {
            return r;
        }
        let text = s(body, "text").unwrap_or_default();
        let acc = s(body, "acceptance").unwrap_or_default();
        let cons = s(body, "constraints").unwrap_or_default();
        self.write(c, "send_message", pid, Some(pid.into()), body, || {
            if text.is_empty() {
                return Err(err(400, "bad_request", "text가 필요합니다"));
            }
            let d = self
                .orch
                .send_message(pid, &text, &acc, &cons)
                .map_err(Self::orch_err)?;
            Ok(json!({"delivery_id": d.id, "note": "관리 AI inbox에 전달했습니다. 관리 AI 턴은 Supervisor가 시작합니다"}))
        })
    }

    pub fn create_task(&self, c: &Caller, pid: &str, body: &Value) -> Resp {
        if let Err(r) = self.project_in_scope(c, pid) {
            return r;
        }
        let input = TaskInput {
            title: s(body, "title"),
            instructions: s(body, "instructions"),
            acceptance: s(body, "acceptance"),
            constraints: s(body, "constraints"),
            placement_id: s(body, "placement_id"),
            parent_task_id: s(body, "parent_task_id"),
            depends_on: body.get("depends_on").and_then(|v| {
                v.as_array().map(|a| {
                    a.iter()
                        .filter_map(|x| x.as_str().map(str::to_string))
                        .take(20)
                        .collect()
                })
            }),
            isolation: s(body, "isolation"),
            base_ref: None,
        };
        self.write(c, "create_task", pid, Some(pid.into()), body, || {
            let pl = input.placement_id.as_deref().ok_or_else(|| {
                err(
                    400,
                    "bad_request",
                    "placement_id(등록된 작업자)가 필요합니다",
                )
            })?;
            let p = self
                .orch
                .placement(pl)
                .map_err(|_| err(404, "not_found", "작업자를 찾을 수 없습니다"))?;
            if p.project_id != pid || p.role != "worker" || p.retired_at.is_some() {
                return Err(err(
                    422,
                    "rejected",
                    "이 프로젝트에 배치된 작업자가 아닙니다",
                ));
            }
            let t = self
                .orch
                .create_task(pid, input, None)
                .map_err(Self::orch_err)?;
            Ok(json!({"task_id": t.id, "status": t.status, "task": Self::task_view(&t)}))
        })
    }

    pub fn approve(&self, c: &Caller, tid: &str, body: &Value) -> Resp {
        let t = match self.task_in_scope(c, tid) {
            Ok(t) => t,
            Err(r) => return r,
        };
        self.write(
            c,
            "approve_task",
            tid,
            Some(t.project_id.clone()),
            body,
            || {
                let cur = self.orch.task(tid).map_err(Self::orch_err)?;
                if cur.status != task_status::NEEDS_APPROVAL {
                    return Err(err(
                        409,
                        "already_handled",
                        format!("승인 대기 상태가 아닙니다 (현재 {})", cur.status),
                    ));
                }
                let t = self.orch.approve_task(tid).map_err(Self::orch_err)?;
                Ok(json!({"task_id": t.id, "status": t.status}))
            },
        )
    }

    pub fn cancel(&self, c: &Caller, tid: &str, body: &Value) -> Resp {
        let t = match self.task_in_scope(c, tid) {
            Ok(t) => t,
            Err(r) => return r,
        };
        let reason = s(body, "reason").unwrap_or_else(|| "핸드폰에서 취소".into());
        self.write(
            c,
            "cancel_task",
            tid,
            Some(t.project_id.clone()),
            body,
            || {
                let cur = self.orch.task(tid).map_err(Self::orch_err)?;
                Self::check_version(&cur, body)?;
                if task_status::is_terminal(&cur.status) {
                    return Err(err(
                        409,
                        "already_handled",
                        format!("이미 종료된 작업입니다 ({})", cur.status),
                    ));
                }
                let rep = self
                    .orch
                    .cancel_task(tid, &clip(&reason, 200))
                    .map_err(Self::orch_err)?;
                Ok(serde_json::to_value(rep).unwrap_or_default())
            },
        )
    }

    pub fn retry(&self, c: &Caller, tid: &str, body: &Value) -> Resp {
        let t = match self.task_in_scope(c, tid) {
            Ok(t) => t,
            Err(r) => return r,
        };
        self.write(c, "retry_task", tid, Some(t.project_id.clone()), body, || {
            let cur = self.orch.task(tid).map_err(Self::orch_err)?;
            Self::check_version(&cur, body)?;
            let t = self.orch.retry_task(tid, false).map_err(Self::orch_err)?;
            Ok(json!({"task_id": t.id, "status": t.status, "note": "새 실행 시도가 대기열에 들어갔습니다"}))
        })
    }

    pub fn answer(&self, c: &Caller, rid: &str, body: &Value) -> Resp {
        let r = match self.run_in_scope(c, rid) {
            Ok(r) => r,
            Err(x) => return x,
        };
        let qid = s(body, "question_id").unwrap_or_default();
        let answer = s(body, "answer").unwrap_or_default();
        self.write(
            c,
            "answer_question",
            rid,
            Some(r.project_id.clone()),
            body,
            || {
                let cur = self.orch.run(rid).map_err(Self::orch_err)?;
                let q = cur
                    .questions
                    .iter()
                    .find(|q| q.id == qid)
                    .ok_or_else(|| err(404, "not_found", "질문을 찾을 수 없습니다"))?;
                if q.answer.is_some() {
                    return Err(err(409, "already_handled", "이미 답변한 질문입니다"));
                }
                self.orch
                    .answer_question(rid, &qid, &answer)
                    .map_err(Self::orch_err)?;
                Ok(json!({"run_id": rid, "question_id": qid}))
            },
        )
    }

    pub fn stop_manager(&self, c: &Caller, pid: &str, body: &Value) -> Resp {
        if let Err(r) = self.project_in_scope(c, pid) {
            return r;
        }
        self.write(c, "stop_manager", pid, Some(pid.into()), body, || {
            let n = self.orch.stop_manager(pid).map_err(Self::orch_err)?;
            Ok(json!({"stopped_turns": n}))
        })
    }
}

#[cfg(test)]
mod tests;
