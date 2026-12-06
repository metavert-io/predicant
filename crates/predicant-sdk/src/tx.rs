//! Build, sign, send and confirm transactions, measuring how long each
//! commitment level takes (processed → confirmed → finalized).

use std::time::{Duration, Instant};

use anchor_lang::prelude::Pubkey;
use anchor_lang::solana_program::instruction::Instruction;
use base64::{engine::general_purpose::STANDARD as B64, Engine};
use serde::Serialize;
use solana_hash::Hash;
use solana_keypair::Keypair;
use solana_message::Message;
use solana_signer::Signer;

use crate::rpc::{Rpc, RpcError};

pub const LEGACY_TX_LIMIT: usize = 1232;

fn short_vec(n: usize) -> Vec<u8> {
    let mut out = vec![];
    let mut rem = n;
    loop {
        let mut b = (rem & 0x7f) as u8;
        rem >>= 7;
        if rem != 0 {
            b |= 0x80;
        }
        out.push(b);
        if rem == 0 {
            return out;
        }
    }
}

pub fn message(ixs: &[Instruction], payer: &Pubkey, blockhash: Hash) -> Message {
    Message::new_with_blockhash(ixs, Some(payer), &blockhash)
}

/// Wire bytes for `message` with the given signatures (zeroed where missing).
pub fn wire(message: &Message, signatures: &[[u8; 64]]) -> Vec<u8> {
    let n = message.header.num_required_signatures as usize;
    let mut out = short_vec(n);
    for i in 0..n {
        out.extend_from_slice(signatures.get(i).map(|s| &s[..]).unwrap_or(&[0u8; 64]));
    }
    out.extend_from_slice(&message.serialize());
    out
}

/// An unsigned transaction, base64 — what the gateway hands to wallets and agents.
pub fn unsigned_base64(ixs: &[Instruction], payer: &Pubkey, blockhash: Hash) -> String {
    B64.encode(wire(&message(ixs, payer, blockhash), &[]))
}

/// Sign `message` with every required signer (in the message's key order).
pub fn sign(message: &Message, signers: &[&Keypair]) -> Result<Vec<u8>, String> {
    let bytes = message.serialize();
    let n = message.header.num_required_signatures as usize;
    let mut sigs = Vec::with_capacity(n);
    for key in &message.account_keys[..n] {
        let kp = signers
            .iter()
            .find(|k| k.pubkey() == *key)
            .ok_or_else(|| format!("missing signer {key}"))?;
        let sig = kp.sign_message(&bytes);
        let mut arr = [0u8; 64];
        arr.copy_from_slice(sig.as_ref());
        sigs.push(arr);
    }
    Ok(wire(message, &sigs))
}

#[derive(Debug, Clone, Serialize)]
pub struct Sent {
    pub signature: String,
    /// Milliseconds from submission until the transaction was seen at each level.
    pub processed_ms: Option<u64>,
    pub confirmed_ms: Option<u64>,
    pub finalized_ms: Option<u64>,
}

#[derive(Debug, thiserror::Error)]
pub enum SendError {
    #[error(transparent)]
    Rpc(#[from] RpcError),
    #[error("{0}")]
    Sign(String),
    #[error("transaction failed: {0}")]
    Failed(String),
    #[error("transaction was not confirmed in time")]
    Timeout,
}

impl SendError {
    /// The program's error name, if the failure came from an Anchor error.
    pub fn program_error(&self) -> Option<String> {
        let logs = match self {
            SendError::Rpc(RpcError::Rpc { logs, .. }) => logs,
            _ => return None,
        };
        logs.iter().find_map(|l| {
            let i = l.find("Error Code: ")?;
            let rest = &l[i + 12..];
            Some(rest.split('.').next().unwrap_or(rest).to_string())
        })
    }
}

/// Milliseconds between status checks while waiting for a transaction. The CLI
/// keeps 40 ms so its confirmation timings are precise; long-running bots set
/// a few hundred with [`set_economy`], since each check is an RPC call.
static POLL_MS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(40);
/// Milliseconds before the first status check (most transactions confirm in under a second).
static FIRST_POLL_MS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(40);
/// How long a fetched blockhash is reused for later sends (0: fetch one for every send).
static BLOCKHASH_REUSE_MS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static BLOCKHASH: std::sync::Mutex<Option<(Instant, Hash)>> = std::sync::Mutex::new(None);

/// For long-running bots, where every RPC call is billed: check a transaction's
/// status first after `first_ms`, then every `poll_ms`, and reuse a blockhash for
/// `blockhash_reuse_secs` (a blockhash stays valid for about a minute).
pub fn set_economy(first_ms: u64, poll_ms: u64, blockhash_reuse_secs: u64) {
    use std::sync::atomic::Ordering::Relaxed;
    FIRST_POLL_MS.store(first_ms.max(1), Relaxed);
    POLL_MS.store(poll_ms.max(1), Relaxed);
    BLOCKHASH_REUSE_MS.store(blockhash_reuse_secs.min(30) * 1000, Relaxed);
}

async fn blockhash(rpc: &Rpc) -> Result<Hash, RpcError> {
    let reuse = Duration::from_millis(BLOCKHASH_REUSE_MS.load(std::sync::atomic::Ordering::Relaxed));
    if !reuse.is_zero() {
        if let Some((at, h)) = *BLOCKHASH.lock().unwrap_or_else(|e| e.into_inner()) {
            if at.elapsed() < reuse {
                return Ok(h);
            }
        }
    }
    let (h, _) = rpc.latest_blockhash().await?;
    *BLOCKHASH.lock().unwrap_or_else(|e| e.into_inner()) = Some((Instant::now(), h));
    Ok(h)
}

/// A send refused for its blockhash (expired, or from an RPC node a few slots behind the one
/// that gave it) drops the reused one, so the next send fetches a fresh hash instead of
/// failing the same way until the reuse window ends. Returns whether it did.
fn forget_blockhash_if_refused(err: &str) -> bool {
    let refused = err.contains("Blockhash not found") || err.contains("BlockhashNotFound");
    if refused {
        *BLOCKHASH.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }
    refused
}

/// Sign, send and wait for `confirmed` (and `finalized` when `wait_finalized`).
pub async fn send(
    rpc: &Rpc,
    ixs: &[Instruction],
    payer: &Keypair,
    extra: &[&Keypair],
    wait_finalized: bool,
) -> Result<Sent, SendError> {
    let mut signers: Vec<&Keypair> = vec![payer];
    signers.extend_from_slice(extra);
    let mut retried = false;
    let (wire, start, signature) = loop {
        let msg = message(ixs, &payer.pubkey(), blockhash(rpc).await?);
        let wire = sign(&msg, &signers).map_err(SendError::Sign)?;
        let start = Instant::now();
        match rpc.send_transaction(&wire).await {
            Ok(s) => break (wire, start, s),
            Err(e) => {
                // Refused for its blockhash at preflight, the transaction never ran: try
                // once more with a fresh one (a bot sending several at once would otherwise
                // lose all of them to one expired hash).
                if forget_blockhash_if_refused(&e.to_string()) && !retried {
                    retried = true;
                    continue;
                }
                return Err(e.into());
            }
        }
    };
    let mut sent = Sent { signature: signature.clone(), processed_ms: None, confirmed_ms: None, finalized_ms: None };
    let deadline = start + Duration::from_secs(if wait_finalized { 60 } else { 40 });
    let mut resent = 0u32;
    let mut wait = FIRST_POLL_MS.load(std::sync::atomic::Ordering::Relaxed);
    loop {
        // Wait first: a transaction is never confirmed the moment it's sent.
        tokio::time::sleep(Duration::from_millis(wait)).await;
        wait = POLL_MS.load(std::sync::atomic::Ordering::Relaxed);
        if Instant::now() > deadline {
            return Err(SendError::Timeout);
        }
        let st = match rpc.signature_statuses(std::slice::from_ref(&signature)).await {
            Ok(s) => s,
            // A transient RPC failure says nothing about the transaction: keep polling.
            Err(e) if e.is_transient() || matches!(e, RpcError::Rpc { .. }) => {
                tokio::time::sleep(Duration::from_millis(160)).await;
                continue;
            }
            Err(e) => return Err(e.into()),
        };
        let ms = start.elapsed().as_millis() as u64;
        if let Some(Some(s)) = st.first() {
            if let Some(e) = &s.err {
                return Err(SendError::Failed(e.to_string()));
            }
            sent.processed_ms.get_or_insert(ms);
            match s.confirmation_status.as_deref() {
                Some("confirmed") => {
                    sent.confirmed_ms.get_or_insert(ms);
                }
                Some("finalized") => {
                    sent.confirmed_ms.get_or_insert(ms);
                    sent.finalized_ms.get_or_insert(ms);
                }
                _ => {}
            }
            let done = if wait_finalized { sent.finalized_ms.is_some() } else { sent.confirmed_ms.is_some() };
            if done {
                return Ok(sent);
            }
        } else if resent < 5 && start.elapsed() > Duration::from_secs(2 * (resent as u64 + 1)) {
            // maxRetries is 0 on submit, so re-broadcast while unseen.
            let _ = rpc.send_transaction(&wire).await;
            resent += 1;
        }
    }
}

pub fn load_keypair(path: &std::path::Path) -> Result<Keypair, String> {
    let raw = std::fs::read_to_string(path).map_err(|e| format!("read {}: {e}", path.display()))?;
    let bytes: Vec<u8> = serde_json::from_str(&raw).map_err(|e| format!("parse {}: {e}", path.display()))?;
    Keypair::try_from(bytes.as_slice()).map_err(|e| format!("keypair {}: {e}", path.display()))
}

#[cfg(test)]
mod blockhash_tests {
    use super::*;

    #[test]
    fn a_refused_blockhash_is_not_reused() {
        let h = Hash::new_from_array([7; 32]);
        *BLOCKHASH.lock().unwrap() = Some((Instant::now(), h));
        assert!(!forget_blockhash_if_refused("RPC error -32002: Transaction simulation failed: insufficient funds"));
        assert!(BLOCKHASH.lock().unwrap().is_some(), "other failures keep the hash");
        assert!(forget_blockhash_if_refused("RPC error -32002: Transaction simulation failed: Blockhash not found"));
        assert!(BLOCKHASH.lock().unwrap().is_none());
    }
}
