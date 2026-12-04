//! Rebuild a Pyth price update from the past out of the chain's own history,
//! without Hermes (which needs a paid key since August 2026).
//!
//! A sponsored feed account (SOL/USD's `7UVim…` on devnet and mainnet) is
//! updated by Pyth's push oracle (`pythWSns…`): a transaction that creates,
//! writes and verifies an encoded VAA, then one whose `update_price_feed`
//! carries the feed's Merkle update and has the receiver post it. Both stay in
//! the ledger after the accounts move on or close, so for a moment `at` this
//! finds the first pushed update whose publish time is at or after it (Hermes's
//! semantics: the pushed updates' publish times only go up), takes its Merkle
//! update from `update_price_feed` and its VAA from the encoded VAA's writes,
//! and returns them as [`AccumulatorUpdate`], ready for
//! [`crate::pyth_post::post`]. Whether it's canonical (the first update at or
//! after `at` at all) is its previous publish time: before `at`.
//!
//! Finding the moment: the slot whose block time is just past the reading
//! window is found from block times (a secant search, a few `getBlockTime`
//! calls; nearby answers are kept), any signature in that block becomes the
//! `before` cursor, and one page each of the feed account's and the push
//! oracle program's signatures before it covers the window. Their intersection
//! is the feed's updates (the feed account's other transactions only read it),
//! so usually only one or two transactions are fetched, plus the encoded VAA's
//! one or two. Everything learned is kept for the life of the process, so the
//! market's other readings (30 and 60 s later) cost almost nothing.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Mutex;

use anchor_lang::prelude::Pubkey;
use serde_json::{json, Value};

use crate::pyth_post::{AccumulatorUpdate, MerkleUpdate, PriceMessage, ENCODED_VAA_HEADER, WORMHOLE_PROGRAM};
use crate::rpc::{Rpc, RpcError, SigInfo};

/// Pyth's push oracle, which keeps the sponsored feed accounts (the same on every network).
pub const PUSH_ORACLE: Pubkey = Pubkey::from_str_const("pythWSnswVUd12oZpeFP8e9CVaEqJg25g1Vtc2biRsT");
/// sha256("global:update_price_feed")[..8]
const UPDATE_PRICE_FEED: [u8; 8] = [28, 9, 93, 150, 86, 153, 188, 115];
/// sha256("global:write_encoded_vaa")[..8]
const WRITE_ENCODED_VAA: [u8; 8] = [199, 208, 110, 177, 150, 76, 118, 42];
const SYSTEM_PROGRAM: Pubkey = Pubkey::from_str_const("11111111111111111111111111111111");

/// The most RPC calls one rebuild may make before it gives up.
pub const MAX_CALLS: usize = 300;
/// Pushed updates are looked for from this long before the moment (a
/// transaction's block time can trail the update's publish time slightly the
/// other way round too).
const BEFORE_SECS: i64 = 5;
/// An update published by the window's end can land this long after it.
pub const LAND_SECS: i64 = 30;
/// A block time this close to the target is close enough for the cursor.
const SEEK_TOLERANCE_SECS: i64 = 15;
/// Signatures per page.
const PAGE: usize = 1000;
/// Cached decoded transactions before the cache is cleared.
const MAX_TXS: usize = 20_000;

// ---------------------------------------------------------------- reading the chain

/// What the rebuild reads, so it can run on recorded history in tests.
#[allow(async_fn_in_trait)]
pub trait Source {
    /// The newest slot.
    async fn slot(&self) -> Result<u64, String>;
    /// A slot's block time; None for a skipped or unavailable slot.
    async fn block_time(&self, slot: u64) -> Result<Option<i64>, String>;
    /// The last signature in a slot's block; None for a skipped or empty one.
    async fn block_signature(&self, slot: u64) -> Result<Option<String>, String>;
    /// `getSignaturesForAddress`, newest first.
    async fn signatures(&self, address: &Pubkey, before: Option<&str>, limit: usize) -> Result<Vec<SigInfo>, String>;
    /// `getTransaction` (JSON encoding); None if unknown.
    async fn transaction(&self, signature: &str) -> Result<Option<Value>, String>;
}

fn skipped(e: &RpcError) -> bool {
    // -32004 block not available, -32007 slot skipped, -32009 missing in long-term storage.
    matches!(e, RpcError::Rpc { code: -32004 | -32007 | -32009, .. })
}

impl Source for Rpc {
    async fn slot(&self) -> Result<u64, String> {
        self.slot("finalized").await.map_err(|e| e.to_string())
    }

    async fn block_time(&self, slot: u64) -> Result<Option<i64>, String> {
        match self.call("getBlockTime", json!([slot])).await {
            Ok(v) => Ok(v.as_i64()),
            Err(e) if skipped(&e) => Ok(None),
            Err(e) => Err(e.to_string()),
        }
    }

    async fn block_signature(&self, slot: u64) -> Result<Option<String>, String> {
        let cfg = json!({"transactionDetails": "signatures", "rewards": false, "maxSupportedTransactionVersion": 1, "commitment": "finalized"});
        match self.call("getBlock", json!([slot, cfg])).await {
            Ok(v) => Ok(v["signatures"].as_array().and_then(|a| a.last()).and_then(|s| s.as_str()).map(String::from)),
            Err(e) if skipped(&e) => Ok(None),
            Err(e) => Err(e.to_string()),
        }
    }

    async fn signatures(&self, address: &Pubkey, before: Option<&str>, limit: usize) -> Result<Vec<SigInfo>, String> {
        self.signatures_for_address(address, before, limit).await.map_err(|e| e.to_string())
    }

    async fn transaction(&self, signature: &str) -> Result<Option<Value>, String> {
        let cfg = json!({"encoding": "json", "commitment": "confirmed", "maxSupportedTransactionVersion": 1});
        let v = self.call("getTransaction", json!([signature, cfg])).await.map_err(|e| e.to_string())?;
        Ok((!v.is_null()).then_some(v))
    }
}

/// A [`Source`] that counts its calls and refuses past a cap.
struct Counted<'a, S> {
    inner: &'a S,
    calls: std::cell::Cell<usize>,
    cap: usize,
}

impl<S: Source> Counted<'_, S> {
    fn tick(&self) -> Result<(), String> {
        let n = self.calls.get() + 1;
        if n > self.cap {
            return Err(format!("it would take more than {} RPC calls", self.cap));
        }
        self.calls.set(n);
        Ok(())
    }
    async fn slot(&self) -> Result<u64, String> {
        self.tick()?;
        self.inner.slot().await
    }
    async fn block_time(&self, s: u64) -> Result<Option<i64>, String> {
        self.tick()?;
        self.inner.block_time(s).await
    }
    async fn block_signature(&self, s: u64) -> Result<Option<String>, String> {
        self.tick()?;
        self.inner.block_signature(s).await
    }
    async fn signatures(&self, a: &Pubkey, before: Option<&str>, limit: usize) -> Result<Vec<SigInfo>, String> {
        self.tick()?;
        self.inner.signatures(a, before, limit).await
    }
    async fn transaction(&self, sig: &str) -> Result<Option<Value>, String> {
        self.tick()?;
        self.inner.transaction(sig).await
    }
}

// ---------------------------------------------------------------- decoding transactions

/// One `update_price_feed` from the push oracle.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PushedUpdate {
    pub feed_account: Pubkey,
    pub encoded_vaa: Pubkey,
    pub merkle: MerkleUpdate,
    pub message: PriceMessage,
}

#[derive(Clone, Debug)]
enum Decoded {
    /// Failed, or no update of a feed.
    Other,
    Updates(Vec<PushedUpdate>),
}

fn account_keys(tx: &Value) -> Vec<Pubkey> {
    let m = &tx["transaction"]["message"];
    let mut keys: Vec<&Value> = m["accountKeys"].as_array().map(|a| a.iter().collect()).unwrap_or_default();
    for part in ["writable", "readonly"] {
        if let Some(a) = tx["meta"]["loadedAddresses"][part].as_array() {
            keys.extend(a.iter());
        }
    }
    keys.iter().map(|k| k.as_str().and_then(|s| s.parse().ok()).unwrap_or_default()).collect()
}

/// Top-level instructions as (program, accounts, data).
fn instructions(tx: &Value) -> Vec<(Pubkey, Vec<Pubkey>, Vec<u8>)> {
    let keys = account_keys(tx);
    let key = |i: &Value| i.as_u64().and_then(|i| keys.get(i as usize)).copied().unwrap_or_default();
    tx["transaction"]["message"]["instructions"]
        .as_array()
        .map(|a| {
            a.iter()
                .map(|ix| {
                    let accounts = ix["accounts"].as_array().map(|v| v.iter().map(key).collect()).unwrap_or_default();
                    let data = ix["data"].as_str().and_then(|d| bs58::decode(d).into_vec().ok()).unwrap_or_default();
                    (key(&ix["programIdIndex"]), accounts, data)
                })
                .collect()
        })
        .unwrap_or_default()
}

fn failed(tx: &Value) -> bool {
    !tx["meta"]["err"].is_null()
}

/// `update_price_feed { params: { merkle_price_update, treasury_id }, shard_id, feed_id }`
/// with accounts (payer, receiver, encoded_vaa, config, treasury, price_feed_account, system).
fn decode_update(accounts: &[Pubkey], data: &[u8]) -> Option<PushedUpdate> {
    if data.get(..8)? != UPDATE_PRICE_FEED || accounts.len() < 6 {
        return None;
    }
    let mut o = 8;
    let u32_at = |o: usize| data.get(o..o + 4).map(|b| u32::from_le_bytes(b.try_into().unwrap()) as usize);
    let mlen = u32_at(o)?;
    o += 4;
    let message = data.get(o..o + mlen)?.to_vec();
    o += mlen;
    let n = u32_at(o)?;
    o += 4;
    let mut proof = Vec::with_capacity(n);
    for i in 0..n {
        proof.push(data.get(o + 20 * i..o + 20 * (i + 1))?.try_into().ok()?);
    }
    let parsed = crate::pyth_post::parse_price_message(&message)?;
    Some(PushedUpdate { feed_account: accounts[5], encoded_vaa: accounts[2], merkle: MerkleUpdate { message, proof }, message: parsed })
}

fn decode(tx: &Value) -> Decoded {
    if failed(tx) {
        return Decoded::Other;
    }
    let ups: Vec<PushedUpdate> = instructions(tx).iter().filter(|(p, _, _)| *p == PUSH_ORACLE).filter_map(|(_, a, d)| decode_update(a, d)).collect();
    if ups.is_empty() {
        Decoded::Other
    } else {
        Decoded::Updates(ups)
    }
}

/// What a transaction wrote to `encoded_vaa`: the VAA's length (from its
/// creation) and the pieces written, as (index, bytes).
fn vaa_writes(tx: &Value, encoded_vaa: &Pubkey) -> (Option<usize>, Vec<(usize, Vec<u8>)>) {
    let mut len = None;
    let mut pieces = vec![];
    if failed(tx) {
        return (len, pieces);
    }
    for (program, accounts, data) in instructions(tx) {
        if program == SYSTEM_PROGRAM && accounts.get(1) == Some(encoded_vaa) && data.len() >= 52 && data[..4] == [0, 0, 0, 0] {
            // create_account { lamports, space, owner }
            let space = u64::from_le_bytes(data[12..20].try_into().unwrap()) as usize;
            if data[20..52] == WORMHOLE_PROGRAM.to_bytes() {
                len = space.checked_sub(ENCODED_VAA_HEADER);
            }
        }
        if program == WORMHOLE_PROGRAM && accounts.get(1) == Some(encoded_vaa) && data.len() >= 16 && data[..8] == WRITE_ENCODED_VAA {
            let index = u32::from_le_bytes(data[8..12].try_into().unwrap()) as usize;
            let n = u32::from_le_bytes(data[12..16].try_into().unwrap()) as usize;
            if let Some(chunk) = data.get(16..16 + n) {
                pieces.push((index, chunk.to_vec()));
            }
        }
    }
    (len, pieces)
}

// ---------------------------------------------------------------- the rebuild

/// A rebuilt update.
#[derive(Clone, Debug)]
pub struct Found {
    pub update: AccumulatorUpdate,
    pub message: PriceMessage,
    /// The first update at or after the moment at all (its previous update was before it).
    pub canonical: bool,
    /// The `update_price_feed` transaction it came from.
    pub signature: String,
    /// RPC calls this rebuild made (0 when it came from the cache).
    pub calls: usize,
}

/// Why a rebuild failed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Failed {
    pub reason: String,
    /// Worth trying again later (RPC trouble, the call cap), or not (no update
    /// was pushed in the window: the history won't change).
    pub retry: bool,
    pub calls: usize,
}

impl std::fmt::Display for Failed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.reason)
    }
}

/// A run of signatures newest first, complete from `newest` (a block time the
/// page was taken from: the cursor's, or the time it was fetched) back to its
/// last entry.
#[derive(Clone, Debug)]
struct Page {
    newest: i64,
    sigs: Vec<SigInfo>,
}

impl Page {
    fn oldest(&self) -> i64 {
        self.sigs.last().and_then(|s| s.block_time).unwrap_or(self.newest)
    }
    fn covers(&self, lo: i64, hi: i64) -> bool {
        self.newest >= hi && self.oldest() < lo
    }
}

#[derive(Default)]
struct Cache {
    /// Decoded transactions by signature.
    txs: HashMap<String, Decoded>,
    /// slot → block time.
    times: BTreeMap<u64, i64>,
    /// Signature pages by address.
    pages: HashMap<Pubkey, Vec<Page>>,
    /// VAAs by encoded VAA account.
    vaas: HashMap<Pubkey, Vec<u8>>,
    /// Rebuilds by (feed account, moment, window end).
    found: HashMap<(Pubkey, i64, i64), Result<Found, Failed>>,
}

/// The rebuild, with what it has learned (kept for the process's life).
#[derive(Default)]
pub struct ChainHistory {
    cache: Mutex<Cache>,
}

impl ChainHistory {
    fn lock(&self) -> std::sync::MutexGuard<'_, Cache> {
        self.cache.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The first update of `feed_id` pushed to `feed_account` with a publish
    /// time at or after `at`, if it was published by `until` (the reading
    /// window's end). `now` is the current unix time; `cap` the most RPC calls.
    #[allow(clippy::too_many_arguments)]
    pub async fn update_at<S: Source>(&self, src: &S, feed_account: &Pubkey, feed_id: &[u8; 32], at: i64, until: i64, now: i64, cap: usize) -> Result<Found, Failed> {
        let key = (*feed_account, at, until);
        match self.lock().found.get(&key) {
            Some(Ok(f)) => return Ok(Found { calls: 0, ..f.clone() }),
            Some(Err(e)) if !e.retry => return Err(Failed { calls: 0, ..e.clone() }),
            _ => {}
        }
        let c = Counted { inner: src, calls: std::cell::Cell::new(0), cap };
        let r = self.rebuild(&c, feed_account, feed_id, at, until, now).await;
        let calls = c.calls.get();
        let r = match r {
            Ok(mut f) => {
                f.calls = calls;
                Ok(f)
            }
            Err((reason, retry)) => Err(Failed { reason, retry, calls }),
        };
        let mut g = self.lock();
        if g.txs.len() > MAX_TXS {
            g.txs.clear();
        }
        g.found.insert(key, r.clone());
        r
    }

    async fn rebuild<S: Source>(&self, c: &Counted<'_, S>, feed_account: &Pubkey, feed_id: &[u8; 32], at: i64, until: i64, now: i64) -> Result<Found, (String, bool)> {
        let rpc = |e: String| (format!("reading the chain's history failed: {e}"), true);
        let (lo, hi) = (at - BEFORE_SECS, until + LAND_SECS);
        if now < hi {
            return Err(("the reading window hasn't ended long enough ago to look back over it".into(), true));
        }
        let feed = self.page(c, feed_account, lo, hi, now).await.map_err(rpc)?;
        let program = self.page(c, &PUSH_ORACLE, lo, hi, now).await.map_err(rpc)?;
        // The feed's updates: in both lists. Oldest first (a page is newest first).
        let pushed: HashSet<&str> = program.sigs.iter().map(|s| s.signature.as_str()).collect();
        let mut candidates: Vec<&SigInfo> = feed
            .sigs
            .iter()
            .filter(|s| s.err.is_none() && pushed.contains(s.signature.as_str()))
            .filter(|s| s.block_time.is_some_and(|t| t >= lo && t <= hi))
            .collect();
        candidates.reverse();
        for s in candidates {
            let cached = self.lock().txs.get(&s.signature).cloned();
            let d = match cached {
                Some(d) => d,
                None => {
                    let tx = c.transaction(&s.signature).await.map_err(rpc)?;
                    let d = tx.as_ref().map(decode).unwrap_or(Decoded::Other);
                    self.lock().txs.insert(s.signature.clone(), d.clone());
                    d
                }
            };
            let Decoded::Updates(ups) = d else { continue };
            let Some(u) = ups.into_iter().find(|u| u.feed_account == *feed_account && u.message.feed_id == *feed_id) else { continue };
            if u.message.publish_time < at {
                continue;
            }
            if u.message.publish_time > until {
                return Err((
                    format!("the feed's first pushed update at or after {at} was published at {}, after the reading window ({until})", u.message.publish_time),
                    false,
                ));
            }
            let vaa = self.vaa(c, &u.encoded_vaa, &s.signature).await?;
            let canonical = u.message.prev_publish_time < at;
            return Ok(Found { update: AccumulatorUpdate { vaa, updates: vec![u.merkle] }, message: u.message, canonical, signature: s.signature.clone(), calls: 0 });
        }
        Err((format!("no update of the feed was pushed between {at} and the end of the reading window ({until})"), false))
    }

    /// A page of `address`'s signatures complete over [lo, hi]: from the cache,
    /// or read before a signature from just after `hi`.
    async fn page<S: Source>(&self, c: &Counted<'_, S>, address: &Pubkey, lo: i64, hi: i64, now: i64) -> Result<Page, String> {
        if let Some(p) = self.lock().pages.get(address).and_then(|ps| ps.iter().find(|p| p.covers(lo, hi)).cloned()) {
            return Ok(p);
        }
        // The cursor: a signature from a block just after `hi`, or none (the newest) for a recent window.
        let (cursor, newest) = if now - hi <= 120 { (None, now) } else { self.cursor(c, hi).await? };
        let mut sigs: Vec<SigInfo> = vec![];
        let mut before = cursor;
        loop {
            let got = c.signatures(address, before.as_deref(), PAGE).await?;
            let done = got.len() < PAGE || got.last().and_then(|s| s.block_time).is_some_and(|t| t < lo);
            before = got.last().map(|s| s.signature.clone());
            sigs.extend(got);
            if done || before.is_none() {
                break;
            }
        }
        let page = Page { newest, sigs };
        self.lock().pages.entry(*address).or_default().push(page.clone());
        Ok(page)
    }

    /// A signature from the first block at or after `t` (within the tolerance),
    /// with that block's time.
    async fn cursor<S: Source>(&self, c: &Counted<'_, S>, t: i64) -> Result<(Option<String>, i64), String> {
        let mut slot = self.seek(c, t).await?;
        for _ in 0..8 {
            if let Some(sig) = c.block_signature(slot).await? {
                let bt = match self.lock().times.get(&slot) {
                    Some(bt) => *bt,
                    None => t,
                };
                return Ok((Some(sig), bt.max(t)));
            }
            slot += 1;
        }
        Err(format!("no block with transactions found near slot {slot}"))
    }

    /// A slot whose block time is at or a little after `t`.
    async fn seek<S: Source>(&self, c: &Counted<'_, S>, t: i64) -> Result<u64, String> {
        // Two known points to start from: kept ones around t, else now.
        let known: Vec<(u64, i64)> = {
            let g = self.lock();
            let below = g.times.iter().rev().find(|(_, bt)| **bt <= t).map(|(s, bt)| (*s, *bt));
            let above = g.times.iter().find(|(_, bt)| **bt >= t).map(|(s, bt)| (*s, *bt));
            below.into_iter().chain(above).collect()
        };
        if let Some((s, bt)) = known.iter().find(|(_, bt)| *bt >= t && *bt - t <= SEEK_TOLERANCE_SECS) {
            let _ = bt;
            return Ok(*s);
        }
        let (mut a, mut b) = match known.as_slice() {
            [x, y] if x.0 != y.0 => (*x, *y),
            _ => {
                let s = c.slot().await?;
                let bt = self.time(c, s).await?.ok_or("the newest slot has no block time")?;
                // Devnet and mainnet make about 2.4 slots a second.
                let guess = s.saturating_sub(((bt - t).max(0) as f64 * 2.4) as u64);
                ((s, bt), (guess, self.time(c, guess).await?.unwrap_or(t)))
            }
        };
        for _ in 0..12 {
            let (lo_pt, hi_pt) = if a.1 <= b.1 { (a, b) } else { (b, a) };
            let best = [a, b].into_iter().filter(|(_, bt)| *bt >= t).min_by_key(|(_, bt)| *bt);
            if let Some((s, bt)) = best {
                if bt - t <= SEEK_TOLERANCE_SECS {
                    return Ok(s);
                }
            }
            let rate = if hi_pt.1 != lo_pt.1 { (hi_pt.0 as f64 - lo_pt.0 as f64) / (hi_pt.1 - lo_pt.1) as f64 } else { 2.4 };
            let rate = if rate.is_finite() && rate > 0.5 && rate < 10.0 { rate } else { 2.4 };
            // Aim a few seconds past t, so the block lands at or after it.
            let target = t + SEEK_TOLERANCE_SECS / 2;
            let from = if (a.1 - t).abs() < (b.1 - t).abs() { a } else { b };
            let next = (from.0 as f64 + (target - from.1) as f64 * rate).max(0.0) as u64;
            let next = if next == a.0 || next == b.0 { next + 1 } else { next };
            let mut s = next;
            let mut bt = None;
            for _ in 0..4 {
                bt = self.time(c, s).await?;
                if bt.is_some() {
                    break;
                }
                s += 1;
            }
            let Some(bt) = bt else { return Err(format!("no block times near slot {next}")) };
            (a, b) = (from, (s, bt));
        }
        Err(format!("couldn't find the slot for {t}"))
    }

    async fn time<S: Source>(&self, c: &Counted<'_, S>, slot: u64) -> Result<Option<i64>, String> {
        if let Some(bt) = self.lock().times.get(&slot) {
            return Ok(Some(*bt));
        }
        let bt = c.block_time(slot).await?;
        if let Some(bt) = bt {
            self.lock().times.insert(slot, bt);
        }
        Ok(bt)
    }

    /// The VAA written to `encoded_vaa` (by transactions other than the update itself).
    async fn vaa<S: Source>(&self, c: &Counted<'_, S>, encoded_vaa: &Pubkey, update_sig: &str) -> Result<Vec<u8>, (String, bool)> {
        if let Some(v) = self.lock().vaas.get(encoded_vaa) {
            return Ok(v.clone());
        }
        let rpc = |e: String| (format!("reading the encoded VAA's history failed: {e}"), true);
        let sigs = c.signatures(encoded_vaa, None, 20).await.map_err(rpc)?;
        let mut len = None;
        let mut buf: Vec<u8> = vec![];
        let mut written: Vec<(usize, usize)> = vec![];
        // Oldest first.
        for s in sigs.iter().rev().filter(|s| s.err.is_none() && s.signature != update_sig) {
            let Some(tx) = c.transaction(&s.signature).await.map_err(rpc)? else { continue };
            let (l, pieces) = vaa_writes(&tx, encoded_vaa);
            len = len.or(l);
            for (i, p) in pieces {
                if buf.len() < i + p.len() {
                    buf.resize(i + p.len(), 0);
                }
                buf[i..i + p.len()].copy_from_slice(&p);
                written.push((i, i + p.len()));
            }
            if let Some(l) = len {
                if covered(&written, l) {
                    buf.truncate(l);
                    if crate::pyth_post::guardian_set_index(&buf).is_none() {
                        return Err(("the VAA written to the encoded VAA account is malformed".into(), false));
                    }
                    self.lock().vaas.insert(*encoded_vaa, buf.clone());
                    return Ok(buf);
                }
            }
        }
        Err((format!("the VAA written to {encoded_vaa} couldn't be read back in full from its transactions"), false))
    }
}

/// Whether the byte ranges cover 0..len.
fn covered(ranges: &[(usize, usize)], len: usize) -> bool {
    let mut r = ranges.to_vec();
    r.sort();
    let mut end = 0;
    for (a, b) in r {
        if a > end {
            return false;
        }
        end = end.max(b);
    }
    end >= len
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    /// Recorded devnet history (tests/fixtures/pyth_history_devnet.json) as a
    /// [`Source`]: block times interpolated from the recorded signatures, a
    /// block's signature as "block:<slot>", which pages from that slot back.
    struct Recorded {
        feed_account: Pubkey,
        lists: HashMap<Pubkey, Vec<SigInfo>>,
        txs: HashMap<String, Value>,
        points: Vec<(u64, i64)>,
        calls: RefCell<Vec<String>>,
    }

    fn sigs(v: &Value) -> Vec<SigInfo> {
        serde_json::from_value(v.clone()).unwrap()
    }

    impl Recorded {
        fn load() -> Recorded {
            let f: Value = serde_json::from_str(include_str!("../tests/fixtures/pyth_history_devnet.json")).unwrap();
            let feed_account: Pubkey = f["feed_account"].as_str().unwrap().parse().unwrap();
            let mut lists = HashMap::new();
            lists.insert(feed_account, sigs(&f["feed"]));
            lists.insert(PUSH_ORACLE, sigs(&f["program"]));
            for (k, v) in f["encoded_vaas"].as_object().unwrap() {
                lists.insert(k.parse().unwrap(), sigs(v));
            }
            let txs: HashMap<String, Value> = f["transactions"].as_object().unwrap().iter().map(|(k, v)| (k.clone(), v.clone())).collect();
            let mut points: Vec<(u64, i64)> = lists[&feed_account].iter().map(|s| (s.slot, s.block_time.unwrap())).collect();
            points.sort();
            points.dedup_by_key(|p| p.0);
            Recorded { feed_account, lists, txs, points, calls: RefCell::new(vec![]) }
        }

        fn note(&self, what: &str) {
            self.calls.borrow_mut().push(what.into());
        }

        fn calls(&self) -> usize {
            self.calls.borrow().len()
        }
    }

    impl Source for Recorded {
        async fn slot(&self) -> Result<u64, String> {
            self.note("getSlot");
            Ok(self.points.last().unwrap().0 + 2_400) // about 1000 s after the recording
        }

        async fn block_time(&self, slot: u64) -> Result<Option<i64>, String> {
            self.note("getBlockTime");
            let (s0, t0) = self.points[0];
            let (s1, t1) = *self.points.last().unwrap();
            let rate = (s1 - s0) as f64 / (t1 - t0) as f64;
            Ok(Some(t0 + ((slot as f64 - s0 as f64) / rate).round() as i64))
        }

        async fn block_signature(&self, slot: u64) -> Result<Option<String>, String> {
            self.note("getBlock");
            Ok(Some(format!("block:{slot}")))
        }

        async fn signatures(&self, address: &Pubkey, before: Option<&str>, limit: usize) -> Result<Vec<SigInfo>, String> {
            self.note("getSignaturesForAddress");
            let all = self.lists.get(address).cloned().unwrap_or_default();
            let from = match before {
                None => 0,
                Some(b) => match b.strip_prefix("block:") {
                    Some(slot) => {
                        let slot: u64 = slot.parse().unwrap();
                        all.iter().position(|s| s.slot < slot).unwrap_or(all.len())
                    }
                    None => all.iter().position(|s| s.signature == b).map_or(all.len(), |i| i + 1),
                },
            };
            Ok(all[from..].iter().take(limit).cloned().collect())
        }

        async fn transaction(&self, signature: &str) -> Result<Option<Value>, String> {
            self.note("getTransaction");
            Ok(self.txs.get(signature).cloned())
        }
    }

    fn sol() -> [u8; 32] {
        crate::feeds::by_symbol("SOL/USD").unwrap().id()
    }

    fn run<F: std::future::Future>(f: F) -> F::Output {
        tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(f)
    }

    // The recording: SOL/USD updates pushed with publish times 1796401204 (previous
    // 1796401203), 1796401236 (1796401235) and 1796401267 (1796401266).

    #[test]
    fn the_discriminators_are_anchors() {
        use sha2::{Digest, Sha256};
        let d = |n: &str| -> [u8; 8] { Sha256::digest(format!("global:{n}").as_bytes())[..8].try_into().unwrap() };
        assert_eq!(UPDATE_PRICE_FEED, d("update_price_feed"));
        assert_eq!(WRITE_ENCODED_VAA, d("write_encoded_vaa"));
    }

    #[test]
    fn the_first_pushed_update_at_or_after_the_moment_is_found_and_says_if_it_is_canonical() {
        let r = Recorded::load();
        let h = ChainHistory::default();
        let now = 1_796_402_300;
        // Exactly at a publish time whose previous update was before it: canonical.
        let f = run(h.update_at(&r, &r.feed_account, &sol(), 1_796_401_236, 1_796_401_236 + 120, now, MAX_CALLS)).unwrap();
        assert_eq!((f.message.publish_time, f.message.prev_publish_time, f.canonical), (1_796_401_236, 1_796_401_235, true));
        // The rebuilt update parses back: the VAA (guardian set 1) and the feed's message.
        assert_eq!(crate::pyth_post::guardian_set_index(&f.update.vaa), Some(1));
        let (_, msg) = f.update.for_feed(&sol()).expect("the feed's update");
        assert_eq!(msg, f.message);
        // Seek (slot, block times, a block) + two pages + the update + the encoded VAA's two calls.
        assert!(f.calls <= 16, "{} calls: {:?}", f.calls, r.calls.borrow());
        let first = r.calls();

        // A moment a few seconds earlier gets the same update, but it isn't the
        // first update at or after that moment (its previous one came after it).
        let f = run(h.update_at(&r, &r.feed_account, &sol(), 1_796_401_230, 1_796_401_230 + 120, now, MAX_CALLS)).unwrap();
        assert_eq!((f.message.publish_time, f.canonical), (1_796_401_236, false));
        // Already learned: the pages and transactions are kept.
        assert!(r.calls() - first <= 2, "{:?}", &r.calls.borrow()[first..]);

        // Asked again: from the cache.
        let again = run(h.update_at(&r, &r.feed_account, &sol(), 1_796_401_236, 1_796_401_236 + 120, now, MAX_CALLS)).unwrap();
        assert_eq!(again.calls, 0);
        assert_eq!(again.signature, f.signature);
    }

    #[test]
    fn a_window_that_just_ended_is_read_from_the_newest_pages_without_seeking() {
        let r = Recorded::load();
        let h = ChainHistory::default();
        // A few seconds after the window (+20 s) and its landing time: no block times needed.
        let f = run(h.update_at(&r, &r.feed_account, &sol(), 1_796_401_236, 1_796_401_256, 1_796_401_300, MAX_CALLS)).unwrap();
        assert_eq!(f.message.publish_time, 1_796_401_236);
        let calls = r.calls.borrow().clone();
        assert!(!calls.iter().any(|c| c == "getBlockTime" || c == "getBlock"), "{calls:?}");
        // Two pages, the update, the encoded VAA's signatures and its write.
        assert_eq!(f.calls, 5, "{calls:?}");
    }

    #[test]
    fn an_update_published_after_the_window_or_none_at_all_is_a_lasting_no() {
        let r = Recorded::load();
        let h = ChainHistory::default();
        let now = 1_796_402_300;
        // The next update after 1796401240 was published at 1796401267: past a 20 s window.
        let e = run(h.update_at(&r, &r.feed_account, &sol(), 1_796_401_240, 1_796_401_260, now, MAX_CALLS)).unwrap_err();
        assert!(!e.retry && e.reason.contains("after the reading window"), "{e:?}");
        // After the last recorded update nothing was pushed (in the recording).
        let e = run(h.update_at(&r, &r.feed_account, &sol(), 1_796_401_268, 1_796_401_275, now, MAX_CALLS)).unwrap_err();
        assert!(!e.retry && e.reason.contains("no update of the feed was pushed"), "{e:?}");
        // Another feed: none of these are its updates.
        let e = run(h.update_at(&r, &r.feed_account, &[7; 32], 1_796_401_200, 1_796_401_240, now, MAX_CALLS)).unwrap_err();
        assert!(!e.retry);
        // A lasting no isn't asked for again.
        let before = r.calls();
        assert_eq!(run(h.update_at(&r, &r.feed_account, &sol(), 1_796_401_240, 1_796_401_260, now, MAX_CALLS)).unwrap_err().calls, 0);
        assert_eq!(r.calls(), before);
    }

    #[test]
    fn missing_history_and_the_call_cap_fail_cleanly() {
        // The call cap: gives up with the reason, worth trying again later.
        let r = Recorded::load();
        let h = ChainHistory::default();
        let e = run(h.update_at(&r, &r.feed_account, &sol(), 1_796_401_236, 1_796_401_356, 1_796_402_300, 3)).unwrap_err();
        assert!(e.retry && e.reason.contains("more than 3 RPC calls"), "{e:?}");
        assert_eq!(e.calls, 3);

        // The encoded VAA's write transaction is gone: can't rebuild, says why.
        let mut r = Recorded::load();
        let writes: Vec<String> = r
            .lists
            .iter()
            .filter(|(k, _)| **k != r.feed_account && **k != PUSH_ORACLE)
            .flat_map(|(_, v)| v.iter().map(|s| s.signature.clone()))
            .filter(|s| r.txs.get(s).is_some_and(|tx| instructions(tx).iter().any(|(p, _, _)| *p == WORMHOLE_PROGRAM) && !instructions(tx).iter().any(|(p, _, _)| *p == PUSH_ORACLE)))
            .collect();
        assert_eq!(writes.len(), 3, "one write transaction per update");
        for w in &writes {
            r.txs.remove(w);
        }
        let h = ChainHistory::default();
        let e = run(h.update_at(&r, &r.feed_account, &sol(), 1_796_401_236, 1_796_401_356, 1_796_402_300, MAX_CALLS)).unwrap_err();
        assert!(e.reason.contains("couldn't be read back in full"), "{e:?}");

        // A window that hasn't ended yet isn't looked at.
        let r = Recorded::load();
        let e = run(ChainHistory::default().update_at(&r, &r.feed_account, &sol(), 1_796_401_236, 1_796_401_356, 1_796_401_300, MAX_CALLS)).unwrap_err();
        assert!(e.retry && r.calls() == 0, "{e:?}");
    }

    #[test]
    fn byte_ranges_cover_a_vaa() {
        assert!(covered(&[(0, 100), (100, 292)], 292));
        assert!(covered(&[(100, 292), (0, 150)], 292));
        assert!(!covered(&[(0, 100), (101, 292)], 292));
        assert!(!covered(&[(0, 100)], 292));
    }
}
