//! Security helpers: secret masking and ANSI stripping for anything that is
//! persisted or summarised from terminal output.

use std::sync::OnceLock;

use regex::Regex;

fn secret_patterns() -> &'static [Regex] {
    static PATTERNS: OnceLock<Vec<Regex>> = OnceLock::new();
    PATTERNS.get_or_init(|| {
        [
            // Provider style API keys
            r"sk-ant-[A-Za-z0-9_\-]{8,}",
            r"sk-[A-Za-z0-9_\-]{16,}",
            r"gh[pousr]_[A-Za-z0-9]{20,}",
            r"github_pat_[A-Za-z0-9_]{20,}",
            r"AKIA[0-9A-Z]{16}",
            r"xox[baprs]-[A-Za-z0-9\-]{10,}",
            r"AIza[0-9A-Za-z_\-]{30,}",
            // Authorization headers
            r"(?i)bearer\s+[A-Za-z0-9._\-~+/]{12,}=*",
            // JWT
            r"eyJ[A-Za-z0-9_\-]{8,}\.[A-Za-z0-9_\-]{8,}\.[A-Za-z0-9_\-]{8,}",
        ]
        .iter()
        .map(|p| Regex::new(p).expect("valid regex"))
        .collect()
    })
}

fn kv_pattern() -> &'static Regex {
    static P: OnceLock<Regex> = OnceLock::new();
    P.get_or_init(|| {
        Regex::new(
            r#"(?i)\b([A-Za-z0-9_]*(?:password|passwd|pwd|secret|token|api[_-]?key|access[_-]?key)[A-Za-z0-9_]*)(\s*[=:]\s*)("[^"]*"|'[^']*'|[^\s"']+)"#,
        )
        .expect("valid regex")
    })
}

pub const MASK: &str = "***MASKED***";

/// Replace likely credentials with a mask.
pub fn mask_secrets(input: &str) -> String {
    let mut out = kv_pattern()
        .replace_all(input, |c: &regex::Captures| {
            format!("{}{}{}", &c[1], &c[2], MASK)
        })
        .into_owned();
    for re in secret_patterns() {
        out = re.replace_all(&out, MASK).into_owned();
    }
    out
}

/// Object keys whose string values are credentials as a whole
/// (`{"password": "hunter2"}`), even when the value itself looks harmless.
pub fn is_sensitive_key(key: &str) -> bool {
    let k = key.to_ascii_lowercase().replace('-', "_");
    const PARTS: [&str; 13] = [
        "password",
        "passwd",
        "passphrase",
        "secret",
        "api_key",
        "apikey",
        "access_key",
        "accesskey",
        "private_key",
        "privatekey",
        "authorization",
        "credential",
        "cookie",
    ];
    PARTS.iter().any(|p| k.contains(p))
        || k == "pwd"
        || k.ends_with("_pwd")
        // `token`, `access_token`, `githubToken`; not `tokens` / `max_tokens` (counts).
        || k.ends_with("token")
}

/// Mask credentials inside an event payload in place, recursively.
///
/// * every string (in objects and arrays, at any depth) goes through [`mask_secrets`];
/// * a string under a sensitive key ([`is_sensitive_key`]) is replaced by [`MASK`] entirely,
///   including strings nested in objects/arrays below that key;
/// * numbers, booleans and null are kept, and no key is added or removed, so the event
///   still validates against the schema and numeric fields (`exit_code`, `progress`,
///   `input_tokens`, ...) keep working.
///
/// Idempotent: masking an already masked payload changes nothing.
pub fn mask_json(value: &mut serde_json::Value) {
    mask_json_inner(value, false);
}

fn mask_json_inner(value: &mut serde_json::Value, sensitive: bool) {
    use serde_json::Value;
    match value {
        Value::String(s) => {
            if sensitive {
                if s.as_str() != MASK {
                    *s = MASK.to_string();
                }
            } else {
                let m = mask_secrets(s);
                if m != *s {
                    *s = m;
                }
            }
        }
        Value::Array(items) => {
            for v in items {
                mask_json_inner(v, sensitive);
            }
        }
        Value::Object(map) => {
            for (k, v) in map.iter_mut() {
                mask_json_inner(v, sensitive || is_sensitive_key(k));
            }
        }
        Value::Null | Value::Bool(_) | Value::Number(_) => {}
    }
}

/// Remove ANSI/VT escape sequences (CSI, OSC, single-char escapes) and C0
/// controls except newline and tab.
pub fn strip_ansi(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\x1b' {
            match chars.peek() {
                Some('[') => {
                    chars.next();
                    // CSI: parameters until a final byte in 0x40..=0x7E
                    for n in chars.by_ref() {
                        if ('\x40'..='\x7e').contains(&n) {
                            break;
                        }
                    }
                }
                Some(']') => {
                    chars.next();
                    // OSC: until BEL or ST (ESC \)
                    while let Some(n) = chars.next() {
                        if n == '\x07' {
                            break;
                        }
                        if n == '\x1b' {
                            if chars.peek() == Some(&'\\') {
                                chars.next();
                            }
                            break;
                        }
                    }
                }
                Some(_) => {
                    chars.next();
                }
                None => {}
            }
        } else if c == '\n' || c == '\t' || !c.is_control() {
            out.push(c);
        } else if c == '\r' {
            // treat CR as line boundary for summaries
            out.push('\n');
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn masks_common_secrets() {
        let s = "key sk-ant-api03-abcdefghijklmnop and ghp_abcdefghijklmnopqrstuvwxyz123456";
        let m = mask_secrets(s);
        assert!(!m.contains("abcdefghijklmnop"));
        assert!(m.contains(MASK));
        let m = mask_secrets("PASSWORD=hunter2 user=bob");
        assert_eq!(m, format!("PASSWORD={MASK} user=bob"));
        let m = mask_secrets("Authorization: Bearer abcdefghijklmnop.qrstu");
        assert!(!m.contains("abcdefghijklmnop"));
        let m = mask_secrets("$env:OPENAI_API_KEY = 'xyz123'");
        assert!(!m.contains("xyz123"), "{m}");
    }

    #[test]
    fn leaves_plain_text() {
        assert_eq!(mask_secrets("hello world 123"), "hello world 123");
    }

    #[test]
    fn masks_json_payload_recursively() {
        use serde_json::json;
        let mut p = json!({
            "summary": "Bash: export OPENAI_API_KEY=sk-abcdefghijklmnopqrstuv",
            "password": "hunter2",
            "githubToken": "plain-looking",
            "auth": {"api-key": ["k1", {"x": "k2"}], "retries": 3},
            "args": ["--token", "Bearer abcdefghijklmnop.qrstu", "ok"],
            "exit_code": 7, "progress": 0.5, "success": false, "error": null,
            "input_tokens": 1234, "max_tokens": "4096",
            "secret_count": 2,
        });
        mask_json(&mut p);
        let text = p.to_string();
        for raw in [
            "hunter2",
            "plain-looking",
            "k1",
            "k2",
            "abcdefghijklmnop",
            "sk-abc",
        ] {
            assert!(!text.contains(raw), "{raw} leaked: {text}");
        }
        assert_eq!(p["password"], MASK);
        assert_eq!(p["githubToken"], MASK);
        assert_eq!(p["auth"]["api-key"][1]["x"], MASK);
        assert_eq!(p["auth"]["retries"], 3);
        assert_eq!(p["args"][0], "--token");
        assert_eq!(p["args"][2], "ok");
        // Non-string scalars and the key set are unchanged.
        assert_eq!(p["exit_code"], 7);
        assert_eq!(p["progress"], 0.5);
        assert_eq!(p["success"], false);
        assert!(p["error"].is_null());
        assert_eq!(p["input_tokens"], 1234);
        assert_eq!(p["max_tokens"], "4096");
        assert_eq!(p["secret_count"], 2);
        let before = p.clone();
        mask_json(&mut p);
        assert_eq!(p, before, "idempotent");
    }

    #[test]
    fn strips_ansi() {
        let s = "\x1b[32mOK\x1b[0m done\x1b]0;title\x07!\r\n";
        assert_eq!(strip_ansi(s), "OK done!\n\n");
    }
}
