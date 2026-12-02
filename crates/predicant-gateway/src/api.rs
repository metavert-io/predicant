//! REST API (docs/API.md). Reads come from the in-memory view of the chain;
//! writes return unsigned transactions and never touch a user's key.

use std::str::FromStr;
use std::time::{Duration, Instant};

use anchor_lang::prelude::Pubkey;
use anchor_lang::solana_program::instruction::Instruction;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use predicant_sdk::ix::{self, MarketKeys};
use anchor_lang::{AccountDeserialize, Discriminator};
use predicant::state::{web_result, WebMode, WebSource};
use predicant_sdk::{
    client, feeds, outcome, pda, quote, render, side, status, status_name, tx, view, witness, Cmp, EventSpec,
    Market, MarketParams, Rule, WebCheck, WebProofRecord, Witness, WitnessSighting, TOKEN_PROGRAM,
};
use serde::Deserialize;
use serde_json::{json, Value};
use solana_signer::Signer;

use crate::state::Shared;

pub struct ApiError(StatusCode, String);

impl ApiError {
    pub fn message(self) -> String {
        self.1
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (self.0, Json(json!({"error": self.1}))).into_response()
    }
}

impl<E: std::fmt::Display> From<E> for ApiError {
    fn from(e: E) -> Self {
        ApiError(StatusCode::BAD_GATEWAY, e.to_string())
    }
}

fn bad(msg: impl Into<String>) -> ApiError {
    ApiError(StatusCode::BAD_REQUEST, msg.into())
}
pub fn not_found_pub(msg: impl Into<String>) -> ApiError {
    not_found(msg)
}

fn not_found(msg: impl Into<String>) -> ApiError {
    ApiError(StatusCode::NOT_FOUND, msg.into())
}

pub fn key(s: &str) -> Result<Pubkey, ApiError> {
    Pubkey::from_str(s).map_err(|_| bad(format!("not an address: {s}")))
}

pub type R = Result<Json<Value>, ApiError>;

// ---------------------------------------------------------------- reads

pub async fn health(State(st): State<Shared>) -> R {
    let c = st.cache.read().await;
    Ok(Json(json!({
        "ok": c.slot > 0,
        "cluster": st.cfg.cluster,
        "program_id": predicant_sdk::PROGRAM_ID.to_string(),
        "rpc_slot": c.slot,
        "indexed_slot": c.indexed_slot,
        "markets": c.markets.len(),
        "mongo": st.db.is_some(),
        "collateral_mint": st.cfg.collateral_mint.map(|k| k.to_string()),
        "faucet": st.faucet.is_some(),
        "version": env!("CARGO_PKG_VERSION"),
        "uptime_secs": st.started.elapsed().as_secs(),
    })))
}

pub async fn market_view_of(st: &Shared, k: &Pubkey) -> Option<Value> {
    let c = st.cache.read().await;
    let m = c.markets.get(k)?;
    Some(c.market_view(k, m, c.slot))
}

#[derive(Deserialize)]
pub struct ListQ {
    status: Option<String>,
    kind: Option<String>,
    q: Option<String>,
    limit: Option<usize>,
    event_id: Option<String>,
}

pub async fn list_markets(State(st): State<Shared>, Query(q): Query<ListQ>) -> R {
    let c = st.cache.read().await;
    let mut rows: Vec<(&Pubkey, &Market)> = c.markets.iter().collect();
    rows.sort_by_key(|(_, m)| std::cmp::Reverse(m.created_slot));
    let needle = q.q.as_ref().map(|s| s.to_lowercase());
    let out: Vec<Value> = rows
        .into_iter()
        .filter(|(_, m)| q.status.as_deref().map(|s| s == status_name(m.status) || (s == "open" && m.status != status::SETTLED)).unwrap_or(true))
        .filter(|(_, m)| q.kind.as_deref().map(|k| k == render::rule_kind(&m.rule)).unwrap_or(true))
        .filter(|(_, m)| q.event_id.as_deref().map(|e| e == hex::encode(m.event_id)).unwrap_or(true))
        .filter(|(_, m)| needle.as_ref().map(|n| render::market_title(m).to_lowercase().contains(n)).unwrap_or(true))
        .take(q.limit.unwrap_or(100).min(500))
        .map(|(k, m)| c.market_view(k, m, c.slot))
        .collect();
    Ok(Json(json!({"slot": c.slot, "markets": out})))
}

fn result_name(r: u8) -> &'static str {
    match r {
        web_result::HOLDS => "holds",
        web_result::DOES_NOT_HOLD => "does_not_hold",
        web_result::MALFORMED => "malformed",
        web_result::FETCH_FAILED => "fetch_failed",
        _ => "unknown",
    }
}

fn sightings_json(v: &[WitnessSighting]) -> Value {
    json!(v
        .iter()
        .map(|s| json!({
            "witness": witness::address_hex(&s.address),
            "fetched_at": s.sighting.fetched_at,
            "http_status": s.sighting.http_status,
            "content_sha256": hex::encode(s.sighting.content_sha256),
            "extracted": s.sighting.extracted,
        }))
        .collect::<Vec<_>>())
}

/// The evidence posted on a web-proof market, as JSON.
pub fn web_record_view(r: &WebProofRecord) -> Value {
    json!({
        "claim": result_name(r.claim),
        "claim_outcome": if r.claim == web_result::HOLDS { "yes" } else { "no" },
        "sightings": sightings_json(&r.sightings),
        "posted_by": r.posted_by.to_string(),
        "posted_slot": r.posted_slot,
        "posted_ts": r.posted_ts,
        "challenged": r.challenged,
        "challenger": if r.challenged { json!(r.challenger.to_string()) } else { Value::Null },
        "challenged_ts": r.challenged_ts,
        "challenge_sightings": sightings_json(&r.challenge_sightings),
        "settles": match (r.challenged, r.claim == web_result::HOLDS) {
            (true, _) => "invalid",
            (false, true) => "yes",
            (false, false) => "no",
        },
    })
}

/// A web-proof market's evidence record, read from chain (None when nothing was posted).
pub async fn web_record(st: &Shared, market: &Pubkey) -> Result<Option<WebProofRecord>, ApiError> {
    Ok(st.rpc.account(&pda::web_proof(market)).await?.and_then(|a| predicant_sdk::decode_web_proof(&a.data)))
}

pub async fn get_market(State(st): State<Shared>, Path(addr): Path<String>) -> R {
    let k = key(&addr)?;
    let mut mv = market_view_of(&st, &k).await.ok_or_else(|| not_found("no such market"))?;
    if mv["rule_kind"] == "web_proof" {
        mv["evidence"] = web_record(&st, &k).await?.map(|r| web_record_view(&r)).unwrap_or(Value::Null);
    }
    let c = st.cache.read().await;
    let batches: Vec<Value> = c
        .batches
        .get(&k)
        .map(|v| v.iter().rev().take(10).map(|(bk, b)| view::batch_view(bk, b)).collect())
        .unwrap_or_default();
    Ok(Json(json!({"slot": c.slot, "market": mv, "batches": batches})))
}

// ---------------------------------------------------------------- witnesses and sources

fn witness_view(k: &Pubkey, w: &Witness) -> Value {
    json!({
        "address": witness::address_hex(&w.address),
        "account": k.to_string(),
        "operator": w.operator.to_string(),
        "name": w.name,
        "endpoint": w.endpoint,
        "stake": w.stake,
        "registered_slot": w.registered_slot,
        "unbond_at_slot": w.unbond_at_slot,
        "slashed": w.slashed,
        "attestations": w.attestations,
        "last_attested_slot": w.last_attested_slot,
        "obligations_until": w.obligations_until,
        "max_obligation_secs": w.max_obligation_secs,
        "active": w.active(),
    })
}

fn decode_source(data: &[u8]) -> Option<WebSource> {
    let mut d = data;
    WebSource::try_deserialize(&mut d).ok()
}

fn source_view(k: &Pubkey, s: &WebSource) -> Value {
    json!({
        "host": s.host,
        "account": k.to_string(),
        "proofs": s.proofs,
        "sightings": {
            "holds": s.sightings[web_result::HOLDS as usize],
            "does_not_hold": s.sightings[web_result::DOES_NOT_HOLD as usize],
            "malformed": s.sightings[web_result::MALFORMED as usize],
            "fetch_failed": s.sightings[web_result::FETCH_FAILED as usize],
        },
        "disagreements": s.disagreements,
        "retractions": s.retractions,
        "first_seen_slot": s.first_seen_slot,
        "last_seen_slot": s.last_seen_slot,
    })
}

/// Every registered witness (active or not), by registration.
pub async fn witnesses(State(st): State<Shared>) -> R {
    let mut rows: Vec<(Pubkey, Witness)> = st
        .rpc
        .program_accounts(&predicant_sdk::PROGRAM_ID, &[(0, Witness::DISCRIMINATOR.to_vec())])
        .await?
        .into_iter()
        .filter_map(|(k, a)| predicant_sdk::decode_witness(&a.data).map(|w| (k, w)))
        .collect();
    rows.sort_by_key(|(_, w)| w.registered_slot);
    let slot = st.cache.read().await.slot;
    Ok(Json(json!({"slot": slot, "witnesses": rows.iter().map(|(k, w)| witness_view(k, w)).collect::<Vec<_>>()})))
}

pub async fn get_witness(State(st): State<Shared>, Path(addr): Path<String>) -> R {
    let a = witness::parse_address(&addr).map_err(bad)?;
    let k = pda::witness(&a);
    let w = st.rpc.account(&k).await?.and_then(|a| predicant_sdk::decode_witness(&a.data)).ok_or_else(|| not_found("no such witness"))?;
    let slot = st.cache.read().await.slot;
    Ok(Json(json!({"slot": slot, "witness": witness_view(&k, &w)})))
}

/// Integrity records of every web source seen in evidence, most proofs first.
pub async fn sources(State(st): State<Shared>) -> R {
    let mut rows: Vec<(Pubkey, WebSource)> = st
        .rpc
        .program_accounts(&predicant_sdk::PROGRAM_ID, &[(0, WebSource::DISCRIMINATOR.to_vec())])
        .await?
        .into_iter()
        .filter_map(|(k, a)| decode_source(&a.data).map(|s| (k, s)))
        .collect();
    rows.sort_by(|(_, a), (_, b)| b.proofs.cmp(&a.proofs).then_with(|| a.host.cmp(&b.host)));
    let slot = st.cache.read().await.slot;
    Ok(Json(json!({"slot": slot, "sources": rows.iter().map(|(k, s)| source_view(k, s)).collect::<Vec<_>>()})))
}

pub async fn get_source(State(st): State<Shared>, Path(host): Path<String>) -> R {
    let host = host.trim().to_ascii_lowercase();
    if host.is_empty() || host.len() > 100 || host.contains(['/', ':', '@']) {
        return Err(bad("give a host name, e.g. statsapi.mlb.com"));
    }
    let k = pda::web_source(&host);
    let s = st.rpc.account(&k).await?.and_then(|a| decode_source(&a.data)).ok_or_else(|| not_found("no record for that host yet"))?;
    let slot = st.cache.read().await.slot;
    Ok(Json(json!({"slot": slot, "source": source_view(&k, &s)})))
}

pub async fn history(State(st): State<Shared>, Path(addr): Path<String>) -> R {
    let k = key(&addr)?;
    let c = st.cache.read().await;
    let m = c.markets.get(&k).ok_or_else(|| not_found("no such market"))?;
    let mut points: Vec<Value> = vec![json!({"slot": m.created_slot, "ts": m.created_ts, "price_yes": m.initial_price_bps as f64 / 10_000.0, "volume": 0})];
    if let Some(h) = c.history.get(&addr) {
        points.extend(h.iter().map(|p| json!({"slot": p.slot, "ts": p.ts, "price_yes": p.price_yes, "volume": p.volume, "batch_id": p.batch_id})));
    }
    Ok(Json(json!({"slot": c.slot, "points": points})))
}

pub async fn event_markets(State(st): State<Shared>, Path(event_id): Path<String>) -> R {
    list_markets(State(st), Query(ListQ { status: None, kind: None, q: None, limit: Some(500), event_id: Some(event_id) })).await
}

#[derive(Deserialize)]
pub struct QuoteQ {
    market: String,
    side: String,
    action: Option<String>,
    shares: Option<u64>,
    budget: Option<u64>,
    slippage_bps: Option<u16>,
}

/// "buy" (default) or "sell"; anything else is an error, never a silent buy.
fn is_sell(action: Option<&str>) -> Result<bool, ApiError> {
    match action.map(|a| a.to_ascii_lowercase()) {
        None => Ok(false),
        Some(a) if a == "buy" => Ok(false),
        Some(a) if a == "sell" => Ok(true),
        Some(a) => Err(bad(format!("action must be buy or sell, not {a}"))),
    }
}

fn side_code(s: &str) -> Result<u8, ApiError> {
    match s.to_ascii_lowercase().as_str() {
        "yes" => Ok(side::YES),
        "no" => Ok(side::NO),
        _ => Err(bad("side must be yes or no")),
    }
}

/// What's left of a buy budget to size the order with once the market's
/// placement fee (charged on top of the order's limit) is set aside.
fn budget_after_order_fee(budget: u64, m: &Market) -> Result<u64, ApiError> {
    match budget.checked_sub(m.order_fee) {
        Some(b) if b > 0 => Ok(b),
        _ => Err(bad(format!("budget must exceed the market's placement fee of {} collateral units", m.order_fee))),
    }
}

async fn fresh_market(st: &Shared, k: &Pubkey) -> Result<Market, ApiError> {
    // Writes use fresh chain state, not the cache.
    client::market(&st.rpc, k).await?.ok_or_else(|| not_found("no such market"))
}

pub async fn get_quote(State(st): State<Shared>, Query(q): Query<QuoteQ>) -> R {
    let k = key(&q.market)?;
    let m = fresh_market(&st, &k).await?;
    let slot = st.rpc.slot("confirmed").await?;
    let open = client::open_batch(&st.rpc, &k, &m, slot).await?;
    let sd = side_code(&q.side)?;
    let sell = is_sell(q.action.as_deref())?;
    let quote = match (q.shares, q.budget) {
        (Some(s), _) => quote::quote(&m, open.as_ref(), sd, !sell, s, q.slippage_bps.unwrap_or(300)),
        // The placement fee is charged on top of the limit: it comes out of the budget first.
        (None, Some(b)) if !sell => quote::shares_for_budget(&m, open.as_ref(), sd, budget_after_order_fee(b, &m)?, q.slippage_bps.unwrap_or(300)),
        _ => return Err(bad("give shares, or budget for a buy")),
    }
    .ok_or_else(|| bad("no fill possible at that size"))?;
    Ok(Json(json!({"slot": slot, "quote": quote, "order_fee": m.order_fee})))
}

pub async fn positions(State(st): State<Shared>, Path(owner): Path<String>) -> R {
    let o = key(&owner)?;
    let markets: Vec<(Pubkey, Market)> = st.cache.read().await.markets.iter().map(|(k, m)| (*k, m.clone())).collect();
    let mut keys = vec![];
    for (_, m) in &markets {
        keys.push(pda::outcome_ata(&o, &m.yes_mint));
        keys.push(pda::outcome_ata(&o, &m.no_mint));
    }
    let mut bals = vec![];
    for chunk in keys.chunks(100) {
        for a in st.rpc.multiple_accounts(chunk).await? {
            bals.push(a.filter(|a| a.data.len() >= 72).map(|a| u64::from_le_bytes(a.data[64..72].try_into().unwrap())).unwrap_or(0));
        }
    }
    let mut out = vec![];
    for (i, (k, m)) in markets.iter().enumerate() {
        let (yes, no) = (bals[2 * i], bals[2 * i + 1]);
        if yes == 0 && no == 0 {
            continue;
        }
        let redeemable = if m.status == status::SETTLED {
            match m.outcome {
                outcome::YES => yes,
                outcome::NO => no,
                _ => (yes + no) / 2,
            }
        } else {
            0
        };
        out.push(json!({"market": k.to_string(), "title": render::market_title(m), "yes": yes, "no": no, "status": status_name(m.status), "outcome": predicant_sdk::outcome_name(m.outcome), "redeemable": redeemable, "price_yes": predicant_sdk::price_yes(m)}));
    }
    // Unclaimed orders
    let c = st.cache.read().await;
    let mut unclaimed = vec![];
    for (mk, list) in &c.batches {
        for (_, b) in list {
            for (i, ord) in b.orders.iter().enumerate() {
                if ord.owner == o && (ord.state == 1 || ord.state == 2) {
                    unclaimed.push(json!({"market": mk.to_string(), "batch_id": b.id, "index": i, "state": if ord.state == 1 { "filled" } else { "excluded" }}));
                }
            }
        }
    }
    let usdc = match st.cfg.collateral_mint {
        Some(mint) => client::token_balance(&st.rpc, &pda::ata(&o, &mint, &TOKEN_PROGRAM)).await.unwrap_or(0),
        None => 0,
    };
    Ok(Json(json!({"slot": c.slot, "owner": owner, "positions": out, "unclaimed": unclaimed, "usdc": usdc})))
}

pub async fn feeds_live(State(st): State<Shared>) -> R {
    let mut rows = vec![];
    let keys: Vec<Pubkey> = feeds::FEEDS.iter().map(|f| f.account()).collect();
    let accs = st.rpc.multiple_accounts(&keys).await?;
    for (f, a) in feeds::FEEDS.iter().zip(accs) {
        if let Some(r) = a.and_then(|a| predicant::pyth::parse_price_update(&a.data).ok()) {
            rows.push(json!({"symbol": f.symbol, "feed_id": f.feed_id_hex, "account": f.account, "price": render::fmt_scaled(r.price as i128, r.expo), "price_raw": r.price, "expo": r.expo, "conf": r.conf, "publish_time": r.publish_time}));
        }
    }
    Ok(Json(json!({"feeds": rows})))
}

// ---------------------------------------------------------------- writes

async fn unsigned(st: &Shared, groups: Vec<Vec<Instruction>>, payer: &Pubkey, message: String, extra: Value) -> R {
    let (blockhash, _) = st.rpc.latest_blockhash().await?;
    let txs: Vec<String> = groups
        .into_iter()
        .map(|mut ixs| {
            ixs.insert(0, ix::compute_limit(1_000_000));
            tx::unsigned_base64(&ixs, payer, blockhash)
        })
        .collect();
    let mut v = json!({"transactions": txs, "transaction": txs.first(), "message": message, "blockhash": blockhash.to_string()});
    if let (Some(o), Some(e)) = (v.as_object_mut(), extra.as_object()) {
        for (k, val) in e {
            o.insert(k.clone(), val.clone());
        }
    }
    Ok(Json(v))
}

#[derive(Deserialize)]
pub struct CreateBody {
    creator: String,
    rule: Value,
    close_ts: i64,
    params: Option<Value>,
    collateral_mint: Option<String>,
}

fn cmp_of(s: Option<&str>) -> Result<Cmp, ApiError> {
    Ok(match s.unwrap_or("gte") {
        "gte" => Cmp::Gte,
        "gt" => Cmp::Gt,
        "lte" => Cmp::Lte,
        "lt" => Cmp::Lt,
        "eq" => Cmp::Eq,
        "ne" => Cmp::Ne,
        other => return Err(bad(format!("unknown cmp {other}"))),
    })
}

pub fn rule_from_json(r: &Value) -> Result<Rule, ApiError> {
    let kind = r.get("kind").and_then(|k| k.as_str()).ok_or_else(|| bad("rule.kind is required"))?;
    let cmp = cmp_of(r.get("cmp").and_then(|c| c.as_str()))?;
    let u = |k: &str| r.get(k).and_then(|v| v.as_u64());
    let u16_of = |k: &str, d: u64| u16::try_from(u(k).unwrap_or(d)).map_err(|_| bad(format!("{k} is out of range")));
    let u32_of = |k: &str, d: u64| u32::try_from(u(k).unwrap_or(d)).map_err(|_| bad(format!("{k} is out of range")));
    Ok(match kind {
        "pyth_price" => {
            let feed = match (r.get("feed_symbol").and_then(|v| v.as_str()), r.get("feed_id").and_then(|v| v.as_str())) {
                (Some(sym), _) => feeds::by_symbol(sym).ok_or_else(|| bad("unknown feed"))?.id(),
                (None, Some(h)) => {
                    let b = hex::decode(h).map_err(|_| bad("feed_id hex"))?;
                    b.try_into().map_err(|_| bad("feed_id must be 32 bytes"))?
                }
                _ => return Err(bad("feed_symbol or feed_id")),
            };
            let expo = r.get("expo").and_then(|v| v.as_i64()).unwrap_or(-8);
            if !(-18..=18).contains(&expo) {
                return Err(bad("expo must be between -18 and 18"));
            }
            let expo = expo as i32;
            let threshold = match (r.get("threshold").and_then(|v| v.as_i64()), r.get("price").and_then(|v| v.as_f64())) {
                (Some(t), _) => t,
                (None, Some(p)) => (p * 10f64.powi(-expo)).round() as i64,
                _ => return Err(bad("threshold (raw) or price (decimal)")),
            };
            Rule::PythPrice {
                feed_id: feed,
                cmp,
                threshold,
                expo,
                max_conf_bps: u16_of("max_conf_bps", 100)?,
                max_delay_secs: u32_of("max_delay_secs", 120)?,
            }
        }
        // The program refuses new token-state markets (TokenStateRetired): a
        // balance or supply can be staged around the reading in one bundle.
        "token_balance" | "token_supply" => {
            return Err(bad(format!("{kind} markets are retired; use pyth_price or web_proof")))
        }
        "web_proof" => {
            let url = r.get("url").and_then(|v| v.as_str()).ok_or_else(|| bad("url"))?.trim().to_string();
            if url.len() > 200 || predicant::state::url_host(&url).is_none() {
                return Err(bad("url must be an https URL of at most 200 characters"));
            }
            let witnesses = r
                .get("witnesses")
                .and_then(|v| v.as_array())
                .ok_or_else(|| bad("witnesses: a list of 0x addresses"))?
                .iter()
                .map(|w| w.as_str().ok_or_else(|| bad("witnesses: a list of 0x addresses")).and_then(|w| witness::parse_address(w).map_err(bad)))
                .collect::<Result<Vec<_>, _>>()?;
            if witnesses.is_empty() || witnesses.len() > 5 {
                return Err(bad("list between 1 and 5 witnesses"));
            }
            if witnesses.iter().enumerate().any(|(i, w)| witnesses[..i].contains(w)) {
                return Err(bad("a witness is listed twice"));
            }
            let n = witnesses.len();
            let default_k = (n - (n.saturating_sub(1)) / 3) as u64;
            let threshold = u8::try_from(u("threshold").unwrap_or(default_k)).map_err(|_| bad("threshold is out of range"))?;
            let f = n.saturating_sub(threshold as usize);
            if threshold == 0 || (threshold as usize) > n || threshold > 4 || n < 3 * f + 1 {
                return Err(bad("threshold k must leave f = n − k faulty witnesses with n ≥ 3f + 1, and k ≤ 4 (1–3 witnesses: all sign; 4: 3; 5: 4)"));
            }
            let mode = match r.get("mode").and_then(|v| v.as_str()).unwrap_or("final_result") {
                "final_result" => WebMode::FinalResult,
                "before_deadline" => WebMode::BeforeDeadline,
                other => return Err(bad(format!("mode must be final_result or before_deadline, not {other}"))),
            };
            Rule::WebProof {
                url,
                check: check_from_json(r.get("check").ok_or_else(|| bad("check"))?)?,
                witnesses,
                threshold,
                max_age_secs: u32_of("max_age_secs", 300)?,
                grace_secs: u32_of("grace_secs", 86_400)?,
                mode,
                observe_after: r.get("observe_after").and_then(|v| v.as_i64()).unwrap_or(0),
            }
        }
        other => return Err(bad(format!("unknown rule kind {other}"))),
    })
}

/// A web check in the JSON shape `view::check_json` produces.
pub fn check_from_json(c: &Value) -> Result<WebCheck, ApiError> {
    predicant_sdk::view::check_from_json(c).map_err(bad)
}

pub async fn build_create(st: &Shared, b: CreateBody) -> R {
    let creator = key(&b.creator)?;
    let rule = rule_from_json(&b.rule)?;
    let mint = match b.collateral_mint.as_deref() {
        Some(s) => key(s)?,
        None => st.cfg.collateral_mint.ok_or_else(|| bad("collateral_mint required"))?,
    };
    let cmint = st.rpc.account(&mint).await?.ok_or_else(|| bad("collateral mint not found"))?;
    if cmint.owner != TOKEN_PROGRAM || cmint.data.len() != 82 {
        return Err(bad("collateral must be a classic SPL token mint"));
    }
    let p = b.params.unwrap_or(json!({}));
    let pu = |k: &str, d: u64| p.get(k).and_then(|v| v.as_u64()).unwrap_or(d);
    let narrow16 = |k: &str, d: u64| u16::try_from(pu(k, d)).map_err(|_| bad(format!("{k} is out of range")));
    let narrow32 = |k: &str, d: u64| u32::try_from(pu(k, d)).map_err(|_| bad(format!("{k} is out of range")));
    let params = MarketParams {
        b: pu("b", 100_000_000),
        initial_price_bps: narrow16("initial_price_bps", 5000)?,
        fee_bps: narrow16("fee_bps", 200)?,
        batch_slots: narrow16("batch_slots", 10)?,
        // Web-proof markets need a challenge window long enough for a contradiction.
        challenge_slots: narrow32(
            "challenge_slots",
            if matches!(rule, Rule::WebProof { .. }) { predicant::instructions::MIN_WEB_CHALLENGE_SLOTS as u64 } else { 150 },
        )?,
        keeper_bounty: pu("keeper_bounty", 1_000_000),
        max_vault: pu("max_vault", 0),
        witness_fee: if matches!(rule, Rule::WebProof { .. }) { pu("witness_fee", 250_000) } else { 0 },
        clear_reward: pu("clear_reward", 10_000),
        clear_reserve: pu("clear_reserve", 1_000_000),
        order_fee: pu("order_fee", 10_000),
    };
    if !(100..=9900).contains(&params.initial_price_bps) {
        return Err(bad("initial_price_bps must be between 100 and 9900"));
    }
    if params.b < 1_000 {
        return Err(bad("b (liquidity) is too small"));
    }
    let spec = EventSpec { version: 1, rule, close_ts: b.close_ts };
    let (market, ixs) = ix::create_and_open(&creator, &spec, &params, &mint, &cmint.owner);
    let (q_yes, q_no, subsidy) = predicant_sdk::lmsr::opening(params.b, params.initial_price_bps);
    let _ = (q_yes, q_no);
    let title = render::title(&spec.rule, spec.close_ts, cmint.data[44]);
    // What an interface would warn about this market, before it exists.
    let warnings = {
        let c = st.cache.read().await;
        let mut subject = predicant_sdk::warnings::Subject::of_new(creator, &spec.rule, &params, cmint.data[44]);
        subject.subsidy = subsidy;
        let ctx = predicant_sdk::warnings::Context {
            witnesses: c.registry_loaded.then_some(c.witnesses.as_slice()),
            vault_balance: None,
            sol_price: c.sol_price,
        };
        predicant_sdk::warnings::warnings_json(&predicant_sdk::warnings::warnings(&subject, &ctx))
    };
    unsigned(
        st,
        vec![vec![ixs[0].clone()], vec![ixs[1].clone()]],
        &creator,
        format!("Create the market \"{title}\" and fund its worst-case loss of {subsidy} base units plus a keeper bounty of {}.", params.keeper_bounty),
        json!({"market": market.to_string(), "event_id": hex::encode(spec.event_id()), "title": title, "subsidy": subsidy, "rule_text": render::rule_text(&spec.rule, spec.close_ts), "warnings": warnings}),
    )
    .await
}

pub async fn tx_create(State(st): State<Shared>, Json(b): Json<CreateBody>) -> R {
    build_create(&st, b).await
}

#[derive(Deserialize)]
pub struct OrderBody {
    pub owner: String,
    pub market: String,
    pub side: String,
    pub action: Option<String>,
    pub shares: Option<u64>,
    pub budget: Option<u64>,
    pub limit: Option<u64>,
    pub slippage_bps: Option<u16>,
}

pub async fn build_order(st: &Shared, b: OrderBody) -> R {
    let owner = key(&b.owner)?;
    let mk = key(&b.market)?;
    let m = fresh_market(st, &mk).await?;
    let sd = side_code(&b.side)?;
    let sell = is_sell(b.action.as_deref())?;
    let slot = st.rpc.slot("confirmed").await?;
    let open = client::open_batch(&st.rpc, &mk, &m, slot).await?;
    let slip = b.slippage_bps.unwrap_or(300);
    let q = match (b.shares, b.budget) {
        (Some(s), _) => quote::quote(&m, open.as_ref(), sd, !sell, s, slip),
        // The placement fee is charged on top of the limit: it comes out of the budget first.
        (None, Some(budget)) if !sell => quote::shares_for_budget(&m, open.as_ref(), sd, budget_after_order_fee(budget, &m)?, slip),
        _ => return Err(bad("give shares, or budget for a buy")),
    }
    .ok_or_else(|| bad("no fill possible at that size"))?;
    let limit = b.limit.unwrap_or(q.suggested_limit);
    let batch_id = client::batch_for_new_order(&m, slot);
    let k = MarketKeys::from_market(mk, &m);
    let mut ixs = vec![];
    // Buys pay from the collateral account; sells do too when there is a placement fee.
    if !sell || m.order_fee > 0 {
        ixs.push(ix::create_ata_idempotent(&owner, &owner, &k.collateral_mint, &k.collateral_program));
    }
    ixs.push(ix::place_order(&k, &owner, batch_id, sd, !sell, q.shares, limit));
    let fee_words = if m.order_fee > 0 {
        format!(" Placing it costs a non-refundable fee of {} collateral units.", m.order_fee)
    } else {
        String::new()
    };
    let max_spend = if sell { m.order_fee } else { limit.saturating_add(m.order_fee) };
    let words = format!(
        "{} {} {} share units in batch {batch_id}; {} {} collateral units.{fee_words} Everyone in the batch gets the same price.",
        if sell { "Sell" } else { "Buy" },
        q.shares,
        if sd == side::YES { "YES" } else { "NO" },
        if sell { "receive at least" } else { "pay at most" },
        limit
    );
    unsigned(
        st,
        vec![ixs],
        &owner,
        words,
        json!({"batch_id": batch_id, "quote": q, "limit": limit, "order_fee": m.order_fee, "max_spend": max_spend}),
    )
    .await
}

pub async fn tx_order(State(st): State<Shared>, Json(b): Json<OrderBody>) -> R {
    build_order(&st, b).await
}

#[derive(Deserialize)]
pub struct ClaimBody {
    payer: String,
    market: String,
    batch_id: u64,
    index: u8,
}

pub async fn tx_claim(State(st): State<Shared>, Json(b): Json<ClaimBody>) -> R {
    let payer = key(&b.payer)?;
    let mk = key(&b.market)?;
    let m = fresh_market(&st, &mk).await?;
    let batch = client::batch(&st.rpc, &mk, b.batch_id).await?.ok_or_else(|| not_found("no such batch"))?;
    let o = batch.orders.get(b.index as usize).ok_or_else(|| not_found("no such order"))?;
    let k = MarketKeys::from_market(mk, &m);
    unsigned(&st, vec![vec![ix::claim_order(&k, &payer, b.batch_id, b.index, &o.owner, o.side)]], &payer, "Deliver a cleared order to its owner.".into(), json!({})).await
}

#[derive(Deserialize)]
pub struct SetsBody {
    owner: String,
    market: String,
    amount: u64,
    mint: bool,
}

pub async fn tx_sets(State(st): State<Shared>, Json(b): Json<SetsBody>) -> R {
    let owner = key(&b.owner)?;
    let mk = key(&b.market)?;
    let m = fresh_market(&st, &mk).await?;
    let k = MarketKeys::from_market(mk, &m);
    unsigned(&st, vec![vec![ix::sets(&k, &owner, b.amount, b.mint)]], &owner, format!("{} {} complete YES+NO sets at exactly 1 each.", if b.mint { "Mint" } else { "Redeem" }, b.amount), json!({})).await
}

#[derive(Deserialize)]
pub struct ObserveBody {
    observer: String,
    market: String,
    price_update: Option<String>,
}

pub async fn tx_observe(State(st): State<Shared>, Json(b): Json<ObserveBody>) -> R {
    let obs = key(&b.observer)?;
    let mk = key(&b.market)?;
    let m = fresh_market(&st, &mk).await?;
    let ixx = match &m.rule {
        Rule::PythPrice { .. } => {
            let acct = match b.price_update.as_deref() {
                Some(s) => key(s)?,
                None => client::pyth_account_for(&m.rule).ok_or_else(|| bad("pass price_update"))?,
            };
            ix::observe_pyth(&mk, &obs, &acct)
        }
        Rule::TokenSupply { mint, .. } => ix::observe_account(&mk, &obs, mint),
        Rule::TokenBalance { account, .. } => ix::observe_account(&mk, &obs, account),
        Rule::WebProof { .. } => return Err(bad("web-proof markets are decided by witness-signed evidence; post it with the CLI or SDK (observe_web)")),
        Rule::Question { .. } => return Err(bad("this retired market kind settles INVALID after close; nothing to observe")),
    };
    unsigned(&st, vec![vec![ixx]], &obs, "Post the deciding reading.".into(), json!({})).await
}

#[derive(Deserialize)]
pub struct SettleBody {
    settler: String,
    market: String,
}

pub async fn build_settle(st: &Shared, b: SettleBody) -> R {
    let s = key(&b.settler)?;
    let mk = key(&b.market)?;
    let m = fresh_market(st, &mk).await?;
    let k = MarketKeys::from_market(mk, &m);
    let ixs = if matches!(m.rule, Rule::WebProof { .. }) && m.has_observation {
        // The bounty goes to the claimant, or to the challenger who showed the claim in doubt.
        let r = web_record(st, &mk).await?.ok_or_else(|| not_found("the market's evidence record is missing"))?;
        let owner = predicant::instructions::web::web_settlement(&r).bounty_owner;
        vec![ix::create_ata_idempotent(&s, &owner, &k.collateral_mint, &k.collateral_program), ix::settle_web(&k, &s, &owner)]
    } else {
        let owner = if m.has_observation { m.obs_by } else { s };
        vec![ix::create_ata_idempotent(&s, &owner, &k.collateral_mint, &k.collateral_program), ix::settle(&k, &s, &owner)]
    };
    unsigned(st, vec![ixs], &s, "Settle the market from its posted reading.".into(), json!({})).await
}

pub async fn tx_settle(State(st): State<Shared>, Json(b): Json<SettleBody>) -> R {
    build_settle(&st, b).await
}

#[derive(Deserialize)]
pub struct RedeemBody {
    owner: String,
    market: String,
}

pub async fn tx_redeem(State(st): State<Shared>, Json(b): Json<RedeemBody>) -> R {
    let owner = key(&b.owner)?;
    let mk = key(&b.market)?;
    let m = fresh_market(&st, &mk).await?;
    let yes = client::token_balance(&st.rpc, &pda::outcome_ata(&owner, &m.yes_mint)).await?;
    let no = client::token_balance(&st.rpc, &pda::outcome_ata(&owner, &m.no_mint)).await?;
    if yes == 0 && no == 0 {
        return Err(bad("nothing to redeem"));
    }
    let paid = match m.outcome {
        outcome::YES => yes,
        outcome::NO => no,
        outcome::INVALID => (yes + no) / 2,
        _ => return Err(bad("market is not settled")),
    };
    let k = MarketKeys::from_market(mk, &m);
    unsigned(
        &st,
        vec![vec![ix::create_ata_idempotent(&owner, &owner, &k.collateral_mint, &k.collateral_program), ix::redeem(&k, &owner, yes, no)]],
        &owner,
        format!("Redeem {yes} YES and {no} NO for {paid} collateral units."),
        json!({"paid": paid}),
    )
    .await
}

#[derive(Deserialize)]
pub struct FaucetBody {
    owner: String,
}

pub async fn faucet(State(st): State<Shared>, Json(b): Json<FaucetBody>) -> Result<Json<Value>, ApiError> {
    let owner = key(&b.owner)?;
    let (Some(kp), Some(mint)) = (&st.faucet, st.cfg.collateral_mint) else {
        return Err(ApiError(StatusCode::SERVICE_UNAVAILABLE, "this gateway has no faucet".into()));
    };
    if st.cfg.cluster == "mainnet" {
        return Err(ApiError(StatusCode::FORBIDDEN, "no faucet on mainnet".into()));
    }
    {
        let mut last = st.faucet_last.lock().await;
        if let Some(t) = last.get(&owner) {
            if t.elapsed() < Duration::from_secs(600) {
                return Err(ApiError(StatusCode::TOO_MANY_REQUESTS, "one faucet claim per address every 10 minutes".into()));
            }
        }
        last.insert(owner, Instant::now());
    }
    let amount = 1_000_000_000u64; // 1,000 test USDC
    let ata = pda::ata(&owner, &mint, &TOKEN_PROGRAM);
    let mut data = vec![7u8];
    data.extend_from_slice(&amount.to_le_bytes());
    let ixs = vec![
        ix::create_ata_idempotent(&kp.pubkey(), &owner, &mint, &TOKEN_PROGRAM),
        Instruction {
            program_id: TOKEN_PROGRAM,
            accounts: vec![
                anchor_lang::prelude::AccountMeta::new(mint, false),
                anchor_lang::prelude::AccountMeta::new(ata, false),
                anchor_lang::prelude::AccountMeta::new_readonly(kp.pubkey(), true),
            ],
            data,
        },
    ];
    let sent = tx::send(&st.rpc, &ixs, kp, &[], false).await.map_err(|e| ApiError(StatusCode::BAD_GATEWAY, e.to_string()))?;
    Ok(Json(json!({"signature": sent.signature, "amount": amount, "mint": mint.to_string()})))
}


#[cfg(test)]
mod tests {
    use super::*;
    use predicant::state::JsonGuard;
    use predicant_sdk::{JsonSelect, JsonTest};

    #[test]
    fn parses_web_checks_in_the_view_shape() {
        let checks = [
            WebCheck::TextContains { text: "Final".into(), marker: "MLB".into(), visible: true, case_insensitive: true },
            WebCheck::Json {
                guard: Some(JsonGuard { select: JsonSelect::Pointer { pointer: "/status".into() }, value: "\"Final\"".into() }),
                select: JsonSelect::Pointer { pointer: "/gameData/status/abstractGameState".into() },
                test: JsonTest::Equals { value: "\"Final\"".into() },
            },
            WebCheck::Json {
                guard: None,
                select: JsonSelect::Find { array: "/teams".into(), key: "/id".into(), key_value: "147".into(), field: "/score".into() },
                test: JsonTest::Number { cmp: Cmp::Gte, value: 1250, decimals: 2, allow_string: true },
            },
        ];
        for c in &checks {
            let parsed = check_from_json(&view::check_json(c)).unwrap_or_else(|e| panic!("{}", e.message()));
            assert_eq!(&parsed, c);
        }
        // JSON literals may also be given as JSON values.
        let c = check_from_json(&json!({"type": "json", "select": {"type": "pointer", "pointer": "/n"}, "test": {"type": "equals", "value": 3}})).ok();
        assert_eq!(c, Some(WebCheck::Json { guard: None, select: JsonSelect::Pointer { pointer: "/n".into() }, test: JsonTest::Equals { value: "3".into() } }));
        for bad_check in [
            json!({"type": "text_contains", "text": "  ", "marker": "x"}),
            json!({"type": "text_contains", "text": "Final"}),
            json!({"type": "json", "select": {"type": "pointer", "pointer": "no-slash"}, "test": {"type": "equals", "value": "1"}}),
            json!({"type": "json", "select": {"type": "pointer", "pointer": "/a"}, "test": {"type": "number", "cmp": "gte", "value": 1, "decimals": 19}}),
            json!({"type": "regex"}),
        ] {
            assert!(check_from_json(&bad_check).is_err(), "{bad_check}");
        }
    }

    #[test]
    fn parses_a_web_proof_rule() {
        let w1 = "0x".to_string() + &"11".repeat(20);
        let w2 = "0x".to_string() + &"22".repeat(20);
        let r = rule_from_json(&json!({
            "kind": "web_proof", "url": "https://statsapi.mlb.com/api/v1.1/game/1/feed/live",
            "check": {"type": "text_contains", "text": "Final", "marker": "MLB", "visible": false, "case_insensitive": false},
            "witnesses": [w1, w2], "threshold": 2, "max_age_secs": 120, "grace_secs": 3600
        }))
        .unwrap_or_else(|e| panic!("{}", e.message()));
        match r {
            Rule::WebProof { witnesses, threshold, max_age_secs, grace_secs, .. } => {
                assert_eq!(witnesses, vec![[0x11u8; 20], [0x22u8; 20]]);
                assert_eq!((threshold, max_age_secs, grace_secs), (2, 120, 3600));
            }
            other => panic!("{other:?}"),
        }
        let base = json!({"kind": "web_proof", "url": "https://a.example/x", "check": {"type": "text_contains", "text": "x"}, "witnesses": [w1], "threshold": 2});
        assert!(rule_from_json(&base).is_err(), "threshold above the witness count");
        let mut http = base.clone();
        http["url"] = json!("http://a.example/x");
        http["threshold"] = json!(1);
        assert!(rule_from_json(&http).is_err(), "plain http");
        assert!(rule_from_json(&json!({"kind": "question", "text": "?"})).is_err());
        // Retired on-chain (TokenStateRetired): the gateway doesn't build them either.
        let mint = Pubkey::new_unique().to_string();
        assert!(rule_from_json(&json!({"kind": "token_balance", "account": mint, "cmp": "gte", "threshold": 1})).is_err());
        assert!(rule_from_json(&json!({"kind": "token_supply", "mint": mint, "cmp": "gte", "threshold": 1})).is_err());
    }

    #[test]
    fn witness_view_shows_its_obligations() {
        let w = Witness {
            address: [7; 20],
            operator: Pubkey::new_unique(),
            bump: 255,
            name: "w".into(),
            endpoint: "https://w.example".into(),
            stake: 1,
            registered_slot: 1,
            unbond_at_slot: 0,
            slashed: false,
            attestations: 0,
            last_attested_slot: 0,
            obligations_until: 1_796_100_000,
            max_obligation_secs: 5_184_000,
        };
        let v = witness_view(&Pubkey::new_unique(), &w);
        assert_eq!(v["obligations_until"], 1_796_100_000);
        assert_eq!(v["max_obligation_secs"], 5_184_000);
    }
}
