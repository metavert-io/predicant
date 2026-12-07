//! The keeper and market-maker bots against the compiled program.
//!
//! Each test runs the real `predicant` binary (`keeper`, `mm`) as its own
//! process against a JSON-RPC endpoint served here from a LiteSVM chain (the
//! SDK's test harness), moves the chain's clock and slots between passes, and
//! checks what changed on chain. The bot's environment is cleared and every
//! witness it would ask is pointed at a local server, so nothing here reaches
//! devnet, a gateway or the network.
//!
//! Needs `anchor build` (target/deploy/predicant.so), like the SDK's LiteSVM suites.

#[path = "../../predicant-sdk/tests/common/mod.rs"]
mod common;

use std::collections::HashMap;
use std::io::{BufRead, BufReader};
use std::process::{Child, Command, Stdio};
use std::str::FromStr;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anchor_lang::prelude::Pubkey;
use axum::extract::State;
use axum::routing::post;
use axum::{Json, Router};
use base64::Engine;
use common::*;
use k256::ecdsa::SigningKey;
use predicant_sdk::ix::{self, MarketKeys};
use predicant_sdk::witness::{address_of, registration_proof};
use predicant_sdk::{batch_status, order_state, outcome, pda, side, status, Cmp, EventSpec, MarketParams, PriceTest, Rule, TOKEN_2022_PROGRAM, TOKEN_PROGRAM};
use serde_json::{json, Value};
use solana_account::{Account, ReadableAccount};
use solana_keypair::Keypair;
use solana_message::compiled_instruction::CompiledInstruction;
use solana_message::{Message, MessageHeader, VersionedMessage};
use solana_signature::Signature;
use solana_signer::Signer;
use solana_transaction::versioned::VersionedTransaction;

/// Chain time for these tests: far in the future, so the market maker's own
/// clock (it skips markets long past close by the machine's time) never
/// disagrees with the chain's.
const T0: i64 = 3_000_000_000;
const E8: i64 = 100_000_000;
/// Predicant's devnet test dollar: one of the dollar stablecoins the keeper
/// values its rewards in (any other collateral is worth nothing to it).
const PUSDC: &str = "RD11Y2hL8rJNQVz4FcY7vcvJu2WPQQ4Q7hiJixJHKcv";

// ---------------------------------------------------------------- the chain behind a JSON-RPC endpoint

struct Chain {
    h: H,
    /// Every transaction sent through the endpoint: signature → error, if it failed.
    statuses: HashMap<String, Option<String>>,
    /// Fee payer and success of each transaction sent through the endpoint, in order.
    sent: Vec<(Pubkey, bool)>,
}

type Shared = Arc<Mutex<Chain>>;

fn lock(c: &Shared) -> std::sync::MutexGuard<'_, Chain> {
    c.lock().unwrap_or_else(|e| e.into_inner())
}

fn account_json(lamports: u64, owner: &Pubkey, data: &[u8], executable: bool) -> Value {
    json!({
        "lamports": lamports,
        "owner": owner.to_string(),
        "data": [base64::engine::general_purpose::STANDARD.encode(data), "base64"],
        "executable": executable,
        "rentEpoch": 0,
        "space": data.len(),
    })
}

fn maybe_account(h: &H, key: &Pubkey) -> Value {
    match h.svm.get_account(key) {
        Some(a) if a.lamports > 0 || !a.data.is_empty() => account_json(a.lamports, &a.owner, &a.data, a.executable),
        _ => Value::Null,
    }
}

fn short_vec(b: &[u8], i: &mut usize) -> usize {
    let (mut n, mut shift) = (0usize, 0);
    loop {
        let x = b[*i];
        *i += 1;
        n |= ((x & 0x7f) as usize) << shift;
        if x & 0x80 == 0 {
            return n;
        }
        shift += 7;
    }
}

/// A legacy wire transaction (all the bots send) as LiteSVM takes it.
fn parse_wire(w: &[u8]) -> VersionedTransaction {
    let mut i = 0;
    let n = short_vec(w, &mut i);
    let mut signatures = Vec::with_capacity(n);
    for _ in 0..n {
        signatures.push(Signature::from(<[u8; 64]>::try_from(&w[i..i + 64]).unwrap()));
        i += 64;
    }
    assert_eq!(w[i] & 0x80, 0, "the bots send legacy transactions");
    let header = MessageHeader { num_required_signatures: w[i], num_readonly_signed_accounts: w[i + 1], num_readonly_unsigned_accounts: w[i + 2] };
    i += 3;
    let mut account_keys = vec![];
    for _ in 0..short_vec(w, &mut i) {
        account_keys.push(Pubkey::new_from_array(w[i..i + 32].try_into().unwrap()));
        i += 32;
    }
    let recent_blockhash = solana_hash::Hash::new_from_array(w[i..i + 32].try_into().unwrap());
    i += 32;
    let mut instructions = vec![];
    for _ in 0..short_vec(w, &mut i) {
        let program_id_index = w[i];
        i += 1;
        let na = short_vec(w, &mut i);
        let accounts = w[i..i + na].to_vec();
        i += na;
        let nd = short_vec(w, &mut i);
        let data = w[i..i + nd].to_vec();
        i += nd;
        instructions.push(CompiledInstruction { program_id_index, accounts, data });
    }
    VersionedTransaction { signatures, message: VersionedMessage::Legacy(Message { header, account_keys, recent_blockhash, instructions }) }
}

fn memcmp_matches(filters: &[Value], data: &[u8]) -> bool {
    filters.iter().all(|f| {
        if let Some(n) = f.get("dataSize").and_then(Value::as_u64) {
            return data.len() as u64 == n;
        }
        let Some(m) = f.get("memcmp") else { return true };
        let offset = m["offset"].as_u64().unwrap_or(0) as usize;
        let bytes = bs58::decode(m["bytes"].as_str().unwrap_or_default()).into_vec().unwrap_or_default();
        data.len() >= offset + bytes.len() && data[offset..offset + bytes.len()] == bytes[..]
    })
}

/// The JSON-RPC methods the bots use, answered from the chain.
fn answer(c: &mut Chain, method: &str, params: &Value) -> Result<Value, (i64, String, Vec<String>)> {
    let h = &mut c.h;
    let slot = h.slot();
    let ctx = json!({"slot": slot});
    let key = |v: &Value| Pubkey::from_str(v.as_str().unwrap_or_default()).unwrap_or_default();
    Ok(match method {
        "getHealth" => json!("ok"),
        "getSlot" | "getBlockHeight" => json!(slot),
        "getLatestBlockhash" => json!({"context": ctx, "value": {"blockhash": h.svm.latest_blockhash().to_string(), "lastValidBlockHeight": slot + 150}}),
        "getMinimumBalanceForRentExemption" => json!(h.svm.minimum_balance_for_rent_exemption(params[0].as_u64().unwrap_or(0) as usize)),
        "getBalance" => json!({"context": ctx, "value": h.svm.get_balance(&key(&params[0])).unwrap_or(0)}),
        "getAccountInfo" => json!({"context": ctx, "value": maybe_account(h, &key(&params[0]))}),
        "getMultipleAccounts" => {
            let keys = params[0].as_array().cloned().unwrap_or_default();
            json!({"context": ctx, "value": keys.iter().map(|k| maybe_account(h, &key(k))).collect::<Vec<_>>()})
        }
        // Not every endpoint has the paginated scan: this one doesn't, so the bots use the classic one.
        "getProgramAccountsV2" => return Err((-32601, "Method not found".into(), vec![])),
        "getProgramAccounts" => {
            let program = key(&params[0]);
            let filters = params[1]["filters"].as_array().cloned().unwrap_or_default();
            let mut out = vec![];
            for (k, a) in h.svm.accounts_db().inner.iter() {
                if *a.owner() == program && a.lamports() > 0 && memcmp_matches(&filters, a.data()) {
                    out.push(json!({"pubkey": k.to_string(), "account": account_json(a.lamports(), a.owner(), a.data(), a.executable())}));
                }
            }
            json!(out)
        }
        "sendTransaction" => {
            let wire = base64::engine::general_purpose::STANDARD.decode(params[0].as_str().unwrap_or_default()).map_err(|e| (-32602, e.to_string(), vec![]))?;
            let tx = parse_wire(&wire);
            let sig = tx.signatures[0].to_string();
            let payer = tx.message.static_account_keys()[0];
            match h.svm.send_transaction(tx) {
                Ok(_) => {
                    c.statuses.insert(sig.clone(), None);
                    c.sent.push((payer, true));
                    json!(sig)
                }
                Err(e) => {
                    // As a real node's preflight answers: the failure and the program's logs.
                    c.sent.push((payer, false));
                    return Err((-32002, format!("Transaction simulation failed: {:?}", e.err), e.meta.logs));
                }
            }
        }
        "getSignatureStatuses" => {
            let sigs = params[0].as_array().cloned().unwrap_or_default();
            let value: Vec<Value> = sigs
                .iter()
                .map(|s| match c.statuses.get(s.as_str().unwrap_or_default()) {
                    Some(err) => json!({"slot": slot, "confirmations": null, "err": err, "confirmationStatus": "confirmed"}),
                    None => Value::Null,
                })
                .collect();
            json!({"context": ctx, "value": value})
        }
        _ => return Err((-32601, format!("Method not found: {method}"), vec![])),
    })
}

async fn rpc(State(chain): State<Shared>, Json(body): Json<Value>) -> Json<Value> {
    let id = body["id"].clone();
    let method = body["method"].as_str().unwrap_or_default().to_string();
    let params = body.get("params").cloned().unwrap_or(json!([]));
    let r = answer(&mut lock(&chain), &method, &params);
    Json(match r {
        Ok(result) => json!({"jsonrpc": "2.0", "id": id, "result": result}),
        Err((code, message, logs)) => json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message, "data": {"logs": logs}}}),
    })
}

/// A witness that takes every request and never answers.
async fn hang(State(asked): State<Arc<AtomicUsize>>) -> &'static str {
    asked.fetch_add(1, Ordering::SeqCst);
    tokio::time::sleep(Duration::from_secs(3_600)).await;
    "too late"
}

struct Rig {
    chain: Shared,
    url: String,
    dir: std::path::PathBuf,
    rt: tokio::runtime::Runtime,
}

impl Rig {
    fn new() -> Rig {
        let mut h = H::new();
        h.set_time(T0);
        use_pusdc(&mut h);
        let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
        let chain: Shared = Arc::new(Mutex::new(Chain { h, statuses: HashMap::new(), sent: vec![] }));
        let listener = rt.block_on(tokio::net::TcpListener::bind("127.0.0.1:0")).unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let app = Router::new().route("/", post(rpc)).with_state(chain.clone());
        rt.spawn(async move { axum::serve(listener, app).await.unwrap() });
        static N: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!("predicant-bots-{}-{}", std::process::id(), N.fetch_add(1, Ordering::SeqCst)));
        std::fs::create_dir_all(&dir).unwrap();
        Rig { chain, url, dir, rt }
    }

    fn with<T>(&self, f: impl FnOnce(&mut H) -> T) -> T {
        f(&mut lock(&self.chain).h)
    }

    /// Transactions `who` sent through the endpoint that succeeded.
    fn sent_by(&self, who: &Pubkey) -> usize {
        lock(&self.chain).sent.iter().filter(|(p, ok)| p == who && *ok).count()
    }

    fn failed(&self) -> usize {
        lock(&self.chain).sent.iter().filter(|(_, ok)| !ok).count()
    }

    /// A local witness endpoint that never answers, and how many times it was asked.
    fn hanging_witness(&self) -> (String, Arc<AtomicUsize>) {
        let asked = Arc::new(AtomicUsize::new(0));
        let listener = self.rt.block_on(tokio::net::TcpListener::bind("127.0.0.1:0")).unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let app = Router::new().route("/attest", post(hang)).with_state(asked.clone());
        self.rt.spawn(async move { axum::serve(listener, app).await.unwrap() });
        (url, asked)
    }

    fn command(&self, signer: &Keypair, args: &[&str]) -> Command {
        let file = self.dir.join(format!("{}.json", signer.pubkey()));
        std::fs::write(&file, serde_json::to_string(&signer.to_bytes().to_vec()).unwrap()).unwrap();
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_predicant"));
        // Nothing from this machine's environment: no real RPC, fallback, gateway, Hermes or health files.
        cmd.env_clear()
            .env("PREDICANT_HERMES_URL", "http://127.0.0.1:9")
            .args(["--rpc", &self.url, "--keypair", file.to_str().unwrap(), "--gateway", "http://127.0.0.1:9"])
            .args(args);
        cmd
    }

    /// Run a bot command to completion; returns what it printed (stdout, then stderr).
    fn run(&self, signer: &Keypair, args: &[&str]) -> String {
        let out = self.command(signer, args).output().unwrap();
        let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        assert!(out.status.success(), "predicant {args:?} failed:\n{text}");
        text
    }

    /// One keeper pass (`keeper --once`) with these extra flags.
    fn keeper(&self, keeper: &Keypair, flags: &[&str]) -> String {
        self.keeper_env(keeper, flags, &[])
    }

    /// `keeper` with these environment variables set.
    fn keeper_env(&self, keeper: &Keypair, flags: &[&str], env: &[(&str, &str)]) -> String {
        let mut args = vec!["keeper", "--once", "--idle-ms", "0"];
        args.extend_from_slice(flags);
        let mut cmd = self.command(keeper, &args);
        cmd.envs(env.iter().copied());
        let out = cmd.output().unwrap();
        let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        assert!(out.status.success(), "predicant {args:?} failed:\n{text}");
        text
    }

    /// A local Hermes answering `/v2/updates/price/{t}` from `answers` (404
    /// otherwise), and each request it got: (t, Authorization header).
    fn hermes(&self, answers: HashMap<i64, Value>) -> (String, Asked) {
        let asked: Asked = Default::default();
        let state = (asked.clone(), Arc::new(answers));
        let listener = self.rt.block_on(tokio::net::TcpListener::bind("127.0.0.1:0")).unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let app = Router::new().route("/v2/updates/price/{t}", axum::routing::get(hermes_route)).with_state(state);
        self.rt.spawn(async move { axum::serve(listener, app).await.unwrap() });
        (url, asked)
    }
}

/// Requests a local Hermes got: (moment, Authorization header).
type Asked = Arc<Mutex<Vec<(i64, Option<String>)>>>;
type HermesState = (Asked, Arc<HashMap<i64, Value>>);

async fn hermes_route(
    State((asked, answers)): State<HermesState>,
    axum::extract::Path(t): axum::extract::Path<i64>,
    headers: axum::http::HeaderMap,
) -> axum::response::Response {
    use axum::response::IntoResponse;
    let auth = headers.get("authorization").and_then(|v| v.to_str().ok()).map(String::from);
    asked.lock().unwrap().push((t, auth));
    match answers.get(&t) {
        Some(v) => Json(v.clone()).into_response(),
        None => (axum::http::StatusCode::NOT_FOUND, "no update").into_response(),
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// Replace the harness's collateral with a mint at pUSDC's address, so the
/// keeper values rewards in it (at the SOL price the harness keeps fresh).
fn use_pusdc(h: &mut H) {
    let mint = Pubkey::from_str(PUSDC).unwrap();
    let mut data = vec![0u8; 82];
    data[0..4].copy_from_slice(&1u32.to_le_bytes());
    data[4..36].copy_from_slice(h.mint_authority.pubkey().as_ref());
    data[44] = 6; // decimals
    data[45] = 1; // initialized
    let lamports = h.svm.minimum_balance_for_rent_exemption(82);
    h.svm.set_account(mint, Account { lamports, data, owner: TOKEN_PROGRAM, executable: false, rent_epoch: 0 }).unwrap();
    h.usdc = mint;
}

// ---------------------------------------------------------------- markets

/// "SOL/USD at or above $level at close": with SOL at $150 (the harness's
/// price) and $80 here, fair value is near certain YES.
fn price_spec(close_ts: i64, level_usd: i64) -> EventSpec {
    EventSpec { version: 1, rule: sol_price_rule(PriceTest::Level { cmp: Cmp::Gte, level: level_usd * E8 }), close_ts }
}

fn price_params() -> MarketParams {
    MarketParams {
        b: 100 * USDC,
        initial_price_bps: 5000,
        fee_bps: 100,
        batch_slots: 5,
        challenge_slots: predicant::instructions::create_market::MIN_PRICE_CHALLENGE_SLOTS,
        keeper_bounty: 2 * USDC,
        max_vault: 0,
        witness_fee: 0,
        clear_reward: 0,
        clear_reserve: 0,
        order_fee: USDC / 100,
    }
}

fn price_market(h: &mut H, creator: &Keypair, close: i64) -> MarketKeys {
    h.open_market(creator, &price_spec(close, 80), &price_params(), SOL_USD_E8)
}

fn buy(h: &mut H, k: &MarketKeys, who: &Keypair, batch: u64, sd: u8, shares: u64, limit: u64) {
    h.ok(&[ix::place_order(k, &who.pubkey(), batch, sd, true, shares, limit)], who, &[]);
}

fn order_states(h: &H, k: &MarketKeys, batch: u64) -> Vec<u8> {
    h.batch(&k.market, batch).orders.iter().map(|o| o.state).collect()
}

fn count(states: &[u8], state: u8) -> usize {
    states.iter().filter(|s| **s == state).count()
}

// ---------------------------------------------------------------- keeper

#[test]
fn keeper_clears_when_due_delivers_only_when_sponsored_and_settles_a_price_market() {
    let rig = Rig::new();
    let (creator, alice, bob, keeper) = rig.with(|h| (h.user(1_000 * USDC), h.user(500 * USDC), h.user(500 * USDC), h.user(0)));
    let close = T0 + 3_600;
    let k = rig.with(|h| {
        let k = price_market(h, &creator, close);
        buy(h, &k, &alice, 0, side::YES, 50 * USDC, 40 * USDC);
        buy(h, &k, &bob, 0, side::NO, 20 * USDC, 15 * USDC);
        k
    });
    let sponsor = creator.pubkey().to_string();

    // The batch is still collecting orders: nothing to do yet.
    rig.keeper(&keeper, &[]);
    assert_eq!(rig.sent_by(&keeper.pubkey()), 0);
    assert_eq!(rig.with(|h| h.batch(&k.market, 0).status), batch_status::OPEN);

    // Its window has passed: clearing pays the keeper a share of the fees, so it clears.
    rig.with(|h| h.warp(6));
    rig.keeper(&keeper, &[]);
    assert_eq!(rig.with(|h| h.batch(&k.market, 0).status), batch_status::CLEARED);
    assert_eq!(rig.sent_by(&keeper.pubkey()), 1);
    let fee_share = rig.with(|h| h.usdc_of(&keeper.pubkey()));
    assert!(fee_share > 0, "the clearer earns its share of the trading fees");

    // Delivering pays nothing and would create the traders' accounts: a keeper
    // that doesn't sponsor this market leaves it to others.
    rig.keeper(&keeper, &[]);
    assert_eq!(rig.sent_by(&keeper.pubkey()), 1);
    assert_eq!(count(&rig.with(|h| order_states(h, &k, 0)), order_state::FILLED), 2);

    // Sponsoring the creator's markets, it delivers both fills, then closes the emptied batch.
    rig.keeper(&keeper, &["--sponsor", &sponsor]);
    rig.with(|h| {
        assert_eq!(count(&order_states(h, &k, 0), order_state::CLAIMED), 2);
        assert_eq!(h.token_balance(&pda::outcome_ata(&alice.pubkey(), &k.yes_mint)), 50 * USDC);
        assert_eq!(h.token_balance(&pda::outcome_ata(&bob.pubkey(), &k.no_mint)), 20 * USDC);
    });
    rig.keeper(&keeper, &["--sponsor", &sponsor]);
    assert!(rig.with(|h| h.svm.get_account(&pda::batch(&k.market, 0)).is_none_or(|a| a.lamports == 0)), "batch closed");

    // Settlement pays the bounty: the keeper posts the three readings as each
    // comes due (close, +30 s, +60 s), then settles on their median. (Each is
    // the feed's first update at or after its time, which the update itself
    // shows, so no challenge window holds them up.)
    for (at, posted) in [(close, 1), (close + 30, 2), (close + 60, 3)] {
        rig.with(|h| h.set_time(at));
        rig.keeper(&keeper, &[]);
        let rd = rig.with(|h| h.svm.get_account(&pda::price_readings(&k.market)).and_then(|a| predicant_sdk::decode_price_readings(&a.data)));
        let rd = rd.expect("readings posted");
        assert_eq!(rd.anchors.iter().filter(|a| a.posted).count(), posted, "at close + {} s", at - close);
    }
    assert_eq!(rig.with(|h| h.market(&k.market).status), status::OBSERVED);
    rig.keeper(&keeper, &[]);
    rig.with(|h| {
        let m = h.market(&k.market);
        assert_eq!(m.status, status::SETTLED);
        assert_eq!(m.outcome, outcome::YES, "$150 ≥ $80");
        assert_eq!(h.usdc_of(&keeper.pubkey()) - fee_share, 2 * USDC, "the bounty, for posting the median reading");
    });
    assert_eq!(rig.failed(), 0, "the keeper never sent a transaction that failed");
}

#[test]
fn keeper_spending_stops_at_each_of_its_caps() {
    let rig = Rig::new();
    let (creator, keeper) = rig.with(|h| (h.user(1_000 * USDC), h.user(0)));
    let traders: Vec<Keypair> = (0..5).map(|_| rig.with(|h| h.user(100 * USDC))).collect();
    let k = rig.with(|h| {
        let k = price_market(h, &creator, T0 + 3_600);
        for (i, t) in traders.iter().enumerate() {
            // The first two already have their YES token accounts: delivering to them costs only the fee.
            if i < 2 {
                h.ok(&[ix::create_ata_idempotent(&t.pubkey(), &t.pubkey(), &k.yes_mint, &TOKEN_2022_PROGRAM)], t, &[]);
            }
            buy(h, &k, t, 0, side::YES, 5 * USDC, 5 * USDC);
        }
        h.warp(6);
        k
    });
    let sponsor = creator.pubkey().to_string();
    let claimed = || count(&rig.with(|h| order_states(h, &k, 0)), order_state::CLAIMED);
    let sponsored = |extra: &[&str]| {
        let mut f = vec!["--sponsor", sponsor.as_str()];
        f.extend_from_slice(extra);
        rig.keeper(&keeper, &f)
    };

    // No allowance for other people's accounts: it clears (only the fee) and, in the
    // same pass, delivers only to the two whose accounts exist.
    let out = sponsored(&["--max-rent-sol-per-hour", "0"]);
    assert_eq!(rig.with(|h| h.batch(&k.market, 0).status), batch_status::CLEARED);
    assert_eq!(count(&rig.with(|h| order_states(h, &k, 0)), order_state::FILLED), 3);
    assert_eq!(claimed(), 2);
    assert!(out.contains("SOL budget used up"), "{out}");
    // Another pass changes nothing.
    sponsored(&["--max-rent-sol-per-hour", "0"]);
    assert_eq!(claimed(), 2);

    // One delivery that creates an account costs the fee and ~0.002 SOL of rent:
    // 0.003 SOL a pass, or an hour, pays for one.
    sponsored(&["--max-sol-per-pass", "0.003"]);
    assert_eq!(claimed(), 3, "per pass");
    sponsored(&["--max-sol-per-hour", "0.003"]);
    assert_eq!(claimed(), 4, "per hour");
    sponsored(&[]);
    assert_eq!(claimed(), 5);
    assert_eq!(rig.sent_by(&keeper.pubkey()), 6, "one clear and five deliveries, nothing more");
    assert_eq!(rig.failed(), 0);
}

#[test]
fn keeper_clears_a_markets_queued_batches_and_delivers_them_in_one_pass() {
    let rig = Rig::new();
    let (creator, keeper) = rig.with(|h| (h.user(1_000 * USDC), h.user(0)));
    let traders: Vec<Keypair> = (0..3).map(|_| rig.with(|h| h.user(100 * USDC))).collect();
    // Three batches closed one after another while no keeper ran.
    let k = rig.with(|h| {
        let k = price_market(h, &creator, T0 + 3_600);
        for (id, t) in traders.iter().enumerate() {
            buy(h, &k, t, id as u64, side::YES, 5 * USDC, 5 * USDC);
            h.warp(6);
        }
        k
    });
    assert_eq!(rig.with(|h| h.market(&k.market).next_batch_id), 3);
    // One pass clears them in order, delivers each one's order as it's cleared and
    // closes the emptied batches.
    let out = rig.keeper(&keeper, &["--sponsor", &creator.pubkey().to_string()]);
    rig.with(|h| {
        assert_eq!(h.market(&k.market).next_to_clear, 3, "{out}");
        for (id, t) in traders.iter().enumerate() {
            assert_eq!(h.token_balance(&pda::outcome_ata(&t.pubkey(), &k.yes_mint)), 5 * USDC, "batch {id}: {out}");
            assert!(h.svm.get_account(&pda::batch(&k.market, id as u64)).is_none_or(|a| a.lamports == 0), "batch {id} closed: {out}");
        }
    });
    assert_eq!(rig.sent_by(&keeper.pubkey()), 9, "three clears, three deliveries, three closes: {out}");
    assert_eq!(rig.failed(), 0, "{out}");
}

/// A SOL/USD update in Hermes's format, rebuilt from a sponsored-feed update on
/// devnet (publish time 1796391375, previous update a second before): its VAA
/// from the encoded VAA's writes and its Merkle update from `update_price_feed`.
const SOL_UPDATE_B64: &str = "UE5BVQEAAAABJAEAAAABAwD7N47EFMPh/hdGghUUyIBE8lUO5knl4u6h69DcVchvjVcl47/0kVkDNQK1RUICAK7E3+NtTRi/+ejOgAby/I2GAAFQxXo11HXjEshjAvEvv2OhcaJ9CofQcwW7hHkrn8JLvG++erMnuBaJbeQ6EpgpW7N4n2zsa92ffbpVt600BHVXAQIkoxudseo2f8AQ4husNdeBv000K4XKumm5YTMbGdL9wgdaMUsqykuXvtPjq9PbWRRawi9mMrQcptL2wZ1kACEaAWsSwc8AAAAAABpQeXRobmV0UHl0aG5ldFB5dGhuZXRQeXRobmV0UHl0aAAAAAhddyQsAEFVV1YAAAAACF13JCwAAAAAGdxgMCUaCl/XGWc9nNggT728ErQBAFUA7w2Lb9os66QdoV1AldHaOSoNL47Qxse8D0z6yMKAtW0AAAABiHrMRQAAAAAAIdWp////+AAAAABrEsHPAAAAAGsSwc4AAAABiniUvAAAAAAALMa2DLaRa2omqpATMKlUP6spCXNBKSMYZLCryIieID2/W91VpizNzoQugpop4DUES8UmuMdqRsFwbNySB2m34r54oTmkueMYGa3wuXKRBogNnu9v9fogulBIg8FUx9ii6Wu/rvChht26ChK8IaoaB04aIpbPXW27AGfbNHpUe3rKntSXOfEgDLmE5Qa6uA8L4l6GdjEIxN+/t6QTlAbPGsncgVFFJLKN7XcrxJXSsa27N0dGbLWgopPjXI2E008GnRvDA4SGVtptoaTqpZQDNZPlk//9HOni8iz16x6AjEGg7cnBxZQrio2cQrTJCuXZUbG3Jw==";
const SOL_UPDATE_TIME: i64 = 1_796_391_375;
const SOL_UPDATE_PRICE: i64 = 6_584_716_357;

/// Pyth's receiver and Wormhole programs with the accounts they need, when
/// PREDICANT_PYTH_PROGRAMS names a folder holding them (see `load_pyth`). Without
/// it the keeper's posting can't land, and the test checks everything up to it.
fn pyth_programs() -> Option<std::path::PathBuf> {
    std::env::var_os("PREDICANT_PYTH_PROGRAMS").map(std::path::PathBuf::from).filter(|p| p.join("receiver.so").exists())
}

/// Load, from a folder made on devnet with
/// `solana program dump rec5EKMGg6MxZYaMdyBfgwp4d5rB9T1VQH5pJv5LtFJ receiver.so`,
/// `solana program dump HDwcJBJXjL9FpJ7UBsYBtaDjsBUhuLCUYoz3zr8SWWaQ wormhole.so`, and
/// `solana account <address> --output json-compact -o <file>` for the receiver's config
/// (config.json) and Wormhole guardian set 1 (guardian_set.json).
fn load_pyth(h: &mut H, dir: &std::path::Path) {
    use predicant_sdk::pyth_post::{guardian_set_pda, config_pda, RECEIVER_PROGRAM, WORMHOLE_PROGRAM};
    h.svm.add_program(RECEIVER_PROGRAM, &std::fs::read(dir.join("receiver.so")).unwrap()).unwrap();
    h.svm.add_program(WORMHOLE_PROGRAM, &std::fs::read(dir.join("wormhole.so")).unwrap()).unwrap();
    for (file, key) in [("config.json", config_pda()), ("guardian_set.json", guardian_set_pda(1))] {
        let v: Value = serde_json::from_slice(&std::fs::read(dir.join(file)).unwrap()).unwrap();
        let a = &v["account"];
        let data = base64::engine::general_purpose::STANDARD.decode(a["data"][0].as_str().unwrap()).unwrap();
        let owner = Pubkey::from_str(a["owner"].as_str().unwrap()).unwrap();
        h.svm.set_account(key, Account { lamports: a["lamports"].as_u64().unwrap(), data, owner, executable: false, rent_epoch: 0 }).unwrap();
    }
    // Every one of the receiver's 256 treasuries holds lamports on devnet and
    // mainnet (an empty one would cost its first payer the rent of an account).
    let rent = h.svm.minimum_balance_for_rent_exemption(0);
    for id in 0..=255u8 {
        let t = predicant_sdk::pyth_post::treasury_pda(id);
        h.svm.set_account(t, Account { lamports: rent, data: vec![], owner: anchor_lang::system_program::ID, executable: false, rent_epoch: 0 }).unwrap();
    }
}

#[test]
fn a_late_keeper_posts_the_missed_readings_from_hermes() {
    use predicant_sdk::pyth_post::{RECEIVER_PROGRAM, WORMHOLE_PROGRAM};
    let real = pyth_programs();
    let rig = Rig::new();
    // The market closes at the moment of the update the local Hermes holds.
    let close = SOL_UPDATE_TIME;
    let (creator, other, keeper) = rig.with(|h| {
        h.set_time(close - 3_600);
        (h.user(1_000 * USDC), h.user(0), h.user(0))
    });
    let k = rig.with(|h| price_market(h, &creator, close));
    if let Some(dir) = &real {
        rig.with(|h| load_pyth(h, dir));
    }
    let answer = json!({"binary": {"encoding": "base64", "data": [SOL_UPDATE_B64]}, "parsed": null});
    let (hermes, asked) = rig.hermes(HashMap::from([(close, answer)]));
    let flags = ["--hermes-url", hermes.as_str(), "--json"];
    let env = [("PYTH_API_KEY", "test-key")];
    let readings = |rig: &Rig| {
        rig.with(|h| h.svm.get_account(&pda::price_readings(&k.market)).and_then(|a| predicant_sdk::decode_price_readings(&a.data))).unwrap()
    };

    // Another keeper, on time, posts reading 0 from the live account: published
    // 2 s after close, after an update that was itself after close, so it's not
    // the first update and stays replaceable during its challenge window. The
    // live account was enough: nobody asks Hermes.
    rig.with(|h| h.set_time(close + 2));
    rig.keeper_env(&other, &flags, &env);
    assert!(asked.lock().unwrap().is_empty(), "the live account was enough");
    let a = readings(&rig).anchors[0];
    assert_eq!((a.posted, a.canonical, a.publish_time, a.by), (true, false, close + 2, other.pubkey()));

    // Then nobody ran for the rest of the window. 16 minutes after close the
    // live account has moved past it: our keeper asks Hermes for the first
    // update at or after each reading time (close, +30 s, +60 s), with its key.
    rig.with(|h| h.set_time(close + 960));
    let balance_before = rig.with(|h| h.svm.get_balance(&keeper.pubkey()).unwrap());
    let out = rig.keeper_env(&keeper, &flags, &env);
    let got = asked.lock().unwrap().clone();
    assert!(got.iter().all(|a| a.1.as_deref() == Some("Bearer test-key")), "{got:?}");
    assert_eq!(got[0].0, close);

    if real.is_none() {
        // Without Pyth's programs here the posting can't land: it was tried
        // (one failed transaction, nothing left open), then the other two
        // readings were asked for and Hermes had nothing.
        assert_eq!(got.iter().map(|a| a.0).collect::<Vec<_>>(), vec![close, close + 30, close + 60], "{out}");
        assert!(out.contains("failed"), "{out}");
        assert!(out.contains("needs the feed's update"), "{out}");
        assert_eq!(readings(&rig).anchors[0].by, other.pubkey(), "unchanged");
        assert_eq!(rig.failed(), 1);
        return;
    }

    // With them: Hermes's update (the first at or after close) replaced the
    // later one and is final at once. One posting a pass, so readings 1 and 2
    // wait for the next.
    assert_eq!(got.len(), 1, "{out}");
    let a = readings(&rig).anchors[0];
    assert_eq!((a.posted, a.canonical, a.publish_time, a.price, a.by), (true, true, close, SOL_UPDATE_PRICE, keeper.pubkey()), "{out}");
    assert_eq!(rig.failed(), 0, "{out}");
    // Both accounts it made were closed again: it paid only the fees (four
    // signatures in two transactions; the readings account already existed).
    let spent = balance_before - rig.with(|h| h.svm.get_balance(&keeper.pubkey()).unwrap());
    assert_eq!(spent, 4 * 5_000, "{out}");
    let line: Value = out.lines().find_map(|l| serde_json::from_str::<Value>(l).ok().filter(|v| v.get("price_update").is_some())).expect("posting reported");
    let pu = Pubkey::from_str(line["price_update"].as_str().unwrap()).unwrap();
    rig.with(|h| {
        assert!(h.svm.get_account(&pu).is_none_or(|a| a.lamports == 0), "price update closed");
        let left = h
            .svm
            .accounts_db()
            .inner
            .iter()
            .filter(|(_, a)| a.lamports() > 0)
            .filter(|(_, a)| (*a.owner() == WORMHOLE_PROGRAM && a.data().len() > 400) || (*a.owner() == RECEIVER_PROGRAM && a.data().get(8..40) == Some(keeper.pubkey().as_ref())))
            .count();
        assert_eq!(left, 0, "no encoded VAA or price update of the keeper's left");
    });

    // The next pass asks for the other two; Hermes has nothing, nothing is sent.
    rig.keeper_env(&keeper, &flags, &env);
    assert_eq!(asked.lock().unwrap().iter().map(|a| a.0).collect::<Vec<_>>(), vec![close, close + 30, close + 60]);
    assert_eq!(rig.sent_by(&keeper.pubkey()), 2);
}

#[test]
fn keeper_backs_off_slow_witnesses_without_holding_up_other_markets() {
    let rig = Rig::new();
    let (creator, trader, keeper) = rig.with(|h| (h.user(1_000 * USDC), h.user(100 * USDC), h.user(0)));
    let (witness_url, asked) = rig.hanging_witness();
    // A web market whose four witnesses all sit on a server that never answers.
    let (web, overrides) = rig.with(|h| {
        let mut addrs = vec![];
        for seed in 1..=4u8 {
            let key = SigningKey::from_slice(&[seed; 32]).unwrap();
            let addr = address_of(key.verifying_key());
            let operator = h.user(0);
            let proof = registration_proof(&key, &operator.pubkey());
            h.ok(&[ix::register_witness(&operator.pubkey(), addr, proof, &format!("Witness {seed}"), "https://w.example/attest", 500_000_000, 0)], &operator, &[]);
            addrs.push(addr);
        }
        let spec = EventSpec {
            version: 1,
            rule: Rule::WebProof {
                sources: vec![predicant_sdk::SourceSpec {
                    url: "https://example.org/result".into(),
                    check: predicant_sdk::WebCheck::TextContains { text: "Final".into(), marker: "Score".into(), visible: true, case_insensitive: false },
                }],
                sources_needed: 1,
                witnesses: addrs.clone(),
                threshold: 3,
                max_age_secs: 300,
                grace_secs: 3_600,
                mode: predicant_sdk::WebMode::BeforeDeadline,
                observe_after: 0,
            },
            close_ts: T0 + 86_400,
        };
        let p = MarketParams { b: 50 * USDC, fee_bps: 0, challenge_slots: 600, keeper_bounty: USDC, witness_fee: USDC / 2, ..price_params() };
        let usdc = h.usdc;
        let (m, ixs) = ix::create_and_open(&creator.pubkey(), &spec, &p, &usdc, &TOKEN_PROGRAM);
        h.ok(&ixs, &creator, &[]);
        let overrides: Vec<String> = addrs.iter().map(|a| format!("{}={witness_url}", predicant_sdk::witness::address_hex(a))).collect();
        (m, overrides)
    });
    // And a price market with a batch ready to clear.
    let price = rig.with(|h| {
        let k = price_market(h, &creator, T0 + 3_600);
        buy(h, &k, &trader, 0, side::YES, 5 * USDC, 5 * USDC);
        h.warp(6);
        k
    });

    let sponsor = creator.pubkey().to_string();
    let mut args = vec!["keeper", "--interval-ms", "200", "--idle-ms", "0", "--web-deadline-secs", "1", "--sponsor", &sponsor];
    for o in &overrides {
        args.extend(["--witness-url", o.as_str()]);
    }
    let mut child = rig.command(&keeper, &args).stdout(Stdio::null()).stderr(Stdio::piped()).spawn().unwrap();
    let lines = stderr_lines(&mut child);
    let web8 = &web.to_string()[..8];
    let seen = std::cell::RefCell::new(Vec::<String>::new());
    // The first wait is long: macOS checks a freshly built binary the first time it runs.
    let wait_for = |wait: i64| {
        let want = format!("{web8}  witnesses took longer than 1 s; trying again in {wait} s");
        let secs = if wait == 60 { 120 } else { 30 };
        let deadline = Instant::now() + Duration::from_secs(secs);
        loop {
            match lines.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
                Ok(l) if l.contains(&want) => return,
                Ok(l) => {
                    assert!(!l.contains("witnesses took longer"), "unexpected: {l}");
                    seen.borrow_mut().push(l);
                }
                Err(_) => panic!("no {want:?} within {secs} s; the keeper said:\n{}", seen.borrow().join("\n")),
            }
        }
    };
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        // First pass: the price market is worked on chain before anyone waits on a witness,
        // and the web market is cut off at its deadline and waits a minute.
        wait_for(60);
        assert_eq!(rig.with(|h| h.batch(&price.market, 0).status), batch_status::CLEARED);
        let first = asked.load(Ordering::SeqCst);
        assert!(first > 0);
        // Each time it times out again the wait doubles. (A market is asked at most
        // every 120 s of chain time anyway, so each step moves the clock past that.)
        rig.with(|h| h.set_time(h.now() + 130));
        wait_for(120);
        rig.with(|h| h.set_time(h.now() + 130));
        wait_for(240);
        let before = asked.load(Ordering::SeqCst);
        assert!(before > first);
        // 130 s on: its usual interval has passed, but its backoff (240 s) hasn't.
        rig.with(|h| h.set_time(h.now() + 130));
        std::thread::sleep(Duration::from_secs(3));
        assert_eq!(asked.load(Ordering::SeqCst), before, "a market in backoff isn't asked");
        while let Ok(l) = lines.try_recv() {
            assert!(!l.contains("witnesses took longer"), "unexpected: {l}");
        }
        // Once the wait is over it's tried again.
        rig.with(|h| h.set_time(h.now() + 120));
        wait_for(480);
        // Meanwhile the price market's fill was delivered (a sponsored market) and its batch closed.
        assert_eq!(rig.with(|h| h.token_balance(&pda::outcome_ata(&trader.pubkey(), &price.yes_mint))), 5 * USDC);
        assert!(rig.with(|h| h.svm.get_account(&pda::batch(&price.market, 0)).is_none_or(|a| a.lamports == 0)));
    }));
    let _ = child.kill();
    let _ = child.wait();
    if let Err(e) = result {
        std::panic::resume_unwind(e);
    }
    assert_eq!(rig.failed(), 0);
}

/// Witnesses that take three seconds to answer each request and then refuse it,
/// like busy real ones; every source URL asked is recorded.
async fn slow_witness(State(asked): State<Arc<Mutex<Vec<String>>>>, Json(req): Json<Value>) -> (axum::http::StatusCode, &'static str) {
    asked.lock().unwrap().push(req["url"].as_str().unwrap_or_default().to_string());
    tokio::time::sleep(Duration::from_secs(3)).await;
    (axum::http::StatusCode::SERVICE_UNAVAILABLE, "busy")
}

impl Rig {
    /// A local endpoint for slow, refusing witnesses, and the source URLs it was asked to read.
    fn slow_witnesses(&self) -> (String, Arc<Mutex<Vec<String>>>) {
        let asked: Arc<Mutex<Vec<String>>> = Default::default();
        let listener = self.rt.block_on(tokio::net::TcpListener::bind("127.0.0.1:0")).unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let app = Router::new().route("/attest", post(slow_witness)).with_state(asked.clone());
        self.rt.spawn(async move { axum::serve(listener, app).await.unwrap() });
        (url, asked)
    }
}

/// Four registered witnesses (seeds 1–4), as a web market lists them.
fn register_witnesses(h: &mut H) -> Vec<[u8; 20]> {
    let mut addrs = vec![];
    for seed in 1..=4u8 {
        let key = SigningKey::from_slice(&[seed; 32]).unwrap();
        let addr = address_of(key.verifying_key());
        if h.svm.get_account(&pda::witness(&addr)).is_none() {
            let operator = h.user(0);
            let proof = registration_proof(&key, &operator.pubkey());
            h.ok(&[ix::register_witness(&operator.pubkey(), addr, proof, &format!("Witness {seed}"), "https://w.example/attest", 500_000_000, 0)], &operator, &[]);
        }
        addrs.push(addr);
    }
    addrs
}

/// A web market reading `url`, closing at `close`, its readings counting from `observe_after`.
fn web_market(h: &mut H, creator: &Keypair, witnesses: &[[u8; 20]], url: &str, mode: predicant_sdk::WebMode, observe_after: i64, close: i64) -> MarketKeys {
    let spec = EventSpec {
        version: 1,
        rule: Rule::WebProof {
            sources: vec![predicant_sdk::SourceSpec {
                url: url.into(),
                check: predicant_sdk::WebCheck::TextContains { text: "Final".into(), marker: "Score".into(), visible: true, case_insensitive: false },
            }],
            sources_needed: 1,
            witnesses: witnesses.to_vec(),
            threshold: 3,
            max_age_secs: 300,
            grace_secs: 3_600,
            mode,
            observe_after,
        },
        close_ts: close,
    };
    let p = MarketParams { b: 10 * USDC, fee_bps: 0, challenge_slots: 600, keeper_bounty: USDC, witness_fee: USDC / 2, ..price_params() };
    let usdc = h.usdc;
    let (m, ixs) = ix::create_and_open(&creator.pubkey(), &spec, &p, &usdc, &TOKEN_PROGRAM);
    h.ok(&ixs, creator, &[]);
    MarketKeys::from_market(m, &h.market(&m))
}

/// Every order of batch `id` delivered (the batch closed, or all its orders claimed).
fn delivered(h: &H, k: &MarketKeys, id: u64) -> bool {
    match h.svm.get_account(&pda::batch(&k.market, id)) {
        Some(a) if a.lamports > 0 => predicant_sdk::decode_batch(&a.data).is_some_and(|b| b.orders.iter().all(|o| o.state == order_state::CLAIMED)),
        _ => true,
    }
}

#[test]
fn keeper_clears_every_closed_batch_promptly_among_150_markets_and_asks_only_useful_witnesses() {
    let rig = Rig::new();
    let (creator, keeper) = rig.with(|h| (h.user(20_000 * USDC), h.user(0)));
    let traders: Vec<Keypair> = (0..4).map(|_| rig.with(|h| h.user(2_000 * USDC))).collect();
    let (witness_url, asked) = rig.slow_witnesses();
    // 150 markets, as on the live deployment: 40 price markets, 100 web markets
    // waiting for a result two days away (their witnesses can't give anything usable
    // before then), and 10 web markets asking whether something happens before close.
    let (traded, overrides) = rig.with(|h| {
        let witnesses = register_witnesses(h);
        let mut traded = vec![];
        for i in 0..40 {
            let k = h.open_market(&creator, &price_spec(T0 + 3_600, 50 + i), &price_params(), SOL_USD_E8);
            if i < 30 {
                traded.push(k);
            }
        }
        for i in 0..100 {
            let k = web_market(h, &creator, &witnesses, &format!("https://example.org/result/{i}"), predicant_sdk::WebMode::FinalResult, T0 + 2 * 86_400, T0 + 3 * 86_400);
            if i < 10 {
                traded.push(k);
            }
        }
        for i in 0..10 {
            web_market(h, &creator, &witnesses, &format!("https://example.org/live/{i}"), predicant_sdk::WebMode::BeforeDeadline, 0, T0 + 86_400);
        }
        let overrides: Vec<String> = witnesses.iter().map(|a| format!("{}={witness_url}", predicant_sdk::witness::address_hex(a))).collect();
        (traded, overrides)
    });
    // One order in each of 40 markets (30 price, 10 web); their batches close.
    let place = |rig: &Rig| -> Vec<(MarketKeys, u64)> {
        rig.with(|h| {
            let wave: Vec<(MarketKeys, u64)> = traded
                .iter()
                .enumerate()
                .map(|(i, k)| {
                    let id = predicant_sdk::client::batch_for_new_order(&h.market(&k.market), h.slot());
                    buy(h, k, &traders[i % traders.len()], id, side::YES, 5 * USDC, 5 * USDC);
                    (*k, id)
                })
                .collect();
            h.warp(6);
            wave
        })
    };
    let all_delivered = |rig: &Rig, wave: &[(MarketKeys, u64)]| rig.with(|h| wave.iter().all(|(k, id)| delivered(h, k, *id)));
    let wait_delivered = |rig: &Rig, wave: &[(MarketKeys, u64)], limit: Duration| -> Option<Duration> {
        let start = Instant::now();
        while start.elapsed() < limit {
            if all_delivered(rig, wave) {
                return Some(start.elapsed());
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        None
    };
    let wave1 = place(&rig);
    assert!(!all_delivered(&rig, &wave1));

    let sponsor = creator.pubkey().to_string();
    let mut args = vec!["keeper", "--interval-ms", "500", "--idle-ms", "0", "--sponsor", &sponsor, "--max-sol-per-pass", "1", "--max-rent-sol-per-hour", "5"];
    for o in &overrides {
        args.extend(["--witness-url", o.as_str()]);
    }
    let mut child = rig.command(&keeper, &args).stdout(Stdio::null()).stderr(Stdio::piped()).spawn().unwrap();
    let lines = stderr_lines(&mut child);
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        // The first wave: from the keeper's start (including the process starting up).
        let first = wait_delivered(&rig, &wave1, Duration::from_secs(120)).expect("the first wave's orders delivered");
        // The second: two minutes of chain time on, when every web market is due to be
        // asked again, 40 more batches close at once while the keeper is running.
        rig.with(|h| h.set_time(h.now() + 130));
        let wave2 = place(&rig);
        let second = wait_delivered(&rig, &wave2, Duration::from_secs(120)).expect("the second wave's orders delivered");
        // `cargo test ... -- --nocapture` shows the times. A keeper that asked every web
        // market's witnesses between passes took 51 s and 56 s here (on a laptop); this one
        // takes a few seconds, bound by confirmations (16 transactions in flight).
        eprintln!("150 markets, 40 closed batches: delivered {:.1} s after the keeper started, then {:.1} s after the next 40 closed", first.as_secs_f64(), second.as_secs_f64());
        assert!(second < Duration::from_secs(30), "40 batches closing at once were cleared and delivered in {second:?}");
        // The slow lane asked the before-deadline markets' witnesses...
        let deadline = Instant::now() + Duration::from_secs(60);
        while asked.lock().unwrap().iter().filter(|u| u.contains("/live/")).collect::<std::collections::HashSet<_>>().len() < 10 {
            assert!(Instant::now() < deadline, "the before-deadline markets' witnesses weren't asked");
            std::thread::sleep(Duration::from_millis(100));
        }
        // ...and never the result markets', whose readings can't count before their result time.
        let wasted: Vec<String> = asked.lock().unwrap().iter().filter(|u| u.contains("/result/")).cloned().collect();
        assert!(wasted.is_empty(), "asked {} times about markets that can't have evidence yet", wasted.len());
    }));
    let _ = child.kill();
    let _ = child.wait();
    let said: Vec<String> = lines.try_iter().collect();
    if let Err(e) = result {
        eprintln!("the keeper said:\n{}", said.join("\n"));
        std::panic::resume_unwind(e);
    }
    assert!(!said.iter().any(|l| l.contains("took longer than")), "{}", said.join("\n"));
    // Every send went through. (The endpoint refuses the blockhash the keeper reused
    // after each warp here; it retries those at once with a fresh one.)
    assert!(!said.iter().any(|l| l.contains(" failed: ")), "{}", said.join("\n"));
}

fn stderr_lines(child: &mut Child) -> mpsc::Receiver<String> {
    let (tx, rx) = mpsc::channel();
    let err = child.stderr.take().unwrap();
    std::thread::spawn(move || {
        for l in BufReader::new(err).lines().map_while(Result::ok) {
            if tx.send(l).is_err() {
                return;
            }
        }
    });
    rx
}

// ---------------------------------------------------------------- market maker

#[test]
fn market_maker_trades_only_listed_creators_within_its_spend_and_exposure() {
    let rig = Rig::new();
    let (creator, mm, keeper) = rig.with(|h| (h.user(1_000 * USDC), h.user(100 * USDC), h.user(0)));
    let k = rig.with(|h| price_market(h, &creator, T0 + 3_600));
    let listed = creator.pubkey().to_string();
    let mm_orders = |batch: u64| -> Vec<predicant_sdk::Order> {
        rig.with(|h| match h.svm.get_account(&pda::batch(&k.market, batch)) {
            Some(a) if a.lamports > 0 => predicant_sdk::decode_batch(&a.data).unwrap().orders.into_iter().filter(|o| o.owner == mm.pubkey()).collect(),
            _ => vec![],
        })
    };
    let mm_pass = |extra: &[&str]| {
        let mut args = vec!["mm", "--once", "--max-spend", "5"];
        args.extend_from_slice(extra);
        rig.run(&mm, &args)
    };

    // Not a creator it trusts: it leaves the market alone.
    mm_pass(&[]);
    assert!(mm_orders(0).is_empty());

    // Listed: SOL at $150 against an $80 line is near-certain YES and the market says 50%,
    // so it buys YES, spending at most --max-spend with the placement fee.
    let usdc_before = rig.with(|h| h.usdc_of(&mm.pubkey()));
    mm_pass(&["--creator", &listed]);
    let o = mm_orders(0);
    assert_eq!(o.len(), 1);
    assert_eq!(o[0].side, side::YES);
    assert!(o[0].is_buy);
    let order_fee = rig.with(|h| h.market(&k.market).order_fee);
    assert!(o[0].limit + order_fee <= 5 * USDC, "limit {} + fee {order_fee}", o[0].limit);
    assert!(usdc_before - rig.with(|h| h.usdc_of(&mm.pubkey())) <= 5 * USDC);

    // While its order waits in the batch it doesn't add another.
    mm_pass(&["--creator", &listed]);
    assert_eq!(mm_orders(0).len(), 1);

    // A keeper sponsoring the creator's markets clears the batch and delivers the fill.
    rig.with(|h| h.warp(6));
    rig.keeper(&keeper, &["--sponsor", &listed]);
    rig.keeper(&keeper, &["--sponsor", &listed]);
    let held = rig.with(|h| h.token_balance(&pda::outcome_ata(&mm.pubkey(), &k.yes_mint)));
    assert!(held > 0, "the market maker holds YES");

    // At its exposure cap it stops: what it holds is worth more than 1 pUSDC.
    mm_pass(&["--creator", &listed, "--max-exposure", "1"]);
    let next = rig.with(|h| h.market(&k.market).next_batch_id);
    assert!(mm_orders(next.saturating_sub(1).max(1)).is_empty());
    assert_eq!(rig.with(|h| h.market(&k.market).next_batch_id), next, "no new batch opened");

    // With room under the cap it trades again.
    mm_pass(&["--creator", &listed, "--max-exposure", "50"]);
    let next_after = rig.with(|h| h.market(&k.market).next_batch_id);
    assert_eq!(mm_orders(next_after - 1).len(), 1);
    assert_eq!(rig.failed(), 0);
}

// ---------------------------------------------------------------- price-market seeder

/// A witness that signs what a price market's opening needs: the token's daily
/// volume (well over the minimum) and its price, the harness's SOL $150, as
/// fetched a few seconds ago by the chain's clock. It is the test witness the
/// harness registers (`price_witness_key`).
async fn price_witness(State(chain): State<Shared>, Json(req): Json<Value>) -> Json<Value> {
    use predicant::instructions::price as p;
    let check = predicant_sdk::view::check_from_json(&req["check"]).unwrap();
    let mint = predicant_sdk::feeds::by_symbol("SOL/USD").unwrap().mint();
    let volume = (0..p::PRICE_SOURCES).any(|s| p::volume_check(&mint, s) == check);
    let now = lock(&chain).h.now();
    let st = predicant_sdk::WebStatement {
        version: 2,
        url: req["url"].as_str().unwrap().to_string(),
        check,
        fetched_at: now - 5,
        http_status: 200,
        content_sha256: [9; 32],
        extracted: if volume { "294010286.63858014".into() } else { price_text(SOL_USD_E8) },
        result: predicant_sdk::web_result::HOLDS,
    };
    let sig = predicant_sdk::witness::sign_statement(&price_witness_key(), &st);
    Json(json!({
        "statement": {"version": 2, "fetched_at": st.fetched_at, "http_status": 200, "content_sha256": hex::encode(st.content_sha256), "extracted": st.extracted, "result": st.result},
        "signature": format!("0x{}", hex::encode(sig)),
    }))
}

impl Rig {
    /// The harness's price witness, answering at a local address: `0x…=http://…` for --witness-url.
    fn signing_witness(&self) -> String {
        self.with(|h| h.ensure_price_witness());
        let listener = self.rt.block_on(tokio::net::TcpListener::bind("127.0.0.1:0")).unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let app = Router::new().route("/attest", post(price_witness)).with_state(self.chain.clone());
        self.rt.spawn(async move { axum::serve(listener, app).await.unwrap() });
        format!("{}={url}", predicant_sdk::witness::address_hex(&price_witness_addr()))
    }

    /// `seed-prices --json` with these flags: its report.
    fn seed(&self, signer: &Keypair, flags: &[&str]) -> Value {
        let mut args = vec!["--json", "seed-prices"];
        args.extend_from_slice(flags);
        let out = self.command(signer, &args).output().unwrap();
        assert!(out.status.success(), "seed-prices {flags:?} failed:\n{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        serde_json::from_slice(&out.stdout).unwrap_or_else(|e| panic!("{e}: {}", String::from_utf8_lossy(&out.stdout)))
    }
}

fn seeded_by(h: &H, creator: &Pubkey) -> Vec<(Pubkey, predicant_sdk::Market)> {
    let mut v: Vec<(Pubkey, predicant_sdk::Market)> = h
        .svm
        .accounts_db()
        .inner
        .iter()
        .filter(|(_, a)| *a.owner() == predicant_sdk::PROGRAM_ID && a.lamports() > 0)
        .filter_map(|(k, a)| predicant_sdk::decode_market(a.data()).map(|m| (*k, m)))
        .filter(|(_, m)| m.creator == *creator)
        .collect();
    v.sort_by_key(|(_, m)| m.close_ts);
    v
}

#[test]
fn seeder_opens_markets_near_the_price_once_and_skips_what_exists() {
    let rig = Rig::new();
    let seeder = rig.with(|h| h.user(1_000 * USDC));
    let witness = rig.signing_witness();
    let addr = predicant_sdk::witness::address_hex(&price_witness_addr());
    let flags = ["--feed", "SOL/USD", "--horizon", "daily", "--level-pct", "3", "--witness", addr.as_str(), "--threshold", "1", "--witness-url", witness.as_str()];
    let statuses = |r: &Value| r["create"].as_array().unwrap().iter().map(|c| format!("{} {} {}", c["status"].as_str().unwrap(), c["side"].as_str().unwrap(), c["level"].as_str().unwrap())).collect::<Vec<_>>();

    // The plan: SOL at $150, 3% either side rounded to $2.50, closing 21:00 UTC tomorrow.
    let mut dry = flags.to_vec();
    dry.push("--dry-run");
    let plan = rig.seed(&seeder, &dry);
    assert_eq!(statuses(&plan), ["would_create above 155", "would_create below 145"]);
    assert!(rig.with(|h| seeded_by(h, &seeder.pubkey())).is_empty(), "a dry run sends nothing");
    assert_eq!(plan["create"][0]["tags"], json!(["crypto", "solana", "daily"]));
    assert!(plan["create"][0]["command"].as_str().unwrap().starts_with("predicant create price --feed SOL/USD --above 155 "));

    // One pass: both made, as `create price` makes them, and open.
    let usdc_before = rig.with(|h| h.usdc_of(&seeder.pubkey()));
    let r = rig.seed(&seeder, &flags);
    assert_eq!(statuses(&r), ["created above 155", "created below 145"], "{r}");
    let made = rig.with(|h| seeded_by(h, &seeder.pubkey()));
    assert_eq!(made.len(), 2);
    let now = rig.with(|h| h.now());
    let close = plan["create"][0]["close_ts"].as_i64().unwrap();
    assert_eq!(close % 86_400, 21 * 3_600, "21:00 UTC");
    assert!(close - now > 86_400 - 21 * 3_600 && close - now <= 2 * 86_400);
    for (k, m) in &made {
        assert!(m.opened && m.volume_checked_ts > 0 && m.open_publish_time > 0, "opened through all four steps");
        assert_eq!((m.close_ts, m.trading_end_ts), (close, close - 3_600), "trading stops an hour before close");
        let tags = rig.with(|h| h.svm.get_account(&pda::market_tags(k)).and_then(|a| predicant_sdk::decode_market_tags(&a.data))).unwrap();
        assert_eq!(tags.tag_strings(), ["crypto", "solana", "daily"]);
    }
    let spent = usdc_before - rig.with(|h| h.usdc_of(&seeder.pubkey()));
    let per = r["budget"]["collateral_per_market"].as_f64().unwrap();
    assert!((spent as f64 / USDC as f64 - 2.0 * per).abs() < 0.01, "spent {spent}, {per} each");

    // Run again straight away: nothing new (they exist, and the last were made under an hour ago).
    let again = rig.seed(&seeder, &flags);
    assert!(again["create"].as_array().unwrap().is_empty(), "{again}");
    assert_eq!(again["budget"]["limit"], "recent_pass");
    let reasons: Vec<&str> = again["skipped"].as_array().unwrap().iter().map(|s| s["reason"].as_str().unwrap()).collect();
    assert_eq!(reasons, ["exists", "exists"]);

    // Two hours on, with 7% levels too and three a day: one more, then the daily limit.
    rig.with(|h| h.set_time(now + 2 * 3_600));
    let mut capped = flags.to_vec();
    capped.extend(["--level-pct", "3,7", "--max-per-day", "3"]);
    let r = rig.seed(&seeder, &capped);
    assert_eq!(statuses(&r), ["created above 160"], "{r}");
    assert!(r["skipped"].as_array().unwrap().iter().any(|s| s["reason"] == "daily_limit"));
    assert_eq!(rig.with(|h| seeded_by(h, &seeder.pubkey()).len()), 3);
    assert_eq!(rig.failed(), 0, "no transaction failed");
}

#[test]
fn seeder_withdraws_from_its_settled_markets_and_keeps_its_floors() {
    let rig = Rig::new();
    let seeder = rig.with(|h| h.user(1_000 * USDC));
    let witness = rig.signing_witness();
    let addr = predicant_sdk::witness::address_hex(&price_witness_addr());
    let close = T0 + 3_600;
    // A market of its own that settles (its own keeper pass posts the readings and settles it).
    let k = rig.with(|h| price_market(h, &seeder, close));
    for at in [close, close + 30, close + 60, close + 61] {
        rig.with(|h| h.set_time(at));
        rig.keeper(&seeder, &[]);
    }
    assert_eq!(rig.with(|h| h.market(&k.market).status), status::SETTLED);
    let subsidy = rig.with(|h| h.market(&k.market).subsidy);
    let flags = ["--feed", "SOL/USD", "--horizon", "daily", "--level-pct", "3", "--witness", addr.as_str(), "--threshold", "1", "--witness-url", witness.as_str()];

    // Its wallet at the SOL floor: it creates nothing, says why, and still withdraws.
    let mut floor = flags.to_vec();
    floor.extend(["--min-sol", "100"]);
    let mut dry = floor.clone();
    dry.push("--dry-run");
    let plan = rig.seed(&seeder, &dry);
    assert_eq!(plan["withdraw"][0]["status"], "would_withdraw");
    let before = rig.with(|h| h.usdc_of(&seeder.pubkey()));
    let r = rig.seed(&seeder, &floor);
    assert!(r["create"].as_array().unwrap().is_empty());
    assert_eq!(r["budget"]["limit"], "low_sol");
    assert_eq!(r["withdraw"][0]["status"], "withdrawn", "{r}");
    assert_eq!(rig.with(|h| h.usdc_of(&seeder.pubkey())) - before, subsidy, "nobody traded: the whole subsidy comes back");
    // Nothing left to take: the next pass leaves it alone.
    let r = rig.seed(&seeder, &floor);
    assert!(r["withdraw"].as_array().unwrap().is_empty(), "{r}");

    // Collateral kept back beyond what it holds: nothing created either.
    let mut keep = flags.to_vec();
    keep.extend(["--collateral-reserve", "100000"]);
    let r = rig.seed(&seeder, &keep);
    assert!(r["create"].as_array().unwrap().is_empty());
    assert_eq!(r["budget"]["limit"], "low_collateral");
    assert_eq!(rig.failed(), 0);
}

// ---------------------------------------------------------------- verify

/// Witnesses 1–4 (`register_witnesses`) at `/{seed}/attest`: 1–3 sign that the
/// check holds, 4 that the page isn't final yet.
async fn verify_witness(axum::extract::Path(seed): axum::extract::Path<u8>, State(chain): State<Shared>, Json(req): Json<Value>) -> Json<Value> {
    let check = predicant_sdk::view::check_from_json(&req["check"]).unwrap();
    let (result, extracted, reason) = if seed == 4 {
        (predicant_sdk::web_result::MALFORMED, "", "not final yet: guard is \"Live\"")
    } else {
        (predicant_sdk::web_result::HOLDS, "Final", "")
    };
    let st = predicant_sdk::WebStatement {
        version: 2,
        url: req["url"].as_str().unwrap().to_string(),
        check,
        fetched_at: lock(&chain).h.now() - 5,
        http_status: 200,
        content_sha256: [7; 32],
        extracted: extracted.into(),
        result,
    };
    let sig = predicant_sdk::witness::sign_statement(&SigningKey::from_slice(&[seed; 32]).unwrap(), &st);
    Json(json!({
        "statement": {"version": 2, "fetched_at": st.fetched_at, "http_status": 200, "content_sha256": hex::encode(st.content_sha256), "extracted": st.extracted, "result": st.result},
        "signature": format!("0x{}", hex::encode(sig)),
        "reason": reason,
    }))
}

impl Rig {
    /// `--witness-url` overrides pointing witnesses 1–4 at `verify_witness`.
    fn verify_witnesses(&self, addrs: &[[u8; 20]]) -> Vec<String> {
        let listener = self.rt.block_on(tokio::net::TcpListener::bind("127.0.0.1:0")).unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let app = Router::new().route("/{seed}/attest", post(verify_witness)).with_state(self.chain.clone());
        self.rt.spawn(async move { axum::serve(listener, app).await.unwrap() });
        addrs.iter().enumerate().map(|(i, a)| format!("{}={url}/{}", predicant_sdk::witness::address_hex(a), i + 1)).collect()
    }

    /// `verify --json` with these flags: (exit status, report).
    fn verify(&self, signer: &Keypair, flags: &[&str]) -> (bool, Value) {
        let mut args = vec!["--json", "verify"];
        args.extend_from_slice(flags);
        let out = self.command(signer, &args).output().unwrap();
        let v = serde_json::from_slice(&out.stdout).unwrap_or_else(|e| panic!("{e}: {}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)));
        (out.status.success(), v)
    }
}

#[test]
fn verify_reads_the_chain_and_answers_in_the_shared_shape() {
    let rig = Rig::new();
    let (creator, reader) = rig.with(|h| (h.user(1_000 * USDC), h.user(0)));
    let (web, addrs) = rig.with(|h| {
        let addrs = register_witnesses(h);
        let close = h.now() + 86_400;
        (web_market(h, &creator, &addrs, "https://example.org/result", predicant_sdk::WebMode::FinalResult, close - 3_600, close), addrs)
    });
    let price = rig.with(|h| price_market(h, &creator, T0 + 3_600));

    // A web market: every check passes, in the order and shape the spec fixes.
    let (ok, v) = rig.verify(&reader, &[&web.market.to_string()]);
    assert!(ok, "{v:#}");
    assert_eq!(v["market"], web.market.to_string());
    assert_eq!(v["verified"], true);
    let names: Vec<&str> = v["checks"].as_array().unwrap().iter().map(|c| c["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["rule_matches_identity", "address_matches", "program_owner", "collateral", "settles_by"]);
    assert!(v["checks"].as_array().unwrap().iter().all(|c| c["ok"] == true && c["detail"].as_str().is_some_and(|d| !d.is_empty())));
    assert_eq!(v["rule"]["kind"], "web_proof");
    assert!(v["rule_symbolic"].as_str().unwrap().contains("GET https://example.org/result"));
    for k in ["kind", "close_ts", "trading_end_ts", "invalid_terms", "trust", "sources", "sources_needed", "mode", "witnesses", "threshold", "f", "max_age_secs", "grace_secs", "challenge_slots"] {
        assert!(v["settlement"].get(k).is_some(), "settlement.{k}");
    }
    assert_eq!(v["authoritative"], json!(["rule", "rule_symbolic", "settlement", "checks"]));
    assert_eq!(v["untrusted"]["note"], predicant_sdk::verify::UNTRUSTED_NOTE);
    assert!(v["untrusted"]["title"].is_string() && v["untrusted"]["tags"].is_array());
    assert!(v["preview"].is_null());

    // Its preview: the four witnesses asked through --witness-url, each answer checked.
    let urls = rig.verify_witnesses(&addrs);
    let mut flags = vec![web.market.to_string(), "--preview".to_string()];
    for u in &urls {
        flags.extend(["--witness-url".to_string(), u.clone()]);
    }
    let flags: Vec<&str> = flags.iter().map(String::as_str).collect();
    let (_, v) = rig.verify(&reader, &flags);
    let p = &v["preview"];
    assert_eq!(p["note"], predicant_sdk::verify::PREVIEW_NOTE);
    let mut got: Vec<(String, String)> = p["results"].as_array().unwrap().iter().map(|r| (r["witness"].as_str().unwrap().to_string(), r["result"].as_str().unwrap().to_string())).collect();
    got.sort();
    let mut want: Vec<(String, String)> = addrs.iter().enumerate().map(|(i, a)| (predicant_sdk::witness::address_hex(a), if i == 3 { "not_final" } else { "holds" }.to_string())).collect();
    want.sort();
    assert_eq!(got, want);
    assert!(p["results"].as_array().unwrap().iter().all(|r| r["source"] == "https://example.org/result"));
    assert_eq!(rig.sent_by(&reader.pubkey()), 0, "a preview posts nothing");

    // A price market, and its preview from the verified Pyth price (SOL $150 against >= $80).
    let (ok, v) = rig.verify(&reader, &[&price.market.to_string(), "--preview"]);
    assert!(ok, "{v:#}");
    assert_eq!(v["settlement"]["kind"], "pyth_price");
    assert_eq!(v["settlement"]["feed"]["in_program_table"], true);
    assert_eq!(v["preview"]["results"][0]["result"], "holds");
    assert_eq!(v["preview"]["results"][0]["extracted"], "150.00");

    // A copy of the market's bytes in an account another program owns: not verified, and it says why.
    let fake = rig.with(|h| {
        let mut a = h.svm.get_account(&web.market).unwrap();
        a.owner = Pubkey::new_unique();
        let k = Pubkey::new_unique();
        h.svm.set_account(k, a).unwrap();
        k
    });
    let (ok, v) = rig.verify(&reader, &[&fake.to_string()]);
    assert!(!ok, "exits 1 when a check fails");
    assert_eq!(v["verified"], false);
    let failed: Vec<&str> = v["checks"].as_array().unwrap().iter().filter(|c| c["ok"] == false).map(|c| c["name"].as_str().unwrap()).collect();
    assert_eq!(failed, ["address_matches", "program_owner"]);

    // People read a mark per check, the rule and the trust sentence.
    let text = rig.run(&reader, &["verify", &web.market.to_string()]);
    assert!(text.contains("VERIFIED"), "{text}");
    assert!(text.contains("✔ rule_matches_identity"));
    assert!(text.contains("rule        web_proof"));
    assert!(text.contains("Trust: Code decides it from what its witnesses sign"));
}
