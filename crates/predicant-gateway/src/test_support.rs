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

    /// How many times `method` was called.
    pub fn count(&self, method: &str) -> usize {
        self.calls.lock().unwrap().iter().filter(|(m, _)| m == method).count()
    }
}

fn default_result(method: &str) -> Option<Value> {
    Some(match method {
        "getLatestBlockhash" => json!({"context": {"slot": 1}, "value": {"blockhash": "11111111111111111111111111111111", "lastValidBlockHeight": 100}}),
        "sendTransaction" => json!("mock-signature"),
        "getSignatureStatuses" => json!({"context": {"slot": 1}, "value": [{"slot": 1, "confirmations": null, "err": null, "confirmationStatus": "confirmed"}]}),
        "getAccountInfo" => json!({"context": {"slot": 1}, "value": null}),
        "getGenesisHash" => json!(DEVNET_GENESIS),
        "simulateTransaction" => json!({"context": {"slot": 1}, "value": {"err": null, "logs": []}}),
        _ => return None,
    })
}

async fn answer(State(m): State<MockRpc>, Json(req): Json<Value>) -> Json<Value> {
    let method = req["method"].as_str().unwrap_or("").to_string();
    m.calls.lock().unwrap().push((method.clone(), req["params"].clone()));
    let set = m.answers.lock().unwrap().get(&method).cloned();
    Json(match set.or_else(|| default_result(&method)) {
        Some(v) if v.get("__error").is_some() => json!({"jsonrpc": "2.0", "id": 1, "error": {"code": -32002, "message": v["__error"]}}),
        Some(v) => json!({"jsonrpc": "2.0", "id": 1, "result": v}),
        None => json!({"jsonrpc": "2.0", "id": 1, "error": {"code": -32601, "message": format!("mock has no {method}")}}),
    })
}
