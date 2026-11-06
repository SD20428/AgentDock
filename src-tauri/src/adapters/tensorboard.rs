//! TensorBoard event log adapter (FR-07 #3).
//!
//! Follows `events.out.tfevents.*` files (TFRecord framing + `tensorflow.Event`
//! protobuf) and turns scalar summaries into `training.progress` payloads.
//! No TensorFlow/protobuf dependency: the few fields needed are decoded by hand.
//!
//! * Scalars written by PyTorch's `SummaryWriter` (`simple_value`) and by TF2
//!   (`tensor` with exactly one float/double value) are read. Histograms,
//!   images, text etc. are skipped.
//! * Values are grouped by `step`; one payload is produced per step once a
//!   later step arrives or the writer has been quiet for one poll.
//! * Tag names are mapped with [`canonical_metric`]; raw values stay in
//!   `payload.metrics`. TensorBoard logs carry no total epoch/step count, so
//!   unless a tag reports one, progress stays null (no fake percentage).
//! * Only records written after the session started are read (files present at
//!   start are followed from their length at that time).
//! * Records with a bad CRC are counted as errors and skipped.

use std::collections::HashMap;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use serde_json::{Map, Value};

use super::training_csv::metrics_payload;

const MAX_RECORD: u64 = 64 * 1024 * 1024;
const MAX_READ_PER_POLL: u64 = 8 * 1024 * 1024;
const MAX_SCAN_DEPTH: usize = 4;
const MAX_SCAN_ENTRIES: usize = 5000;

// ---------------------------------------------------------------- CRC32C ----

fn crc32c(data: &[u8]) -> u32 {
    static TABLE: std::sync::OnceLock<[u32; 256]> = std::sync::OnceLock::new();
    let t = TABLE.get_or_init(|| {
        let mut t = [0u32; 256];
        for (i, e) in t.iter_mut().enumerate() {
            let mut c = i as u32;
            for _ in 0..8 {
                c = if c & 1 != 0 {
                    0x82F6_3B78 ^ (c >> 1)
                } else {
                    c >> 1
                };
            }
            *e = c;
        }
        t
    });
    let mut c = !0u32;
    for b in data {
        c = t[((c ^ *b as u32) & 0xff) as usize] ^ (c >> 8);
    }
    !c
}

pub fn masked_crc(data: &[u8]) -> u32 {
    let c = crc32c(data);
    (c.rotate_right(15)).wrapping_add(0xa282_ead8)
}

// ------------------------------------------------------------- TFRecord ----

/// Incremental TFRecord reader: feed bytes, take complete records.
#[derive(Default)]
pub struct RecordReader {
    buf: Vec<u8>,
}

impl RecordReader {
    pub fn push(&mut self, bytes: &[u8]) {
        self.buf.extend_from_slice(bytes);
    }

    pub fn clear(&mut self) {
        self.buf.clear();
    }

    /// `Ok(None)`: need more bytes. `Err`: a corrupt record was dropped.
    pub fn next_record(&mut self) -> Result<Option<Vec<u8>>, String> {
        if self.buf.len() < 12 {
            return Ok(None);
        }
        let len_bytes: [u8; 8] = self.buf[0..8].try_into().unwrap();
        let len_crc = u32::from_le_bytes(self.buf[8..12].try_into().unwrap());
        if masked_crc(&len_bytes) != len_crc {
            // Framing lost: nothing after this point can be trusted.
            self.buf.clear();
            return Err("bad length CRC".into());
        }
        let len = u64::from_le_bytes(len_bytes);
        if len > MAX_RECORD {
            self.buf.clear();
            return Err(format!("record too large ({len} bytes)"));
        }
        let total = 12 + len as usize + 4;
        if self.buf.len() < total {
            return Ok(None);
        }
        let data = self.buf[12..12 + len as usize].to_vec();
        let data_crc = u32::from_le_bytes(self.buf[total - 4..total].try_into().unwrap());
        self.buf.drain(..total);
        if masked_crc(&data) != data_crc {
            return Err("bad data CRC".into());
        }
        Ok(Some(data))
    }
}

/// Frame `data` as one TFRecord (used by tests and fixtures).
pub fn frame_record(data: &[u8]) -> Vec<u8> {
    let len = (data.len() as u64).to_le_bytes();
    let mut out = Vec::with_capacity(data.len() + 16);
    out.extend_from_slice(&len);
    out.extend_from_slice(&masked_crc(&len).to_le_bytes());
    out.extend_from_slice(data);
    out.extend_from_slice(&masked_crc(data).to_le_bytes());
    out
}

// ------------------------------------------------------------- protobuf ----

enum Field<'a> {
    Varint(u64),
    Fixed64([u8; 8]),
    Bytes(&'a [u8]),
    Fixed32([u8; 4]),
}

struct Proto<'a> {
    data: &'a [u8],
    pos: usize,
}

fn read_varint(data: &[u8], pos: &mut usize) -> Option<u64> {
    let mut v = 0u64;
    for shift in (0..64).step_by(7) {
        let b = *data.get(*pos)?;
        *pos += 1;
        v |= ((b & 0x7f) as u64) << shift;
        if b & 0x80 == 0 {
            return Some(v);
        }
    }
    None
}

impl<'a> Proto<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }
}

impl<'a> Iterator for Proto<'a> {
    /// `(field number, value)`; iteration stops at the first malformed field.
    type Item = (u64, Field<'a>);

    fn next(&mut self) -> Option<Self::Item> {
        if self.pos >= self.data.len() {
            return None;
        }
        let key = read_varint(self.data, &mut self.pos)?;
        let field = key >> 3;
        let f = match key & 7 {
            0 => Field::Varint(read_varint(self.data, &mut self.pos)?),
            1 => {
                let b = self.data.get(self.pos..self.pos + 8)?;
                self.pos += 8;
                Field::Fixed64(b.try_into().ok()?)
            }
            2 => {
                let n = read_varint(self.data, &mut self.pos)? as usize;
                let end = self.pos.checked_add(n)?;
                let b = self.data.get(self.pos..end)?;
                self.pos = end;
                Field::Bytes(b)
            }
            5 => {
                let b = self.data.get(self.pos..self.pos + 4)?;
                self.pos += 4;
                Field::Fixed32(b.try_into().ok()?)
            }
            _ => return None,
        };
        Some((field, f))
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct TbEvent {
    pub wall_time: Option<f64>,
    pub step: i64,
    pub scalars: Vec<(String, f64)>,
}

const DT_FLOAT: u64 = 1;
const DT_DOUBLE: u64 = 2;

/// Scalar value of a `TensorProto`, only if it holds exactly one float/double.
fn tensor_scalar(data: &[u8]) -> Option<f64> {
    let mut dtype = 0;
    let mut values: Vec<f64> = vec![];
    let mut content: Option<&[u8]> = None;
    for (n, f) in Proto::new(data) {
        match (n, f) {
            (1, Field::Varint(v)) => dtype = v,
            (4, Field::Bytes(b)) => content = Some(b),
            (5, Field::Fixed32(b)) => values.push(f32::from_le_bytes(b) as f64),
            (5, Field::Bytes(b)) => values.extend(
                b.as_chunks::<4>()
                    .0
                    .iter()
                    .map(|c| f32::from_le_bytes(*c) as f64),
            ),
            (6, Field::Fixed64(b)) => values.push(f64::from_le_bytes(b)),
            (6, Field::Bytes(b)) => {
                values.extend(b.as_chunks::<8>().0.iter().map(|c| f64::from_le_bytes(*c)))
            }
            _ => {}
        }
    }
    if let Some(c) = content {
        match (dtype, c.len()) {
            (DT_FLOAT, 4) => values.push(f32::from_le_bytes(c.try_into().unwrap()) as f64),
            (DT_DOUBLE, 8) => values.push(f64::from_le_bytes(c.try_into().unwrap())),
            _ => return None,
        }
    }
    if !matches!(dtype, DT_FLOAT | DT_DOUBLE) || values.len() != 1 {
        return None;
    }
    values.pop()
}

fn summary_value(data: &[u8]) -> Option<(String, f64)> {
    let mut tag = None;
    let mut value = None;
    for (n, f) in Proto::new(data) {
        match (n, f) {
            (1, Field::Bytes(b)) => tag = Some(String::from_utf8_lossy(b).into_owned()),
            (2, Field::Fixed32(b)) => value = Some(f32::from_le_bytes(b) as f64),
            (8, Field::Bytes(b)) if value.is_none() => value = tensor_scalar(b),
            _ => {}
        }
    }
    let tag = tag.filter(|t| !t.is_empty())?;
    value.filter(|v| v.is_finite()).map(|v| (tag, v))
}

/// Decode one `tensorflow.Event`. Events without scalars return an empty list.
pub fn parse_event(data: &[u8]) -> Option<TbEvent> {
    let mut ev = TbEvent {
        wall_time: None,
        step: 0,
        scalars: vec![],
    };
    for (n, f) in Proto::new(data) {
        match (n, f) {
            (1, Field::Fixed64(b)) => ev.wall_time = Some(f64::from_le_bytes(b)),
            (2, Field::Varint(v)) => ev.step = v as i64,
            (5, Field::Bytes(summary)) => {
                for (sn, sf) in Proto::new(summary) {
                    if let (1, Field::Bytes(v)) = (sn, sf) {
                        if let Some(s) = summary_value(v) {
                            ev.scalars.push(s);
                        }
                    }
                }
            }
            _ => {}
        }
    }
    Some(ev)
}

// ------------------------------------------------------------- follower ----

pub fn is_event_file(p: &Path) -> bool {
    p.file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.contains("tfevents"))
}

/// Event files under `root` (the file itself, or a log directory scanned a few
/// levels deep — e.g. `runs/<run>/events…`, `lightning_logs/version_0/events…`).
pub fn find_event_files(root: &Path) -> Vec<(PathBuf, SystemTime, u64)> {
    let mut out = vec![];
    if root.is_file() {
        if let Ok(m) = root.metadata() {
            out.push((
                root.to_path_buf(),
                m.modified().unwrap_or(SystemTime::UNIX_EPOCH),
                m.len(),
            ));
        }
        return out;
    }
    let mut stack = vec![(root.to_path_buf(), 0usize)];
    let mut seen = 0usize;
    while let Some((dir, depth)) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&dir) else {
            continue;
        };
        for e in rd.flatten() {
            seen += 1;
            if seen > MAX_SCAN_ENTRIES {
                return out;
            }
            let Ok(ft) = e.file_type() else { continue };
            let p = e.path();
            if ft.is_dir() && depth < MAX_SCAN_DEPTH {
                stack.push((p, depth + 1));
            } else if ft.is_file() && is_event_file(&p) {
                if let Ok(m) = e.metadata() {
                    out.push((p, m.modified().unwrap_or(SystemTime::UNIX_EPOCH), m.len()));
                }
            }
        }
    }
    out
}

/// Scalars collected for one step: (step, wall time, [(tag, value)]).
type PendingStep = (i64, Option<f64>, Vec<(String, f64)>);

pub struct TensorBoardFollower {
    root: PathBuf,
    baseline: HashMap<PathBuf, u64>,
    current: Option<PathBuf>,
    offset: u64,
    reader: RecordReader,
    pending: Option<PendingStep>,
    pub errors: u64,
}

impl TensorBoardFollower {
    /// Remembers the size of every event file that already exists, so only new
    /// records are read.
    pub fn new(root: impl Into<PathBuf>) -> Self {
        let root = root.into();
        let baseline = find_event_files(&root)
            .into_iter()
            .map(|(p, _, len)| (p, len))
            .collect();
        Self {
            root,
            baseline,
            current: None,
            offset: 0,
            reader: RecordReader::default(),
            pending: None,
            errors: 0,
        }
    }

    pub fn current_file(&self) -> Option<&Path> {
        self.current.as_deref()
    }

    fn flush(&mut self, out: &mut Vec<Map<String, Value>>) {
        let Some((step, wall, mut scalars)) = self.pending.take() else {
            return;
        };
        scalars.push(("step".into(), step as f64));
        if let Some(mut p) = metrics_payload(scalars.iter().map(|(k, v)| (k.as_str(), *v))) {
            if let Some(m) = p.get_mut("metrics").and_then(Value::as_object_mut) {
                m.remove("step");
            }
            if let Some(w) = wall {
                p.insert("wall_time".into(), Value::from(w));
            }
            p.insert(
                "tb_file".into(),
                Value::String(
                    self.current
                        .as_ref()
                        .and_then(|c| c.file_name())
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default(),
                ),
            );
            out.push(p);
        }
    }

    fn select_file(&mut self, out: &mut Vec<Map<String, Value>>) {
        let newest = find_event_files(&self.root)
            .into_iter()
            .max_by(|a, b| a.1.cmp(&b.1).then_with(|| a.0.cmp(&b.0)))
            .map(|(p, _, _)| p);
        if let Some(p) = newest.filter(|n| Some(n) != self.current.as_ref()) {
            self.flush(out);
            self.offset = self.baseline.get(&p).copied().unwrap_or(0);
            self.reader.clear();
            self.current = Some(p);
        }
    }

    /// Read new records. Returns one payload per completed step.
    pub fn poll(&mut self) -> Vec<Map<String, Value>> {
        let mut out = vec![];
        self.select_file(&mut out);
        let Some(path) = self.current.clone() else {
            return out;
        };
        let mut buf = Vec::new();
        if let Ok(mut f) = File::open(&path) {
            let len = f.metadata().map(|m| m.len()).unwrap_or(0);
            if len < self.offset {
                // Truncated / rewritten.
                self.offset = 0;
                self.reader.clear();
            }
            if len > self.offset && f.seek(SeekFrom::Start(self.offset)).is_ok() {
                let _ = (&mut f).take(MAX_READ_PER_POLL).read_to_end(&mut buf);
            }
        }
        if buf.is_empty() {
            // Quiet writer: the last step is complete.
            self.flush(&mut out);
            return out;
        }
        self.offset += buf.len() as u64;
        self.reader.push(&buf);
        loop {
            match self.reader.next_record() {
                Ok(None) => break,
                Ok(Some(rec)) => {
                    let Some(ev) = parse_event(&rec) else {
                        self.errors += 1;
                        continue;
                    };
                    if ev.scalars.is_empty() {
                        continue;
                    }
                    if self.pending.as_ref().is_some_and(|(s, _, _)| *s != ev.step) {
                        self.flush(&mut out);
                    }
                    let entry = self
                        .pending
                        .get_or_insert_with(|| (ev.step, ev.wall_time, vec![]));
                    entry.1 = ev.wall_time.or(entry.1);
                    for (tag, v) in ev.scalars {
                        match entry.2.iter_mut().find(|(t, _)| *t == tag) {
                            Some(slot) => slot.1 = v,
                            None => entry.2.push((tag, v)),
                        }
                    }
                }
                Err(_) => self.errors += 1,
            }
        }
        out
    }

    /// Final read: everything pending is emitted.
    pub fn finish(&mut self) -> Vec<Map<String, Value>> {
        let mut out = self.poll();
        self.flush(&mut out);
        out
    }
}

// ---------------------------------------------------------- test encoders ----

/// Minimal protobuf encoders used by tests and the demo fixture.
pub mod encode {
    fn varint(mut v: u64, out: &mut Vec<u8>) {
        while v >= 0x80 {
            out.push((v as u8) | 0x80);
            v >>= 7;
        }
        out.push(v as u8);
    }

    fn bytes_field(n: u64, b: &[u8], out: &mut Vec<u8>) {
        varint(n << 3 | 2, out);
        varint(b.len() as u64, out);
        out.extend_from_slice(b);
    }

    /// `simple_value` scalar (PyTorch SummaryWriter style).
    pub fn simple_value(tag: &str, v: f32) -> Vec<u8> {
        let mut out = vec![];
        bytes_field(1, tag.as_bytes(), &mut out);
        varint(2 << 3 | 5, &mut out);
        out.extend_from_slice(&v.to_le_bytes());
        out
    }

    /// TF2 style scalar: `tensor { dtype: DT_FLOAT, tensor_content }`.
    pub fn tensor_value(tag: &str, v: f32) -> Vec<u8> {
        let mut tensor = vec![];
        varint(1 << 3, &mut tensor);
        varint(1, &mut tensor);
        bytes_field(4, &v.to_le_bytes(), &mut tensor);
        let mut out = vec![];
        bytes_field(1, tag.as_bytes(), &mut out);
        bytes_field(8, &tensor, &mut out);
        out
    }

    pub fn event(wall_time: f64, step: i64, values: &[Vec<u8>]) -> Vec<u8> {
        let mut summary = vec![];
        for v in values {
            bytes_field(1, v, &mut summary);
        }
        let mut out = vec![];
        varint(1 << 3 | 1, &mut out);
        out.extend_from_slice(&wall_time.to_le_bytes());
        varint(2 << 3, &mut out);
        varint(step as u64, &mut out);
        if !values.is_empty() {
            bytes_field(5, &summary, &mut out);
        }
        out
    }

    /// The `file_version` header event every writer starts with.
    pub fn file_version(wall_time: f64) -> Vec<u8> {
        let mut out = vec![];
        varint(1 << 3 | 1, &mut out);
        out.extend_from_slice(&wall_time.to_le_bytes());
        bytes_field(3, b"brain.Event:2", &mut out);
        out
    }
}

#[cfg(test)]
mod tests {
    use super::encode::*;
    use super::*;
    use std::io::Write;

    #[test]
    fn crc_known_values() {
        // CRC-32C check value.
        assert_eq!(crc32c(b"123456789"), 0xE306_9283);
    }

    #[test]
    fn reads_records_incrementally_and_rejects_corruption() {
        let a = frame_record(b"hello");
        let b = frame_record(b"world!");
        let mut r = RecordReader::default();
        r.push(&a[..7]);
        assert_eq!(r.next_record().unwrap(), None);
        r.push(&a[7..]);
        r.push(&b[..3]);
        assert_eq!(r.next_record().unwrap().unwrap(), b"hello");
        assert_eq!(r.next_record().unwrap(), None);
        r.push(&b[3..]);
        assert_eq!(r.next_record().unwrap().unwrap(), b"world!");

        let mut bad = frame_record(b"data");
        let n = bad.len();
        bad[n - 6] ^= 0xff; // flip a data byte
        r.push(&bad);
        r.push(&frame_record(b"next"));
        assert!(r.next_record().is_err());
        assert_eq!(
            r.next_record().unwrap().unwrap(),
            b"next",
            "reader recovers"
        );
    }

    #[test]
    fn decodes_simple_and_tensor_scalars() {
        let ev = parse_event(&event(
            1.5,
            42,
            &[
                simple_value("Loss/train", 0.25),
                tensor_value("Accuracy/val", 0.75),
            ],
        ))
        .unwrap();
        assert_eq!(ev.step, 42);
        assert_eq!(ev.wall_time, Some(1.5));
        assert_eq!(
            ev.scalars,
            vec![("Loss/train".into(), 0.25), ("Accuracy/val".into(), 0.75)]
        );
        assert!(parse_event(&file_version(1.0)).unwrap().scalars.is_empty());
    }

    /// File written by tensorboardX 2.6 `SummaryWriter` (same format as
    /// torch.utils.tensorboard): 5 steps of 3 scalars + a histogram + text.
    #[test]
    fn reads_real_tensorboardx_file() {
        let bytes = include_bytes!("../../tests/fixtures/tensorboardx.tfevents");
        let mut r = RecordReader::default();
        r.push(bytes);
        let mut events = vec![];
        while let Some(rec) = r.next_record().unwrap() {
            events.push(parse_event(&rec).unwrap());
        }
        let scalars: Vec<&TbEvent> = events.iter().filter(|e| !e.scalars.is_empty()).collect();
        assert_eq!(scalars.len(), 15, "histogram and text records are skipped");
        let loss: Vec<(i64, f64)> = scalars
            .iter()
            .flat_map(|e| {
                e.scalars
                    .iter()
                    .filter(|s| s.0 == "Loss/train")
                    .map(|s| (e.step, s.1))
            })
            .collect();
        assert_eq!(loss.len(), 5);
        assert_eq!(loss[0], (1, 1.0));
        assert!((loss[4].1 - 0.2).abs() < 1e-6);

        let dir = std::env::temp_dir().join(format!("agentdock-tbx-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut f = TensorBoardFollower::new(&dir);
        std::fs::write(dir.join("events.out.tfevents.1.x"), bytes).unwrap();
        let out = f.finish();
        assert_eq!(out.len(), 5, "one payload per step");
        assert_eq!(out[4]["step"], 5.0);
        assert!(out[4].get("loss").is_some() && out[4].get("val_loss").is_some());
        assert!(out[4].get("accuracy").is_some());
        assert_eq!(f.errors, 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn follower_groups_by_step_and_reads_only_new_records() {
        let dir = std::env::temp_dir().join(format!("agentdock-tb-{}", uuid::Uuid::new_v4()));
        let run = dir.join("run1");
        std::fs::create_dir_all(&run).unwrap();
        let old = run.join("events.out.tfevents.1.host");
        std::fs::write(
            &old,
            frame_record(&event(0.0, 1, &[simple_value("loss", 9.0)])),
        )
        .unwrap();

        let mut f = TensorBoardFollower::new(&dir);
        assert!(
            f.poll().is_empty(),
            "records from before the start are skipped"
        );

        let mut file = std::fs::OpenOptions::new().append(true).open(&old).unwrap();
        let mut data = vec![];
        for (step, loss, acc) in [(10, 0.9f32, 0.5f32), (20, 0.5, 0.7)] {
            data.extend(frame_record(&event(
                1.0,
                step,
                &[simple_value("train/loss", loss)],
            )));
            data.extend(frame_record(&event(
                1.0,
                step,
                &[simple_value("val/acc", acc)],
            )));
        }
        // Third step only partially written.
        let tail = frame_record(&event(2.0, 30, &[simple_value("train/loss", 0.2)]));
        data.extend(&tail[..5]);
        file.write_all(&data).unwrap();

        let out = f.poll();
        assert_eq!(out.len(), 1, "step 10 complete, step 20 pending");
        assert_eq!(out[0]["step"], 10.0);
        assert_eq!(out[0]["loss"], 0.8999999761581421);
        assert_eq!(out[0]["val_accuracy"], 0.5);
        assert!(out[0]["progress"].is_null(), "no totals => no progress");
        assert!(out[0]["metrics"].get("step").is_none());

        file.write_all(&tail[5..]).unwrap();
        let out = f.poll();
        assert_eq!(out.len(), 1);
        assert_eq!(out[0]["step"], 20.0);
        let out = f.poll();
        assert_eq!(out.len(), 1, "quiet poll flushes step 30");
        assert_eq!(out[0]["step"], 30.0);

        // A newer run file takes over.
        std::thread::sleep(std::time::Duration::from_millis(20));
        let newer = dir.join("run2").join("events.out.tfevents.2.host");
        std::fs::create_dir_all(newer.parent().unwrap()).unwrap();
        let mut d = frame_record(&file_version(3.0));
        d.extend(frame_record(&event(3.0, 1, &[tensor_value("epoch", 1.0)])));
        std::fs::write(&newer, d).unwrap();
        // Make sure mtime ordering is deterministic on coarse file systems.
        let later = SystemTime::now() + std::time::Duration::from_secs(5);
        File::options()
            .write(true)
            .open(&newer)
            .unwrap()
            .set_modified(later)
            .unwrap();
        let out = f.finish();
        assert_eq!(f.current_file(), Some(newer.as_path()));
        assert_eq!(out.len(), 1);
        assert_eq!(out[0]["epoch"], 1.0);
        assert_eq!(f.errors, 0);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
