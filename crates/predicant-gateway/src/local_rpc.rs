//! A JSON-RPC endpoint for the bots on this machine (keeper, market maker, swarm),
//! on localhost only: `POST /rpc/<name>`.
//!
//! The bots each kept their own copy of the chain by polling it, at a cost in
//! RPC credits that the gateway was already paying for once. Here, reads the
//! gateway's memory covers are answered from it (program accounts, vaults, price
//! feeds, the clock, statuses of transactions the feed saw), a few slow-moving
//! answers are reused for a moment (blockhash, block height, rent), and the rest
//! is passed on to the RPC provider and counted as `<name>><method>`.
//!
//! Memory is used only while the transaction feed is live and the accounts were
//! read in the last minute; a read waits (up to 5 s) until the transactions that
//! have landed are reflected, so a bot sees its own transaction's effects.

use std::{
    collections::HashMap,
    net::SocketAddr,
    str::FromStr,
    sync::Mutex,
    time::{Duration, Instant},
};

use anchor_lang::prelude::Pubkey;
use axum::{
    body::Bytes,
    extract::{Path, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::post,
    Router,
};
use base64::{engine::general_purpose::STANDARD as B64, Engine};
use predicant_sdk::{client, rpc::AccountData, PROGRAM_ID};
use serde_json::{json, Value};

use crate::state::Shared;

/// How stale the gateway's account read may be for memory answers.
const MAX_READ_AGE: Duration = Duration::from_secs(60);
/// How long a read waits for the transactions that landed to be reflected.
const FRESH_WAIT: Duration = Duration::from_secs(5);
/// A signature the feed hasn't seen is reported as unknown (null) without asking
/// the provider for this long after it's first asked about.
const UNSEEN_GRACE: Duration = Duration::from_secs(20);
use crate::state::SLOT_MS_ESTIMATE as SLOT_MS;

#[derive(Default)]
pub struct Memo {
    /// (method, params) -> (when, result)
    results: Mutex<HashMap<String, (Instant, Value)>>,
    /// Signatures asked about that the feed hasn't seen: when first asked.
    unseen: Mutex<HashMap<String, Instant>>,
}

/// How long a method's answer is reused, for methods whose answers change slowly.
fn reuse_for(method: &str) -> Option<Duration> {
    match method {
        "getLatestBlockhash" => Some(Duration::from_secs(5)),
        "getBlockHeight" | "getHealth" => Some(Duration::from_secs(2)),
        "getMinimumBalanceForRentExemption" | "getGenesisHash" | "getEpochSchedule" => Some(Duration::from_secs(24 * 3600)),
        "getVersion" => Some(Duration::from_secs(600)),
        _ => None,
    }
}

pub async fn serve(state: Shared, bind: String) {
    let addr: SocketAddr = match bind.parse() {
        Ok(a) => a,
        Err(e) => {
            tracing::warn!("local RPC endpoint not started: bad address {bind}: {e}");
            return;
        }
    };
    if !addr.ip().is_loopback() {
        tracing::warn!("local RPC endpoint not started: {addr} isn't a loopback address");
        return;
    }
    let app = Router::new().route("/rpc/{name}", post(handle)).with_state(state);
    match tokio::net::TcpListener::bind(addr).await {
        Ok(l) => {
            tracing::info!("local RPC endpoint on {addr}");
            if let Err(e) = axum::serve(l, app).await {
                tracing::warn!("local RPC endpoint stopped: {e}");
            }
        }
        Err(e) => tracing::warn!("local RPC endpoint not started: {e}"),
    }
}

fn label(name: &str) -> String {
    let l: String = name.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_').take(24).collect();
    if l.is_empty() {
        "local".into()
    } else {
        l
    }
}

async fn handle(State(st): State<Shared>, Path(name): Path<String>, body: Bytes) -> Response {
    let name = label(&name);
    let Ok(req) = serde_json::from_slice::<Value>(&body) else { return forward(&st, &name, &body).await };
    let (Some(method), id) = (req.get("method").and_then(|m| m.as_str()), req.get("id").cloned().unwrap_or(Value::Null)) else {
        // A batch or something unexpected: passed on as it is.
        return forward(&st, &name, &body).await;
    };
    let params = req.get("params").cloned().unwrap_or(Value::Array(vec![]));
    if let Some(result) = answer(&st, method, &params).await {
        predicant_sdk::health::record_call(&format!("{}{name}{}{method}", predicant_sdk::health::LOCAL_PREFIX, predicant_sdk::health::FORWARD_SEP));
        return reply(id, result);
    }
    if let Some(ttl) = reuse_for(method) {
        let key = format!("{method} {params}");
        if let Some((at, r)) = st.local_memo.results.lock().unwrap().get(&key).cloned() {
            if at.elapsed() < ttl {
                predicant_sdk::health::record_call(&format!("{}{name}{}{method}", predicant_sdk::health::LOCAL_PREFIX, predicant_sdk::health::FORWARD_SEP));
                return reply(id, r);
            }
        }
        let resp = forward_raw(&st, &name, &body).await;
        if let Ok((200, bytes)) = &resp {
            if let Some(r) = serde_json::from_slice::<Value>(bytes).ok().and_then(|v| v.get("result").cloned()) {
                st.local_memo.results.lock().unwrap().insert(key, (Instant::now(), r));
            }
        }
        return to_response(resp);
    }
    forward(&st, &name, &body).await
}

fn reply(id: Value, result: Value) -> Response {
    (StatusCode::OK, [("content-type", "application/json")], json!({"jsonrpc": "2.0", "id": id, "result": result}).to_string()).into_response()
}

async fn forward_raw(st: &Shared, name: &str, body: &[u8]) -> Result<(u16, Vec<u8>), predicant_sdk::rpc::RpcError> {
    st.rpc.forward_as(name, body).await
}

fn to_response(r: Result<(u16, Vec<u8>), predicant_sdk::rpc::RpcError>) -> Response {
    match r {
        Ok((status, bytes)) => (StatusCode::from_u16(status).unwrap_or(StatusCode::BAD_GATEWAY), [("content-type", "application/json")], bytes).into_response(),
        Err(e) => (StatusCode::BAD_GATEWAY, e.to_string()).into_response(),
    }
}

async fn forward(st: &Shared, name: &str, body: &[u8]) -> Response {
    to_response(forward_raw(st, name, body).await)
}

/// The config object of a call (its last parameter when that's an object).
fn config(params: &Value) -> &Value {
    static EMPTY: Value = Value::Null;
    params.as_array().and_then(|a| a.last()).filter(|v| v.is_object()).unwrap_or(&EMPTY)
}

/// Memory answers only at confirmed (or processed) commitment, base64-encoded.
fn commitment_ok(cfg: &Value) -> bool {
    !matches!(cfg.get("commitment").and_then(|c| c.as_str()), Some("finalized"))
}

fn base64_requested(cfg: &Value) -> bool {
    cfg.get("encoding").and_then(|e| e.as_str()) == Some("base64")
}

/// The gateway's account memory, if it may be used now: (program accounts,
/// other accounts, the extrapolated slot).
struct Snapshot {
    program: HashMap<Pubkey, AccountData>,
    other: HashMap<Pubkey, AccountData>,
    slot: u64,
}

async fn memory(st: &Shared) -> Option<Snapshot> {
    if !st.feed.is_live() {
        return None;
    }
    if !st.feed.wait_fresh(FRESH_WAIT).await {
        return None;
    }
    let c = st.cache.read().await;
    let at = c.read_at?;
    if at.elapsed() > MAX_READ_AGE {
        return None;
    }
    let mut other = c.other_accounts.clone();
    let clock = other.get_mut(&client::CLOCK_SYSVAR)?;
    if clock.data.len() < 40 {
        return None;
    }
    // Move the clock on by the time since it was read (slot on the slow side).
    let ms = at.elapsed().as_millis() as u64;
    let slot = u64::from_le_bytes(clock.data[0..8].try_into().unwrap()) + ms / SLOT_MS;
    let ts = i64::from_le_bytes(clock.data[32..40].try_into().unwrap()) + (ms / 1000) as i64;
    clock.data[0..8].copy_from_slice(&slot.to_le_bytes());
    clock.data[32..40].copy_from_slice(&ts.to_le_bytes());
    Some(Snapshot { program: c.program_accounts.clone(), other, slot })
}

impl Snapshot {
    fn get(&self, k: &Pubkey) -> Option<&AccountData> {
        self.program.get(k).or_else(|| self.other.get(k))
    }
}

fn account_json(a: &AccountData, slice: Option<(usize, usize)>) -> Value {
    let data: &[u8] = match slice {
        Some((off, len)) => a.data.get(off.min(a.data.len())..(off + len).min(a.data.len())).unwrap_or(&[]),
        None => &a.data,
    };
    json!({
        "data": [B64.encode(data), "base64"],
        "executable": false,
        "lamports": a.lamports,
        "owner": a.owner.to_string(),
        "rentEpoch": u64::MAX,
        "space": a.data.len(),
    })
}

fn data_slice(cfg: &Value) -> Option<Option<(usize, usize)>> {
    match cfg.get("dataSlice") {
        None | Some(Value::Null) => Some(None),
        Some(s) => Some(Some((s.get("offset")?.as_u64()? as usize, s.get("length")?.as_u64()? as usize))),
    }
}

/// One memcmp or dataSize filter.
enum Filter {
    Memcmp(usize, Vec<u8>),
    Size(usize),
}

fn filters(cfg: &Value) -> Option<Vec<Filter>> {
    let mut out = vec![];
    for f in cfg.get("filters").and_then(|f| f.as_array()).map(|a| a.as_slice()).unwrap_or(&[]) {
        if let Some(m) = f.get("memcmp") {
            let off = m.get("offset")?.as_u64()? as usize;
            let s = m.get("bytes")?.as_str()?;
            let bytes = match m.get("encoding").and_then(|e| e.as_str()).unwrap_or("base58") {
                "base58" => bs58::decode(s).into_vec().ok()?,
                "base64" => B64.decode(s).ok()?,
                _ => return None,
            };
            out.push(Filter::Memcmp(off, bytes));
        } else if let Some(n) = f.get("dataSize") {
            out.push(Filter::Size(n.as_u64()? as usize));
        } else {
            return None;
        }
    }
    Some(out)
}

fn passes(a: &AccountData, fs: &[Filter]) -> bool {
    fs.iter().all(|f| match f {
        Filter::Memcmp(off, b) => a.data.get(*off..*off + b.len()) == Some(b.as_slice()),
        Filter::Size(n) => a.data.len() == *n,
    })
}

/// A memory answer to one call, or None to pass it on.
async fn answer(st: &Shared, method: &str, params: &Value) -> Option<Value> {
    let cfg = config(params);
    if !commitment_ok(cfg) {
        return None;
    }
    match method {
        "getProgramAccounts" | "getProgramAccountsV2" => {
            if params.get(0)?.as_str()? != PROGRAM_ID.to_string() || !base64_requested(cfg) {
                return None;
            }
            let v2 = method == "getProgramAccountsV2";
            if v2 && (cfg.get("paginationKey").is_some_and(|k| !k.is_null()) || cfg.get("changedSinceSlot").is_some()) {
                return None;
            }
            let fs = filters(cfg)?;
            let slice = data_slice(cfg)?;
            let mem = memory(st).await?;
            let mut keys: Vec<&Pubkey> = mem.program.keys().collect();
            keys.sort();
            let list: Vec<Value> = keys
                .into_iter()
                .filter(|k| passes(&mem.program[*k], &fs))
                .map(|k| json!({"pubkey": k.to_string(), "account": account_json(&mem.program[k], slice)}))
                .collect();
            Some(if v2 {
                json!({"accounts": list, "paginationKey": null})
            } else if cfg.get("withContext").and_then(|w| w.as_bool()) == Some(true) {
                json!({"context": {"slot": mem.slot}, "value": list})
            } else {
                Value::Array(list)
            })
        }
        "getAccountInfo" => {
            let k = Pubkey::from_str(params.get(0)?.as_str()?).ok()?;
            if !base64_requested(cfg) {
                return None;
            }
            let slice = data_slice(cfg)?;
            let mem = memory(st).await?;
            let a = mem.get(&k)?;
            Some(json!({"context": {"slot": mem.slot}, "value": account_json(a, slice)}))
        }
        "getMultipleAccounts" => {
            let keys: Vec<Pubkey> = params.get(0)?.as_array()?.iter().map(|k| k.as_str().and_then(|s| Pubkey::from_str(s).ok())).collect::<Option<_>>()?;
            if !base64_requested(cfg) {
                return None;
            }
            let slice = data_slice(cfg)?;
            let mem = memory(st).await?;
            // Everything must be in memory: an account that doesn't exist (or that the
            // gateway doesn't follow) needs the provider's word.
            let list: Vec<Value> = keys.iter().map(|k| mem.get(k).map(|a| account_json(a, slice))).collect::<Option<_>>()?;
            Some(json!({"context": {"slot": mem.slot}, "value": list}))
        }
        "getBalance" => {
            let k = Pubkey::from_str(params.get(0)?.as_str()?).ok()?;
            let mem = memory(st).await?;
            let a = mem.get(&k)?;
            Some(json!({"context": {"slot": mem.slot}, "value": a.lamports}))
        }
        "getSlot" => {
            let mem = memory(st).await?;
            Some(json!(mem.slot))
        }
        "getSignatureStatuses" => {
            let sigs: Vec<&str> = params.get(0)?.as_array()?.iter().map(|s| s.as_str()).collect::<Option<_>>()?;
            if !st.feed.is_live() {
                return None;
            }
            let slot = st.cache.read().await.slot;
            let mut out = vec![];
            let mut unseen = st.local_memo.unseen.lock().unwrap();
            if unseen.len() > 5_000 {
                unseen.retain(|_, at| at.elapsed() < UNSEEN_GRACE * 3);
            }
            for s in &sigs {
                match st.feed.seen(s) {
                    Some((slot, err)) => out.push(json!({
                        "slot": slot,
                        "confirmations": 1,
                        "err": err,
                        "status": match &err { Some(e) => json!({"Err": e}), None => json!({"Ok": null}) },
                        "confirmationStatus": "confirmed",
                    })),
                    // Not landed yet (or not a program transaction): unknown for a while,
                    // then the provider's answer.
                    None => {
                        let first = *unseen.entry(s.to_string()).or_insert_with(Instant::now);
                        if first.elapsed() >= UNSEEN_GRACE {
                            return None;
                        }
                        out.push(Value::Null);
                    }
                }
            }
            Some(json!({"context": {"slot": slot}, "value": out}))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::feed::LogsItem;
    use crate::state::AppState;

    async fn ready(st: &Shared) -> (Pubkey, Pubkey) {
        let market = Pubkey::new_unique();
        let vault = Pubkey::new_unique();
        let mut clock = vec![0u8; 40];
        clock[0..8].copy_from_slice(&1000u64.to_le_bytes());
        clock[32..40].copy_from_slice(&1_800_000_000i64.to_le_bytes());
        let mut c = st.cache.write().await;
        c.program_accounts.insert(market, AccountData { lamports: 5, owner: PROGRAM_ID, data: vec![1, 2, 3, 4] });
        c.other_accounts.insert(vault, AccountData { lamports: 9, owner: Pubkey::new_unique(), data: vec![7; 72] });
        c.other_accounts.insert(client::CLOCK_SYSVAR, AccountData { lamports: 1, owner: Pubkey::new_unique(), data: clock });
        c.read_at = Some(Instant::now());
        drop(c);
        st.feed.force_live_for_tests();
        (market, vault)
    }

    #[tokio::test]
    async fn answers_reads_from_memory_only_while_the_feed_is_live() {
        let st = AppState::for_tests();
        let p = json!([PROGRAM_ID.to_string(), {"encoding": "base64", "commitment": "confirmed", "filters": [{"memcmp": {"offset": 1, "bytes": bs58::encode([2u8, 3]).into_string()}}]}]);
        assert!(answer(&st, "getProgramAccountsV2", &p).await.is_none(), "feed down: passed on");
        let (market, vault) = ready(&st).await;
        let r = answer(&st, "getProgramAccountsV2", &p).await.unwrap();
        assert_eq!(r["accounts"][0]["pubkey"], market.to_string());
        assert!(r["paginationKey"].is_null());
        let none = json!([PROGRAM_ID.to_string(), {"encoding": "base64", "filters": [{"dataSize": 99}]}]);
        assert_eq!(answer(&st, "getProgramAccounts", &none).await.unwrap(), json!([]));
        // Finalized, other encodings and other programs go to the provider.
        assert!(answer(&st, "getProgramAccounts", &json!([PROGRAM_ID.to_string(), {"encoding": "base64", "commitment": "finalized"}])).await.is_none());
        assert!(answer(&st, "getProgramAccounts", &json!([PROGRAM_ID.to_string(), {"encoding": "jsonParsed"}])).await.is_none());
        assert!(answer(&st, "getProgramAccounts", &json!([Pubkey::new_unique().to_string(), {"encoding": "base64"}])).await.is_none());

        let m = answer(&st, "getMultipleAccounts", &json!([[client::CLOCK_SYSVAR.to_string(), vault.to_string()], {"encoding": "base64"}])).await.unwrap();
        assert_eq!(m["value"][1]["lamports"], 9);
        let clock = B64.decode(m["value"][0]["data"][0].as_str().unwrap()).unwrap();
        assert!(u64::from_le_bytes(clock[0..8].try_into().unwrap()) >= 1000);
        // An account the gateway doesn't hold: the whole call goes to the provider.
        assert!(answer(&st, "getMultipleAccounts", &json!([[vault.to_string(), Pubkey::new_unique().to_string()], {"encoding": "base64"}])).await.is_none());
        let one = answer(&st, "getAccountInfo", &json!([market.to_string(), {"encoding": "base64", "dataSlice": {"offset": 2, "length": 5}}])).await.unwrap();
        assert_eq!(one["value"]["data"][0], B64.encode([3u8, 4]));
        assert!(answer(&st, "getSlot", &json!([{"commitment": "confirmed"}])).await.unwrap().as_u64().unwrap() >= 1000);
    }

    #[tokio::test]
    async fn waits_for_what_landed_and_reports_statuses_from_the_feed() {
        let st = AppState::for_tests();
        let (market, _) = ready(&st).await;
        st.feed.push(LogsItem { signature: "landed".into(), slot: 77, err: None, logs: vec![] });
        // The accounts don't reflect that transaction yet: no memory answer.
        assert!(answer(&st, "getAccountInfo", &json!([market.to_string(), {"encoding": "base64"}])).await.is_none());
        st.feed.mark_covered(st.feed.arrived());
        assert!(answer(&st, "getAccountInfo", &json!([market.to_string(), {"encoding": "base64"}])).await.is_some());
        let s = answer(&st, "getSignatureStatuses", &json!([["landed", "not-yet"], {"searchTransactionHistory": true}])).await.unwrap();
        assert_eq!(s["value"][0]["slot"], 77);
        assert_eq!(s["value"][0]["confirmationStatus"], "confirmed");
        assert!(s["value"][1].is_null());
    }
}
