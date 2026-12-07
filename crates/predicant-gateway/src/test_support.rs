//! Test helpers: a fake Solana JSON-RPC server on 127.0.0.1 that answers the
//! few methods the faucet and x402 use and records every call.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use axum::extract::State;
use axum::routing::post;
use axum::{Json, Router};
use serde_json::{json, Value};

pub const DEVNET_GENESIS: &str = "EtWTRABZaYq6iMfeYKouRu166VU2xqa1wcaWoxPkrZBG";

#[derive(Clone, Default)]
pub struct MockRpc {
    pub url: String,
    calls: Arc<Mutex<Vec<(String, Value)>>>,
    answers: Arc<Mutex<HashMap<String, Value>>>,
}

impl MockRpc {
    /// Start one. `answers` replaces the default result of a method; a value
    /// `{"__error": "..."}` answers with a JSON-RPC error instead.
    pub async fn start(answers: &[(&str, Value)]) -> MockRpc {
        let mock = MockRpc { answers: Arc::new(Mutex::new(answers.iter().map(|(k, v)| (k.to_string(), v.clone())).collect())), ..Default::default() };
        let app = Router::new().route("/", post(answer)).with_state(mock.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        MockRpc { url, ..mock }
    }

    /// Replace a method's answer from now on (as `start` takes them). A key
    /// `"getTransaction:<signature>"` answers that one signature.
    pub fn set(&self, method: &str, answer: Value) {
        self.answers.lock().unwrap().insert(method.to_string(), answer);
    }

    /// Serve `account` (an RPC account object) for `key` in getMultipleAccounts
    /// and getAccountInfo, unless the method has an answer of its own.
    pub fn set_account(&self, key: &anchor_lang::prelude::Pubkey, account: Value) {
        self.answers.lock().unwrap().insert(format!("account:{key}"), account);
    }

    /// How many times `method` was called.
    pub fn count(&self, method: &str) -> usize {
        self.calls.lock().unwrap().iter().filter(|(m, _)| m == method).count()
    }
}

fn default_result(method: &str, params: &Value) -> Option<Value> {
    Some(match method {
        // No such accounts: one null per address asked for.
        "getMultipleAccounts" => json!({"context": {"slot": 1}, "value": vec![Value::Null; params[0].as_array().map_or(0, |a| a.len())]}),
        "getLatestBlockhash" => json!({"context": {"slot": 1}, "value": {"blockhash": "11111111111111111111111111111111", "lastValidBlockHeight": 100}}),
        "sendTransaction" => json!("mock-signature"),
        "getSignatureStatuses" => json!({"context": {"slot": 1}, "value": [{"slot": 1, "confirmations": null, "err": null, "confirmationStatus": "confirmed"}]}),
        "getAccountInfo" => json!({"context": {"slot": 1}, "value": null}),
        "getGenesisHash" => json!(DEVNET_GENESIS),
        "simulateTransaction" => json!({"context": {"slot": 1}, "value": {"err": null, "logs": []}}),
        _ => return None,
    })
}

/// getMultipleAccounts and getAccountInfo from accounts given with `set_account` (None when none were).
fn by_account(m: &MockRpc, method: &str, params: &Value) -> Option<Value> {
    let answers = m.answers.lock().unwrap();
    if !answers.keys().any(|k| k.starts_with("account:")) {
        return None;
    }
    let one = |k: &Value| answers.get(&format!("account:{}", k.as_str().unwrap_or(""))).cloned().unwrap_or(Value::Null);
    match method {
        "getMultipleAccounts" => Some(json!({"context": {"slot": 1}, "value": params[0].as_array().map(|a| a.iter().map(one).collect::<Vec<_>>()).unwrap_or_default()})),
        "getAccountInfo" => Some(json!({"context": {"slot": 1}, "value": one(&params[0])})),
        _ => None,
    }
}

async fn answer(State(m): State<MockRpc>, Json(req): Json<Value>) -> Json<Value> {
    let method = req["method"].as_str().unwrap_or("").to_string();
    m.calls.lock().unwrap().push((method.clone(), req["params"].clone()));
    let set = {
        let answers = m.answers.lock().unwrap();
        // A per-signature answer first (getTransaction), then the method's.
        let by_param = req["params"][0].as_str().and_then(|p| answers.get(&format!("{method}:{p}")).cloned());
        by_param.or_else(|| answers.get(&method).cloned())
    };
    let set = set.or_else(|| by_account(&m, &method, &req["params"]));
    Json(match set.or_else(|| default_result(&method, &req["params"])) {
        Some(v) if v.get("__error").is_some() => json!({"jsonrpc": "2.0", "id": 1, "error": {"code": -32002, "message": v["__error"]}}),
        Some(v) => json!({"jsonrpc": "2.0", "id": 1, "result": v}),
        None => json!({"jsonrpc": "2.0", "id": 1, "error": {"code": -32601, "message": format!("mock has no {method}")}}),
    })
}

/// A market account of all zeros (every field at its default), to set fields on.
pub fn zeroed_market() -> predicant_sdk::Market {
    use anchor_lang::{AnchorDeserialize, Space};
    let zeros = vec![0u8; predicant_sdk::Market::INIT_SPACE + 64];
    predicant_sdk::Market::deserialize(&mut &zeros[..]).expect("zeroed market")
}
