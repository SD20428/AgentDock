//! Install / uninstall the AgentDock forwarder as Claude Code command hooks.
//!
//! Rules (PRD FR-04): only on explicit user action; existing settings and
//! hooks are preserved (merge, never overwrite); a timestamped backup is
//! written before every change; invalid JSON is never touched; uninstall
//! removes only AgentDock's own entries.

use std::path::{Path, PathBuf};

use serde::Serialize;
use serde_json::{json, Map, Value};

pub const HOOK_EVENTS: [&str; 10] = [
    "SessionStart",
    "SessionEnd",
    "UserPromptSubmit",
    "PreToolUse",
    "PostToolUse",
    "PostToolUseFailure",
    "Stop",
    "Notification",
    "SubagentStart",
    "SubagentStop",
];
const TOOL_EVENTS: [&str; 3] = ["PreToolUse", "PostToolUse", "PostToolUseFailure"];

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct HookStatus {
    pub settings_path: String,
    pub settings_exists: bool,
    pub command: String,
    pub installed_events: Vec<String>,
    pub missing_events: Vec<String>,
    /// Our entries exist but point to a different executable.
    pub outdated: bool,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct InstallResult {
    pub backup_path: Option<String>,
    pub changed_events: Vec<String>,
    pub status: HookStatus,
}

pub fn default_settings_path() -> PathBuf {
    let home = std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    home.join(".claude").join("settings.json")
}

/// Forward slashes work for both cmd.exe and bash, which Claude Code may use.
pub fn hook_command(exe: &Path) -> String {
    format!(
        "\"{}\" hook claude",
        exe.display().to_string().replace('\\', "/")
    )
}

fn is_ours(cmd: &str) -> bool {
    let c = cmd.to_lowercase();
    c.contains("agentdock") && c.contains(" hook claude")
}

fn load(path: &Path) -> Result<Option<Value>, String> {
    match std::fs::read_to_string(path) {
        Ok(text) if text.trim().is_empty() => Ok(Some(json!({}))),
        Ok(text) => {
            let v: Value = serde_json::from_str(&text).map_err(|e| {
                format!("settings.json이 올바른 JSON이 아니어서 변경하지 않습니다: {e}")
            })?;
            if !v.is_object() {
                return Err("settings.json 최상위가 객체가 아니어서 변경하지 않습니다".into());
            }
            Ok(Some(v))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.to_string()),
    }
}

fn our_commands(settings: &Value, event: &str) -> Vec<String> {
    settings
        .pointer(&format!("/hooks/{event}"))
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|m| m.get("hooks").and_then(Value::as_array))
        .flatten()
        .filter_map(|h| h.get("command").and_then(Value::as_str))
        .filter(|c| is_ours(c))
        .map(str::to_string)
        .collect()
}

pub fn status(path: &Path, exe: &Path) -> HookStatus {
    let command = hook_command(exe);
    let mut st = HookStatus {
        settings_path: path.display().to_string(),
        settings_exists: path.exists(),
        command: command.clone(),
        installed_events: vec![],
        missing_events: vec![],
        outdated: false,
        error: None,
    };
    let settings = match load(path) {
        Ok(v) => v.unwrap_or(json!({})),
        Err(e) => {
            st.error = Some(e);
            return st;
        }
    };
    for ev in HOOK_EVENTS {
        let cmds = our_commands(&settings, ev);
        if cmds.is_empty() {
            st.missing_events.push(ev.into());
        } else {
            if cmds.iter().any(|c| c != &command) {
                st.outdated = true;
            }
            st.installed_events.push(ev.into());
        }
    }
    st
}

/// Remove our hook commands from a settings value; drops matcher groups that
/// become empty and the event key if nothing is left. Returns changed events.
fn strip_ours(settings: &mut Value) -> Vec<String> {
    let mut changed = Vec::new();
    let Some(hooks) = settings.get_mut("hooks").and_then(Value::as_object_mut) else {
        return changed;
    };
    let keys: Vec<String> = hooks.keys().cloned().collect();
    for k in keys {
        let Some(groups) = hooks.get_mut(&k).and_then(Value::as_array_mut) else {
            continue;
        };
        let before = groups.clone();
        for g in groups.iter_mut() {
            if let Some(list) = g.get_mut("hooks").and_then(Value::as_array_mut) {
                list.retain(|h| {
                    !h.get("command")
                        .and_then(Value::as_str)
                        .is_some_and(is_ours)
                });
            }
        }
        groups.retain(|g| {
            g.get("hooks")
                .and_then(Value::as_array)
                .is_none_or(|l| !l.is_empty())
        });
        if *groups != before {
            changed.push(k.clone());
        }
        if groups.is_empty() {
            hooks.remove(&k);
        }
    }
    changed
}

/// Compute the merged settings without writing anything (used for preview and install).
pub fn merged(settings: &Value, exe: &Path) -> Result<Value, String> {
    let mut out = settings.clone();
    strip_ours(&mut out);
    let obj = out.as_object_mut().ok_or("settings must be an object")?;
    let hooks = obj
        .entry("hooks")
        .or_insert_with(|| Value::Object(Map::new()));
    let hooks = hooks
        .as_object_mut()
        .ok_or("\"hooks\"가 객체가 아니어서 변경하지 않습니다")?;
    let command = hook_command(exe);
    for ev in HOOK_EVENTS {
        let entry = if TOOL_EVENTS.contains(&ev) {
            json!({"matcher": "*", "hooks": [{"type": "command", "command": command, "timeout": 5}]})
        } else {
            json!({"hooks": [{"type": "command", "command": command, "timeout": 5}]})
        };
        let list = hooks.entry(ev).or_insert_with(|| json!([]));
        let list = list
            .as_array_mut()
            .ok_or(format!("hooks.{ev}가 배열이 아니어서 변경하지 않습니다"))?;
        list.push(entry);
    }
    Ok(out)
}

fn backup(path: &Path) -> Result<Option<PathBuf>, String> {
    if !path.exists() {
        return Ok(None);
    }
    let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S");
    let b = path.with_file_name(format!("settings.json.agentdock-backup-{stamp}"));
    std::fs::copy(path, &b).map_err(|e| format!("백업 실패: {e}"))?;
    Ok(Some(b))
}

fn write_atomic(path: &Path, v: &Value) -> Result<(), String> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let tmp = path.with_extension("json.agentdock-tmp");
    let text = serde_json::to_string_pretty(v).map_err(|e| e.to_string())?;
    std::fs::write(&tmp, text + "\n").map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, path).map_err(|e| e.to_string())
}

pub fn install(path: &Path, exe: &Path) -> Result<InstallResult, String> {
    let current = load(path)?.unwrap_or(json!({}));
    let next = merged(&current, exe)?;
    if next == current {
        return Ok(InstallResult {
            backup_path: None,
            changed_events: vec![],
            status: status(path, exe),
        });
    }
    let backup_path = backup(path)?;
    write_atomic(path, &next)?;
    let changed = HOOK_EVENTS
        .iter()
        .filter(|e| current.pointer(&format!("/hooks/{e}")) != next.pointer(&format!("/hooks/{e}")))
        .map(|e| e.to_string())
        .collect();
    Ok(InstallResult {
        backup_path: backup_path.map(|p| p.display().to_string()),
        changed_events: changed,
        status: status(path, exe),
    })
}

pub fn uninstall(path: &Path, exe: &Path) -> Result<InstallResult, String> {
    let Some(current) = load(path)? else {
        return Ok(InstallResult {
            backup_path: None,
            changed_events: vec![],
            status: status(path, exe),
        });
    };
    let mut next = current.clone();
    let changed = strip_ours(&mut next);
    if next
        .get("hooks")
        .and_then(Value::as_object)
        .is_some_and(Map::is_empty)
        && current
            .get("hooks")
            .and_then(Value::as_object)
            .is_some_and(|h| h.keys().all(|k| changed.contains(k)))
    {
        next.as_object_mut().unwrap().remove("hooks");
    }
    if changed.is_empty() {
        return Ok(InstallResult {
            backup_path: None,
            changed_events: vec![],
            status: status(path, exe),
        });
    }
    let backup_path = backup(path)?;
    write_atomic(path, &next)?;
    Ok(InstallResult {
        backup_path: backup_path.map(|p| p.display().to_string()),
        changed_events: changed,
        status: status(path, exe),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp() -> PathBuf {
        let d = std::env::temp_dir().join(format!("agentdock-hooktest-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&d).unwrap();
        d.join("settings.json")
    }

    #[test]
    fn install_preserves_existing_and_is_idempotent() {
        let p = tmp();
        let original = json!({
            "model": "opus",
            "permissions": {"allow": ["Bash(npm test)"]},
            "hooks": {"PreToolUse": [{"matcher": "Bash", "hooks": [{"type": "command", "command": "my-linter.sh"}]}]}
        });
        std::fs::write(&p, serde_json::to_string_pretty(&original).unwrap()).unwrap();
        let exe = Path::new("C:\\Apps\\AgentDock\\agentdock.exe");
        let r = install(&p, exe).unwrap();
        assert!(r.backup_path.is_some());
        assert_eq!(r.status.installed_events.len(), HOOK_EVENTS.len());
        let v: Value = serde_json::from_str(&std::fs::read_to_string(&p).unwrap()).unwrap();
        assert_eq!(v["model"], "opus");
        assert_eq!(v["permissions"], original["permissions"]);
        let pre = v["hooks"]["PreToolUse"].as_array().unwrap();
        assert_eq!(pre.len(), 2, "user hook kept + ours appended");
        assert_eq!(pre[0]["hooks"][0]["command"], "my-linter.sh");
        assert_eq!(
            pre[1]["hooks"][0]["command"],
            "\"C:/Apps/AgentDock/agentdock.exe\" hook claude"
        );

        // second install: nothing changes, no new backup
        let r2 = install(&p, exe).unwrap();
        assert!(r2.backup_path.is_none());
        assert!(r2.changed_events.is_empty());

        // moved executable: entries are replaced, not duplicated
        let exe2 = Path::new("D:\\AgentDock\\agentdock.exe");
        assert!(status(&p, exe2).outdated);
        install(&p, exe2).unwrap();
        let v: Value = serde_json::from_str(&std::fs::read_to_string(&p).unwrap()).unwrap();
        assert_eq!(v["hooks"]["PreToolUse"].as_array().unwrap().len(), 2);

        // uninstall: back to the user's original hooks
        let u = uninstall(&p, exe2).unwrap();
        assert!(!u.changed_events.is_empty());
        let v: Value = serde_json::from_str(&std::fs::read_to_string(&p).unwrap()).unwrap();
        assert_eq!(v, original);
        assert_eq!(status(&p, exe2).installed_events.len(), 0);
    }

    #[test]
    fn refuses_invalid_json_and_handles_missing_file() {
        let p = tmp();
        std::fs::write(&p, "{ not json").unwrap();
        assert!(install(&p, Path::new("a/agentdock.exe")).is_err());
        assert_eq!(
            std::fs::read_to_string(&p).unwrap(),
            "{ not json",
            "untouched"
        );
        assert!(status(&p, Path::new("a/agentdock.exe")).error.is_some());

        let p2 = tmp();
        std::fs::remove_file(&p2).ok();
        let r = install(&p2, Path::new("a/agentdock.exe")).unwrap();
        assert!(r.backup_path.is_none());
        assert!(p2.exists());
        uninstall(&p2, Path::new("a/agentdock.exe")).unwrap();
        let v: Value = serde_json::from_str(&std::fs::read_to_string(&p2).unwrap()).unwrap();
        assert_eq!(v, json!({}));
    }
}
