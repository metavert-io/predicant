//! The event log: things worth knowing later, kept 30 days in MongoDB
//! (`ops_events`, TTL) and the latest 2,000 in memory.
//!
//! The gateway records its own (start, feed drops, watchdog issues opening and
//! closing, history-check catches, money-check failures, faucet and relay send
//! failures, faucet claims and refusals (faucet_log.rs), browser error reports). The other processes append JSON lines to
//! `$PREDICANT_HEALTH_DIR/<name>.events.jsonl`, one object per line:
//! `{"ts", "kind", "level", "msg", "market"?, "data"?}`; the gateway tails those
//! files, ingests each line once and truncates a file it may write once it has
//! read all of it.
//!
//! Public or not: `GET /v1/ops/events` without the operator's token shows only
//! public events, without their `data`. Public are the gateway's own
//! deployment events (start, feed, watchdog, history checks, money checks) and
//! the other processes' events about a market. Send failures, browser reports
//! and process events about no market need the token.
//!
//! Writes are capped: at most `MAX_WRITES_PER_HOUR` events an hour go to
//! MongoDB (browser reports at most `crate::telemetry::MAX_STORED_PER_HOUR` of
//! those); past that they're only counted.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::io::{Read, Seek, SeekFrom};
use std::sync::Mutex;

use anchor_lang::prelude::Pubkey;
use axum::extract::{Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use mongodb::bson::{doc, Document};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::state::Shared;

pub const COLLECTION: &str = "ops_events";
pub const KEEP_DAYS: u64 = 30;
const RING: usize = 2_000;
pub const MAX_WRITES_PER_HOUR: u32 = 2_000;
/// A line of an events file longer than this is skipped.
const MAX_LINE: usize = 8 * 1024;
/// An events file is truncated once read in full and at least this big.
const TRUNCATE_AT: u64 = 64 * 1024;
/// At most this much of an events file is read per pass.
const READ_PER_PASS: u64 = 1 << 20;

/// One event.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Event {
    /// Unix seconds.
    pub ts: i64,
    pub kind: String,
    /// "info", "warn" or "error".
    pub level: String,
    pub msg: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub market: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
    /// The process it came from ("gateway", "keeper", "web" for browsers, ...).
    pub source: String,
    pub public: bool,
}

/// Gateway event kinds anyone may read.
const PUBLIC_GATEWAY_KINDS: &[&str] = &[
    "gateway_started",
    "feed_disconnected",
    "feed_reconnected",
    "history_catch",
    "issue_opened",
    "issue_escalated",
    "issue_closed",
    "money_check_failed",
    "money_check_cleared",
];

impl Event {
    pub fn gateway(kind: &str, level: &str, msg: &str, data: Option<Value>) -> Event {
        Event {
            ts: predicant_sdk::health::unix_now(),
            kind: kind.to_string(),
            level: level.to_string(),
            msg: msg.to_string(),
            market: None,
            data,
            source: "gateway".into(),
            public: PUBLIC_GATEWAY_KINDS.contains(&kind),
        }
    }

    pub fn market(mut self, k: Pubkey) -> Event {
        self.market = Some(k.to_string());
        self
    }

    pub fn private(mut self) -> Event {
        self.public = false;
        self
    }

    /// A stable id, so an event ingested twice (a file re-read after a restart) is kept once.
    pub fn id(&self) -> String {
        use sha2::Digest;
        let mut h = sha2::Sha256::new();
        h.update(format!("{}|{}|{}|{}|{}|{}", self.source, self.ts, self.kind, self.level, self.market.as_deref().unwrap_or(""), self.msg));
        hex::encode(&h.finalize()[..12])
    }

    /// What someone without the token sees.
    pub fn public_view(&self) -> Value {
        json!({"ts": self.ts, "kind": self.kind, "level": self.level, "msg": self.msg, "market": self.market, "source": self.source})
    }

    pub fn full_view(&self) -> Value {
        json!({"ts": self.ts, "kind": self.kind, "level": self.level, "msg": self.msg, "market": self.market, "data": self.data, "source": self.source, "public": self.public})
    }

    fn to_doc(&self) -> Document {
        let mut d = doc! {
            "_id": self.id(),
            "ts": mongodb::bson::DateTime::from_millis(self.ts.saturating_mul(1000)),
            "kind": &self.kind,
            "level": &self.level,
            "msg": &self.msg,
            "source": &self.source,
            "public": self.public,
        };
        if let Some(m) = &self.market {
            d.insert("market", m);
        }
        if let Some(v) = &self.data {
            if let Ok(b) = mongodb::bson::to_bson(v) {
                d.insert("data", b);
            }
        }
        d
    }

    pub(crate) fn from_doc(d: &Document) -> Option<Event> {
        Some(Event {
            ts: d.get_datetime("ts").ok()?.timestamp_millis() / 1000,
            kind: d.get_str("kind").ok()?.to_string(),
            level: d.get_str("level").ok()?.to_string(),
            msg: d.get_str("msg").ok()?.to_string(),
            market: d.get_str("market").ok().map(String::from),
            data: d.get("data").map(|b| b.clone().into_relaxed_extjson()),
            source: d.get_str("source").ok()?.to_string(),
            public: d.get_bool("public").unwrap_or(false),
        })
    }
}

/// The log in memory: the latest events, those not yet written, and counts.
#[derive(Default)]
pub struct EventLog {
    inner: Mutex<Inner>,
}

#[derive(Default)]
struct Inner {
    ring: VecDeque<Event>,
    unwritten: Vec<Event>,
    /// (hour, writes that hour, of which browser reports).
    hour: (i64, u32, u32),
    /// Events not written because the hour's cap was reached.
    dropped: u64,
    /// (unix seconds, kind, level) of the last day's events, for counts.
    recent: VecDeque<(i64, String, String)>,
}

impl EventLog {
    pub fn push(&self, e: Event) {
        let mut g = self.inner.lock().unwrap();
        let hour = e.ts - e.ts.rem_euclid(3600);
        if g.hour.0 != hour {
            g.hour = (hour, 0, 0);
        }
        let browser = e.source == "web";
        let under = g.hour.1 < MAX_WRITES_PER_HOUR && (!browser || g.hour.2 < crate::telemetry::MAX_STORED_PER_HOUR);
        let now = predicant_sdk::health::unix_now();
        g.recent.push_back((e.ts, e.kind.clone(), e.level.clone()));
        while g.recent.front().is_some_and(|(t, _, _)| *t < now - 86_400) || g.recent.len() > 50_000 {
            g.recent.pop_front();
        }
        if under {
            g.hour.1 += 1;
            if browser {
                g.hour.2 += 1;
            }
            g.unwritten.push(e.clone());
        } else {
            g.dropped += 1;
        }
        g.ring.push_back(e);
        while g.ring.len() > RING {
            g.ring.pop_front();
        }
    }

    fn take_unwritten(&self) -> Vec<Event> {
        std::mem::take(&mut self.inner.lock().unwrap().unwritten)
    }

    /// The latest events matching `f`, newest first.
    pub fn latest(&self, f: &Filter, limit: usize) -> Vec<Event> {
        self.inner.lock().unwrap().ring.iter().rev().filter(|e| f.matches(e)).take(limit).cloned().collect()
    }

    /// Counts for `/v1/health/detail`: the last hour and day by level, the day by kind.
    pub fn counts(&self, now: i64) -> Value {
        let g = self.inner.lock().unwrap();
        let mut by_kind: BTreeMap<&str, u64> = BTreeMap::new();
        let mut hour: BTreeMap<&str, u64> = BTreeMap::new();
        let mut day: BTreeMap<&str, u64> = BTreeMap::new();
        for (t, kind, level) in g.recent.iter().filter(|(t, _, _)| *t >= now - 86_400) {
            *by_kind.entry(kind).or_insert(0) += 1;
            *day.entry(level).or_insert(0) += 1;
            if *t >= now - 3600 {
                *hour.entry(level).or_insert(0) += 1;
            }
        }
        json!({"last_hour": hour, "last_24h": day, "by_kind_24h": by_kind, "not_stored_over_cap": g.dropped, "cap_per_hour": MAX_WRITES_PER_HOUR})
    }
}

/// Record an event: logged, kept in memory and queued for MongoDB.
pub fn record(st: &Shared, e: Event) {
    st.monitor.events.push(e);
}

/// Write queued events to MongoDB (unordered: one already kept doesn't stop the rest).
pub async fn flush(st: &Shared) {
    let events = st.monitor.events.take_unwritten();
    let Some(db) = &st.db else { return };
    if events.is_empty() {
        return;
    }
    let docs: Vec<Document> = events.iter().map(Event::to_doc).collect();
    if let Err(e) = db.collection::<Document>(COLLECTION).insert_many(docs).ordered(false).await {
        if !crate::txlog::only_duplicates(&e) {
            tracing::warn!("events not kept in MongoDB: {}", crate::logs::mask(&e.to_string()));
        }
    }
}

// ---------------------------------------------------------------- the other processes' files

/// Where an events file stands: its inode and how far it has been read.
#[derive(Default)]
pub struct Tails {
    files: Mutex<HashMap<String, (u64, u64)>>,
}

fn valid_name(s: &str) -> bool {
    !s.is_empty() && s.len() <= 32 && s.bytes().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-' || c == b'_')
}

fn snake(s: &str) -> bool {
    !s.is_empty() && s.len() <= 64 && s.bytes().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_')
}

/// One line of a process's events file, checked and trimmed; None when it isn't an event.
pub fn parse_line(source: &str, line: &str, now: i64) -> Option<Event> {
    if line.len() > MAX_LINE {
        return None;
    }
    let v: Value = serde_json::from_str(line.trim()).ok()?;
    let o = v.as_object()?;
    let msg: String = crate::logs::mask(o.get("msg")?.as_str()?).chars().filter(|c| !c.is_control()).take(300).collect();
    if msg.trim().is_empty() {
        return None;
    }
    let ts = o.get("ts").and_then(|t| t.as_f64()).map(|t| t as i64).filter(|t| *t > now - 7 * 86_400 && *t < now + 60).unwrap_or(now);
    let kind = o.get("kind").and_then(|k| k.as_str()).filter(|k| snake(k)).unwrap_or("unknown").to_string();
    let level = match o.get("level").and_then(|l| l.as_str()) {
        Some("warn" | "warning") => "warn",
        Some("error" | "critical") => "error",
        _ => "info",
    };
    let market = o.get("market").and_then(|m| m.as_str()).and_then(|m| m.parse::<Pubkey>().ok()).map(|k| k.to_string());
    let data = o.get("data").filter(|d| d.is_object() && d.to_string().len() <= 4096).cloned();
    Some(Event { ts, kind, level: level.into(), msg, public: market.is_some(), market, data, source: source.to_string() })
}

/// Events from the whole lines of `path` after `offset`; returns the bytes consumed.
fn read_lines(path: &std::path::Path, source: &str, offset: u64, now: i64, out: &mut Vec<Event>) -> u64 {
    let Ok(mut f) = std::fs::File::open(path) else { return 0 };
    if f.seek(SeekFrom::Start(offset)).is_err() {
        return 0;
    }
    let mut buf = vec![];
    let _ = (&mut f).take(READ_PER_PASS).read_to_end(&mut buf);
    // Only whole lines; a line still being written waits for the next pass.
    let end = match buf.iter().rposition(|b| *b == b'\n') {
        Some(i) => i + 1,
        None if buf.len() as u64 >= READ_PER_PASS => return buf.len() as u64, // one enormous line: skip it
        None => 0,
    };
    for line in buf[..end].split(|b| *b == b'\n') {
        if let Some(e) = std::str::from_utf8(line).ok().and_then(|l| parse_line(source, l, now)) {
            out.push(e);
        }
    }
    end as u64
}

/// Read what's new in every `<name>.events.jsonl` in `dir`.
pub fn read_files(tails: &Tails, dir: &std::path::Path, now: i64) -> Vec<Event> {
    use std::os::unix::fs::MetadataExt;
    let Ok(rd) = std::fs::read_dir(dir) else { return vec![] };
    let mut out = vec![];
    let mut files = tails.files.lock().unwrap();
    for entry in rd.flatten() {
        let fname = entry.file_name().to_string_lossy().to_string();
        let Some(name) = fname.strip_suffix(".events.jsonl") else { continue };
        if !valid_name(name) {
            continue;
        }
        let path = entry.path();
        let Ok(meta) = std::fs::metadata(&path) else { continue };
        if !meta.is_file() {
            continue;
        }
        let (ino, mut offset) = files.get(name).copied().unwrap_or((meta.ino(), 0));
        if ino != meta.ino() {
            // The writer moved a full file to `.1` and started another: finish the old one first.
            let old = dir.join(format!("{fname}.1"));
            if std::fs::metadata(&old).is_ok_and(|m| m.ino() == ino) {
                read_lines(&old, name, offset, now, &mut out);
            }
            offset = 0;
        }
        if meta.len() < offset {
            // Truncated by someone else: start over.
            offset = 0;
        }
        if meta.len() > offset {
            offset += read_lines(&path, name, offset, now, &mut out);
        }
        // Read in full and big enough: empty it, if this user may write it and
        // nothing was appended meanwhile (a line appended in the instant between
        // the check and the truncation would be lost; events are rare).
        if offset >= TRUNCATE_AT {
            if let Ok(f) = std::fs::OpenOptions::new().write(true).open(&path) {
                if f.metadata().map(|m| m.len() == offset).unwrap_or(false) && f.set_len(0).is_ok() {
                    offset = 0;
                }
            }
        }
        files.insert(name.to_string(), (meta.ino(), offset));
    }
    out
}

/// One pass over the events files.
pub fn ingest_files(st: &Shared) {
    let Some(dir) = std::env::var("PREDICANT_HEALTH_DIR").ok().filter(|d| !d.is_empty()) else { return };
    for e in read_files(&st.monitor.tails, std::path::Path::new(&dir), predicant_sdk::health::unix_now()) {
        st.monitor.events.push(e);
    }
}

// ---------------------------------------------------------------- the operator's token

/// The operator's token (`PREDICANT_OPS_TOKEN`, at least 16 characters), if set.
pub fn ops_token() -> Option<String> {
    std::env::var("PREDICANT_OPS_TOKEN").ok().map(|t| t.trim().to_string()).filter(|t| t.len() >= 16)
}

fn constant_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// Whether the request carries the token (`Authorization: Bearer <token>` or `X-Ops-Token`).
pub fn authorized(headers: &HeaderMap, token: Option<&str>) -> bool {
    let Some(token) = token else { return false };
    let given = headers
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer ").or_else(|| v.strip_prefix("bearer ")))
        .or_else(|| headers.get("x-ops-token").and_then(|v| v.to_str().ok()));
    given.is_some_and(|g| constant_eq(g.trim().as_bytes(), token.as_bytes()))
}

// ---------------------------------------------------------------- GET /v1/ops/events

#[derive(Deserialize, Default)]
pub struct EventsQ {
    kind: Option<String>,
    level: Option<String>,
    since: Option<i64>,
    market: Option<String>,
    source: Option<String>,
    limit: Option<usize>,
}

/// Which events a query wants.
#[derive(Default)]
pub struct Filter {
    kind: Option<String>,
    /// The least level: 0 info, 1 warn, 2 error.
    level: u8,
    since: i64,
    market: Option<String>,
    source: Option<String>,
    public_only: bool,
}

fn level_rank(l: &str) -> u8 {
    match l {
        "error" => 2,
        "warn" => 1,
        _ => 0,
    }
}

impl Filter {
    fn matches(&self, e: &Event) -> bool {
        (!self.public_only || e.public)
            && e.ts >= self.since
            && level_rank(&e.level) >= self.level
            && self.kind.as_ref().is_none_or(|k| &e.kind == k)
            && self.market.as_ref().is_none_or(|m| e.market.as_ref() == Some(m))
            && self.source.as_ref().is_none_or(|s| &e.source == s)
    }

    fn to_doc(&self) -> Document {
        let mut d = doc! {"ts": {"$gte": mongodb::bson::DateTime::from_millis(self.since.saturating_mul(1000))}};
        if self.public_only {
            d.insert("public", true);
        }
        if let Some(k) = &self.kind {
            d.insert("kind", k);
        }
        if let Some(m) = &self.market {
            d.insert("market", m);
        }
        if let Some(s) = &self.source {
            d.insert("source", s);
        }
        match self.level {
            2 => {
                d.insert("level", "error");
            }
            1 => {
                d.insert("level", doc! {"$in": ["warn", "error"]});
            }
            _ => {}
        }
        d
    }
}

/// MongoDB reads the ops routes may run at once.
pub static MONGO_READS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(4);

/// `GET /v1/ops/events?kind=&level=&since=&market=&source=&limit=`, newest first.
pub async fn list(State(st): State<Shared>, headers: HeaderMap, Query(q): Query<EventsQ>) -> Response {
    let full = authorized(&headers, ops_token().as_deref());
    let now = predicant_sdk::health::unix_now();
    let bad = |m: &str| (StatusCode::BAD_REQUEST, Json(json!({"error": m}))).into_response();
    if q.kind.as_deref().is_some_and(|k| !snake(k)) {
        return bad("kind is snake_case");
    }
    if q.source.as_deref().is_some_and(|s| !valid_name(s)) {
        return bad("source is a process name");
    }
    let level = match q.level.as_deref() {
        None | Some("" | "info") => 0,
        Some("warn" | "warning") => 1,
        Some("error") => 2,
        Some(_) => return bad("level is info, warn or error"),
    };
    let market = match q.market.as_deref().filter(|m| !m.is_empty()) {
        Some(m) => match m.parse::<Pubkey>() {
            Ok(k) => Some(k.to_string()),
            Err(_) => return bad("market is a base58 address"),
        },
        None => None,
    };
    let since = q.since.unwrap_or(now - 86_400).max(now - KEEP_DAYS as i64 * 86_400);
    let limit = q.limit.unwrap_or(100).clamp(1, 500);
    let f = Filter { kind: q.kind, level, since, market, source: q.source, public_only: !full };
    let mut events = None;
    if let Some(db) = &st.db {
        if let Ok(_permit) = MONGO_READS.try_acquire() {
            let found = db
                .collection::<Document>(COLLECTION)
                .find(f.to_doc())
                .sort(doc! {"ts": -1})
                .limit(limit as i64)
                .max_time(std::time::Duration::from_secs(5))
                .await;
            if let Ok(cur) = found {
                use futures::TryStreamExt;
                if let Ok(docs) = cur.try_collect::<Vec<Document>>().await {
                    events = Some(docs.iter().filter_map(Event::from_doc).collect::<Vec<_>>());
                }
            }
        }
    }
    let from_db = events.is_some();
    let mut events = events.unwrap_or_else(|| st.monitor.events.latest(&f, limit));
    // Events not yet written are in memory only.
    if from_db {
        let mut seen: std::collections::HashSet<String> = events.iter().map(Event::id).collect();
        for e in st.monitor.events.latest(&f, limit) {
            if seen.insert(e.id()) {
                events.push(e);
            }
        }
        events.sort_by_key(|e| std::cmp::Reverse(e.ts));
        events.truncate(limit);
    }
    // Each market's title, so a page can name it (events store only its address).
    let titles: std::collections::HashMap<String, String> = {
        let c = st.cache.read().await;
        events
            .iter()
            .filter_map(|e| e.market.as_deref())
            .filter_map(|m| m.parse::<Pubkey>().ok().and_then(|k| c.markets.get(&k).map(|mk| (m.to_string(), predicant_sdk::render::market_title(mk)))))
            .collect()
    };
    let view: Vec<Value> = events
        .iter()
        .map(|e| {
            let mut v = if full { e.full_view() } else { e.public_view() };
            v["market_title"] = e.market.as_deref().and_then(|m| titles.get(m)).map(|t| json!(t)).unwrap_or(Value::Null);
            v
        })
        .collect();
    Json(json!({"now": now, "full": full, "source": if from_db { "mongodb" } else { "memory" }, "events": view})).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn event_lines_are_checked_and_trimmed() {
        let now = 1_800_000_000;
        let market = Pubkey::new_unique().to_string();
        let line = format!(r#"{{"ts": {}, "kind": "readings_late", "level": "warn", "msg": "Pyth readings not posted", "market": "{market}", "data": {{"tries": 3}}}}"#, now - 5);
        let e = parse_line("keeper", &line, now).unwrap();
        assert_eq!((e.ts, e.kind.as_str(), e.level.as_str(), e.public), (now - 5, "readings_late", "warn", true));
        assert_eq!(e.market.as_deref(), Some(market.as_str()));
        assert_eq!(e.data, Some(json!({"tries": 3})));
        // No market: internal. Odd fields are tidied, not trusted.
        let e = parse_line("swarm", r#"{"ts": 1, "kind": "Bad Kind!", "level": "loud", "msg": "stuck\nretrying", "market": "nope", "data": [1]}"#, now).unwrap();
        assert_eq!((e.ts, e.kind.as_str(), e.level.as_str(), e.public, e.market, e.data), (now, "unknown", "info", false, None, None));
        assert_eq!(e.msg, "stuckretrying");
        assert!(parse_line("x", "not json", now).is_none());
        assert!(parse_line("x", r#"{"kind": "k"}"#, now).is_none(), "no message");
        assert!(parse_line("x", &format!(r#"{{"msg": "{}"}}"#, "a".repeat(10_000)), now).is_none());
        let long = parse_line("x", &format!(r#"{{"msg": "{}"}}"#, "a".repeat(1_000)), now).unwrap();
        assert_eq!(long.msg.len(), 300);
    }

    #[test]
    fn files_are_tailed_once_and_emptied_when_read() {
        let dir = std::env::temp_dir().join(format!("predicant-events-{}-{}", std::process::id(), line!()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("keeper.events.jsonl");
        let now = predicant_sdk::health::unix_now();
        let line = |i: usize| format!("{{\"ts\": {now}, \"kind\": \"k{i}\", \"level\": \"info\", \"msg\": \"event {i}\"}}\n");
        std::fs::write(&path, format!("{}{}{{\"ts\": {now}, \"kind\": \"half", line(1), line(2))).unwrap();
        std::fs::write(dir.join("ignored.json"), "{}").unwrap();
        let tails = Tails::default();
        let got = read_files(&tails, &dir, now);
        assert_eq!(got.iter().map(|e| e.kind.as_str()).collect::<Vec<_>>(), vec!["k1", "k2"]);
        assert_eq!(got[0].source, "keeper");
        // Nothing new: nothing read again. The half line waits.
        assert!(read_files(&tails, &dir, now).is_empty());
        use std::io::Write;
        std::fs::OpenOptions::new().append(true).open(&path).unwrap().write_all(b"\", \"msg\": \"done\"}\n").unwrap();
        let got = read_files(&tails, &dir, now);
        assert_eq!(got.iter().map(|e| e.msg.as_str()).collect::<Vec<_>>(), vec!["done"]);
        // Big enough and read in full: emptied, and reading goes on from the start.
        let mut f = std::fs::OpenOptions::new().append(true).open(&path).unwrap();
        for i in 0..1_000 {
            f.write_all(line(i).as_bytes()).unwrap();
        }
        assert_eq!(read_files(&tails, &dir, now).len(), 1_000);
        assert_eq!(std::fs::metadata(&path).unwrap().len(), 0);
        f.write_all(line(7).as_bytes()).unwrap();
        assert_eq!(read_files(&tails, &dir, now).iter().map(|e| e.kind.as_str()).collect::<Vec<_>>(), vec!["k7"]);
        // The writer moves a full file aside: its last lines are still read, then the new file's.
        f.write_all(line(8).as_bytes()).unwrap();
        std::fs::rename(&path, dir.join("keeper.events.jsonl.1")).unwrap();
        std::fs::write(&path, line(9)).unwrap();
        assert_eq!(read_files(&tails, &dir, now).iter().map(|e| e.kind.as_str()).collect::<Vec<_>>(), vec!["k8", "k9"]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_log_caps_writes_and_filters_for_the_public() {
        let log = EventLog::default();
        let now = predicant_sdk::health::unix_now();
        for i in 0..(MAX_WRITES_PER_HOUR + 5) {
            log.push(Event { ts: now, kind: "k".into(), level: if i % 2 == 0 { "warn".into() } else { "info".into() }, msg: format!("{i}"), market: None, data: None, source: "keeper".into(), public: i % 3 == 0 });
        }
        assert_eq!(log.take_unwritten().len(), MAX_WRITES_PER_HOUR as usize);
        let c = log.counts(now);
        assert_eq!(c["not_stored_over_cap"], 5);
        let public = Filter { public_only: true, since: now - 10, ..Default::default() };
        assert!(log.latest(&public, 50).iter().all(|e| e.public));
        let warn = Filter { level: 1, since: now - 10, ..Default::default() };
        assert!(log.latest(&warn, 50).iter().all(|e| e.level == "warn"));
        let e = Event::gateway("relay_send_failed", "warn", "x", Some(json!({"k": 1})));
        assert!(!e.public, "send failures need the token");
        assert!(e.public_view().get("data").is_none());
        assert!(Event::gateway("issue_opened", "warn", "x", None).public);
    }

    #[test]
    fn the_token_is_checked_exactly() {
        let configured = "aaaaaaaaaaaaaaaa";
        let mut h = HeaderMap::new();
        assert!(!authorized(&h, Some(configured)));
        h.insert("authorization", format!("Bearer {configured}").parse().unwrap());
        assert!(authorized(&h, Some(configured)));
        assert!(!authorized(&h, Some("aaaaaaaaaaaaaaab")));
        assert!(!authorized(&h, None), "no token configured: nobody");
        let mut h = HeaderMap::new();
        h.insert("x-ops-token", configured.parse().unwrap());
        assert!(authorized(&h, Some(configured)));
    }
}
