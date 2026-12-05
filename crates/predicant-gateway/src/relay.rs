//! A transaction relay for the web app: browsers send signed Predicant
//! transactions, ask for their status and get a recent blockhash here, through
//! the gateway's own RPC, instead of Solana's public endpoint (which often
//! answers 429). It forwards only transactions whose every instruction calls a
//! program the app uses, so its RPC allowance goes to Predicant traffic. Agent
//! budgets (Swig smart wallets owned by a passkey) are carried too: the Swig
//! instructions the app sends, a secp256r1 signature check right before one,
//! and Swig-signed instructions that call only programs the relay carries
//! anyway (see `swig_refusal`). It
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
const SECP256R1: Pubkey = Pubkey::from_str_const("Secp256r1SigVerify1111111111111111111111111");
const MEMO: Pubkey = Pubkey::from_str_const("MemoSq4gqABAXKb96qnH8TysNcWxMyWCqXgDLGmfcHr");
const SWIG: Pubkey = Pubkey::from_str_const("swigypWHEksbC64pWKwah1WTeh9JXwx8H1rJHLdbQMB");

/// The programs a relayed transaction may call directly. Swig and the secp256r1
/// precompile are also carried, under the narrower rules in `swig_refusal`.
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
    ]
    .contains(program)
}

/// The programs a Swig wallet may call through a relayed SignV2: the same ones
/// the relay carries directly, less those that can't be called from a program.
/// Wrapping an instruction in Swig never widens what the relay carries.
fn allowed_inside_swig(program: &Pubkey) -> bool {
    allowed(program) && ![COMPUTE_BUDGET, ED25519].contains(program)
}

// Swig instructions the agent-budget page and agent tool send (swig-wallet's
// program/src/instruction.rs). Anything else Swig does (sub-accounts, asset
// transfers, closing, authority updates) is not relayed.
const SWIG_CREATE_V1: u16 = 0;
const SWIG_ADD_AUTHORITY_V1: u16 = 1;
const SWIG_REMOVE_AUTHORITY_V1: u16 = 2;
const SWIG_CREATE_SESSION_V1: u16 = 5;
const SWIG_SIGN_V2: u16 = 11;
/// SignV2Args: u16 discriminator, u16 instruction_payload_len, u32 role_id.
const SWIG_SIGN_V2_ARGS: usize = 8;

/// Why a Swig instruction isn't relayed, or None when it is. `accounts` are the
/// instruction's account indexes into the transaction's keys.
fn swig_refusal(keys: &[Pubkey], accounts: &[u8], data: &[u8]) -> Option<String> {
    let Some(kind) = data.get(..2).map(|b| u16::from_le_bytes([b[0], b[1]])) else {
        return Some("a Swig instruction the relay can't read".into());
    };
    match kind {
        SWIG_CREATE_V1 | SWIG_ADD_AUTHORITY_V1 | SWIG_REMOVE_AUTHORITY_V1 | SWIG_CREATE_SESSION_V1 => None,
        SWIG_SIGN_V2 => {
            let bad = || Some("a Swig sign instruction the relay can't read".to_string());
            let Some(len) = data.get(2..4).map(|b| u16::from_le_bytes([b[0], b[1]]) as usize) else { return bad() };
            let Some(payload) = data.get(SWIG_SIGN_V2_ARGS..SWIG_SIGN_V2_ARGS + len) else { return bad() };
            // Compact instructions, as Swig's InstructionIterator reads them:
            // [u8 count] then per instruction [u8 program (index into this
            // instruction's accounts)] [u8 n] [n account indexes] [u16 data len] [data].
            let Some((&count, mut rest)) = payload.split_first() else { return bad() };
            if count == 0 {
                return bad();
            }
            for _ in 0..count {
                let Some(program) = rest.first().and_then(|&i| accounts.get(i as usize)).and_then(|&k| keys.get(k as usize)) else { return bad() };
                if !allowed_inside_swig(program) {
                    return Some(format!("the relay only carries Swig wallets acting on Predicant (this one calls {program})"));
                }
                let Some(&n) = rest.get(1) else { return bad() };
                let at = 2 + n as usize;
                let Some(dl) = rest.get(at..at + 2).map(|b| u16::from_le_bytes([b[0], b[1]]) as usize) else { return bad() };
                let Some(next) = rest.get(at + 2 + dl..) else { return bad() };
                rest = next;
            }
            None
        }
        other => Some(format!("the relay doesn't carry Swig instruction {other}")),
    }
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
    let program = |i: usize| tx.ixs.get(i).and_then(|(p, _, _)| tx.keys.get(*p as usize));
    for (i, (prog, accounts, data)) in tx.ixs.iter().enumerate() {
        let not_ours = |why: String| Some((StatusCode::UNPROCESSABLE_ENTITY, format!("{why}; send this one through RPC")));
        match tx.keys.get(*prog as usize) {
            Some(p) if allowed(p) => {}
            Some(p) if *p == SWIG => {
                if let Some(why) = swig_refusal(&tx.keys, accounts, data) {
                    return not_ours(why);
                }
            }
            // A passkey's signature check. Swig reads it from the instruction just before its own.
            Some(p) if *p == SECP256R1 => {
                if program(i + 1) != Some(&SWIG) {
                    return not_ours("the relay carries a secp256r1 signature check only for the Swig instruction after it".into());
                }
            }
            Some(p) => return not_ours(format!("the relay only carries Predicant transactions (it doesn't call {p})")),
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

    /// A signed legacy transaction from instructions given as (program, accounts, data), all keys listed in order.
    fn wire_ixs(ixs: &[(Pubkey, Vec<Pubkey>, Vec<u8>)]) -> Vec<u8> {
        let payer = Pubkey::new_unique();
        let mut keys = vec![payer];
        let index = |k: &Pubkey, keys: &mut Vec<Pubkey>| match keys.iter().position(|x| x == k) {
            Some(i) => i as u8,
            None => {
                keys.push(*k);
                (keys.len() - 1) as u8
            }
        };
        let compiled: Vec<(u8, Vec<u8>, Vec<u8>)> =
            ixs.iter().map(|(p, accts, data)| (index(p, &mut keys), accts.iter().map(|a| index(a, &mut keys)).collect(), data.clone())).collect();
        let mut m = vec![1u8, 0, 0, keys.len() as u8];
        for k in &keys {
            m.extend_from_slice(k.as_ref());
        }
        m.extend_from_slice(&[7u8; 32]);
        m.push(compiled.len() as u8);
        for (p, accts, data) in compiled {
            m.push(p);
            m.push(accts.len() as u8);
            m.extend_from_slice(&accts);
            assert!(data.len() < 128, "short_u16 test helper");
            m.push(data.len() as u8);
            m.extend_from_slice(&data);
        }
        let mut w = vec![1u8];
        w.extend_from_slice(&[9u8; 64]);
        w.extend_from_slice(&m);
        w
    }

    /// Swig SignV2 data wrapping `inner` (program index, account indexes, data), indexes into the Swig instruction's accounts.
    fn sign_v2(inner: &[(u8, Vec<u8>, Vec<u8>)], authority_payload: &[u8]) -> Vec<u8> {
        let mut payload = vec![inner.len() as u8];
        for (p, accts, data) in inner {
            payload.push(*p);
            payload.push(accts.len() as u8);
            payload.extend_from_slice(accts);
            payload.extend_from_slice(&(data.len() as u16).to_le_bytes());
            payload.extend_from_slice(data);
        }
        let mut d = SWIG_SIGN_V2.to_le_bytes().to_vec();
        d.extend_from_slice(&(payload.len() as u16).to_le_bytes());
        d.extend_from_slice(&3u32.to_le_bytes());
        d.extend_from_slice(&payload);
        d.extend_from_slice(authority_payload);
        d
    }

    fn swig_ix(kind: u16) -> Vec<u8> {
        let mut d = kind.to_le_bytes().to_vec();
        d.extend_from_slice(&[0u8; 14]);
        d
    }

    fn unprocessable(w: &[u8]) -> String {
        let (code, why) = refusal(w).expect("refused");
        assert_eq!(code, StatusCode::UNPROCESSABLE_ENTITY, "{why}");
        why
    }

    #[test]
    fn carries_passkey_approvals_with_their_signature_check() {
        let (swig, wallet) = (Pubkey::new_unique(), Pubkey::new_unique());
        let sys = anchor_lang::system_program::ID;
        for kind in [SWIG_CREATE_V1, SWIG_ADD_AUTHORITY_V1, SWIG_REMOVE_AUTHORITY_V1, SWIG_CREATE_SESSION_V1] {
            let w = wire_ixs(&[(COMPUTE_BUDGET, vec![], vec![2, 0, 0, 0, 0]), (SECP256R1, vec![], vec![1, 0]), (SWIG, vec![swig, wallet, sys], swig_ix(kind))]);
            assert_eq!(refusal(&w), None, "Swig instruction {kind}");
        }
        // The signature check must be the one Swig reads: right before a Swig instruction.
        let w = wire_ixs(&[(SECP256R1, vec![], vec![1, 0]), (predicant::ID, vec![], vec![1])]);
        assert!(unprocessable(&w).contains("secp256r1"));
        let w = wire_ixs(&[(predicant::ID, vec![], vec![1]), (SECP256R1, vec![], vec![1, 0])]);
        assert!(unprocessable(&w).contains("secp256r1"));
        // Swig's other instructions are not carried.
        for kind in [3u16, 4, 6, 7, 9, 10, 12, 13, 14, 15, 16, 17, 18, 20, 25, 26, 99] {
            let w = wire_ixs(&[(SWIG, vec![swig, wallet, sys], swig_ix(kind))]);
            assert!(unprocessable(&w).contains("Swig instruction"), "{kind}");
        }
        let w = wire_ixs(&[(SWIG, vec![swig], vec![SWIG_CREATE_V1 as u8])]);
        assert!(refusal(&w).is_some(), "too short to name a Swig instruction");
    }

    #[test]
    fn carries_swig_signed_instructions_only_for_programs_it_carries_anyway() {
        let (swig, wallet, market, usdc) = (Pubkey::new_unique(), Pubkey::new_unique(), Pubkey::new_unique(), Pubkey::new_unique());
        let sys = anchor_lang::system_program::ID;
        let sysvar_ix = Pubkey::from_str_const("Sysvar1nstructions1111111111111111111111111");
        // An agent's order: Swig's accounts, then the inner instruction's (Predicant at index 3).
        let accts = vec![swig, wallet, sys, predicant::ID, market, usdc];
        let order = sign_v2(&[(3, vec![1, 4, 5], vec![0xaa; 24])], &[0]);
        assert_eq!(refusal(&wire_ixs(&[(SWIG, accts.clone(), order)])), None);
        // The owner moving USDC back with a passkey: a token transfer inside Swig, after the signature check.
        let accts = vec![swig, wallet, sys, sysvar_ix, predicant_sdk::TOKEN_PROGRAM, usdc, market];
        let withdraw = sign_v2(&[(4, vec![5, 6, 1], vec![12, 1, 0, 0, 0, 0, 0, 0, 0, 6])], &[0u8; 30]);
        let w = wire_ixs(&[(predicant_sdk::ATA_PROGRAM, vec![], vec![1]), (SECP256R1, vec![], vec![1, 0]), (SWIG, accts.clone(), withdraw)]);
        assert_eq!(refusal(&w), None);
        // Two inner instructions, the second calling some other program: refused.
        let other = Pubkey::new_unique();
        let accts = vec![swig, wallet, sys, predicant::ID, other];
        let two = sign_v2(&[(3, vec![1], vec![1, 2]), (4, vec![1], vec![3])], &[]);
        assert!(unprocessable(&wire_ixs(&[(SWIG, accts.clone(), two)])).contains(&other.to_string()));
        // Programs that can't run inside Swig, and Swig itself, are refused there.
        for p in [COMPUTE_BUDGET, ED25519, SECP256R1, SWIG] {
            let accts = vec![swig, wallet, sys, p];
            assert!(refusal(&wire_ixs(&[(SWIG, accts, sign_v2(&[(3, vec![], vec![1])], &[]))])).is_some(), "{p}");
        }
        // Payloads that don't parse are refused rather than guessed at.
        let accts = vec![swig, wallet, sys, predicant::ID];
        let mut short = sign_v2(&[(3, vec![1], vec![1, 2, 3])], &[]);
        short.truncate(short.len() - 2);
        assert!(unprocessable(&wire_ixs(&[(SWIG, accts.clone(), short)])).contains("can't read"));
        let mut lying = sign_v2(&[(3, vec![1], vec![1])], &[]);
        lying[8] = 2; // claims two instructions, holds one
        assert!(unprocessable(&wire_ixs(&[(SWIG, accts.clone(), lying)])).contains("can't read"));
        let out_of_range = sign_v2(&[(9, vec![1], vec![1])], &[]);
        assert!(unprocessable(&wire_ixs(&[(SWIG, accts.clone(), out_of_range)])).contains("can't read"));
        let empty = sign_v2(&[], &[]);
        assert!(unprocessable(&wire_ixs(&[(SWIG, accts, empty)])).contains("can't read"));
    }

    async fn relay_with(answers: &[(&str, Value)]) -> (Shared, crate::test_support::MockRpc) {
        use crate::state::{AppState, Config};
        let rpc = crate::test_support::MockRpc::start(answers).await;
        let cfg = Config { cluster: "devnet".into(), collateral_mint: None, x402_pay_to: None, x402_price: 0, known: Default::default(), test_keys: Default::default() };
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
