//! Agent library: reusable agent / sub-agent definitions and agent tools
//! (MCP servers) that the user wrote or imported from local files.
//!
//! These are *definitions*, not runs. They have their own ids and are never
//! created from observed sub-agent events, never merged with a run because of
//! a matching name, and never executed by the library: importing only reads
//! the file. Runs happen only through a project placement (`orchestrator`).
//!
//! Storage modes
//! * `manual`    — written in AgentDock; the stored text is the asset.
//! * `copy`      — imported; a (secret-masked) copy is kept. The source may
//!   change or disappear without affecting the copy (status shows it).
//! * `reference` — imported; the source file is the asset. The cached text is
//!   what was read last; `refresh` re-reads it. Content is not editable here.
//!
//! Deleting an asset removes the library entry only, never the source file.
//!
//! Supported import formats
//! * `*.md` with YAML front matter (`name`, `description`, …) — Claude Code
//!   sub-agent (`.claude/agents/*.md`).
//! * `AGENTS.md` — agent instructions read by Codex (and other tools).
//! * other `*.md` / `*.txt` — generic prompt (no runtime-specific format).
//! * `*.json` with `mcpServers` (Claude Code `.mcp.json`, Claude Desktop
//!   config) or a single server object (`command` / `url`) — MCP tools.
//! * `*.toml` with `[mcp_servers.<name>]` tables (Codex `config.toml`) — MCP tools.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

use crate::core::event::now_rfc3339;
use crate::security::{mask_json, mask_secrets, MASK};
use crate::storage::StorageManager;

pub const MAX_FILE_BYTES: u64 = 1024 * 1024;
pub const KINDS: [&str; 2] = ["agent", "tool"];
pub const RUNTIMES: [&str; 4] = ["claude_code", "codex", "mcp", "generic"];

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AgentAsset {
    pub id: String,
    /// agent | tool
    pub kind: String,
    pub name: String,
    pub description: String,
    /// Intended AI / runtime: claude_code | codex | mcp | generic
    pub runtime: String,
    /// claude_agent_md | agents_md | markdown_prompt | mcp_json | codex_mcp_toml | manual
    pub format: String,
    /// Definition text (secret-masked).
    pub content: String,
    /// manual | copy | reference
    pub storage: String,
    pub source_path: Option<String>,
    /// Entry inside a multi-entry source (e.g. MCP server name).
    pub source_item: Option<String>,
    /// Hash of the raw source entry when it was last read (change detection).
    pub source_hash: Option<String>,
    pub project_id: Option<String>,
    /// Parsed attributes (front matter, server command…), masked.
    #[serde(default)]
    pub meta: Value,
    pub created_at: String,
    pub updated_at: String,
}

impl AgentAsset {
    /// Identity of an imported entry: same file + same entry = same asset.
    pub fn source_key(&self) -> Option<String> {
        self.source_path.as_ref().map(|p| {
            format!(
                "{}#{}",
                normalize_path(p),
                self.source_item.as_deref().unwrap_or("")
            )
        })
    }
}

/// Asset plus its current source status and what can actually be done with it.
#[derive(Debug, Clone, Serialize)]
pub struct AssetView {
    #[serde(flatten)]
    pub asset: AgentAsset,
    /// manual | ok | changed | missing | unreadable | entry_missing
    pub source_status: String,
    pub source_error: Option<String>,
    /// Which program uses this format natively.
    pub support: String,
    /// What AgentDock does with it (always "보관·열람" — no run/apply integration).
    pub agentdock_support: String,
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct AssetInput {
    pub kind: Option<String>,
    pub name: Option<String>,
    pub description: Option<String>,
    pub runtime: Option<String>,
    pub content: Option<String>,
    /// Some("") clears the project.
    pub project_id: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ImportOutcome {
    /// created | updated | unchanged | error
    pub action: String,
    pub name: Option<String>,
    pub asset_id: Option<String>,
    pub message: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct SourceCandidate {
    pub path: String,
    pub exists: bool,
    pub format: String,
    pub label: String,
    /// project | user
    pub scope: String,
}

/// One importable entry parsed from a file.
#[derive(Debug, Clone, PartialEq)]
pub struct ParsedItem {
    pub kind: &'static str,
    pub name: String,
    pub description: String,
    pub runtime: &'static str,
    pub format: &'static str,
    pub item: Option<String>,
    /// Raw entry text (hashed, never stored as is).
    pub raw: String,
    /// Masked text to store.
    pub content: String,
    pub meta: Value,
}

pub fn support_text(format: &str, runtime: &str) -> String {
    match format {
        "claude_agent_md" => "Claude Code 서브에이전트 정의 형식 — Claude Code가 .claude/agents/ 에서 로드합니다. 다른 AI에서는 그대로 동작한다고 보장되지 않습니다.".into(),
        "agents_md" => "AGENTS.md 지침 파일 — Codex 등 AGENTS.md를 읽는 도구가 프로젝트 지침으로 사용합니다.".into(),
        "markdown_prompt" => "일반 프롬프트 문서 — 특정 AI 전용 형식이 아닙니다.".into(),
        "mcp_json" => "MCP 서버 설정 (mcpServers JSON — Claude Code .mcp.json / Claude Desktop 형식). 다른 클라이언트는 설정 형식이 다릅니다.".into(),
        "codex_mcp_toml" => "MCP 서버 설정 (Codex config.toml [mcp_servers] 형식).".into(),
        _ => format!("직접 작성한 정의 — 대상: {}", runtime_label(runtime)),
    }
}

pub fn runtime_label(r: &str) -> &'static str {
    match r {
        "claude_code" => "Claude Code",
        "codex" => "Codex",
        "mcp" => "MCP 클라이언트",
        _ => "범용",
    }
}

/// What AgentDock does with an asset. Importing or editing never runs
/// anything; a definition only runs after it is placed in a project and a task
/// (or manager input) starts a run, which records a snapshot of it.
fn agentdock_support(a: &AgentAsset) -> String {
    match (a.kind.as_str(), a.format.as_str()) {
        ("tool", "mcp_json") => "AgentDock: 보관·열람 + 프로젝트 배치의 '도구'로 연결하면 그 실행에 MCP 서버로 전달합니다 (도구 자체를 에이전트로 실행하지 않음).".into(),
        ("tool", _) => "AgentDock: 보관·열람만 지원합니다 (이 형식은 실행 연결 미지원 — mcpServers JSON만 연결 가능).".into(),
        _ => "AgentDock: 보관·열람 + 프로젝트에 배치해 작업자/관리 AI로 실행 (Claude Code·Codex). 가져오기·수정만으로는 아무것도 실행하지 않으며, 실행마다 정의 스냅샷을 기록합니다.".into(),
    }
}

fn normalize_path(p: &str) -> String {
    let p = std::fs::canonicalize(p)
        .map(|c| c.display().to_string())
        .unwrap_or_else(|_| p.to_string());
    if cfg!(windows) {
        p.replace('/', "\\").to_lowercase()
    } else {
        p
    }
}

/// FNV-1a 64 (stable across builds, unlike `DefaultHasher`).
pub fn content_hash(s: &str) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in s.as_bytes() {
        h ^= *b as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{h:016x}")
}

fn read_source(path: &Path) -> Result<String, String> {
    let md = std::fs::metadata(path).map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            "파일이 없습니다".to_string()
        } else {
            format!("파일을 읽을 수 없습니다: {e}")
        }
    })?;
    if !md.is_file() {
        return Err("파일이 아닙니다 (폴더는 가져올 수 없습니다)".into());
    }
    if md.len() > MAX_FILE_BYTES {
        return Err(format!("파일이 너무 큽니다 ({} bytes, 최대 1MB)", md.len()));
    }
    let bytes = std::fs::read(path).map_err(|e| format!("파일을 읽을 수 없습니다: {e}"))?;
    String::from_utf8(bytes).map_err(|_| "UTF-8 텍스트 파일이 아닙니다".to_string())
}

/// Parse a file into importable entries. Never executes anything.
pub fn parse_file(path: &Path) -> Result<Vec<ParsedItem>, String> {
    parse_file_detailed(path).map(|(items, _)| items)
}

/// Like [`parse_file`], plus the entries that were skipped as invalid
/// (`(entry name, reason)`). Fails when nothing valid is left.
pub fn parse_file_detailed(path: &Path) -> Result<Parsed, String> {
    let text = read_source(path)?;
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or_default()
        .to_string();
    let stem = path
        .file_stem()
        .and_then(|n| n.to_str())
        .unwrap_or("asset")
        .to_string();
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    match ext.as_str() {
        "md" | "markdown" | "txt" => Ok((
            vec![parse_markdown(&text, &file_name, &stem, path)?],
            vec![],
        )),
        "json" => parse_mcp_json(&text, &stem),
        "toml" => parse_codex_toml(&text).map(|i| (i, vec![])),
        "" => Err(format!(
            "확장자가 없는 파일은 지원하지 않습니다 ({file_name})"
        )),
        other => Err(format!(
            "지원하지 않는 형식입니다: .{other} (지원: .md, .txt, .json, .toml)"
        )),
    }
}

fn front_matter(text: &str) -> Option<(Vec<(String, String)>, &str)> {
    let t = text.strip_prefix('\u{feff}').unwrap_or(text);
    let rest = t.strip_prefix("---")?;
    let rest = rest
        .strip_prefix("\r\n")
        .or_else(|| rest.strip_prefix('\n'))?;
    let end = rest.find("\n---")?;
    let head = &rest[..end];
    let body = rest[end + 4..].trim_start_matches(['-', '\r', '\n']);
    let mut kv = Vec::new();
    for line in head.lines() {
        if let Some((k, v)) = line.split_once(':') {
            let k = k.trim();
            if !k.is_empty() && !k.starts_with('#') && !line.starts_with([' ', '\t']) {
                kv.push((
                    k.to_string(),
                    v.trim().trim_matches(['"', '\'']).to_string(),
                ));
            }
        }
    }
    Some((kv, body))
}

fn parse_markdown(
    text: &str,
    file_name: &str,
    stem: &str,
    path: &Path,
) -> Result<ParsedItem, String> {
    if text.trim().is_empty() {
        return Err("빈 파일입니다".into());
    }
    if let Some((kv, body)) = front_matter(text) {
        let get = |k: &str| kv.iter().find(|(x, _)| x == k).map(|(_, v)| v.clone());
        let name = get("name").filter(|n| !n.is_empty()).ok_or(
            "front matter에 name이 없습니다 (Claude Code 서브에이전트 형식은 name·description 필요)",
        )?;
        let mut meta = Map::new();
        for (k, v) in &kv {
            meta.insert(k.clone(), Value::String(v.clone()));
        }
        let mut meta = Value::Object(meta);
        mask_json(&mut meta);
        if body.trim().is_empty() {
            return Err("front matter 뒤에 시스템 프롬프트 본문이 없습니다".into());
        }
        return Ok(ParsedItem {
            kind: "agent",
            name,
            description: get("description").unwrap_or_default(),
            runtime: "claude_code",
            format: "claude_agent_md",
            item: None,
            raw: text.to_string(),
            content: mask_secrets(text),
            meta,
        });
    }
    if file_name.eq_ignore_ascii_case("AGENTS.md") {
        let dir = path
            .parent()
            .and_then(|p| p.file_name())
            .and_then(|n| n.to_str())
            .unwrap_or("project");
        return Ok(ParsedItem {
            kind: "agent",
            name: format!("AGENTS.md ({dir})"),
            description: first_heading(text).unwrap_or_default(),
            runtime: "codex",
            format: "agents_md",
            item: None,
            raw: text.to_string(),
            content: mask_secrets(text),
            meta: json!({}),
        });
    }
    Ok(ParsedItem {
        kind: "agent",
        name: stem.to_string(),
        description: first_heading(text).unwrap_or_default(),
        runtime: "generic",
        format: "markdown_prompt",
        item: None,
        raw: text.to_string(),
        content: mask_secrets(text),
        meta: json!({}),
    })
}

fn first_heading(text: &str) -> Option<String> {
    text.lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .map(|l| l.trim_start_matches('#').trim().chars().take(160).collect())
}

/// Values under env / headers are credentials as a rule; mask all of them.
fn mask_server(v: &mut Value) {
    if let Value::Object(m) = v {
        for key in ["env", "headers"] {
            if let Some(Value::Object(inner)) = m.get_mut(key) {
                for (_, x) in inner.iter_mut() {
                    if x.is_string() {
                        *x = Value::String(MASK.into());
                    }
                }
            }
        }
    }
    mask_json(v);
}

fn server_item(
    name: &str,
    server: &Value,
    format: &'static str,
    runtime: &'static str,
) -> Result<ParsedItem, String> {
    let obj = server
        .as_object()
        .ok_or_else(|| format!("'{name}': 서버 설정이 객체가 아닙니다"))?;
    let command = obj.get("command").and_then(Value::as_str);
    let url = obj.get("url").and_then(Value::as_str);
    if command.is_none() && url.is_none() {
        return Err(format!("'{name}': command 또는 url이 없습니다"));
    }
    let mut masked = server.clone();
    mask_server(&mut masked);
    let description = match (command, url) {
        (Some(c), _) => {
            let args: Vec<&str> = obj
                .get("args")
                .and_then(Value::as_array)
                .map(|a| a.iter().filter_map(Value::as_str).collect())
                .unwrap_or_default();
            mask_secrets(format!("stdio: {c} {}", args.join(" ")).trim())
        }
        (None, Some(u)) => mask_secrets(&format!("원격: {u}")),
        _ => String::new(),
    };
    Ok(ParsedItem {
        kind: "tool",
        name: name.to_string(),
        description,
        runtime,
        format,
        item: Some(name.to_string()),
        raw: serde_json::to_string(server).unwrap_or_default(),
        content: serde_json::to_string_pretty(&masked).unwrap_or_default(),
        meta: masked,
    })
}

type Parsed = (Vec<ParsedItem>, Vec<(String, String)>);

fn parse_mcp_json(text: &str, stem: &str) -> Result<Parsed, String> {
    let v: Value = serde_json::from_str(text).map_err(|e| format!("JSON 파싱 실패: {e}"))?;
    if let Some(servers) = v.get("mcpServers") {
        let servers = servers.as_object().ok_or("mcpServers가 객체가 아닙니다")?;
        if servers.is_empty() {
            return Err("mcpServers에 서버가 없습니다".into());
        }
        let mut items = Vec::new();
        let mut skipped = Vec::new();
        for (name, srv) in servers {
            match server_item(name, srv, "mcp_json", "mcp") {
                Ok(i) => items.push(i),
                Err(e) => skipped.push((name.clone(), e)),
            }
        }
        if items.is_empty() {
            return Err(skipped
                .into_iter()
                .map(|(_, e)| e)
                .collect::<Vec<_>>()
                .join("; "));
        }
        return Ok((items, skipped));
    }
    if v.get("command").is_some() || v.get("url").is_some() {
        return Ok((vec![server_item(stem, &v, "mcp_json", "mcp")?], vec![]));
    }
    Err("지원하지 않는 JSON 구조입니다 (mcpServers 객체 또는 command/url을 가진 MCP 서버 설정만 지원)".into())
}

/// `[mcp_servers.<name>]` tables of a Codex config.toml (sub-tables such as
/// `[mcp_servers.<name>.env]` belong to their server). Minimal line scanner:
/// only what is needed to split servers and read `command` / `url`.
fn parse_codex_toml(text: &str) -> Result<Vec<ParsedItem>, String> {
    let mut servers: Vec<(String, Vec<String>)> = Vec::new();
    let mut current: Option<usize> = None;
    let mut in_env = false;
    for line in text.lines() {
        let t = line.trim();
        if t.starts_with('[') && t.ends_with(']') && !t.starts_with("[[") {
            let header = t.trim_matches(['[', ']']).trim();
            current = None;
            in_env = false;
            if let Some(rest) = header.strip_prefix("mcp_servers.") {
                let (name, sub) = split_toml_key(rest);
                if name.is_empty() {
                    continue;
                }
                in_env = matches!(
                    sub.as_deref(),
                    Some("env" | "headers" | "http_headers" | "env_http_headers")
                );
                let idx = match servers.iter().position(|(n, _)| *n == name) {
                    Some(i) => i,
                    None => {
                        servers.push((name, Vec::new()));
                        servers.len() - 1
                    }
                };
                servers[idx].1.push(line.to_string());
                current = Some(idx);
            }
            continue;
        }
        if let Some(i) = current {
            servers[i].1.push(if in_env {
                mask_toml_value(line)
            } else {
                line.to_string()
            });
        }
    }
    if servers.is_empty() {
        return Err("MCP 서버 항목([mcp_servers.<이름>])이 없습니다".into());
    }
    let mut out = Vec::new();
    for (name, lines) in servers {
        let raw = lines.join("\n");
        let field = |k: &str| {
            lines.iter().find_map(|l| {
                let (key, v) = l.split_once('=')?;
                (key.trim() == k).then(|| v.trim().trim_matches('"').to_string())
            })
        };
        let command = field("command");
        let url = field("url");
        if command.is_none() && url.is_none() {
            return Err(format!("'{name}': command 또는 url이 없습니다"));
        }
        let content: String = lines
            .iter()
            .map(|l| {
                let k = l.split_once('=').map(|(k, _)| k.trim()).unwrap_or("");
                if matches!(k, "env" | "headers" | "http_headers") {
                    mask_inline_table(l)
                } else {
                    mask_secrets(l)
                }
            })
            .collect::<Vec<_>>()
            .join("\n");
        out.push(ParsedItem {
            kind: "tool",
            description: mask_secrets(&match (&command, &url) {
                (Some(c), _) => format!("stdio: {c}"),
                (None, Some(u)) => format!("원격: {u}"),
                _ => String::new(),
            }),
            name: name.clone(),
            runtime: "codex",
            format: "codex_mcp_toml",
            item: Some(name),
            raw,
            meta: json!({"command": command.map(|c| mask_secrets(&c)), "url": url.map(|u| mask_secrets(&u))}),
            content,
        });
    }
    Ok(out)
}

fn split_toml_key(rest: &str) -> (String, Option<String>) {
    if let Some(r) = rest.strip_prefix('"') {
        if let Some(end) = r.find('"') {
            let name = r[..end].to_string();
            let sub = r[end + 1..]
                .strip_prefix('.')
                .map(|s| s.trim_matches('"').to_string());
            return (name, sub);
        }
    }
    match rest.split_once('.') {
        Some((n, s)) => (n.trim().to_string(), Some(s.trim().to_string())),
        None => (rest.trim().to_string(), None),
    }
}

fn mask_toml_value(line: &str) -> String {
    match line.split_once('=') {
        Some((k, _)) if !k.trim().is_empty() && !k.trim().starts_with('#') => {
            format!("{}= \"{MASK}\"", k)
        }
        _ => line.to_string(),
    }
}

fn mask_inline_table(line: &str) -> String {
    // env = { KEY = "value", OTHER = "v" }  →  values masked
    let Some((k, v)) = line.split_once('=') else {
        return line.to_string();
    };
    let inner = v.trim().trim_start_matches('{').trim_end_matches('}');
    let parts: Vec<String> = inner
        .split(',')
        .filter_map(|p| {
            p.split_once('=')
                .map(|(key, _)| format!("{} = \"{MASK}\"", key.trim()))
        })
        .collect();
    format!("{}= {{ {} }}", k, parts.join(", "))
}

fn now() -> String {
    now_rfc3339()
}

fn validate_choice(v: &str, allowed: &[&str], what: &str) -> Result<String, String> {
    allowed
        .iter()
        .find(|a| **a == v)
        .map(|a| a.to_string())
        .ok_or_else(|| format!("unknown {what} '{v}' ({})", allowed.join(" | ")))
}

pub struct AssetLibrary<'a> {
    pub storage: &'a StorageManager,
}

impl<'a> AssetLibrary<'a> {
    pub fn new(storage: &'a StorageManager) -> Self {
        Self { storage }
    }

    fn err<E: std::fmt::Display>(e: E) -> String {
        e.to_string()
    }

    pub fn view(&self, a: AgentAsset) -> AssetView {
        let (status, error) = source_status(&a);
        AssetView {
            support: support_text(&a.format, &a.runtime),
            agentdock_support: agentdock_support(&a),
            source_status: status,
            source_error: error,
            asset: a,
        }
    }

    /// Filter by text (name, description, content, source) and kind.
    pub fn list(&self, query: Option<&str>, kind: Option<&str>) -> Result<Vec<AssetView>, String> {
        let q = query
            .map(|q| q.trim().to_lowercase())
            .filter(|q| !q.is_empty());
        let all = self.storage.list_assets().map_err(Self::err)?;
        Ok(all
            .into_iter()
            .filter(|a| kind.is_none_or(|k| k.is_empty() || a.kind == k))
            .filter(|a| {
                q.as_ref().is_none_or(|q| {
                    a.name.to_lowercase().contains(q)
                        || a.description.to_lowercase().contains(q)
                        || a.content.to_lowercase().contains(q)
                        || a.source_path
                            .as_deref()
                            .unwrap_or("")
                            .to_lowercase()
                            .contains(q)
                })
            })
            .map(|a| self.view(a))
            .collect())
    }

    pub fn get(&self, id: &str) -> Result<AssetView, String> {
        let a = self
            .storage
            .get_asset(id)
            .map_err(Self::err)?
            .ok_or_else(|| format!("asset not found: {id}"))?;
        Ok(self.view(a))
    }

    /// Write a definition by hand. Name must be unique per kind among manual assets.
    pub fn create(&self, input: AssetInput) -> Result<AssetView, String> {
        let kind = validate_choice(input.kind.as_deref().unwrap_or("agent"), &KINDS, "kind")?;
        let name = input
            .name
            .as_deref()
            .map(str::trim)
            .unwrap_or("")
            .to_string();
        if name.is_empty() || name.chars().count() > 120 {
            return Err("이름은 1~120자여야 합니다".into());
        }
        let content = input.content.unwrap_or_default();
        if content.trim().is_empty() {
            return Err("정의 내용이 비어 있습니다".into());
        }
        if content.len() as u64 > MAX_FILE_BYTES {
            return Err("정의 내용이 너무 큽니다 (최대 1MB)".into());
        }
        let runtime = validate_choice(
            input.runtime.as_deref().unwrap_or("generic"),
            &RUNTIMES,
            "runtime",
        )?;
        let all = self.storage.list_assets().map_err(Self::err)?;
        if all
            .iter()
            .any(|a| a.storage == "manual" && a.kind == kind && a.name.eq_ignore_ascii_case(&name))
        {
            return Err(format!(
                "같은 이름의 직접 작성 {} 자산이 이미 있습니다: {name}",
                if kind == "tool" {
                    "도구"
                } else {
                    "에이전트"
                }
            ));
        }
        let t = now();
        let a = AgentAsset {
            id: uuid::Uuid::new_v4().to_string(),
            kind,
            name,
            description: input.description.unwrap_or_default().trim().to_string(),
            runtime,
            format: "manual".into(),
            content: mask_secrets(&content),
            storage: "manual".into(),
            source_path: None,
            source_item: None,
            source_hash: None,
            project_id: input.project_id.filter(|p| !p.is_empty()),
            meta: json!({}),
            created_at: t.clone(),
            updated_at: t,
        };
        self.storage.put_asset(&a).map_err(Self::err)?;
        Ok(self.view(a))
    }

    /// Edit. Reference assets keep their content (the source file is the
    /// definition); only name, description, runtime and project change.
    pub fn update(&self, id: &str, input: AssetInput) -> Result<AssetView, String> {
        let mut a = self
            .storage
            .get_asset(id)
            .map_err(Self::err)?
            .ok_or_else(|| format!("asset not found: {id}"))?;
        if let Some(n) = input.name.as_deref().map(str::trim) {
            if n.is_empty() || n.chars().count() > 120 {
                return Err("이름은 1~120자여야 합니다".into());
            }
            a.name = n.to_string();
        }
        if let Some(d) = input.description {
            a.description = d.trim().to_string();
        }
        if let Some(r) = input.runtime.as_deref() {
            a.runtime = validate_choice(r, &RUNTIMES, "runtime")?;
        }
        if let Some(k) = input.kind.as_deref() {
            a.kind = validate_choice(k, &KINDS, "kind")?;
        }
        if let Some(p) = input.project_id {
            a.project_id = (!p.is_empty()).then_some(p);
        }
        if let Some(c) = input.content {
            if a.storage == "reference" {
                return Err(
                    "원본 참조 자산의 내용은 원본 파일에서만 바뀝니다 ('원본에서 다시 읽기' 사용)"
                        .into(),
                );
            }
            if c.trim().is_empty() {
                return Err("정의 내용이 비어 있습니다".into());
            }
            a.content = mask_secrets(&c);
        }
        a.updated_at = now();
        self.storage.put_asset(&a).map_err(Self::err)?;
        Ok(self.view(a))
    }

    pub fn delete(&self, id: &str) -> Result<bool, String> {
        self.storage.delete_asset(id).map_err(Self::err)
    }

    /// Import every entry of a file. Duplicate rule: the same file + entry is
    /// the same asset — unchanged content → `unchanged`, changed → `updated`
    /// (id and created_at kept). The file is only read.
    pub fn import(
        &self,
        path: &str,
        mode: &str,
        project_id: Option<String>,
    ) -> Result<Vec<ImportOutcome>, String> {
        let mode = validate_choice(mode, &["copy", "reference"], "mode")?;
        let path = path.trim();
        if path.is_empty() {
            return Err("파일 경로가 비어 있습니다".into());
        }
        let p = PathBuf::from(path);
        let (items, skipped) = parse_file_detailed(&p)?;
        let source = std::fs::canonicalize(&p)
            .map(|c| c.display().to_string())
            .unwrap_or_else(|_| path.to_string());
        let mut out: Vec<ImportOutcome> = skipped
            .into_iter()
            .map(|(name, e)| fail(&name, format!("건너뜀 — {e}")))
            .collect();
        for it in items {
            out.push(self.import_item(&source, &it, &mode, project_id.clone()));
        }
        Ok(out)
    }

    fn import_item(
        &self,
        source: &str,
        it: &ParsedItem,
        mode: &str,
        project_id: Option<String>,
    ) -> ImportOutcome {
        let hash = content_hash(&it.raw);
        let probe = AgentAsset {
            id: String::new(),
            kind: it.kind.into(),
            name: it.name.clone(),
            description: it.description.clone(),
            runtime: it.runtime.into(),
            format: it.format.into(),
            content: it.content.clone(),
            storage: mode.into(),
            source_path: Some(source.to_string()),
            source_item: it.item.clone(),
            source_hash: Some(hash.clone()),
            project_id: project_id.filter(|p| !p.is_empty()),
            meta: it.meta.clone(),
            created_at: now(),
            updated_at: now(),
        };
        let key = probe.source_key().unwrap_or_default();
        let existing = match self.storage.find_asset_by_source(&key) {
            Ok(e) => e,
            Err(e) => return fail(&it.name, e.to_string()),
        };
        let (action, asset, message) = match existing {
            Some(old) if old.source_hash.as_deref() == Some(&hash) && old.storage == mode => {
                return ImportOutcome {
                    action: "unchanged".into(),
                    name: Some(old.name.clone()),
                    asset_id: Some(old.id.clone()),
                    message: "이미 같은 내용으로 보관되어 있습니다 (중복 생성하지 않음)".into(),
                }
            }
            Some(old) => {
                let a = AgentAsset {
                    id: old.id.clone(),
                    created_at: old.created_at.clone(),
                    // User edits of the name/description survive a re-import.
                    name: old.name.clone(),
                    description: if old.description.is_empty() {
                        probe.description.clone()
                    } else {
                        old.description.clone()
                    },
                    project_id: probe.project_id.clone().or(old.project_id.clone()),
                    ..probe
                };
                (
                    "updated",
                    a,
                    "같은 출처의 기존 자산을 원본 내용으로 갱신했습니다".to_string(),
                )
            }
            None => {
                let a = AgentAsset {
                    id: uuid::Uuid::new_v4().to_string(),
                    ..probe
                };
                let same_name = self
                    .storage
                    .list_assets()
                    .map(|all| {
                        all.iter().any(|x| {
                            x.id != a.id && x.kind == a.kind && x.name.eq_ignore_ascii_case(&a.name)
                        })
                    })
                    .unwrap_or(false);
                let msg = if same_name {
                    "새로 보관했습니다 (같은 이름의 자산이 있지만 출처가 달라 별도 자산으로 유지)"
                        .to_string()
                } else {
                    "새로 보관했습니다".to_string()
                };
                ("created", a, msg)
            }
        };
        match self.storage.put_asset(&asset) {
            Ok(()) => ImportOutcome {
                action: action.into(),
                name: Some(asset.name.clone()),
                asset_id: Some(asset.id.clone()),
                message,
            },
            Err(e) => fail(&it.name, e.to_string()),
        }
    }

    /// Re-read the source of an imported asset (copy or reference).
    pub fn refresh(&self, id: &str) -> Result<AssetView, String> {
        let mut a = self
            .storage
            .get_asset(id)
            .map_err(Self::err)?
            .ok_or_else(|| format!("asset not found: {id}"))?;
        let Some(src) = a.source_path.clone() else {
            return Err("직접 작성한 자산에는 원본 파일이 없습니다".into());
        };
        let items =
            parse_file(Path::new(&src)).map_err(|e| format!("원본을 다시 읽지 못했습니다: {e}"))?;
        let it = items
            .into_iter()
            .find(|i| i.item == a.source_item)
            .ok_or("원본 파일에 이 항목이 더 이상 없습니다")?;
        a.content = it.content;
        a.meta = it.meta;
        a.format = it.format.into();
        a.source_hash = Some(content_hash(&it.raw));
        a.updated_at = now();
        self.storage.put_asset(&a).map_err(Self::err)?;
        Ok(self.view(a))
    }
}

fn fail(name: &str, message: String) -> ImportOutcome {
    ImportOutcome {
        action: "error".into(),
        name: Some(name.to_string()),
        asset_id: None,
        message,
    }
}

/// Compare the stored hash with the current source entry.
pub fn source_status(a: &AgentAsset) -> (String, Option<String>) {
    let Some(src) = &a.source_path else {
        return ("manual".into(), None);
    };
    let p = Path::new(src);
    if !p.exists() {
        return (
            "missing".into(),
            Some("원본 파일이 없습니다 (이동·삭제됨)".into()),
        );
    }
    match parse_file(p) {
        Err(e) => ("unreadable".into(), Some(e)),
        Ok(items) => match items.into_iter().find(|i| i.item == a.source_item) {
            None => (
                "entry_missing".into(),
                Some("원본 파일에 이 항목이 더 이상 없습니다".into()),
            ),
            Some(i) if Some(content_hash(&i.raw)) == a.source_hash => ("ok".into(), None),
            Some(_) => (
                "changed".into(),
                Some("가져온 뒤 원본이 수정되었습니다".into()),
            ),
        },
    }
}

fn home_dir() -> Option<PathBuf> {
    std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
        .map(PathBuf::from)
        .filter(|p| !p.as_os_str().is_empty())
}

/// Well-known locations of agent / tool definitions (only listed, not read).
pub fn scan_sources(project_path: Option<&str>) -> Vec<SourceCandidate> {
    let mut out = Vec::new();
    let mut push = |path: PathBuf, format: &str, label: &str, scope: &str| {
        out.push(SourceCandidate {
            exists: path.exists(),
            path: path.display().to_string(),
            format: format.into(),
            label: label.into(),
            scope: scope.into(),
        });
    };
    let add_agents_dir =
        |dir: PathBuf, scope: &str, push: &mut dyn FnMut(PathBuf, &str, &str, &str)| {
            let mut found = false;
            if let Ok(rd) = std::fs::read_dir(&dir) {
                let mut files: Vec<PathBuf> = rd
                    .flatten()
                    .map(|e| e.path())
                    .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("md"))
                    .collect();
                files.sort();
                for f in files.into_iter().take(200) {
                    found = true;
                    push(f, "claude_agent_md", "Claude Code 서브에이전트", scope);
                }
            }
            if !found {
                push(
                    dir,
                    "claude_agent_md",
                    "Claude Code 서브에이전트 폴더 (*.md)",
                    scope,
                );
            }
        };
    if let Some(p) = project_path.map(str::trim).filter(|p| !p.is_empty()) {
        let root = PathBuf::from(p);
        add_agents_dir(root.join(".claude").join("agents"), "project", &mut push);
        push(
            root.join(".mcp.json"),
            "mcp_json",
            "프로젝트 MCP 서버 (.mcp.json)",
            "project",
        );
        push(
            root.join("AGENTS.md"),
            "agents_md",
            "AGENTS.md 지침",
            "project",
        );
        push(
            root.join(".codex").join("config.toml"),
            "codex_mcp_toml",
            "Codex 프로젝트 설정 (MCP 서버)",
            "project",
        );
    }
    if let Some(h) = home_dir() {
        add_agents_dir(h.join(".claude").join("agents"), "user", &mut push);
        push(
            h.join(".codex").join("config.toml"),
            "codex_mcp_toml",
            "Codex 사용자 설정 (MCP 서버)",
            "user",
        );
        push(
            h.join(".codex").join("AGENTS.md"),
            "agents_md",
            "Codex 전역 AGENTS.md",
            "user",
        );
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str, body: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("agentdock-assets-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&d).unwrap();
        let p = d.join(name);
        std::fs::write(&p, body).unwrap();
        p
    }

    #[test]
    fn claude_agent_front_matter() {
        let p = tmp(
            "reviewer.md",
            "---\nname: code-reviewer\ndescription: Reviews diffs\ntools: Read, Grep\n---\nYou are a reviewer.\n",
        );
        let items = parse_file(&p).unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].name, "code-reviewer");
        assert_eq!(items[0].format, "claude_agent_md");
        assert_eq!(items[0].meta["tools"], "Read, Grep");
        let bad = tmp("x.md", "---\ndescription: no name\n---\nbody\n");
        assert!(parse_file(&bad).unwrap_err().contains("name"));
    }

    #[test]
    fn mcp_json_masks_env() {
        let p = tmp(
            ".mcp.json",
            r#"{"mcpServers":{"gh":{"command":"npx","args":["-y","server-github"],"env":{"GITHUB_TOKEN":"ghp_abcdefghijklmnopqrstuvwxyz1234","PLAIN":"hello-secret-ish"}},"bad":{"args":[]}}}"#,
        );
        let items = parse_file(&p).unwrap();
        assert_eq!(items.len(), 1, "invalid entry skipped, valid one kept");
        assert_eq!(items[0].kind, "tool");
        assert!(!items[0].content.contains("ghp_"));
        assert!(
            !items[0].content.contains("hello-secret-ish"),
            "all env values masked"
        );
        assert!(items[0].description.contains("npx -y server-github"));
    }

    #[test]
    fn codex_toml_servers() {
        let p = tmp(
            "config.toml",
            "model = \"o3\"\n[mcp_servers.docs]\ncommand = \"docs-mcp\"\nargs = [\"--port\", \"1\"]\nenv = { API_KEY = \"abc\", X = \"y\" }\n[mcp_servers.docs.env]\nTOKEN2 = \"zzz\"\n[mcp_servers.\"web search\"]\nurl = \"https://example.invalid/mcp\"\n[other]\nk = 1\n",
        );
        let items = parse_file(&p).unwrap();
        assert_eq!(
            items.iter().map(|i| i.name.as_str()).collect::<Vec<_>>(),
            vec!["docs", "web search"]
        );
        assert!(
            !items[0].content.contains("abc") && !items[0].content.contains("zzz"),
            "{}",
            items[0].content
        );
        assert!(items[0].content.contains("command = \"docs-mcp\""));
        let none = tmp("c.toml", "[profile]\na = 1\n");
        assert!(parse_file(&none).is_err());
    }

    #[test]
    fn unsupported_and_invalid() {
        assert!(parse_file(&tmp("a.yaml", "x: 1"))
            .unwrap_err()
            .contains("지원하지 않는 형식"));
        assert!(parse_file(&tmp("a.json", "{nope"))
            .unwrap_err()
            .contains("JSON"));
        assert!(parse_file(&tmp("a.json", "{\"x\":1}"))
            .unwrap_err()
            .contains("지원하지 않는 JSON"));
        assert!(parse_file(Path::new("/definitely/missing/agent.md"))
            .unwrap_err()
            .contains("없습니다"));
        let bin = tmp("b.md", "");
        std::fs::write(&bin, [0xff, 0xfe, 0x00]).unwrap();
        assert!(parse_file(&bin).unwrap_err().contains("UTF-8"));
    }
}
