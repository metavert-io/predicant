//! x402 V2 paid endpoint (self-facilitated, `exact` scheme on Solana).
//!
//! Everything a trader needs is free. A gateway operator may charge for bulk
//! data: the full fill-by-fill history of a market. The server answers 402
//! with a `PAYMENT-REQUIRED` header; the client retries with a
//! `PAYMENT-SIGNATURE` header carrying a transaction that transfers the exact
//! amount of USDC to the operator. The gateway checks that transaction does
//! nothing else, co-signs as fee payer if asked to, submits it, and serves the
//! data with a `PAYMENT-RESPONSE` header.
//!
//! A payment buys one resource once. Each 402 carries a fresh nonce, signed by
//! the gateway for that resource and valid for a few minutes; the payment
//! transaction must carry it in a Memo instruction. Used payment signatures
//! are recorded (in MongoDB when configured, else in memory), so a payment
//! can't be replayed for another market, by another client, or again.

use std::collections::{HashMap, HashSet};

use anchor_lang::prelude::Pubkey;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use base64::{engine::general_purpose::STANDARD as B64, Engine};
use hmac::{Hmac, Mac};
use predicant_sdk::{pda, TOKEN_PROGRAM};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use solana_keypair::Keypair;
use solana_signer::Signer;
use tokio::sync::Mutex;

use crate::limits::Client;
use crate::state::Shared;

/// How long a payment nonce stays valid.
pub const NONCE_MAX_AGE_SECS: u64 = 300;
/// Payments verified or submitted at once (one per payer).
pub const MAX_IN_FLIGHT: usize = 4;

pub struct X402 {
    pub fee_payer: Option<Keypair>,
    /// Payments seen by this process, by transaction signature.
    pub used: Mutex<HashMap<String, Payment>>,
    /// Key that signs nonces: PREDICANT_X402_NONCE_KEY (so several gateways
    /// agree), else random per process.
    key: [u8; 32],
    in_flight: std::sync::Mutex<HashSet<Pubkey>>,
}

impl X402 {
    pub fn new(fee_payer: Option<Keypair>) -> X402 {
        let key = match std::env::var("PREDICANT_X402_NONCE_KEY") {
            Ok(k) if !k.trim().is_empty() => Sha256::digest(k.trim().as_bytes()).into(),
            _ => {
                let mut k = [0u8; 32];
                getrandom::getrandom(&mut k).expect("system randomness");
                k
            }
        };
        X402 { fee_payer, used: Mutex::new(HashMap::new()), key, in_flight: Default::default() }
    }

    /// A nonce for `resource` at `now`: "<unix secs>.<mac>".
    pub fn nonce(&self, resource: &str, now: u64) -> String {
        format!("{now}.{}", hex::encode(&self.mac(resource, now)[..16]))
    }

    fn mac(&self, resource: &str, ts: u64) -> Vec<u8> {
        let mut m = <Hmac<Sha256> as Mac>::new_from_slice(&self.key).expect("any key length");
        m.update(format!("x402|{resource}|{ts}").as_bytes());
        m.finalize().into_bytes().to_vec()
    }

    /// Check a nonce was issued by this gateway for `resource` and is still fresh.
    pub fn check_nonce(&self, resource: &str, nonce: &str, now: u64) -> Result<(), String> {
        let (ts, mac) = nonce.split_once('.').ok_or("the payment memo is not a nonce from this gateway")?;
        let ts: u64 = ts.parse().map_err(|_| "the payment memo is not a nonce from this gateway")?;
        let mac = hex::decode(mac).map_err(|_| "the payment memo is not a nonce from this gateway")?;
        let mut m = <Hmac<Sha256> as Mac>::new_from_slice(&self.key).expect("any key length");
        m.update(format!("x402|{resource}|{ts}").as_bytes());
        if mac.len() != 16 || m.verify_truncated_left(&mac).is_err() {
            return Err("the payment's nonce was not issued for this resource".into());
        }
        if ts > now + 5 || now - ts > NONCE_MAX_AGE_SECS {
            return Err(format!("the payment's nonce has expired (they last {NONCE_MAX_AGE_SECS} s); ask again for a fresh one"));
        }
        Ok(())
    }

    /// Hold a place for one payment from `payer`, or None if too many are in flight.
    fn enter(&self, payer: Pubkey) -> Option<InFlight<'_>> {
        let mut s = self.in_flight.lock().unwrap_or_else(|e| e.into_inner());
        if s.len() >= MAX_IN_FLIGHT || !s.insert(payer) {
            return None;
        }
        Some(InFlight(self, payer))
    }
}

struct InFlight<'a>(&'a X402, Pubkey);

impl Drop for InFlight<'_> {
    fn drop(&mut self) {
        self.0.in_flight.lock().unwrap_or_else(|e| e.into_inner()).remove(&self.1);
    }
}

/// One payment as recorded: what it bought, for whom, and whether it was served.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Payment {
    #[serde(rename = "_id")]
    pub signature: String,
    pub resource: String,
    pub payer: String,
    pub client: String,
    pub ts: i64,
    pub served: bool,
}

/// Most the gateway will pay as fee payer: a compute-unit limit and price cap.
const MAX_CU_LIMIT: u32 = 200_000;
const MAX_CU_PRICE_MICRO_LAMPORTS: u64 = 50_000;

const COMPUTE_BUDGET: Pubkey = Pubkey::from_str_const("ComputeBudget111111111111111111111111111111");
pub const MEMO_PROGRAM: Pubkey = Pubkey::from_str_const("MemoSq4gqABAXKb96qnH8TysNcWxMyWCqXgDLGmfcHr");
const MEMO_V1: Pubkey = Pubkey::from_str_const("Memo1UhkJRfHyvLMcVucJwxXeuD728EqVDDwQDxFMNo");

pub fn network(cluster: &str) -> &'static str {
    if cluster.to_ascii_lowercase().contains("mainnet") {
        "solana:5eykt4UsFv8P8NJdTREpY1vzqKqZKvdp"
    } else {
        "solana:EtWTRABZaYq6iMfeYKouRu166VU2xqa1"
    }
}

fn unix_now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

fn requirements(st: &Shared, x: &X402, resource: &str, now: u64) -> Option<Value> {
    let pay_to = st.cfg.x402_pay_to?;
    let asset = st.cfg.collateral_mint?;
    let nonce = x.nonce(resource, now);
    let mut extra = json!({
        "name": "USDC",
        "decimals": 6,
        // Put `memo` in a Memo instruction of the payment: it binds the payment to this resource.
        "nonce": nonce,
        "memo": nonce,
        "memoProgram": MEMO_PROGRAM.to_string(),
        "nonceMaxAgeSeconds": NONCE_MAX_AGE_SECS,
    });
    if let Some(fp) = &x.fee_payer {
        extra["feePayer"] = json!(fp.pubkey().to_string());
    }
    Some(json!({
        "x402Version": 2,
        "error": "Payment required",
        "resource": {"url": resource, "description": "Complete fill-by-fill history of a Predicant market", "mimeType": "application/json"},
        "accepts": [{
            "scheme": "exact",
            "network": network(&st.cfg.cluster),
            "amount": st.cfg.x402_price.to_string(),
            "asset": asset.to_string(),
            "payTo": pay_to.to_string(),
            "maxTimeoutSeconds": 60,
            "extra": extra,
        }],
    }))
}

/// A parsed legacy or v0 transaction (address lookup tables are not accepted).
pub(crate) struct ParsedTx {
    pub(crate) sig_count: usize,
    pub(crate) sigs: Vec<[u8; 64]>,
    pub(crate) message: Vec<u8>,
    pub(crate) keys: Vec<Pubkey>,
    /// (program index, account indexes, data)
    pub(crate) ixs: Vec<(u8, Vec<u8>, Vec<u8>)>,
}

fn short_u16(b: &[u8], i: &mut usize) -> Option<usize> {
    let mut v = 0usize;
    for shift in [0, 7, 14] {
        let byte = *b.get(*i)?;
        *i += 1;
        v |= ((byte & 0x7f) as usize) << shift;
        if byte & 0x80 == 0 {
            return Some(v);
        }
    }
    None
}

pub(crate) fn parse_tx(wire: &[u8]) -> Option<ParsedTx> {
    let mut i = 0;
    let n = short_u16(wire, &mut i)?;
    let mut sigs = vec![];
    for _ in 0..n {
        let s: [u8; 64] = wire.get(i..i + 64)?.try_into().ok()?;
        sigs.push(s);
        i += 64;
    }
    let message = wire.get(i..)?.to_vec();
    let m = &message;
    let mut j = 0;
    let versioned = *m.first()? & 0x80 != 0;
    if versioned {
        if m[0] & 0x7f != 0 {
            return None; // only v0
        }
        j += 1;
    }
    let num_sigs = *m.get(j)? as usize;
    j += 3;
    let nkeys = short_u16(m, &mut j)?;
    let mut keys = vec![];
    for _ in 0..nkeys {
        keys.push(Pubkey::new_from_array(m.get(j..j + 32)?.try_into().ok()?));
        j += 32;
    }
    j += 32; // blockhash
    let nix = short_u16(m, &mut j)?;
    let mut ixs = vec![];
    for _ in 0..nix {
        let prog = *m.get(j)?;
        j += 1;
        let na = short_u16(m, &mut j)?;
        let accts = m.get(j..j + na)?.to_vec();
        j += na;
        let nd = short_u16(m, &mut j)?;
        let data = m.get(j..j + nd)?.to_vec();
        j += nd;
        ixs.push((prog, accts, data));
    }
    if versioned {
        let nalt = short_u16(m, &mut j)?;
        if nalt != 0 {
            return None;
        }
    }
    if num_sigs != n {
        return None;
    }
    Some(ParsedTx { sig_count: n, sigs, message, keys, ixs })
}

/// What a valid payment says: who pays, and the memo it carries.
#[derive(Debug, PartialEq)]
struct Paid {
    payer: Pubkey,
    memo: String,
}

/// Check that the transaction only pays `amount` of `asset` to `pay_to`'s
/// token account, from an account that is not the gateway's fee payer, with
/// at most a capped compute budget and exactly one memo. The fee payer may
/// appear only as the transaction's fee payer, never inside an instruction.
fn verify(p: &ParsedTx, asset: &Pubkey, pay_to: &Pubkey, amount: u64, fee_payer: Option<&Pubkey>) -> Result<Paid, String> {
    let dest = pda::ata(pay_to, asset, &TOKEN_PROGRAM);
    let mut paid = false;
    let mut payer = None;
    let mut memo = None;
    for (prog, accts, data) in &p.ixs {
        let program = p.keys.get(*prog as usize).ok_or("bad program index")?;
        if let Some(fp) = fee_payer {
            for a in accts {
                if p.keys.get(*a as usize) == Some(fp) {
                    return Err("the gateway's fee payer may not appear in an instruction".into());
                }
            }
        }
        if *program == COMPUTE_BUDGET {
            match data.first() {
                Some(2) if data.len() == 5 => {
                    let units = u32::from_le_bytes(data[1..5].try_into().unwrap());
                    if units > MAX_CU_LIMIT {
                        return Err(format!("compute-unit limit above {MAX_CU_LIMIT}"));
                    }
                }
                Some(3) if data.len() == 9 => {
                    let price = u64::from_le_bytes(data[1..9].try_into().unwrap());
                    if price > MAX_CU_PRICE_MICRO_LAMPORTS {
                        return Err(format!("compute-unit price above {MAX_CU_PRICE_MICRO_LAMPORTS} micro-lamports"));
                    }
                }
                _ => return Err("only SetComputeUnitLimit and SetComputeUnitPrice are allowed".into()),
            }
            continue;
        }
        if *program == MEMO_PROGRAM || *program == MEMO_V1 {
            if memo.is_some() {
                return Err("only one memo is allowed".into());
            }
            memo = Some(String::from_utf8(data.clone()).map_err(|_| "the memo is not text")?);
            continue;
        }
        if *program != TOKEN_PROGRAM {
            return Err(format!("instruction for {program} is not allowed in a payment"));
        }
        // TransferChecked = 12: [source, mint, destination, authority], amount u64, decimals u8
        if data.first() != Some(&12) || data.len() != 10 || accts.len() < 4 {
            return Err("only one TransferChecked is allowed".into());
        }
        let key = |i: usize| p.keys.get(accts[i] as usize).copied().ok_or("bad account index");
        if key(1)? != *asset || key(2)? != dest {
            return Err("transfer must send the required asset to payTo".into());
        }
        if key(0)? == dest {
            return Err("source and destination are the same account".into());
        }
        let amt = u64::from_le_bytes(data[1..9].try_into().unwrap());
        if amt != amount || paid {
            return Err("transfer must be exactly the required amount, once".into());
        }
        paid = true;
        payer = Some(key(3)?);
    }
    if !paid {
        return Err("no payment transfer found".into());
    }
    let memo = memo.ok_or("the payment must carry the nonce from the payment requirements in a Memo instruction")?;
    Ok(Paid { payer: payer.ok_or("no payer")?, memo })
}

/// Whether a payment is new here, or a retry of one not yet served.
#[derive(Debug, PartialEq)]
enum Stage {
    New,
    Retry,
}

fn judge(prev: &Payment, now: &Payment) -> Result<Stage, String> {
    if prev.resource != now.resource {
        return Err("this payment was made for another resource".into());
    }
    if prev.served {
        return Err("this payment has already been used".into());
    }
    if prev.client != now.client {
        return Err("a payment must be completed by the client that started it".into());
    }
    Ok(Stage::Retry)
}

fn payments(st: &Shared) -> Option<mongodb::Collection<Payment>> {
    st.db.as_ref().map(|db| db.collection::<Payment>("x402_payments"))
}

/// Record a payment before submitting it (or find it recorded).
async fn record(st: &Shared, x: &X402, p: &Payment) -> Result<Stage, String> {
    let mut used = x.used.lock().await;
    // Older payments can't be replayed anyway: their nonce has expired.
    let horizon = p.ts - (NONCE_MAX_AGE_SECS as i64) * 2;
    used.retain(|_, q| q.ts >= horizon);
    if let Some(prev) = used.get(&p.signature) {
        return judge(prev, p);
    }
    if let Some(coll) = payments(st) {
        if let Err(e) = coll.insert_one(p).await {
            let duplicate = matches!(&*e.kind, mongodb::error::ErrorKind::Write(mongodb::error::WriteFailure::WriteError(w)) if w.code == 11000);
            if !duplicate {
                return Err(format!("can't record the payment right now: {e}"));
            }
            let prev = coll.find_one(mongodb::bson::doc! {"_id": &p.signature}).await.map_err(|e| e.to_string())?.ok_or("payment record vanished")?;
            let stage = judge(&prev, p);
            used.insert(p.signature.clone(), prev);
            return stage;
        }
    }
    used.insert(p.signature.clone(), p.clone());
    Ok(Stage::New)
}

/// Mark a payment served; false if it already was (by this or another gateway).
async fn mark_served(st: &Shared, x: &X402, sig: &str) -> Result<bool, String> {
    if let Some(coll) = payments(st) {
        let r = coll
            .update_one(mongodb::bson::doc! {"_id": sig, "served": false}, mongodb::bson::doc! {"$set": {"served": true}})
            .await
            .map_err(|e| e.to_string())?;
        if r.matched_count == 0 {
            return Ok(false);
        }
    }
    let mut used = x.used.lock().await;
    match used.get_mut(sig) {
        Some(p) if !p.served => {
            p.served = true;
            Ok(true)
        }
        Some(_) => Ok(false),
        None => Ok(st.db.is_some()),
    }
}

/// The payment never reached the chain: forget it so a corrected one can be sent.
async fn forget(st: &Shared, x: &X402, sig: &str) {
    if let Some(coll) = payments(st) {
        let _ = coll.delete_one(mongodb::bson::doc! {"_id": sig, "served": false}).await;
    }
    x.used.lock().await.remove(sig);
}

/// Simulate with signature checks; Err with the reason if it would fail.
async fn simulate(st: &Shared, signed: &[u8]) -> Result<(), String> {
    let r = st
        .rpc
        .call("simulateTransaction", json!([B64.encode(signed), {"encoding": "base64", "sigVerify": true, "commitment": "confirmed"}]))
        .await
        .map_err(|e| format!("can't check the payment right now: {e}"))?;
    match r.pointer("/value/err") {
        None | Some(Value::Null) => Ok(()),
        Some(e) => Err(format!("the payment would fail: {e}")),
    }
}

pub async fn premium_history(State(st): State<Shared>, client: Client, Path(addr): Path<String>, headers: HeaderMap) -> Response {
    let x = st.x402.as_ref();
    let resource = format!("/v1/premium/history/{addr}");
    let now = unix_now();
    let Some(req) = x.and_then(|x| requirements(&st, x, &resource, now)) else {
        return (StatusCode::NOT_IMPLEMENTED, Json(json!({"error": "this gateway does not sell data"}))).into_response();
    };
    let x = x.unwrap();
    let Some(sig_header) = headers.get("PAYMENT-SIGNATURE").and_then(|v| v.to_str().ok()) else {
        let mut resp = (StatusCode::PAYMENT_REQUIRED, Json(req.clone())).into_response();
        resp.headers_mut().insert("PAYMENT-REQUIRED", HeaderValue::from_str(&B64.encode(req.to_string())).unwrap());
        return resp;
    };
    let fail = |msg: String| (StatusCode::PAYMENT_REQUIRED, Json(json!({"error": msg}))).into_response();
    let payload: Value = match B64.decode(sig_header).ok().and_then(|b| serde_json::from_slice(&b).ok()) {
        Some(v) => v,
        None => return fail("PAYMENT-SIGNATURE must be base64 JSON".into()),
    };
    let Some(tx_b64) = payload.pointer("/payload/transaction").and_then(|v| v.as_str()) else {
        return fail("payload.transaction missing".into());
    };
    let Some(wire) = B64.decode(tx_b64).ok() else { return fail("transaction is not base64".into()) };
    let Some(mut p) = parse_tx(&wire) else { return fail("unsupported transaction format".into()) };
    let (asset, pay_to) = (st.cfg.collateral_mint.unwrap(), st.cfg.x402_pay_to.unwrap());
    let fp_key = x.fee_payer.as_ref().map(|k| k.pubkey());
    let paid = match verify(&p, &asset, &pay_to, st.cfg.x402_price, fp_key.as_ref()) {
        Ok(p) => p,
        Err(e) => return fail(e),
    };
    if let Err(e) = x.check_nonce(&resource, &paid.memo, now) {
        return fail(e);
    }
    // One payment per payer at a time, and only a few at once.
    let Some(_in_flight) = x.enter(paid.payer) else {
        return crate::limits::refuse(StatusCode::TOO_MANY_REQUESTS, std::time::Duration::from_secs(5), "another payment is being checked; try again in a few seconds");
    };
    // Co-sign as fee payer if the client asked us to pay fees.
    if let Some(fp) = &x.fee_payer {
        if p.keys.first() == Some(&fp.pubkey()) && p.sig_count > 0 {
            let s = fp.sign_message(&p.message);
            p.sigs[0].copy_from_slice(s.as_ref());
        }
    }
    // The transaction's id is its first signature.
    let sig = match p.sigs.first() {
        Some(s) if s.iter().any(|b| *b != 0) => bs58_encode(s),
        _ => return fail("the payment transaction is not signed".into()),
    };
    let mut signed = vec![];
    signed.extend_from_slice(&[p.sig_count as u8]);
    for s in &p.sigs {
        signed.extend_from_slice(s);
    }
    signed.extend_from_slice(&p.message);
    let record_of = Payment { signature: sig.clone(), resource: resource.clone(), payer: paid.payer.to_string(), client: client.key.label(), ts: now as i64, served: false };
    let stage = match record(&st, x, &record_of).await {
        Ok(s) => s,
        Err(e) => return fail(e),
    };
    if stage == Stage::New {
        // Simulate first (signatures included), so the fee payer never pays for a payment that fails.
        if let Err(e) = simulate(&st, &signed).await {
            forget(&st, x, &sig).await;
            return fail(e);
        }
        if let Err(e) = st.rpc.send_transaction(&signed).await {
            let msg = e.to_string();
            // Submitted already (by the client itself): fine, it is bound to this resource and new here.
            if !msg.contains("already been processed") && !msg.contains("AlreadyProcessed") {
                forget(&st, x, &sig).await;
                return fail(format!("payment rejected: {msg}"));
            }
        }
    }
    // Wait for confirmation.
    let mut ok = false;
    for _ in 0..150 {
        if let Ok(st_) = st.rpc.signature_statuses(std::slice::from_ref(&sig)).await {
            if let Some(Some(s)) = st_.first() {
                if s.err.is_some() {
                    return fail("payment failed on chain".into());
                }
                if matches!(s.confirmation_status.as_deref(), Some("confirmed") | Some("finalized")) {
                    ok = true;
                    break;
                }
            }
        }
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    }
    if !ok {
        return fail("payment not confirmed yet; retry with the same PAYMENT-SIGNATURE to receive the data once it confirms".into());
    }
    match mark_served(&st, x, &sig).await {
        Ok(true) => {}
        Ok(false) => return fail("this payment has already been used".into()),
        Err(e) => return fail(format!("can't record the payment right now: {e}")),
    }
    let c = st.cache.read().await;
    let body = json!({
        "market": addr,
        "fills": c.fills.get(&addr).cloned().unwrap_or_default(),
        "points": c.history.get(&addr).cloned().unwrap_or_default(),
    });
    let receipt = json!({"success": true, "transaction": sig, "network": network(&st.cfg.cluster), "payer": paid.payer.to_string()});
    let mut resp = Json(body).into_response();
    resp.headers_mut().insert("PAYMENT-RESPONSE", HeaderValue::from_str(&B64.encode(receipt.to_string())).unwrap());
    resp
}

fn bs58_encode(b: &[u8]) -> String {
    const ALPHABET: &[u8] = b"123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz";
    let mut digits: Vec<u8> = vec![0];
    for &byte in b {
        let mut carry = byte as u32;
        for d in digits.iter_mut() {
            carry += (*d as u32) << 8;
            *d = (carry % 58) as u8;
            carry /= 58;
        }
        while carry > 0 {
            digits.push((carry % 58) as u8);
            carry /= 58;
        }
    }
    let mut out = String::new();
    for &byte in b {
        if byte == 0 { out.push('1'); } else { break; }
    }
    for &d in digits.iter().rev() {
        out.push(ALPHABET[d as usize] as char);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::{AppState, Config};
    use anchor_lang::prelude::AccountMeta;
    use anchor_lang::solana_program::instruction::Instruction;

    fn tx_with(ixs: Vec<(Pubkey, Vec<Pubkey>, Vec<u8>)>, payer: Pubkey) -> ParsedTx {
        let mut keys = vec![payer];
        let mut compiled = vec![];
        for (prog, accts, data) in ixs {
            let mut idx = |k: Pubkey| {
                if let Some(i) = keys.iter().position(|x| *x == k) { i as u8 } else { keys.push(k); (keys.len() - 1) as u8 }
            };
            let pi = idx(prog);
            let ai: Vec<u8> = accts.into_iter().map(&mut idx).collect();
            compiled.push((pi, ai, data));
        }
        ParsedTx { sig_count: 1, sigs: vec![[1u8; 64]], message: vec![], keys, ixs: compiled }
    }

    fn transfer(src: Pubkey, mint: Pubkey, dst: Pubkey, auth: Pubkey, amount: u64) -> (Pubkey, Vec<Pubkey>, Vec<u8>) {
        let mut d = vec![12u8];
        d.extend_from_slice(&amount.to_le_bytes());
        d.push(6);
        (TOKEN_PROGRAM, vec![src, mint, dst, auth], d)
    }

    fn memo(text: &str) -> (Pubkey, Vec<Pubkey>, Vec<u8>) {
        (MEMO_PROGRAM, vec![], text.as_bytes().to_vec())
    }

    #[test]
    fn refuses_fee_payer_as_authority_and_high_priority_fees() {
        let (mint, pay_to, fp, user) = (Pubkey::new_unique(), Pubkey::new_unique(), Pubkey::new_unique(), Pubkey::new_unique());
        let dst = pda::ata(&pay_to, &mint, &TOKEN_PROGRAM);
        let src = pda::ata(&user, &mint, &TOKEN_PROGRAM);
        let ok = tx_with(vec![transfer(src, mint, dst, user, 100), memo("n")], fp);
        assert!(verify(&ok, &mint, &pay_to, 100, Some(&fp)).is_ok());
        let fp_src = pda::ata(&fp, &mint, &TOKEN_PROGRAM);
        let bad = tx_with(vec![transfer(fp_src, mint, dst, fp, 100), memo("n")], fp);
        assert!(verify(&bad, &mint, &pay_to, 100, Some(&fp)).is_err());
        let mut price = vec![3u8];
        price.extend_from_slice(&10_000_000u64.to_le_bytes());
        let pricey = tx_with(vec![(COMPUTE_BUDGET, vec![], price), transfer(src, mint, dst, user, 100), memo("n")], fp);
        assert!(verify(&pricey, &mint, &pay_to, 100, Some(&fp)).is_err());
        // The fee payer can't be slipped in as a memo signer either.
        let signed_memo = tx_with(vec![transfer(src, mint, dst, user, 100), (MEMO_PROGRAM, vec![fp], b"n".to_vec())], fp);
        assert!(verify(&signed_memo, &mint, &pay_to, 100, Some(&fp)).is_err());
        assert!(parse_tx(&[0u8]).is_none());
        assert!(parse_tx(&[]).is_none());
    }

    #[test]
    fn payment_must_carry_a_fresh_nonce_for_this_resource_in_one_memo() {
        let (mint, pay_to, user) = (Pubkey::new_unique(), Pubkey::new_unique(), Pubkey::new_unique());
        let dst = pda::ata(&pay_to, &mint, &TOKEN_PROGRAM);
        let src = pda::ata(&user, &mint, &TOKEN_PROGRAM);
        let x = X402::new(None);
        let (a, b) = ("/v1/premium/history/A", "/v1/premium/history/B");
        let n = x.nonce(a, 1_000);
        // No memo: refused (a plain transfer, like an old payment, buys nothing).
        assert!(verify(&tx_with(vec![transfer(src, mint, dst, user, 100)], user), &mint, &pay_to, 100, None).unwrap_err().contains("Memo"));
        // Two memos: refused.
        assert!(verify(&tx_with(vec![transfer(src, mint, dst, user, 100), memo(&n), memo(&n)], user), &mint, &pay_to, 100, None).is_err());
        let paid = verify(&tx_with(vec![transfer(src, mint, dst, user, 100), memo(&n)], user), &mint, &pay_to, 100, None).unwrap();
        assert_eq!(paid, Paid { payer: user, memo: n.clone() });
        assert!(x.check_nonce(a, &paid.memo, 1_010).is_ok());
        // Another resource, an old nonce, a forged one, or one from another gateway: refused.
        assert!(x.check_nonce(b, &paid.memo, 1_010).unwrap_err().contains("this resource"));
        assert!(x.check_nonce(a, &paid.memo, 1_000 + NONCE_MAX_AGE_SECS + 1).unwrap_err().contains("expired"));
        assert!(x.check_nonce(a, &format!("1000.{}", "00".repeat(16)), 1_010).is_err());
        assert!(x.check_nonce(a, "1000", 1_010).is_err());
        assert!(X402::new(None).check_nonce(a, &paid.memo, 1_010).is_err());
    }

    #[test]
    fn allows_one_payment_in_flight_per_payer() {
        let x = X402::new(None);
        let payer = Pubkey::new_unique();
        let held = x.enter(payer).unwrap();
        assert!(x.enter(payer).is_none(), "the same payer again");
        let others: Vec<_> = (1..MAX_IN_FLIGHT).map(|_| x.enter(Pubkey::new_unique()).unwrap()).collect();
        assert!(x.enter(Pubkey::new_unique()).is_none(), "too many at once");
        drop(held);
        drop(others);
        assert!(x.enter(payer).is_some());
    }

    // ------------------------------------------------------------ end to end, against a fake RPC

    struct Shop {
        st: Shared,
        rpc: crate::test_support::MockRpc,
        mint: Pubkey,
        pay_to: Pubkey,
    }

    async fn shop(answers: &[(&str, Value)]) -> Shop {
        let rpc = crate::test_support::MockRpc::start(answers).await;
        let (mint, pay_to) = (Pubkey::new_unique(), Pubkey::new_unique());
        let cfg = Config { cluster: "devnet".into(), collateral_mint: Some(mint), x402_pay_to: Some(pay_to), x402_price: 10_000, known: Default::default(), test_keys: Default::default() };
        let st = std::sync::Arc::new(AppState::new(cfg, predicant_sdk::rpc::Rpc::new(&rpc.url), None, 16, None, Some(X402::new(None))));
        Shop { st, rpc, mint, pay_to }
    }

    impl Shop {
        async fn get(&self, addr: &str, client: &str, payment: Option<&str>) -> Response {
            let mut h = HeaderMap::new();
            if let Some(p) = payment {
                h.insert("PAYMENT-SIGNATURE", HeaderValue::from_str(p).unwrap());
            }
            premium_history(State(self.st.clone()), Client::at(client), Path(addr.to_string()), h).await
        }

        /// The nonce a 402 offers for `addr`.
        async fn nonce(&self, addr: &str) -> String {
            let r = self.get(addr, "203.0.113.40", None).await;
            assert_eq!(r.status(), StatusCode::PAYMENT_REQUIRED);
            let req: Value = serde_json::from_slice(&B64.decode(r.headers()["PAYMENT-REQUIRED"].as_bytes()).unwrap()).unwrap();
            assert_eq!(req["accepts"][0]["extra"]["memoProgram"], MEMO_PROGRAM.to_string());
            req["accepts"][0]["extra"]["memo"].as_str().unwrap().to_string()
        }

        /// A signed payment carrying `memo`, as a PAYMENT-SIGNATURE header value.
        fn payment(&self, user: &Keypair, memo: &str) -> String {
            let src = pda::ata(&user.pubkey(), &self.mint, &TOKEN_PROGRAM);
            let dst = pda::ata(&self.pay_to, &self.mint, &TOKEN_PROGRAM);
            let mut data = vec![12u8];
            data.extend_from_slice(&10_000u64.to_le_bytes());
            data.push(6);
            let ixs = vec![
                Instruction {
                    program_id: TOKEN_PROGRAM,
                    accounts: vec![AccountMeta::new(src, false), AccountMeta::new_readonly(self.mint, false), AccountMeta::new(dst, false), AccountMeta::new_readonly(user.pubkey(), true)],
                    data,
                },
                Instruction { program_id: MEMO_PROGRAM, accounts: vec![], data: memo.as_bytes().to_vec() },
            ];
            let msg = predicant_sdk::tx::message(&ixs, &user.pubkey(), Default::default());
            let wire = predicant_sdk::tx::sign(&msg, &[user]).unwrap();
            B64.encode(json!({"x402Version": 2, "payload": {"transaction": B64.encode(wire)}}).to_string())
        }
    }

    async fn error_of(r: Response) -> String {
        let b = axum::body::to_bytes(r.into_body(), 1 << 20).await.unwrap();
        serde_json::from_slice::<Value>(&b).unwrap()["error"].as_str().unwrap_or("").to_string()
    }

    #[tokio::test]
    async fn a_payment_buys_one_resource_once() {
        let s = shop(&[]).await;
        let user = Keypair::new();
        let pay = s.payment(&user, &s.nonce("A").await);
        let r = s.get("A", "203.0.113.40", Some(&pay)).await;
        assert_eq!(r.status(), StatusCode::OK);
        assert!(r.headers().contains_key("PAYMENT-RESPONSE"));
        assert_eq!((s.rpc.count("simulateTransaction"), s.rpc.count("sendTransaction")), (1, 1));
        // The same payment again, for the same market or another one, by anyone: refused, nothing sent.
        assert!(error_of(s.get("A", "203.0.113.40", Some(&pay)).await).await.contains("already been used"));
        assert!(error_of(s.get("B", "198.51.100.40", Some(&pay)).await).await.contains("this resource"));
        assert_eq!(s.rpc.count("sendTransaction"), 1);
        // A nonce issued for one market doesn't buy another.
        let for_a = s.payment(&user, &s.nonce("A").await);
        assert!(error_of(s.get("B", "203.0.113.40", Some(&for_a)).await).await.contains("this resource"));
    }

    #[tokio::test]
    async fn a_payment_that_would_fail_is_never_sent() {
        let s = shop(&[("simulateTransaction", json!({"context": {"slot": 1}, "value": {"err": {"InstructionError": [0, {"Custom": 1}]}, "logs": []}}))]).await;
        let user = Keypair::new();
        let pay = s.payment(&user, &s.nonce("A").await);
        let r = s.get("A", "203.0.113.41", Some(&pay)).await;
        assert_eq!(r.status(), StatusCode::PAYMENT_REQUIRED);
        assert!(error_of(r).await.contains("would fail"));
        assert_eq!(s.rpc.count("sendTransaction"), 0);
        // Not recorded as used: a corrected retry isn't refused as a replay.
        assert!(s.st.x402.as_ref().unwrap().used.lock().await.is_empty());
    }

    #[tokio::test]
    async fn an_unconfirmed_payment_can_be_finished_only_by_the_client_that_started_it() {
        let s = shop(&[("getSignatureStatuses", json!({"context": {"slot": 1}, "value": [null]}))]).await;
        let x = s.st.x402.as_ref().unwrap();
        let p = |client: &str| Payment { signature: "sig".into(), resource: "/r".into(), payer: "p".into(), client: client.into(), ts: 1_000, served: false };
        assert_eq!(record(&s.st, x, &p("203.0.113.42")).await, Ok(Stage::New));
        assert_eq!(record(&s.st, x, &p("203.0.113.42")).await, Ok(Stage::Retry));
        assert!(record(&s.st, x, &p("198.51.100.42")).await.unwrap_err().contains("client that started it"));
        assert_eq!(mark_served(&s.st, x, "sig").await, Ok(true));
        assert_eq!(mark_served(&s.st, x, "sig").await, Ok(false));
        assert!(record(&s.st, x, &p("203.0.113.42")).await.unwrap_err().contains("already been used"));
    }

    #[test]
    fn mainnet_beta_is_mainnet() {
        assert_eq!(network("mainnet-beta"), network("mainnet"));
        assert_ne!(network("devnet"), network("mainnet"));
    }
}
