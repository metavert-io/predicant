//! Shared gateway state: an in-memory view of the chain, an optional MongoDB
//! cache, and a broadcast channel for the WebSocket stream.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Instant;

use anchor_lang::prelude::Pubkey;
use predicant_sdk::rpc::Rpc;
use predicant_sdk::events::Event;
use predicant_sdk::{pda, view, warnings, Batch, Market, WebProofRecord, WebSource, Witness};
use serde::{Deserialize, Serialize};
use solana_keypair::Keypair;
use tokio::sync::{broadcast, Mutex, RwLock};

#[derive(Clone, Debug)]
pub struct Config {
    pub cluster: String,
    pub collateral_mint: Option<Pubkey>,
    pub x402_pay_to: Option<Pubkey>,
    pub x402_price: u64,
    /// Keys whose activity /v1/stats reports as "ours" (demo, bot and operator keys).
    pub known: crate::stats::KnownKeys,
    /// The live end-to-end tests' wallets: markets they create are test markets,
    /// whose late deadlines the Health page shows as notes, not problems.
    pub test_keys: crate::stats::KnownKeys,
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
    /// Program signatures already ingested in the last few hundred slots, with
    /// their slots: a pass pages back only to just before the newest of them.
    pub recent_signatures: HashMap<String, u64>,
    /// A fingerprint of every program account as of the last pass: changes
    /// whenever any of them does (a keeper polls it instead of the chain).
    pub accounts_version: u64,
    /// Every program event ingested, in chain order (rebuilt from chain on start).
    pub events: Vec<Indexed>,
    pub event_keys: std::collections::HashSet<(String, usize)>,
    /// Registry and evidence accounts, refreshed every ~30 s.
    pub witnesses: Vec<Witness>,
    pub web_records: Vec<(Pubkey, WebProofRecord)>,
    pub sources: Vec<WebSource>,
    /// SOL/USD from Pyth's sponsored account, for the witness-stake warning.
    pub sol_price: Option<f64>,
    /// Whether each market's collateral mint has a freeze authority (the
    /// `collateral_freezable` warning), read with the registry.
    pub collateral_freeze: HashMap<Pubkey, bool>,
    /// Operators' wallets and their SOL, for the health page (read with the registry).
    pub wallets: Vec<crate::health::Wallet>,
    pub registry_loaded: bool,
    /// One row per order, placed → filled / refunded (/v1/trades, `trade` on the stream).
    pub trades: crate::trades::TradeBook,
    /// Each tagged market's tags (MarketTags accounts and MarketTagged events).
    pub tags: HashMap<Pubkey, Vec<String>>,
    /// Whether the deployed program takes tag_market (None until checked).
    pub tags_supported: Option<bool>,
    /// Every program account as last read, and the other accounts that read
    /// covers (vaults, price feeds, operators' wallets, the clock): the localhost
    /// RPC endpoint answers the bots from these.
    pub program_accounts: HashMap<Pubkey, predicant_sdk::rpc::AccountData>,
    pub other_accounts: HashMap<Pubkey, predicant_sdk::rpc::AccountData>,
    /// When those were read.
    pub read_at: Option<std::time::Instant>,
    /// Registry passes so far (each reads every vault, and the accounts `supplies` holds).
    pub registry_gen: u64,
    /// Markets' money as read in the registry pass `gen` (money.rs).
    pub supplies: HashMap<Pubkey, Supplies>,
    /// What markets are about, fetched from their sources (context.rs).
    pub context: crate::context::Facts,
    /// Markets the operator marked as test markets (testmarkets.rs): off-chain,
    /// kept apart from the cache that `reindex` drops.
    pub test_markets: HashSet<Pubkey>,
}

/// A market's account, vault balance and outcome-token supplies, all read in
/// one call, so the money checks compare numbers from one instant (money.rs).
#[derive(Clone)]
pub struct Supplies {
    pub yes: u64,
    pub no: u64,
    /// The registry pass they were read in.
    pub gen: u64,
    pub vault: u64,
    pub market: Box<predicant_sdk::Market>,
}

/// One program event as indexed: when it happened.
#[derive(Clone, Debug)]
pub struct Indexed {
    pub slot: u64,
    pub ts: Option<i64>,
    pub event: Event,
    /// The transaction it came from (badge evidence cites it).
    pub signature: String,
}

/// Slot length for moving the slot on between account reads; on the slow side,
/// so the estimate lags the chain rather than leads it.
pub const SLOT_MS_ESTIMATE: u64 = 420;

impl Cache {
    /// The slot now, moved on from the last account read by the time since.
    pub fn slot_now(&self) -> u64 {
        self.slot + self.read_at.map(|t| t.elapsed().as_millis() as u64 / SLOT_MS_ESTIMATE).unwrap_or(0)
    }

    /// The chain's clock now (unix seconds), moved on from the last read; `fallback` before any read.
    pub fn chain_now(&self, fallback: i64) -> i64 {
        if self.chain_ts <= 0 {
            return fallback;
        }
        self.chain_ts + self.read_at.map(|t| t.elapsed().as_secs() as i64).unwrap_or(0)
    }

    /// The batch of a market still collecting orders at `slot`.
    pub fn open_batch(&self, k: &Pubkey) -> Option<&Batch> {
        self.batches.get(k).and_then(|v| v.iter().find(|(_, b)| b.status == 0 && self.slot < b.close_slot).map(|(_, b)| b))
    }

    /// Whether the operator marked this market as a test market (testmarkets.rs).
    pub fn is_test(&self, k: &Pubkey) -> bool {
        self.test_markets.contains(k)
    }

    /// A market's tags, lowercase, in its creator's order; empty when untagged.
    pub fn market_tags(&self, k: &Pubkey) -> &[String] {
        self.tags.get(k).map(Vec::as_slice).unwrap_or(&[])
    }

    /// Display names for a template market's title, from facts its sources gave (context.rs `labels`).
    pub fn labels(&self, rule: &predicant_sdk::Rule) -> Option<predicant_sdk::render::Labels> {
        crate::context::labels(rule, &self.context)
    }

    /// A market's title as the API shows it: in display names once they're fetched.
    pub fn title(&self, m: &Market) -> String {
        predicant_sdk::render::market_title_with(m, self.labels(&m.rule).as_ref())
    }

    /// A market's public view, with warnings from the cached registry and SOL price.
    pub fn market_view(&self, k: &Pubkey, m: &Market, slot: u64) -> serde_json::Value {
        let vault = self.vaults.get(&pda::vault(k)).copied();
        let ctx = warnings::Context {
            witnesses: self.registry_loaded.then_some(self.witnesses.as_slice()),
            vault_balance: vault,
            sol_price: self.sol_price,
            collateral_freeze_authority: self.collateral_freeze.get(&m.collateral_mint).copied(),
        };
        let mut v = view::market_view_with(k, m, vault, self.open_batch(k), slot, &ctx);
        add_price_opening(&mut v, m);
        view::set_tags(&mut v, self.market_tags(k));
        // Only on test markets: interfaces leave them out of their lists.
        if self.is_test(k) {
            v["test"] = serde_json::json!(true);
        }
        v["context"] = crate::context::build(m, &self.context);
        // Display names for the title (null until fetched, and for markets that aren't templates).
        let labels = self.labels(&m.rule);
        v["title"] = serde_json::json!(predicant_sdk::render::market_title_with(m, labels.as_ref()));
        v["labels"] = serde_json::to_value(&labels).unwrap_or(serde_json::Value::Null);
        v
    }
}

/// Price markets: when the volume check passed and the opening price (feed
/// exponent, as text) with its publish time; 0 / "0" until recorded.
pub fn add_price_opening(v: &mut serde_json::Value, m: &Market) {
    if let predicant_sdk::Rule::PythPrice { expo, .. } = &m.rule {
        v["volume_checked_ts"] = serde_json::json!(m.volume_checked_ts);
        v["open_price"] = serde_json::json!(m.open_price.to_string());
        v["open_price_display"] = if m.open_publish_time > 0 {
            serde_json::json!(predicant_sdk::render::fmt_scaled(m.open_price as i128, *expo))
        } else {
            serde_json::Value::Null
        };
        v["open_publish_time"] = serde_json::json!(m.open_publish_time);
    }
}

pub struct AppState {
    pub cfg: Config,
    pub rpc: Rpc,
    pub db: Option<mongodb::Database>,
    pub cache: RwLock<Cache>,
    pub stream: broadcast::Sender<String>,
    pub faucet: Option<Keypair>,
    /// The faucet's claims in the last hour, its caps and the cluster check.
    pub faucet_guard: crate::faucet::Guard,
    /// A new wallet's one-time SOL with its first faucet claim.
    pub sol_drops: crate::sol_drop::Drops,
    pub started: Instant,
    pub x402: Option<crate::x402::X402>,
    pub explainer: crate::explainer::Explainer,
    /// Per-client rate limits and WebSocket caps.
    pub limits: crate::limits::Limits,
    /// The pickers' outside lookups (METAR reports), cached (lookup.rs).
    pub lookup: crate::lookup::Lookup,
    /// The last /v1/stats answer and when it was computed.
    pub stats_memo: Mutex<Option<(Instant, serde_json::Value)>>,
    /// The last /v1/feeds answer and when it was read.
    pub feeds_memo: Mutex<Option<(Instant, serde_json::Value)>>,
    /// The program's transactions as they land (WebSocket).
    pub feed: crate::feed::Feed,
    /// Wallets' token accounts, kept until the wallet does something.
    pub wallet_cache: crate::wallets::WalletCache,
    /// The localhost RPC endpoint's reused answers.
    pub local_memo: crate::local_rpc::Memo,
    /// Replaying history kept in MongoDB: nothing is mirrored back to it meanwhile.
    pub restoring: std::sync::atomic::AtomicBool,
    /// Monitoring: the event log, money checks, wallet history, snapshots,
    /// client error reports, log capture and the deploy marker.
    pub monitor: crate::monitor::Monitor,
}

pub type Shared = Arc<AppState>;

impl AppState {
    pub fn new(cfg: Config, rpc: Rpc, db: Option<mongodb::Database>, stream_capacity: usize, faucet: Option<Keypair>, x402: Option<crate::x402::X402>) -> AppState {
        AppState {
            cfg,
            rpc,
            db,
            cache: RwLock::new(Cache::default()),
            stream: broadcast::channel(stream_capacity).0,
            faucet,
            faucet_guard: crate::faucet::Guard::from_env(),
            sol_drops: crate::sol_drop::Drops::from_env(),
            started: Instant::now(),
            x402,
            explainer: Default::default(),
            limits: Default::default(),
            lookup: Default::default(),
            stats_memo: Mutex::new(None),
            feeds_memo: Mutex::new(None),
            feed: Default::default(),
            wallet_cache: Default::default(),
            local_memo: Default::default(),
            restoring: Default::default(),
            monitor: Default::default(),
        }
    }

    /// State for tests: devnet config, no MongoDB, and an RPC address nothing listens on.
    #[cfg(test)]
    pub fn for_tests() -> Shared {
        let cfg = Config { cluster: "devnet".into(), collateral_mint: None, x402_pay_to: None, x402_price: 0, known: Default::default(), test_keys: Default::default() };
        Arc::new(AppState::new(cfg, Rpc::new("http://127.0.0.1:9"), None, 16, None, None))
    }

    /// `for_tests`, changed by `f` before it is shared.
    #[cfg(test)]
    pub fn for_tests_with(f: impl FnOnce(&mut AppState)) -> Shared {
        let mut st = Arc::try_unwrap(AppState::for_tests()).ok().expect("not shared yet");
        f(&mut st);
        Arc::new(st)
    }
}
