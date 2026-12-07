//! Pilot metrics (GET /v1/stats): market lifecycles, settlement and payout
//! times, disputes, batch fills and refunds, execution cost, witness and source
//! behaviour. Everything is derived from the indexed program events and the
//! cached accounts, so it can be rebuilt from chain like the rest of the cache.
//!
//! Every figure is split into "ours" (keys listed as demo, bot or operator
//! keys in PREDICANT_KNOWN_KEYS / PREDICANT_KNOWN_KEYS_FILE) and "others", so
//! test activity is never reported as organic use.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::str::FromStr;

use anchor_lang::prelude::Pubkey;
use axum::extract::State;
use axum::Json;
use predicant::state::web_result;
use predicant_sdk::events::Event;
use predicant_sdk::witness::address_hex;
use predicant_sdk::{outcome, render, status, Market, Rule, WebProofRecord, WebSource, Witness};
use serde_json::{json, Value};

use crate::state::{Indexed, Point, Shared};

/// Orders in a batch cleared this many slots after it closed are all refunded (trade::STALE_BATCH_SLOTS).
const STALE_BATCH_SLOTS: u64 = 1_500;

/// Keys whose activity counts as "ours": base58 Solana keys and 0x witness addresses.
#[derive(Clone, Debug, Default)]
pub struct KnownKeys {
    keys: BTreeSet<String>,
}

impl KnownKeys {
    /// Parse keys from text: a JSON array (of strings or `{ "key": … }` objects),
    /// `{ "keys": [...] }`, or plain text with one or more keys per line
    /// (commas or spaces between them, `#` starts a comment). Returns the keys
    /// and the entries that are neither a Solana key nor a witness address.
    pub fn parse(text: &str) -> (Vec<String>, Vec<String>) {
        let mut raw: Vec<String> = vec![];
        let t = text.trim();
        if t.starts_with('[') || t.starts_with('{') {
            if let Ok(v) = serde_json::from_str::<Value>(t) {
                let list = if v.is_array() { v } else { v.get("keys").cloned().unwrap_or(Value::Null) };
                for item in list.as_array().cloned().unwrap_or_default() {
                    match item {
                        Value::String(s) => raw.push(s),
                        Value::Object(o) => {
                            if let Some(Value::String(s)) = o.get("key").or_else(|| o.get("address")) {
                                raw.push(s.clone())
                            }
                        }
                        _ => {}
                    }
                }
            }
        } else {
            for line in t.lines() {
                let line = line.split('#').next().unwrap_or("");
                raw.extend(line.split(|c: char| c == ',' || c.is_whitespace()).filter(|s| !s.is_empty()).map(String::from));
            }
        }
        let (mut ok, mut bad) = (vec![], vec![]);
        for k in raw {
            let k = k.trim().to_string();
            if Pubkey::from_str(&k).is_ok() {
                ok.push(k);
            } else if let Ok(a) = predicant_sdk::witness::parse_address(&k) {
                ok.push(address_hex(&a));
            } else {
                bad.push(k);
            }
        }
        (ok, bad)
    }

    pub fn from_parts(inline: Option<&str>, file: Option<&std::path::Path>) -> anyhow::Result<Self> {
        let mut keys = BTreeSet::new();
        let mut sources: Vec<String> = inline.map(String::from).into_iter().collect();
        if let Some(p) = file {
            sources.push(std::fs::read_to_string(p).map_err(|e| anyhow::anyhow!("known keys file {}: {e}", p.display()))?);
        }
        for text in sources {
            let (ok, bad) = Self::parse(&text);
            for b in bad {
                tracing::warn!("known keys: ignoring {b:?} (not a Solana key or a 0x witness address)");
            }
            keys.extend(ok);
        }
        Ok(KnownKeys { keys })
    }

    #[cfg(test)]
    pub fn of(keys: &[&str]) -> Self {
        KnownKeys { keys: Self::parse(&keys.join("\n")).0.into_iter().collect() }
    }

    pub fn len(&self) -> usize {
        self.keys.len()
    }

    pub fn has(&self, k: &Pubkey) -> bool {
        self.keys.contains(&k.to_string())
    }

    /// A witness is ours when its address or its operator is listed.
    pub fn has_witness(&self, address: &[u8; 20], operator: Option<&Pubkey>) -> bool {
        self.keys.contains(&address_hex(address)) || operator.is_some_and(|o| self.has(o))
    }
}

/// Everything the metrics are computed from (a read-only view of the cache).
pub struct Snapshot<'a> {
    pub slot: u64,
    pub now: i64,
    pub markets: &'a HashMap<Pubkey, Market>,
    pub events: &'a [Indexed],
    pub history: &'a HashMap<String, Vec<Point>>,
    pub witnesses: &'a [Witness],
    pub web_records: &'a [(Pubkey, WebProofRecord)],
    pub sources: &'a [WebSource],
    pub known: &'a KnownKeys,
    /// Markets the operator marked as test markets (testmarkets.rs): counted as "ours",
    /// with every order in them, so they never show as organic use.
    pub test_markets: &'a HashSet<Pubkey>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Class {
    Ours,
    Others,
}

fn class(ours: bool) -> Class {
    if ours { Class::Ours } else { Class::Others }
}

/// Count, mean, median, 90th percentile and max (null figures when empty).
fn dist(mut v: Vec<f64>) -> Value {
    v.retain(|x| x.is_finite());
    if v.is_empty() {
        return json!({"n": 0, "mean": null, "median": null, "p90": null, "max": null});
    }
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let n = v.len();
    let pick = |q: f64| v[((q * (n - 1) as f64).round() as usize).min(n - 1)];
    let round = |x: f64| (x * 100.0).round() / 100.0;
    json!({"n": n, "mean": round(v.iter().sum::<f64>() / n as f64), "median": round(pick(0.5)), "p90": round(pick(0.9)), "max": round(v[n - 1])})
}

fn ratio(a: u64, b: u64) -> Value {
    if b == 0 { Value::Null } else { json!(((a as f64 / b as f64) * 10_000.0).round() / 10_000.0) }
}

// ------------------------------------------------------------------ derived items

struct MarketItem {
    class: Class,
    status: u8,
    outcome: u8,
    opened: bool,
    closed: bool,
    close_to_settle: Option<f64>,
    close_to_payout: Option<f64>,
    settle_to_payout: Option<f64>,
    web_challenged: bool,
    replaced_readings: u64,
    retractions: u64,
}

struct BatchItem {
    class: Class,
    filled: u64,
    excluded: u64,
    whole_refund: Option<&'static str>,
}

struct OrderItem {
    class: Class,
    owner: Pubkey,
    filled: bool,
    reason: Option<&'static str>,
    amount: u64,
    cost_bps: Option<f64>,
    fee_bps: Option<f64>,
    headroom_bps: Option<f64>,
}

struct ReadingItem {
    class: Class,
    witness: [u8; 20],
    result: u8,
    market_class: Class,
    host: Option<String>,
    /// The market waits for a final result, so its check has a guard (JSON) or
    /// marker (text): a reading taken before the result was final is recorded
    /// on chain as MALFORMED, the same as a page that couldn't be read.
    final_result: bool,
}

struct LatencyItem {
    class: Class,
    witness: [u8; 20],
    secs: f64,
    claim: bool,
}

struct Derived {
    markets: Vec<MarketItem>,
    batches: Vec<BatchItem>,
    orders: Vec<OrderItem>,
    placed: Vec<(Class, Pubkey)>,
    readings: Vec<ReadingItem>,
    latencies: Vec<LatencyItem>,
    signatures: Vec<(Class, [u8; 20])>,
}

fn derive(s: &Snapshot) -> Derived {
    let market_class = |k: &Pubkey| {
        if s.test_markets.contains(k) {
            return Class::Ours;
        }
        s.markets.get(k).map(|m| class(s.known.has(&m.creator))).unwrap_or(Class::Others)
    };
    let operator_of = |a: &[u8; 20]| s.witnesses.iter().find(|w| &w.address == a).map(|w| w.operator);
    let witness_class = |a: &[u8; 20]| class(s.known.has_witness(a, operator_of(a).as_ref()));

    // Per-market event facts.
    let mut settled_ts: HashMap<Pubkey, i64> = HashMap::new();
    let mut first_payout: HashMap<Pubkey, i64> = HashMap::new();
    let mut challenged: HashSet<Pubkey> = HashSet::new();
    let mut replaced: HashMap<Pubkey, u64> = HashMap::new();
    let mut retractions: HashMap<Pubkey, u64> = HashMap::new();
    let mut result_slots: HashMap<Pubkey, Vec<u64>> = HashMap::new();
    // (market, batch) → (close_slot, last order ts); (market, batch, index) → (is_buy, limit).
    let mut batch_close: HashMap<(Pubkey, u64), (u64, i64)> = HashMap::new();
    let mut order_limits: HashMap<(Pubkey, u64, u8), (bool, u64)> = HashMap::new();
    let mut placed = vec![];
    let mut signatures = vec![];
    let mut readings = vec![];
    for e in s.events {
        match &e.event {
            Event::Settled(x) => {
                if let Some(ts) = e.ts {
                    settled_ts.entry(x.market).or_insert(ts);
                }
            }
            Event::Redeemed(x) if x.paid > 0 => {
                if let Some(ts) = e.ts {
                    first_payout.entry(x.market).or_insert(ts);
                }
            }
            Event::WebChallenged(x) => {
                challenged.insert(x.market);
            }
            Event::Observed(x) => {
                if x.replaced {
                    *replaced.entry(x.market).or_default() += 1;
                }
                result_slots.entry(x.market).or_default().push(e.slot);
            }
            Event::WebProven(x) => {
                result_slots.entry(x.market).or_default().push(e.slot);
                for a in &x.signers {
                    signatures.push((witness_class(a), *a));
                }
            }
            Event::SourceRetraction(x) => *retractions.entry(x.market).or_default() += 1,
            Event::OrderPlaced(x) => {
                let ts = e.ts.unwrap_or(0);
                let b = batch_close.entry((x.market, x.batch_id)).or_insert((x.close_slot, ts));
                b.1 = b.1.max(ts);
                order_limits.insert((x.market, x.batch_id, x.index), (x.is_buy, x.limit));
                placed.push((class(s.known.has(&x.owner) || s.test_markets.contains(&x.market)), x.owner));
            }
            Event::WitnessPaid(x) => {
                let (host, final_result) = match s.markets.get(&x.market).map(|m| &m.rule) {
                    Some(Rule::WebProof { sources, mode, .. }) => (sources.first().map(|s| render::host_of(&s.url)), *mode == predicant_sdk::WebMode::FinalResult),
                    _ => (None, false),
                };
                readings.push(ReadingItem { class: witness_class(&x.address), witness: x.address, result: x.result, market_class: market_class(&x.market), host, final_result });
            }
            _ => {}
        }
    }

    let markets = s
        .markets
        .iter()
        .map(|(k, m)| {
            let settle = settled_ts.get(k).copied();
            let payout = first_payout.get(k).copied();
            MarketItem {
                class: market_class(k),
                status: m.status,
                outcome: m.outcome,
                opened: m.opened,
                closed: m.close_ts <= s.now,
                close_to_settle: settle.map(|t| (t - m.close_ts) as f64),
                close_to_payout: payout.map(|t| (t - m.close_ts) as f64),
                settle_to_payout: settle.zip(payout).map(|(a, b)| (b - a) as f64),
                web_challenged: challenged.contains(k),
                replaced_readings: replaced.get(k).copied().unwrap_or(0),
                retractions: retractions.get(k).copied().unwrap_or(0),
            }
        })
        .collect();

    // Why a whole batch was refunded: the result arrived while it was still
    // collecting (or, on web markets, it took orders after the evidence's
    // first reading was fetched), or nobody cleared it in time.
    let mut whole_reason: HashMap<(Pubkey, u64), &'static str> = HashMap::new();
    let mut batches = vec![];
    for e in s.events {
        let Event::BatchCleared(x) = &e.event else { continue };
        let whole = if x.filled == 0 && x.excluded > 0 {
            let (close_slot, last_ts) = batch_close.get(&(x.market, x.batch_id)).copied().unwrap_or((0, 0));
            let first_fetched = s.markets.get(&x.market).map(|m| m.obs_first_fetched).unwrap_or(0);
            let result_before = result_slots.get(&x.market).and_then(|v| v.iter().filter(|sl| **sl <= e.slot).min().copied());
            let reason = match result_before {
                Some(obs) if close_slot == 0 || close_slot > obs || (first_fetched > 0 && last_ts >= first_fetched) => "result",
                _ if close_slot > 0 && e.slot > close_slot + STALE_BATCH_SLOTS => "stale",
                _ => "limit",
            };
            whole_reason.insert((x.market, x.batch_id), reason);
            Some(reason)
        } else {
            None
        };
        batches.push(BatchItem { class: market_class(&x.market), filled: x.filled as u64, excluded: x.excluded as u64, whole_refund: whole });
    }

    // The YES price before each batch: the marginal after the previous one (or the opening price).
    let pre_batch_yes = |market: &Pubkey, batch_id: u64| -> Option<f64> {
        let h = s.history.get(&market.to_string());
        let prev = h.and_then(|v| v.iter().filter(|p| p.batch_id < batch_id).max_by_key(|p| p.batch_id)).map(|p| p.price_yes);
        prev.or_else(|| s.markets.get(market).map(|m| m.initial_price_bps as f64 / 10_000.0))
    };
    let mut orders = vec![];
    for e in s.events {
        let Event::OrderClaimed(x) = &e.event else { continue };
        let filled = x.state == predicant_sdk::order_state::FILLED;
        let mut it = OrderItem {
            class: class(s.known.has(&x.owner) || s.test_markets.contains(&x.market)),
            owner: x.owner,
            filled,
            reason: None,
            amount: x.filled_amount,
            cost_bps: None,
            fee_bps: None,
            headroom_bps: None,
        };
        if !filled {
            it.reason = Some(whole_reason.get(&(x.market, x.batch_id)).copied().filter(|r| *r != "limit").unwrap_or("limit"));
        } else if x.shares > 0 && x.filled_amount > 0 {
            let exec = x.filled_amount as f64 / x.shares as f64;
            if let Some(yes) = pre_batch_yes(&x.market, x.batch_id) {
                let mid = if x.side == predicant_sdk::side::YES { yes } else { 1.0 - yes };
                if mid > 0.0 {
                    let c = if x.is_buy { (exec - mid) / mid } else { (mid - exec) / mid };
                    it.cost_bps = Some(c * 10_000.0);
                }
            }
            it.fee_bps = Some(x.fee as f64 / x.filled_amount as f64 * 10_000.0);
            if let Some((is_buy, limit)) = order_limits.get(&(x.market, x.batch_id, x.index)).copied() {
                if limit > 0 && is_buy == x.is_buy {
                    let h = if is_buy {
                        limit as f64 - (x.filled_amount + x.fee) as f64
                    } else {
                        x.filled_amount as f64 - x.fee as f64 - limit as f64
                    };
                    it.headroom_bps = Some(h / limit as f64 * 10_000.0);
                }
            }
        }
        orders.push(it);
    }

    let mut latencies = vec![];
    for (_, r) in s.web_records {
        for w in r.evidence.iter().flat_map(|e| e.sightings.iter()) {
            latencies.push(LatencyItem { class: witness_class(&w.address), witness: w.address, secs: (r.posted_ts - w.sighting.fetched_at) as f64, claim: true });
        }
        if r.challenged {
            for w in &r.challenge_sightings {
                latencies.push(LatencyItem { class: witness_class(&w.address), witness: w.address, secs: (r.challenged_ts - w.sighting.fetched_at) as f64, claim: false });
            }
        }
    }

    Derived { markets, batches, orders, placed, readings, latencies, signatures }
}

// ------------------------------------------------------------------ sections

fn section(s: &Snapshot, d: &Derived, only: Option<Class>) -> Value {
    let keep = |c: Class| only.is_none_or(|o| o == c);

    let ms: Vec<&MarketItem> = d.markets.iter().filter(|m| keep(m.class)).collect();
    let settled: Vec<&&MarketItem> = ms.iter().filter(|m| m.status == status::SETTLED).collect();
    let by = |o: u8| settled.iter().filter(|m| m.outcome == o).count() as u64;
    let (yes, no, invalid) = (by(outcome::YES), by(outcome::NO), by(outcome::INVALID));

    let bs: Vec<&BatchItem> = d.batches.iter().filter(|b| keep(b.class)).collect();
    let whole = |r: &str| bs.iter().filter(|b| b.whole_refund == Some(r)).count();

    let os: Vec<&OrderItem> = d.orders.iter().filter(|o| keep(o.class)).collect();
    let refund = |r: &str| os.iter().filter(|o| o.reason == Some(r)).count();
    let traders: HashSet<Pubkey> = d.placed.iter().filter(|(c, _)| keep(*c)).map(|(_, k)| *k).chain(os.iter().map(|o| o.owner)).collect();

    let rs: Vec<&ReadingItem> = d.readings.iter().filter(|r| keep(r.class)).collect();
    let res = |x: u8| rs.iter().filter(|r| r.result == x).count() as u64;
    let lat: Vec<&LatencyItem> = d.latencies.iter().filter(|l| keep(l.class)).collect();
    let sigs: Vec<&(Class, [u8; 20])> = d.signatures.iter().filter(|(c, _)| keep(*c)).collect();

    let mut per: BTreeMap<String, (u64, u64, u64, u64, Vec<f64>)> = BTreeMap::new();
    for r in &rs {
        let e = per.entry(address_hex(&r.witness)).or_default();
        e.0 += 1;
        if r.result == web_result::FETCH_FAILED {
            e.1 += 1;
        }
    }
    for (_, a) in &sigs {
        per.entry(address_hex(a)).or_default().2 += 1;
    }
    for l in &lat {
        let e = per.entry(address_hex(&l.witness)).or_default();
        if !l.claim {
            e.3 += 1;
        }
        e.4.push(l.secs);
    }
    let per_witness: Vec<Value> = per
        .into_iter()
        .map(|(addr, (readings, failed, claims, challenges, lat))| {
            let rec = s.witnesses.iter().find(|w| address_hex(&w.address) == addr);
            json!({
                "address": addr,
                "name": rec.map(|w| w.name.clone()),
                "readings_paid": readings,
                "fetch_failed": failed,
                "claim_signatures": claims,
                "challenge_signatures": challenges,
                "reading_to_post_secs": dist(lat),
            })
        })
        .collect();

    // Per host: counts by result, with slot 0 (no result byte uses it) for
    // MALFORMED readings of final-result markets: not final yet when read.
    const NOT_FINAL: usize = 0;
    let mut hosts: BTreeMap<String, [u64; 5]> = BTreeMap::new();
    for r in d.readings.iter().filter(|r| keep(r.market_class)) {
        if let Some(h) = &r.host {
            let slot = if r.final_result && r.result == web_result::MALFORMED { NOT_FINAL } else { (r.result as usize).min(4) };
            hosts.entry(h.clone()).or_default()[slot] += 1;
        }
    }
    let sources: Vec<Value> = hosts
        .into_iter()
        .map(|(host, c)| {
            let total: u64 = c.iter().sum();
            let readable = c[web_result::HOLDS as usize] + c[web_result::DOES_NOT_HOLD as usize];
            // A reading taken before the result was final says nothing about the source.
            json!({"host": host, "readings": total, "readable": readable, "not_final": c[NOT_FINAL], "malformed": c[web_result::MALFORMED as usize],
                   "fetch_failed": c[web_result::FETCH_FAILED as usize], "success_rate": ratio(readable, total - c[NOT_FINAL])})
        })
        .collect();

    let fills: Vec<&&OrderItem> = os.iter().filter(|o| o.filled).collect();
    json!({
        "markets": {
            "created": ms.len(),
            "opened": ms.iter().filter(|m| m.opened).count(),
            "trading": ms.iter().filter(|m| m.status != status::SETTLED && !m.closed).count(),
            "awaiting_result": ms.iter().filter(|m| m.status != status::SETTLED && m.closed).count(),
            "settled": settled.len(),
            "yes": yes,
            "no": no,
            "invalid": invalid,
            "invalid_rate": ratio(invalid, settled.len() as u64),
        },
        "settlement": {
            "close_to_settle_secs": dist(ms.iter().filter_map(|m| m.close_to_settle).collect()),
            "close_to_first_payout_secs": dist(ms.iter().filter_map(|m| m.close_to_payout).collect()),
            "settle_to_first_payout_secs": dist(ms.iter().filter_map(|m| m.settle_to_payout).collect()),
        },
        "disputes": {
            "web_challenges": ms.iter().filter(|m| m.web_challenged).count(),
            "price_readings_replaced": ms.iter().map(|m| m.replaced_readings).sum::<u64>(),
            "retractions": ms.iter().map(|m| m.retractions).sum::<u64>(),
        },
        "batches": {
            "cleared": bs.len(),
            "with_fills": bs.iter().filter(|b| b.filled > 0).count(),
            "orders_filled": bs.iter().map(|b| b.filled).sum::<u64>(),
            "orders_left_out": bs.iter().map(|b| b.excluded).sum::<u64>(),
            "whole_batch_refunds": {"result": whole("result"), "stale": whole("stale"), "limit": whole("limit")},
        },
        "orders": {
            "placed": d.placed.iter().filter(|(c, _)| keep(*c)).count(),
            "delivered": os.len(),
            "filled": fills.len(),
            "refunded": os.len() - fills.len(),
            "refunds_by_reason": {"limit": refund("limit"), "result": refund("result"), "stale": refund("stale"), "cap": Value::Null},
            "fill_rate": ratio(fills.len() as u64, os.len() as u64),
            "unique_traders": traders.len(),
            "volume": os.iter().map(|o| o.amount).sum::<u64>(),
        },
        "execution": {
            "fills_measured": fills.iter().filter(|o| o.cost_bps.is_some()).count(),
            "cost_vs_pre_batch_price_bps": dist(fills.iter().filter_map(|o| o.cost_bps).collect()),
            "fee_bps": dist(fills.iter().filter_map(|o| o.fee_bps).collect()),
            "limit_headroom_bps": dist(fills.iter().filter_map(|o| o.headroom_bps).collect()),
        },
        "witnesses": {
            "readings_paid": rs.len(),
            "by_result": {"holds": res(web_result::HOLDS), "does_not_hold": res(web_result::DOES_NOT_HOLD),
                          "malformed": res(web_result::MALFORMED), "fetch_failed": res(web_result::FETCH_FAILED)},
            "fetch_failed_share": ratio(res(web_result::FETCH_FAILED), rs.len() as u64),
            "claim_signatures": sigs.len(),
            "challenge_signatures": lat.iter().filter(|l| !l.claim).count(),
            "reading_to_post_secs": dist(lat.iter().map(|l| l.secs).collect()),
            "per_witness": per_witness,
        },
        "sources": sources,
    })
}

/// The whole /v1/stats document.
pub fn compute(s: &Snapshot) -> Value {
    let d = derive(s);
    let ours = section(s, &d, Some(Class::Ours));
    let others = section(s, &d, Some(Class::Others));
    let all = section(s, &d, None);
    let share = |a: &Value, b: &Value, p: &str| -> Value {
        let x = a.pointer(p).and_then(|v| v.as_u64()).unwrap_or(0);
        let y = b.pointer(p).and_then(|v| v.as_u64()).unwrap_or(0);
        ratio(x, y)
    };
    let disagreements: u64 = s.sources.iter().map(|x| x.disagreements).sum();
    let slashings = s.events.iter().filter(|e| matches!(e.event, Event::WitnessSlashed(_))).count();
    json!({
        "slot": s.slot,
        "generated_ts": s.now,
        "known_keys": s.known.len(),
        "split": "\"ours\" counts activity by the gateway's known demo, bot and operator keys; \"others\" is everyone else. Markets, settlement, disputes, batches and sources are split by the market's creator; orders and execution by the trader; witnesses by the witness's operator (or its listed address).",
        "share_ours": {
            "markets": share(&ours, &all, "/markets/created"),
            "orders": share(&ours, &all, "/orders/placed"),
            "volume": share(&ours, &all, "/orders/volume"),
            "witness_readings": share(&ours, &all, "/witnesses/readings_paid"),
        },
        "ours": ours,
        "others": others,
        "all": all,
        "network": {
            "source_records": s.sources.iter().map(|x| {
                let total: u64 = x.sightings.iter().sum();
                let readable = x.sightings[web_result::HOLDS as usize] + x.sightings[web_result::DOES_NOT_HOLD as usize];
                json!({"host": x.host, "proofs": x.proofs, "sightings": total, "readable": readable, "success_rate": ratio(readable, total),
                       "disagreements": x.disagreements, "retractions": x.retractions})
            }).collect::<Vec<_>>(),
            "source_disagreements": disagreements,
            "witness_slashings": slashings,
            "registered_witnesses": s.witnesses.len(),
        },
        "notes": [
            "Times are seconds, from on-chain block times; payout is the first redemption that paid anything.",
            "Orders count when delivered (claimed); refunds_by_reason: limit = the batch price passed the order's limit, result = the batch was still collecting when the result arrived, stale = nobody cleared the batch in time. Orders over a vault cap fail when placed, so they are never refunds and aren't counted (cap is null).",
            "cost_vs_pre_batch_price_bps compares each fill's price per share with the market price before its batch (where a quote starts), fees excluded; fee_bps is the fee as a share of the fill; limit_headroom_bps is how much of the order's price protection was left unused. Quotes themselves are off-chain and not recorded.",
            "reading_to_post_secs is from a witness fetching the page to the evidence (or challenge) carrying its reading being posted. Witness readings are those paid with pay_witness; FETCH_FAILED readings are paid too but are never outcome evidence.",
            "sources counts paid readings by the host of the market's first source. not_final: a reading of a market that waits for a final result whose check's guard or marker didn't hold yet (the chain records it as MALFORMED, like a page that couldn't be read, so the two can't be told apart there); malformed counts the rest. success_rate leaves not_final readings out.",
            "Source records in network are the on-chain per-host counters and are not split.",
        ],
    })
}

/// /v1/stats walks every indexed event; one answer serves everyone for this long.
pub const STATS_TTL: std::time::Duration = std::time::Duration::from_secs(5);

pub async fn stats(State(st): State<Shared>) -> crate::api::R {
    // Held while computing, so concurrent callers wait for one computation instead of each running it.
    let mut memo = st.stats_memo.lock().await;
    if let Some((at, v)) = memo.as_ref() {
        if at.elapsed() < STATS_TTL {
            return Ok(Json(v.clone()));
        }
    }
    let v = compute_now(&st).await;
    *memo = Some((std::time::Instant::now(), v.clone()));
    Ok(Json(v))
}

async fn compute_now(st: &Shared) -> Value {
    let c = st.cache.read().await;
    let snap = Snapshot {
        slot: c.slot,
        now: if c.chain_ts > 0 { c.chain_ts } else { chrono_now() },
        markets: &c.markets,
        events: &c.events,
        history: &c.history,
        witnesses: &c.witnesses,
        web_records: &c.web_records,
        sources: &c.sources,
        known: &st.cfg.known,
        test_markets: &c.test_markets,
    };
    compute(&snap)
}

fn chrono_now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use anchor_lang::{AnchorDeserialize, Space};
    use predicant::events as ev;
    use predicant_sdk::{Sighting, WitnessSighting};

    fn pk(b: u8) -> Pubkey {
        Pubkey::new_from_array([b; 32])
    }

    fn market(creator: Pubkey, close_ts: i64) -> Market {
        let zeros = vec![0u8; Market::INIT_SPACE + 64];
        let mut m = Market::deserialize(&mut &zeros[..]).unwrap();
        m.creator = creator;
        m.close_ts = close_ts;
        m.opened = true;
        m.initial_price_bps = 5_000;
        m.collateral_decimals = 6;
        m.rule = Rule::WebProof {
            sources: vec![predicant_sdk::SourceSpec { url: "https://statsapi.example.org/x".into(), check: predicant_sdk::WebCheck::TextContains { text: "Final".into(), marker: "Box".into(), visible: true, case_insensitive: false } }],
            sources_needed: 1,
            witnesses: vec![[1; 20], [2; 20], [3; 20], [4; 20]],
            threshold: 3,
            max_age_secs: 300,
            grace_secs: 3600,
            mode: predicant_sdk::WebMode::FinalResult,
            observe_after: 0,
        };
        m
    }

    fn ev(slot: u64, ts: i64, e: Event) -> Indexed {
        Indexed { slot, ts: Some(ts), event: e, signature: String::new() }
    }

    fn witness(a: u8, operator: Pubkey) -> Witness {
        Witness {
            address: [a; 20],
            operator,
            bump: 0,
            name: format!("w{a}"),
            endpoint: String::new(),
            stake: 1,
            registered_slot: 0,
            unbond_at_slot: 0,
            slashed: false,
            attestations: 0,
            last_attested_slot: 0,
            obligations_until: 0,
            max_obligation_secs: 0,
        }
    }

    #[test]
    fn known_keys_parse_every_format() {
        let (ok, bad) = KnownKeys::parse("# demo keys\n11111111111111111111111111111111, 0xAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA\nnot-a-key");
        assert_eq!(ok, vec!["11111111111111111111111111111111".to_string(), format!("0x{}", "aa".repeat(20))]);
        assert_eq!(bad, vec!["not-a-key".to_string()]);
        let (ok, _) = KnownKeys::parse(r#"[{"key": "11111111111111111111111111111111", "label": "bot"}]"#);
        assert_eq!(ok.len(), 1);
        let (ok, _) = KnownKeys::parse(r#"{"keys": ["11111111111111111111111111111111"]}"#);
        assert_eq!(ok.len(), 1);
        assert_eq!(KnownKeys::default().len(), 0);
    }

    #[test]
    fn splits_ours_from_others() {
        let (bot, alice, ours_m, theirs_m) = (pk(1), pk(2), pk(10), pk(11));
        let mut markets = HashMap::new();
        let mut a = market(bot, 1_000);
        a.status = status::SETTLED;
        a.outcome = outcome::INVALID;
        a.obs_first_fetched = 0;
        let mut b = market(alice, 1_000);
        b.status = status::SETTLED;
        b.outcome = outcome::YES;
        markets.insert(ours_m, a);
        markets.insert(theirs_m, b);
        let placed = |m: Pubkey, owner: Pubkey, batch: u64, index: u8, limit: u64, close: u64| {
            Event::OrderPlaced(ev::OrderPlaced { market: m, batch: pk(50), batch_id: batch, index, owner, side: 1, is_buy: true, shares: 10_000_000, limit, close_slot: close })
        };
        let claimed = |m: Pubkey, owner: Pubkey, batch: u64, index: u8, state: u8, amount: u64, fee: u64| {
            Event::OrderClaimed(ev::OrderClaimed { market: m, batch_id: batch, index, owner, state, side: 1, is_buy: true, shares: 10_000_000, filled_amount: amount, paid_out: 0, fee })
        };
        let cleared = |m: Pubkey, batch: u64, filled: u8, excluded: u8| {
            Event::BatchCleared(ev::BatchCleared { market: m, batch: pk(50), batch_id: batch, filled, excluded, net_yes: 0, net_no: 0,
                price_yes_e12: 0, price_no_e12: 0, marginal_yes_e12: 0, volume: 0, fees: 0, keeper: pk(3), keeper_reward: 0 })
        };
        let events = vec![
            // Theirs: alice buys at 0.55 after a 0.50 open (1000 bps above the price before the batch).
            ev(10, 100, placed(theirs_m, alice, 0, 0, 6_000_000, 20)),
            ev(25, 110, cleared(theirs_m, 0, 1, 0)),
            ev(26, 111, claimed(theirs_m, alice, 0, 0, 1, 5_500_000, 55_000)),
            // Ours: the bot's batch is still collecting when the evidence lands (slot 40 < close 45): whole refund.
            ev(30, 120, placed(ours_m, bot, 0, 0, 6_000_000, 45)),
            ev(40, 130, Event::WebProven(ev::WebProven { market: ours_m, source: 0, complete: true, url: String::new(), fetched_at: 125, content_sha256: [0; 32], extracted: String::new(), signers: vec![[1; 20], [2; 20], [3; 20]], by: bot })),
            ev(50, 140, cleared(ours_m, 0, 0, 1)),
            ev(51, 141, claimed(ours_m, bot, 0, 0, 2, 0, 0)),
            ev(60, 1_300, Event::WebChallenged(ev::WebChallenged { market: ours_m, challenger: alice })),
            ev(61, 1_400, Event::Settled(ev::Settled { market: ours_m, outcome: outcome::INVALID, value: 0, settled_by: bot, bounty_to: bot, bounty: 0 })),
            ev(62, 1_600, Event::Settled(ev::Settled { market: theirs_m, outcome: outcome::YES, value: 1, settled_by: alice, bounty_to: alice, bounty: 0 })),
            ev(63, 1_900, Event::Redeemed(ev::Redeemed { market: theirs_m, owner: alice, yes: 1, no: 0, paid: 1 })),
            ev(64, 1_950, Event::WitnessPaid(ev::WitnessPaid { market: theirs_m, address: [1; 20], result: web_result::HOLDS, amount: 1 })),
            ev(65, 1_960, Event::WitnessPaid(ev::WitnessPaid { market: theirs_m, address: [4; 20], result: web_result::FETCH_FAILED, amount: 1 })),
        ];
        let witnesses = vec![witness(1, bot), witness(2, bot), witness(3, bot), witness(4, pk(4))];
        let sighting = |a: u8, fetched_at: i64| WitnessSighting { address: [a; 20], sighting: Sighting { fetched_at, http_status: 200, content_sha256: [0; 32], extracted: String::new(), signature: [0; 65] } };
        let zeros = vec![0u8; WebProofRecord::INIT_SPACE + 64];
        let mut rec = WebProofRecord::deserialize(&mut &zeros[..]).unwrap();
        rec.market = ours_m;
        rec.posted_ts = 130;
        rec.evidence = vec![predicant_sdk::SourceEvidence { source: 0, sightings: vec![sighting(1, 120), sighting(2, 125), sighting(3, 128)] }];
        rec.complete = true;
        let records = vec![(ours_m, rec)];
        let known = KnownKeys::of(&[&bot.to_string()]);
        let history = HashMap::new();
        let snap = Snapshot { slot: 70, now: 2_000, markets: &markets, events: &events, history: &history, witnesses: &witnesses, web_records: &records, sources: &[], known: &known, test_markets: &HashSet::new() };
        let v = compute(&snap);

        assert_eq!(v["known_keys"], 1);
        assert_eq!(v["ours"]["markets"]["created"], 1);
        assert_eq!(v["ours"]["markets"]["invalid"], 1);
        assert_eq!(v["ours"]["markets"]["invalid_rate"], 1.0);
        assert_eq!(v["others"]["markets"]["yes"], 1);
        assert_eq!(v["others"]["markets"]["invalid_rate"], 0.0);
        assert_eq!(v["all"]["markets"]["settled"], 2);
        assert_eq!(v["share_ours"]["markets"], 0.5);
        // Settlement and payout times (close at 1000).
        assert_eq!(v["others"]["settlement"]["close_to_settle_secs"]["median"], 600.0);
        assert_eq!(v["others"]["settlement"]["close_to_first_payout_secs"]["median"], 900.0);
        assert_eq!(v["others"]["settlement"]["settle_to_first_payout_secs"]["median"], 300.0);
        assert_eq!(v["ours"]["settlement"]["close_to_first_payout_secs"]["n"], 0);
        assert_eq!(v["ours"]["disputes"]["web_challenges"], 1);
        // Refunds and fills.
        assert_eq!(v["ours"]["batches"]["whole_batch_refunds"]["result"], 1);
        assert_eq!(v["ours"]["orders"]["refunds_by_reason"]["result"], 1);
        assert_eq!(v["ours"]["orders"]["filled"], 0);
        assert_eq!(v["others"]["orders"]["filled"], 1);
        assert_eq!(v["others"]["orders"]["fill_rate"], 1.0);
        assert_eq!(v["others"]["orders"]["volume"], 5_500_000);
        assert_eq!(v["others"]["execution"]["cost_vs_pre_batch_price_bps"]["median"], 1000.0);
        assert_eq!(v["others"]["execution"]["fee_bps"]["median"], 100.0);
        // limit 6.0, paid 5.5 + 0.055: 0.445 of 6.0 unused = 741.67 bps.
        assert_eq!(v["others"]["execution"]["limit_headroom_bps"]["median"], 741.67);
        // Witnesses: three ours signed the claim; latencies 10, 5, 2 s.
        assert_eq!(v["ours"]["witnesses"]["claim_signatures"], 3);
        assert_eq!(v["ours"]["witnesses"]["reading_to_post_secs"]["median"], 5.0);
        assert_eq!(v["ours"]["witnesses"]["readings_paid"], 1);
        assert_eq!(v["others"]["witnesses"]["readings_paid"], 1);
        assert_eq!(v["others"]["witnesses"]["fetch_failed_share"], 1.0);
        assert_eq!(v["all"]["witnesses"]["fetch_failed_share"], 0.5);
        // Sources split by the market's creator: both readings were in alice's market.
        assert_eq!(v["others"]["sources"][0]["host"], "statsapi.example.org");
        assert_eq!(v["others"]["sources"][0]["success_rate"], 0.5);
        assert_eq!(v["ours"]["sources"].as_array().unwrap().len(), 0);
    }

    #[test]
    fn readings_before_a_final_result_are_not_final_not_unreadable() {
        let (fin, live) = (pk(10), pk(11));
        let mut markets = HashMap::new();
        markets.insert(fin, market(pk(2), 1_000));
        let mut b = market(pk(2), 1_000);
        if let Rule::WebProof { mode, sources, .. } = &mut b.rule {
            *mode = predicant_sdk::WebMode::BeforeDeadline;
            sources[0].url = "https://other.example.org/y".into();
        }
        markets.insert(live, b);
        let paid = |slot: u64, m: Pubkey, a: u8, result: u8| ev(slot, 1_100, Event::WitnessPaid(ev::WitnessPaid { market: m, address: [a; 20], result, amount: 1 }));
        let events = vec![
            // A final-result market: two read before the game ended, one failed, one read the result.
            paid(10, fin, 1, web_result::MALFORMED),
            paid(11, fin, 2, web_result::MALFORMED),
            paid(12, fin, 3, web_result::FETCH_FAILED),
            paid(13, fin, 4, web_result::HOLDS),
            // A before-deadline market has no guard: MALFORMED means the page couldn't be read.
            paid(14, live, 1, web_result::MALFORMED),
        ];
        let known = KnownKeys::default();
        let history = HashMap::new();
        let snap = Snapshot { slot: 20, now: 2_000, markets: &markets, events: &events, history: &history, witnesses: &[], web_records: &[], sources: &[], known: &known, test_markets: &HashSet::new() };
        let v = compute(&snap);
        let src = &v["others"]["sources"];
        assert_eq!(src[0]["host"], "other.example.org");
        assert_eq!(src[0]["not_final"], 0);
        assert_eq!(src[0]["malformed"], 1);
        assert_eq!(src[0]["success_rate"], 0.0);
        assert_eq!(src[1]["host"], "statsapi.example.org");
        assert_eq!(src[1]["readings"], 4);
        assert_eq!(src[1]["not_final"], 2);
        assert_eq!(src[1]["malformed"], 0);
        assert_eq!(src[1]["fetch_failed"], 1);
        assert_eq!(src[1]["readable"], 1);
        assert_eq!(src[1]["success_rate"], 0.5, "the two not-final readings are left out");
        // The witnesses' own counts keep the on-chain result.
        assert_eq!(v["others"]["witnesses"]["by_result"]["malformed"], 3);
    }

    #[test]
    fn test_markets_and_their_orders_count_as_ours() {
        let (m, t) = (pk(10), pk(11));
        let mut markets = HashMap::new();
        markets.insert(m, market(pk(2), 10_000));
        markets.insert(t, market(pk(4), 10_000));
        let order = |market: Pubkey, owner: Pubkey| ev(10, 100, Event::OrderPlaced(ev::OrderPlaced { market, batch: pk(50), batch_id: 0, index: 0, owner, side: 2, is_buy: true, shares: 1, limit: 1, close_slot: 20 }));
        let events = vec![order(m, pk(2)), order(t, pk(4))];
        let known = KnownKeys::default();
        let history = HashMap::new();
        let tests: HashSet<Pubkey> = [t].into_iter().collect();
        let snap = Snapshot { slot: 1, now: 5_000, markets: &markets, events: &events, history: &history, witnesses: &[], web_records: &[], sources: &[], known: &known, test_markets: &tests };
        let v = compute(&snap);
        assert_eq!(v["others"]["markets"]["created"], 1, "the test market isn't someone else's");
        assert_eq!(v["ours"]["markets"]["created"], 1);
        assert_eq!(v["share_ours"]["markets"], 0.5);
    }

    #[test]
    fn stale_batches_and_empty_input() {
        let m = pk(10);
        let mut markets = HashMap::new();
        markets.insert(m, market(pk(2), 10_000));
        let events = vec![
            ev(10, 100, Event::OrderPlaced(ev::OrderPlaced { market: m, batch: pk(50), batch_id: 0, index: 0, owner: pk(2), side: 2, is_buy: true, shares: 1, limit: 1, close_slot: 20 })),
            ev(2_000, 900, Event::BatchCleared(ev::BatchCleared { market: m, batch: pk(50), batch_id: 0, filled: 0, excluded: 1, net_yes: 0, net_no: 0, price_yes_e12: 0, price_no_e12: 0, marginal_yes_e12: 0, volume: 0, fees: 0, keeper: pk(3), keeper_reward: 0 })),
        ];
        let known = KnownKeys::default();
        let history = HashMap::new();
        let snap = Snapshot { slot: 1, now: 5_000, markets: &markets, events: &events, history: &history, witnesses: &[], web_records: &[], sources: &[], known: &known, test_markets: &HashSet::new() };
        let v = compute(&snap);
        assert_eq!(v["others"]["batches"]["whole_batch_refunds"]["stale"], 1);
        assert_eq!(v["others"]["markets"]["trading"], 1);
        assert_eq!(v["ours"]["markets"]["created"], 0);
        assert_eq!(v["share_ours"]["markets"], 0.0);
        assert!(v["ours"]["settlement"]["close_to_settle_secs"]["median"].is_null());
    }

    #[tokio::test]
    async fn stats_are_computed_once_per_few_seconds_not_per_request() {
        let st = crate::state::AppState::for_tests();
        let first = stats(State(st.clone())).await.ok().unwrap().0;
        // New activity lands in the index; within the TTL callers get the same answer.
        st.cache.write().await.markets.insert(pk(7), market(pk(8), 1_000));
        let again = stats(State(st.clone())).await.ok().unwrap().0;
        assert_eq!(first, again);
        // Once the answer is older than the TTL it is recomputed.
        st.stats_memo.lock().await.as_mut().unwrap().0 -= STATS_TTL;
        let fresh = stats(State(st)).await.ok().unwrap().0;
        assert_ne!(first, fresh);
    }
}
