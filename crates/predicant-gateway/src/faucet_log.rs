//! The faucet's log (`GET /v1/faucet/log`): every claim it paid and every
//! claim it refused, for the Health page's Faucet tab.
//!
//! Each claim is an event in the event log (`faucet_claim`, opsevents.rs, kept
//! 30 days in MongoDB): the wallet (public on chain), the pUSDC and the SOL
//! sent, the transaction, and whether the wallet is one of ours (a known
//! demo, bot or test key: `PREDICANT_KNOWN_KEYS`, stats.rs). Refusals are
//! counted by reason (`hourly_limit`, `wallet_limit`, `cluster`,
//! `faucet_empty`) and written as one `faucet_refused` event per reason and
//! minute, so a burst of refused claims can't fill the event log.
//!
//! Nothing about the person asking is kept: no IP address, nothing from the
//! faucet's per-address guard (claims it refuses aren't recorded at all), and
//! no wallet with a refusal.
//!
//! The route answers from memory: the last 30 days (at most `MAX_CLAIMS`
//! claims), read back from MongoDB once at start. No RPC call: the faucet
//! wallet's balance and runway are the health monitor's minute samples.

use std::collections::{BTreeMap, HashSet, VecDeque};
use std::sync::Mutex;

use anchor_lang::prelude::Pubkey;
use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use mongodb::bson::{doc, Document};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::opsevents::Event;
use crate::state::Shared;

pub const CLAIM_KIND: &str = "faucet_claim";
pub const REFUSED_KIND: &str = "faucet_refused";
/// Days of claims kept in memory (the event log's own time-to-live).
pub const KEEP_DAYS: i64 = crate::opsevents::KEEP_DAYS as i64;
/// Claims kept in memory, whatever the days: 30 days at the default 60 an hour fit.
pub const MAX_CLAIMS: usize = 50_000;
/// Claims and refusal rows per answer.
pub const MAX_LIMIT: usize = 500;
const DAY: i64 = 86_400;
const SOL: f64 = 1e9;

/// Why the faucet turned a claim down. The per-address limit isn't one of
/// them: nothing from that guard is recorded.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Reason {
    /// The faucet's hourly allowance (claims or SOL) for everyone was used up.
    HourlyLimit,
    /// The wallet claimed within the last hour.
    WalletLimit,
    /// The RPC isn't devnet's (or a local validator).
    Cluster,
    /// The faucet wallet couldn't pay the fee or the rent.
    FaucetEmpty,
}

impl Reason {
    pub const ALL: [Reason; 4] = [Reason::HourlyLimit, Reason::WalletLimit, Reason::Cluster, Reason::FaucetEmpty];

    pub fn key(self) -> &'static str {
        match self {
            Reason::HourlyLimit => "hourly_limit",
            Reason::WalletLimit => "wallet_limit",
            Reason::Cluster => "cluster",
            Reason::FaucetEmpty => "faucet_empty",
        }
    }

    fn from_key(s: &str) -> Option<Reason> {
        Reason::ALL.into_iter().find(|r| r.key() == s)
    }

    fn words(self) -> &'static str {
        match self {
            Reason::HourlyLimit => "the hourly allowance was used up",
            Reason::WalletLimit => "the wallet had claimed within the hour",
            Reason::Cluster => "the RPC isn't devnet",
            Reason::FaucetEmpty => "the faucet wallet couldn't pay",
        }
    }

    /// A failed send that means the faucet wallet is out of SOL.
    pub fn from_send_error(e: &predicant_sdk::tx::SendError) -> Option<Reason> {
        matches!(predicant_sdk::ops::classify_send(e).as_str(), "insufficient_funds" | "insufficient_funds_for_rent" | "fee_payer_empty").then_some(Reason::FaucetEmpty)
    }
}

/// One claim the faucet paid.
#[derive(Clone, Debug, PartialEq)]
pub struct Claim {
    pub ts: i64,
    pub wallet: Pubkey,
    /// pUSDC in base units (6 decimals).
    pub pusdc: u64,
    /// The new-wallet SOL that went with it, in lamports (0 if none).
    pub sol_lamports: u64,
    pub signatures: Vec<String>,
    /// A known demo, bot or test key when it was paid.
    pub ours: bool,
}

impl Claim {
    pub fn event(&self) -> Event {
        let sol = if self.sol_lamports > 0 { format!(" and {} SOL", self.sol_lamports as f64 / SOL) } else { String::new() };
        let msg = format!("The faucet sent {} pUSDC{sol} to {}.", self.pusdc as f64 / 1e6, self.wallet);
        let data = json!({"wallet": self.wallet.to_string(), "pusdc": self.pusdc, "sol_lamports": self.sol_lamports, "signatures": self.signatures, "ours": self.ours});
        let mut e = Event::gateway(CLAIM_KIND, "info", &msg, Some(data));
        e.ts = self.ts;
        e
    }

    fn from_event(e: &Event) -> Option<Claim> {
        let d = e.data.as_ref()?;
        Some(Claim {
            ts: e.ts,
            wallet: d["wallet"].as_str()?.parse().ok()?,
            pusdc: d["pusdc"].as_u64().unwrap_or(0),
            sol_lamports: d["sol_lamports"].as_u64().unwrap_or(0),
            signatures: d["signatures"].as_array().map(|a| a.iter().filter_map(|s| s.as_str().map(String::from)).collect()).unwrap_or_default(),
            ours: d["ours"].as_bool().unwrap_or(false),
        })
    }
}

/// One minute's refusals for one reason, as its event.
fn refusal_event(minute: i64, reason: Reason, count: u32) -> Event {
    let msg = format!("{count} faucet claim{} refused: {}.", if count == 1 { "" } else { "s" }, reason.words());
    let level = if reason == Reason::FaucetEmpty { "warn" } else { "info" };
    let mut e = Event::gateway(REFUSED_KIND, level, &msg, Some(json!({"reason": reason.key(), "count": count})));
    e.ts = minute;
    e
}

fn refusal_from_event(e: &Event) -> Option<(i64, Reason, u32)> {
    let d = e.data.as_ref()?;
    Some((e.ts - e.ts.rem_euclid(60), Reason::from_key(d["reason"].as_str()?)?, d["count"].as_u64().unwrap_or(1).min(u32::MAX as u64) as u32))
}

/// The log in memory.
#[derive(Default)]
pub struct Log {
    inner: Mutex<Inner>,
}

#[derive(Default)]
struct Inner {
    /// Oldest first.
    claims: VecDeque<Claim>,
    /// Refusals by (minute, reason).
    refusals: BTreeMap<(i64, Reason), u32>,
    /// Those not yet written as events.
    pending: BTreeMap<(i64, Reason), u32>,
    /// The kept claims and refusals were read back from MongoDB.
    loaded: bool,
}

impl Inner {
    fn prune(&mut self, now: i64) {
        let from = now - KEEP_DAYS * DAY;
        while self.claims.front().is_some_and(|c| c.ts < from) || self.claims.len() > MAX_CLAIMS {
            self.claims.pop_front();
        }
        while self.refusals.first_key_value().is_some_and(|((m, _), _)| *m < from) {
            self.refusals.pop_first();
        }
    }
}

impl Log {
    pub fn push_claim(&self, c: Claim) {
        let mut g = self.inner.lock().unwrap();
        // Claims arrive in time order; one read back from MongoDB may not.
        let at = g.claims.iter().rposition(|x| x.ts <= c.ts).map(|i| i + 1).unwrap_or(0);
        g.claims.insert(at, c.clone());
        g.prune(c.ts);
    }

    pub fn push_refusal(&self, ts: i64, reason: Reason) {
        let minute = ts - ts.rem_euclid(60);
        let mut g = self.inner.lock().unwrap();
        *g.refusals.entry((minute, reason)).or_insert(0) += 1;
        *g.pending.entry((minute, reason)).or_insert(0) += 1;
        g.prune(ts);
    }

    /// Minutes that have ended (all of them with `now` = i64::MAX): their refusal events.
    pub fn take_finished(&self, now: i64) -> Vec<Event> {
        let mut g = self.inner.lock().unwrap();
        let done: Vec<(i64, Reason)> = g.pending.keys().filter(|(m, _)| m.saturating_add(60) <= now).copied().collect();
        done.into_iter().filter_map(|k| g.pending.remove(&k).map(|n| refusal_event(k.0, k.1, n))).collect()
    }

    /// Merge what MongoDB kept with what this process has recorded meanwhile.
    fn merge(&self, claims: Vec<Claim>, refusals: Vec<(i64, Reason, u32)>, now: i64) {
        let mut g = self.inner.lock().unwrap();
        let seen: HashSet<(i64, Pubkey)> = g.claims.iter().map(|c| (c.ts, c.wallet)).collect();
        let mut all: Vec<Claim> = claims.into_iter().filter(|c| !seen.contains(&(c.ts, c.wallet))).collect();
        all.extend(g.claims.drain(..));
        all.sort_by_key(|c| c.ts);
        g.claims = all.into();
        for (m, r, n) in refusals {
            // A minute this process already counted was written by it: don't count it twice.
            g.refusals.entry((m, r)).or_insert(n);
        }
        g.loaded = true;
        g.prune(now);
    }
}

/// Record a claim the faucet paid.
pub fn claimed(st: &Shared, wallet: Pubkey, pusdc: u64, sol_lamports: u64, signature: &str) {
    let c = Claim { ts: predicant_sdk::health::unix_now(), wallet, pusdc, sol_lamports, signatures: vec![signature.to_string()], ours: st.cfg.known.has(&wallet) };
    crate::opsevents::record(st, c.event());
    st.monitor.faucet.push_claim(c);
}

/// Record a refused claim (counted now, written as an event when its minute ends).
pub fn refused(st: &Shared, reason: Reason) {
    st.monitor.faucet.push_refusal(predicant_sdk::health::unix_now(), reason);
}

/// Write the refusals of minutes that have ended to the event log; `all` at shutdown.
pub fn tick(st: &Shared, all: bool) {
    let now = if all { i64::MAX } else { predicant_sdk::health::unix_now() };
    for e in st.monitor.faucet.take_finished(now) {
        crate::opsevents::record(st, e);
    }
}

/// At start: read the last 30 days' claims and refusals back from MongoDB,
/// trying again for a few minutes if it can't be read.
pub async fn load(st: Shared) {
    let Some(db) = st.db.clone() else { return };
    let coll = db.collection::<Document>(crate::opsevents::COLLECTION);
    let index = mongodb::IndexModel::builder().keys(doc! {"kind": 1, "ts": -1}).build();
    if let Err(e) = coll.create_index(index).await {
        tracing::warn!("couldn't index the faucet log: {}", crate::logs::mask(&e.to_string()));
    }
    for attempt in 0..10 {
        match read_kept(&coll).await {
            Ok((claims, refusals)) => {
                let n = claims.len();
                st.monitor.faucet.merge(claims, refusals, predicant_sdk::health::unix_now());
                tracing::info!("faucet log: {n} claims from the last {KEEP_DAYS} days");
                return;
            }
            Err(e) => {
                tracing::warn!("faucet log not read from MongoDB (attempt {}): {}", attempt + 1, crate::logs::mask(&e));
                tokio::time::sleep(std::time::Duration::from_secs(30)).await;
            }
        }
    }
}

async fn read_kept(coll: &mongodb::Collection<Document>) -> Result<(Vec<Claim>, Vec<(i64, Reason, u32)>), String> {
    use futures::TryStreamExt;
    let since = mongodb::bson::DateTime::from_millis((predicant_sdk::health::unix_now() - KEEP_DAYS * DAY) * 1000);
    let read = |kind: &'static str, limit: i64| {
        coll.find(doc! {"kind": kind, "ts": {"$gte": since}}).sort(doc! {"ts": -1}).limit(limit).max_time(std::time::Duration::from_secs(30))
    };
    let docs: Vec<Document> = read(CLAIM_KIND, MAX_CLAIMS as i64).await.map_err(|e| e.to_string())?.try_collect().await.map_err(|e| e.to_string())?;
    let claims = docs.iter().filter_map(Event::from_doc).filter_map(|e| Claim::from_event(&e)).collect();
    // At most four a minute.
    let docs: Vec<Document> = read(REFUSED_KIND, 4 * 1440 * KEEP_DAYS).await.map_err(|e| e.to_string())?.try_collect().await.map_err(|e| e.to_string())?;
    let refusals = docs.iter().filter_map(Event::from_doc).filter_map(|e| refusal_from_event(&e)).collect();
    Ok((claims, refusals))
}

// ---------------------------------------------------------------- GET /v1/faucet/log

#[derive(Deserialize, Default)]
pub struct LogQ {
    limit: Option<usize>,
    since: Option<i64>,
    ours: Option<String>,
}

/// What a request asks for, checked.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Filter {
    pub limit: usize,
    pub since: i64,
    /// Some(true): only our wallets; Some(false): only outside ones.
    pub ours: Option<bool>,
}

impl Filter {
    pub fn parse(q: &LogQ, now: i64) -> Result<Filter, &'static str> {
        let ours = match q.ours.as_deref().map(str::trim) {
            None | Some("" | "all") => None,
            Some("true" | "1" | "yes" | "ours") => Some(true),
            Some("false" | "0" | "no" | "others") => Some(false),
            Some(_) => return Err("ours is true, false or all"),
        };
        let since = q.since.unwrap_or(now - KEEP_DAYS * DAY).max(now - KEEP_DAYS * DAY);
        Ok(Filter { limit: q.limit.unwrap_or(100).clamp(1, MAX_LIMIT), since, ours })
    }
}

/// The faucet wallet as the health monitor last saw it.
pub struct FaucetWallet {
    pub address: String,
    pub lamports: Option<u64>,
    pub low_lamports: u64,
    pub runway: crate::snapshots::Runway,
}

/// Totals over the last `secs`.
fn totals(g: &Inner, known: &crate::stats::KnownKeys, now: i64, secs: i64) -> Value {
    let from = now - secs;
    let (mut claims, mut pusdc, mut sol, mut with_sol) = (0u64, 0u64, 0u64, 0u64);
    let (mut o_claims, mut o_pusdc, mut o_sol) = (0u64, 0u64, 0u64);
    let (mut wallets, mut o_wallets) = (HashSet::new(), HashSet::new());
    for c in g.claims.iter().rev().take_while(|c| c.ts >= from) {
        claims += 1;
        pusdc += c.pusdc;
        sol += c.sol_lamports;
        with_sol += (c.sol_lamports > 0) as u64;
        wallets.insert(c.wallet);
        if c.ours || known.has(&c.wallet) {
            o_claims += 1;
            o_pusdc += c.pusdc;
            o_sol += c.sol_lamports;
            o_wallets.insert(c.wallet);
        }
    }
    let mut refused: BTreeMap<&str, u64> = Reason::ALL.iter().map(|r| (r.key(), 0)).collect();
    for ((m, r), n) in g.refusals.range((from - from.rem_euclid(60), Reason::HourlyLimit)..) {
        if *m >= from - 59 {
            *refused.entry(r.key()).or_insert(0) += *n as u64;
        }
    }
    let refused_total: u64 = refused.values().sum();
    json!({
        "claims": claims,
        "wallets": wallets.len(),
        "pusdc": pusdc,
        "sol_lamports": sol,
        "claims_with_sol": with_sol,
        "refused": refused,
        "refused_total": refused_total,
        "ours": {"claims": o_claims, "wallets": o_wallets.len(), "pusdc": o_pusdc, "sol_lamports": o_sol},
        "ours_share": if pusdc > 0 { json!(((o_pusdc as f64 / pusdc as f64) * 1e4).round() / 1e4) } else { Value::Null },
    })
}

/// The route's answer, from the log in memory and the monitor's wallet sample.
pub fn answer(log: &Log, known: &crate::stats::KnownKeys, f: &Filter, now: i64, enabled: bool, stored: bool, started_ts: i64, wallet: Option<FaucetWallet>) -> Value {
    let g = log.inner.lock().unwrap();
    let mut issues: Vec<Value> = vec![];
    let wallet_v = wallet.map(|w| {
        if let Some(l) = w.lamports.filter(|l| *l < w.low_lamports) {
            let level = if l < w.low_lamports / 5 { "critical" } else { "warning" };
            issues.push(json!({"level": level, "kind": "wallet_low", "text": format!("The faucet wallet has {:.3} SOL left.", l as f64 / SOL)}));
        }
        if let (Some(days), Some(burn)) = (w.runway.days_left, w.runway.burn_lamports_per_day) {
            if days < crate::health::RUNWAY_WARN_DAYS {
                let level = if days < crate::health::RUNWAY_CRITICAL_DAYS { "critical" } else { "warning" };
                issues.push(json!({"level": level, "kind": "wallet_runway", "text": format!("The faucet wallet spends about {:.3} SOL a day: {:.1} days left at that rate.", burn / SOL, days)}));
            }
        }
        json!({
            "address": w.address,
            "sol": w.lamports.map(|l| l as f64 / SOL),
            "lamports": w.lamports,
            "low_sol": w.low_lamports as f64 / SOL,
            "runway": crate::health::runway_json(&w.runway),
        })
    });
    let empty = |secs: i64| -> u64 { g.refusals.iter().filter(|((m, r), _)| *r == Reason::FaucetEmpty && *m >= now - secs - 59).map(|(_, n)| *n as u64).sum() };
    let (empty_hour, empty_day) = (empty(3600), empty(DAY));
    if empty_day > 0 {
        let level = if empty_hour > 0 { "critical" } else { "warning" };
        let when = if empty_hour > 0 { "in the last hour" } else { "in the last day" };
        let n = if empty_hour > 0 { empty_hour } else { empty_day };
        issues.push(json!({"level": level, "kind": "faucet_empty", "text": format!("{n} claim{} refused {when} because the faucet wallet couldn't pay the fee or the rent: it needs SOL.", if n == 1 { " was" } else { "s were" })}));
    }
    issues.sort_by_key(|i| i["level"] != "critical");

    let shown: Vec<&Claim> = g
        .claims
        .iter()
        .rev()
        .take_while(|c| c.ts >= f.since)
        .filter(|c| f.ours.is_none_or(|o| (c.ours || known.has(&c.wallet)) == o))
        .take(f.limit + 1)
        .collect();
    let more = shown.len() > f.limit;
    let claims: Vec<Value> = shown
        .iter()
        .take(f.limit)
        .map(|c| json!({"ts": c.ts, "wallet": c.wallet.to_string(), "pusdc": c.pusdc, "sol_lamports": c.sol_lamports, "signatures": c.signatures, "ours": c.ours || known.has(&c.wallet)}))
        .collect();
    let refusals: Vec<Value> = g
        .refusals
        .iter()
        .rev()
        .filter(|((m, _), _)| *m + 59 >= f.since)
        .take(f.limit)
        .map(|((m, r), n)| json!({"ts": m, "reason": r.key(), "count": n}))
        .collect();
    let loaded = stored && g.loaded;
    json!({
        "now": now,
        "enabled": enabled,
        "stored": loaded,
        "covers_from": if loaded { now - KEEP_DAYS * DAY } else { started_ts.max(now - KEEP_DAYS * DAY) },
        "keep_days": KEEP_DAYS,
        "wallet": wallet_v,
        "issues": issues,
        "totals": {"24h": totals(&g, known, now, DAY), "7d": totals(&g, known, now, 7 * DAY)},
        "claims": claims,
        "more": more,
        "refusals": refusals,
    })
}

/// `GET /v1/faucet/log?limit=&since=&ours=`: the faucet's claims, newest first, and its totals.
pub async fn list(State(st): State<Shared>, Query(q): Query<LogQ>) -> Response {
    let now = predicant_sdk::health::unix_now();
    let f = match Filter::parse(&q, now) {
        Ok(f) => f,
        Err(m) => return (StatusCode::BAD_REQUEST, Json(json!({"error": m}))).into_response(),
    };
    let wallet = match &st.faucet {
        Some(kp) => {
            use solana_signer::Signer;
            let address = kp.pubkey().to_string();
            let seen = st.cache.read().await.wallets.iter().find(|w| w.address == address).map(|w| (w.lamports, w.low_lamports));
            let runway = st.monitor.wallets.lock().unwrap().runway(&address, now);
            let (lamports, low_lamports) = seen.unwrap_or((None, crate::health::FAUCET_LOW_LAMPORTS));
            Some(FaucetWallet { address, lamports, low_lamports, runway })
        }
        None => None,
    };
    let started_ts = now - st.started.elapsed().as_secs() as i64;
    Json(answer(&st.monitor.faucet, &st.cfg.known, &f, now, st.faucet.is_some(), st.db.is_some(), started_ts, wallet)).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::snapshots::Runway;

    const NOW: i64 = 1_800_000_000;

    fn claim(ts: i64, wallet: Pubkey, sol: u64, ours: bool) -> Claim {
        Claim { ts, wallet, pusdc: 100_000_000, sol_lamports: sol, signatures: vec![format!("sig{ts}")], ours }
    }

    fn runway(days: Option<f64>) -> Runway {
        Runway { burn_lamports_per_day: days.map(|_| 200_000_000.0), days_left: days, measured_secs: 86_400, topped_up_lamports: 0 }
    }

    #[test]
    fn events_round_trip_and_carry_no_client() {
        let c = claim(NOW, Pubkey::new_unique(), 30_000_000, true);
        let e = c.event();
        assert_eq!((e.kind.as_str(), e.ts, e.public), (CLAIM_KIND, NOW, false));
        assert_eq!(Claim::from_event(&e), Some(c));
        let mut keys: Vec<String> = e.data.as_ref().unwrap().as_object().unwrap().keys().cloned().collect();
        keys.sort();
        assert_eq!(keys, vec!["ours", "pusdc", "signatures", "sol_lamports", "wallet"], "the wallet, amounts and transaction: nothing about the client");
        let minute = NOW - NOW.rem_euclid(60);
        let r = refusal_event(minute, Reason::FaucetEmpty, 3);
        assert_eq!(refusal_from_event(&r), Some((minute, Reason::FaucetEmpty, 3)));
        assert_eq!(r.level, "warn");
        assert_eq!(r.data, Some(json!({"reason": "faucet_empty", "count": 3})));
    }

    #[test]
    fn refusals_are_written_once_a_minute_per_reason() {
        let log = Log::default();
        let m = NOW - NOW.rem_euclid(60);
        for i in 0..50 {
            log.push_refusal(m + i % 60, Reason::HourlyLimit);
        }
        log.push_refusal(m + 5, Reason::WalletLimit);
        log.push_refusal(m + 65, Reason::HourlyLimit);
        assert!(log.take_finished(m + 59).is_empty(), "the minute hasn't ended");
        let done = log.take_finished(m + 60);
        assert_eq!(done.iter().map(|e| (e.ts, e.data.clone().unwrap())).collect::<Vec<_>>(), vec![
            (m, json!({"reason": "hourly_limit", "count": 50})),
            (m, json!({"reason": "wallet_limit", "count": 1})),
        ]);
        assert!(log.take_finished(m + 60).is_empty(), "written once");
        assert_eq!(log.take_finished(i64::MAX).len(), 1, "the rest at shutdown");
    }

    #[test]
    fn the_answer_totals_filters_and_raises_issues() {
        let log = Log::default();
        let (ours, a, b) = (Pubkey::new_unique(), Pubkey::new_unique(), Pubkey::new_unique());
        let known = crate::stats::KnownKeys::of(&[&ours.to_string()]);
        // Older than a week, within the week, within the day (b twice).
        log.merge(vec![claim(NOW - 8 * DAY, a, 0, false), claim(NOW - 3 * DAY, a, 30_000_000, false)], vec![(NOW - 5 * 3600 - NOW.rem_euclid(60), Reason::FaucetEmpty, 2)], NOW);
        for (ts, w, sol) in [(NOW - 7200, b, 30_000_000), (NOW - 3000, ours, 0), (NOW - 100, b, 0)] {
            log.push_claim(claim(ts, w, sol, false));
        }
        log.push_refusal(NOW - 30, Reason::WalletLimit);
        let all = Filter::parse(&LogQ::default(), NOW).unwrap();
        let v = answer(&log, &known, &all, NOW, true, true, NOW - 600, Some(FaucetWallet { address: "F".into(), lamports: Some(2_000_000_000), low_lamports: 500_000_000, runway: runway(Some(10.0)) }));
        let day = &v["totals"]["24h"];
        assert_eq!((day["claims"].as_u64(), day["wallets"].as_u64(), day["pusdc"].as_u64(), day["sol_lamports"].as_u64()), (Some(3), Some(2), Some(300_000_000), Some(30_000_000)));
        assert_eq!(day["ours"]["claims"], 1, "known keys count as ours even if they weren't when paid");
        assert_eq!(day["ours_share"], 0.3333);
        assert_eq!(day["refused"], json!({"cluster": 0, "faucet_empty": 2, "hourly_limit": 0, "wallet_limit": 1}));
        let week = &v["totals"]["7d"];
        assert_eq!((week["claims"].as_u64(), week["wallets"].as_u64(), week["refused_total"].as_u64()), (Some(4), Some(3), Some(3)));
        assert_eq!(week["refused"]["faucet_empty"], 2);
        // Newest first; the claim older than a week is still in the 30-day list.
        let ts: Vec<i64> = v["claims"].as_array().unwrap().iter().map(|c| c["ts"].as_i64().unwrap()).collect();
        assert_eq!(ts, vec![NOW - 100, NOW - 3000, NOW - 7200, NOW - 3 * DAY, NOW - 8 * DAY]);
        assert_eq!(v["claims"][1]["ours"], true);
        assert_eq!(v["stored"], true);
        assert_eq!(v["wallet"]["runway"]["days_left"], 10.0);
        // Faucet-empty refusals five hours ago: a warning, not critical.
        assert_eq!(v["issues"].as_array().unwrap().iter().map(|i| (i["level"].as_str().unwrap(), i["kind"].as_str().unwrap())).collect::<Vec<_>>(), vec![("warning", "faucet_empty")]);

        // Filters: outside wallets only, a limit, since.
        let f = Filter::parse(&LogQ { ours: Some("false".into()), limit: Some(2), since: None }, NOW).unwrap();
        let v = answer(&log, &known, &f, NOW, true, true, NOW, None);
        assert_eq!(v["claims"].as_array().unwrap().iter().map(|c| c["wallet"].as_str().unwrap()).collect::<Vec<_>>(), vec![b.to_string(), b.to_string()]);
        assert_eq!(v["more"], true);
        let f = Filter::parse(&LogQ { ours: Some("true".into()), ..Default::default() }, NOW).unwrap();
        assert_eq!(answer(&log, &known, &f, NOW, true, true, NOW, None)["claims"].as_array().unwrap().len(), 1);
        let f = Filter::parse(&LogQ { since: Some(NOW - 3600), ..Default::default() }, NOW).unwrap();
        let v = answer(&log, &known, &f, NOW, true, true, NOW, None);
        assert_eq!(v["claims"].as_array().unwrap().len(), 2);
        assert_eq!(v["refusals"], json!([{"ts": NOW - 30 - (NOW - 30).rem_euclid(60), "reason": "wallet_limit", "count": 1}]));
        assert!(Filter::parse(&LogQ { ours: Some("maybe".into()), ..Default::default() }, NOW).is_err());
        assert_eq!(Filter::parse(&LogQ { since: Some(0), limit: Some(9_999), ours: None }, NOW).unwrap(), Filter { limit: MAX_LIMIT, since: NOW - 30 * DAY, ours: None });

        // A short runway, a low balance and faucet-empty refusals this hour: critical first.
        log.push_refusal(NOW - 10, Reason::FaucetEmpty);
        let v = answer(&log, &known, &all, NOW, true, true, NOW, Some(FaucetWallet { address: "F".into(), lamports: Some(400_000_000), low_lamports: 500_000_000, runway: runway(Some(2.0)) }));
        let kinds: Vec<(&str, &str)> = v["issues"].as_array().unwrap().iter().map(|i| (i["level"].as_str().unwrap(), i["kind"].as_str().unwrap())).collect();
        assert_eq!(kinds, vec![("critical", "faucet_empty"), ("warning", "wallet_low"), ("warning", "wallet_runway")]);
    }

    #[test]
    fn merging_what_mongodb_kept_counts_nothing_twice_and_stays_bounded() {
        let log = Log::default();
        let w = Pubkey::new_unique();
        log.push_claim(claim(NOW - 10, w, 0, false));
        log.push_refusal(NOW - 10, Reason::HourlyLimit);
        let m = (NOW - 10) - (NOW - 10).rem_euclid(60);
        log.merge(vec![claim(NOW - 10, w, 0, false), claim(NOW - 40 * DAY, w, 0, false)], vec![(m, Reason::HourlyLimit, 1)], NOW);
        let g = log.inner.lock().unwrap();
        assert_eq!(g.claims.len(), 1, "the same claim once; one older than 30 days dropped");
        assert_eq!(g.refusals.get(&(m, Reason::HourlyLimit)), Some(&1));
        assert!(g.loaded);
    }
}
