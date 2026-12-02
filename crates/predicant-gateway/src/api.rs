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
use predicant_sdk::{
    client, feeds, outcome, pda, quote, render, side, status, status_name, tx, view, Cmp, EventSpec, Market, MarketParams,
    Rule, TOKEN_PROGRAM,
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
    let open = c.batches.get(k).and_then(|v| v.iter().find(|(_, b)| b.status == 0 && c.slot < b.close_slot).map(|(_, b)| b.clone()));
    Some(view::market_view(k, m, c.vaults.get(&pda::vault(k)).copied(), open.as_ref(), c.slot))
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
        .map(|(k, m)| {
            let open = c.batches.get(k).and_then(|v| v.iter().find(|(_, b)| b.status == 0 && c.slot < b.close_slot).map(|(_, b)| b.clone()));
            view::market_view(k, m, c.vaults.get(&pda::vault(k)).copied(), open.as_ref(), c.slot)
        })
        .collect();
    Ok(Json(json!({"slot": c.slot, "markets": out})))
}

/// Bonds (with evidence) and votes (with disclosed holdings) of a Question market, read from chain.
pub async fn question_accounts(st: &Shared, k: &Pubkey) -> Result<(Vec<Value>, Vec<Value>), ApiError> {
    use anchor_lang::Discriminator;
    let f = |d: &[u8]| vec![(0usize, d.to_vec()), (8usize, k.as_ref().to_vec())];
    let mut bonds: Vec<Value> = vec![];
    for (_, a) in st.rpc.program_accounts(&predicant_sdk::PROGRAM_ID, &f(predicant::state::Bond::DISCRIMINATOR)).await? {
        if let Some(b) = predicant_sdk::decode_bond(&a.data) {
            bonds.push(json!({
                "round": b.round, "poster": b.poster.to_string(), "outcome": predicant_sdk::outcome_name(b.outcome),
                "amount": b.amount, "claimed": b.claimed, "evidence_uri": b.evidence_uri,
                "evidence_sha256": if b.evidence_hash == [0u8; 32] { Value::Null } else { json!(hex::encode(b.evidence_hash)) },
            }));
        }
    }
    bonds.sort_by_key(|b| b["round"].as_u64().unwrap_or(0));
    let mut votes: Vec<Value> = vec![];
    for (_, a) in st.rpc.program_accounts(&predicant_sdk::PROGRAM_ID, &f(predicant::state::Vote::DISCRIMINATOR)).await? {
        if let Some(v) = predicant_sdk::decode_vote(&a.data) {
            votes.push(json!({
                "voter": v.voter.to_string(), "stake": v.stake, "revealed": v.revealed,
                "choice": if v.revealed { json!(predicant_sdk::outcome_name(v.choice)) } else { Value::Null },
                "yes_held": v.yes_held, "no_held": v.no_held, "claimed": v.claimed,
            }));
        }
    }
    Ok((bonds, votes))
}

pub async fn get_market(State(st): State<Shared>, Path(addr): Path<String>) -> R {
    let k = key(&addr)?;
    let mut mv = market_view_of(&st, &k).await.ok_or_else(|| not_found("no such market"))?;
    if mv["rule_kind"] == "question" {
        let (bonds, votes) = question_accounts(&st, &k).await?;
        mv["bonds"] = json!(bonds);
        mv["votes"] = json!(votes);
    }
    let c = st.cache.read().await;
    let batches: Vec<Value> = c
        .batches
        .get(&k)
        .map(|v| v.iter().rev().take(10).map(|(bk, b)| view::batch_view(bk, b)).collect())
        .unwrap_or_default();
    Ok(Json(json!({"slot": c.slot, "market": mv, "batches": batches})))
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
        (None, Some(b)) if !sell => quote::shares_for_budget(&m, open.as_ref(), sd, b, q.slippage_bps.unwrap_or(300)),
        _ => return Err(bad("give shares, or budget for a buy")),
    }
    .ok_or_else(|| bad("no fill possible at that size"))?;
    Ok(Json(json!({"slot": slot, "quote": quote})))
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
        "token_balance" => Rule::TokenBalance {
            account: key(r.get("account").and_then(|v| v.as_str()).ok_or_else(|| bad("account"))?)?,
            cmp,
            threshold: u("threshold").ok_or_else(|| bad("threshold"))?,
        },
        "token_supply" => Rule::TokenSupply {
            mint: key(r.get("mint").and_then(|v| v.as_str()).ok_or_else(|| bad("mint"))?)?,
            cmp,
            threshold: u("threshold").ok_or_else(|| bad("threshold"))?,
        },
        "question" => Rule::Question {
            text: r.get("text").and_then(|v| v.as_str()).ok_or_else(|| bad("text"))?.to_string(),
            source: r.get("source").and_then(|v| v.as_str()).unwrap_or("").to_string(),
            proposal_bond: u("proposal_bond").ok_or_else(|| bad("proposal_bond"))?,
        },
        other => return Err(bad(format!("unknown rule kind {other}"))),
    })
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
        fee_bps: narrow16("fee_bps", 100)?,
        batch_slots: narrow16("batch_slots", 10)?,
        challenge_slots: narrow32("challenge_slots", 150)?,
        keeper_bounty: pu("keeper_bounty", 1_000_000),
        max_vault: pu("max_vault", 0),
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
    unsigned(
        st,
        vec![vec![ixs[0].clone()], vec![ixs[1].clone()]],
        &creator,
        format!("Create the market \"{title}\" and fund its worst-case loss of {subsidy} base units plus a keeper bounty of {}.", params.keeper_bounty),
        json!({"market": market.to_string(), "event_id": hex::encode(spec.event_id()), "title": title, "subsidy": subsidy, "rule_text": render::rule_text(&spec.rule, spec.close_ts)}),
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
        (None, Some(budget)) if !sell => quote::shares_for_budget(&m, open.as_ref(), sd, budget, slip),
        _ => return Err(bad("give shares, or budget for a buy")),
    }
    .ok_or_else(|| bad("no fill possible at that size"))?;
    let limit = b.limit.unwrap_or(q.suggested_limit);
    let batch_id = client::batch_for_new_order(&m, slot);
    let k = MarketKeys::from_market(mk, &m);
    let mut ixs = vec![];
    if !sell {
        ixs.push(ix::create_ata_idempotent(&owner, &owner, &k.collateral_mint, &k.collateral_program));
    }
    ixs.push(ix::place_order(&k, &owner, batch_id, sd, !sell, q.shares, limit));
    let words = format!(
        "{} {} {} share units in batch {batch_id}; {} {} collateral units. Everyone in the batch gets the same price.",
        if sell { "Sell" } else { "Buy" },
        q.shares,
        if sd == side::YES { "YES" } else { "NO" },
        if sell { "receive at least" } else { "pay at most" },
        limit
    );
    unsigned(st, vec![ixs], &owner, words, json!({"batch_id": batch_id, "quote": q, "limit": limit})).await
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
        Rule::Question { .. } => return Err(bad("question markets settle by bonds")),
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
    let ixs = if matches!(m.rule, Rule::Question { .. }) {
        vec![ix::create_ata_idempotent(&s, &s, &k.collateral_mint, &k.collateral_program), ix::settle_question(&k, &s)]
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
pub struct BondBody {
    poster: String,
    market: String,
    choice: String,
    /// Link to the evidence (required, at most 200 characters).
    evidence_uri: String,
    /// SHA-256 of the evidence, hex (optional; zeros when not given).
    evidence_sha256: Option<String>,
}

pub async fn tx_bond(State(st): State<Shared>, Json(b): Json<BondBody>) -> R {
    let poster = key(&b.poster)?;
    let mk = key(&b.market)?;
    let m = fresh_market(&st, &mk).await?;
    let base = match &m.rule {
        Rule::Question { proposal_bond, .. } => *proposal_bond,
        _ => return Err(bad("not a question market")),
    };
    let choice = match b.choice.as_str() {
        "yes" => outcome::YES,
        "no" => outcome::NO,
        "invalid" => outcome::INVALID,
        _ => return Err(bad("choice must be yes, no or invalid")),
    };
    let (round, amount) = if m.status == status::TRADING { (0, base) } else { (m.dispute_round + 1, m.current_bond * 2) };
    let uri = b.evidence_uri.trim();
    if uri.is_empty() || uri.len() > 200 {
        return Err(bad("evidence_uri is required (at most 200 characters)"));
    }
    let hash: [u8; 32] = match b.evidence_sha256.as_deref() {
        Some(h) => hex::decode(h.trim()).ok().and_then(|v| v.try_into().ok()).ok_or_else(|| bad("evidence_sha256 must be 64 hex characters"))?,
        None => [0u8; 32],
    };
    let k = MarketKeys::from_market(mk, &m);
    unsigned(&st, vec![vec![ix::post_bond(&k, &poster, round, choice, uri, hash)]], &poster, format!("Post a bond of {amount} on {} with evidence {uri}.", b.choice), json!({"round": round, "amount": amount})).await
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

#[derive(Deserialize)]
pub struct VoteCommitBody {
    voter: String,
    market: String,
    /// hex sha256(choice || salt || voter); compute it yourself so the gateway never sees your vote.
    commitment: String,
    stake: u64,
}

pub async fn tx_vote_commit(State(st): State<Shared>, Json(b): Json<VoteCommitBody>) -> R {
    let voter = key(&b.voter)?;
    let mk = key(&b.market)?;
    let m = fresh_market(&st, &mk).await?;
    let c: [u8; 32] = hex::decode(&b.commitment).ok().and_then(|v| v.try_into().ok()).ok_or_else(|| bad("commitment must be 32 bytes of hex"))?;
    let k = MarketKeys::from_market(mk, &m);
    unsigned(&st, vec![vec![ix::commit_vote(&k, &voter, c, b.stake)]], &voter, format!("Commit a sealed vote with a stake of {}.", b.stake), json!({})).await
}

#[derive(Deserialize)]
pub struct VoteRevealBody {
    voter: String,
    market: String,
    choice: String,
    salt: String,
}

pub async fn tx_vote_reveal(State(st): State<Shared>, Json(b): Json<VoteRevealBody>) -> R {
    let voter = key(&b.voter)?;
    let mk = key(&b.market)?;
    let m = fresh_market(&st, &mk).await?;
    let choice = match b.choice.to_ascii_lowercase().as_str() {
        "yes" => outcome::YES,
        "no" => outcome::NO,
        "invalid" => outcome::INVALID,
        _ => return Err(bad("choice must be yes, no or invalid")),
    };
    let salt: [u8; 32] = hex::decode(&b.salt).ok().and_then(|v| v.try_into().ok()).ok_or_else(|| bad("salt must be 32 bytes of hex"))?;
    let k = MarketKeys::from_market(mk, &m);
    unsigned(&st, vec![vec![ix::reveal_vote(&k, &voter, choice, salt)]], &voter, "Reveal your vote.".into(), json!({})).await
}

#[derive(Deserialize)]
pub struct StakeClaimBody {
    payer: String,
    market: String,
    /// claim-bond: the bond's round; claim-vote: ignored.
    round: Option<u8>,
    /// Owner of the bond or vote (defaults to the payer).
    owner: Option<String>,
}

pub async fn tx_claim_bond(State(st): State<Shared>, Json(b): Json<StakeClaimBody>) -> R {
    let payer = key(&b.payer)?;
    let mk = key(&b.market)?;
    let owner = match b.owner.as_deref() { Some(o) => key(o)?, None => payer };
    let m = fresh_market(&st, &mk).await?;
    let k = MarketKeys::from_market(mk, &m);
    let round = b.round.ok_or_else(|| bad("round is required"))?;
    unsigned(&st, vec![vec![ix::create_ata_idempotent(&payer, &owner, &k.collateral_mint, &k.collateral_program), ix::claim_bond(&k, &owner, round)]], &payer, "Pay out a bond.".into(), json!({})).await
}

pub async fn tx_claim_vote(State(st): State<Shared>, Json(b): Json<StakeClaimBody>) -> R {
    let payer = key(&b.payer)?;
    let mk = key(&b.market)?;
    let owner = match b.owner.as_deref() { Some(o) => key(o)?, None => payer };
    let m = fresh_market(&st, &mk).await?;
    let k = MarketKeys::from_market(mk, &m);
    unsigned(&st, vec![vec![ix::create_ata_idempotent(&payer, &owner, &k.collateral_mint, &k.collateral_program), ix::claim_vote(&k, &owner)]], &payer, "Pay out a vote.".into(), json!({})).await
}
