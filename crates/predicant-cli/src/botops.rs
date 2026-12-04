//! What the keeper and market maker report about their work (docs/OPS.md):
//! sends and failures by action, failures by cause, streaks of the same
//! failure per market, refusals and skips, what the keeper saw of the
//! witnesses it asked, and price-market readings that came late or never.
//! It all goes into the health report's `ops` object and the events file
//! through `predicant_sdk::health`; nothing here makes an RPC call.

use std::collections::{BTreeMap, HashMap};

use anchor_lang::prelude::Pubkey;
use predicant_sdk::health::{self, Level};
use predicant_sdk::ops;
use serde_json::{json, Value};

/// A failed send, with its cause (`ops::classify_send`). Shown exactly as
/// before (`<program error>: <error>`); the cause rides along for the bots.
#[derive(Debug)]
pub struct SendFailure {
    pub cause: String,
    pub msg: String,
}

impl std::fmt::Display for SendFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.msg)
    }
}

impl std::error::Error for SendFailure {}

impl SendFailure {
    pub fn of(e: &predicant_sdk::tx::SendError) -> Self {
        let msg = match e.program_error() {
            Some(name) => format!("{name}: {e}"),
            None => e.to_string(),
        };
        SendFailure { cause: ops::classify_send(e), msg }
    }
}

/// The cause of any error: a send's own, else read from its text.
pub fn cause_of(e: &anyhow::Error) -> String {
    match e.downcast_ref::<SendFailure>() {
        Some(f) => f.cause.clone(),
        None => ops::classify(&format!("{e:#}")),
    }
}

fn streak_key(action: &str, market: &Pubkey) -> String {
    format!("{market}:{action}")
}

/// `action` on `market` was sent and confirmed.
pub fn sent(action: &str, market: &Pubkey) {
    health::done(action);
    health::streak_ended(&streak_key(action, market));
}

/// `action` on `market` failed: counted by action and cause, written as a
/// `send_failed` event, and the market's streak for the action extended (a
/// `stuck` event when it reaches `ops::STUCK_AFTER`). Returns the cause.
pub fn send_failed(action: &str, market: &Pubkey, e: &anyhow::Error) -> String {
    let cause = cause_of(e);
    let m = market.to_string();
    let msg = format!("{e:#}");
    let streak = health::failed(action, &cause, Some(&m), &msg, Some(&streak_key(action, market)));
    health::event("send_failed", Level::Warn, &format!("{action} failed ({cause}): {msg}"), Some(&m), Some(json!({"action": action, "cause": cause, "streak": streak})));
    if streak == ops::STUCK_AFTER {
        health::event(
            "stuck",
            Level::Error,
            &format!("{action} has failed {streak} times in a row on this market ({cause}): {msg}"),
            Some(&m),
            Some(json!({"action": action, "cause": cause, "streak": streak})),
        );
    }
    cause
}

/// A whole pass failed (its first read, usually): counted with a streak of its own.
pub fn pass_failed(e: &anyhow::Error) {
    let cause = cause_of(e);
    let msg = format!("{e:#}");
    let streak = health::failed("pass", &cause, None, &msg, Some("pass"));
    let level = if streak >= ops::STUCK_AFTER { Level::Error } else { Level::Warn };
    health::event("pass_failed", level, &format!("A pass failed ({cause}): {msg}"), None, Some(json!({"cause": cause, "streak": streak})));
}

pub fn pass_ok() {
    health::streak_ended("pass");
}

// ---------------------------------------------------------------- keeper: witnesses

/// What the keeper saw of one witness it asked.
#[derive(Clone, Debug, Default)]
struct Seen {
    asked: u64,
    answered: u64,
    failed: u64,
    last_ok_ts: Option<i64>,
    last_error_ts: Option<i64>,
    last_error: Option<String>,
}

/// The witnesses the keeper asked, by 0x address (at most `ops::MAX_KEYS`).
#[derive(Default)]
pub struct WitnessesSeen(BTreeMap<String, Seen>);

impl WitnessesSeen {
    fn entry(&mut self, addr: &str) -> &mut Seen {
        if !self.0.contains_key(addr) && self.0.len() >= ops::MAX_KEYS {
            if let Some(oldest) = self.0.iter().min_by_key(|(_, s)| s.last_ok_ts.max(s.last_error_ts)).map(|(k, _)| k.clone()) {
                self.0.remove(&oldest);
            }
        }
        self.0.entry(addr.chars().take(64).collect()).or_default()
    }

    pub fn answered(&mut self, addr: &str, now: i64) {
        let s = self.entry(addr);
        s.asked += 1;
        s.answered += 1;
        s.last_ok_ts = Some(now);
    }

    pub fn failed(&mut self, addr: &str, why: &str, now: i64) {
        let s = self.entry(addr);
        s.asked += 1;
        s.failed += 1;
        s.last_error_ts = Some(now);
        s.last_error = Some(ops::scrub(why));
    }

    /// `{"0x…": {"asked", "answered", "failed", "last_ok_ts", "last_error_ts", "last_error"}}`.
    pub fn json(&self) -> Value {
        Value::Object(
            self.0
                .iter()
                .map(|(k, s)| {
                    (k.clone(), json!({
                        "asked": s.asked, "answered": s.answered, "failed": s.failed,
                        "last_ok_ts": s.last_ok_ts, "last_error_ts": s.last_error_ts, "last_error": s.last_error,
                    }))
                })
                .collect(),
        )
    }
}

/// Readings of one source that disagree: (addresses that saw it hold,
/// addresses that saw it not hold), or None when they agree.
pub fn disagreement(g: &predicant_sdk::attest::Gathered) -> Option<(Vec<String>, Vec<String>)> {
    use predicant_sdk::web_result;
    let by = |r: u8| -> Vec<String> {
        g.all_signed().into_iter().filter(|a| a.result == r).map(|a| predicant_sdk::witness::address_hex(&a.address)).collect()
    };
    let (yes, no) = (by(web_result::HOLDS), by(web_result::DOES_NOT_HOLD));
    (!yes.is_empty() && !no.is_empty()).then_some((yes, no))
}

// ---------------------------------------------------------------- keeper: readings

/// Why the keeper last couldn't post a market's reading, for the record when
/// it comes late: a refusal or a failed send.
#[derive(Default)]
pub struct ReadingNotes {
    why: HashMap<Pubkey, (i64, String)>,
    /// (market, reading or 255 for "missed") already reported, and when.
    told: HashMap<(Pubkey, u8), i64>,
}

/// Markets kept in [`ReadingNotes`] before the oldest are forgotten.
const MAX_NOTES: usize = 256;

impl ReadingNotes {
    pub fn note(&mut self, market: Pubkey, why: String, now: i64) {
        if self.why.len() >= MAX_NOTES && !self.why.contains_key(&market) {
            self.why.retain(|_, (t, _)| now - *t < 3_600);
            if self.why.len() >= MAX_NOTES {
                self.why.clear();
            }
        }
        self.why.insert(market, (now, ops::scrub(&why)));
    }

    /// The last reason noted for `market` since `since`.
    pub fn why(&self, market: &Pubkey, since: i64) -> Option<&str> {
        self.why.get(market).filter(|(t, _)| *t >= since).map(|(_, w)| w.as_str())
    }

    /// Whether this is the first time (market, what) is reported.
    pub fn first(&mut self, market: Pubkey, what: u8, now: i64) -> bool {
        if self.told.len() >= 4 * MAX_NOTES {
            self.told.retain(|_, t| now - *t < 2 * 86_400);
        }
        self.told.insert((market, what), now).is_none()
    }
}

/// One price market's reading that is late or missing.
#[derive(Clone, Debug, PartialEq)]
pub struct LateReading {
    pub market: Pubkey,
    /// 0, 1 or 2 (at close, +30 s, +60 s).
    pub reading: u8,
    pub due_ts: i64,
    /// Past the window: it can no longer be posted.
    pub missed: bool,
    pub why: String,
}

/// The readings of a price market not posted by `now`, more than
/// `late_secs` after their time. `posted[i]` says whether reading i is on
/// chain; `newest_publish` is the sponsored feed's newest update, if read.
/// `noted` is the keeper's own last refusal or failure for the market.
pub fn late_readings(
    market: Pubkey,
    m: &predicant_sdk::Market,
    posted: [bool; predicant_sdk::PRICE_READINGS],
    newest_publish: Option<i64>,
    noted: Option<&str>,
    now: i64,
    late_secs: i64,
) -> Vec<LateReading> {
    let Some(end) = predicant_sdk::readings::window_end(m) else { return vec![] };
    let mut out = vec![];
    for (i, done) in posted.iter().enumerate() {
        let due = predicant_sdk::readings::reading_time(m, i);
        if *done || now < due + late_secs {
            continue;
        }
        let why = match (noted, newest_publish) {
            (Some(w), _) => w.to_string(),
            (None, Some(p)) if p < due => format!("the Pyth feed account has no update at or after the reading time (newest {} s before it)", due - p),
            (None, Some(p)) if p > end => "the Pyth feed account's first update after the reading time came after the window".to_string(),
            (None, None) => "the Pyth feed account couldn't be read".to_string(),
            (None, Some(_)) => "no attempt recorded".to_string(),
        };
        out.push(LateReading { market, reading: i as u8, due_ts: due, missed: now > end, why });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn price_market(close: i64) -> predicant_sdk::Market {
        use anchor_lang::{AnchorDeserialize, Space};
        let zeros = vec![0u8; predicant_sdk::Market::INIT_SPACE + 64];
        let mut m = predicant_sdk::Market::deserialize(&mut &zeros[..]).unwrap();
        m.close_ts = close;
        m.rule = predicant_sdk::Rule::PythPrice {
            feed_id: [0; 32],
            expo: -8,
            mint: Pubkey::default(),
            test: predicant_sdk::PriceTest::Level { cmp: predicant_sdk::Cmp::Gte, level: 0 },
            max_conf_bps: 100,
            max_delay_secs: 300,
            witnesses: vec![],
            threshold: 1,
        };
        m
    }

    #[test]
    fn late_and_missed_readings_say_why() {
        let (key, close) = (Pubkey::new_unique(), 10_000);
        let m = price_market(close);
        // On time: nothing to report.
        assert!(late_readings(key, &m, [false; 3], Some(close - 5), None, close + 60, 120).is_empty());
        // Two minutes past the first reading's time, the feed still older than it.
        let late = late_readings(key, &m, [false; 3], Some(close - 5), None, close + 121, 120);
        assert_eq!(late.len(), 1);
        assert_eq!((late[0].reading, late[0].due_ts, late[0].missed), (0, close, false));
        assert!(late[0].why.contains("no update at or after the reading time"), "{}", late[0].why);
        // The keeper's own note wins; posted readings are left out.
        let late = late_readings(key, &m, [true, false, false], Some(close + 40), Some("refused: unprofitable"), close + 200, 120);
        assert_eq!(late.iter().map(|l| l.reading).collect::<Vec<_>>(), vec![1, 2]);
        assert!(late.iter().all(|l| l.why == "refused: unprofitable"));
        // Past the window: missed.
        let late = late_readings(key, &m, [true, true, false], Some(close + 70), None, close + 301, 120);
        assert_eq!(late.len(), 1);
        assert!(late[0].missed);
        assert_eq!(late[0].why, "no attempt recorded");
    }

    #[test]
    fn reading_notes_and_witnesses_stay_bounded() {
        let mut n = ReadingNotes::default();
        let k = Pubkey::new_unique();
        n.note(k, "refused: over_budget https://rpc/?api-key=X".into(), 100);
        assert_eq!(n.why(&k, 50), Some("refused: over_budget https://rpc/…"));
        assert_eq!(n.why(&k, 101), None, "too old for this reading");
        assert!(n.first(k, 0, 100) && !n.first(k, 0, 200) && n.first(k, 255, 200));
        for i in 0..1_000 {
            n.note(Pubkey::new_unique(), format!("{i}"), 10_000 + i);
        }
        assert!(n.why.len() <= MAX_NOTES);
        let mut w = WitnessesSeen::default();
        w.answered("0xaa", 1);
        w.failed("0xaa", "HTTP 503: busy", 2);
        let j = w.json();
        assert_eq!(j["0xaa"]["asked"], 2);
        assert_eq!(j["0xaa"]["failed"], 1);
        assert_eq!(j["0xaa"]["last_error"], "HTTP 503: busy");
        for i in 0..100 {
            w.answered(&format!("0x{i:02}"), 10 + i);
        }
        assert_eq!(w.0.len(), ops::MAX_KEYS);
    }

    #[test]
    fn send_failures_keep_their_text_and_cause() {
        let e = predicant_sdk::tx::SendError::Timeout;
        let f = SendFailure::of(&e);
        assert_eq!(f.to_string(), "transaction was not confirmed in time");
        let any = anyhow::Error::new(f);
        assert_eq!(cause_of(&any), "not_confirmed");
        assert_eq!(cause_of(&anyhow::anyhow!("RPC rate limited")), "rate_limited");
    }
}
