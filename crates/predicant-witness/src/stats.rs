//! What the witness reports about its work (docs/OPS.md): per witness key,
//! how long attesting takes (p50, p95), what it refused and why, and its last
//! success; per source host, requests, errors, the last error and the last
//! success; and readings of the same URL and check by this process's keys
//! that disagree. Everything is bounded; it goes into the health report's
//! `ops` object (`witnesses`, `sources`, `disagreements`) and, for failures,
//! the events file.

use std::collections::{BTreeMap, HashMap};

use predicant_sdk::health::{self, Level};
use predicant_sdk::ops::{self, Latencies, Rolling};
use predicant_sdk::web_result;
use serde_json::{json, Value};

/// Readings of one URL and check this far apart (seconds) are compared.
pub const COMPARE_SECS: i64 = 120;
/// Source hosts kept (the one seen longest ago makes room).
pub const MAX_HOSTS: usize = 2 * ops::MAX_KEYS;
const MAX_RECENT: usize = 1_024;

#[derive(Default)]
struct Key {
    address: String,
    latency: Latencies,
    attested: u64,
    /// Refusals and failures by reason.
    refused: BTreeMap<String, u64>,
    last_ok_ts: Option<i64>,
    last_error_ts: Option<i64>,
    last_error: Option<String>,
}

#[derive(Default)]
struct Host {
    requests: Rolling,
    errors: Rolling,
    fallback: u64,
    last_ok_ts: Option<i64>,
    last_error_ts: Option<i64>,
    last_error: Option<String>,
    last_seen: i64,
}

/// One recent reading: (witness index, result, extracted value).
type Reading = (usize, u8, String);

#[derive(Default)]
pub struct Stats {
    keys: Vec<Key>,
    hosts: BTreeMap<String, Host>,
    /// Digest of (URL, check) to when it was last read and what each key saw.
    recent: HashMap<[u8; 32], (i64, Vec<Reading>)>,
    disagreements: Rolling,
    last_disagreement: Option<Value>,
}

impl Stats {
    pub fn new(addresses: &[String]) -> Self {
        Stats { keys: addresses.iter().map(|a| Key { address: a.clone(), ..Default::default() }).collect(), ..Default::default() }
    }

    fn key(&mut self, index: usize) -> Option<&mut Key> {
        index.checked_sub(1).and_then(|i| self.keys.get_mut(i))
    }

    /// Witness `index` (1-based) signed a reading in `ms`.
    pub fn attested(&mut self, index: usize, ms: u64, now: i64) {
        if let Some(k) = self.key(index) {
            k.latency.add(ms);
            k.attested += 1;
            k.last_ok_ts = Some(now);
        }
    }

    /// Witness `index` refused or failed a request for `reason` (a short key).
    pub fn refused(&mut self, index: usize, reason: &str, detail: &str, now: i64) {
        if let Some(k) = self.key(index) {
            if k.refused.contains_key(reason) || k.refused.len() < ops::MAX_KEYS {
                *k.refused.entry(reason.to_string()).or_default() += 1;
            }
            k.last_error_ts = Some(now);
            k.last_error = Some(ops::scrub(&format!("{reason}: {detail}")));
        }
    }

    /// One fetch of `host`: `error` is None when it answered with a status
    /// under 400. Returns whether this is the host's first error after a
    /// success (or ever), worth an event.
    pub fn fetched(&mut self, host: &str, error: Option<&str>, fallback: bool, now: i64) -> bool {
        if !self.hosts.contains_key(host) && self.hosts.len() >= MAX_HOSTS {
            if let Some(oldest) = self.hosts.iter().min_by_key(|(_, h)| h.last_seen).map(|(k, _)| k.clone()) {
                self.hosts.remove(&oldest);
            }
        }
        let h = self.hosts.entry(host.chars().take(253).collect()).or_default();
        h.requests.add(now, 1);
        h.last_seen = now;
        if fallback {
            h.fallback += 1;
        }
        match error {
            None => {
                h.last_ok_ts = Some(now);
                false
            }
            Some(e) => {
                let first = h.last_error_ts.is_none_or(|t| h.last_ok_ts.is_some_and(|ok| ok > t));
                h.errors.add(now, 1);
                h.last_error_ts = Some(now);
                h.last_error = Some(ops::scrub(e));
                first
            }
        }
    }

    /// A reading by witness `index` of the (URL, check) with `digest`.
    /// Returns the readings it disagrees with (another key of this process
    /// read a readable, opposite result within [`COMPARE_SECS`]).
    pub fn compare(&mut self, digest: [u8; 32], index: usize, result: u8, extracted: &str, now: i64) -> Vec<Reading> {
        if self.recent.len() >= MAX_RECENT {
            self.recent.retain(|_, (t, _)| now - *t < COMPARE_SECS);
            if self.recent.len() >= MAX_RECENT {
                self.recent.clear();
            }
        }
        let e = self.recent.entry(digest).or_insert((now, vec![]));
        if now - e.0 >= COMPARE_SECS {
            e.1.clear();
        }
        e.0 = now;
        let readable = |r: u8| r == web_result::HOLDS || r == web_result::DOES_NOT_HOLD;
        let against: Vec<Reading> = if readable(result) {
            e.1.iter().filter(|(i, r, _)| *i != index && readable(*r) && *r != result).cloned().collect()
        } else {
            vec![]
        };
        e.1.retain(|(i, _, _)| *i != index);
        e.1.push((index, result, extracted.chars().take(64).collect()));
        if !against.is_empty() {
            self.disagreements.add(now, 1);
        }
        against
    }

    /// Record a disagreement's details for the report.
    pub fn note_disagreement(&mut self, v: Value) {
        self.last_disagreement = Some(v);
    }

    /// `{"<address>": {"index", "attested", "p50_ms", "p95_ms", "samples", "refused", "last_ok_ts", "last_error_ts", "last_error"}}`.
    pub fn witnesses_json(&self) -> Value {
        Value::Object(
            self.keys
                .iter()
                .enumerate()
                .map(|(i, k)| {
                    (k.address.clone(), json!({
                        "index": i + 1,
                        "attested": k.attested,
                        "p50_ms": k.latency.quantile(0.5),
                        "p95_ms": k.latency.quantile(0.95),
                        "samples": k.latency.len(),
                        "refused": k.refused,
                        "last_ok_ts": k.last_ok_ts,
                        "last_error_ts": k.last_error_ts,
                        "last_error": k.last_error,
                    }))
                })
                .collect(),
        )
    }

    /// `{"<host>": {"requests_hour", "errors_hour", "requests_day", "errors_day", "error_rate_hour", "error_rate_day", "fallback", "last_ok_ts", "last_error_ts", "last_error"}}`.
    pub fn sources_json(&self, now: i64) -> Value {
        let rate = |e: u64, r: u64| if r == 0 { Value::Null } else { json!((e as f64 / r as f64 * 1_000.0).round() / 1_000.0) };
        Value::Object(
            self.hosts
                .iter()
                .map(|(host, h)| {
                    let (rh, eh, rd, ed) = (h.requests.hour(now), h.errors.hour(now), h.requests.day(now), h.errors.day(now));
                    (host.clone(), json!({
                        "requests_hour": rh, "errors_hour": eh, "requests_day": rd, "errors_day": ed,
                        "error_rate_hour": rate(eh, rh), "error_rate_day": rate(ed, rd), "fallback": h.fallback,
                        "last_ok_ts": h.last_ok_ts, "last_error_ts": h.last_error_ts, "last_error": h.last_error,
                    }))
                })
                .collect(),
        )
    }

    /// `{"hour", "day", "last"}`.
    pub fn disagreements_json(&self, now: i64) -> Value {
        json!({"hour": self.disagreements.hour(now), "day": self.disagreements.day(now), "last": self.last_disagreement})
    }
}

/// The report's sections, worked out from `stats` each time the report is written.
pub fn register(stats: std::sync::Arc<std::sync::Mutex<Stats>>) {
    let s = stats.clone();
    health::section("witnesses", move |_| s.lock().map(|s| s.witnesses_json()).unwrap_or(Value::Null));
    let s = stats.clone();
    health::section("sources", move |now| s.lock().map(|s| s.sources_json(now)).unwrap_or(Value::Null));
    health::section("disagreements", move |now| stats.lock().map(|s| s.disagreements_json(now)).unwrap_or(Value::Null));
}

/// An event for a source host that started failing.
pub fn source_failed_event(host: &str, error: &str) {
    health::event("source_failed", Level::Warn, &format!("Fetching from {host} failed: {error}"), None, Some(json!({"host": host})));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn latency_refusals_and_last_success_per_key() {
        let mut s = Stats::new(&["0xaa".into(), "0xbb".into()]);
        for ms in [100, 200, 300, 400] {
            s.attested(1, ms, 10);
        }
        s.refused(2, "host_busy", "the source's host is busy", 11);
        s.refused(9, "x", "no such key", 11);
        let j = s.witnesses_json();
        assert_eq!(j["0xaa"]["p50_ms"], 200);
        assert_eq!(j["0xaa"]["p95_ms"], 400);
        assert_eq!(j["0xaa"]["last_ok_ts"], 10);
        assert_eq!(j["0xbb"]["refused"]["host_busy"], 1);
        assert_eq!(j["0xbb"]["last_ok_ts"], Value::Null);
        assert!(j["0xbb"]["last_error"].as_str().unwrap().starts_with("host_busy"));
    }

    #[test]
    fn sources_count_requests_and_errors() {
        let mut s = Stats::new(&[]);
        assert!(!s.fetched("api.weather.gov", None, false, 100));
        assert!(s.fetched("api.weather.gov", Some("HTTP 503"), false, 101), "the first error after a success");
        assert!(!s.fetched("api.weather.gov", Some("HTTP 503"), true, 102), "still failing: no new event");
        assert!(!s.fetched("api.weather.gov", None, true, 103));
        assert!(s.fetched("api.weather.gov", Some("request: timed out https://x/?key=K"), false, 104));
        let j = s.sources_json(104);
        let h = &j["api.weather.gov"];
        assert_eq!((h["requests_hour"].as_u64(), h["errors_hour"].as_u64()), (Some(5), Some(3)));
        assert_eq!(h["error_rate_hour"], 0.6);
        assert_eq!(h["fallback"], 2);
        assert_eq!(h["last_ok_ts"], 103);
        assert!(!h["last_error"].as_str().unwrap().contains("K"));
        for i in 0..200 {
            s.fetched(&format!("h{i}.example"), None, false, 200 + i);
        }
        assert_eq!(s.hosts.len(), MAX_HOSTS);
    }

    #[test]
    fn opposite_readings_of_one_url_disagree() {
        let mut s = Stats::new(&[]);
        let d = [7u8; 32];
        assert!(s.compare(d, 1, web_result::HOLDS, "72", 100).is_empty());
        assert!(s.compare(d, 2, web_result::HOLDS, "72", 101).is_empty());
        assert!(s.compare(d, 3, web_result::FETCH_FAILED, "", 102).is_empty(), "a failed fetch disagrees with nobody");
        let against = s.compare(d, 3, web_result::DOES_NOT_HOLD, "71", 103);
        assert_eq!(against.iter().map(|r| r.0).collect::<Vec<_>>(), vec![1, 2]);
        assert_eq!(s.disagreements_json(103)["hour"], 1);
        // Readings far apart in time are not compared.
        assert!(s.compare(d, 1, web_result::HOLDS, "73", 103 + COMPARE_SECS).is_empty());
        for i in 0..5_000u32 {
            let mut k = [0u8; 32];
            k[..4].copy_from_slice(&i.to_le_bytes());
            s.compare(k, 1, web_result::HOLDS, "x", 1_000);
        }
        assert!(s.recent.len() <= MAX_RECENT);
    }
}
