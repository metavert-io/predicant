//! Every process's output, kept 30 days in MongoDB (`ops_logs`, TTL), readable
//! only with the operator's token (`GET /v1/ops/logs`).
//!
//! The container's start script pipes each process's stdout and stderr through
//! `predicant-gateway logpipe <name>`, which passes every line on to its own
//! stdout (Fly's log, as before) and appends it to `$PREDICANT_LOG_DIR/<name>.log`
//! (rotated to `<name>.log.1` at 2 MB), leaving out noise: wireproxy's
//! `DEBUG: ... peer(...)` WireGuard chatter. The gateway's own log lines are
//! taken as it writes them (`Tee`). The gateway tails the files every 15 s and
//! writes each process's new lines once a minute as one compressed chunk
//! (deflate, about a tenth of the text), after masking RPC keys and credentials.
//! At most `PREDICANT_LOG_DAILY_MB` (default 16) compressed MB a day are
//! written; past that, lines are counted and dropped until the next UTC day.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::io::{BufRead, Read, Seek, SeekFrom, Write};
use std::sync::Mutex;

use axum::extract::{Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use mongodb::bson::{doc, Document};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::state::Shared;

pub const COLLECTION: &str = "ops_logs";
pub const KEEP_DAYS: u64 = 30;
/// logpipe rotates a file at this size.
pub const ROTATE_BYTES: u64 = 2 << 20;
/// A line is cut to this many bytes.
pub const MAX_LINE: usize = 2_000;
/// Lines kept in memory (for reading without MongoDB, and counts).
const RING: usize = 5_000;
/// At most this much of a file is read per pass.
const READ_PER_PASS: u64 = 4 << 20;
/// Buffered lines per process before the oldest are dropped (MongoDB away).
const MAX_BUFFERED: usize = 50_000;

// ---------------------------------------------------------------- masking

/// Hide secrets a line might carry: the configured RPC and MongoDB addresses,
/// key-like query parameters and credentials in URLs.
pub fn mask(s: &str) -> String {
    let mut out = s.to_string();
    for var in ["PREDICANT_RPC", "PREDICANT_RPC_FALLBACK", "MONGODB_URI", "SWARM_RPC_URL", "SWARM_WS_URL"] {
        if let Ok(v) = std::env::var(var) {
            let v = v.trim();
            if v.len() >= 12 && out.contains(v) {
                out = out.replace(v, "<masked-url>");
            }
        }
    }
    out = mask_params(&out);
    mask_userinfo(&out)
}

fn mask_params(s: &str) -> String {
    const KEYS: [&str; 7] = ["api-key=", "api_key=", "apikey=", "access_token=", "token=", "secret=", "password="];
    let lower = s.to_ascii_lowercase();
    let mut cuts: Vec<(usize, usize)> = vec![];
    for k in KEYS {
        let mut from = 0;
        while let Some(i) = lower[from..].find(k) {
            let start = from + i + k.len();
            let end = lower[start..].find(|c: char| c == '&' || c == '"' || c == '\'' || c == ')' || c.is_whitespace()).map(|e| start + e).unwrap_or(lower.len());
            if end > start && !cuts.iter().any(|(a, b)| start < *b && *a < end) {
                cuts.push((start, end));
            }
            from = end.max(start);
        }
    }
    cuts.sort();
    let mut out = String::with_capacity(s.len());
    let mut at = 0;
    for (a, b) in cuts {
        out.push_str(&s[at..a]);
        out.push_str("***");
        at = b;
    }
    out.push_str(&s[at..]);
    out
}

/// `scheme://user:pass@host` → `scheme://***@host`.
fn mask_userinfo(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find("://") {
        let (head, tail) = rest.split_at(i + 3);
        out.push_str(head);
        let end = tail.find(|c: char| c == '/' || c.is_whitespace() || c == '"' || c == '\'').unwrap_or(tail.len());
        match tail[..end].rfind('@') {
            Some(at) if tail[..at].contains(':') => {
                out.push_str("***");
                out.push_str(&tail[at..end]);
            }
            _ => out.push_str(&tail[..end]),
        }
        rest = &tail[end..];
    }
    out.push_str(rest);
    out
}

// ---------------------------------------------------------------- lines

/// Lines not worth keeping: wireproxy's WireGuard chatter (keepalives,
/// handshakes, every few seconds all day; the WARP supervisor's own `warp: ...`
/// lines say when the tunnel stops or starts working) and its note of each
/// health request (the supervisor asks every minute).
pub fn is_noise(line: &str) -> bool {
    let l = line.trim_start();
    (l.starts_with("DEBUG: ") && l.contains(" peer(")) || l.contains("Health metric request: /")
}

pub fn strip_ansi(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' {
            if chars.peek() == Some(&'[') {
                chars.next();
                for d in chars.by_ref() {
                    if d.is_ascii_alphabetic() {
                        break;
                    }
                }
            }
            continue;
        }
        out.push(c);
    }
    out
}

/// One log line as kept.
#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    pub ts_ms: i64,
    pub process: String,
    /// "error", "warn", "info" or "debug".
    pub level: &'static str,
    pub msg: String,
}

fn cut(s: &str, max: usize) -> &str {
    if s.len() <= max {
        return s;
    }
    let mut end = max;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

/// A raw line: colours and the writer's own timestamp taken off (the time is
/// used when it parses), the level read from a tracing-style token or guessed
/// from the words, secrets masked, cut to `MAX_LINE`.
pub fn parse(process: &str, raw: &str, received_ms: i64) -> Option<Line> {
    let clean = strip_ansi(raw.trim_end_matches(['\r', '\n']));
    let mut rest = clean.trim();
    if rest.is_empty() {
        return None;
    }
    let mut ts_ms = received_ms;
    if rest.len() > 20 && rest.as_bytes()[4] == b'-' && rest.as_bytes()[10] == b'T' {
        let tok = rest.split_whitespace().next().unwrap_or("");
        if let Ok(t) = mongodb::bson::DateTime::parse_rfc3339_str(tok) {
            // Trust the writer's clock only near ours.
            if (t.timestamp_millis() - received_ms).abs() < 3_600_000 {
                ts_ms = t.timestamp_millis();
            }
            rest = rest[tok.len()..].trim_start();
        }
    }
    let first = rest.split_whitespace().next().unwrap_or("");
    let explicit = match first.trim_matches(|c| c == '[' || c == ']' || c == ':') {
        "ERROR" | "error" => Some("error"),
        "WARN" | "warn" | "WARNING" => Some("warn"),
        "INFO" | "info" => Some("info"),
        "DEBUG" | "debug" | "TRACE" | "trace" => Some("debug"),
        _ => None,
    };
    let level = match explicit {
        Some(l) => {
            rest = rest[first.len()..].trim_start();
            l
        }
        None => {
            let lower = rest.to_ascii_lowercase();
            if lower.contains("panicked at") {
                "error"
            } else if lower.contains("error") || lower.contains("failed") {
                "warn"
            } else {
                "info"
            }
        }
    };
    let msg = mask(cut(rest, MAX_LINE));
    Some(Line { ts_ms, process: process.to_string(), level, msg })
}

// ---------------------------------------------------------------- logpipe

/// `predicant-gateway logpipe <name>`: copy stdin to stdout, and every line
/// that isn't noise to `<dir>/<name>.log`, rotating at `ROTATE_BYTES`. Never
/// stops reading while stdin is open: a file that can't be written is skipped.
pub fn logpipe(name: &str, dir: Option<&str>) -> std::io::Result<()> {
    let path = dir.filter(|d| !d.is_empty() && valid_process(name)).map(|d| std::path::Path::new(d).join(format!("{name}.log")));
    let open = |p: &std::path::Path| std::fs::OpenOptions::new().create(true).append(true).open(p).ok();
    let mut file = path.as_deref().and_then(open);
    let mut size = file.as_ref().and_then(|f| f.metadata().ok()).map(|m| m.len()).unwrap_or(0);
    let stdin = std::io::stdin();
    let mut input = stdin.lock();
    let mut out = std::io::stdout();
    let mut buf = Vec::new();
    loop {
        buf.clear();
        if input.read_until(b'\n', &mut buf)? == 0 {
            return Ok(());
        }
        let _ = out.write_all(&buf);
        let _ = out.flush();
        let text = String::from_utf8_lossy(&buf);
        if is_noise(&text) {
            continue;
        }
        let Some(p) = &path else { continue };
        if size >= ROTATE_BYTES {
            let _ = std::fs::rename(p, p.with_extension("log.1"));
            file = open(p);
            size = 0;
        }
        if let Some(f) = file.as_mut() {
            let line = cut(text.trim_end_matches('\n'), 8 * MAX_LINE);
            if f.write_all(line.as_bytes()).and_then(|_| f.write_all(b"\n")).is_ok() {
                size += line.len() as u64 + 1;
            }
        }
    }
}

pub fn valid_process(s: &str) -> bool {
    !s.is_empty() && s.len() <= 32 && s.bytes().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-' || c == b'_')
}

// ---------------------------------------------------------------- the gateway's own lines

static OWN: Mutex<VecDeque<(i64, String)>> = Mutex::new(VecDeque::new());

fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

/// A tracing writer that prints each log line as before and keeps a copy for the log store.
#[derive(Clone, Copy, Default)]
pub struct Tee;

pub struct TeeLine(Vec<u8>);

impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for Tee {
    type Writer = TeeLine;
    fn make_writer(&'a self) -> TeeLine {
        TeeLine(Vec::with_capacity(256))
    }
}

impl Write for TeeLine {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.0.extend_from_slice(b);
        Ok(b.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Drop for TeeLine {
    fn drop(&mut self) {
        if self.0.is_empty() {
            return;
        }
        let _ = std::io::stdout().write_all(&self.0);
        let text = String::from_utf8_lossy(&self.0);
        let mut own = OWN.lock().unwrap_or_else(|e| e.into_inner());
        for l in text.lines().filter(|l| !l.trim().is_empty()) {
            own.push_back((now_ms(), l.to_string()));
        }
        while own.len() > 20_000 {
            own.pop_front();
        }
    }
}

fn drain_own() -> Vec<(i64, String)> {
    OWN.lock().unwrap_or_else(|e| e.into_inner()).drain(..).collect()
}

// ---------------------------------------------------------------- capture

/// What the gateway has captured: the files' read positions, lines waiting to
/// be written, the latest lines, and counts.
#[derive(Default)]
pub struct Capture {
    inner: Mutex<CaptureInner>,
}

#[derive(Default)]
struct CaptureInner {
    tails: HashMap<String, (u64, u64)>,
    pending: BTreeMap<String, Vec<Line>>,
    ring: VecDeque<Line>,
    /// Per process: (minute, lines, warns, errors), the last day.
    minutes: HashMap<String, VecDeque<(i64, u64, u64, u64)>>,
    /// (UTC day, compressed bytes written that day).
    day: (i64, u64),
    dropped_over_cap: u64,
    chunks_written: u64,
    bytes_written: u64,
    raw_bytes_written: u64,
    day_loaded: bool,
}

impl Capture {
    fn add(&self, lines: Vec<Line>) {
        if lines.is_empty() {
            return;
        }
        let mut g = self.inner.lock().unwrap();
        for l in lines {
            let minute = l.ts_ms / 60_000 * 60;
            let q = g.minutes.entry(l.process.clone()).or_default();
            match q.back_mut() {
                Some(b) if b.0 == minute => {
                    b.1 += 1;
                    b.2 += (l.level == "warn") as u64;
                    b.3 += (l.level == "error") as u64;
                }
                _ => {
                    q.push_back((minute, 1, (l.level == "warn") as u64, (l.level == "error") as u64));
                    while q.front().is_some_and(|b| b.0 < minute - 86_400) {
                        q.pop_front();
                    }
                }
            }
            g.ring.push_back(l.clone());
            if g.ring.len() > RING {
                g.ring.pop_front();
            }
            let p = g.pending.entry(l.process.clone()).or_default();
            if p.len() < MAX_BUFFERED {
                p.push(l);
            }
        }
    }

    /// Counts for `/v1/health/detail` (no log text).
    pub fn counts(&self, now: i64) -> Value {
        let g = self.inner.lock().unwrap();
        let mut procs: Vec<Value> = g
            .minutes
            .iter()
            .map(|(name, q)| {
                let sum = |since: i64| q.iter().filter(|b| b.0 >= since).fold((0, 0, 0), |a, b| (a.0 + b.1, a.1 + b.2, a.2 + b.3));
                let (h, hw, he) = sum(now - 3600);
                let (d, dw, de) = sum(now - 86_400);
                json!({"name": name, "lines_last_hour": h, "warn_last_hour": hw, "error_last_hour": he, "lines_24h": d, "warn_24h": dw, "error_24h": de})
            })
            .collect();
        procs.sort_by(|a, b| a["name"].as_str().cmp(&b["name"].as_str()));
        json!({
            "capture_dir": std::env::var("PREDICANT_LOG_DIR").ok().filter(|d| !d.is_empty()).is_some(),
            "route_enabled": crate::opsevents::ops_token().is_some(),
            "processes": procs,
            "stored_bytes_today": g.day.1,
            "daily_cap_bytes": daily_cap(),
            "lines_dropped_over_cap": g.dropped_over_cap,
            "chunks_written": g.chunks_written,
            "compressed_bytes_written": g.bytes_written,
            "raw_bytes_written": g.raw_bytes_written,
            "keep_days": KEEP_DAYS,
        })
    }
}

fn daily_cap() -> u64 {
    std::env::var("PREDICANT_LOG_DAILY_MB").ok().and_then(|v| v.parse::<u64>().ok()).unwrap_or(16) << 20
}

/// New whole lines of `<dir>/<name>.log` (and the rest of `<name>.log.1` after a rotation).
fn read_new(tails: &mut HashMap<String, (u64, u64)>, dir: &std::path::Path, name: &str) -> Vec<String> {
    use std::os::unix::fs::MetadataExt;
    let path = dir.join(format!("{name}.log"));
    let Ok(meta) = std::fs::metadata(&path) else { return vec![] };
    let mut out = vec![];
    let (mut ino, mut offset) = tails.get(name).copied().unwrap_or((meta.ino(), 0));
    if ino != meta.ino() {
        // Rotated: finish the old file first.
        let old = path.with_extension("log.1");
        if std::fs::metadata(&old).is_ok_and(|m| m.ino() == ino) {
            read_from(&old, offset, &mut out);
        }
        ino = meta.ino();
        offset = 0;
    }
    if meta.len() < offset {
        offset = 0;
    }
    offset += read_from(&path, offset, &mut out);
    tails.insert(name.to_string(), (ino, offset));
    out
}

/// Whole lines from `offset`; returns the bytes consumed.
fn read_from(path: &std::path::Path, offset: u64, out: &mut Vec<String>) -> u64 {
    let Ok(mut f) = std::fs::File::open(path) else { return 0 };
    if f.seek(SeekFrom::Start(offset)).is_err() {
        return 0;
    }
    let mut buf = vec![];
    let _ = (&mut f).take(READ_PER_PASS).read_to_end(&mut buf);
    let end = match buf.iter().rposition(|b| *b == b'\n') {
        Some(i) => i + 1,
        None if buf.len() as u64 >= READ_PER_PASS => buf.len(),
        None => 0,
    };
    for l in buf[..end].split(|b| *b == b'\n').filter(|l| !l.is_empty()) {
        out.push(String::from_utf8_lossy(l).to_string());
    }
    end as u64
}

/// One pass: the gateway's own new lines and every process file's.
pub fn ingest(st: &Shared) {
    let now = now_ms();
    let mut lines: Vec<Line> = drain_own().into_iter().filter_map(|(t, l)| parse("gateway", &l, t)).collect();
    if let Some(dir) = std::env::var("PREDICANT_LOG_DIR").ok().filter(|d| !d.is_empty()) {
        let dir = std::path::Path::new(&dir);
        let names: Vec<String> = std::fs::read_dir(dir)
            .map(|rd| rd.flatten().filter_map(|e| e.file_name().to_string_lossy().strip_suffix(".log").map(String::from)).filter(|n| valid_process(n)).collect())
            .unwrap_or_default();
        let mut g = st.monitor.logs.inner.lock().unwrap();
        for name in names {
            for raw in read_new(&mut g.tails, dir, &name) {
                if !is_noise(&raw) {
                    lines.extend(parse(&name, &raw, now));
                }
            }
        }
    }
    st.monitor.logs.add(lines);
}

/// Deflate `tsv` (one `ts_ms \t level \t msg` line per log line).
pub fn compress(lines: &[Line]) -> (Vec<u8>, usize) {
    let mut tsv = String::new();
    for l in lines {
        tsv.push_str(&format!("{}\t{}\t{}\n", l.ts_ms, l.level, l.msg.replace(['\t', '\n'], " ")));
    }
    let mut z = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
    let _ = z.write_all(tsv.as_bytes());
    (z.finish().unwrap_or_default(), tsv.len())
}

pub fn decompress(process: &str, z: &[u8]) -> Vec<Line> {
    let mut s = String::new();
    if flate2::read::DeflateDecoder::new(z).take(64 << 20).read_to_string(&mut s).is_err() {
        return vec![];
    }
    s.lines()
        .filter_map(|l| {
            let mut it = l.splitn(3, '\t');
            let ts_ms = it.next()?.parse().ok()?;
            let level = match it.next()? {
                "error" => "error",
                "warn" => "warn",
                "debug" => "debug",
                _ => "info",
            };
            Some(Line { ts_ms, process: process.to_string(), level, msg: it.next().unwrap_or("").to_string() })
        })
        .collect()
}

fn utc_day(ms: i64) -> i64 {
    ms.div_euclid(86_400_000)
}

/// Write each process's waiting lines as one chunk, within the day's cap.
pub async fn flush(st: &Shared) {
    let Some(db) = &st.db else {
        // Nowhere to write: keep only what's in memory.
        st.monitor.logs.inner.lock().unwrap().pending.clear();
        return;
    };
    let coll = db.collection::<Document>(COLLECTION);
    let today = utc_day(now_ms());
    let needs_load = {
        let g = st.monitor.logs.inner.lock().unwrap();
        !g.day_loaded || g.day.0 != today
    };
    if needs_load {
        // What earlier runs wrote today counts against today's cap.
        let start = mongodb::bson::DateTime::from_millis(today * 86_400_000);
        let mut written = 0u64;
        if let Ok(mut cur) = coll.aggregate(vec![doc! {"$match": {"ts": {"$gte": start}}}, doc! {"$group": {"_id": mongodb::bson::Bson::Null, "b": {"$sum": "$b"}}}]).await {
            use futures::TryStreamExt;
            if let Ok(Some(d)) = cur.try_next().await {
                written = d.get_i64("b").or_else(|_| d.get_i32("b").map(i64::from)).unwrap_or(0).max(0) as u64;
            }
        }
        let mut g = st.monitor.logs.inner.lock().unwrap();
        if g.day.0 != today {
            g.day = (today, 0);
        }
        g.day.1 = g.day.1.max(written);
        g.day_loaded = true;
    }
    let pending = std::mem::take(&mut st.monitor.logs.inner.lock().unwrap().pending);
    let cap = daily_cap();
    let mut docs = vec![];
    for (process, lines) in pending {
        if lines.is_empty() {
            continue;
        }
        let (z, raw) = compress(&lines);
        let mut g = st.monitor.logs.inner.lock().unwrap();
        if g.day.1 + z.len() as u64 > cap {
            g.dropped_over_cap += lines.len() as u64;
            continue;
        }
        g.day.1 += z.len() as u64;
        g.chunks_written += 1;
        g.bytes_written += z.len() as u64;
        g.raw_bytes_written += raw as u64;
        drop(g);
        let first = lines.iter().map(|l| l.ts_ms).min().unwrap_or(0);
        let last = lines.iter().map(|l| l.ts_ms).max().unwrap_or(0);
        docs.push(doc! {
            "ts": mongodb::bson::DateTime::from_millis(first),
            "end": mongodb::bson::DateTime::from_millis(last),
            "p": &process,
            "n": lines.len() as i64,
            "w": lines.iter().filter(|l| l.level == "warn").count() as i64,
            "e": lines.iter().filter(|l| l.level == "error").count() as i64,
            "b": z.len() as i64,
            "z": mongodb::bson::Binary { subtype: mongodb::bson::spec::BinarySubtype::Generic, bytes: z },
        });
    }
    if !docs.is_empty() {
        if let Err(e) = coll.insert_many(docs).await {
            // Not through tracing: that would be captured and retried forever.
            eprintln!("log chunks not kept in MongoDB: {}", mask(&e.to_string()));
        }
    }
}

// ---------------------------------------------------------------- GET /v1/ops/logs

#[derive(Deserialize, Default)]
pub struct LogsQ {
    process: Option<String>,
    level: Option<String>,
    since: Option<i64>,
    until: Option<i64>,
    q: Option<String>,
    limit: Option<usize>,
    format: Option<String>,
}

fn rfc3339(ms: i64) -> String {
    mongodb::bson::DateTime::from_millis(ms).try_to_rfc3339_string().unwrap_or_default()
}

/// Chunks scanned per request at most.
const MAX_CHUNKS: i64 = 3_000;

/// `GET /v1/ops/logs?process=&level=&since=&until=&q=&limit=&format=text`: the
/// newest `limit` matching lines, oldest first. Needs the operator's token.
pub async fn list(State(st): State<Shared>, headers: HeaderMap, Query(q): Query<LogsQ>) -> Response {
    let err = |code: StatusCode, m: &str| (code, Json(json!({"error": m}))).into_response();
    let Some(token) = crate::opsevents::ops_token() else {
        return err(StatusCode::NOT_FOUND, "the logs route is off: the operator hasn't set PREDICANT_OPS_TOKEN");
    };
    if !crate::opsevents::authorized(&headers, Some(&token)) {
        return err(StatusCode::UNAUTHORIZED, "the logs need the operator's token (Authorization: Bearer <token>)");
    }
    if q.process.as_deref().is_some_and(|p| !valid_process(p)) {
        return err(StatusCode::BAD_REQUEST, "process is a process name, e.g. keeper");
    }
    let min_level = match q.level.as_deref() {
        None | Some("" | "debug") => 0,
        Some("info") => 1,
        Some("warn" | "warning") => 2,
        Some("error") => 3,
        Some(_) => return err(StatusCode::BAD_REQUEST, "level is debug, info, warn or error"),
    };
    let needle = q.q.as_deref().filter(|s| !s.is_empty()).map(|s| cut(s, 100).to_lowercase());
    let now = now_ms() / 1000;
    let since = q.since.unwrap_or(now - 3600).max(now - KEEP_DAYS as i64 * 86_400);
    let until = q.until.unwrap_or(now + 60);
    let limit = q.limit.unwrap_or(500).clamp(1, 5_000);
    let rank = |l: &str| match l {
        "error" => 3,
        "warn" => 2,
        "info" => 1,
        _ => 0,
    };
    let keep = |l: &Line| {
        l.ts_ms >= since * 1000
            && l.ts_ms <= until * 1000
            && rank(l.level) >= min_level
            && q.process.as_ref().is_none_or(|p| &l.process == p)
            && needle.as_ref().is_none_or(|n| l.msg.to_lowercase().contains(n.as_str()))
    };
    // Waiting to be written (or everything in memory, without MongoDB).
    let mut lines: Vec<Line> = {
        let g = st.monitor.logs.inner.lock().unwrap();
        if st.db.is_some() {
            g.pending.values().flatten().filter(|l| keep(l)).cloned().collect()
        } else {
            g.ring.iter().filter(|l| keep(l)).cloned().collect()
        }
    };
    let mut truncated = false;
    if let Some(db) = &st.db {
        let Ok(_permit) = crate::opsevents::MONGO_READS.try_acquire() else {
            return err(StatusCode::SERVICE_UNAVAILABLE, "busy reading logs; try again in a moment");
        };
        let mut filter = doc! {
            "ts": {"$lte": mongodb::bson::DateTime::from_millis(until * 1000)},
            // A chunk spans at most about a minute: one that starts a little earlier may hold matches.
            "end": {"$gte": mongodb::bson::DateTime::from_millis(since * 1000)},
        };
        if let Some(p) = &q.process {
            filter.insert("p", p);
        }
        match min_level {
            3 => {
                filter.insert("e", doc! {"$gt": 0});
            }
            2 => {
                filter.insert("$or", vec![doc! {"w": {"$gt": 0}}, doc! {"e": {"$gt": 0}}]);
            }
            _ => {}
        }
        let found = db.collection::<Document>(COLLECTION).find(filter).sort(doc! {"ts": -1}).limit(MAX_CHUNKS).max_time(std::time::Duration::from_secs(10)).await;
        match found {
            Ok(mut cur) => {
                use futures::TryStreamExt;
                let mut scanned = 0;
                while let Ok(Some(d)) = cur.try_next().await {
                    scanned += 1;
                    let (Ok(p), Ok(z)) = (d.get_str("p"), d.get_binary_generic("z")) else { continue };
                    lines.extend(decompress(p, z).into_iter().filter(|l| keep(l)));
                    if lines.len() >= limit * 2 && scanned % 20 == 0 {
                        // Enough newer lines already: older chunks wouldn't make the cut.
                        truncated = true;
                        break;
                    }
                }
                if scanned as i64 >= MAX_CHUNKS {
                    truncated = true;
                }
            }
            Err(e) => return err(StatusCode::BAD_GATEWAY, &format!("couldn't read the logs: {}", mask(&e.to_string()))),
        }
    }
    lines.sort_by_key(|l| l.ts_ms);
    if lines.len() > limit {
        truncated = true;
        lines.drain(..lines.len() - limit);
    }
    if q.format.as_deref() == Some("text") {
        let mut body = String::new();
        for l in &lines {
            body.push_str(&format!("{} {} {} {}\n", rfc3339(l.ts_ms), l.process, l.level.to_uppercase(), l.msg));
        }
        return ([(axum::http::header::CONTENT_TYPE, "text/plain; charset=utf-8")], body).into_response();
    }
    let out: Vec<Value> = lines.iter().map(|l| json!({"ts": rfc3339(l.ts_ms), "ts_ms": l.ts_ms, "process": l.process, "level": l.level, "msg": l.msg})).collect();
    Json(json!({"since": since, "until": until, "truncated": truncated, "lines": out})).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secrets_are_masked() {
        assert_eq!(mask("GET https://devnet.helius-rpc.com/?api-key=abcd-1234 failed"), "GET https://devnet.helius-rpc.com/?api-key=*** failed");
        assert_eq!(mask("wss://x.io/ws?foo=1&API_KEY=zz&b=2"), "wss://x.io/ws?foo=1&API_KEY=***&b=2");
        assert_eq!(mask("mongodb+srv://user:hunter2@cluster0.example.net/db"), "mongodb+srv://***@cluster0.example.net/db");
        assert_eq!(mask("plain text, http://host/path and no secrets"), "plain text, http://host/path and no secrets");
    }

    #[test]
    fn wireproxy_chatter_is_noise_and_nothing_else() {
        assert!(is_noise("DEBUG: 2026/12/04 14:15:27 peer(bmXO…fgyo) - Sending keepalive packet"));
        assert!(is_noise("DEBUG: 2026/12/04 14:15:27 peer(bmXO…fgyo) - Handshake did not complete after 5 seconds, retrying (try 7)"));
        assert!(!is_noise("2026-12-04T14:13:48.226538Z  INFO predicant_witness: attested witness=3"));
        assert!(!is_noise("ERROR: 2026/12/04 wireproxy failed to start"));
        assert!(is_noise("2026/12/06 15:20:01 Health metric request: /metrics"));
        assert!(!is_noise("warp: no handshake for 180 s via 162.159.192.1:2408 (no handshake yet), trying next endpoint 162.159.193.1:2408"));
    }

    #[test]
    fn lines_are_parsed_into_time_level_and_text() {
        let now = 1_796_393_628_000;
        let l = parse("witness", "\u{1b}[2m2026-12-04T14:13:48.226538Z\u{1b}[0m \u{1b}[32m INFO\u{1b}[0m predicant_witness: attested", now).unwrap();
        assert_eq!((l.ts_ms, l.level, l.msg.as_str()), (1_796_393_628_226, "info", "predicant_witness: attested"));
        let l = parse("swarm", "2026-12-04T14:15:03.352Z scout-wen: order failed in \"Will BOS win\"", now).unwrap();
        assert_eq!((l.level, l.msg.as_str()), ("warn", "scout-wen: order failed in \"Will BOS win\""));
        let l = parse("keeper", "HqU5SDaP  clear batch 94 (1 filled, 0 left out)  (1217 ms)", now).unwrap();
        assert_eq!((l.ts_ms, l.level), (now, "info"));
        assert_eq!(parse("gateway", "  WARN predicant_gateway: account refresh failed", now).unwrap().level, "warn");
        assert_eq!(parse("keeper", "thread 'main' panicked at src/main.rs:1", now).unwrap().level, "error");
        assert!(parse("x", "   \r\n", now).is_none());
        assert_eq!(parse("x", &"é".repeat(5_000), now).unwrap().msg.len(), MAX_LINE);
    }

    #[test]
    fn chunks_round_trip_and_compress_well() {
        let lines: Vec<Line> = (0..2_000)
            .map(|i| Line {
                ts_ms: 1_796_393_628_000 + i * 1000,
                process: "witness".into(),
                level: if i % 50 == 0 { "warn" } else { "info" },
                msg: format!("predicant_witness: attested witness={} host=\"api.open-meteo.com\" fetched_at={} status=200 result=2", i % 4 + 1, 1_796_393_628 + i),
            })
            .collect();
        let (z, raw) = compress(&lines);
        assert_eq!(decompress("witness", &z), lines);
        assert!(z.len() * 6 < raw, "compressed {} of {raw}", z.len());
    }

    #[test]
    fn files_are_tailed_across_a_rotation() {
        let dir = std::env::temp_dir().join(format!("predicant-logs-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("keeper.log");
        std::fs::write(&path, "one\ntwo\npart").unwrap();
        let mut tails = HashMap::new();
        assert_eq!(read_new(&mut tails, &dir, "keeper"), vec!["one", "two"]);
        let mut f = std::fs::OpenOptions::new().append(true).open(&path).unwrap();
        f.write_all(b"ial\nthree\n").unwrap();
        // Rotated before the next pass: the old file's rest, then the new one.
        std::fs::rename(&path, path.with_extension("log.1")).unwrap();
        std::fs::write(&path, "four\n").unwrap();
        assert_eq!(read_new(&mut tails, &dir, "keeper"), vec!["partial", "three", "four"]);
        assert!(read_new(&mut tails, &dir, "keeper").is_empty());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
