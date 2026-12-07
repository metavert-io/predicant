//! REST API (docs/API.md). Reads come from the in-memory view of the chain;
//! writes return unsigned transactions and never touch a user's key.

use std::collections::HashMap;
use std::str::FromStr;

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
    batch_status, client, feeds, order_state, outcome, pda, quote, render, side, status, status_name, tx, view, witness, EventSpec,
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

    pub fn bad_request(msg: impl Into<String>) -> ApiError {
        bad(msg)
    }

    /// 503: busy right now; try again shortly.
    pub fn unavailable(msg: impl Into<String>) -> ApiError {
        ApiError(StatusCode::SERVICE_UNAVAILABLE, msg.into())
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

/// A JSON request body for the `/v1/tx/*` builders: a body that doesn't fit
/// (a missing field, a word where a number goes) answers 400 `{error}` naming
/// the field, like every other refusal, instead of axum's plain-text 422.
pub struct Body<T>(pub T);

impl<T: serde::de::DeserializeOwned, S: Send + Sync> axum::extract::FromRequest<S> for Body<T> {
    type Rejection = ApiError;

    async fn from_request(req: axum::extract::Request, state: &S) -> Result<Self, Self::Rejection> {
        match Json::<T>::from_request(req, state).await {
            Ok(Json(v)) => Ok(Body(v)),
            Err(e) => Err(bad(e.body_text())),
        }
    }
}

/// `obj[key]` as a whole number (a JSON number or numeric text); None when missing or null.
fn num<T: TryFrom<i128>>(obj: &Value, key: &str, name: &str) -> Result<Option<T>, ApiError> {
    predicant_sdk::jsonarg::opt_named(obj, key, name).map_err(bad)
}

/// The keys `params` of /v1/tx/create-market takes.
pub const MARKET_PARAM_KEYS: [&str; 11] =
    ["b", "initial_price_bps", "fee_bps", "batch_slots", "challenge_slots", "keeper_bounty", "max_vault", "witness_fee", "clear_reward", "clear_reserve", "order_fee"];

// ---------------------------------------------------------------- reads

pub async fn health(State(st): State<Shared>) -> R {
    let c = st.cache.read().await;
    Ok(Json(json!({
        "ok": c.slot > 0,
        "cluster": st.cfg.cluster,
        "program_id": predicant_sdk::PROGRAM_ID.to_string(),
        "rpc_slot": c.slot,
        "indexed_slot": c.indexed_slot,
        // Changes whenever any program account does (see indexer::accounts_version).
        "accounts_version": format!("{:016x}", c.accounts_version),
        "markets": c.markets.len(),
        "mongo": st.db.is_some(),
        "collateral_mint": st.cfg.collateral_mint.map(|k| k.to_string()),
        "faucet": st.faucet.is_some(),
        "tags_supported": c.tags_supported,
        "version": env!("CARGO_PKG_VERSION"),
        // The commit this binary was built from (PREDICANT_COMMIT at build time), so a deploy can check it.
        "commit": option_env!("PREDICANT_COMMIT").filter(|c| !c.is_empty()),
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
    /// Only markets carrying this tag (normalized, so case-insensitive).
    tag: Option<String>,
}

pub async fn list_markets(State(st): State<Shared>, Query(q): Query<ListQ>) -> R {
    let c = st.cache.read().await;
    let mut rows: Vec<(&Pubkey, &Market)> = c.markets.iter().collect();
    rows.sort_by_key(|(_, m)| std::cmp::Reverse(m.created_slot));
    let needle = q.q.as_ref().map(|s| s.to_lowercase());
    let now = unix_now() as i64;
    let tag = q.tag.as_deref().map(crate::tags::query_tag).transpose()?;
    let out: Vec<Value> = rows
        .into_iter()
        // The status the views show ("never_opened" for a market that never opened and now
        // can't); "open" is everything that may still settle, so not those either.
        .filter(|(_, m)| {
            q.status
                .as_deref()
                .map(|s| {
                    let shown = predicant_sdk::market_status(m, now);
                    s == shown || (s == "open" && m.status != status::SETTLED && shown != "never_opened")
                })
                .unwrap_or(true)
        })
        .filter(|(_, m)| q.kind.as_deref().map(|k| k == render::rule_kind(&m.rule)).unwrap_or(true))
        .filter(|(_, m)| q.event_id.as_deref().map(|e| e == hex::encode(m.event_id)).unwrap_or(true))
        .filter(|(_, m)| needle.as_ref().map(|n| c.title(m).to_lowercase().contains(n)).unwrap_or(true))
        .filter(|(k, _)| tag.as_ref().map(|t| c.market_tags(k).contains(t)).unwrap_or(true))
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
        // Every posted source's readings (the first source's also as "sightings").
        "sightings": sightings_json(r.evidence.first().map(|e| e.sightings.as_slice()).unwrap_or(&[])),
        "evidence": r.evidence.iter().map(|e| json!({"source": e.source, "sightings": sightings_json(&e.sightings)})).collect::<Vec<_>>(),
        "complete": r.complete,
        "challenge_source": if r.challenged { json!(r.challenge_source) } else { Value::Null },
        "posted_by": r.posted_by.to_string(),
        "posted_slot": r.posted_slot,
        "posted_ts": r.posted_ts,
        "challenged": r.challenged,
        "challenger": if r.challenged { json!(r.challenger.to_string()) } else { Value::Null },
        "challenged_ts": r.challenged_ts,
        "challenge_sightings": sightings_json(&r.challenge_sightings),
        "settles": match (r.challenged, r.complete, r.claim == web_result::HOLDS) {
            (true, _, _) => "invalid",
            (false, false, _) => "waiting for more sources",
            (false, true, true) => "yes",
            (false, true, false) => "no",
        },
    })
}

/// A web-proof market's evidence record, read from chain (None when nothing was posted).
pub async fn web_record(st: &Shared, market: &Pubkey) -> Result<Option<WebProofRecord>, ApiError> {
    Ok(st.rpc.account(&pda::web_proof(market)).await?.and_then(|a| predicant_sdk::decode_web_proof(&a.data)))
}

/// The evidence record as of the indexer's last pass (a few seconds old), read
/// from chain only before the first pass has loaded the records.
async fn cached_web_record(st: &Shared, market: &Pubkey) -> Result<Option<WebProofRecord>, ApiError> {
    {
        let c = st.cache.read().await;
        if c.registry_loaded {
            return Ok(c.web_records.iter().find(|(k, _)| k == market).map(|(_, r)| r.clone()));
        }
    }
    web_record(st, market).await
}

pub async fn get_market(State(st): State<Shared>, Path(addr): Path<String>) -> R {
    let k = key(&addr)?;
    let mut mv = market_view_of(&st, &k).await.ok_or_else(|| not_found("no such market"))?;
    if mv["rule_kind"] == "web_proof" {
        mv["evidence"] = cached_web_record(&st, &k).await?.map(|r| web_record_view(&r)).unwrap_or(Value::Null);
    }
    if mv["rule_kind"] == "pyth_price" {
        let m = st.cache.read().await.markets.get(&k).cloned();
        if let Some(m) = m {
            // A program account, so in the indexer's last read (absent there: not created yet).
            let held = {
                let c = st.cache.read().await;
                c.read_at.is_some().then(|| c.program_accounts.get(&pda::price_readings(&k)).and_then(|a| predicant_sdk::decode_price_readings(&a.data)))
            };
            let readings = match held {
                Some(r) => r,
                None => client::price_readings(&st.rpc, &k).await?,
            };
            mv["price_readings"] = readings.map(|rd| view::price_readings_view(&m, &rd)).unwrap_or(Value::Null);
        }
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

/// A witness with its payoff (what it has earned and what it backs now; see payoff.rs).
fn witness_view_with(k: &Pubkey, w: &Witness, payoff: Option<&crate::payoff::Payoff>) -> Value {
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
        "payoff": crate::payoff::payoff_json(payoff),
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

/// Every registered witness (active or not), by registration. Served from the
/// indexer's copy of the registry (refreshed about every 30 s); straight from
/// RPC only until the first refresh.
pub async fn witnesses(State(st): State<Shared>) -> R {
    let (cached, slot, payoffs, sol_usd, indexed_slot) = {
        let c = st.cache.read().await;
        (
            c.registry_loaded.then(|| c.witnesses.iter().map(|w| (pda::witness(&w.address), w.clone())).collect::<Vec<_>>()),
            c.slot,
            crate::payoff::from_cache(&c),
            c.sol_price,
            c.indexed_slot,
        )
    };
    let mut rows: Vec<(Pubkey, Witness)> = match cached {
        Some(rows) => rows,
        None => st
            .rpc
            .program_accounts(&predicant_sdk::PROGRAM_ID, &[(0, Witness::DISCRIMINATOR.to_vec())])
            .await?
            .into_iter()
            .filter_map(|(k, a)| predicant_sdk::decode_witness(&a.data).map(|w| (k, w)))
            .collect(),
    };
    rows.sort_by_key(|(_, w)| w.registered_slot);
    Ok(Json(json!({
        "slot": slot,
        "sol_usd": sol_usd,
        "indexed_slot": indexed_slot,
        "witnesses": rows.iter().map(|(k, w)| witness_view_with(k, w, payoffs.get(&w.address))).collect::<Vec<_>>(),
    })))
}

/// One witness: from the indexed registry, else read from chain (just registered).
pub async fn get_witness(State(st): State<Shared>, Path(addr): Path<String>) -> R {
    let a = witness::parse_address(&addr).map_err(bad)?;
    let k = pda::witness(&a);
    let (cached, slot, payoff, sol_usd, indexed_slot) = {
        let c = st.cache.read().await;
        (c.witnesses.iter().find(|w| w.address == a).cloned(), c.slot, crate::payoff::from_cache(&c).remove(&a), c.sol_price, c.indexed_slot)
    };
    let w = match cached {
        Some(w) => w,
        None => st.rpc.account(&k).await?.and_then(|a| predicant_sdk::decode_witness(&a.data)).ok_or_else(|| not_found("no such witness"))?,
    };
    Ok(Json(json!({"slot": slot, "sol_usd": sol_usd, "indexed_slot": indexed_slot, "witness": witness_view_with(&k, &w, payoff.as_ref())})))
}

/// Integrity records of every web source seen in evidence, most proofs first
/// (from the indexed registry, like /v1/witnesses).
pub async fn sources(State(st): State<Shared>) -> R {
    let (cached, slot) = {
        let c = st.cache.read().await;
        (c.registry_loaded.then(|| c.sources.iter().map(|s| (pda::web_source(&s.host), s.clone())).collect::<Vec<_>>()), c.slot)
    };
    let mut rows: Vec<(Pubkey, WebSource)> = match cached {
        Some(rows) => rows,
        None => st
            .rpc
            .program_accounts(&predicant_sdk::PROGRAM_ID, &[(0, WebSource::DISCRIMINATOR.to_vec())])
            .await?
            .into_iter()
            .filter_map(|(k, a)| decode_source(&a.data).map(|s| (k, s)))
            .collect(),
    };
    rows.sort_by(|(_, a), (_, b)| b.proofs.cmp(&a.proofs).then_with(|| a.host.cmp(&b.host)));
    Ok(Json(json!({"slot": slot, "sources": rows.iter().map(|(k, s)| source_view(k, s)).collect::<Vec<_>>()})))
}

pub async fn get_source(State(st): State<Shared>, Path(host): Path<String>) -> R {
    let host = host.trim().to_ascii_lowercase();
    if host.is_empty() || host.len() > 100 || host.contains(['/', ':', '@']) {
        return Err(bad("give a host name, e.g. statsapi.mlb.com"));
    }
    let k = pda::web_source(&host);
    let (cached, slot) = {
        let c = st.cache.read().await;
        (c.sources.iter().find(|s| s.host == host).cloned(), c.slot)
    };
    let s = match cached {
        Some(s) => s,
        None => st.rpc.account(&k).await?.and_then(|a| decode_source(&a.data)).ok_or_else(|| not_found("no record for that host yet"))?,
    };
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
    list_markets(State(st), Query(ListQ { status: None, kind: None, q: None, limit: Some(500), event_id: Some(event_id), tag: None })).await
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

/// A market, the slot and its open batch, for a quote or an order: from the
/// indexer's memory while the transaction feed vouches that everything landed so
/// far is reflected there, else from RPC.
async fn market_now(st: &Shared, k: &Pubkey) -> Result<(Market, u64, Option<predicant_sdk::Batch>), ApiError> {
    if st.feed.is_live() && st.feed.wait_fresh(std::time::Duration::from_secs(5)).await {
        let c = st.cache.read().await;
        if let (Some(m), true) = (c.markets.get(k), c.read_at.is_some_and(|t| t.elapsed() < std::time::Duration::from_secs(60))) {
            let slot = c.slot_now();
            let live = m.open_batch_live && slot < m.open_batch_close_slot && m.next_batch_id > 0;
            let open = if live { c.batches.get(k).and_then(|v| v.iter().find(|(_, b)| b.id == m.next_batch_id - 1).map(|(_, b)| b.clone())) } else { None };
            if open.is_some() || !live {
                return Ok((m.clone(), slot, open));
            }
        }
    }
    let m = fresh_market(st, k).await?;
    let slot = st.rpc.slot("confirmed").await?;
    let open = client::open_batch(&st.rpc, k, &m, slot).await?;
    Ok((m, slot, open))
}

async fn fresh_market(st: &Shared, k: &Pubkey) -> Result<Market, ApiError> {
    // Writes use fresh chain state, not the cache.
    client::market(&st.rpc, k).await?.ok_or_else(|| not_found("no such market"))
}

pub async fn get_quote(State(st): State<Shared>, Query(q): Query<QuoteQ>) -> R {
    let k = key(&q.market)?;
    let (m, slot, open) = market_now(&st, &k).await?;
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
    let mut markets: Vec<(Pubkey, Market, String)> = {
        let c = st.cache.read().await;
        c.markets.iter().map(|(k, m)| (*k, m.clone(), c.title(m))).collect()
    };
    // The cache is a HashMap: sort so the rows come out in the same order on every gateway.
    markets.sort_by_key(|(k, _, _)| k.to_string());
    let mut keys = vec![];
    for (_, m, _) in &markets {
        keys.push(pda::outcome_ata(&o, &m.yes_mint));
        keys.push(pda::outcome_ata(&o, &m.no_mint));
    }
    let bals: Vec<u64> = st.wallet_cache.accounts(&st.rpc, &o, &keys).await?.into_iter().map(|a| token_amount(a.as_ref())).collect();
    let mut out = vec![];
    for (i, (k, m, title)) in markets.iter().enumerate() {
        let (yes, no) = (bals[2 * i], bals[2 * i + 1]);
        if yes == 0 && no == 0 {
            continue;
        }
        let redeemable = if m.status == status::SETTLED {
            match m.outcome {
                outcome::YES => yes,
                outcome::NO => no,
                _ => predicant::invalid::payout(yes, no, m.invalid_yes_ppm()),
            }
        } else {
            0
        };
        out.push(json!({"market": k.to_string(), "title": title, "yes": yes, "no": no, "status": status_name(m.status), "outcome": predicant_sdk::outcome_name(m.outcome), "redeemable": redeemable, "price_yes": predicant_sdk::price_yes(m)}));
    }
    // The owner's orders not yet in their wallet: filled or left out but not delivered
    // (unclaimed), and still waiting in an open batch (pending).
    let c = st.cache.read().await;
    let (unclaimed, pending) = own_orders(&c, &o);
    let slot = c.slot;
    drop(c);
    let usdc = match st.cfg.collateral_mint {
        Some(mint) => st.wallet_cache.accounts(&st.rpc, &o, &[pda::ata(&o, &mint, &TOKEN_PROGRAM)]).await.map(|a| token_amount(a[0].as_ref())).unwrap_or(0),
        None => 0,
    };
    Ok(Json(json!({"slot": slot, "owner": owner, "positions": out, "unclaimed": unclaimed, "pending": pending, "usdc": usdc})))
}

/// A wallet's SOL and pUSDC, read with the gateway's own RPC: one `getMultipleAccounts`
/// for the wallet and its pUSDC account, so browsers needn't poll the public endpoint.
/// `sol` is lamports and `usdc` pUSDC base units (6 decimals); both are 0 for an
/// account that doesn't exist yet.
pub async fn balances(State(st): State<Shared>, Path(owner): Path<String>) -> Result<Json<Value>, ApiError> {
    let o = key(&owner)?;
    let mut keys = vec![o];
    if let Some(mint) = st.cfg.collateral_mint {
        keys.push(pda::ata(&o, &mint, &TOKEN_PROGRAM));
    }
    // The indexer's slot and the wallet cache: no RPC call unless the wallet did something.
    let slot = Some(st.cache.read().await.slot).filter(|s| *s > 0);
    let accs = st.wallet_cache.accounts(&st.rpc, &o, &keys).await?;
    let (sol, usdc) = wallet_balances(&accs);
    Ok(Json(json!({"owner": owner, "sol": sol, "usdc": usdc, "mint": st.cfg.collateral_mint.map(|m| m.to_string()), "slot": slot})))
}

/// An SPL token account's amount (offset 64); 0 when there's no account.
fn token_amount(a: Option<&predicant_sdk::rpc::AccountData>) -> u64 {
    a.filter(|a| a.data.len() >= 72).map(|a| u64::from_le_bytes(a.data[64..72].try_into().unwrap())).unwrap_or(0)
}

/// Lamports of the first account and the SPL token amount (offset 64) of the second.
fn wallet_balances(accs: &[Option<predicant_sdk::rpc::AccountData>]) -> (u64, u64) {
    let sol = accs.first().and_then(Option::as_ref).map(|a| a.lamports).unwrap_or(0);
    let usdc = accs
        .get(1)
        .and_then(Option::as_ref)
        .and_then(|a| a.data.get(64..72))
        .map(|b| u64::from_le_bytes(b.try_into().unwrap()))
        .unwrap_or(0);
    (sol, usdc)
}

/// A wallet's orders that haven't reached it yet, in the shapes the web app reads:
/// unclaimed `{market, title, batch_id, order, price}` (filled or left out, not yet
/// delivered; price is the batch's price for the order's side) and pending
/// `{market, title, batch_id, close_slot, order}` (in a batch that hasn't cleared).
fn own_orders(c: &crate::state::Cache, owner: &Pubkey) -> (Vec<Value>, Vec<Value>) {
    let (mut unclaimed, mut pending) = (vec![], vec![]);
    for (mk, list) in &c.batches {
        let title = c.markets.get(mk).map(|m| c.title(m)).unwrap_or_default();
        for (_, b) in list {
            for (i, ord) in b.orders.iter().enumerate() {
                if ord.owner != *owner {
                    continue;
                }
                let order = view::order_view(i, ord);
                if ord.state == order_state::FILLED || ord.state == order_state::EXCLUDED {
                    let e12 = if ord.side == side::YES { b.price_yes_e12 } else { b.price_no_e12 };
                    let price = if e12 == 0 { Value::Null } else { json!(e12 as f64 / 1e12) };
                    unclaimed.push(json!({"market": mk.to_string(), "title": title, "batch_id": b.id, "order": order, "price": price}));
                } else if ord.state == order_state::PENDING && b.status == batch_status::OPEN {
                    pending.push(json!({"market": mk.to_string(), "title": title, "batch_id": b.id, "close_slot": b.close_slot, "order": order}));
                }
            }
        }
    }
    (unclaimed, pending)
}

/// GET /v1/pnl/{owner}: how a wallet's trading has gone, from the chain's own records.
///
/// - cost: collateral spent on filled buys (amount + fee), complete sets minted and
///   placement fees;
/// - received: collateral from filled sells (amount − fee), sets turned back in and
///   redemptions;
/// - value: shares held now (wallet + filled but unclaimed) at the current price,
///   or at the payout once settled;
/// - pnl = value + received − cost.
pub async fn pnl(State(st): State<Shared>, Path(owner): Path<String>) -> R {
    use predicant_sdk::events::Event;
    let o = key(&owner)?;
    let mut markets: Vec<(Pubkey, Market)> = st.cache.read().await.markets.iter().map(|(k, m)| (*k, m.clone())).collect();
    // The cache is a HashMap: sort so the rows come out in the same order on every gateway.
    markets.sort_by_key(|(k, _)| k.to_string());
    let mut keys = vec![];
    for (_, m) in &markets {
        keys.push(pda::outcome_ata(&o, &m.yes_mint));
        keys.push(pda::outcome_ata(&o, &m.no_mint));
    }
    let bals: Vec<u64> = st.wallet_cache.accounts(&st.rpc, &o, &keys).await?.into_iter().map(|a| token_amount(a.as_ref())).collect();
    #[derive(Default)]
    struct Acc {
        yes: u128,
        no: u128,
        cost: u128,
        received: u128,
    }
    let mut acc: HashMap<Pubkey, Acc> = HashMap::new();
    for (i, (k, _)) in markets.iter().enumerate() {
        let a = acc.entry(*k).or_default();
        a.yes += bals[2 * i] as u128;
        a.no += bals[2 * i + 1] as u128;
    }
    let c = st.cache.read().await;
    let fee_of: HashMap<Pubkey, u64> = markets.iter().map(|(k, m)| (*k, m.order_fee)).collect();
    for e in &c.events {
        match &e.event {
            Event::OrderClaimed(x) if x.owner == o && x.state == 1 => {
                let a = acc.entry(x.market).or_default();
                if x.is_buy {
                    a.cost += (x.filled_amount + x.fee) as u128;
                } else {
                    a.received += x.filled_amount.saturating_sub(x.fee) as u128;
                }
            }
            Event::OrderPlaced(x) if x.owner == o => {
                acc.entry(x.market).or_default().cost += fee_of.get(&x.market).copied().unwrap_or(0) as u128;
            }
            Event::Redeemed(x) if x.owner == o => acc.entry(x.market).or_default().received += x.paid as u128,
            Event::SetsMinted(x) if x.owner == o => {
                let a = acc.entry(x.market).or_default();
                if x.minted {
                    a.cost += x.amount as u128;
                } else {
                    a.received += x.amount as u128;
                }
            }
            _ => {}
        }
    }
    // Filled orders not yet claimed: their shares belong to the owner already, and their
    // collateral has already moved. Left-out sells hand their shares back.
    for (mk, list) in &c.batches {
        for (_, b) in list {
            for ord in b.orders.iter().filter(|x| x.owner == o) {
                let a = acc.entry(*mk).or_default();
                let to_side = |a: &mut Acc, n: u64| if ord.side == 1 { a.yes += n as u128 } else { a.no += n as u128 };
                match (ord.state, ord.is_buy) {
                    (1, true) => {
                        to_side(a, ord.shares);
                        a.cost += (ord.amount + ord.fee) as u128;
                    }
                    (1, false) => a.received += ord.amount.saturating_sub(ord.fee) as u128,
                    (2, false) => to_side(a, ord.shares),
                    _ => {}
                }
            }
        }
    }
    let mut rows = vec![];
    let (mut value, mut cost, mut received) = (0f64, 0u128, 0u128);
    for (k, m) in &markets {
        let Some(a) = acc.get(k) else { continue };
        if a.yes == 0 && a.no == 0 && a.cost == 0 && a.received == 0 {
            continue;
        }
        // INVALID pays at the market's own averaged closing price.
        let v = crate::history::worth(m, a.yes.min(u64::MAX as u128) as u64, a.no.min(u64::MAX as u128) as u64);
        value += v;
        cost += a.cost;
        received += a.received;
        rows.push(json!({
            "market": k.to_string(), "title": c.title(m), "status": status_name(m.status),
            "yes": a.yes as u64, "no": a.no as u64, "value": v.round() as u64,
            "cost": a.cost as u64, "received": a.received as u64,
            "pnl": (v + a.received as f64 - a.cost as f64).round() as i64,
        }));
    }
    let pnl = value + received as f64 - cost as f64;
    Ok(Json(json!({
        "slot": c.slot,
        "owner": owner,
        "value": value.round() as u64,
        "cost": cost as u64,
        "received": received as u64,
        "pnl": pnl.round() as i64,
        "pnl_pct": (cost > 0).then(|| pnl / cost as f64),
        "markets": rows,
    })))
}

/// How long one read of the price feeds answers /v1/feeds (and the MCP `live_prices`
/// tool, which every swarm agent calls each turn).
const FEEDS_TTL: std::time::Duration = std::time::Duration::from_secs(10);

pub async fn feeds_live(State(st): State<Shared>) -> R {
    let mut memo = st.feeds_memo.lock().await;
    if let Some((at, v)) = memo.as_ref() {
        if at.elapsed() < FEEDS_TTL {
            return Ok(Json(v.clone()));
        }
    }
    let mut rows = vec![];
    let keys: Vec<Pubkey> = feeds::FEEDS.iter().map(|f| f.account()).collect();
    let accs = st.rpc.multiple_accounts(&keys).await?;
    for (f, a) in feeds::FEEDS.iter().zip(accs) {
        if let Some(r) = a.and_then(|a| predicant::pyth::parse_price_update(&a.data).ok()) {
            rows.push(json!({"symbol": f.symbol, "feed_id": f.feed_id_hex, "account": f.account, "price": render::fmt_scaled(r.price as i128, r.expo), "price_raw": r.price, "expo": r.expo, "conf": r.conf, "publish_time": r.publish_time}));
        }
    }
    let v = json!({"feeds": rows});
    *memo = Some((std::time::Instant::now(), v.clone()));
    Ok(Json(v))
}

// ---------------------------------------------------------------- writes

pub(crate) async fn unsigned(st: &Shared, groups: Vec<Vec<Instruction>>, payer: &Pubkey, message: String, extra: Value) -> R {
    unsigned_with_limit(st, groups, payer, message, extra, 1_000_000).await
}

/// `unsigned` with a compute-unit limit sized for what the transactions do
/// (wallets such as Phantom price their priority fee by the requested limit).
pub(crate) async fn unsigned_with_limit(st: &Shared, groups: Vec<Vec<Instruction>>, payer: &Pubkey, message: String, extra: Value, units: u32) -> R {
    let (blockhash, _) = st.rpc.latest_blockhash().await?;
    let txs: Vec<String> = groups
        .into_iter()
        .map(|mut ixs| {
            ixs.insert(0, ix::compute_limit(units));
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
    #[serde(deserialize_with = "predicant_sdk::jsonarg::de::whole")]
    close_ts: i64,
    params: Option<Value>,
    collateral_mint: Option<String>,
    /// 1–3 tags, added with a tag_market instruction after create_market.
    tags: Option<Vec<String>>,
    /// Stop trading before close (unix seconds, after now, at most close_ts):
    /// a set_trading_end instruction in the create transaction.
    #[serde(default, deserialize_with = "predicant_sdk::jsonarg::de::opt_whole")]
    trading_end_ts: Option<i64>,
}

/// A list of 1–5 distinct 0x witness addresses and a threshold k the program
/// accepts (n ≥ 3f + 1 with f = n − k, k ≤ 4). Without a threshold: the one
/// that tolerates the most faulty witnesses.
fn witness_panel(r: &Value) -> Result<(Vec<[u8; 20]>, u8), ApiError> {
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
    let threshold: u8 = num::<u8>(r, "threshold", "rule.threshold")?.unwrap_or(default_k as u8);
    let f = n.saturating_sub(threshold as usize);
    if threshold == 0 || (threshold as usize) > n || threshold > 4 || n < 3 * f + 1 {
        return Err(bad("threshold k must leave f = n − k faulty witnesses with n ≥ 3f + 1, and k ≤ 4 (1–3 witnesses: all sign; 4: 3; 5: 4)"));
    }
    Ok((witnesses, threshold))
}

pub fn rule_from_json(r: &Value) -> Result<Rule, ApiError> {
    let kind = r.get("kind").and_then(|k| k.as_str()).ok_or_else(|| bad("rule.kind is required"))?;
    let u16_of = |k: &str, d: u16| Ok::<u16, ApiError>(num::<u16>(r, k, &format!("rule.{k}"))?.unwrap_or(d));
    let u32_of = |k: &str, d: u32| Ok::<u32, ApiError>(num::<u32>(r, k, &format!("rule.{k}"))?.unwrap_or(d));
    Ok(match kind {
        "pyth_price" => {
            // The feed by symbol ("feed" or "feed_symbol") or by id.
            let sym = r.get("feed").or_else(|| r.get("feed_symbol")).and_then(|v| v.as_str());
            let known = match (sym, r.get("feed_id").and_then(|v| v.as_str())) {
                (Some(sym), _) => Some(feeds::by_symbol(sym).ok_or_else(|| bad(format!("unknown feed {sym}")))?),
                (None, Some(_)) => None,
                _ => return Err(bad("feed (e.g. \"SOL/USD\") or feed_id")),
            };
            let feed_id: [u8; 32] = match (known, r.get("feed_id").and_then(|v| v.as_str())) {
                (Some(f), _) => f.id(),
                (None, Some(h)) => {
                    let b = hex::decode(h.trim_start_matches("0x")).map_err(|_| bad("feed_id hex"))?;
                    b.try_into().map_err(|_| bad("feed_id must be 32 bytes"))?
                }
                _ => unreachable!(),
            };
            let known = known.or_else(|| feeds::by_id(&feed_id));
            let expo = match num::<i64>(r, "expo", "rule.expo")? {
                Some(e) => e,
                None => known.map(|f| f.expo as i64).unwrap_or(-8),
            };
            if !(-18..=0).contains(&expo) {
                return Err(bad("expo must be between -18 and 0"));
            }
            let expo = expo as i32;
            let mint = match (r.get("mint").and_then(|v| v.as_str()), known) {
                (Some(m), _) => key(m)?,
                (None, Some(f)) => f.mint(),
                (None, None) => return Err(bad("mint: the token on Solana this feed prices (no default for an unknown feed)")),
            };
            if r.get("cmp").is_some() || r.get("price").is_some() {
                return Err(bad("price rules take test: {type: level, cmp, level} | {type: move, bps} | {type: range, low, high} (prices as decimal text, e.g. \"180.25\")"));
            }
            let test = view::price_test_from_json(r.get("test").ok_or_else(|| bad("test: {type: level | move | range, ...}"))?, expo).map_err(bad)?;
            match test {
                predicant_sdk::PriceTest::Move { bps } if bps == 0 || !(-9_999..=100_000).contains(&bps) => {
                    return Err(bad("move bps must be non-zero, above -10000 (a fall of less than 100%) and at most 100000"))
                }
                predicant_sdk::PriceTest::Range { low, high } if low >= high => return Err(bad("range low must be below high")),
                _ => {}
            }
            let (witnesses, threshold) = witness_panel(r)?;
            let max_conf_bps = u16_of("max_conf_bps", 100)?;
            let max_delay_secs = u32_of("max_delay_secs", 120)?;
            predicant_sdk::price_limits_problem(max_conf_bps, max_delay_secs).map_or(Ok(()), |why| Err(bad(why)))?;
            Rule::PythPrice { feed_id, expo, mint, test, max_conf_bps, max_delay_secs, witnesses, threshold }
        }
        // The program refuses new token-state markets (TokenStateRetired): a
        // balance or supply can be staged around the reading in one bundle.
        "token_balance" | "token_supply" => {
            return Err(bad(format!("{kind} markets are retired; use pyth_price or web_proof")))
        }
        "web_proof" => {
            // Sources: {sources: [{url, check}, ...], sources_needed?} or one {url, check}.
            let source_of = |v: &Value| -> Result<predicant_sdk::SourceSpec, ApiError> {
                let url = v.get("url").and_then(|x| x.as_str()).ok_or_else(|| bad("url"))?.trim().to_string();
                if url.len() > 200 || predicant::state::url_host(&url).is_none() {
                    return Err(bad("url must be an https URL of at most 200 characters"));
                }
                Ok(predicant_sdk::SourceSpec { url, check: check_from_json(v.get("check").ok_or_else(|| bad("check"))?)? })
            };
            let sources = match r.get("sources").and_then(|v| v.as_array()) {
                Some(list) => list.iter().map(source_of).collect::<Result<Vec<_>, _>>()?,
                None => vec![source_of(r)?],
            };
            if sources.is_empty() || sources.len() > 3 {
                return Err(bad("sources: 1 to 3"));
            }
            let sources_needed: u8 = num::<u8>(r, "sources_needed", "rule.sources_needed")?.unwrap_or(sources.len() as u8);
            if sources_needed == 0 || sources_needed as usize > sources.len() {
                return Err(bad("sources_needed must be between 1 and the number of sources"));
            }
            let (witnesses, threshold) = witness_panel(r)?;
            let mode = match r.get("mode").and_then(|v| v.as_str()).unwrap_or("final_result") {
                "final_result" => WebMode::FinalResult,
                "before_deadline" => WebMode::BeforeDeadline,
                other => return Err(bad(format!("mode must be final_result or before_deadline, not {other}"))),
            };
            Rule::WebProof {
                sources,
                sources_needed,
                witnesses,
                threshold,
                max_age_secs: u32_of("max_age_secs", 300)?,
                grace_secs: u32_of("grace_secs", 86_400)?,
                mode,
                observe_after: num::<i64>(r, "observe_after", "rule.observe_after")?.unwrap_or(0),
            }
        }
        other => return Err(bad(format!("unknown rule kind {other}"))),
    })
}

/// A web check in the JSON shape `view::check_json` produces.
pub fn check_from_json(c: &Value) -> Result<WebCheck, ApiError> {
    predicant_sdk::view::check_from_json(c).map_err(bad)
}

/// `params` as an object of known keys (missing or null: all defaults). An
/// unknown key is refused rather than ignored, so a misspelt `b` never
/// quietly becomes the default liquidity.
fn market_params_json(p: Option<Value>) -> Result<Value, ApiError> {
    let p = match p {
        None | Some(Value::Null) => return Ok(json!({})),
        Some(p) => p,
    };
    let obj = p.as_object().ok_or_else(|| bad("params must be an object"))?;
    if let Some(k) = obj.keys().find(|k| !MARKET_PARAM_KEYS.contains(&k.as_str())) {
        return Err(bad(format!("params.{k} isn't a market parameter; they are {}", MARKET_PARAM_KEYS.join(", "))));
    }
    Ok(p)
}

pub async fn build_create(st: &Shared, b: CreateBody) -> R {
    let creator = key(&b.creator)?;
    let mut rule = rule_from_json(&b.rule)?;
    // Final-result markets stop trading at observe_after; unset, that's close.
    if let Rule::WebProof { mode: WebMode::FinalResult, observe_after, .. } = &mut rule {
        if *observe_after == 0 {
            *observe_after = b.close_ts;
        }
    }
    let mint = match b.collateral_mint.as_deref() {
        Some(s) => key(s)?,
        None => st.cfg.collateral_mint.ok_or_else(|| bad("collateral_mint required"))?,
    };
    let cmint = st.rpc.account(&mint).await?.ok_or_else(|| bad("collateral mint not found"))?;
    if cmint.owner != TOKEN_PROGRAM || cmint.data.len() != 82 {
        return Err(bad("collateral must be a classic SPL token mint"));
    }
    let p = market_params_json(b.params)?;
    let pu = |k: &str, d: u64| Ok::<u64, ApiError>(num::<u64>(&p, k, &format!("params.{k}"))?.unwrap_or(d));
    let narrow16 = |k: &str, d: u16| Ok::<u16, ApiError>(num::<u16>(&p, k, &format!("params.{k}"))?.unwrap_or(d));
    let narrow32 = |k: &str, d: u32| Ok::<u32, ApiError>(num::<u32>(&p, k, &format!("params.{k}"))?.unwrap_or(d));
    let params = MarketParams {
        b: pu("b", 100_000_000)?,
        initial_price_bps: narrow16("initial_price_bps", 5000)?,
        fee_bps: narrow16("fee_bps", 200)?,
        batch_slots: narrow16("batch_slots", 10)?,
        // Web-proof markets need a challenge window long enough for a contradiction.
        challenge_slots: narrow32(
            "challenge_slots",
            if matches!(rule, Rule::WebProof { .. }) {
                predicant::instructions::MIN_WEB_CHALLENGE_SLOTS as u32
            } else {
                predicant::instructions::MIN_PRICE_CHALLENGE_SLOTS as u32
            },
        )?,
        keeper_bounty: pu("keeper_bounty", 1_000_000)?,
        max_vault: pu("max_vault", 0)?,
        witness_fee: if matches!(rule, Rule::WebProof { .. }) { pu("witness_fee", 250_000)? } else { 0 },
        clear_reward: pu("clear_reward", 10_000)?,
        clear_reserve: pu("clear_reserve", 1_000_000)?,
        order_fee: pu("order_fee", 10_000)?,
    };
    if !(100..=9900).contains(&params.initial_price_bps) {
        return Err(bad("initial_price_bps must be between 100 and 9900"));
    }
    if params.b < 1_000 {
        return Err(bad("b (liquidity) is too small"));
    }
    let spec = EventSpec { version: 1, rule, close_ts: b.close_ts };
    let trading_end_ts = b.trading_end_ts.filter(|t| *t > 0);
    if let Some(t) = trading_end_ts {
        let now = unix_now() as i64;
        if t <= now || t > b.close_ts {
            return Err(bad("trading_end_ts must be after now and no later than close_ts"));
        }
    }
    let (market, ixs) = ix::create_and_open(&creator, &spec, &params, &mint, &cmint.owner);
    let tagging = crate::tags::create_tags(&*st.cache.read().await, &creator, &market, b.tags.as_deref())?;
    let (q_yes, q_no, subsidy) = predicant_sdk::lmsr::opening(params.b, params.initial_price_bps);
    let _ = (q_yes, q_no);
    // In display names when the same game or station is already fetched for another market.
    let title = {
        let c = st.cache.read().await;
        render::title_with(&spec.rule, spec.close_ts, cmint.data[44], c.labels(&spec.rule).as_ref())
    };
    // What an interface would warn about this market, before it exists.
    let warnings = {
        let c = st.cache.read().await;
        let mut subject = predicant_sdk::warnings::Subject::of_new(creator, &spec.rule, &params, cmint.data[44]).with_collateral(mint);
        subject.subsidy = subsidy;
        let ctx = predicant_sdk::warnings::Context {
            witnesses: c.registry_loaded.then_some(c.witnesses.as_slice()),
            vault_balance: None,
            sol_price: c.sol_price,
            collateral_freeze_authority: predicant_sdk::warnings::mint_freeze_authority(&cmint.data),
        };
        predicant_sdk::warnings::warnings_json(&predicant_sdk::warnings::warnings(&subject, &ctx))
    };
    let mut extra = json!({"market": market.to_string(), "event_id": hex::encode(spec.event_id()), "title": title, "subsidy": subsidy, "rule_text": render::rule_text(&spec.rule, spec.close_ts), "warnings": warnings});
    let price = matches!(spec.rule, Rule::PythPrice { .. });
    let mut first = vec![ixs[0].clone()];
    // An early end of trading is set before the market opens, with the create step.
    if let Some(t) = trading_end_ts {
        first.push(ix::set_trading_end(&creator, &market, t));
        extra["trading_end_ts"] = json!(t);
    }
    let mut groups = if price { vec![first] } else { vec![first, vec![ixs[1].clone()]] };
    match tagging {
        Some(Ok((tag_ix, tags))) => {
            crate::tags::add_to_groups(&mut groups, tag_ix, &creator);
            extra["tags"] = json!(tags);
        }
        Some(Err(why)) => {
            extra["tags"] = json!([]);
            extra["tags_skipped"] = json!(why);
        }
        None => {}
    }
    if price {
        // A price market opens only after its witnesses show the token
        // qualifies and an opening price is recorded: create it now, then
        // check-volume, open-price and open, each a separate request.
        let mut extra = extra;
        extra["next"] = json!(["/v1/tx/check-volume", "/v1/tx/open-price", "/v1/tx/open"]);
        return unsigned(
            st,
            groups,
            &creator,
            format!(
                "Create the price market \"{title}\" (step 1 of 4). It opens once its witnesses show the token trades at least ${} a day and an opening price is recorded (POST /v1/tx/check-volume, /v1/tx/open-price, then /v1/tx/open, which funds its worst-case loss of {subsidy} base units plus a keeper bounty of {}).",
                predicant::instructions::price::MIN_DAILY_VOLUME_USD,
                params.keeper_bounty
            ),
            extra,
        )
        .await;
    }
    unsigned(
        st,
        groups,
        &creator,
        format!("Create the market \"{title}\" and fund its worst-case loss of {subsidy} base units plus a keeper bounty of {}.", params.keeper_bounty),
        extra,
    )
    .await
}

pub async fn tx_create(State(st): State<Shared>, Body(b): Body<CreateBody>) -> R {
    build_create(&st, b).await
}

#[derive(Deserialize)]
pub struct OrderBody {
    pub owner: String,
    pub market: String,
    pub side: String,
    pub action: Option<String>,
    #[serde(default, deserialize_with = "predicant_sdk::jsonarg::de::opt_whole")]
    pub shares: Option<u64>,
    #[serde(default, deserialize_with = "predicant_sdk::jsonarg::de::opt_whole")]
    pub budget: Option<u64>,
    #[serde(default, deserialize_with = "predicant_sdk::jsonarg::de::opt_whole")]
    pub limit: Option<u64>,
    #[serde(default, deserialize_with = "predicant_sdk::jsonarg::de::opt_whole")]
    pub slippage_bps: Option<u16>,
}

pub async fn build_order(st: &Shared, b: OrderBody) -> R {
    let owner = key(&b.owner)?;
    let mk = key(&b.market)?;
    let (m, slot, open) = market_now(st, &mk).await?;
    let sd = side_code(&b.side)?;
    let sell = is_sell(b.action.as_deref())?;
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
    // A sell pays the placement fee from the collateral account too: a wallet without
    // that much gets a clear refusal now, not a transaction the token program turns down.
    if sell && m.order_fee > 0 {
        let faucet = st.faucet.is_some() && st.cfg.collateral_mint == Some(k.collateral_mint);
        sell_fee_check(st, &owner, &k.collateral_ata(&owner), m.order_fee, faucet).await?;
    }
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
    unsigned_with_limit(
        st,
        vec![ixs],
        &owner,
        words,
        json!({"batch_id": batch_id, "quote": q, "limit": limit, "order_fee": m.order_fee, "max_spend": max_spend}),
        ix::ORDER_COMPUTE_UNITS,
    )
    .await
}

/// Refuse a sell whose owner can't pay the placement fee. Reads the collateral account
/// through the wallet cache, and refuses only after a fresh read (a cached one can be a
/// few minutes old); when the balance can't be read, the transaction is built as before.
async fn sell_fee_check(st: &Shared, owner: &Pubkey, ata: &Pubkey, fee: u64, faucet: bool) -> Result<(), ApiError> {
    let read = || async { st.wallet_cache.accounts(&st.rpc, owner, &[*ata]).await.ok().map(|a| token_amount(a[0].as_ref())) };
    match read().await {
        Some(held) if held < fee => {}
        _ => return Ok(()),
    }
    st.wallet_cache.touch(owner);
    match read().await {
        Some(held) => sell_fee_refusal(fee, held, faucet).map_or(Ok(()), |why| Err(bad(why))),
        None => Ok(()),
    }
}

/// The refusal's words when `held` (the owner's collateral, base units) is below `fee`.
fn sell_fee_refusal(fee: u64, held: u64, faucet: bool) -> Option<String> {
    (held < fee).then(|| {
        format!(
            "a sell pays the market's placement fee of {fee} collateral units from the owner's collateral account, which holds {held}: add collateral first{}",
            if faucet { " (on devnet, POST /v1/faucet sends test pUSDC)" } else { "" }
        )
    })
}

pub async fn tx_order(State(st): State<Shared>, Body(b): Body<OrderBody>) -> R {
    build_order(&st, b).await
}

#[derive(Deserialize)]
pub struct ClaimBody {
    payer: String,
    market: String,
    #[serde(deserialize_with = "predicant_sdk::jsonarg::de::whole")]
    batch_id: u64,
    #[serde(deserialize_with = "predicant_sdk::jsonarg::de::whole")]
    index: u8,
}

pub async fn tx_claim(State(st): State<Shared>, Body(b): Body<ClaimBody>) -> R {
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
    #[serde(deserialize_with = "predicant_sdk::jsonarg::de::whole")]
    amount: u64,
    #[serde(deserialize_with = "predicant_sdk::jsonarg::de::flag")]
    mint: bool,
}

pub async fn tx_sets(State(st): State<Shared>, Body(b): Body<SetsBody>) -> R {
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

pub async fn tx_observe(State(st): State<Shared>, Body(b): Body<ObserveBody>) -> R {
    let obs = key(&b.observer)?;
    let mk = key(&b.market)?;
    let m = fresh_market(&st, &mk).await?;
    let ixx = match &m.rule {
        Rule::PythPrice { .. } => {
            let acct = match b.price_update.as_deref() {
                Some(s) => key(s)?,
                None => client::pyth_account_for(&m.rule).ok_or_else(|| bad("pass price_update"))?,
            };
            let ixs = client::price_observe_ixs(&st.rpc, &mk, &m, &obs, &acct).await?;
            if ixs.is_empty() {
                return Err(bad("this Pyth update can't be posted now: readings are taken at close, +30 s and +60 s, each the first update at or after its time; an earlier update replaces a later one only while its challenge window is open"));
            }
            return unsigned(&st, vec![ixs], &obs, "Post the Pyth readings this update can fill.".into(), json!({})).await;
        }
        Rule::TokenSupply { mint, .. } => ix::observe_account(&mk, &obs, mint),
        Rule::TokenBalance { account, .. } => ix::observe_account(&mk, &obs, account),
        Rule::WebProof { .. } => return Err(bad("web-proof markets are decided by witness-signed evidence; post it with the CLI or SDK (observe_web)")),
        Rule::Question { .. } => return Err(bad("this retired market kind settles INVALID after close; nothing to observe")),
    };
    unsigned(&st, vec![vec![ixx]], &obs, "Post the deciding reading.".into(), json!({})).await
}

// ---------------------------------------------------------------- opening price markets

#[derive(Deserialize)]
pub struct PriceStepBody {
    /// Who signs and pays (anyone; the market's creator for /v1/tx/open).
    pub submitter: String,
    pub market: String,
    /// open-price only: a PriceUpdateV2 account other than the feed's sponsored one.
    pub price_update: Option<String>,
}

/// An unopened price market, read fresh from chain.
async fn unopened_price_market(st: &Shared, mk: &Pubkey) -> Result<Market, ApiError> {
    let m = fresh_market(st, mk).await?;
    if !matches!(m.rule, Rule::PythPrice { .. }) {
        return Err(bad("not a price market"));
    }
    if m.opened {
        return Err(bad("the market is already open"));
    }
    Ok(m)
}

/// Witnesses this gateway reaches at an operator-given address rather than
/// their registered endpoint (`PREDICANT_WITNESS_URLS`, `0xADDRESS=URL,...`;
/// for witnesses on the same machine).
pub(crate) fn witness_overrides() -> std::collections::HashMap<String, String> {
    let raw = std::env::var("PREDICANT_WITNESS_URLS").unwrap_or_default();
    predicant_sdk::attest::parse_overrides(raw.split(',')).unwrap_or_else(|e| {
        tracing::warn!("PREDICANT_WITNESS_URLS ignored: {e}");
        Default::default()
    })
}

/// The witnesses' answers, for the response.
fn readings_json(g: &predicant_sdk::attest::Gathered) -> Value {
    let mut out: Vec<Value> = g
        .attestations
        .iter()
        .map(|a| json!({"witness": witness::address_hex(&a.address), "result": result_name(a.result), "extracted": a.sighting.extracted, "fetched_at": a.sighting.fetched_at, "reason": a.reason}))
        .collect();
    out.extend(g.errors.iter().map(|(w, e)| json!({"witness": w, "error": e})));
    json!(out)
}

/// The chain's clock (unix seconds), which the program checks freshness against.
async fn chain_now(st: &Shared) -> Result<i64, ApiError> {
    let sysvar = Pubkey::from_str("SysvarC1ock11111111111111111111111111111111").expect("clock sysvar");
    let a = st.rpc.account(&sysvar).await?.ok_or_else(|| bad("no clock"))?;
    Ok(i64::from_le_bytes(a.data[32..40].try_into().map_err(|_| bad("clock"))?))
}

/// n − f volume readings the program accepts now (a minute's room for signing and sending).
pub fn volume_evidence(g: &predicant_sdk::attest::Gathered, k: usize, now: i64) -> Option<(Vec<predicant_sdk::Sighting>, Vec<[u8; 20]>)> {
    use predicant::instructions::{price::VOLUME_MAX_AGE_SECS, web::CLOCK_SKEW_SECS};
    let (s, w) = g.saying_within(web_result::HOLDS, (now - VOLUME_MAX_AGE_SECS + 60, now + CLOCK_SKEW_SECS), k);
    (w.len() >= k).then_some((s, w))
}

/// n − f price readings within the program's gap of a Pyth reading and
/// fetched within its window (with room for the account to move on a little).
pub fn price_evidence(g: &predicant_sdk::attest::Gathered, k: usize, expo: i32, price: i64, publish: i64) -> Option<(Vec<predicant_sdk::Sighting>, Vec<[u8; 20]>)> {
    use predicant::instructions::price as pm;
    let pyth = price as i128;
    let picked: Vec<_> = g
        .all_signed()
        .into_iter()
        .filter(|a| {
            a.result == web_result::HOLDS
                && a.sighting.fetched_at >= publish - pm::PRICE_WITNESS_WINDOW_SECS + 30
                && a.sighting.fetched_at <= publish + pm::PRICE_WITNESS_WINDOW_SECS
                && pm::decimal_in_expo(&a.sighting.extracted, expo).is_some_and(|seen| (seen - pyth).abs() * 10_000 <= pm::MAX_PRICE_GAP_BPS * pyth)
        })
        .take(k)
        .collect();
    (picked.len() >= k).then(|| picked.iter().map(|a| (a.sighting.clone(), a.address)).unzip())
}

/// Step 2 of 4: ask the market's witnesses (server-side) for the token's
/// 24-hour volume and return a check_volume transaction with n − f readings.
pub async fn build_check_volume(st: &Shared, b: PriceStepBody) -> R {
    use predicant::instructions::price as pm;
    let submitter = key(&b.submitter)?;
    let mk = key(&b.market)?;
    let m = unopened_price_market(st, &mk).await?;
    if m.creator != submitter {
        return Err(bad(format!("only the market's creator ({}) can submit its volume check", m.creator)));
    }
    let Rule::PythPrice { mint, threshold, .. } = &m.rule else { unreachable!() };
    // Any one of the fixed sources is enough.
    let mut found = None;
    let mut answers = vec![];
    for src in 0..pm::PRICE_SOURCES {
        let g = predicant_sdk::attest::gather_price(&st.rpc, &m, predicant_sdk::attest::PriceCheck::Volume, src, &witness_overrides())
            .await
            .map_err(|e| ApiError(StatusCode::BAD_GATEWAY, e.to_string()))?;
        let now = chain_now(st).await?;
        answers.push(json!({"source": pm::market_data_url(mint, src), "readings": readings_json(&g)}));
        if let Some(ev) = volume_evidence(&g, *threshold as usize, now) {
            found = Some((src, ev, g));
            break;
        }
    }
    let Some((src, (sightings, signers), g)) = found else {
        return Err(ApiError(
            StatusCode::UNPROCESSABLE_ENTITY,
            format!("the volume check needs {threshold} witnesses showing at least ${} of daily volume on one source; they answered: {}", pm::MIN_DAILY_VOLUME_USD, Value::from(answers)),
        ));
    };
    let n = signers.len();
    unsigned(
        st,
        vec![vec![ix::check_volume(&mk, &submitter, src, sightings, &signers)]],
        &submitter,
        format!("Post {n} witness readings showing token {mint} traded at least ${} in the last day (step 2 of 4). Send within a few minutes: the readings must be under 10 minutes old.", pm::MIN_DAILY_VOLUME_USD),
        json!({"readings": readings_json(&g), "source": pm::market_data_url(mint, src)}),
    )
    .await
}

pub async fn tx_check_volume(State(st): State<Shared>, Body(b): Body<PriceStepBody>) -> R {
    build_check_volume(&st, b).await
}

/// Step 3 of 4: ask the witnesses for the token's price, read the feed's
/// Pyth account, and return a record_open_price transaction. Send it at once:
/// the Pyth reading must be at most 60 seconds old when it lands.
pub async fn build_open_price(st: &Shared, b: PriceStepBody) -> R {
    use predicant::instructions::price as pm;
    let submitter = key(&b.submitter)?;
    let mk = key(&b.market)?;
    let m = unopened_price_market(st, &mk).await?;
    if m.creator != submitter {
        return Err(bad(format!("only the market's creator ({}) can submit its opening price", m.creator)));
    }
    let Rule::PythPrice { threshold, expo, max_conf_bps, mint, .. } = m.rule.clone() else { unreachable!() };
    let acct = match b.price_update.as_deref() {
        Some(s) => key(s)?,
        None => client::pyth_account_for(&m.rule).ok_or_else(|| bad("no known Pyth account for this feed; pass price_update"))?,
    };
    let a = st.rpc.account(&acct).await?.ok_or_else(|| bad(format!("Pyth account {acct} not found")))?;
    let r = predicant::pyth::parse_price_update(&a.data).map_err(|_| bad(format!("{acct} is not a Pyth price update")))?;
    let now = chain_now(st).await?;
    if now - r.publish_time > pm::OPEN_PRICE_MAX_AGE_SECS - 10 {
        return Err(ApiError(
            StatusCode::UNPROCESSABLE_ENTITY,
            format!("Pyth's account {acct} was last updated {} s ago; the opening price must be at most {} s old. Try again shortly.", now - r.publish_time, pm::OPEN_PRICE_MAX_AGE_SECS),
        ));
    }
    if r.price <= 0 || (r.conf as u128) * 10_000 > (max_conf_bps as u128) * (r.price as u128) {
        return Err(ApiError(StatusCode::UNPROCESSABLE_ENTITY, "Pyth's confidence interval is wider than this market accepts right now; try again shortly".into()));
    }
    let mut found = None;
    let mut answers = vec![];
    for src in 0..pm::PRICE_SOURCES {
        let g = predicant_sdk::attest::gather_price(&st.rpc, &m, predicant_sdk::attest::PriceCheck::Price, src, &witness_overrides())
            .await
            .map_err(|e| ApiError(StatusCode::BAD_GATEWAY, e.to_string()))?;
        answers.push(json!({"source": pm::market_data_url(&mint, src), "readings": readings_json(&g)}));
        if let Some(ev) = price_evidence(&g, threshold as usize, expo, r.price, r.publish_time) {
            found = Some((src, ev, g));
            break;
        }
    }
    let Some((src, (sightings, signers), g)) = found else {
        return Err(ApiError(
            StatusCode::UNPROCESSABLE_ENTITY,
            format!(
                "the opening price needs {threshold} witnesses on one source within {}% of Pyth's {}; they answered: {}",
                pm::MAX_PRICE_GAP_BPS as f64 / 100.0,
                render::fmt_scaled(r.price as i128, r.expo),
                Value::from(answers)
            ),
        ));
    };
    let shown = render::fmt_scaled(r.price as i128, r.expo);
    unsigned(
        st,
        vec![vec![ix::record_open_price(&mk, &submitter, &acct, src, sightings, &signers)]],
        &submitter,
        format!("Record Pyth's {shown} as the opening price, with {} witness readings that agree (step 3 of 4). Send now: the Pyth reading must be at most 60 seconds old when it lands.", signers.len()),
        json!({"readings": readings_json(&g), "price_update": acct.to_string(), "pyth_price": r.price.to_string(), "pyth_price_display": shown, "pyth_publish_time": r.publish_time}),
    )
    .await
}

pub async fn tx_open_price(State(st): State<Shared>, Body(b): Body<PriceStepBody>) -> R {
    build_open_price(&st, b).await
}

/// Step 4 of 4 (or a market whose open failed): the creator funds and opens it.
pub async fn build_open(st: &Shared, b: PriceStepBody) -> R {
    let submitter = key(&b.submitter)?;
    let mk = key(&b.market)?;
    let m = fresh_market(st, &mk).await?;
    if m.opened {
        return Err(bad("the market is already open"));
    }
    if m.creator != submitter {
        return Err(bad(format!("only the market's creator ({}) can open it", m.creator)));
    }
    let spec = EventSpec { version: 1, rule: m.rule.clone(), close_ts: m.close_ts };
    // Only the accounts matter for open_market; the parameters are on the market.
    let params = MarketParams {
        b: m.b,
        initial_price_bps: m.initial_price_bps,
        fee_bps: m.fee_bps,
        batch_slots: m.batch_slots,
        challenge_slots: m.challenge_slots,
        keeper_bounty: m.keeper_bounty,
        max_vault: 0,
        witness_fee: m.witness_fee,
        clear_reward: m.clear_reward,
        clear_reserve: m.clear_budget,
        order_fee: m.order_fee,
    };
    let (derived, ixs) = ix::create_and_open(&m.creator, &spec, &params, &m.collateral_mint, &m.collateral_program);
    if derived != mk {
        return Err(bad("can't rebuild this market's address from its rule"));
    }
    let mut words = format!("Open the market and fund its worst-case loss of {} base units plus a keeper bounty of {}.", m.subsidy, m.keeper_bounty);
    if matches!(m.rule, Rule::PythPrice { .. }) {
        words += " A price market opens only within 10 minutes of its volume check and opening price.";
    }
    unsigned(st, vec![vec![ixs[1].clone()]], &submitter, words, json!({"market": mk.to_string()})).await
}

pub async fn tx_open(State(st): State<Shared>, Body(b): Body<PriceStepBody>) -> R {
    build_open(&st, b).await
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
    } else if matches!(m.rule, Rule::PythPrice { .. }) {
        client::price_settle_ixs(&st.rpc, &k, &m, &s)
            .await?
            .ok_or_else(|| bad("not yet: a price market settles once all three readings (close, +30 s, +60 s) are posted and final, or INVALID if one is still missing after its window and grace period"))?
    } else {
        let owner = if m.has_observation { m.obs_by } else { s };
        vec![ix::create_ata_idempotent(&s, &owner, &k.collateral_mint, &k.collateral_program), ix::settle(&k, &s, &owner)]
    };
    unsigned(st, vec![ixs], &s, "Settle the market from its posted readings.".into(), json!({})).await
}

pub async fn tx_settle(State(st): State<Shared>, Body(b): Body<SettleBody>) -> R {
    build_settle(&st, b).await
}

#[derive(Deserialize)]
pub struct RedeemBody {
    owner: String,
    market: String,
}

pub async fn tx_redeem(State(st): State<Shared>, Body(b): Body<RedeemBody>) -> R {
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
        outcome::INVALID => predicant::invalid::payout(yes, no, m.invalid_yes_ppm()),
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

use crate::faucet::{Refusal, ATA_RENT_LAMPORTS, FAUCET_AMOUNT, FAUCET_EVERY_SECS, FEE_LAMPORTS};

fn unix_now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// The RPC's genesis hash (read once), checked against devnet's.
async fn faucet_cluster_ok(st: &Shared) -> Result<(), ApiError> {
    let genesis = st
        .faucet_guard
        .genesis
        .get_or_try_init(|| async { st.rpc.call("getGenesisHash", json!([])).await.map(|v| v.as_str().unwrap_or("").to_string()) })
        .await
        .map_err(|e| ApiError(StatusCode::BAD_GATEWAY, format!("can't confirm which cluster this is: {e}")))?;
    crate::faucet::cluster_allows(&st.cfg.cluster, genesis).map_err(|why| ApiError(StatusCode::FORBIDDEN, why.into()))
}

/// GET /v1/faucet/{owner}: the faucet's terms and when this address may claim next.
pub async fn faucet_status(State(st): State<Shared>, Path(owner): Path<String>) -> Result<Json<Value>, ApiError> {
    let owner = key(&owner)?;
    let name_ok = crate::faucet::cluster_allows(&st.cfg.cluster, st.faucet_guard.genesis.get().map(String::as_str).unwrap_or(crate::faucet::DEVNET_GENESIS)).is_ok();
    let enabled = st.faucet.is_some() && st.cfg.collateral_mint.is_some() && name_ok;
    let now = unix_now();
    let next = st.faucet_guard.ledger.lock().await.next_for_owner(&owner, now);
    let sol = match &st.faucet {
        Some(kp) if enabled => crate::sol_drop::eligibility(&st, &owner, &kp.pubkey(), now).await,
        _ => crate::sol_drop::Eligibility { amount: 0, available: false, received: false, note: Some("this gateway has no faucet".into()) },
    };
    Ok(Json(json!({
        "sol": sol.json(),
        "enabled": enabled,
        "symbol": "pUSDC",
        "mint": st.cfg.collateral_mint.map(|m| m.to_string()),
        "amount": FAUCET_AMOUNT,
        "every_secs": FAUCET_EVERY_SECS,
        "next_claim_at": next,
        "now": now,
    })))
}

#[derive(Deserialize)]
pub struct FaucetBody {
    owner: String,
}

fn minutes(secs: u64) -> String {
    let mins = secs.div_ceil(60).max(1);
    format!("{mins} minute{}", if mins == 1 { "" } else { "s" })
}

pub async fn faucet(State(st): State<Shared>, client: crate::limits::Client, Json(b): Json<FaucetBody>) -> Response {
    match faucet_claim(&st, client, &b).await {
        Ok(v) => v.into_response(),
        Err(Ok(e)) => e.into_response(),
        Err(Err(refused)) => refused,
    }
}

/// A claim, or an error, or a 429 with Retry-After.
async fn faucet_claim(st: &Shared, client: crate::limits::Client, b: &FaucetBody) -> Result<Json<Value>, Result<ApiError, Response>> {
    let owner = key(&b.owner).map_err(Ok)?;
    let (Some(kp), Some(mint)) = (&st.faucet, st.cfg.collateral_mint) else {
        return Err(Ok(ApiError(StatusCode::SERVICE_UNAVAILABLE, "this gateway has no faucet".into())));
    };
    if let Err(e) = faucet_cluster_ok(st).await {
        if e.0 == StatusCode::FORBIDDEN {
            crate::faucet_log::refused(st, crate::faucet_log::Reason::Cluster);
        }
        return Err(Ok(e));
    }
    let now = unix_now();
    // Reserve the worst case (fee + a new token account) before any RPC call.
    let reserved = st.faucet_guard.ledger.lock().await.reserve(owner, client, now, FEE_LAMPORTS + ATA_RENT_LAMPORTS, &st.faucet_guard.caps);
    if let Err(why) = reserved {
        // Recorded by reason; nothing from the per-address guard is.
        match why {
            Refusal::Wallet { .. } => crate::faucet_log::refused(st, crate::faucet_log::Reason::WalletLimit),
            Refusal::Hourly { .. } => crate::faucet_log::refused(st, crate::faucet_log::Reason::HourlyLimit),
            Refusal::Client { .. } => {}
        }
        let (next, msg) = match why {
            Refusal::Wallet { next } => (next, format!("one claim per wallet per hour: this wallet can claim again in {}", minutes(next.saturating_sub(now)))),
            Refusal::Client { next } => (next, format!("at most {} claims per hour from one address: try again in {}", st.faucet_guard.caps.per_client, minutes(next.saturating_sub(now)))),
            Refusal::Hourly { next } => (next, format!("the faucet's hourly allowance is used up: try again in {}", minutes(next.saturating_sub(now)))),
        };
        return Err(Err(crate::limits::refuse(StatusCode::TOO_MANY_REQUESTS, std::time::Duration::from_secs(next.saturating_sub(now)), &msg)));
    }
    let amount = FAUCET_AMOUNT;
    let ata = pda::ata(&owner, &mint, &TOKEN_PROGRAM);
    // A wallet that already has its token account costs only the fee.
    if let Ok(Some(_)) = st.rpc.account(&ata).await {
        st.faucet_guard.ledger.lock().await.settle_cost(&owner, now, FEE_LAMPORTS);
    }
    // The first claim also brings a little SOL, once per wallet (see sol_drop).
    let sol_client = (!client.local).then_some(client.key);
    let (sol_sent, sol_note) = match crate::sol_drop::reserve(st, &owner, &kp.pubkey(), sol_client, now).await {
        Ok(l) => (l, None),
        Err(note) => (0, Some(note)),
    };
    let mut data = vec![7u8];
    data.extend_from_slice(&amount.to_le_bytes());
    let mut ixs = vec![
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
    if sol_sent > 0 {
        ixs.push(anchor_lang::solana_program::system_instruction::transfer(&kp.pubkey(), &owner, sol_sent));
    }
    let sent = match tx::send(&st.rpc, &ixs, kp, &[], false).await {
        Ok(s) => s,
        Err(e) => {
            // Refused before it reached the chain: nothing was spent, so the hour doesn't start
            // and the wallet can still have its SOL. A failed or unconfirmed transaction may have
            // gone through and stays counted.
            let name = crate::telemetry::send_error_name(&e);
            let why = name.clone().unwrap_or_else(|| crate::telemetry::sanitize(&e.to_string()));
            crate::opsevents::record(
                st,
                crate::opsevents::Event::gateway("faucet_send_failed", "warn", &format!("A faucet transfer failed: {why}"), Some(json!({"error_name": name}))),
            );
            if let Some(reason) = crate::faucet_log::Reason::from_send_error(&e) {
                crate::faucet_log::refused(st, reason);
            }
            if matches!(e, tx::SendError::Rpc(_) | tx::SendError::Sign(_)) {
                st.faucet_guard.ledger.lock().await.release(&owner, now);
                if sol_sent > 0 {
                    crate::sol_drop::release(st, &owner, sol_client).await;
                }
            }
            return Err(Ok(ApiError(StatusCode::BAD_GATEWAY, e.to_string())));
        }
    };
    if sol_sent > 0 {
        crate::sol_drop::sent(st, &owner, &sent.signature).await;
    }
    crate::faucet_log::claimed(st, owner, amount, sol_sent, &sent.signature);
    // The faucet doesn't go through the program, so the feed won't name this wallet.
    st.wallet_cache.touch(&owner);
    Ok(Json(json!({
        "signature": sent.signature,
        "amount": amount,
        "symbol": "pUSDC",
        "mint": mint.to_string(),
        "next_claim_at": now + FAUCET_EVERY_SECS,
        "sol_sent": sol_sent,
        "sol_note": sol_note,
    })))
}


#[cfg(test)]
mod tests {

    fn order(owner: Pubkey, state: u8, side: u8) -> predicant_sdk::Order {
        predicant_sdk::Order { owner, side, is_buy: true, shares: 3_000_000, limit: 2_000_000, state, amount: if state == 1 { 1_700_000 } else { 0 }, fee: 0 }
    }

    fn batch(market: Pubkey, id: u64, status: u8, orders: Vec<predicant_sdk::Order>) -> predicant_sdk::Batch {
        predicant_sdk::Batch {
            market, id, bump: 0, opened_by: Pubkey::default(), open_slot: 10, close_slot: 15, status, cleared_slot: 0,
            cleared_by: Pubkey::default(), price_yes_e12: if status == 0 { 0 } else { 570_000_000_000 }, price_no_e12: 0,
            claimed: 0, orders, order_fees: 0, last_order_ts: 0,
        }
    }

    #[test]
    fn a_sell_short_of_the_placement_fee_is_refused_in_words() {
        assert_eq!(sell_fee_refusal(10_000, 10_000, true), None);
        let why = sell_fee_refusal(10_000, 0, true).unwrap();
        assert!(why.starts_with("a sell pays the market's placement fee of 10000 collateral units from the owner's collateral account, which holds 0"), "{why}");
        assert!(why.contains("POST /v1/faucet"));
        assert!(!sell_fee_refusal(10_000, 9_999, false).unwrap().contains("faucet"));
    }

    #[tokio::test]
    async fn the_sell_fee_check_reads_the_collateral_account_and_never_blocks_on_a_failed_read() {
        use base64::Engine;
        let rpc = crate::test_support::MockRpc::start(&[]).await;
        let st = faucet_state(&rpc, "devnet").await;
        let (owner, ata) = (Pubkey::new_unique(), Pubkey::new_unique());
        // No collateral account: refused, after a second (fresh) read.
        let err = sell_fee_check(&st, &owner, &ata, 10_000, true).await.unwrap_err();
        assert_eq!(err.0, StatusCode::BAD_REQUEST);
        assert!(err.1.contains("which holds 0"), "{}", err.1);
        assert_eq!(rpc.count("getMultipleAccounts"), 2);
        // Enough in it: built as usual.
        let mut token = vec![0u8; 165];
        token[64..72].copy_from_slice(&25_000u64.to_le_bytes());
        let acct = json!({"lamports": 2_039_280, "owner": Pubkey::new_unique().to_string(), "data": [base64::engine::general_purpose::STANDARD.encode(&token), "base64"]});
        rpc.set("getMultipleAccounts", json!({"context": {"slot": 1}, "value": [acct]}));
        st.wallet_cache.touch(&owner);
        assert!(sell_fee_check(&st, &owner, &ata, 10_000, true).await.is_ok());
        // The RPC failing: not a reason to refuse.
        rpc.set("getMultipleAccounts", json!({"__error": "down"}));
        st.wallet_cache.touch(&owner);
        assert!(sell_fee_check(&st, &owner, &ata, 10_000, true).await.is_ok());
    }

    #[test]
    fn wallet_balances_read_lamports_and_the_token_amount() {
        use predicant_sdk::rpc::AccountData;
        let mut token = vec![0u8; 165];
        token[64..72].copy_from_slice(&96_500_000u64.to_le_bytes());
        let wallet = AccountData { lamports: 47_000_000, owner: Pubkey::default(), data: vec![] };
        let ata = AccountData { lamports: 2_039_280, owner: Pubkey::new_unique(), data: token };
        assert_eq!(wallet_balances(&[Some(wallet.clone()), Some(ata)]), (47_000_000, 96_500_000));
        // No pUSDC account yet, or no wallet account at all: zeros, not an error.
        assert_eq!(wallet_balances(&[Some(wallet), None]), (47_000_000, 0));
        assert_eq!(wallet_balances(&[None, None]), (0, 0));
        assert_eq!(wallet_balances(&[None]), (0, 0));
    }

    #[test]
    fn a_wallets_undelivered_and_pending_orders_carry_the_whole_order() {
        let (me, other, mk) = (Pubkey::new_unique(), Pubkey::new_unique(), Pubkey::new_unique());
        let mut c = crate::state::Cache::default();
        c.batches.insert(mk, vec![
            (Pubkey::new_unique(), batch(mk, 1, predicant_sdk::batch_status::CLEARED, vec![
                order(me, predicant_sdk::order_state::FILLED, predicant_sdk::side::YES),
                order(me, predicant_sdk::order_state::CLAIMED, predicant_sdk::side::YES),
                order(other, predicant_sdk::order_state::FILLED, predicant_sdk::side::YES),
            ])),
            (Pubkey::new_unique(), batch(mk, 2, predicant_sdk::batch_status::OPEN, vec![
                order(other, predicant_sdk::order_state::PENDING, predicant_sdk::side::NO),
                order(me, predicant_sdk::order_state::PENDING, predicant_sdk::side::YES),
            ])),
        ]);
        let (unclaimed, pending) = own_orders(&c, &me);
        assert_eq!(unclaimed.len(), 1, "delivered orders and other wallets' are left out");
        let u = &unclaimed[0];
        assert_eq!(u["batch_id"], 1);
        assert_eq!(u["order"]["state"], "filled");
        assert_eq!(u["order"]["index"], 0);
        assert_eq!(u["order"]["side"], "yes");
        assert_eq!(u["order"]["owner"], me.to_string());
        assert!((u["price"].as_f64().unwrap() - 0.57).abs() < 1e-9);
        assert_eq!(pending.len(), 1);
        let p = &pending[0];
        assert_eq!(p["batch_id"], 2);
        assert_eq!(p["close_slot"], 15);
        assert_eq!(p["order"]["index"], 1);
        assert_eq!(p["order"]["limit"], 2_000_000, "a pending buy holds its limit in escrow");
    }
    use super::*;
    use predicant::state::JsonGuard;
    use predicant_sdk::{Cmp, JsonSelect, JsonTest};

    /// A gateway with a faucet, talking to a fake RPC on 127.0.0.1.
    async fn faucet_state(rpc: &crate::test_support::MockRpc, cluster: &str) -> Shared {
        let cfg = crate::state::Config { cluster: cluster.into(), collateral_mint: Some(Pubkey::new_unique()), x402_pay_to: None, x402_price: 0, known: Default::default(), test_keys: Default::default() };
        let kp = solana_keypair::Keypair::new();
        std::sync::Arc::new(crate::state::AppState::new(cfg, predicant_sdk::rpc::Rpc::new(&rpc.url), None, 16, Some(kp), None))
    }

    async fn claim(st: &Shared, ip: &str) -> Response {
        let body = FaucetBody { owner: Pubkey::new_unique().to_string() };
        faucet(State(st.clone()), crate::limits::Client::at(ip), Json(body)).await
    }

    #[tokio::test]
    async fn faucet_refuses_fresh_wallets_past_the_per_address_limit_before_spending() {
        let rpc = crate::test_support::MockRpc::start(&[]).await;
        let st = faucet_state(&rpc, "devnet").await;
        for _ in 0..crate::faucet::PER_CLIENT_PER_HOUR {
            assert_eq!(claim(&st, "203.0.113.30").await.status(), StatusCode::OK);
        }
        let r = claim(&st, "203.0.113.30").await;
        assert_eq!(r.status(), StatusCode::TOO_MANY_REQUESTS);
        assert!(r.headers().contains_key("retry-after"));
        assert_eq!(rpc.count("sendTransaction"), crate::faucet::PER_CLIENT_PER_HOUR, "the refused claim sent nothing");
        // Fresh wallets from many addresses stop at the hourly SOL budget (new token accounts cost rent).
        let per_hour = (crate::faucet::DEFAULT_LAMPORTS_PER_HOUR / (FEE_LAMPORTS + ATA_RENT_LAMPORTS)) as usize;
        let mut ok = crate::faucet::PER_CLIENT_PER_HOUR;
        for i in 0..200 {
            if claim(&st, &format!("10.{}.{}.1", i / 200, i % 200)).await.status() == StatusCode::OK {
                ok += 1;
            }
        }
        assert_eq!(ok, per_hour);
        assert_eq!(rpc.count("sendTransaction"), per_hour);
        assert!(st.faucet_guard.ledger.lock().await.len() <= crate::faucet::DEFAULT_CLAIMS_PER_HOUR);
    }

    #[tokio::test]
    async fn faucet_checks_the_genesis_hash_not_just_the_cluster_name() {
        let rpc = crate::test_support::MockRpc::start(&[("getGenesisHash", json!(crate::faucet::MAINNET_GENESIS))]).await;
        let st = faucet_state(&rpc, "devnet").await;
        assert_eq!(claim(&st, "203.0.113.31").await.status(), StatusCode::FORBIDDEN);
        let rpc = crate::test_support::MockRpc::start(&[]).await;
        let st = faucet_state(&rpc, "mainnet-beta").await;
        assert_eq!(claim(&st, "203.0.113.31").await.status(), StatusCode::FORBIDDEN);
        assert_eq!(rpc.count("sendTransaction"), 0);
    }

    /// Every event the gateway recorded, as the operator would read them.
    fn all_events(st: &Shared) -> Vec<crate::opsevents::Event> {
        crate::faucet_log::tick(st, true);
        st.monitor.events.latest(&Default::default(), 10_000)
    }

    #[tokio::test]
    async fn faucet_claims_and_refusals_are_logged_without_the_client() {
        let rpc = crate::test_support::MockRpc::start(&[]).await;
        let st = faucet_state(&rpc, "devnet").await;
        let ip = "203.0.113.77";
        let wallet = Pubkey::new_unique();
        let ask = |w: Pubkey| faucet(State(st.clone()), crate::limits::Client::at(ip), Json(FaucetBody { owner: w.to_string() }));
        assert_eq!(ask(wallet).await.status(), StatusCode::OK);
        // The same wallet again: refused by the per-wallet limit.
        assert_eq!(ask(wallet).await.status(), StatusCode::TOO_MANY_REQUESTS);
        // Fresh wallets from the same address until the per-address limit: those refusals aren't recorded.
        for _ in 0..crate::faucet::PER_CLIENT_PER_HOUR + 2 {
            ask(Pubkey::new_unique()).await;
        }
        let events = all_events(&st);
        let claims: Vec<_> = events.iter().filter(|e| e.kind == crate::faucet_log::CLAIM_KIND).collect();
        assert_eq!(claims.len(), crate::faucet::PER_CLIENT_PER_HOUR);
        let first = claims.iter().find(|e| e.data.as_ref().unwrap()["wallet"] == wallet.to_string()).expect("the first claim");
        let d = first.data.as_ref().unwrap();
        assert_eq!((d["pusdc"].as_u64(), d["sol_lamports"].as_u64(), d["ours"].as_bool()), (Some(FAUCET_AMOUNT), Some(0), Some(false)), "no database, no SOL drop");
        assert_eq!(d["signatures"], json!(["mock-signature"]));
        let refused: Vec<Value> = events.iter().filter(|e| e.kind == crate::faucet_log::REFUSED_KIND).map(|e| e.data.clone().unwrap()).collect();
        assert_eq!(refused, vec![json!({"reason": "wallet_limit", "count": 1})], "the per-address refusals aren't recorded");
        // Nothing about the client anywhere: not in the events, not in the route's answer.
        let everything = serde_json::to_string(&events.iter().map(|e| e.full_view()).collect::<Vec<_>>()).unwrap();
        assert!(!everything.contains("203.0.113"), "an IP address was recorded: {everything}");
        let f = crate::faucet_log::Filter::parse(&Default::default(), unix_now() as i64).unwrap();
        let v = crate::faucet_log::answer(&st.monitor.faucet, &st.cfg.known, &f, unix_now() as i64, true, false, 0, None);
        assert!(!v.to_string().contains("203.0.113"));
        assert_eq!(v["totals"]["24h"]["claims"], crate::faucet::PER_CLIENT_PER_HOUR);
        assert_eq!(v["totals"]["24h"]["refused"]["wallet_limit"], 1);
        assert_eq!(v["claims"][crate::faucet::PER_CLIENT_PER_HOUR - 1]["wallet"], wallet.to_string());
    }

    #[tokio::test]
    async fn faucet_refusals_for_the_cluster_and_an_empty_faucet_are_logged() {
        let rpc = crate::test_support::MockRpc::start(&[("sendTransaction", json!({"__error": "Transaction simulation failed: Attempt to debit an account but found no record of a prior credit."}))]).await;
        let st = faucet_state(&rpc, "devnet").await;
        assert_eq!(claim(&st, "203.0.113.40").await.status(), StatusCode::BAD_GATEWAY);
        let rpc2 = crate::test_support::MockRpc::start(&[("getGenesisHash", json!(crate::faucet::MAINNET_GENESIS))]).await;
        let st2 = faucet_state(&rpc2, "devnet").await;
        assert_eq!(claim(&st2, "203.0.113.41").await.status(), StatusCode::FORBIDDEN);
        let reasons = |st: &Shared| all_events(st).iter().filter(|e| e.kind == crate::faucet_log::REFUSED_KIND).map(|e| (e.data.clone().unwrap()["reason"].as_str().unwrap().to_string(), e.level.clone())).collect::<Vec<_>>();
        assert_eq!(reasons(&st), vec![("faucet_empty".to_string(), "warn".to_string())]);
        assert_eq!(reasons(&st2), vec![("cluster".to_string(), "info".to_string())]);
        let now = unix_now() as i64;
        let f = crate::faucet_log::Filter::parse(&Default::default(), now).unwrap();
        let v = crate::faucet_log::answer(&st.monitor.faucet, &st.cfg.known, &f, now, true, false, 0, None);
        assert_eq!(v["issues"][0]["kind"], "faucet_empty");
        assert_eq!(v["issues"][0]["level"], "critical");
        assert_eq!(v["claims"], json!([]));
    }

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
    fn parses_price_rules() {
        use predicant_sdk::PriceTest;
        let ws: Vec<String> = ["11", "22", "33", "44"].iter().map(|x| "0x".to_string() + &x.repeat(20)).collect();
        let rule = |test: Value| json!({"kind": "pyth_price", "feed": "SOL/USD", "test": test, "witnesses": ws});
        let sol = feeds::by_symbol("SOL/USD").unwrap();
        match rule_from_json(&rule(json!({"type": "level", "cmp": "gte", "level": "180.25"}))).unwrap_or_else(|e| panic!("{}", e.message())) {
            Rule::PythPrice { feed_id, expo, mint, test, witnesses, threshold, max_conf_bps, max_delay_secs } => {
                assert_eq!((feed_id, expo, mint), (sol.id(), -8, sol.mint()));
                assert_eq!(test, PriceTest::Level { cmp: Cmp::Gte, level: 18_025_000_000 });
                assert_eq!((witnesses.len(), threshold, max_conf_bps, max_delay_secs), (4, 3, 100, 120), "threshold defaults to the most fault-tolerant");
            }
            other => panic!("{other:?}"),
        }
        let Rule::PythPrice { test, .. } = rule_from_json(&rule(json!({"type": "move", "bps": -500}))).ok().unwrap() else { panic!() };
        assert_eq!(test, PriceTest::Move { bps: -500 });
        let Rule::PythPrice { test, .. } = rule_from_json(&rule(json!({"type": "range", "low": "170", "high": 190.5}))).ok().unwrap() else { panic!() };
        assert_eq!(test, PriceTest::Range { low: 17_000_000_000, high: 19_050_000_000 });
        // An explicit mint and a feed by id.
        let mint = Pubkey::new_unique();
        let r = rule_from_json(&json!({"kind": "pyth_price", "feed_id": sol.feed_id_hex, "mint": mint.to_string(), "test": {"type": "move", "bps": 250}, "witnesses": ws, "threshold": 4})).ok().unwrap();
        assert!(matches!(r, Rule::PythPrice { mint: m, threshold: 4, .. } if m == mint));
        for bad_rule in [
            rule(json!({"type": "range", "low": "190", "high": "170"})),
            rule(json!({"type": "move", "bps": 0})),
            rule(json!({"type": "move", "bps": -10_000})),
            rule(json!({"type": "spread"})),
            json!({"kind": "pyth_price", "feed": "SOL/USD", "cmp": "gte", "price": 180, "witnesses": ws}),
            json!({"kind": "pyth_price", "feed": "SOL/USD", "test": {"type": "move", "bps": 100}}),
            json!({"kind": "pyth_price", "feed": "SOL/USD", "test": {"type": "move", "bps": 100}, "witnesses": ws, "threshold": 2}),
            json!({"kind": "pyth_price", "feed_id": "ab".repeat(32), "test": {"type": "move", "bps": 100}, "witnesses": ws}),
        ] {
            assert!(rule_from_json(&bad_rule).is_err(), "{bad_rule}");
        }
        // The program refuses a reading window under MIN_PRICE_DELAY_SECS (90 s) with BadRule:
        // the builder says so instead of returning a transaction that fails.
        let limits = |conf: u64, delay: u64| json!({"kind": "pyth_price", "feed": "SOL/USD", "test": {"type": "move", "bps": 100}, "witnesses": ws, "max_conf_bps": conf, "max_delay_secs": delay});
        let msg = rule_from_json(&limits(100, 60)).err().expect("60 s is under the program's minimum").message();
        assert!(msg.contains("max_delay_secs must be between 90"), "{msg}");
        assert!(rule_from_json(&limits(0, 120)).is_err());
        assert!(rule_from_json(&limits(10_001, 120)).is_err());
        assert!(rule_from_json(&limits(100, 86_401)).is_err());
        assert!(rule_from_json(&limits(100, 90)).is_ok());
    }

    fn att(addr: u8, fetched_at: i64, extracted: &str) -> predicant_sdk::attest::Attestation {
        predicant_sdk::attest::Attestation {
            address: [addr; 20],
            result: web_result::HOLDS,
            reason: String::new(),
            sighting: predicant_sdk::Sighting { fetched_at, http_status: 200, content_sha256: [0; 32], extracted: extracted.into(), signature: [0; 65] },
        }
    }

    #[test]
    fn picks_readings_the_program_accepts() {
        let g = predicant_sdk::attest::Gathered {
            attestations: vec![att(1, 990, "150.1"), att(2, 995, "160"), att(3, 1_100, "149.5"), att(4, 850, "150"), att(5, 1_010, "151.2")],
            errors: vec![],
        };
        assert_eq!(price_evidence(&g, 3, -8, 15_000_000_000, 1_000).map(|x| x.1), Some(vec![[1; 20], [3; 20], [5; 20]]));
        assert!(price_evidence(&g, 4, -8, 15_000_000_000, 1_000).is_none());
        assert_eq!(volume_evidence(&g, 2, 1_100).map(|x| x.1), Some(vec![[1; 20], [2; 20]]));
        assert!(volume_evidence(&g, 2, 1_700).is_none());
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
        let v = witness_view_with(&Pubkey::new_unique(), &w, None);
        assert_eq!(v["obligations_until"], 1_796_100_000);
        assert_eq!(v["max_obligation_secs"], 5_184_000);
    }

    #[tokio::test]
    async fn serves_witnesses_and_sources_from_the_index_without_rpc() {
        // The test state's RPC address has nothing listening: any RPC call would fail with 502.
        let st = crate::state::AppState::for_tests();
        let w = Witness {
            address: [9; 20],
            operator: Pubkey::new_unique(),
            bump: 255,
            name: "w9".into(),
            endpoint: "https://w9.example".into(),
            stake: 1,
            registered_slot: 5,
            unbond_at_slot: 0,
            slashed: false,
            attestations: 0,
            last_attested_slot: 0,
            obligations_until: 0,
            max_obligation_secs: 0,
        };
        let s = WebSource { host: "statsapi.mlb.com".into(), bump: 255, proofs: 3, sightings: [0; 5], disagreements: 0, retractions: 0, first_seen_slot: 1, last_seen_slot: 2 };
        {
            let mut c = st.cache.write().await;
            c.witnesses = vec![w];
            c.sources = vec![s];
            c.registry_loaded = true;
            c.sol_price = Some(150.5);
            c.events.push(crate::state::Indexed {
                slot: 7,
                ts: Some(1_700_000_000),
                event: predicant_sdk::events::Event::WitnessPaid(predicant::events::WitnessPaid { market: Pubkey::new_unique(), address: [9; 20], result: 1, amount: 250_000 }),
                signature: String::new(),
            });
        }
        let v = witnesses(State(st.clone())).await.ok().unwrap().0;
        assert_eq!(v["witnesses"][0]["name"], "w9");
        assert_eq!(v["sol_usd"], 150.5);
        assert_eq!(v["witnesses"][0]["payoff"]["paid_readings"], 1);
        assert_eq!(v["witnesses"][0]["payoff"]["earned"][0]["amount"], 250_000);
        assert_eq!(v["witnesses"][0]["payoff"]["last_paid_ts"], 1_700_000_000);
        assert_eq!(v["witnesses"][0]["account"], pda::witness(&[9; 20]).to_string());
        let v = sources(State(st.clone())).await.ok().unwrap().0;
        assert_eq!(v["sources"][0]["host"], "statsapi.mlb.com");
        assert_eq!(v["sources"][0]["account"], pda::web_source("statsapi.mlb.com").to_string());
        let one = get_witness(State(st.clone()), Path(witness::address_hex(&[9; 20]))).await.ok().unwrap().0;
        assert_eq!(one["witness"]["payoff"]["markets_paid"], 1);
        assert_eq!(one["sol_usd"], 150.5);
        assert!(get_source(State(st.clone()), Path("statsapi.mlb.com".into())).await.is_ok());
        // Not in the index: only then is the chain asked (and here it can't answer).
        assert!(get_source(State(st), Path("other.example".into())).await.is_err());
    }

    // ------------------------------------------------------------ numbers as text

    /// A gateway whose RPC holds a classic SPL mint (6 decimals) as the collateral.
    async fn create_state() -> (crate::test_support::MockRpc, Shared) {
        use base64::Engine;
        let mut mint = vec![0u8; 82];
        mint[44] = 6;
        mint[45] = 1;
        let acct = json!({"context": {"slot": 1}, "value": {"data": [base64::engine::general_purpose::STANDARD.encode(&mint), "base64"], "owner": TOKEN_PROGRAM.to_string(), "lamports": 1_461_600, "executable": false, "rentEpoch": 0, "space": 82}});
        let rpc = crate::test_support::MockRpc::start(&[("getAccountInfo", acct)]).await;
        let st = faucet_state(&rpc, "devnet").await;
        (rpc, st)
    }

    fn web_market(params: Value) -> Value {
        json!({
            "creator": Pubkey::new_unique().to_string(),
            "rule": {"kind": "web_proof", "url": "https://statsapi.mlb.com/api/v1/game/1/feed/live",
                     "check": {"type": "text_contains", "text": "Final", "marker": "MLB"},
                     "witnesses": ["0x1111111111111111111111111111111111111111"]},
            "close_ts": (unix_now() + 86_400).to_string(),
            "params": params,
        })
    }

    async fn create(st: &Shared, body: Value) -> Result<Value, String> {
        let b: CreateBody = serde_json::from_value(body).map_err(|e| e.to_string())?;
        build_create(st, b).await.map(|Json(v)| v).map_err(|e| e.message())
    }

    #[tokio::test]
    async fn create_market_takes_numbers_as_text() {
        let (_rpc, st) = create_state().await;
        let v = create(&st, web_market(json!({"b": "1000000", "fee_bps": "150", "initial_price_bps": 6000}))).await.unwrap();
        let want = predicant_sdk::lmsr::opening(1_000_000, 6000).2;
        assert_eq!(v["subsidy"], json!(want), "b as text is the b that was asked for, not the default");
        assert_ne!(want, predicant_sdk::lmsr::opening(100_000_000, 6000).2);
        // No params at all, or null: every default.
        let v = create(&st, web_market(Value::Null)).await.unwrap();
        assert_eq!(v["subsidy"], json!(predicant_sdk::lmsr::opening(100_000_000, 5000).2));
    }

    #[tokio::test]
    async fn create_market_refuses_what_it_cant_read_instead_of_defaulting() {
        let (_rpc, st) = create_state().await;
        for (params, needle) in [
            (json!({"b": "lots"}), "params.b must be a whole number"),
            (json!({"b": 1.5}), "params.b must be a whole number"),
            (json!({"b": -100}), "params.b is out of range"),
            (json!({"fee_bps": "70000"}), "params.fee_bps is out of range"),
            (json!({"liquidity": 100}), "params.liquidity isn't a market parameter"),
            (json!({"subsidy": "69"}), "params.subsidy isn't a market parameter"),
            (json!(["b", 100]), "params must be an object"),
        ] {
            let err = create(&st, web_market(params.clone())).await.unwrap_err();
            assert!(err.contains(needle), "{params}: {err}");
        }
        let mut body = web_market(json!({}));
        body["rule"]["max_age_secs"] = json!("ten");
        assert!(create(&st, body).await.unwrap_err().contains("rule.max_age_secs"));
        let mut body = web_market(json!({}));
        body["rule"]["max_age_secs"] = json!("120");
        assert!(create(&st, body).await.is_ok());
        let mut body = web_market(json!({}));
        body["rule"]["check"]["case_insensitive"] = json!("yes");
        assert!(create(&st, body).await.unwrap_err().contains("check.case_insensitive must be true or false"));
    }

    #[tokio::test]
    async fn tx_bodies_take_numbers_as_text_and_answer_400_for_the_rest() {
        use axum::extract::FromRequest;
        let req = |body: Value| axum::extract::Request::builder().method("POST").header("content-type", "application/json").body(axum::body::Body::from(body.to_string())).unwrap();
        let o = Pubkey::new_unique().to_string();
        let Body(b) = Body::<OrderBody>::from_request(req(json!({"owner": o, "market": o, "side": "yes", "budget": "2000000", "slippage_bps": "300"})), &()).await.ok().unwrap();
        assert_eq!((b.budget, b.slippage_bps, b.shares), (Some(2_000_000), Some(300), None));
        let err = Body::<OrderBody>::from_request(req(json!({"owner": o, "market": o, "side": "yes", "budget": "two"})), &()).await.err().unwrap();
        assert_eq!(err.0, StatusCode::BAD_REQUEST);
        assert!(err.1.contains("budget") && err.1.contains("whole number"), "{}", err.1);
        let Body(c) = Body::<ClaimBody>::from_request(req(json!({"payer": o, "market": o, "batch_id": "41", "index": "2"})), &()).await.ok().unwrap();
        assert_eq!((c.batch_id, c.index), (41, 2));
        let Body(s) = Body::<SetsBody>::from_request(req(json!({"owner": o, "market": o, "amount": "5", "mint": "true"})), &()).await.ok().unwrap();
        assert_eq!((s.amount, s.mint), (5, true));
        let err = Body::<SetsBody>::from_request(req(json!({"owner": o, "market": o, "amount": 5})), &()).await.err().unwrap();
        assert_eq!(err.0, StatusCode::BAD_REQUEST);
        assert!(err.1.contains("mint"), "{}", err.1);
    }
}
