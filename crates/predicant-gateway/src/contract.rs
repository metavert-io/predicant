//! Contract tests for the gateway's public surface:
//!
//! - Every route the router serves is in the OpenAPI document and in
//!   docs/API.md, and every documented route exists.
//! - A recorded run of program transactions (markets created and tagged,
//!   orders placed, batches cleared, deliveries, sets, settlement, witness pay,
//!   redemption, plus a failed transaction and another program's forged event)
//!   is replayed through the indexer: the end state is the recorded one
//!   (snapshots/replay_state.json), replaying again changes nothing, and
//!   indexing it in two passes gives the same state as one pass from scratch.
//! - JSON snapshots of the main read endpoints over that state
//!   (snapshots/*.json). The web app type-checks the same files against
//!   web/src/lib/types.ts (web/src/lib/contract.test.ts).
//!
//! After a deliberate change to an endpoint's JSON:
//!   UPDATE_SNAPSHOTS=1 cargo test -p predicant-gateway contract
//! and review the diff.

use std::collections::BTreeMap;

use anchor_lang::prelude::Pubkey;
use anchor_lang::{AnchorDeserialize, Space};
use axum::extract::{Path, Query, State};
use base64::{engine::general_purpose::STANDARD as B64, Engine};
use predicant::events as ev;
use predicant::state::{outcome, status};
use predicant_sdk::{pda, Market, PriceTest, Rule, SourceSpec, WebCheck, WebMode, PROGRAM_ID};
use serde_json::{json, Value};

use crate::state::{AppState, Config, Shared};
use crate::test_support::MockRpc;

// ---------------------------------------------------------------- routes

/// (METHOD, path) for every route in main.rs's router.
fn router_routes() -> Vec<(String, String)> {
    let src = include_str!("main.rs");
    let mut out = vec![];
    for line in src.lines() {
        let Some(i) = line.find(".route(\"") else { continue };
        let rest = &line[i + 8..];
        let Some(end) = rest.find('"') else { continue };
        let (path, handlers) = (&rest[..end], &rest[end..]);
        let h = handlers.trim_start_matches(['"', ',', ' ']);
        if h.starts_with("get(") || h.contains(".get(") {
            out.push(("GET".to_string(), path.to_string()));
        }
        if h.starts_with("post(") || h.contains(".post(") {
            out.push(("POST".to_string(), path.to_string()));
        }
    }
    out
}

/// "/v1/markets/{address}?x=" → "/v1/markets/{}": parameter names and queries don't matter.
fn norm(path: &str) -> String {
    let path = path.split('?').next().unwrap_or(path);
    let mut out = String::new();
    let mut inside = false;
    for ch in path.chars() {
        match ch {
            '{' => {
                inside = true;
                out.push_str("{}");
            }
            '}' => inside = false,
            _ if !inside => out.push(ch),
            _ => {}
        }
    }
    out
}

/// Routes docs/API.md documents: table rows (`| GET | `/path` |` or `| GET `/path` |`)
/// and inline code (`` `POST /mcp` ``).
fn documented_routes() -> Vec<(String, String)> {
    let doc = include_str!("../../../docs/API.md");
    let mut out = vec![];
    for line in doc.lines() {
        for m in ["GET", "POST"] {
            for pat in [format!("| {m} | `"), format!("| {m} `"), format!("`{m} ")] {
                let mut from = 0;
                while let Some(i) = line[from..].find(&pat) {
                    let start = from + i + pat.len();
                    let end = line[start..].find('`').map(|e| start + e).unwrap_or(line.len());
                    let path = line[start..end].split_whitespace().next().unwrap_or("");
                    // `POST /v1/tx/*` names a group (the rate limits), not a route.
                    if path.starts_with('/') && !path.contains('*') {
                        out.push((m.to_string(), norm(path)));
                    }
                    from = end.min(line.len());
                }
            }
        }
    }
    out
}

#[test]
fn every_route_is_in_openapi_and_the_docs_and_nothing_documented_is_missing() {
    let routes: std::collections::BTreeSet<(String, String)> = router_routes().into_iter().map(|(m, p)| (m, norm(&p))).collect();
    assert!(routes.len() > 40, "parsed only {} routes from main.rs", routes.len());

    let openapi = crate::openapi::document();
    let mut spec = std::collections::BTreeSet::new();
    for (path, ops) in openapi["paths"].as_object().expect("paths") {
        for m in ["get", "post"] {
            if ops.get(m).is_some() {
                spec.insert((m.to_uppercase(), norm(path)));
            }
        }
    }
    // Served for machines, not part of the API: the document itself.
    let not_in_openapi: std::collections::BTreeSet<(String, String)> = [("GET", "/openapi.json")].iter().map(|(m, p)| (m.to_string(), p.to_string())).collect();
    let missing: Vec<_> = routes.iter().filter(|r| !spec.contains(*r) && !not_in_openapi.contains(*r)).collect();
    assert!(missing.is_empty(), "routes missing from openapi.rs: {missing:?}");
    let extra: Vec<_> = spec.iter().filter(|r| !routes.contains(*r)).collect();
    assert!(extra.is_empty(), "openapi.rs documents routes the router doesn't serve: {extra:?}");

    let docs: std::collections::BTreeSet<(String, String)> = documented_routes().into_iter().collect();
    let undocumented: Vec<_> = routes.iter().filter(|r| !docs.contains(*r) && r.1 != "/openapi.json").collect();
    assert!(undocumented.is_empty(), "routes missing from docs/API.md: {undocumented:?}");
    let phantom: Vec<_> = docs.iter().filter(|r| !routes.contains(*r)).collect();
    assert!(phantom.is_empty(), "docs/API.md documents routes the router doesn't serve: {phantom:?}");
}

// ---------------------------------------------------------------- the recorded run

fn key(b: u8) -> Pubkey {
    Pubkey::new_from_array([b; 32])
}

const T0: i64 = 1_799_000_000;
const DAY: i64 = 86_400;

struct Keys {
    usdc: Pubkey,
    creator: Pubkey,
    alice: Pubkey,
    bob: Pubkey,
    keeper: Pubkey,
    price: Pubkey,
    web: Pubkey,
}

fn keys() -> Keys {
    Keys { usdc: key(201), creator: key(202), alice: key(203), bob: key(204), keeper: key(205), price: key(206), web: key(207) }
}

fn market(k: &Keys, rule: Rule, close_ts: i64, created_slot: u64, at: &Pubkey) -> Market {
    let zeros = vec![0u8; Market::INIT_SPACE + 64];
    let mut m = Market::deserialize(&mut &zeros[..]).unwrap();
    m.version = 1;
    m.creator = k.creator;
    m.rule = rule;
    m.close_ts = close_ts;
    m.created_ts = T0;
    m.created_slot = created_slot;
    m.opened = true;
    m.collateral_mint = k.usdc;
    m.collateral_decimals = 6;
    m.collateral_program = Pubkey::from_str_const("TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA");
    m.yes_mint = pda::yes_mint(at);
    m.no_mint = pda::no_mint(at);
    m.b = 100_000_000;
    m.subsidy = 69_314_718;
    m.initial_price_bps = 5_000;
    m.fee_bps = 200;
    m.batch_slots = 20;
    m.challenge_slots = 150;
    m.keeper_bounty = 250_000;
    m.order_fee = 20_000;
    m.clear_reward = 10_000;
    m.status = status::TRADING;
    m
}

/// The program accounts the run ends with (the indexer's account side: in
/// production `refresh` reads them; the replay below covers the event side).
fn accounts(c: &mut crate::state::Cache, k: &Keys) {
    let sol = predicant_sdk::feeds::by_symbol("SOL/USD").unwrap();
    let price_rule = Rule::PythPrice {
        feed_id: sol.id(),
        expo: sol.expo,
        mint: Pubkey::from_str_const("So11111111111111111111111111111111111111112"),
        test: PriceTest::Level { cmp: predicant_sdk::Cmp::Gte, level: 18_000_000_000 },
        witnesses: vec![[0x11; 20], [0x22; 20], [0x33; 20], [0x44; 20]],
        threshold: 3,
        max_conf_bps: 100,
        max_delay_secs: 120,
    };
    let mut p = market(k, price_rule, T0 + 2 * DAY, 100, &k.price);
    p.q_yes = 4_000_000;
    p.volume = 15_200_000;
    p.trades = 2;
    p.next_batch_id = 2;
    let web_rule = Rule::WebProof {
        sources: vec![SourceSpec {
            url: "https://api.example.org/v1/final".into(),
            check: WebCheck::TextContains { text: "Final".into(), marker: "Score".into(), visible: true, case_insensitive: false },
        }],
        sources_needed: 1,
        witnesses: vec![[0x11; 20], [0x22; 20], [0x33; 20], [0x44; 20]],
        threshold: 3,
        max_age_secs: 300,
        grace_secs: 21_600,
        mode: WebMode::FinalResult,
        observe_after: 0,
    };
    let mut w = market(k, web_rule, T0 + DAY / 2, 101, &k.web);
    w.status = status::SETTLED;
    w.outcome = outcome::YES;
    w.settled_slot = 200;
    w.witness_fee = 1_000_000;
    w.stake_cap = 2_000_000_000;
    w.quorum_stake = 1_500_000_000;
    w.trading_end_ts = T0 + DAY / 4;
    c.markets.insert(k.price, p);
    c.markets.insert(k.web, w);
    c.vaults.insert(pda::vault(&k.price), 82_514_718);
    c.vaults.insert(pda::vault(&k.web), 0);
    c.slot = 230;
    c.chain_ts = T0 + 3_600;
}

/// One transaction: its signature, slot, block time, whether it failed, and its logs.
struct Tx {
    sig: &'static str,
    slot: u64,
    err: bool,
    logs: Vec<String>,
}

fn data<E: anchor_lang::Event>(e: &E) -> String {
    format!("Program data: {}", B64.encode(e.data()))
}

fn predicant_tx(sig: &'static str, slot: u64, events: Vec<String>) -> Tx {
    let me = PROGRAM_ID.to_string();
    let mut logs = vec![format!("Program {me} invoke [1]")];
    logs.extend(events);
    logs.push(format!("Program {me} success"));
    Tx { sig, slot, err: false, logs }
}

fn recorded(k: &Keys) -> Vec<Tx> {
    let placed = |m: Pubkey, batch_id: u64, index: u8, owner: Pubkey, side: u8, is_buy: bool, shares: u64, slot: u64| {
        data(&ev::OrderPlaced { market: m, batch: pda::batch(&m, batch_id), batch_id, index, owner, side, is_buy, shares, limit: if is_buy { shares } else { 1 }, close_slot: slot + 20 })
    };
    let claimed = |m: Pubkey, batch_id: u64, index: u8, owner: Pubkey, state: u8, side: u8, is_buy: bool, shares: u64, amount: u64, fee: u64| {
        data(&ev::OrderClaimed { market: m, batch_id, index, owner, state, side, is_buy, shares, filled_amount: amount, paid_out: if is_buy { 0 } else { amount - fee }, fee })
    };
    let cleared = |m: Pubkey, batch_id: u64, filled: u8, excluded: u8, yes: u64, no: u64, volume: u64, fees: u64| {
        data(&ev::BatchCleared {
            market: m,
            batch: pda::batch(&m, batch_id),
            batch_id,
            filled,
            excluded,
            net_yes: 0,
            net_no: 0,
            price_yes_e12: yes,
            price_no_e12: no,
            marginal_yes_e12: yes.max(1),
            volume,
            fees,
            keeper: k.keeper,
            keeper_reward: 10_000,
        })
    };
    let other = "TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA";
    let (p, w) = (k.price, k.web);
    vec![
        predicant_tx("s01", 100, vec![data(&ev::MarketCreated { market: p, event_id: [1; 32], creator: k.creator, close_ts: T0 + 2 * DAY, b: 100_000_000, subsidy: 69_314_718, initial_price_bps: 5_000 })]),
        predicant_tx("s02", 101, vec![data(&ev::MarketCreated { market: w, event_id: [2; 32], creator: k.creator, close_ts: T0 + DAY / 2, b: 100_000_000, subsidy: 69_314_718, initial_price_bps: 5_000 })]),
        predicant_tx("s03", 102, vec![data(&ev::MarketTagged { market: p, tags: vec!["crypto".into(), "sol".into()] })]),
        predicant_tx("s04", 110, vec![placed(p, 0, 0, k.alice, 1, true, 10_000_000, 110), placed(p, 0, 1, k.bob, 0, true, 5_000_000, 110)]),
        predicant_tx("s05", 130, vec![cleared(p, 0, 2, 0, 520_000_000_000, 480_000_000_000, 7_600_000, 152_000)]),
        predicant_tx("s06", 131, vec![claimed(p, 0, 0, k.alice, 1, 1, true, 10_000_000, 5_200_000, 99_840), claimed(p, 0, 1, k.bob, 1, 0, true, 5_000_000, 2_400_000, 49_920)]),
        // Failed transactions and other programs' events are not Predicant's.
        Tx { sig: "s07", slot: 132, err: true, logs: vec![] },
        Tx { sig: "s08", slot: 133, err: false, logs: vec![format!("Program {other} invoke [1]"), data(&ev::Redeemed { market: p, owner: k.bob, yes: 1, no: 1, paid: 999 }), format!("Program {other} success")] },
        predicant_tx("s09", 140, vec![data(&ev::SetsMinted { market: w, owner: k.alice, amount: 3_000_000, minted: true })]),
        // A batch where one order fills and one is left out.
        predicant_tx("s10", 150, vec![placed(w, 0, 0, k.alice, 0, false, 3_000_000, 150), placed(w, 0, 1, k.bob, 1, true, 50_000_000, 150)]),
        predicant_tx("s11", 171, vec![cleared(w, 0, 1, 1, 0, 450_000_000_000, 1_350_000, 26_730)]),
        predicant_tx("s12", 172, vec![claimed(w, 0, 0, k.alice, 1, 0, false, 3_000_000, 1_350_000, 26_730), claimed(w, 0, 1, k.bob, 2, 1, true, 50_000_000, 0, 0)]),
        predicant_tx(
            "s13",
            200,
            vec![
                data(&ev::Settled { market: w, outcome: outcome::YES, value: 1, settled_by: k.keeper, bounty_to: k.keeper, bounty: 250_000 }),
                data(&ev::WitnessPaid { market: w, address: [0x11; 20], result: 1, amount: 1_000_000 }),
            ],
        ),
        predicant_tx("s14", 210, vec![data(&ev::Redeemed { market: w, owner: k.alice, yes: 3_000_000, no: 0, paid: 3_000_000 })]),
        predicant_tx("s15", 220, vec![placed(p, 1, 0, k.alice, 1, false, 4_000_000, 220)]),
    ]
}

fn block_time(slot: u64) -> i64 {
    T0 + (slot as i64 - 100) * 2
}

/// Point the mock RPC at the first `n` transactions of the run.
fn serve(rpc: &MockRpc, txs: &[Tx], n: usize) {
    let list: Vec<Value> = txs[..n].iter().rev().map(|t| json!({"signature": t.sig, "slot": t.slot, "err": if t.err { json!({"InstructionError": [0, "Custom"]}) } else { Value::Null }, "blockTime": block_time(t.slot)})).collect();
    rpc.set("getSignaturesForAddress", json!(list));
    for t in txs {
        rpc.set(
            &format!("getTransaction:{}", t.sig),
            json!({"slot": t.slot, "blockTime": block_time(t.slot), "meta": {"err": if t.err { json!({"InstructionError": [0, "Custom"]}) } else { Value::Null }, "logMessages": t.logs}}),
        );
    }
}

async fn fresh(rpc: &MockRpc) -> Shared {
    let cfg = Config { cluster: "devnet".into(), collateral_mint: Some(keys().usdc), x402_pay_to: None, x402_price: 0, known: Default::default(), test_keys: Default::default() };
    let st: Shared = std::sync::Arc::new(AppState::new(cfg, predicant_sdk::rpc::Rpc::new(&rpc.url), None, 64, None, None));
    accounts(&mut *st.cache.write().await, &keys());
    st
}

/// Everything the indexer keeps from events, in a stable order.
async fn digest(st: &Shared) -> Value {
    let c = st.cache.read().await;
    let events: Vec<Value> = c.events.iter().map(|e| json!({"slot": e.slot, "ts": e.ts, "signature": e.signature, "event": format!("{:?}", e.event)})).collect();
    let trades: Vec<Value> = c.trades.rows().iter().map(|t| crate::trades::row(t, &c)).collect();
    let fills: BTreeMap<&String, Value> = c.fills.iter().map(|(k, v)| {
        let mut v: Vec<Value> = v.iter().map(|f| serde_json::to_value(f).unwrap()).collect();
        v.sort_by_key(|f| (f["batch_id"].as_u64(), f["index"].as_u64()));
        (k, json!(v))
    }).collect();
    let history: BTreeMap<&String, Value> = c.history.iter().map(|(k, v)| (k, serde_json::to_value(v).unwrap())).collect();
    let tags: BTreeMap<String, &Vec<String>> = c.tags.iter().map(|(k, v)| (k.to_string(), v)).collect();
    let recent: BTreeMap<&String, &u64> = c.recent_signatures.iter().collect();
    json!({
        "events": events,
        "trades": trades,
        "fills": fills,
        "history": history,
        "tags": tags,
        "last_signature": c.last_signature,
        "recent_signatures": recent,
    })
}

// ---------------------------------------------------------------- snapshots

fn snapshot_dir() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("snapshots")
}

/// Compare `got` with snapshots/<name>.json, or write it with UPDATE_SNAPSHOTS=1.
fn check_snapshot(name: &str, got: &Value) {
    let path = snapshot_dir().join(format!("{name}.json"));
    let text = format!("{}\n", serde_json::to_string_pretty(got).unwrap());
    if std::env::var_os("UPDATE_SNAPSHOTS").is_some() {
        std::fs::create_dir_all(snapshot_dir()).unwrap();
        std::fs::write(&path, text).unwrap();
        return;
    }
    let want = std::fs::read_to_string(&path).unwrap_or_else(|_| panic!("{} is missing: run UPDATE_SNAPSHOTS=1 cargo test -p predicant-gateway contract", path.display()));
    if want != text {
        let line = want.lines().zip(text.lines()).position(|(a, b)| a != b).map(|i| i + 1).unwrap_or(want.lines().count().min(text.lines().count()) + 1);
        let shown = text.lines().nth(line - 1).unwrap_or("");
        panic!("{name}.json differs from the gateway's output at line {line} (now: {shown:?}). If the change is deliberate: UPDATE_SNAPSHOTS=1 cargo test -p predicant-gateway contract, then review the diff.");
    }
}

#[tokio::test]
async fn replaying_the_recorded_run_gives_the_recorded_state_idempotently_and_incrementally() {
    let k = keys();
    let txs = recorded(&k);
    let rpc = MockRpc::start(&[]).await;
    serve(&rpc, &txs, txs.len());

    // From scratch, in one pass (what `predicant-gateway reindex` and a restart do).
    let scratch = fresh(&rpc).await;
    let n = crate::indexer::ingest_transactions(&scratch, true).await.unwrap();
    let once = digest(&scratch).await;
    assert_eq!(n, 18, "Predicant events in the run (the failed transaction and the forged event don't count)");
    check_snapshot("replay_state", &once);

    // Again: nothing is added or changed.
    crate::indexer::ingest_transactions(&scratch, true).await.unwrap();
    assert_eq!(digest(&scratch).await, once, "a second full replay changed the state");
    assert_eq!(crate::indexer::ingest_transactions(&scratch, false).await.unwrap(), 0, "an incremental pass with nothing new read events");
    assert_eq!(digest(&scratch).await, once);

    // In two passes, live (the second as the indexer's loop runs it): the same state.
    let rpc2 = MockRpc::start(&[]).await;
    serve(&rpc2, &txs, 6);
    let live = fresh(&rpc2).await;
    crate::indexer::ingest_transactions(&live, true).await.unwrap();
    serve(&rpc2, &txs, txs.len());
    crate::indexer::ingest_transactions(&live, false).await.unwrap();
    assert_eq!(digest(&live).await, once, "incremental indexing differs from indexing from scratch");
}

async fn body(r: crate::api::R) -> Value {
    match r {
        Ok(axum::Json(v)) => v,
        Err(e) => panic!("handler failed: {:?}", axum::response::IntoResponse::into_response(e).status()),
    }
}

#[tokio::test]
async fn read_endpoints_match_their_snapshots() {
    let k = keys();
    let txs = recorded(&k);
    let rpc = MockRpc::start(&[]).await;
    serve(&rpc, &txs, txs.len());
    // Each fresh cache gets new HashMap seeds, so several rounds catch output that
    // depends on map order (it would otherwise fail only now and then).
    for _ in 0..6 {
        let st = fresh(&rpc).await;
        crate::indexer::ingest_transactions(&st, true).await.unwrap();
        let s = || State(st.clone());

        check_snapshot("markets", &body(crate::api::list_markets(s(), Query(serde_json::from_value(json!({})).unwrap())).await).await);
        check_snapshot("market_price", &body(crate::api::get_market(s(), Path(k.price.to_string())).await).await);
        check_snapshot("market_web", &body(crate::api::get_market(s(), Path(k.web.to_string())).await).await);
        check_snapshot("market_history", &body(crate::api::history(s(), Path(k.price.to_string())).await).await);
        check_snapshot("trades", &body(crate::trades::list(s(), Query(serde_json::from_value(json!({})).unwrap())).await).await);
        check_snapshot("pnl", &body(crate::api::pnl(s(), Path(k.alice.to_string())).await).await);
        check_snapshot("totals", &body(crate::ledger::totals(s()).await).await);
        check_snapshot("history", &body(crate::history::get(s(), Path(k.alice.to_string())).await).await);
        check_snapshot("badges", &body(crate::badges::get(s(), Path(k.alice.to_string())).await).await);
        check_snapshot("stats", &body(crate::stats::stats(s()).await).await);
    }
}

#[test]
fn the_faucet_log_matches_its_snapshot() {
    use crate::faucet_log::{answer, Claim, FaucetWallet, Filter, Log, Reason};
    let k = keys();
    let now = T0 + 2 * DAY;
    let log = Log::default();
    let claim = |ts: i64, wallet: Pubkey, sol: u64, sig: &str| Claim { ts, wallet, pusdc: 100_000_000, sol_lamports: sol, signatures: vec![sig.to_string()], ours: false };
    log.push_claim(claim(now - 3 * DAY, k.alice, 30_000_000, "5aliceFirstClaim"));
    log.push_claim(claim(now - 5_000, k.alice, 0, "5aliceAgain"));
    log.push_claim(claim(now - 600, k.bob, 30_000_000, "5bobFirstClaim"));
    log.push_refusal(now - 900, Reason::WalletLimit);
    log.push_refusal(now - 890, Reason::WalletLimit);
    log.push_refusal(now - 4 * DAY, Reason::HourlyLimit);
    // Bob is one of our test wallets.
    let known = crate::stats::KnownKeys::of(&[&k.bob.to_string()]);
    let wallet = FaucetWallet {
        address: k.creator.to_string(),
        lamports: Some(2_400_000_000),
        low_lamports: 500_000_000,
        runway: crate::snapshots::Runway { burn_lamports_per_day: Some(90_000_000.0), days_left: Some(26.7), measured_secs: 86_400, topped_up_lamports: 0 },
    };
    let f = Filter::parse(&Default::default(), now).unwrap();
    check_snapshot("faucet_log", &answer(&log, &known, &f, now, true, false, now - 7_200, Some(wallet)));
}

/// `GET /v1/markets/{address}/verify` (and `verify_market`, `predicant verify --json`) for a web
/// market read from a mock chain: the shared verification JSON, field for field.
#[tokio::test]
async fn the_verify_answer_matches_its_snapshot() {
    let (rpc, k) = crate::verify::tests::chain(PROGRAM_ID).await;
    let st = crate::verify::tests::state(&rpc);
    let mut v = crate::verify::report(&st, &k.to_string(), false).await.unwrap_or_else(|e| panic!("{}", e.message()));
    // The one field that depends on when it ran.
    v["checked_at"] = json!(0);
    check_snapshot("market_verify", &v);
}
