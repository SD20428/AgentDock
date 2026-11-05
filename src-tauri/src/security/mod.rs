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
    fn strips_ansi() {
        let s = "\x1b[32mOK\x1b[0m done\x1b]0;title\x07!\r\n";
        assert_eq!(strip_ansi(s), "OK done!\n\n");
    }
}
