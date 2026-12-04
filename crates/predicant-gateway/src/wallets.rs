//! Wallets' accounts (SOL, pUSDC, outcome tokens) for /v1/positions, /v1/balances
//! and /v1/pnl, kept until the wallet does something.
//!
//! Browsers poll those routes, and each answer used to cost RPC calls, so the
//! bill grew with every open tab. A wallet's tokens move only in program
//! transactions that name it (an order placed or delivered, a redemption, sets
//! minted) or in the gateway's own faucet; the indexer drops the wallet's entry
//! when it sees one, and so does a transaction a bot on this machine sends through
//! the localhost endpoint (the swarm's treasury top-ups). A direct transfer from
//! another app is caught by the entry's age limit.

use std::{
    collections::HashMap,
    sync::Mutex,
    time::{Duration, Instant},
};

use anchor_lang::prelude::Pubkey;
use predicant_sdk::rpc::{AccountData, Rpc, RpcError};

/// The longest a token account read is reused (events and sends drop it sooner).
pub const MAX_AGE: Duration = Duration::from_secs(300);
/// The longest the wallet's own account (its SOL) is reused. SOL arrives from
/// anywhere (a faucet, another wallet) with no Predicant event to say so, and the
/// header shows it, so it's read again after half a minute.
pub const SOL_MAX_AGE: Duration = Duration::from_secs(30);

/// How long `key`, one of `owner`'s accounts, may be reused.
fn max_age(owner: &Pubkey, key: &Pubkey) -> Duration {
    if key == owner {
        SOL_MAX_AGE
    } else {
        MAX_AGE
    }
}

#[derive(Default)]
pub struct WalletCache {
    /// owner -> account -> (when read, what was read)
    inner: Mutex<HashMap<Pubkey, HashMap<Pubkey, (Instant, Option<AccountData>)>>>,
}

impl WalletCache {
    /// `keys` (accounts belonging to `owner`), from the cache where fresh and
    /// from RPC for the rest, in the order given.
    pub async fn accounts(&self, rpc: &Rpc, owner: &Pubkey, keys: &[Pubkey]) -> Result<Vec<Option<AccountData>>, RpcError> {
        let missing: Vec<Pubkey> = {
            let mut all = self.inner.lock().unwrap();
            all.retain(|o, m| {
                m.retain(|k, (at, _)| at.elapsed() < max_age(o, k));
                !m.is_empty()
            });
            let have = all.get(owner);
            let mut seen = std::collections::HashSet::new();
            keys.iter().filter(|k| !have.is_some_and(|m| m.contains_key(k)) && seen.insert(**k)).copied().collect()
        };
        let mut fetched = Vec::with_capacity(missing.len());
        for chunk in missing.chunks(100) {
            fetched.extend(chunk.iter().copied().zip(rpc.multiple_accounts(chunk).await?));
        }
        let mut all = self.inner.lock().unwrap();
        let m = all.entry(*owner).or_default();
        let now = Instant::now();
        for (k, a) in fetched {
            m.insert(k, (now, a));
        }
        Ok(keys.iter().map(|k| m.get(k).and_then(|(_, a)| a.clone())).collect())
    }

    /// Forget one wallet's accounts (it just did something).
    pub fn touch(&self, owner: &Pubkey) {
        self.inner.lock().unwrap().remove(owner);
    }

    /// Forget every cached wallet named in `text` (an event's debug form, which
    /// prints addresses in base58).
    pub fn touch_named_in(&self, text: &str) {
        let mut all = self.inner.lock().unwrap();
        if all.is_empty() {
            return;
        }
        all.retain(|owner, _| !text.contains(&owner.to_string()));
    }

    #[cfg(test)]
    pub fn insert(&self, owner: Pubkey, key: Pubkey, a: Option<AccountData>) {
        self.inner.lock().unwrap().entry(owner).or_default().insert(key, (Instant::now(), a));
    }

    #[cfg(test)]
    pub fn holds(&self, owner: &Pubkey) -> bool {
        self.inner.lock().unwrap().contains_key(owner)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn answers_from_the_cache_until_an_event_names_the_wallet() {
        let c = WalletCache::default();
        let (owner, other, k) = (Pubkey::new_unique(), Pubkey::new_unique(), Pubkey::new_unique());
        let acct = AccountData { lamports: 7, owner: Pubkey::default(), data: vec![] };
        c.insert(owner, k, Some(acct));
        c.insert(other, k, None);
        // Nothing listens on this address: an answer can only come from the cache.
        let rpc = Rpc::new("http://127.0.0.1:9");
        let got = c.accounts(&rpc, &owner, &[k]).await.unwrap();
        assert_eq!(got[0].as_ref().map(|a| a.lamports), Some(7));
        c.touch_named_in(&format!("OrderClaimed {{ owner: {owner}, market: {} }}", Pubkey::new_unique()));
        assert!(!c.holds(&owner));
        assert!(c.holds(&other));
        assert!(c.accounts(&rpc, &owner, &[k]).await.is_err());
        c.touch(&other);
        assert!(!c.holds(&other));
    }

    #[test]
    fn a_wallets_own_sol_is_kept_briefly_its_tokens_longer() {
        let (owner, ata) = (Pubkey::new_unique(), Pubkey::new_unique());
        assert_eq!(max_age(&owner, &owner), SOL_MAX_AGE);
        assert_eq!(max_age(&owner, &ata), MAX_AGE);
        assert!(SOL_MAX_AGE < MAX_AGE);
    }
}
