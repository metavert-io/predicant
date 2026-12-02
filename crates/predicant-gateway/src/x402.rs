//! x402 V2 paid endpoint (self-facilitated, `exact` scheme on Solana).
//!
//! Everything a trader needs is free. A gateway operator may charge for bulk
//! data: the full fill-by-fill history of a market. The server answers 402
//! with a `PAYMENT-REQUIRED` header; the client retries with a
//! `PAYMENT-SIGNATURE` header carrying a transaction that transfers the exact
//! amount of USDC to the operator. The gateway checks that transaction does
//! nothing else, co-signs as fee payer if asked to, submits it, and serves the
//! data with a `PAYMENT-RESPONSE` header.

use std::collections::HashSet;

use anchor_lang::prelude::Pubkey;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use base64::{engine::general_purpose::STANDARD as B64, Engine};
use predicant_sdk::{pda, TOKEN_PROGRAM};
use serde_json::{json, Value};
use solana_keypair::Keypair;
use solana_signer::Signer;
use tokio::sync::Mutex;

use crate::state::Shared;

pub struct X402 {
    pub fee_payer: Option<Keypair>,
    /// Payment signatures that confirmed (and so may be served again on retry).
    pub used: Mutex<HashSet<String>>,
}

/// Most the gateway will pay as fee payer: a compute-unit limit and price cap.
const MAX_CU_LIMIT: u32 = 200_000;
const MAX_CU_PRICE_MICRO_LAMPORTS: u64 = 50_000;

pub fn network(cluster: &str) -> &'static str {
    if cluster == "mainnet" {
        "solana:5eykt4UsFv8P8NJdTREpY1vzqKqZKvdp"
    } else {
        "solana:EtWTRABZaYq6iMfeYKouRu166VU2xqa1"
    }
}

fn requirements(st: &Shared, x: &X402, resource: &str) -> Option<Value> {
    let pay_to = st.cfg.x402_pay_to?;
    let asset = st.cfg.collateral_mint?;
    let mut extra = json!({"name": "USDC", "decimals": 6});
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
struct ParsedTx {
    sig_count: usize,
    sigs: Vec<[u8; 64]>,
    message: Vec<u8>,
    keys: Vec<Pubkey>,
    /// (program index, account indexes, data)
    ixs: Vec<(u8, Vec<u8>, Vec<u8>)>,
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

fn parse_tx(wire: &[u8]) -> Option<ParsedTx> {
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

const COMPUTE_BUDGET: Pubkey = Pubkey::from_str_const("ComputeBudget111111111111111111111111111111");

/// Check that the transaction only pays `amount` of `asset` to `pay_to`'s
/// token account, from an account that is not the gateway's fee payer, with
/// at most a capped compute budget. The fee payer may appear only as the
/// transaction's fee payer, never inside an instruction.
fn verify(p: &ParsedTx, asset: &Pubkey, pay_to: &Pubkey, amount: u64, fee_payer: Option<&Pubkey>) -> Result<Pubkey, String> {
    let dest = pda::ata(pay_to, asset, &TOKEN_PROGRAM);
    let mut paid = false;
    let mut payer = None;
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
    payer.ok_or_else(|| "no payer".into())
}

pub async fn premium_history(
    State(st): State<Shared>,
    Path(addr): Path<String>,
    headers: HeaderMap,
) -> Response {
    let x = st.x402.as_ref();
    let resource = format!("/v1/premium/history/{addr}");
    let Some(req) = x.and_then(|x| requirements(&st, x, &resource)) else {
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
    let payer = match verify(&p, &asset, &pay_to, st.cfg.x402_price, fp_key.as_ref()) {
        Ok(p) => p,
        Err(e) => return fail(e),
    };
    // Co-sign as fee payer if the client asked us to pay fees.
    if let Some(fp) = &x.fee_payer {
        if p.keys.first() == Some(&fp.pubkey()) && p.sig_count > 0 {
            let s = fp.sign_message(&p.message);
            p.sigs[0].copy_from_slice(s.as_ref());
        }
    }
    let mut signed = vec![];
    signed.extend_from_slice(&[p.sig_count as u8]);
    for s in &p.sigs {
        signed.extend_from_slice(s);
    }
    signed.extend_from_slice(&p.message);
    // The transaction's id is its first signature; a client retrying the same
    // payment gets the data again instead of paying twice.
    let sig = match p.sigs.first() {
        Some(s) if s.iter().any(|b| *b != 0) => bs58_encode(s),
        _ => return fail("the payment transaction is not signed".into()),
    };
    if !x.used.lock().await.contains(&sig) {
        if let Err(e) = st.rpc.send_transaction(&signed).await {
            let msg = e.to_string();
            if !msg.contains("already been processed") && !msg.contains("AlreadyProcessed") {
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
    x.used.lock().await.insert(sig.clone());
    let c = st.cache.read().await;
    let body = json!({
        "market": addr,
        "fills": c.fills.get(&addr).cloned().unwrap_or_default(),
        "points": c.history.get(&addr).cloned().unwrap_or_default(),
    });
    let receipt = json!({"success": true, "transaction": sig, "network": network(&st.cfg.cluster), "payer": payer.to_string()});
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

    #[test]
    fn refuses_fee_payer_as_authority_and_high_priority_fees() {
        let (mint, pay_to, fp, user) = (Pubkey::new_unique(), Pubkey::new_unique(), Pubkey::new_unique(), Pubkey::new_unique());
        let dst = pda::ata(&pay_to, &mint, &TOKEN_PROGRAM);
        let src = pda::ata(&user, &mint, &TOKEN_PROGRAM);
        let ok = tx_with(vec![transfer(src, mint, dst, user, 100)], fp);
        assert!(verify(&ok, &mint, &pay_to, 100, Some(&fp)).is_ok());
        let fp_src = pda::ata(&fp, &mint, &TOKEN_PROGRAM);
        let bad = tx_with(vec![transfer(fp_src, mint, dst, fp, 100)], fp);
        assert!(verify(&bad, &mint, &pay_to, 100, Some(&fp)).is_err());
        let mut price = vec![3u8];
        price.extend_from_slice(&10_000_000u64.to_le_bytes());
        let pricey = tx_with(vec![(COMPUTE_BUDGET, vec![], price), transfer(src, mint, dst, user, 100)], fp);
        assert!(verify(&pricey, &mint, &pay_to, 100, Some(&fp)).is_err());
        assert!(parse_tx(&[0u8]).is_none());
        assert!(parse_tx(&[]).is_none());
    }
}
