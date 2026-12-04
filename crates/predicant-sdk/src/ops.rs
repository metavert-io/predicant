//! What the bots do and what goes wrong, in small bounded pieces for the
//! health report's `ops` object (docs/OPS.md): send failures grouped by
//! cause, counts per hour, failure streaks, and latencies. Nothing here makes
//! an RPC call or grows without bound; every string kept is scrubbed of URLs'
//! paths and queries (an RPC URL carries its key) and capped.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::sync::OnceLock;

use serde_json::{json, Map, Value};

/// The most characters of any message kept (examples, last errors, events).
pub const MAX_TEXT: usize = 300;
/// The most causes, streak keys or other keys a map holds; past it the
/// entry seen longest ago makes room.
pub const MAX_KEYS: usize = 32;
/// Hours of counts kept (one day).
pub const KEEP_HOURS: usize = 24;
/// Failures in a row (with the same cause) that make something "stuck".
pub const STUCK_AFTER: u32 = 3;

// ---------------------------------------------------------------- scrubbing

/// `msg` with every URL cut to its scheme and host (paths and queries can
/// carry keys: Helius puts its key in `?api-key=`, others in the path), any
/// `key=`/`token=` value hidden, control characters turned into spaces, and
/// at most [`MAX_TEXT`] characters.
pub fn scrub(msg: &str) -> String {
    let mut out = String::with_capacity(msg.len().min(MAX_TEXT + 8));
    let mut rest = msg;
    while let Some(i) = find_url(rest) {
        out.push_str(&rest[..i]);
        let url = &rest[i..];
        let end = url.find(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | ')' | '>' | ']' | ',')).unwrap_or(url.len());
        let (scheme, after) = url[..end].split_once("://").unwrap_or(("", &url[..end]));
        // user:password@host
        let after = after.rsplit_once('@').map(|(_, h)| h).unwrap_or(after);
        let host = after.split(['/', '?', '#']).next().unwrap_or("");
        out.push_str(scheme);
        out.push_str("://");
        out.push_str(host);
        if host.len() < after.len() {
            out.push_str("/…");
        }
        rest = &url[end..];
    }
    out.push_str(rest);
    let out = hide_secret_params(&out);
    crate::net::clip(&out, MAX_TEXT)
}

fn find_url(s: &str) -> Option<usize> {
    let lower = s.to_ascii_lowercase();
    ["https://", "http://", "wss://", "ws://"].iter().filter_map(|p| lower.find(p)).min()
}

/// `api-key=…`, `apikey=…`, `api_key=…`, `token=…`, `key=…`, `secret=…`,
/// `password=…` values replaced by `***`.
fn hide_secret_params(s: &str) -> String {
    const NAMES: [&str; 7] = ["api-key=", "api_key=", "apikey=", "token=", "secret=", "password=", "key="];
    let lower = s.to_ascii_lowercase();
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    'outer: while i < s.len() {
        for n in NAMES {
            if lower[i..].starts_with(n) && (i == 0 || !lower.as_bytes()[i - 1].is_ascii_alphanumeric()) {
                out.push_str(&s[i..i + n.len()]);
                out.push_str("***");
                i += n.len();
                while i < s.len() && !matches!(s.as_bytes()[i], b'&' | b' ' | b'"' | b'\'' | b',' | b')' | b'\n') {
                    i += 1;
                }
                continue 'outer;
            }
        }
        let c = s[i..].chars().next().unwrap();
        out.push(c);
        i += c.len_utf8();
    }
    out
}

// ---------------------------------------------------------------- causes

static IDL_ERRORS: OnceLock<HashMap<u32, String>> = OnceLock::new();

/// The program's error names by code, from its IDL (the same file the web app reads).
fn idl_errors() -> &'static HashMap<u32, String> {
    IDL_ERRORS.get_or_init(|| {
        let idl: Value = serde_json::from_str(include_str!("../../../web/src/idl/predicant.json")).unwrap_or_default();
        idl["errors"]
            .as_array()
            .map(|a| a.iter().filter_map(|e| Some((u32::try_from(e["code"].as_u64()?).ok()?, e["name"].as_str()?.to_string()))).collect())
            .unwrap_or_default()
    })
}

/// The name of custom program error `code`: Predicant's own (6000 and up,
/// from the IDL), Anchor's commonest framework errors, or None.
pub fn program_error_name(code: u32) -> Option<String> {
    if let Some(n) = idl_errors().get(&code) {
        return Some(n.clone());
    }
    let anchor = match code {
        100 => "InstructionMissing",
        101 => "InstructionFallbackNotFound",
        102 => "InstructionDidNotDeserialize",
        2000 => "ConstraintMut",
        2001 => "ConstraintHasOne",
        2002 => "ConstraintSigner",
        2003 => "ConstraintRaw",
        2004 => "ConstraintOwner",
        2006 => "ConstraintSeeds",
        2012 => "ConstraintAddress",
        2014 => "ConstraintTokenMint",
        2015 => "ConstraintTokenOwner",
        3001 => "AccountDiscriminatorNotFound",
        3002 => "AccountDiscriminatorMismatch",
        3003 => "AccountDidNotDeserialize",
        3007 => "AccountOwnedByWrongProgram",
        3010 => "AccountNotSigner",
        3012 => "AccountNotInitialized",
        3014 => "AccountNotAssociatedTokenAccount",
        _ => return None,
    };
    Some(anchor.to_string())
}

fn word_after<'a>(text: &'a str, marker: &str) -> Option<&'a str> {
    let i = text.find(marker)? + marker.len();
    let w: &str = text[i..].split(|c: char| !c.is_ascii_alphanumeric() && c != '_').next()?;
    (!w.is_empty()).then_some(w)
}

/// The custom error code in "custom program error: 0x1771" or `"Custom":6001`.
fn custom_code(text: &str) -> Option<u32> {
    if let Some(hex) = word_after(text, "custom program error: 0x") {
        return u32::from_str_radix(hex, 16).ok();
    }
    word_after(text, "\"Custom\":").and_then(|d| d.parse().ok())
}

/// A failed send's cause, as a short key: the program's error name for a
/// custom program error (`OrderTooSmall`, `AccountNotInitialized`), else one
/// of the snake_case causes listed in docs/OPS.md (`blockhash_not_found`,
/// `insufficient_funds`, `rate_limited`, `simulation_failed`, ...), or `other`.
pub fn classify(text: &str) -> String {
    if let Some(name) = word_after(text, "Error Code: ") {
        return name.to_string();
    }
    if let Some(code) = custom_code(text) {
        return match program_error_name(code) {
            Some(n) => n,
            // The token program's InsufficientFunds is custom error 1.
            None if code == 1 => "insufficient_funds".into(),
            None => format!("custom_error_{code}"),
        };
    }
    let lower = text.to_ascii_lowercase();
    let has = |s: &str| lower.contains(s);
    let cause = if has("blockhash not found") || has("blockhashnotfound") {
        "blockhash_not_found"
    } else if has("block height exceeded") || has("transactionexpired") {
        "blockhash_expired"
    } else if has("insufficientfundsforrent") || has("insufficient funds for rent") {
        "insufficient_funds_for_rent"
    } else if has("insufficient funds") || has("insufficient lamports") || has("insufficientfunds") {
        "insufficient_funds"
    } else if has("no record of a prior credit") || has("accountnotfound") {
        "fee_payer_empty"
    } else if has("rate limit") || has("http 429") || has("status 429") || has("error 429") || has("too many requests") {
        "rate_limited"
    } else if has("not confirmed in time") || has("was not confirmed") {
        "not_confirmed"
    } else if has("already been processed") || has("alreadyprocessed") {
        "already_processed"
    } else if has("too large") {
        "tx_too_large"
    } else if has("node is behind") || has("-32005") || has("unhealthy") {
        "node_unhealthy"
    } else if has("simulation failed") {
        "simulation_failed"
    } else if has("timed out") || has("timeout") {
        "timeout"
    } else if has("transport error") || has("error sending request") || has("connection") || has("dns") {
        "transport"
    } else if let Some(code) = word_after(text, "RPC error ").or_else(|| word_after(text, "RPC error -")) {
        return format!("rpc_error_{code}");
    } else {
        "other"
    };
    cause.to_string()
}

/// [`classify`] for a send's structured error.
pub fn classify_send(e: &crate::tx::SendError) -> String {
    use crate::rpc::RpcError;
    use crate::tx::SendError;
    match e {
        SendError::Rpc(RpcError::RateLimited { .. }) => "rate_limited".into(),
        SendError::Rpc(RpcError::Transport(m)) => match classify(m).as_str() {
            "timeout" => "timeout".into(),
            _ => "transport".into(),
        },
        SendError::Rpc(RpcError::Decode(_)) => "rpc_decode".into(),
        SendError::Rpc(RpcError::Rpc { code, message, logs }) => {
            let c = classify(&format!("{message}\n{}", logs.join("\n")));
            if c == "other" { format!("rpc_error_{}", code.unsigned_abs()) } else { c }
        }
        SendError::Sign(_) => "sign".into(),
        SendError::Failed(m) => match classify(m) {
            c if c == "other" => "tx_failed".into(),
            c => c,
        },
        SendError::Timeout => "not_confirmed".into(),
    }
}

// ---------------------------------------------------------------- windows

/// A count over the last hour (by minute) and the last day (by hour).
#[derive(Clone, Debug, Default)]
pub struct Rolling {
    minutes: VecDeque<(i64, u64)>,
    hours: VecDeque<(i64, u64)>,
}

impl Rolling {
    pub fn add(&mut self, now: i64, n: u64) {
        let m = now - now.rem_euclid(60);
        let h = now - now.rem_euclid(3_600);
        match self.minutes.back_mut() {
            Some((t, c)) if *t == m => *c += n,
            _ => self.minutes.push_back((m, n)),
        }
        match self.hours.back_mut() {
            Some((t, c)) if *t == h => *c += n,
            _ => self.hours.push_back((h, n)),
        }
        self.prune(now);
    }

    fn prune(&mut self, now: i64) {
        while self.minutes.front().is_some_and(|(t, _)| *t <= now - 3_600) || self.minutes.len() > 60 {
            self.minutes.pop_front();
        }
        while self.hours.front().is_some_and(|(t, _)| *t <= now - 86_400) || self.hours.len() > KEEP_HOURS {
            self.hours.pop_front();
        }
    }

    /// Counted in the last 60 minutes.
    pub fn hour(&self, now: i64) -> u64 {
        self.minutes.iter().filter(|(t, _)| *t > now - 3_600).map(|(_, c)| c).sum()
    }

    /// Counted in the hour buckets of the last 24 hours.
    pub fn day(&self, now: i64) -> u64 {
        self.hours.iter().filter(|(t, _)| *t > now - 86_400).map(|(_, c)| c).sum()
    }
}

/// Drop the entry seen longest ago until `map` has room for one more.
fn make_room<V>(map: &mut BTreeMap<String, V>, last_seen: impl Fn(&V) -> i64) {
    while map.len() >= MAX_KEYS {
        let Some(oldest) = map.iter().min_by_key(|(_, v)| last_seen(v)).map(|(k, _)| k.clone()) else { break };
        map.remove(&oldest);
    }
}

fn key_of(s: &str) -> String {
    s.chars().take(64).collect()
}

/// One cause's failures.
#[derive(Clone, Debug, Default)]
struct Cause {
    count: Rolling,
    last_ts: i64,
    example: String,
    action: String,
    market: Option<String>,
}

/// Failures grouped by cause: counts for the last hour and day, and the last
/// example of each. At most [`MAX_KEYS`] causes.
#[derive(Clone, Debug, Default)]
pub struct Causes(BTreeMap<String, Cause>);

impl Causes {
    pub fn record(&mut self, cause: &str, action: &str, market: Option<&str>, example: &str, now: i64) {
        let key = key_of(cause);
        if !self.0.contains_key(&key) {
            make_room(&mut self.0, |c| c.last_ts);
        }
        let c = self.0.entry(key).or_default();
        c.count.add(now, 1);
        c.last_ts = now;
        c.example = scrub(example);
        c.action = key_of(action);
        c.market = market.map(key_of);
    }

    /// `{"<cause>": {"hour", "day", "last_ts", "example", "action", "market"}}`,
    /// causes with nothing in the last day left out.
    pub fn json(&self, now: i64) -> Value {
        let mut out = Map::new();
        for (k, c) in &self.0 {
            let day = c.count.day(now);
            if day == 0 {
                continue;
            }
            out.insert(k.clone(), json!({
                "hour": c.count.hour(now), "day": day, "last_ts": c.last_ts,
                "example": c.example, "action": c.action, "market": c.market,
            }));
        }
        Value::Object(out)
    }
}

/// Counts per hour, by group (`sent`, `failed`, `refused`, `skipped`...) and
/// key, for the last [`KEEP_HOURS`] hours. At most [`MAX_KEYS`] keys a group.
#[derive(Clone, Debug, Default)]
pub struct Hourly(VecDeque<(i64, Groups)>);

/// One hour's counts: group to key to count.
type Groups = BTreeMap<String, BTreeMap<String, u64>>;

impl Hourly {
    pub fn add(&mut self, group: &str, key: &str, now: i64) {
        let h = now - now.rem_euclid(3_600);
        if self.0.back().map(|(t, _)| *t) != Some(h) {
            self.0.push_back((h, BTreeMap::new()));
            while self.0.len() > KEEP_HOURS || self.0.front().is_some_and(|(t, _)| *t <= h - KEEP_HOURS as i64 * 3_600) {
                self.0.pop_front();
            }
        }
        let groups = &mut self.0.back_mut().unwrap().1;
        if !groups.contains_key(group) && groups.len() >= MAX_KEYS {
            return;
        }
        let g = groups.entry(key_of(group)).or_default();
        let key = key_of(key);
        if !g.contains_key(&key) && g.len() >= MAX_KEYS {
            *g.entry("other".into()).or_default() += 1;
            return;
        }
        *g.entry(key).or_default() += 1;
    }

    /// The count of `key` in `group` over the hours starting after `since`.
    pub fn total(&self, group: &str, key: &str, since: i64) -> u64 {
        self.0.iter().filter(|(t, _)| *t >= since - since.rem_euclid(3_600)).filter_map(|(_, g)| g.get(group)?.get(key)).sum()
    }

    /// `[{"ts": <hour start>, "<group>": {"<key>": n}}]`, oldest first.
    pub fn json(&self) -> Value {
        Value::Array(
            self.0
                .iter()
                .map(|(ts, groups)| {
                    let mut o = Map::new();
                    o.insert("ts".into(), json!(ts));
                    for (g, keys) in groups {
                        o.insert(g.clone(), json!(keys));
                    }
                    Value::Object(o)
                })
                .collect(),
        )
    }
}

/// One thing's run of failures (an agent, or a market and action).
#[derive(Clone, Debug, Default)]
struct Run {
    cause: String,
    streak: u32,
    since: i64,
    last_ts: i64,
    example: String,
    market: Option<String>,
    action: String,
}

/// Failure streaks by key: the same cause again extends a streak, another
/// cause starts a new one, a success ends it. A streak of [`STUCK_AFTER`] or
/// more is "stuck". At most [`MAX_KEYS`] keys.
#[derive(Clone, Debug, Default)]
pub struct Streaks(BTreeMap<String, Run>);

impl Streaks {
    /// A failure; returns the streak now (equal to [`STUCK_AFTER`] the moment it becomes stuck).
    pub fn failed(&mut self, key: &str, cause: &str, action: &str, market: Option<&str>, example: &str, now: i64) -> u32 {
        let k = key_of(key);
        if !self.0.contains_key(&k) {
            make_room(&mut self.0, |r| r.last_ts);
        }
        let r = self.0.entry(k).or_default();
        if r.cause == cause && r.streak > 0 {
            r.streak += 1;
        } else {
            *r = Run { cause: key_of(cause), streak: 1, since: now, ..Default::default() };
        }
        r.last_ts = now;
        r.example = scrub(example);
        r.market = market.map(key_of);
        r.action = key_of(action);
        r.streak
    }

    pub fn ok(&mut self, key: &str) {
        self.0.remove(key);
    }

    pub fn streak(&self, key: &str) -> u32 {
        self.0.get(key).map_or(0, |r| r.streak)
    }

    /// Streaks of at least [`STUCK_AFTER`], longest first:
    /// `[{"key", "cause", "streak", "since", "last_ts", "example", "market", "action"}]`.
    /// A streak with no failure for a day is dropped.
    pub fn stuck_json(&self, now: i64) -> Value {
        let mut v: Vec<(&String, &Run)> = self.0.iter().filter(|(_, r)| r.streak >= STUCK_AFTER && r.last_ts > now - 86_400).collect();
        v.sort_by_key(|(_, r)| std::cmp::Reverse(r.streak));
        Value::Array(
            v.iter()
                .map(|(k, r)| json!({
                    "key": k, "cause": r.cause, "streak": r.streak, "since": r.since, "last_ts": r.last_ts,
                    "example": r.example, "market": r.market, "action": r.action,
                }))
                .collect(),
        )
    }
}

/// The last few hundred latencies (milliseconds), for p50 and p95.
#[derive(Clone, Debug, Default)]
pub struct Latencies(VecDeque<u64>);

impl Latencies {
    pub const KEEP: usize = 200;

    pub fn add(&mut self, ms: u64) {
        if self.0.len() >= Self::KEEP {
            self.0.pop_front();
        }
        self.0.push_back(ms);
    }

    /// The `q` quantile (0..=1) of what's kept, nearest rank; None when empty.
    pub fn quantile(&self, q: f64) -> Option<u64> {
        if self.0.is_empty() {
            return None;
        }
        let mut v: Vec<u64> = self.0.iter().copied().collect();
        v.sort_unstable();
        let rank = ((q.clamp(0.0, 1.0) * v.len() as f64).ceil() as usize).clamp(1, v.len());
        Some(v[rank - 1])
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scrub_hides_rpc_keys_and_paths() {
        let s = scrub("error sending request for url (https://devnet.helius-rpc.com/?api-key=abcd-1234): timed out");
        assert_eq!(s, "error sending request for url (https://devnet.helius-rpc.com/…): timed out");
        assert!(!scrub("wss://user:pw@rpc.example/v1/SECRETPATH x").contains("SECRET"));
        assert!(!scrub("wss://user:pw@rpc.example/v1/SECRETPATH x").contains("pw"));
        assert_eq!(scrub("bad api-key=XYZ&x=1 here"), "bad api-key=***&x=1 here");
        assert_eq!(scrub("monkey=banana"), "monkey=banana", "only whole parameter names");
        assert_eq!(scrub(&"a".repeat(1_000)).chars().count(), MAX_TEXT + 1, "capped (with an ellipsis)");
        assert_eq!(scrub("line\nbreak"), "line break");
    }

    #[test]
    fn program_errors_come_back_by_name() {
        // The IDL and the program agree.
        assert_eq!(program_error_name(6000).as_deref(), Some("EventIdMismatch"));
        let first = predicant::errors::PredicantError::EventIdMismatch;
        assert_eq!(program_error_name(u32::from(first)), Some(first.name()));
        assert_eq!(program_error_name(3012).as_deref(), Some("AccountNotInitialized"));
        assert_eq!(program_error_name(1), None);
        assert_eq!(classify("RPC error -32002: Transaction simulation failed: Error processing Instruction 1: custom program error: 0x1770"), "EventIdMismatch");
        assert_eq!(classify("transaction failed: {\"InstructionError\":[1,{\"Custom\":6001}]}"), "BadCloseTime");
        assert_eq!(classify("Program log: AnchorError occurred. Error Code: BatchNotReady. Error Number: 6010."), "BatchNotReady");
        assert_eq!(classify("custom program error: 0x1"), "insufficient_funds");
        assert_eq!(classify("{\"InstructionError\":[0,{\"Custom\":99999}]}"), "custom_error_99999");
    }

    #[test]
    fn common_send_failures_are_grouped() {
        let cases = [
            ("RPC error -32002: Transaction simulation failed: Blockhash not found", "blockhash_not_found"),
            ("RPC error -32002: Transaction simulation failed: Attempt to debit an account but found no record of a prior credit.", "fee_payer_empty"),
            ("Transfer: insufficient lamports 100, need 2000", "insufficient_funds"),
            ("RPC rate limited", "rate_limited"),
            ("HTTP 429 Too Many Requests", "rate_limited"),
            ("transaction was not confirmed in time", "not_confirmed"),
            ("RPC error -32002: Transaction simulation failed: This transaction has already been processed", "already_processed"),
            ("RPC error -32005: Node is behind by 42 slots", "node_unhealthy"),
            ("RPC transport error: error sending request", "transport"),
            ("RPC error -32602: invalid params", "rpc_error_32602"),
            ("Simulation failed. Message: something odd", "simulation_failed"),
            ("signature verification failure", "other"),
        ];
        for (text, want) in cases {
            assert_eq!(classify(text), want, "{text}");
        }
        use crate::rpc::RpcError;
        use crate::tx::SendError;
        assert_eq!(classify_send(&SendError::Timeout), "not_confirmed");
        assert_eq!(classify_send(&SendError::Rpc(RpcError::RateLimited { retry_after: None })), "rate_limited");
        assert_eq!(classify_send(&SendError::Failed("{\"InstructionError\":[0,\"InvalidAccountData\"]}".into())), "tx_failed");
        let sim = SendError::Rpc(RpcError::Rpc {
            code: -32002,
            message: "Transaction simulation failed: Error processing Instruction 1: custom program error: 0x177a".into(),
            logs: vec!["Program log: AnchorError caused by account: batch. Error Code: AccountNotInitialized. Error Number: 3012.".into()],
        });
        assert_eq!(classify_send(&sim), "AccountNotInitialized", "the log's name first");
        let odd = SendError::Rpc(RpcError::Rpc { code: -32000, message: "something new".into(), logs: vec![] });
        assert_eq!(classify_send(&odd), "rpc_error_32000");
    }

    #[test]
    fn rolling_counts_forget_old_minutes_and_hours() {
        let mut r = Rolling::default();
        r.add(0, 2);
        r.add(1_800, 1);
        assert_eq!((r.hour(1_800), r.day(1_800)), (3, 3));
        assert_eq!(r.hour(3_650), 1, "the first minute is over an hour old");
        assert_eq!(r.day(3_650), 3);
        assert_eq!((r.hour(90_000), r.day(90_000)), (0, 0));
        for t in 0..10_000 {
            r.add(t * 60, 1);
        }
        assert!(r.minutes.len() <= 60 && r.hours.len() <= KEEP_HOURS, "bounded");
    }

    #[test]
    fn causes_keep_the_last_example_and_stay_bounded() {
        let mut c = Causes::default();
        c.record("blockhash_not_found", "clear", Some("Mkt1"), "Blockhash not found https://x.io/?api-key=K", 100);
        c.record("blockhash_not_found", "deliver", None, "again", 200);
        let j = c.json(200);
        assert_eq!(j["blockhash_not_found"]["hour"], 2);
        assert_eq!(j["blockhash_not_found"]["example"], "again");
        assert_eq!(j["blockhash_not_found"]["action"], "deliver");
        for i in 0..100 {
            c.record(&format!("cause_{i}"), "a", None, "x", 300 + i);
        }
        assert_eq!(c.0.len(), MAX_KEYS);
        assert!(c.0.contains_key("cause_99") && !c.0.contains_key("blockhash_not_found"), "the oldest went");
        assert_eq!(c.json(300 + 2 * 86_400), json!({}), "a day later nothing is shown");
    }

    #[test]
    fn hourly_counts_roll_over_and_cap_keys() {
        let mut h = Hourly::default();
        h.add("sent", "clear", 10);
        h.add("sent", "clear", 20);
        h.add("refused", "over_budget", 3_610);
        let j = h.json();
        assert_eq!(j[0], json!({"ts": 0, "sent": {"clear": 2}}));
        assert_eq!(j[1], json!({"ts": 3_600, "refused": {"over_budget": 1}}));
        assert_eq!(h.total("sent", "clear", 0), 2);
        for i in 0..100 {
            h.add("skipped", &format!("k{i}"), 3_700);
        }
        assert_eq!(h.json()[1]["skipped"].as_object().unwrap().len(), MAX_KEYS + 1, "32 keys and `other`");
        for d in 0..100 {
            h.add("sent", "clear", d * 3_600);
        }
        assert_eq!(h.0.len(), KEEP_HOURS);
    }

    #[test]
    fn the_same_failure_three_times_is_stuck() {
        let mut s = Streaks::default();
        assert_eq!(s.failed("degen", "mandate_budget", "order", None, "needs 34.52", 1), 1);
        assert_eq!(s.failed("degen", "mandate_budget", "order", None, "needs 34.53", 2), 2);
        assert_eq!(s.stuck_json(2), json!([]));
        assert_eq!(s.failed("degen", "mandate_budget", "order", None, "needs 34.54", 3), STUCK_AFTER);
        let j = s.stuck_json(3);
        assert_eq!(j[0]["streak"], 3);
        assert_eq!(j[0]["since"], 1);
        assert_eq!(j[0]["example"], "needs 34.54");
        // Another cause starts over; a success ends it.
        assert_eq!(s.failed("degen", "rate_limited", "order", None, "429", 4), 1);
        s.failed("degen", "rate_limited", "order", None, "429", 5);
        s.ok("degen");
        assert_eq!(s.streak("degen"), 0);
        for i in 0..100 {
            s.failed(&format!("k{i}"), "c", "a", None, "x", 10 + i);
        }
        assert_eq!(s.0.len(), MAX_KEYS);
    }

    #[test]
    fn latency_quantiles() {
        let mut l = Latencies::default();
        assert_eq!(l.quantile(0.5), None);
        for ms in 1..=100 {
            l.add(ms);
        }
        assert_eq!((l.quantile(0.5), l.quantile(0.95)), (Some(50), Some(95)));
        for _ in 0..1_000 {
            l.add(7);
        }
        assert_eq!(l.len(), Latencies::KEEP);
        assert_eq!(l.quantile(0.95), Some(7));
    }
}
