//! A transaction relay for the web app: browsers send signed Predicant
//! transactions, ask for their status and get a recent blockhash here, through
//! the gateway's own RPC, instead of Solana's public endpoint (which often
//! answers 429). It forwards only transactions whose every instruction calls a
//! program the app uses, so its RPC allowance goes to Predicant traffic. It
//! signs nothing and holds nothing: RPC checks the signatures, and a
//! transaction it won't carry can still be sent anywhere else (422 says so).

use anchor_lang::prelude::Pubkey;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use base64::Engine;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::state::Shared;

/// Solana's largest wire transaction.
const MAX_WIRE: usize = 1232;
/// Statuses asked for in one request.
const MAX_STATUSES: usize = 32;

const COMPUTE_BUDGET: Pubkey = Pubkey::from_str_const("ComputeBudget111111111111111111111111111111");
const ED25519: Pubkey = Pubkey::from_str_const("Ed25519SigVerify111111111111111111111111111");
const MEMO: Pubkey = Pubkey::from_str_const("MemoSq4gqABAXKb96qnH8TysNcWxMyWCqXgDLGmfcHr");
const SWIG: Pubkey = Pubkey::from_str_const("swigypWHEksbC64pWKwah1WTeh9JXwx8H1rJHLdbQMB");

/// The programs a relayed transaction may call.
fn allowed(program: &Pubkey) -> bool {
    [
        predicant::ID,
        predicant_badges::ID,
        predicant_sdk::TOKEN_PROGRAM,
        predicant_sdk::TOKEN_2022_PROGRAM,
        predicant_sdk::ATA_PROGRAM,
        predicant_sdk::PYTH_RECEIVER,
        anchor_lang::system_program::ID,
        COMPUTE_BUDGET,
        ED25519,
        MEMO,
        SWIG,
    ]
    .contains(program)
}

fn reply(code: StatusCode, v: Value) -> Response {
    (code, Json(v)).into_response()
}

/// Why this wire transaction isn't relayed, or None when it is.
pub(crate) fn refusal(wire: &[u8]) -> Option<(StatusCode, String)> {
    if wire.len() > MAX_WIRE {
        return Some((StatusCode::BAD_REQUEST, format!("a transaction is at most {MAX_WIRE} bytes")));
    }
    let Some(tx) = crate::x402::parse_tx(wire) else {
        // Unparseable here includes v0 with lookup tables: valid, just not ours to carry.
        return Some((StatusCode::UNPROCESSABLE_ENTITY, "the relay carries legacy or v0 transactions without lookup tables; send this one through RPC".into()));
    };
    if tx.sig_count == 0 || tx.sigs.iter().all(|s| s.iter().all(|b| *b == 0)) {
        return Some((StatusCode::BAD_REQUEST, "the transaction isn't signed".into()));
    }
    if tx.ixs.is_empty() {
        return Some((StatusCode::BAD_REQUEST, "the transaction has no instructions".into()));
    }
    for (prog, _, _) in &tx.ixs {
        match tx.keys.get(*prog as usize) {
            Some(p) if allowed(p) => {}
            Some(p) => return Some((StatusCode::UNPROCESSABLE_ENTITY, format!("the relay only carries Predicant transactions (it doesn't call {p}); send this one through RPC"))),
            None => return Some((StatusCode::BAD_REQUEST, "an instruction names a program outside the account list".into())),
        }
    }
    None
}

#[derive(Deserialize)]
pub struct SendBody {
    transaction: String,
}

/// `POST /v1/tx/send {transaction: base64}` → `{signature}`.
pub async fn send(State(st): State<Shared>, Json(b): Json<SendBody>) -> Response {
    let Ok(wire) = base64::engine::general_purpose::STANDARD.decode(b.transaction.trim()) else {
        return reply(StatusCode::BAD_REQUEST, json!({"error": "transaction is not base64"}));
    };
    if let Some((code, why)) = refusal(&wire) {
        return reply(code, json!({"error": why}));
    }
    match st.rpc.send_transaction(&wire).await {
        Ok(sig) => reply(StatusCode::OK, json!({"signature": sig})),
        // The app re-sends the same signed transaction every few seconds until it
        // is confirmed (the RPC doesn't retry: maxRetries 0). Once one copy has
        // landed, the RPC's preflight answers "already been processed": that is
        // the signature the app is waiting for, not a failure.
        Err(e) if already_processed(&e) => match first_signature(&wire) {
            Some(sig) => reply(StatusCode::OK, json!({"signature": sig, "already_processed": true})),
            None => reply(StatusCode::BAD_GATEWAY, json!({"error": e.to_string()})),
        },
        Err(e) => {
            record_failure(&st, &e);
            reply(StatusCode::BAD_GATEWAY, json!({"error": e.to_string()}))
        }
    }
}

/// The RPC refused a send because this very transaction has already been
/// processed (TransactionError::AlreadyProcessed, in the preflight's words).
fn already_processed(e: &predicant_sdk::rpc::RpcError) -> bool {
    let s = e.to_string();
    s.contains("already been processed") || s.contains("AlreadyProcessed")
}

/// A wire transaction's signature (its first, the fee payer's), in base58.
fn first_signature(wire: &[u8]) -> Option<String> {
    let tx = crate::x402::parse_tx(wire)?;
    tx.sigs.first().filter(|s| s.iter().any(|b| *b != 0)).map(|s| bs58::encode(s).into_string())
}

/// A relayed send that failed goes in the event log (token only): the program's
/// error name when there is one, else the RPC's message, masked and cut.
fn record_failure(st: &Shared, e: &predicant_sdk::rpc::RpcError) {
    let logs = match e {
        predicant_sdk::rpc::RpcError::Rpc { logs, .. } => logs.join("\n"),
        _ => String::new(),
    };
    let name = crate::telemetry::program_error_name(&logs).or_else(|| crate::telemetry::program_error_name(&e.to_string()));
    let why = name.clone().unwrap_or_else(|| crate::telemetry::sanitize(&e.to_string()));
    let ev = crate::opsevents::Event::gateway("relay_send_failed", "warn", &format!("A relayed transaction was refused: {why}"), Some(json!({"error_name": name})));
    crate::opsevents::record(st, ev);
}

#[derive(Deserialize)]
pub struct StatusBody {
    signatures: Vec<String>,
}

/// `POST /v1/tx/status {signatures}` → `{statuses}`, as getSignatureStatuses gives them
/// (`{slot, confirmations, err, confirmationStatus}` or null), plus snake_case
/// `confirmation_status` for convenience.
pub async fn status(State(st): State<Shared>, Json(b): Json<StatusBody>) -> Response {
    if b.signatures.is_empty() || b.signatures.len() > MAX_STATUSES {
        return reply(StatusCode::BAD_REQUEST, json!({"error": format!("ask for 1 to {MAX_STATUSES} signatures")}));
    }
    // A signature is 64 bytes in base58: 87 or 88 characters (fewer only with leading zero bytes).
    let base58 = |s: &str| (32..=88).contains(&s.len()) && s.bytes().all(|c| c.is_ascii_alphanumeric() && !b"0OIl".contains(&c));
    if !b.signatures.iter().all(|s| base58(s)) {
        return reply(StatusCode::BAD_REQUEST, json!({"error": "a signature isn't a base58 transaction signature"}));
    }
    match st.rpc.call("getSignatureStatuses", json!([b.signatures, {"searchTransactionHistory": false}])).await {
        Ok(r) => {
            let mut statuses = r.get("value").cloned().unwrap_or(Value::Array(vec![]));
            if let Some(list) = statuses.as_array_mut() {
                for s in list.iter_mut().filter(|s| s.is_object()) {
                    let c = s.get("confirmationStatus").cloned().unwrap_or(Value::Null);
                    s["confirmation_status"] = c;
                }
            }
            reply(StatusCode::OK, json!({"statuses": statuses, "slot": r.pointer("/context/slot")}))
        }
        Err(e) => reply(StatusCode::BAD_GATEWAY, json!({"error": e.to_string()})),
    }
}

/// `GET /v1/blockhash` → `{blockhash, last_valid_block_height}` at "confirmed".
pub async fn blockhash(State(st): State<Shared>) -> Response {
    match st.rpc.latest_blockhash().await {
        Ok((h, lvbh)) => reply(StatusCode::OK, json!({"blockhash": h.to_string(), "last_valid_block_height": lvbh})),
        Err(e) => reply(StatusCode::BAD_GATEWAY, json!({"error": e.to_string()})),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A legacy transaction with one signature slot and the given programs, one instruction each.
    fn wire(programs: &[Pubkey], signed: bool) -> Vec<u8> {
        let payer = Pubkey::new_unique();
        let mut keys = vec![payer];
        keys.extend_from_slice(programs);
        let mut m = vec![1u8, 0, programs.len() as u8, keys.len() as u8];
        for k in &keys {
            m.extend_from_slice(k.as_ref());
        }
        m.extend_from_slice(&[7u8; 32]); // blockhash
        m.push(programs.len() as u8);
        for i in 0..programs.len() {
            m.extend_from_slice(&[(i + 1) as u8, 1, 0, 1, 42]);
        }
        let mut w = vec![1u8];
        w.extend_from_slice(&[if signed { 9 } else { 0 }; 64]);
        w.extend_from_slice(&m);
        w
    }

    #[test]
    fn carries_signed_predicant_transactions_only() {
        assert_eq!(refusal(&wire(&[predicant::ID, COMPUTE_BUDGET], true)), None);
        assert_eq!(refusal(&wire(&[predicant_badges::ID, ED25519, predicant_sdk::ATA_PROGRAM], true)), None);
        assert_eq!(refusal(&wire(&[anchor_lang::system_program::ID], true)), None, "a donation is a plain transfer");
        let (code, why) = refusal(&wire(&[predicant::ID, Pubkey::new_unique()], true)).unwrap();
        assert_eq!(code, StatusCode::UNPROCESSABLE_ENTITY, "{why}");
        assert_eq!(refusal(&wire(&[predicant::ID], false)).map(|r| r.0), Some(StatusCode::BAD_REQUEST));
        assert_eq!(refusal(&[0u8; 1300]).map(|r| r.0), Some(StatusCode::BAD_REQUEST));
        assert_eq!(refusal(b"junk").map(|r| r.0), Some(StatusCode::UNPROCESSABLE_ENTITY));
    }

    async fn relay_with(answers: &[(&str, Value)]) -> (Shared, crate::test_support::MockRpc) {
        use crate::state::{AppState, Config};
        let rpc = crate::test_support::MockRpc::start(answers).await;
        let cfg = Config { cluster: "devnet".into(), collateral_mint: None, x402_pay_to: None, x402_price: 0, known: Default::default() };
        (std::sync::Arc::new(AppState::new(cfg, predicant_sdk::rpc::Rpc::new(&rpc.url), None, 16, None, None)), rpc)
    }

    async fn body(r: Response) -> (StatusCode, Value) {
        let code = r.status();
        let bytes = axum::body::to_bytes(r.into_body(), 1 << 16).await.unwrap();
        (code, serde_json::from_slice(&bytes).unwrap())
    }

    /// The app re-sends a signed transaction until it is confirmed: a copy that
    /// already landed must come back as its signature, not as an error.
    #[tokio::test]
    async fn a_resend_of_a_landed_transaction_answers_with_its_signature() {
        let w = wire(&[predicant::ID], true);
        let sig = bs58::encode([9u8; 64]).into_string();
        let send_it = |st: Shared| send(State(st), Json(SendBody { transaction: base64::engine::general_purpose::STANDARD.encode(&w) }));

        let (st, rpc) = relay_with(&[("sendTransaction", json!(sig))]).await;
        assert_eq!(body(send_it(st.clone()).await).await, (StatusCode::OK, json!({"signature": sig})));
        rpc.set("sendTransaction", json!({"__error": "Transaction simulation failed: This transaction has already been processed"}));
        let (code, v) = body(send_it(st.clone()).await).await;
        assert_eq!(code, StatusCode::OK, "{v}");
        assert_eq!(v["signature"], json!(sig));
        assert_eq!(rpc.count("sendTransaction"), 2);

        // Any other refusal is still passed on (and an expired blockhash tells the app to stop).
        rpc.set("sendTransaction", json!({"__error": "Transaction simulation failed: Blockhash not found"}));
        let (code, v) = body(send_it(st).await).await;
        assert_eq!(code, StatusCode::BAD_GATEWAY);
        assert!(v["error"].as_str().unwrap().contains("Blockhash not found"), "{v}");
    }
}
