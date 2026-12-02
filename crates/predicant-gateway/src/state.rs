//! Shared gateway state: an in-memory view of the chain, an optional MongoDB
//! cache, and a broadcast channel for the WebSocket stream.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Instant;

use anchor_lang::prelude::Pubkey;
use predicant_sdk::rpc::Rpc;
use predicant_sdk::{Batch, Market};
use serde::{Deserialize, Serialize};
use solana_keypair::Keypair;
use tokio::sync::{broadcast, Mutex, RwLock};

#[derive(Clone, Debug)]
pub struct Config {
    pub cluster: String,
    pub rpc_url: String,
    pub collateral_mint: Option<Pubkey>,
    pub x402_pay_to: Option<Pubkey>,
    pub x402_price: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Point {
    pub market: String,
    pub batch_id: u64,
    pub slot: u64,
    pub ts: Option<i64>,
    pub price_yes: f64,
    pub price_yes_paid: Option<f64>,
    pub price_no_paid: Option<f64>,
    pub volume: u64,
    pub filled: u8,
    pub signature: String,
}

/// One delivered order: who traded what, at what price.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Fill {
    pub market: String,
    pub batch_id: u64,
    pub index: u8,
    pub owner: String,
    pub side: String,
    pub action: String,
    pub shares: u64,
    pub amount: u64,
    pub fee: u64,
    pub filled: bool,
    pub slot: u64,
    pub ts: Option<i64>,
    pub signature: String,
}

#[derive(Default)]
pub struct Cache {
    pub slot: u64,
    pub chain_ts: i64,
    pub indexed_slot: u64,
    pub markets: HashMap<Pubkey, Market>,
    pub batches: HashMap<Pubkey, Vec<(Pubkey, Batch)>>,
    pub vaults: HashMap<Pubkey, u64>,
    pub history: HashMap<String, Vec<Point>>,
    pub fills: HashMap<String, Vec<Fill>>,
    /// Serialized view of each market as last broadcast (change detection).
    pub last_views: HashMap<Pubkey, String>,
    /// Newest program signature already ingested.
    pub last_signature: Option<String>,
}

pub struct AppState {
    pub cfg: Config,
    pub rpc: Rpc,
    pub db: Option<mongodb::Database>,
    pub cache: RwLock<Cache>,
    pub stream: broadcast::Sender<String>,
    pub faucet: Option<Keypair>,
    pub faucet_last: Mutex<HashMap<Pubkey, Instant>>,
    pub started: Instant,
    pub x402: Option<crate::x402::X402>,
    pub explainer: crate::explainer::Explainer,
}

pub type Shared = Arc<AppState>;
