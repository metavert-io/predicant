//! A new wallet's first devnet SOL: the faucet's first claim for a wallet also
//! sends it a little SOL (0.03 by default: enough to create a market, about
//! 0.017 SOL of rent, and place orders, about 0.0063 SOL each while open), once
//! per wallet, from the faucet's own key. After that, the app points people to
//! Solana's devnet faucet.
//!
//! Once per wallet is remembered in MongoDB (`sol_drops`, keyed by the wallet),
//! so a restart doesn't hand it out again; without a database there's no drop.
//! It's also limited to one per client address a day, a daily total, and a
//! floor the faucet key never goes below. A wallet that already holds the amount
//! doesn't need it and isn't marked as having had it.

use std::collections::HashMap;

use anchor_lang::prelude::Pubkey;
use mongodb::bson::doc;
use serde::{Deserialize, Serialize};
use tokio::sync::Mutex;

use crate::limits::ClientKey;
use crate::state::Shared;

pub const DEFAULT_LAMPORTS: u64 = 30_000_000;
pub const DEFAULT_DAILY_LAMPORTS: u64 = 1_000_000_000;
pub const DEFAULT_FLOOR_LAMPORTS: u64 = 150_000_000;
const DAY: u64 = 86_400;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Terms {
    /// Lamports per wallet; 0 turns the drop off.
    pub lamports: u64,
    pub daily_lamports: u64,
    /// The faucet key keeps at least this much.
    pub floor_lamports: u64,
}

impl Terms {
    pub fn from_env() -> Terms {
        let num = |k: &str, d: u64| std::env::var(k).ok().and_then(|v| v.trim().parse::<u64>().ok()).unwrap_or(d);
        Terms {
            lamports: num("PREDICANT_SOL_DROP_LAMPORTS", DEFAULT_LAMPORTS).min(100_000_000),
            daily_lamports: num("PREDICANT_SOL_DROP_DAILY_LAMPORTS", DEFAULT_DAILY_LAMPORTS),
            floor_lamports: num("PREDICANT_SOL_DROP_FLOOR_LAMPORTS", DEFAULT_FLOOR_LAMPORTS),
        }
    }
}

/// The drop's state in this process: the terms, and when each client last had one.
pub struct Drops {
    pub terms: Terms,
    by_client: Mutex<HashMap<ClientKey, u64>>,
}

impl Drops {
    pub fn from_env() -> Drops {
        Drops { terms: Terms::from_env(), by_client: Mutex::new(HashMap::new()) }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug)]
struct Record {
    #[serde(rename = "_id")]
    owner: String,
    ts: u64,
    lamports: u64,
    /// "reserved" while the transaction is in flight, then "sent".
    state: String,
    signature: Option<String>,
}

fn records(st: &Shared) -> Option<mongodb::Collection<Record>> {
    st.db.as_ref().map(|db| db.collection::<Record>("sol_drops"))
}

/// What `GET /v1/faucet/{owner}` says about the SOL.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Eligibility {
    pub amount: u64,
    pub available: bool,
    pub received: bool,
    pub note: Option<String>,
}

impl Eligibility {
    pub fn json(&self) -> serde_json::Value {
        serde_json::json!({"amount": self.amount, "available": self.available, "received": self.received, "note": self.note})
    }
    fn no(amount: u64, received: bool, note: impl Into<String>) -> Eligibility {
        Eligibility { amount, available: false, received, note: Some(note.into()) }
    }
}

/// The parts of the decision that don't need the network, so they can be tested.
pub fn decide(t: &Terms, received: bool, wallet_lamports: u64, faucet_lamports: u64, given_today: u64) -> Eligibility {
    let a = t.lamports;
    if a == 0 {
        return Eligibility::no(a, received, "this faucet doesn't give SOL");
    }
    if received {
        return Eligibility::no(a, true, "this wallet already had its SOL from this faucet; Solana's devnet faucet gives more");
    }
    if wallet_lamports >= a {
        return Eligibility::no(a, false, "this wallet already has enough SOL to start");
    }
    if given_today + a > t.daily_lamports {
        return Eligibility::no(a, false, "today's SOL allowance is used up; try Solana's devnet faucet, or come back tomorrow");
    }
    if faucet_lamports < t.floor_lamports + a {
        return Eligibility::no(a, false, "the project wallet is low on SOL; try Solana's devnet faucet");
    }
    Eligibility { amount: a, available: true, received: false, note: None }
}

async fn given_today(st: &Shared, now: u64) -> Result<u64, String> {
    let Some(c) = records(st) else { return Ok(0) };
    let n = c.count_documents(doc! {"ts": {"$gt": (now.saturating_sub(DAY)) as i64}}).await.map_err(|e| e.to_string())?;
    Ok(n * st.sol_drops.terms.lamports)
}

/// Whether `owner` can have its SOL now.
pub async fn eligibility(st: &Shared, owner: &Pubkey, faucet: &Pubkey, now: u64) -> Eligibility {
    let t = st.sol_drops.terms;
    let Some(c) = records(st) else {
        return Eligibility::no(t.lamports, false, "this gateway can't remember who had SOL, so it gives none");
    };
    let received = match c.find_one(doc! {"_id": owner.to_string()}).await {
        Ok(r) => r.is_some(),
        Err(_) => return Eligibility::no(t.lamports, false, "the faucet can't check its records right now"),
    };
    if received || t.lamports == 0 {
        return decide(&t, received, 0, u64::MAX, 0);
    }
    let (Ok(wallet), Ok(funds), Ok(today)) = (st.rpc.balance(owner).await, st.rpc.balance(faucet).await, given_today(st, now).await) else {
        return Eligibility::no(t.lamports, false, "the faucet can't check balances right now");
    };
    decide(&t, false, wallet, funds, today)
}

/// Claim the drop for `owner` before sending it: Ok(lamports) to add to the
/// faucet transaction, or Err(note) when it doesn't go with this claim.
pub async fn reserve(st: &Shared, owner: &Pubkey, faucet: &Pubkey, client: Option<ClientKey>, now: u64) -> Result<u64, String> {
    let e = eligibility(st, owner, faucet, now).await;
    if !e.available {
        return Err(e.note.unwrap_or_default());
    }
    if let Some(k) = client {
        let mut by = st.sol_drops.by_client.lock().await;
        by.retain(|_, ts| now.saturating_sub(*ts) < DAY);
        if by.contains_key(&k) {
            return Err("one SOL drop a day from one address; Solana's devnet faucet gives more".into());
        }
        by.insert(k, now);
    }
    let c = records(st).ok_or("no database")?;
    let rec = Record { owner: owner.to_string(), ts: now, lamports: e.amount, state: "reserved".into(), signature: None };
    if let Err(err) = c.insert_one(&rec).await {
        if let Some(k) = client {
            st.sol_drops.by_client.lock().await.remove(&k);
        }
        let duplicate = matches!(&*err.kind, mongodb::error::ErrorKind::Write(mongodb::error::WriteFailure::WriteError(w)) if w.code == 11000);
        return Err(if duplicate { "this wallet already had its SOL from this faucet".into() } else { "the faucet can't record the SOL right now".into() });
    }
    Ok(e.amount)
}

/// The transaction went out: record its signature.
pub async fn sent(st: &Shared, owner: &Pubkey, signature: &str) {
    if let Some(c) = records(st) {
        let _ = c.update_one(doc! {"_id": owner.to_string()}, doc! {"$set": {"state": "sent", "signature": signature}}).await;
    }
}

/// The transaction never reached the chain: the wallet can have its SOL later.
pub async fn release(st: &Shared, owner: &Pubkey, client: Option<ClientKey>) {
    if let Some(c) = records(st) {
        let _ = c.delete_one(doc! {"_id": owner.to_string(), "state": "reserved"}).await;
    }
    if let Some(k) = client {
        st.sol_drops.by_client.lock().await.remove(&k);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const T: Terms = Terms { lamports: 30_000_000, daily_lamports: 1_000_000_000, floor_lamports: 150_000_000 };

    #[test]
    fn a_new_empty_wallet_gets_its_sol_once() {
        let rich = 5_000_000_000;
        assert!(decide(&T, false, 0, rich, 0).available);
        assert!(decide(&T, false, 29_999_999, rich, 0).available, "a wallet short of the amount still gets it");
        let again = decide(&T, true, 0, rich, 0);
        assert!(!again.available && again.received);
        let has = decide(&T, false, 30_000_000, rich, 0);
        assert!(!has.available && !has.received, "a wallet with enough isn't marked as having had it");
    }

    #[test]
    fn the_daily_total_and_the_floor_hold() {
        assert!(decide(&T, false, 0, 5_000_000_000, 970_000_000).available);
        assert!(!decide(&T, false, 0, 5_000_000_000, 970_000_001).available);
        assert!(decide(&T, false, 0, 180_000_000, 0).available);
        assert!(!decide(&T, false, 0, 179_999_999, 0).available);
        assert!(!decide(&Terms { lamports: 0, ..T }, false, 0, 5_000_000_000, 0).available);
    }
}
