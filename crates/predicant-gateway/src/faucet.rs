//! Limits on the devnet faucet (`POST /v1/faucet`). A claim mints pUSDC and
//! the faucet key pays the fee and, for a new wallet, the token account's
//! rent, so fresh addresses alone must not be able to drain it:
//!
//! - one claim per wallet per hour;
//! - a few claims per client (IP address) per hour;
//! - an hourly cap on claims and on SOL spent, for everyone together.
//!
//! The ledger keeps only the last hour's claims, so it never holds more than
//! the hourly cap. It runs only where the RPC's genesis hash is devnet's.

use std::collections::VecDeque;

use anchor_lang::prelude::Pubkey;
use tokio::sync::{Mutex, OnceCell};

use crate::limits::{Client, ClientKey};

/// pUSDC per claim (6 decimals): 100.
pub const FAUCET_AMOUNT: u64 = 100_000_000;
/// One claim per wallet per hour.
pub const FAUCET_EVERY_SECS: u64 = 3600;
/// Claims per client (IP address) per hour.
pub const PER_CLIENT_PER_HOUR: usize = 3;
/// Claims per hour in all, unless PREDICANT_FAUCET_CLAIMS_PER_HOUR says otherwise.
pub const DEFAULT_CLAIMS_PER_HOUR: usize = 60;
/// SOL the faucet key may spend per hour (fees and new token accounts), in
/// lamports, unless PREDICANT_FAUCET_LAMPORTS_PER_HOUR says otherwise: 0.1 SOL.
pub const DEFAULT_LAMPORTS_PER_HOUR: u64 = 100_000_000;
/// Never track more claims than this, whatever the settings.
const MAX_CLAIMS_PER_HOUR: usize = 10_000;
/// A claim's signature fee.
pub const FEE_LAMPORTS: u64 = 5_000;
/// Rent for a new SPL token account (165 bytes).
pub const ATA_RENT_LAMPORTS: u64 = 2_039_280;

pub const DEVNET_GENESIS: &str = "EtWTRABZaYq6iMfeYKouRu166VU2xqa1wcaWoxPkrZBG";
pub const MAINNET_GENESIS: &str = "5eykt4UsFv8P8NJdTREpY1vzqKqZKvdpKuc147dw2N9d";

/// Whether the faucet may run on this cluster: only on devnet (by its genesis
/// hash, whatever the configured name), or a local test validator.
pub fn cluster_allows(cluster: &str, genesis: &str) -> Result<(), &'static str> {
    if cluster.to_ascii_lowercase().contains("mainnet") || genesis == MAINNET_GENESIS {
        return Err("no faucet on mainnet");
    }
    if genesis == DEVNET_GENESIS || cluster == "localnet" {
        return Ok(());
    }
    Err("the faucet runs only on devnet")
}

#[derive(Clone, Copy, Debug)]
pub struct Caps {
    pub claims_per_hour: usize,
    pub lamports_per_hour: u64,
    pub per_client: usize,
}

impl Default for Caps {
    fn default() -> Self {
        Caps { claims_per_hour: DEFAULT_CLAIMS_PER_HOUR, lamports_per_hour: DEFAULT_LAMPORTS_PER_HOUR, per_client: PER_CLIENT_PER_HOUR }
    }
}

impl Caps {
    pub fn from_env() -> Caps {
        let num = |k: &str| std::env::var(k).ok().and_then(|v| v.trim().parse::<u64>().ok());
        let d = Caps::default();
        Caps {
            claims_per_hour: num("PREDICANT_FAUCET_CLAIMS_PER_HOUR").map(|n| n as usize).unwrap_or(d.claims_per_hour).min(MAX_CLAIMS_PER_HOUR),
            lamports_per_hour: num("PREDICANT_FAUCET_LAMPORTS_PER_HOUR").unwrap_or(d.lamports_per_hour),
            per_client: d.per_client,
        }
    }
}

#[derive(Clone, Debug)]
struct Claim {
    ts: u64,
    owner: Pubkey,
    /// None for local callers, who have no per-client limit.
    client: Option<ClientKey>,
    lamports: u64,
}

/// Why a claim was refused, and when to try again (unix seconds).
#[derive(Debug, PartialEq, Eq)]
pub enum Refusal {
    Wallet { next: u64 },
    Client { next: u64 },
    Hourly { next: u64 },
}

/// The last hour's claims.
#[derive(Default)]
pub struct Ledger {
    claims: VecDeque<Claim>,
}

impl Ledger {
    fn prune(&mut self, now: u64) {
        while self.claims.front().is_some_and(|c| c.ts + FAUCET_EVERY_SECS <= now) {
            self.claims.pop_front();
        }
    }

    /// When `owner` may claim next, or None if it may claim now.
    pub fn next_for_owner(&self, owner: &Pubkey, now: u64) -> Option<u64> {
        self.claims.iter().filter(|c| c.owner == *owner).map(|c| c.ts + FAUCET_EVERY_SECS).max().filter(|t| *t > now)
    }

    /// Record a claim costing at most `lamports`, or say why not.
    pub fn reserve(&mut self, owner: Pubkey, client: Client, now: u64, lamports: u64, caps: &Caps) -> Result<(), Refusal> {
        self.prune(now);
        if let Some(next) = self.next_for_owner(&owner, now) {
            return Err(Refusal::Wallet { next });
        }
        let key = (!client.local).then_some(client.key);
        if let Some(k) = key {
            let mine: Vec<u64> = self.claims.iter().filter(|c| c.client == Some(k)).map(|c| c.ts).collect();
            if mine.len() >= caps.per_client {
                return Err(Refusal::Client { next: mine[mine.len() - caps.per_client] + FAUCET_EVERY_SECS });
            }
        }
        let spent: u64 = self.claims.iter().map(|c| c.lamports).sum();
        if self.claims.len() >= caps.claims_per_hour.min(MAX_CLAIMS_PER_HOUR) || spent + lamports > caps.lamports_per_hour {
            let next = self.claims.front().map(|c| c.ts + FAUCET_EVERY_SECS).unwrap_or(now + FAUCET_EVERY_SECS);
            return Err(Refusal::Hourly { next });
        }
        self.claims.push_back(Claim { ts: now, owner, client: key, lamports });
        Ok(())
    }

    /// The claim's real cost, once known (at most what was reserved).
    pub fn settle_cost(&mut self, owner: &Pubkey, ts: u64, lamports: u64) {
        if let Some(c) = self.claims.iter_mut().rev().find(|c| c.owner == *owner && c.ts == ts) {
            c.lamports = c.lamports.min(lamports);
        }
    }

    /// Nothing was sent: forget the claim (the hour doesn't start).
    pub fn release(&mut self, owner: &Pubkey, ts: u64) {
        if let Some(i) = self.claims.iter().rposition(|c| c.owner == *owner && c.ts == ts) {
            self.claims.remove(i);
        }
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.claims.len()
    }
}

#[derive(Default)]
pub struct Guard {
    pub caps: Caps,
    pub ledger: Mutex<Ledger>,
    /// The RPC's genesis hash, once read.
    pub genesis: OnceCell<String>,
}

impl Guard {
    pub fn from_env() -> Guard {
        Guard { caps: Caps::from_env(), ..Default::default() }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WORST: u64 = FEE_LAMPORTS + ATA_RENT_LAMPORTS;

    #[test]
    fn faucet_allows_one_claim_per_hour() {
        let (a, caps) = (Pubkey::new_unique(), Caps::default());
        let mut l = Ledger::default();
        assert_eq!(l.next_for_owner(&a, 1_000), None);
        l.reserve(a, Client::at("203.0.113.1"), 1_000, WORST, &caps).unwrap();
        assert_eq!(l.next_for_owner(&a, 1_000), Some(1_000 + FAUCET_EVERY_SECS));
        assert_eq!(l.reserve(a, Client::at("198.51.100.1"), 1_000 + FAUCET_EVERY_SECS - 1, WORST, &caps), Err(Refusal::Wallet { next: 1_000 + FAUCET_EVERY_SECS }));
        assert!(l.reserve(a, Client::at("198.51.100.1"), 1_000 + FAUCET_EVERY_SECS, WORST, &caps).is_ok());
        assert_eq!(FAUCET_AMOUNT, 100 * 1_000_000);
    }

    #[test]
    fn faucet_limits_fresh_wallets_from_one_client() {
        let caps = Caps::default();
        let mut l = Ledger::default();
        let ip = Client::at("203.0.113.2");
        for i in 0..PER_CLIENT_PER_HOUR as u64 {
            l.reserve(Pubkey::new_unique(), ip, 100 + i, WORST, &caps).unwrap();
        }
        assert_eq!(l.reserve(Pubkey::new_unique(), ip, 200, WORST, &caps), Err(Refusal::Client { next: 100 + FAUCET_EVERY_SECS }));
        // The swarm on this machine has no per-client limit.
        for _ in 0..10 {
            l.reserve(Pubkey::new_unique(), Client::at("127.0.0.1"), 200, FEE_LAMPORTS, &caps).unwrap();
        }
    }

    #[test]
    fn faucet_global_budget_survives_sybil_recipients() {
        // Many clients and fresh wallets: no more than the hourly claims or SOL.
        let caps = Caps { claims_per_hour: 5, lamports_per_hour: 3 * WORST, per_client: 3 };
        let mut l = Ledger::default();
        let mut ok = 0;
        for i in 0..50u8 {
            if l.reserve(Pubkey::new_unique(), Client::at(&format!("10.0.0.{i}")), 1_000, WORST, &caps).is_ok() {
                ok += 1;
            }
        }
        assert_eq!(ok, 3, "the SOL cap binds first");
        assert!(matches!(l.reserve(Pubkey::new_unique(), Client::at("10.1.0.1"), 1_001, WORST, &caps), Err(Refusal::Hourly { next: 4_600 })));
        // Existing token accounts cost only the fee: the claim cap then binds.
        let mut l = Ledger::default();
        let ok = (0..50u8).filter(|i| l.reserve(Pubkey::new_unique(), Client::at(&format!("10.0.1.{i}")), 1_000, FEE_LAMPORTS, &caps).is_ok()).count();
        assert_eq!(ok, 5);
        // Settling a claim at its real cost frees SOL budget; releasing one frees a claim.
        let mut l = Ledger::default();
        let w = Pubkey::new_unique();
        l.reserve(w, Client::at("10.0.2.1"), 1_000, WORST, &caps).unwrap();
        l.settle_cost(&w, 1_000, FEE_LAMPORTS);
        l.release(&w, 1_000);
        assert_eq!(l.len(), 0);
    }

    #[test]
    fn faucet_ledger_forgets_claims_older_than_an_hour() {
        let caps = Caps { claims_per_hour: 3, lamports_per_hour: u64::MAX, per_client: 3 };
        let mut l = Ledger::default();
        for i in 0..3 {
            l.reserve(Pubkey::new_unique(), Client::at(&format!("10.0.3.{i}")), 10, FEE_LAMPORTS, &caps).unwrap();
        }
        assert!(l.reserve(Pubkey::new_unique(), Client::at("10.0.3.9"), 11, FEE_LAMPORTS, &caps).is_err());
        l.reserve(Pubkey::new_unique(), Client::at("10.0.3.9"), 10 + FAUCET_EVERY_SECS, FEE_LAMPORTS, &caps).unwrap();
        assert_eq!(l.len(), 1, "bounded by the hourly cap");
    }

    #[test]
    fn faucet_runs_only_where_the_genesis_hash_is_devnets() {
        assert!(cluster_allows("devnet", DEVNET_GENESIS).is_ok());
        // The name says devnet but the RPC is mainnet: refused.
        assert_eq!(cluster_allows("devnet", MAINNET_GENESIS), Err("no faucet on mainnet"));
        // Solana's own name for mainnet is "mainnet-beta"; a plain equality with "mainnet" missed it.
        assert_eq!(cluster_allows("mainnet-beta", DEVNET_GENESIS), Err("no faucet on mainnet"));
        assert!(cluster_allows("testnet", "4uhcVJyU9pJkvQyS88uRDiswHXSCkY3zQawwpjk2NsNY").is_err());
        assert!(cluster_allows("localnet", "AnyLocalGenesis1111111111111111111111111111").is_ok());
    }
}
