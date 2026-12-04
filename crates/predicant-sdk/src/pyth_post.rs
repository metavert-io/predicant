//! Post a Pyth price update from Hermes (or any Hermes-format update data) as a
//! fully verified `PriceUpdateV2` account, so a price market can take a reading
//! whose moment the live sponsored feed account has already moved past.
//!
//! The program accepts only fully verified accounts, so this uses the Wormhole
//! encoded-VAA flow, not `post_update_atomic` (which verifies only some of the
//! guardian signatures):
//!
//! 1. create an `EncodedVaa` account (Wormhole program), `init_encoded_vaa`,
//!    `write_encoded_vaa` (in as many pieces as the transaction size needs),
//!    `verify_encoded_vaa_v1` against the guardian set that signed it;
//! 2. the Pyth receiver's `post_update` with the Merkle update for the feed,
//!    which writes a `PriceUpdateV2` account marked `Full`;
//! 3. whatever uses the account (the market's `observe_pyth`), then
//!    `reclaim_rent` and `close_encoded_vaa` hand both accounts' rent back.
//!
//! Instruction names, account lists and argument layouts follow the IDLs
//! shipped in Pyth's `@pythnetwork/pyth-solana-receiver` (0.17.0); the
//! discriminators are Anchor's (`sha256("global:<name>")[..8]`) and were
//! checked against the programs deployed on devnet (and `post_update` against a
//! live sponsored-feed update there). The receiver's config account, read on
//! devnet and mainnet alike, names the same Wormhole program and Pythnet
//! emitter.

use std::sync::Mutex;

use anchor_lang::prelude::{AccountMeta, Pubkey};
use anchor_lang::solana_program::instruction::Instruction;
use anchor_lang::solana_program::system_program;
use base64::{engine::general_purpose::STANDARD as B64, Engine};
use solana_hash::Hash;
use solana_keypair::Keypair;
use solana_signer::Signer;

use crate::rpc::Rpc;
use crate::tx;

/// Pyth's Wormhole receiver (the same address on every SVM network).
pub const WORMHOLE_PROGRAM: Pubkey = Pubkey::from_str_const("HDwcJBJXjL9FpJ7UBsYBtaDjsBUhuLCUYoz3zr8SWWaQ");
pub const RECEIVER_PROGRAM: Pubkey = predicant::pyth::RECEIVER_PROGRAM;
/// Pyth's Hermes service. Since August 2026 it needs an API key (`PYTH_API_KEY`,
/// sent as a bearer token); any Hermes-compatible URL works.
pub const DEFAULT_HERMES_URL: &str = "https://hermes.pyth.network";

/// Bytes before the VAA in an `EncodedVaa` account: discriminator, status,
/// write authority, version, and the VAA's length.
pub const ENCODED_VAA_HEADER: usize = 46;
/// Space the receiver allocates for a `PriceUpdateV2` account.
pub const PRICE_UPDATE_V2_SPACE: usize = 134;

const INIT_ENCODED_VAA: [u8; 8] = [209, 193, 173, 25, 91, 202, 181, 218];
const WRITE_ENCODED_VAA: [u8; 8] = [199, 208, 110, 177, 150, 76, 118, 42];
const VERIFY_ENCODED_VAA_V1: [u8; 8] = [103, 56, 177, 229, 240, 103, 68, 73];
const CLOSE_ENCODED_VAA: [u8; 8] = [48, 221, 174, 198, 231, 7, 152, 38];
const POST_UPDATE: [u8; 8] = [133, 95, 207, 175, 11, 79, 118, 44];
const RECLAIM_RENT: [u8; 8] = [218, 200, 19, 197, 227, 89, 192, 22];
/// Accumulator update data ("PNAU"), version 1.0.
const ACCUMULATOR_MAGIC: &[u8; 4] = b"PNAU";

// ---------------------------------------------------------------- update data

/// One feed's message with its Merkle proof against the VAA's root.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MerkleUpdate {
    pub message: Vec<u8>,
    pub proof: Vec<[u8; 20]>,
}

/// Hermes's binary update data: a Wormhole VAA and the feeds' Merkle updates.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccumulatorUpdate {
    pub vaa: Vec<u8>,
    pub updates: Vec<MerkleUpdate>,
}

/// A Pyth price-feed message, as the receiver will write it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PriceMessage {
    pub feed_id: [u8; 32],
    pub price: i64,
    pub conf: u64,
    pub expo: i32,
    pub publish_time: i64,
    pub prev_publish_time: i64,
}

struct Cursor<'a> {
    d: &'a [u8],
    o: usize,
}

impl<'a> Cursor<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], String> {
        let end = self.o.checked_add(n).filter(|e| *e <= self.d.len()).ok_or("update data ends early")?;
        let s = &self.d[self.o..end];
        self.o = end;
        Ok(s)
    }
    fn u8(&mut self) -> Result<u8, String> {
        Ok(self.take(1)?[0])
    }
    fn u16_be(&mut self) -> Result<u16, String> {
        Ok(u16::from_be_bytes(self.take(2)?.try_into().unwrap()))
    }
}

/// Parse Hermes's binary update data (accumulator format 1.x, Wormhole Merkle).
pub fn parse_accumulator(data: &[u8]) -> Result<AccumulatorUpdate, String> {
    let mut c = Cursor { d: data, o: 0 };
    if c.take(4)? != ACCUMULATOR_MAGIC {
        return Err("not Pyth accumulator update data (no PNAU header)".into());
    }
    let (major, _minor) = (c.u8()?, c.u8()?);
    if major != 1 {
        return Err(format!("accumulator update data version {major} isn't supported"));
    }
    let trailing = c.u8()? as usize;
    c.take(trailing)?;
    if c.u8()? != 0 {
        return Err("not a Wormhole Merkle update".into());
    }
    let vaa_len = c.u16_be()? as usize;
    let vaa = c.take(vaa_len)?.to_vec();
    let n = c.u8()?;
    let mut updates = Vec::with_capacity(n as usize);
    for _ in 0..n {
        let len = c.u16_be()? as usize;
        let message = c.take(len)?.to_vec();
        let nodes = c.u8()?;
        let mut proof = Vec::with_capacity(nodes as usize);
        for _ in 0..nodes {
            proof.push(c.take(20)?.try_into().unwrap());
        }
        updates.push(MerkleUpdate { message, proof });
    }
    if c.o != data.len() {
        return Err("unexpected bytes after the updates".into());
    }
    Ok(AccumulatorUpdate { vaa, updates })
}

/// Parse a price-feed message (big-endian fields, variant 0). None for any
/// other message (a TWAP message, for example).
pub fn parse_price_message(msg: &[u8]) -> Option<PriceMessage> {
    if msg.len() < 85 || msg[0] != 0 {
        return None;
    }
    let i64_at = |o: usize| i64::from_be_bytes(msg[o..o + 8].try_into().unwrap());
    let mut feed_id = [0u8; 32];
    feed_id.copy_from_slice(&msg[1..33]);
    Some(PriceMessage {
        feed_id,
        price: i64_at(33),
        conf: u64::from_be_bytes(msg[41..49].try_into().unwrap()),
        expo: i32::from_be_bytes(msg[49..53].try_into().unwrap()),
        publish_time: i64_at(53),
        prev_publish_time: i64_at(61),
    })
}

impl AccumulatorUpdate {
    /// The update for `feed_id`, with its parsed message.
    pub fn for_feed(&self, feed_id: &[u8; 32]) -> Option<(&MerkleUpdate, PriceMessage)> {
        self.updates.iter().find_map(|u| parse_price_message(&u.message).filter(|p| p.feed_id == *feed_id).map(|p| (u, p)))
    }
}

/// The guardian set index a VAA was signed by (big-endian, after the version byte).
pub fn guardian_set_index(vaa: &[u8]) -> Option<u32> {
    vaa.get(1..5).map(|b| u32::from_be_bytes(b.try_into().unwrap()))
}

// ---------------------------------------------------------------- Hermes

/// `GET {base}/v2/updates/price/{publish_time}`: Hermes answers with each
/// feed's first update whose publish time is at or after `publish_time`.
pub fn hermes_url(base: &str, feed_id: &[u8; 32], publish_time: i64) -> String {
    format!(
        "{}/v2/updates/price/{publish_time}?ids[]={}&encoding=base64&parsed=false",
        base.trim_end_matches('/'),
        hex::encode(feed_id)
    )
}

/// The binary update data in a Hermes answer (`binary.data[0]`, base64).
pub fn hermes_binary(body: &serde_json::Value) -> Result<Vec<u8>, String> {
    let enc = body["binary"]["encoding"].as_str().unwrap_or("base64");
    let s = body["binary"]["data"][0].as_str().ok_or("Hermes sent no update data")?;
    match enc {
        "base64" => B64.decode(s).map_err(|e| format!("Hermes update data isn't base64: {e}")),
        "hex" => hex::decode(s.trim_start_matches("0x")).map_err(|e| format!("Hermes update data isn't hex: {e}")),
        other => Err(format!("Hermes update data in an unknown encoding {other}")),
    }
}

/// Fetch the first update of `feed_id` at or after `publish_time` from Hermes.
/// `api_key` goes in an `Authorization: Bearer` header.
pub async fn hermes_update(
    http: &reqwest::Client,
    base: &str,
    api_key: Option<&str>,
    feed_id: &[u8; 32],
    publish_time: i64,
) -> Result<AccumulatorUpdate, String> {
    let url = hermes_url(base, feed_id, publish_time);
    let mut req = http.get(&url).timeout(std::time::Duration::from_secs(15));
    if let Some(k) = api_key.filter(|k| !k.is_empty()) {
        req = req.bearer_auth(k);
    }
    let resp = req.send().await.map_err(|e| format!("Hermes didn't answer: {e}"))?;
    let status = resp.status();
    let body = resp.text().await.map_err(|e| format!("Hermes's answer broke off: {e}"))?;
    if status.as_u16() == 401 || status.as_u16() == 403 {
        return Err(format!(
            "Hermes refused the request ({status}): it needs a Pyth API key in PYTH_API_KEY{}",
            if api_key.is_some_and(|k| !k.is_empty()) { " (the one set was refused)" } else { "" }
        ));
    }
    if !status.is_success() {
        let short: String = body.chars().take(200).collect();
        return Err(format!("Hermes answered {status}: {short}"));
    }
    let v: serde_json::Value = serde_json::from_str(&body).map_err(|e| format!("Hermes's answer isn't JSON: {e}"))?;
    parse_accumulator(&hermes_binary(&v)?)
}

// ---------------------------------------------------------------- addresses and instructions

pub fn guardian_set_pda(index: u32) -> Pubkey {
    Pubkey::find_program_address(&[b"GuardianSet", &index.to_be_bytes()], &WORMHOLE_PROGRAM).0
}

pub fn config_pda() -> Pubkey {
    Pubkey::find_program_address(&[b"config"], &RECEIVER_PROGRAM).0
}

pub fn treasury_pda(treasury_id: u8) -> Pubkey {
    Pubkey::find_program_address(&[b"treasury", &[treasury_id]], &RECEIVER_PROGRAM).0
}

/// System program `create_account`, owned by the Wormhole program.
pub fn create_encoded_vaa(payer: &Pubkey, encoded_vaa: &Pubkey, vaa_len: usize, lamports: u64) -> Instruction {
    let mut data = Vec::with_capacity(52);
    data.extend_from_slice(&0u32.to_le_bytes());
    data.extend_from_slice(&lamports.to_le_bytes());
    data.extend_from_slice(&((ENCODED_VAA_HEADER + vaa_len) as u64).to_le_bytes());
    data.extend_from_slice(WORMHOLE_PROGRAM.as_ref());
    Instruction {
        program_id: system_program::ID,
        accounts: vec![AccountMeta::new(*payer, true), AccountMeta::new(*encoded_vaa, true)],
        data,
    }
}

pub fn init_encoded_vaa(write_authority: &Pubkey, encoded_vaa: &Pubkey) -> Instruction {
    Instruction {
        program_id: WORMHOLE_PROGRAM,
        accounts: vec![AccountMeta::new_readonly(*write_authority, true), AccountMeta::new(*encoded_vaa, false)],
        data: INIT_ENCODED_VAA.to_vec(),
    }
}

/// `write_encoded_vaa { index: u32, data: bytes }`.
pub fn write_encoded_vaa(write_authority: &Pubkey, encoded_vaa: &Pubkey, index: u32, chunk: &[u8]) -> Instruction {
    let mut data = WRITE_ENCODED_VAA.to_vec();
    data.extend_from_slice(&index.to_le_bytes());
    data.extend_from_slice(&(chunk.len() as u32).to_le_bytes());
    data.extend_from_slice(chunk);
    Instruction {
        program_id: WORMHOLE_PROGRAM,
        accounts: vec![AccountMeta::new_readonly(*write_authority, true), AccountMeta::new(*encoded_vaa, false)],
        data,
    }
}

pub fn verify_encoded_vaa_v1(write_authority: &Pubkey, encoded_vaa: &Pubkey, guardian_set: &Pubkey) -> Instruction {
    Instruction {
        program_id: WORMHOLE_PROGRAM,
        accounts: vec![
            AccountMeta::new_readonly(*write_authority, true),
            AccountMeta::new(*encoded_vaa, false),
            AccountMeta::new_readonly(*guardian_set, false),
        ],
        data: VERIFY_ENCODED_VAA_V1.to_vec(),
    }
}

/// Close an encoded VAA account; its rent goes back to the write authority.
pub fn close_encoded_vaa(write_authority: &Pubkey, encoded_vaa: &Pubkey) -> Instruction {
    Instruction {
        program_id: WORMHOLE_PROGRAM,
        accounts: vec![AccountMeta::new(*write_authority, true), AccountMeta::new(*encoded_vaa, false)],
        data: CLOSE_ENCODED_VAA.to_vec(),
    }
}

/// The receiver's `post_update { merkle_price_update: { message, proof }, treasury_id }`,
/// with `payer` as the write authority.
pub fn post_update(payer: &Pubkey, encoded_vaa: &Pubkey, price_update: &Pubkey, treasury_id: u8, u: &MerkleUpdate) -> Instruction {
    let mut data = POST_UPDATE.to_vec();
    data.extend_from_slice(&(u.message.len() as u32).to_le_bytes());
    data.extend_from_slice(&u.message);
    data.extend_from_slice(&(u.proof.len() as u32).to_le_bytes());
    for node in &u.proof {
        data.extend_from_slice(node);
    }
    data.push(treasury_id);
    Instruction {
        program_id: RECEIVER_PROGRAM,
        accounts: vec![
            AccountMeta::new(*payer, true),
            AccountMeta::new_readonly(*encoded_vaa, false),
            AccountMeta::new_readonly(config_pda(), false),
            AccountMeta::new(treasury_pda(treasury_id), false),
            AccountMeta::new(*price_update, true),
            AccountMeta::new_readonly(system_program::ID, false),
            AccountMeta::new_readonly(*payer, true),
        ],
        data,
    }
}

/// Close a price update account written by `payer`; its rent goes back to `payer`.
pub fn reclaim_rent(payer: &Pubkey, price_update: &Pubkey) -> Instruction {
    Instruction {
        program_id: RECEIVER_PROGRAM,
        accounts: vec![AccountMeta::new(*payer, true), AccountMeta::new(*price_update, false)],
        data: RECLAIM_RENT.to_vec(),
    }
}

/// The receiver's fee for one update (lamports), from its config account:
/// governance authority, optional target authority, Wormhole program, data
/// sources, then the fee. None if the account can't be read that way.
pub fn receiver_fee(config: &[u8]) -> Option<u64> {
    let mut o = 8 + 32;
    o += match *config.get(o)? {
        0 => 1,
        1 => 33,
        _ => return None,
    };
    o += 32;
    let n = u32::from_le_bytes(config.get(o..o + 4)?.try_into().ok()?) as usize;
    o += 4 + n.checked_mul(34)?;
    Some(u64::from_le_bytes(config.get(o..o + 8)?.try_into().ok()?))
}

/// The receiver's fee for one update, read from its config once per process
/// (0 on devnet and mainnet as of December 2026). None if it can't be read.
pub async fn update_fee(rpc: &Rpc) -> Option<u64> {
    static FEE: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    if let Some(f) = FEE.get() {
        return Some(*f);
    }
    let a = rpc.account(&config_pda()).await.ok()??;
    let f = receiver_fee(&a.data)?;
    Some(*FEE.get_or_init(|| f))
}

/// Fees (lamports) for posting `update` with `then`: 5,000 a signature plus the
/// receiver's fee.
pub fn posting_fee(payer: &Pubkey, update: &AccumulatorUpdate, feed_id: &[u8; 32], then: &dyn Fn(&Pubkey) -> Vec<Instruction>, keep: bool, receiver_fee: u64) -> Option<u64> {
    let (merkle, _) = update.for_feed(feed_id)?;
    let (vaa, pu) = (Pubkey::new_unique(), Pubkey::new_unique());
    let txs = plan(payer, &vaa, &pu, &update.vaa, merkle, 0, 0, then(&pu), keep).ok()?;
    Some(plan_signatures(&txs, payer) * 5_000 + receiver_fee)
}

// ---------------------------------------------------------------- transactions

/// Wire size of a transaction with these instructions (signatures included).
pub fn wire_size(ixs: &[Instruction], payer: &Pubkey) -> usize {
    tx::wire(&tx::message(ixs, payer, Hash::default()), &[]).len()
}

fn signatures(ixs: &[Instruction], payer: &Pubkey) -> u64 {
    tx::message(ixs, payer, Hash::default()).header.num_required_signatures as u64
}

/// The transactions that post `update` (with its VAA) as `price_update`:
/// creating, writing and verifying the encoded VAA (as few transactions as fit),
/// then one that posts the update, runs `then`, and, unless `keep`, reclaims
/// both accounts' rent. If that last one doesn't fit, it is split in two: post
/// and close the VAA, then `then` and reclaim.
#[allow(clippy::too_many_arguments)]
pub fn plan(
    payer: &Pubkey,
    encoded_vaa: &Pubkey,
    price_update: &Pubkey,
    vaa: &[u8],
    update: &MerkleUpdate,
    treasury_id: u8,
    vaa_rent: u64,
    then: Vec<Instruction>,
    keep: bool,
) -> Result<Vec<Vec<Instruction>>, String> {
    let limit = tx::LEGACY_TX_LIMIT;
    let gs = guardian_set_pda(guardian_set_index(vaa).ok_or("the VAA is too short")?);
    let mut txs = vec![];
    let mut cur = vec![create_encoded_vaa(payer, encoded_vaa, vaa.len(), vaa_rent), init_encoded_vaa(payer, encoded_vaa)];
    let mut off = 0usize;
    while off < vaa.len() {
        let mut probe = cur.clone();
        probe.push(write_encoded_vaa(payer, encoded_vaa, off as u32, &[]));
        let base = wire_size(&probe, payer);
        // Two bytes of slack: the instruction's data length may take one more byte.
        let room = limit.saturating_sub(base + 2);
        if room < 32 {
            if cur.is_empty() {
                return Err("a VAA write doesn't fit in a transaction".into());
            }
            txs.push(std::mem::take(&mut cur));
            continue;
        }
        let n = room.min(vaa.len() - off);
        cur.push(write_encoded_vaa(payer, encoded_vaa, off as u32, &vaa[off..off + n]));
        off += n;
    }
    let verify = verify_encoded_vaa_v1(payer, encoded_vaa, &gs);
    let mut with = cur.clone();
    with.push(verify.clone());
    if wire_size(&with, payer) <= limit {
        txs.push(with);
    } else {
        txs.push(cur);
        txs.push(vec![verify]);
    }

    let post = post_update(payer, encoded_vaa, price_update, treasury_id, update);
    let close_vaa = close_encoded_vaa(payer, encoded_vaa);
    let mut last = vec![post.clone()];
    last.extend(then.iter().cloned());
    if !keep {
        last.push(reclaim_rent(payer, price_update));
    }
    last.push(close_vaa.clone());
    if wire_size(&last, payer) <= limit {
        txs.push(last);
    } else {
        let first = vec![post, close_vaa];
        let mut second = then;
        if !keep {
            second.push(reclaim_rent(payer, price_update));
        }
        for t in [&first, &second] {
            if wire_size(t, payer) > limit {
                return Err("the price update doesn't fit in a transaction".into());
            }
        }
        txs.push(first);
        if !second.is_empty() {
            txs.push(second);
        }
    }
    Ok(txs)
}

/// Signatures (each a 5,000-lamport fee) the transactions need.
pub fn plan_signatures(txs: &[Vec<Instruction>], payer: &Pubkey) -> u64 {
    txs.iter().map(|t| signatures(t, payer)).sum()
}

/// Accounts a posting created and hasn't closed yet (its rent is still out),
/// so a later attempt can close them after a failure or an interrupted run.
#[derive(Default)]
pub struct OpenAccounts(Mutex<Vec<(Pubkey, bool)>>);

impl OpenAccounts {
    fn add(&self, key: Pubkey, encoded_vaa: bool) {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).push((key, encoded_vaa));
    }
    fn remove(&self, key: &Pubkey) {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).retain(|(k, _)| k != key);
    }
    /// (address, whether it is an encoded VAA rather than a price update).
    pub fn list(&self) -> Vec<(Pubkey, bool)> {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// Close every listed account that still exists (one read, one
    /// transaction). Returns the addresses closed.
    pub async fn close_all(&self, rpc: &Rpc, payer: &Keypair) -> Result<Vec<Pubkey>, String> {
        let open = self.list();
        if open.is_empty() {
            return Ok(vec![]);
        }
        let keys: Vec<Pubkey> = open.iter().map(|x| x.0).collect();
        let found = rpc.multiple_accounts(&keys).await.map_err(|e| e.to_string())?;
        let mut ixs = vec![];
        let mut closing = vec![];
        for ((k, vaa), a) in open.iter().zip(found) {
            match a {
                None => self.remove(k),
                Some(_) => {
                    ixs.push(if *vaa { close_encoded_vaa(&payer.pubkey(), k) } else { reclaim_rent(&payer.pubkey(), k) });
                    closing.push(*k);
                }
            }
        }
        if ixs.is_empty() {
            return Ok(vec![]);
        }
        tx::send(rpc, &ixs, payer, &[], false).await.map_err(|e| e.to_string())?;
        for k in &closing {
            self.remove(k);
        }
        Ok(closing)
    }
}

/// What a posting did.
#[derive(Debug, Clone)]
pub struct Posted {
    pub price_update: Pubkey,
    pub encoded_vaa: Pubkey,
    pub reading: PriceMessage,
    /// Every transaction sent, in order.
    pub signatures: Vec<String>,
    /// Whether the price update account was left open (`keep`).
    pub kept: bool,
}

/// Post `update` (for `feed_id`) as a fully verified `PriceUpdateV2` account,
/// send `then(&price_update)` with it, and (unless `keep`) close it and the
/// encoded VAA so their rent comes back. Accounts created and not yet closed are
/// listed in `open` while the posting runs; on failure it tries once to close
/// them, and what is still open stays listed for [`OpenAccounts::close_all`].
pub async fn post(
    rpc: &Rpc,
    payer: &Keypair,
    update: &AccumulatorUpdate,
    feed_id: &[u8; 32],
    then: &dyn Fn(&Pubkey) -> Vec<Instruction>,
    keep: bool,
    open: &OpenAccounts,
) -> Result<Posted, String> {
    let (merkle, reading) = update.for_feed(feed_id).ok_or("the update data has no price for this feed")?;
    let vaa_kp = Keypair::new();
    let pu_kp = Keypair::new();
    let (vaa_key, pu_key) = (vaa_kp.pubkey(), pu_kp.pubkey());
    let rent = rpc.rent_exempt_minimum(ENCODED_VAA_HEADER + update.vaa.len()).await.map_err(|e| e.to_string())?;
    let treasury_id: u8 = rand::Rng::gen(&mut rand::thread_rng());
    let txs = plan(&payer.pubkey(), &vaa_key, &pu_key, &update.vaa, merkle, treasury_id, rent, then(&pu_key), keep)?;
    let mut sigs = vec![];
    let result: Result<(), String> = async {
        for (i, ixs) in txs.iter().enumerate() {
            if i == 0 {
                open.add(vaa_key, true);
            }
            let posts = ixs.iter().any(|ix| ix.program_id == RECEIVER_PROGRAM && ix.data.starts_with(&POST_UPDATE));
            if posts {
                open.add(pu_key, false);
            }
            let s = tx::send(rpc, ixs, payer, &[&vaa_kp, &pu_kp], false).await.map_err(|e| match e.program_error() {
                Some(name) => format!("{name}: {e}"),
                None => e.to_string(),
            })?;
            sigs.push(s.signature);
            for ix in ixs {
                if ix.program_id == WORMHOLE_PROGRAM && ix.data == CLOSE_ENCODED_VAA {
                    open.remove(&vaa_key);
                }
                if ix.program_id == RECEIVER_PROGRAM && ix.data == RECLAIM_RENT {
                    open.remove(&pu_key);
                }
            }
        }
        Ok(())
    }
    .await;
    if let Err(e) = result {
        let _ = open.close_all(rpc, payer).await;
        return Err(e);
    }
    if keep {
        // Left open on purpose: not something to clean up.
        open.remove(&pu_key);
    }
    Ok(Posted { price_update: pu_key, encoded_vaa: vaa_key, reading, signatures: sigs, kept: keep })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::str::FromStr;

    /// A SOL/USD update rebuilt from a sponsored-feed update on devnet
    /// (2026-12-04, publish time 1796391375): its VAA from the encoded VAA's
    /// writes and its Merkle update from the push oracle's `update_price_feed`.
    pub(crate) const SOL_UPDATE_B64: &str = "UE5BVQEAAAABJAEAAAABAwD7N47EFMPh/hdGghUUyIBE8lUO5knl4u6h69DcVchvjVcl47/0kVkDNQK1RUICAK7E3+NtTRi/+ejOgAby/I2GAAFQxXo11HXjEshjAvEvv2OhcaJ9CofQcwW7hHkrn8JLvG++erMnuBaJbeQ6EpgpW7N4n2zsa92ffbpVt600BHVXAQIkoxudseo2f8AQ4husNdeBv000K4XKumm5YTMbGdL9wgdaMUsqykuXvtPjq9PbWRRawi9mMrQcptL2wZ1kACEaAWsSwc8AAAAAABpQeXRobmV0UHl0aG5ldFB5dGhuZXRQeXRobmV0UHl0aAAAAAhddyQsAEFVV1YAAAAACF13JCwAAAAAGdxgMCUaCl/XGWc9nNggT728ErQBAFUA7w2Lb9os66QdoV1AldHaOSoNL47Qxse8D0z6yMKAtW0AAAABiHrMRQAAAAAAIdWp////+AAAAABrEsHPAAAAAGsSwc4AAAABiniUvAAAAAAALMa2DLaRa2omqpATMKlUP6spCXNBKSMYZLCryIieID2/W91VpizNzoQugpop4DUES8UmuMdqRsFwbNySB2m34r54oTmkueMYGa3wuXKRBogNnu9v9fogulBIg8FUx9ii6Wu/rvChht26ChK8IaoaB04aIpbPXW27AGfbNHpUe3rKntSXOfEgDLmE5Qa6uA8L4l6GdjEIxN+/t6QTlAbPGsncgVFFJLKN7XcrxJXSsa27N0dGbLWgopPjXI2E008GnRvDA4SGVtptoaTqpZQDNZPlk//9HOni8iz16x6AjEGg7cnBxZQrio2cQrTJCuXZUbG3Jw==";

    fn sol() -> [u8; 32] {
        crate::feeds::by_symbol("SOL/USD").unwrap().id()
    }

    #[test]
    fn discriminators_are_anchors() {
        use sha2::{Digest, Sha256};
        let d = |n: &str| -> [u8; 8] { Sha256::digest(format!("global:{n}").as_bytes())[..8].try_into().unwrap() };
        assert_eq!(INIT_ENCODED_VAA, d("init_encoded_vaa"));
        assert_eq!(WRITE_ENCODED_VAA, d("write_encoded_vaa"));
        assert_eq!(VERIFY_ENCODED_VAA_V1, d("verify_encoded_vaa_v1"));
        assert_eq!(CLOSE_ENCODED_VAA, d("close_encoded_vaa"));
        assert_eq!(POST_UPDATE, d("post_update"));
        assert_eq!(RECLAIM_RENT, d("reclaim_rent"));
    }

    #[test]
    fn addresses_match_the_deployed_ones() {
        // As seen in the push oracle's update transactions on devnet.
        assert_eq!(config_pda(), Pubkey::from_str("DaWUKXCyXsnzcvLUyeJRWou8KTn7XtadgTsdhJ6RHS7b").unwrap());
    }

    #[test]
    fn hermes_update_data_parses() {
        let u = parse_accumulator(&B64.decode(SOL_UPDATE_B64).unwrap()).unwrap();
        assert_eq!(u.vaa.len(), 292);
        assert_eq!(guardian_set_index(&u.vaa), Some(1));
        assert_eq!(u.updates.len(), 1);
        let (m, p) = u.for_feed(&sol()).expect("SOL/USD");
        assert_eq!(m.proof.len(), 12);
        assert_eq!((p.publish_time, p.prev_publish_time, p.expo, p.price), (1_796_391_375, 1_796_391_374, -8, 6_584_716_357));
        assert!(u.for_feed(&[9; 32]).is_none());
        // Truncated or foreign data is refused, not misread.
        let raw = B64.decode(SOL_UPDATE_B64).unwrap();
        assert!(parse_accumulator(&raw[..raw.len() - 1]).is_err());
        assert!(parse_accumulator(b"PNAX").is_err());
        let body = serde_json::json!({"binary": {"encoding": "base64", "data": [SOL_UPDATE_B64]}});
        assert_eq!(hermes_binary(&body).unwrap(), raw);
    }

    #[test]
    fn hermes_asks_for_the_first_update_at_or_after_the_moment() {
        assert_eq!(
            hermes_url("https://hermes.pyth.network/", &sol(), 1_796_391_375),
            "https://hermes.pyth.network/v2/updates/price/1796391375?ids[]=ef0d8b6fda2ceba41da15d4095d1da392a0d2f8ed0c6c7bc0f4cfac8c280b56d&encoding=base64&parsed=false"
        );
    }

    #[test]
    fn the_config_fee_is_read() {
        let mut c = vec![0u8; 8 + 32];
        c.push(0); // no target authority
        c.extend_from_slice(WORMHOLE_PROGRAM.as_ref());
        c.extend_from_slice(&1u32.to_le_bytes());
        c.extend_from_slice(&26u16.to_le_bytes());
        c.extend_from_slice(&[7u8; 32]);
        c.extend_from_slice(&5u64.to_le_bytes());
        c.push(3);
        assert_eq!(receiver_fee(&c), Some(5));
        assert_eq!(receiver_fee(&c[..50]), None);
    }

    #[test]
    fn every_transaction_fits_and_the_last_one_observes_and_closes() {
        let u = parse_accumulator(&B64.decode(SOL_UPDATE_B64).unwrap()).unwrap();
        let (m, _) = u.for_feed(&sol()).unwrap();
        let (payer, vaa, pu) = (Pubkey::new_unique(), Pubkey::new_unique(), Pubkey::new_unique());
        let market = Pubkey::new_unique();
        let then: Vec<Instruction> = (0..2).map(|i| crate::ix::observe_pyth(&market, &payer, &pu, i)).collect();
        let txs = plan(&payer, &vaa, &pu, &u.vaa, m, 7, 1_000_000, then, false).unwrap();
        for t in &txs {
            assert!(wire_size(t, &payer) <= tx::LEGACY_TX_LIMIT);
        }
        // A short VAA: create + init + write + verify in one, then post + observe + close.
        assert_eq!(txs.len(), 2);
        let last = txs.last().unwrap();
        assert!(last[0].data.starts_with(&POST_UPDATE));
        assert_eq!(last.last().unwrap().data, CLOSE_ENCODED_VAA);
        assert!(last.iter().any(|ix| ix.data == RECLAIM_RENT));
        assert_eq!(plan_signatures(&txs, &payer), 4);
        // A long VAA (19 signatures) is written over several transactions.
        let mut long = u.vaa.clone();
        long.splice(6..6, std::iter::repeat_n(0u8, 16 * 66));
        let txs = plan(&payer, &vaa, &pu, &long, m, 7, 1_000_000, vec![], true).unwrap();
        assert!(txs.len() >= 3);
        let written: usize = txs
            .iter()
            .flatten()
            .filter(|ix| ix.data.starts_with(&WRITE_ENCODED_VAA))
            .map(|ix| u32::from_le_bytes(ix.data[12..16].try_into().unwrap()) as usize)
            .sum();
        assert_eq!(written, long.len());
        for t in &txs {
            assert!(wire_size(t, &payer) <= tx::LEGACY_TX_LIMIT);
        }
        assert!(!txs.iter().flatten().any(|ix| ix.data == RECLAIM_RENT), "kept");
    }
}
