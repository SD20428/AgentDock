//! LogBook: per-session, line-oriented log for the Training view.
//!
//! Fed from the same collection paths as everything else (process output and
//! the followed log file); it never starts or re-reads anything itself.
//!
//! * Lines are ANSI-stripped and secret-masked; JSON records keep a masked
//!   parsed copy, CSV rows are mapped onto the header, TensorBoard records are
//!   represented by their parsed scalars (binary data is never shown as text).
//! * Carriage-return progress (tqdm style) keeps only the last state of a line;
//!   the unfinished line is exposed separately as `partial`.
//! * A structured record (JSON object) that already arrived from the other
//!   origin (process output vs log file) within the recent window is not
//!   stored twice (`deduped` counts them). Plain text lines are never dropped.
//! * Bounded by line count and bytes; evicted lines are counted (`dropped`), so
//!   a viewer can tell it missed something.
//! * Lives in memory with the session. Nothing here is persisted (raw output is
//!   not stored by policy; only the optional masked output tail is).

use std::collections::VecDeque;

use serde::Serialize;
use serde_json::{Map, Value};

use crate::security::{mask_json, mask_secrets, strip_ansi};

pub const MAX_LINES: usize = 5000;
pub const MAX_BYTES: usize = 2 * 1024 * 1024;
const MAX_LINE_CHARS: usize = 4000;
const DEDUP_WINDOW: usize = 256;

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct LogLine {
    pub seq: u64,
    pub t: String,
    /// stdout | stderr | terminal | file | tensorboard | agentdock
    pub source: &'static str,
    /// text | json | csv | metrics | notice
    pub kind: &'static str,
    pub text: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fields: Option<Value>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Origin {
    Process,
    File,
}

/// Pairs identical *structured records* (JSON objects, CSV rows) arriving from
/// the two origins of one session — process output and the followed log file
/// (e.g. a script that prints a record and also appends it to its log, or
/// `tee`). Each record from one origin cancels at most one pending identical
/// record from the other origin within a recent window. Records repeated
/// within the same origin and plain text lines are never removed.
#[derive(Default)]
pub struct PairWindow {
    process: VecDeque<String>,
    file: VecDeque<String>,
    pub paired: u64,
}

impl PairWindow {
    /// `from_process` = the line comes from process output (else from the file).
    /// Returns false when the line is the counterpart of a record already
    /// accepted from the other origin.
    pub fn accept(&mut self, from_process: bool, line: &str) -> bool {
        let key = line.trim();
        if !is_record(key) {
            return true;
        }
        let (mine, other) = if from_process {
            (&mut self.process, &mut self.file)
        } else {
            (&mut self.file, &mut self.process)
        };
        if let Some(pos) = other.iter().position(|t| t == key) {
            other.remove(pos);
            self.paired += 1;
            return false;
        }
        mine.push_back(key.to_string());
        if mine.len() > DEDUP_WINDOW {
            mine.pop_front();
        }
        true
    }
}

/// A structured record: a JSON object line. (CSV rows only come from files.)
fn is_record(t: &str) -> bool {
    t.starts_with('{')
        && t.ends_with('}')
        && serde_json::from_str::<Value>(t).is_ok_and(|v| v.is_object())
}

#[derive(Default)]
pub struct LogBook {
    lines: VecDeque<LogLine>,
    bytes: usize,
    next_seq: u64,
    pub dropped: u64,
    pub deduped: u64,
    /// Unfinished line per process stream (terminal/stdout, stderr).
    partial_out: String,
    partial_err: String,
    pairs: PairWindow,
    csv_header: Option<Vec<String>>,
}

impl LogBook {
    pub fn first_seq(&self) -> u64 {
        self.lines.front().map(|l| l.seq).unwrap_or(self.next_seq)
    }

    pub fn next_seq(&self) -> u64 {
        self.next_seq
    }

    /// Lines with `seq >= after`, at most `limit`.
    pub fn since(&self, after: u64, limit: usize) -> Vec<LogLine> {
        self.lines
            .iter()
            .filter(|l| l.seq >= after)
            .take(limit)
            .cloned()
            .collect()
    }

    /// Current unfinished line (e.g. a progress bar redrawn with `\r`).
    pub fn partial(&self) -> Option<String> {
        let p = strip_ansi(last_cr_segment(&self.partial_out));
        let p = p.trim_end();
        (!p.trim().is_empty()).then(|| mask_secrets(&clip(p)))
    }

    /// Terminal (PTY) text: may contain ANSI and `\r` redraws.
    pub fn push_terminal(&mut self, text: &str) {
        // CR handling first (strip_ansi drops control characters incl. CR);
        // the raw tail is kept so escape sequences split across chunks survive.
        let mut buf = std::mem::take(&mut self.partial_out);
        buf.push_str(text);
        while let Some(i) = buf.find('\n') {
            let line: String = buf.drain(..=i).collect();
            let line = strip_ansi(last_cr_segment(line.trim_end_matches(['\n', '\r'])));
            self.add_text("terminal", Origin::Process, &line);
        }
        if buf.len() > MAX_LINE_CHARS * 4 {
            buf = last_cr_segment(&buf).to_string();
            if buf.len() > MAX_LINE_CHARS * 4 {
                buf.clear();
            }
        }
        self.partial_out = buf;
    }

    /// One complete stdout line from a pipe.
    pub fn push_stdout_line(&mut self, line: &str) {
        let line = strip_ansi(last_cr_segment(line.trim_end_matches(['\n', '\r'])));
        self.add_text("stdout", Origin::Process, &line);
    }

    /// Raw stderr chunk from a pipe.
    pub fn push_stderr(&mut self, text: &str) {
        let mut buf = std::mem::take(&mut self.partial_err);
        buf.push_str(text);
        while let Some(i) = buf.find('\n') {
            let line: String = buf.drain(..=i).collect();
            let line = strip_ansi(last_cr_segment(line.trim_end_matches(['\n', '\r'])));
            self.add_text("stderr", Origin::Process, &line);
        }
        if buf.len() > MAX_LINE_CHARS * 4 {
            buf.clear();
        }
        self.partial_err = buf;
    }

    /// Flush unfinished process lines (process exit).
    pub fn flush(&mut self) {
        let out = std::mem::take(&mut self.partial_out);
        let line = strip_ansi(last_cr_segment(out.trim_end_matches(['\n', '\r'])));
        self.add_text("terminal", Origin::Process, &line);
        let err = std::mem::take(&mut self.partial_err);
        let line = strip_ansi(last_cr_segment(err.trim_end_matches(['\n', '\r'])));
        self.add_text("stderr", Origin::Process, &line);
    }

    /// One line of the followed JSONL / CSV / text log file.
    pub fn push_file_line(&mut self, line: &str, csv: bool) {
        let line = line.trim_end_matches(['\n', '\r']);
        if line.trim().is_empty() {
            return;
        }
        if csv {
            let cells = split_csv(line);
            match &self.csv_header {
                None => {
                    self.csv_header = Some(cells.iter().map(|c| c.trim().to_string()).collect());
                    self.add(
                        "file",
                        "notice",
                        format!("CSV 헤더: {}", mask_secrets(line)),
                        None,
                    );
                }
                Some(h) => {
                    let mut m = Map::new();
                    for (k, v) in h.iter().zip(cells.iter()) {
                        let v = v.trim();
                        let val = v
                            .parse::<f64>()
                            .ok()
                            .and_then(serde_json::Number::from_f64)
                            .map(Value::Number)
                            .unwrap_or_else(|| Value::String(v.to_string()));
                        m.insert(k.clone(), val);
                    }
                    let mut fields = Value::Object(m);
                    mask_json(&mut fields);
                    let text = mask_secrets(line);
                    self.add("file", "csv", text, Some(fields));
                }
            }
            return;
        }
        self.add_text("file", Origin::File, line);
    }

    /// The followed file was truncated or replaced; reading restarts at 0.
    pub fn file_reset(&mut self, reason: &str) {
        self.csv_header = None;
        self.add("file", "notice", reason.to_string(), None);
    }

    pub fn notice(&mut self, source: &'static str, text: &str) {
        self.add(source, "notice", text.to_string(), None);
    }

    /// Parsed TensorBoard scalars of one step.
    pub fn push_metrics(&mut self, payload: &Map<String, Value>) {
        let mut parts = Vec::new();
        for (k, v) in payload {
            match v {
                Value::Number(n) => parts.push(format!("{k}={n}")),
                Value::String(s) if s.len() < 80 => parts.push(format!("{k}={s}")),
                _ => {}
            }
        }
        let mut fields = Value::Object(payload.clone());
        mask_json(&mut fields);
        self.add(
            "tensorboard",
            "metrics",
            mask_secrets(&parts.join("  ")),
            Some(fields),
        );
    }

    fn add_text(&mut self, source: &'static str, origin: Origin, line: &str) {
        if line.trim().is_empty() {
            return;
        }
        // Only structured records seen from both origins are paired; plain
        // text is never removed for being identical to another line.
        if !self.pairs.accept(origin == Origin::Process, line) {
            self.deduped += 1;
            return;
        }
        let text = mask_secrets(&clip(line));
        let trimmed = line.trim();
        let parsed = (trimmed.starts_with('{') && trimmed.ends_with('}'))
            .then(|| serde_json::from_str::<Value>(trimmed).ok())
            .flatten()
            .filter(Value::is_object);
        match parsed {
            Some(mut v) => {
                // JSON keys are quoted, which the text masker does not see:
                // show the record re-serialised from the masked value.
                mask_json(&mut v);
                self.add(source, "json", v.to_string(), Some(v));
            }
            None => self.add(source, "text", text, None),
        }
    }

    fn add(
        &mut self,
        source: &'static str,
        kind: &'static str,
        text: String,
        fields: Option<Value>,
    ) {
        let size = text.len() + fields.as_ref().map(|f| f.to_string().len()).unwrap_or(0) + 64;
        self.lines.push_back(LogLine {
            seq: self.next_seq,
            t: crate::core::event::now_rfc3339(),
            source,
            kind,
            text,
            fields,
        });
        self.next_seq += 1;
        self.bytes += size;
        while self.lines.len() > MAX_LINES || (self.bytes > MAX_BYTES && self.lines.len() > 1) {
            if let Some(old) = self.lines.pop_front() {
                self.bytes = self.bytes.saturating_sub(
                    old.text.len()
                        + old
                            .fields
                            .as_ref()
                            .map(|f| f.to_string().len())
                            .unwrap_or(0)
                        + 64,
                );
                self.dropped += 1;
            }
        }
    }
}

fn last_cr_segment(s: &str) -> &str {
    // "\r" redraws the line: the text after the last non-trailing CR is what is visible.
    let s = s.trim_end_matches('\r');
    match s.rfind('\r') {
        Some(i) => &s[i + 1..],
        None => s,
    }
}

fn clip(s: &str) -> String {
    if s.chars().count() <= MAX_LINE_CHARS {
        s.to_string()
    } else {
        let mut out: String = s.chars().take(MAX_LINE_CHARS).collect();
        out.push_str(" …(잘림)");
        out
    }
}

/// Minimal CSV split (double quotes, `""` escapes).
fn split_csv(line: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quoted = false;
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' if quoted && chars.peek() == Some(&'"') => {
                cur.push('"');
                chars.next();
            }
            '"' => quoted = !quoted,
            ',' if !quoted => out.push(std::mem::take(&mut cur)),
            _ => cur.push(c),
        }
    }
    out.push(cur);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terminal_lines_and_progress() {
        let mut b = LogBook::default();
        b.push_terminal("\x1b[32mepoch 1\x1b[0m\r\nprog 10%\rprog 50%");
        assert_eq!(b.since(0, 10).len(), 1);
        assert_eq!(b.since(0, 10)[0].text, "epoch 1");
        assert_eq!(b.partial().as_deref(), Some("prog 50%"));
        b.push_terminal("\rprog 100%\r\n");
        let l = b.since(0, 10);
        assert_eq!(l[1].text, "prog 100%");
        assert!(b.partial().is_none());
    }

    #[test]
    fn json_and_masking() {
        let mut b = LogBook::default();
        b.push_stdout_line("{\"epoch\":1,\"loss\":0.5,\"token\":\"abc123\"}\n");
        let l = &b.since(0, 1)[0];
        assert_eq!(l.kind, "json");
        assert!(!l.text.contains("abc123"));
        assert!(!l.fields.as_ref().unwrap().to_string().contains("abc123"));
        assert_eq!(l.fields.as_ref().unwrap()["loss"], 0.5);
    }

    #[test]
    fn csv_rows_map_to_header_and_reset() {
        let mut b = LogBook::default();
        b.push_file_line("epoch,loss,note", true);
        b.push_file_line("1,0.9,\"a,b\"", true);
        let l = b.since(0, 10);
        assert_eq!(l[0].kind, "notice");
        assert_eq!(l[1].kind, "csv");
        assert_eq!(l[1].fields.as_ref().unwrap()["loss"], 0.9);
        assert_eq!(l[1].fields.as_ref().unwrap()["note"], "a,b");
        b.file_reset("truncated");
        b.push_file_line("epoch,loss", true);
        assert_eq!(
            b.since(0, 10).last().unwrap().kind,
            "notice",
            "header read again"
        );
    }

    #[test]
    fn same_line_from_stdout_and_file_kept_once() {
        let mut b = LogBook::default();
        b.push_stdout_line("{\"step\":1}");
        b.push_file_line("{\"step\":1}", false);
        b.push_file_line("{\"step\":2}", false);
        b.push_stdout_line("{\"step\":2}");
        assert_eq!(b.since(0, 10).len(), 2);
        assert_eq!(b.deduped, 2);
        // A genuinely repeated line from the same origin is kept.
        b.push_stdout_line("{\"step\":2}");
        assert_eq!(b.since(0, 10).len(), 3);
        // Identical plain text from both origins is kept (different log lines).
        b.push_stdout_line("epoch done");
        b.push_file_line("epoch done", false);
        assert_eq!(b.since(0, 10).len(), 5);
    }

    #[test]
    fn bounded_and_gap_visible() {
        let mut b = LogBook::default();
        for i in 0..(MAX_LINES + 10) {
            b.push_stdout_line(&format!("line {i}"));
        }
        assert_eq!(b.since(0, usize::MAX).len(), MAX_LINES);
        assert_eq!(b.dropped, 10);
        assert_eq!(b.first_seq(), 10);
        assert_eq!(
            b.since(b.next_seq() - 1, 10)[0].text,
            format!("line {}", MAX_LINES + 9)
        );
    }
}
