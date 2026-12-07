//! `predicant`: every Predicant action from the command line, plus the keeper,
//! market-maker and price-market seeder bots. Every command takes `--json`.

mod botops;
mod bots;
mod seeder;

use std::collections::HashMap;
use std::path::PathBuf;
use std::str::FromStr;
use std::time::Duration;

use anchor_lang::prelude::Pubkey;
use anchor_lang::solana_program::instruction::Instruction;
use anyhow::{anyhow, bail, Context, Result};
use clap::{Parser, Subcommand, ValueEnum};
use predicant_sdk::attest;
use predicant_sdk::warnings;
use predicant_sdk::client::{self, parse_pubkey};
use predicant_sdk::ix::{self, MarketKeys};
use predicant_sdk::rpc::Rpc;
use predicant_sdk::{
    feeds, order_state, outcome_name, web_result, pda, quote, render, side, status, status_name, tx, Cmp, EventSpec, Market,
    JsonGuard, JsonSelect, JsonTest, MarketParams, PriceTest, Rule, WebCheck, WebMode, TOKEN_PROGRAM,
};
use serde_json::{json, Value};
use solana_keypair::Keypair;
use solana_signer::Signer;

#[derive(Parser)]
#[command(name = "predicant", version, about = "Decentralized prediction markets on Solana, settled by code")]
struct Cli {
    /// Solana JSON-RPC endpoint.
    #[arg(long, env = "PREDICANT_RPC", default_value = "https://api.devnet.solana.com", global = true)]
    rpc: String,
    /// Keypair file that signs and pays. Default: ~/.config/predicant/id.json (made by
    /// `predicant wallet new`), else the Solana CLI's ~/.config/solana/id.json.
    #[arg(long, env = "PREDICANT_KEYPAIR", global = true)]
    keypair: Option<PathBuf>,
    /// Collateral mint for new markets. Default: pUSDC, Predicant's devnet test dollar.
    #[arg(long, env = "PREDICANT_COLLATERAL", default_value = PUSDC_MINT, global = true)]
    collateral: Option<String>,
    /// Print machine-readable JSON.
    #[arg(long, global = true)]
    json: bool,
    /// Ask a witness at another URL than the one it registered, as 0xADDRESS=URL (repeatable,
    /// or comma-separated in PREDICANT_WITNESS_URLS). Use it for a witness on the same machine.
    #[arg(long = "witness-url", env = "PREDICANT_WITNESS_URLS", value_delimiter = ',', global = true)]
    witness_urls: Vec<String>,
    /// A Predicant gateway (only `stats`, `trades`, `history`, `badges` and `faucet claim` use one; everything else reads the chain).
    #[arg(long, env = "PREDICANT_GATEWAY", default_value = "https://predicant.metavert.io", global = true)]
    gateway: String,
    /// Pyth's Hermes (or a compatible service), for price updates from the past: a
    /// reading the live feed account has moved past (`observe --from-hermes`, the
    /// keeper). Hermes needs an API key, read from PYTH_API_KEY.
    #[arg(long, env = "PREDICANT_HERMES_URL", default_value = predicant_sdk::pyth_post::DEFAULT_HERMES_URL, global = true)]
    hermes_url: String,
    #[command(subcommand)]
    cmd: Cmd,
}

/// Predicant's devnet test dollar (6 decimals), minted only by the devnet faucet.
const PUSDC_MINT: &str = "RD11Y2hL8rJNQVz4FcY7vcvJu2WPQQ4Q7hiJixJHKcv";

/// Where `predicant wallet new` saves a wallet.
fn default_wallet_path() -> Option<PathBuf> {
    std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config/predicant/id.json"))
}

/// The keypair to use when none is given: Predicant's own wallet file, else the Solana CLI's.
fn default_keypair() -> Option<PathBuf> {
    let home = PathBuf::from(std::env::var_os("HOME")?);
    [home.join(".config/predicant/id.json"), home.join(".config/solana/id.json")].into_iter().find(|p| p.exists())
}

#[derive(Subcommand)]
enum Cmd {
    /// Your wallet: make one, or show its address and balances.
    Wallet {
        #[command(subcommand)]
        action: WalletAction,
    },
    /// List markets.
    #[command(alias = "list")]
    Markets {
        #[arg(long)]
        status: Option<String>,
        /// Only markets carrying this tag (case-insensitive).
        #[arg(long)]
        tag: Option<String>,
        #[arg(long, default_value_t = 50)]
        limit: usize,
    },
    /// Show one market: rule in words, price, batch, observation.
    Show { market: String },
    /// Verify a market from chain data before trading it: its rule hashes to its event id, its
    /// address derives from that id, the program owns it, its collateral, and what settles it.
    /// Exits 1 when a check fails.
    Verify {
        market: String,
        /// Also ask the market's witnesses (web) or read the verified Pyth price (price) for what
        /// they show now. A preview: not evidence, nothing is posted.
        #[arg(long)]
        preview: bool,
    },
    /// Create a market.
    Create {
        #[command(subcommand)]
        kind: CreateKind,
        #[command(flatten)]
        p: CreateParams,
    },
    /// Price an order with the same code the program clears with.
    Quote {
        market: String,
        side: SideArg,
        #[arg(long)]
        sell: bool,
        #[arg(long)]
        shares: Option<f64>,
        #[arg(long)]
        budget: Option<f64>,
    },
    /// Buy YES or NO shares (joins the open batch).
    Buy {
        market: String,
        side: SideArg,
        #[arg(long)]
        shares: Option<f64>,
        /// Spend up to this much collateral (fee included).
        #[arg(long)]
        budget: Option<f64>,
        /// Price protection above the quote, in basis points (default 2%, at most 5%).
        #[arg(long, default_value_t = 200, value_parser = clap::value_parser!(u16).range(0..=500))]
        slippage_bps: u16,
    },
    /// Sell YES or NO shares (joins the open batch).
    Sell {
        market: String,
        side: SideArg,
        #[arg(long)]
        shares: f64,
        /// Price protection above the quote, in basis points (default 2%, at most 5%).
        #[arg(long, default_value_t = 200, value_parser = clap::value_parser!(u16).range(0..=500))]
        slippage_bps: u16,
    },
    /// Deliver your cleared orders (keepers usually do this for you).
    Claim { market: String },
    /// Price markets: finish opening one that was created but not opened (volume
    /// check, opening price, then open; skips what is already done and still fresh).
    /// The last step must be signed by the market's creator.
    Open { market: String },
    /// Mint or redeem complete YES+NO sets at exactly 1 collateral each.
    Sets { market: String, action: SetsAction, amount: f64 },
    /// Tag a market you created with 1–3 short words (lowercased; letters,
    /// digits and single hyphens; up to 24 characters). Once only: tags can't change.
    Tag {
        market: String,
        #[arg(required = true, num_args = 1..)]
        tags: Vec<String>,
    },
    /// Post the deciding reading (Pyth or on-chain account) after close.
    Observe {
        market: String,
        /// A specific PriceUpdateV2 account (defaults to the sponsored feed account).
        #[arg(long, conflicts_with_all = ["from_hermes", "from_chain", "update_file"])]
        price_update: Option<String>,
        /// Price markets: post the readings the live feed account has moved past
        /// from the feed's history (Hermes, --hermes-url): for each, the feed's
        /// first update at or after the reading's time, posted as a fully verified
        /// update and closed again after use (its rent comes back).
        #[arg(long, conflicts_with = "from_chain")]
        from_hermes: bool,
        /// Like --from-hermes, with no Hermes key: each update is rebuilt from the
        /// chain's own history (the push oracle's transactions that updated the
        /// sponsored feed account: its Merkle update and the VAA it wrote), the
        /// first pushed update at or after the reading's time. Reads through --rpc.
        #[arg(long, conflicts_with = "update_file")]
        from_chain: bool,
        /// Like --from-hermes, with update data you already have instead: a Hermes
        /// answer (JSON) or its binary data (base64 or hex) in a file.
        #[arg(long)]
        update_file: Option<PathBuf>,
    },
    /// Settle a market whose reading is final (or INVALID if none arrived in time).
    Settle { market: String },
    /// Redeem everything you hold in a settled market.
    Redeem { market: String },
    /// Market creator: withdraw fees and, after settlement, leftover collateral.
    Withdraw { market: String },
    /// Witnesses: keys, registration and stake.
    Witness {
        #[command(subcommand)]
        action: WitnessAction,
    },
    /// Web-proof markets: ask the market's witnesses and post their evidence (n − f readings).
    Prove {
        market: String,
        /// Only show what the witnesses said; don't post.
        #[arg(long)]
        dry_run: bool,
    },
    /// Web-proof markets: contradict a posted claim with f + 1 witnesses' readings (final result: around the claim; before deadline: the check holding before close, against a NO). Settles INVALID.
    Challenge { market: String },
    /// Web-proof markets: pay each listed witness its fee for a timely signed reading (any result).
    PayWitnesses { market: String },
    /// Your positions.
    Positions { owner: Option<String> },
    /// Live Pyth prices of known feeds; `post` and `close` a verified price update.
    Feeds {
        #[command(subcommand)]
        action: Option<FeedsAction>,
    },
    /// Run a keeper: clear batches, deliver orders, post readings, settle. Earns fees and bounties.
    Keeper {
        /// Time between passes while work is due or near (orders waiting, a close,
        /// readings or a settlement coming up).
        #[arg(long, default_value_t = 3000)]
        interval_ms: u64,
        /// Longest wait between passes when nothing is near. Meanwhile it checks the
        /// gateway's account fingerprint (--gateway) each second, which costs no RPC
        /// calls, and works as soon as anything changes. Set it to --interval-ms or
        /// less for a pass every --interval-ms whatever happens.
        #[arg(long, env = "PREDICANT_KEEPER_IDLE_MS", default_value_t = 30000)]
        idle_ms: u64,
        /// Run one pass and exit.
        #[arg(long)]
        once: bool,
        /// Markets to work whatever they pay: these creators' markets, or these markets
        /// (repeatable, or comma-separated in PREDICANT_KEEPER_SPONSORS). The keeper's own
        /// markets always are. Elsewhere it only does work the program pays for.
        #[arg(long = "sponsor", env = "PREDICANT_KEEPER_SPONSORS", value_delimiter = ',')]
        sponsors: Vec<String>,
        /// A file of more creators to sponsor, one public key per line (# comments),
        /// e.g. the live end-to-end tests' wallets, whose test markets must settle.
        #[arg(long, env = "PREDICANT_KEEPER_SPONSORS_FILE")]
        sponsors_file: Option<std::path::PathBuf>,
        /// Most SOL spent in one pass (fees and rent).
        #[arg(long, default_value_t = 0.05)]
        max_sol_per_pass: f64,
        /// Most SOL spent in any hour.
        #[arg(long, default_value_t = 1.0)]
        max_sol_per_hour: f64,
        /// Most SOL an hour on other people's token accounts in sponsored markets.
        #[arg(long, default_value_t = 0.25)]
        max_rent_sol_per_hour: f64,
        /// How long one market's witnesses may take in a pass, in seconds (for tests).
        #[arg(long, hide = true, default_value_t = bots::WEB_DEADLINE.as_secs())]
        web_deadline_secs: u64,
    },
    /// Run a market-maker bot on SOL/USD price markets (fair value from Pyth and volatility).
    Mm {
        /// Annualised volatility used for fair value.
        #[arg(long, default_value_t = 0.6)]
        vol: f64,
        /// Minimum edge (probability points per share, after trading and placement fees) before trading.
        #[arg(long, default_value_t = 0.03)]
        edge: f64,
        /// Most collateral per order.
        #[arg(long, default_value_t = 5.0)]
        max_spend: f64,
        #[arg(long, default_value_t = 30000)]
        interval_ms: u64,
        /// Trade only markets from these creators (or these markets), besides its own
        /// (repeatable, or comma-separated in PREDICANT_MM_CREATORS).
        #[arg(long = "creator", env = "PREDICANT_MM_CREATORS", value_delimiter = ',')]
        creators: Vec<String>,
        /// Most placement fee paid per order.
        #[arg(long, default_value_t = 0.05)]
        max_order_fee: f64,
        /// Highest trading fee paid, in basis points.
        #[arg(long, default_value_t = 200)]
        max_fee_bps: u16,
        /// Oldest Pyth price traded on, in seconds.
        #[arg(long, default_value_t = 60)]
        max_price_age_secs: i64,
        /// Most held in one market, valued at the market's price.
        #[arg(long, default_value_t = 50.0)]
        max_exposure: f64,
        /// Run one pass and exit.
        #[arg(long)]
        once: bool,
    },
    /// Keep Pyth price markets open near the live price (SOL/USD, BTC/USD): dollar
    /// levels about 3% and 7% above and below it, closing 21:00 UTC tomorrow, on the
    /// coming Friday and at month end, each made as `create price` makes one. Skips
    /// markets that exist, stays within a daily limit, a SOL floor and its collateral,
    /// and withdraws from its settled markets. One pass; `--loop` runs one an hour;
    /// `--dry-run` shows the plan and sends nothing.
    SeedPrices(seeder::SeedArgs),
    /// Devnet test USDC: create the mint (`init`) or mint to an address.
    Faucet {
        #[command(subcommand)]
        action: FaucetAction,
    },
    /// Operator's calls to a gateway (need the operator's token in PREDICANT_OPS_TOKEN).
    Ops {
        #[command(subcommand)]
        action: OpsAction,
    },
    /// Program and network facts.
    Info,
    /// Pilot metrics from a gateway (GET /v1/stats): lifecycles, settlement and payout
    /// times, disputes, refunds, execution cost, witnesses and sources, split into
    /// the gateway's known demo/bot/operator keys ("ours") and everyone else.
    Stats,
    /// Recent trades from a gateway (GET /v1/trades), newest first: who bought or sold
    /// what, at what price, and whether it filled or was refunded.
    Trades {
        /// Only this market (address).
        #[arg(long)]
        market: Option<String>,
        /// How many rows (1-200).
        #[arg(long, default_value_t = 25)]
        limit: usize,
        /// Older than this trade id (the `next` of a previous page).
        #[arg(long)]
        before: Option<String>,
    },
    /// How a wallet has done (from a gateway, GET /v1/history): every market it
    /// traded with its result, the win/loss record, realized gain by day, how often
    /// buys at each price won, and other income (settlement bounties, keeper
    /// rewards, witness pay, fees earned by markets it created).
    History {
        /// Whose history (default: your wallet).
        #[arg(long)]
        owner: Option<String>,
    },
    /// Badges (from a gateway, GET /v1/badges): what each asks for, your progress,
    /// which you can mint and which you hold. `claim` mints one; `burn` gives one up.
    Badges {
        #[command(subcommand)]
        action: Option<BadgeAction>,
        /// Whose badges (default: your wallet).
        #[arg(long)]
        owner: Option<String>,
    },
}

#[derive(Subcommand)]
enum BadgeAction {
    /// Mint a badge you've earned. The gateway builds the transaction; it is checked
    /// (only the expected instructions, your badge, your wallet paying) before you sign.
    Claim {
        /// e.g. regular, called-it, long-shot
        badge: String,
        /// bronze, silver or gold (regular and high-roller only)
        #[arg(long)]
        tier: Option<String>,
    },
    /// Burn a badge you hold and close its account (its rent comes back to you).
    /// Final: the same badge can't be minted again.
    Burn {
        badge: String,
        #[arg(long)]
        tier: Option<String>,
        /// Confirm: burning can't be undone.
        #[arg(long)]
        yes: bool,
    },
}

#[derive(Subcommand)]
enum CreateKind {
    /// A token's price at close, from a Pyth feed: above/below a level, a move from
    /// the opening price, or inside a range. Before it opens, its witnesses show the
    /// token trades at least $50M a day and that its price agrees with Pyth; this
    /// command runs all four steps (create, volume check, opening price, open).
    /// Give exactly one of --above, --below, --move-up, --move-down or --range.
    Price {
        /// SOL/USD or BTC/USD (on devnet; ETH/USD's devnet account is stale).
        #[arg(long, default_value = "SOL/USD")]
        feed: String,
        /// The token on Solana the market names (default: the feed's own, e.g. wrapped SOL for SOL/USD).
        #[arg(long)]
        mint: Option<String>,
        /// YES if the closing price is at or above this (e.g. 180 or 180.25).
        #[arg(long, value_name = "PRICE")]
        above: Option<String>,
        /// YES if the closing price is below this.
        #[arg(long, value_name = "PRICE")]
        below: Option<String>,
        /// YES if the closing price is at least this many percent above the opening price (e.g. 5 or 2.5).
        #[arg(long, value_name = "PCT")]
        move_up: Option<String>,
        /// YES if the closing price is at least this many percent below the opening price.
        #[arg(long, value_name = "PCT")]
        move_down: Option<String>,
        /// YES if LOW ≤ the closing price < HIGH.
        #[arg(long, num_args = 2, value_names = ["LOW", "HIGH"])]
        range: Option<Vec<String>>,
        /// A witness address (0x…) that checks volume and price before opening; repeat or comma-separate (1–5).
        #[arg(long = "witness", value_delimiter = ',', required = true)]
        witnesses: Vec<String>,
        /// Witnesses whose readings each check needs (n ≥ 3f + 1 with f = n − k; at most 4). Default: the one tolerating the most faulty witnesses (as for web markets).
        #[arg(long)]
        threshold: Option<u8>,
        #[arg(long, default_value_t = 100)]
        max_conf_bps: u16,
        #[arg(long, default_value_t = 120)]
        max_delay_secs: u32,
    },
    /// YES if registered witnesses see a check hold on a public URL before close.
    /// Text: --text. JSON: --pointer or --find-array/--find-key/--find-value/--field,
    /// then --equals or --cmp/--number.
    Web {
        #[arg(long)]
        url: String,
        /// Witness addresses (0x…), comma-separated.
        #[arg(long, value_delimiter = ',')]
        witnesses: Vec<String>,
        /// Witnesses that must sign (at least two thirds of them; default ⌈2n/3⌉).
        #[arg(long)]
        threshold: Option<u8>,
        #[arg(long, default_value_t = 300)]
        max_age_secs: u32,
        /// How long after close readable evidence may still be posted before INVALID.
        #[arg(long, default_value_t = 86_400)]
        grace_secs: u32,
        /// Readings fetched before this time don't count (e.g. the game's scheduled end); same formats as --at.
        #[arg(long)]
        observe_after: Option<String>,
        /// Another source the witnesses read, as JSON {"url": ..., "check": {...}} in the API's check shape (repeat; up to 3 sources in all)
        #[arg(long = "extra-source")]
        extra_sources: Vec<String>,
        /// How many listed sources must each show the result (default: all of them agree; 1 = any one, another stands in if one is down)
        #[arg(long)]
        sources_needed: Option<u8>,
        /// final-result (a final record; needs --guard-* or --marker) or before-deadline.
        #[arg(long, value_enum, default_value = "final-result")]
        mode: ModeArg,
        #[arg(long)]
        text: Option<String>,
        /// Text checks: text that must be on the page for it to count (e.g. its heading).
        #[arg(long)]
        marker: Option<String>,
        /// JSON checks: the page only counts when the value at this pointer…
        #[arg(long)]
        guard_pointer: Option<String>,
        /// …equals this JSON literal (e.g. '"Final"').
        #[arg(long)]
        guard_equals: Option<String>,
        /// Match the raw body instead of the visible text.
        #[arg(long)]
        raw: bool,
        #[arg(long)]
        ignore_case: bool,
        #[arg(long)]
        pointer: Option<String>,
        #[arg(long)]
        find_array: Option<String>,
        #[arg(long)]
        find_key: Option<String>,
        /// A JSON literal, e.g. 776496 or '"BOS"'.
        #[arg(long)]
        find_value: Option<String>,
        #[arg(long, default_value = "")]
        field: String,
        /// A JSON literal, e.g. '"Final"' or true.
        #[arg(long)]
        equals: Option<String>,
        #[arg(long, value_enum)]
        cmp: Option<CmpArg>,
        #[arg(long)]
        number: Option<String>,
        #[arg(long)]
        allow_string: bool,
    },
}

#[derive(clap::Args)]
struct CreateParams {
    /// Close time: RFC 3339, unix seconds, or relative like +10m, +2h, +3d.
    #[arg(long, global = true, default_value = "+1h")]
    at: String,
    /// Stop trading before close: RFC 3339, unix seconds, +2h (from now) or
    /// -1h (before close). For a game, its start; for a price, a while before
    /// the reading. Most of what a market maker loses goes to traders who know
    /// more just before the result. Default: trading runs to close.
    #[arg(long, global = true, allow_hyphen_values = true)]
    trading_end: Option<String>,
    /// Liquidity (LMSR b) in collateral units.
    #[arg(long, global = true, default_value_t = 100.0)]
    liquidity: f64,
    /// Opening YES probability.
    #[arg(long, global = true, default_value_t = 0.5)]
    open: f64,
    /// Trading fee rate in basis points: each fill pays rate × shares × p × (1 − p),
    /// to the market's liquidity provider (you). 200 = 0.02; at most 700.
    #[arg(long, global = true, default_value_t = 200)]
    fee_bps: u16,
    #[arg(long, global = true, default_value_t = 10)]
    batch_slots: u16,
    /// Slots after evidence or a reading during which it can be challenged (web markets need ≥ 300).
    #[arg(long, global = true)]
    challenge_slots: Option<u32>,
    /// Paid to the keeper whose reading decides the market.
    #[arg(long, global = true, default_value_t = 1.0)]
    bounty: f64,
    /// Web markets: paid once to each listed witness for a timely signed reading.
    #[arg(long, global = true, default_value_t = 0.25)]
    witness_fee: f64,
    /// Paid to whoever clears a batch with a fill, from a reserve you fund.
    /// At most the placement fee (otherwise a keeper could farm it with tiny orders).
    #[arg(long, global = true, default_value_t = 0.01)]
    clear_reward: f64,
    #[arg(long, global = true, default_value_t = 1.0)]
    clear_reserve: f64,
    /// Non-refundable fee per order placed, burned: makes filling a batch with junk orders cost something.
    #[arg(long, global = true, default_value_t = 0.01)]
    order_fee: f64,
    /// Tag the market (repeat, up to 3): sent with the create step, and fixed once set.
    #[arg(long = "tag", global = true)]
    tags: Vec<String>,
}

#[derive(Subcommand)]
enum WitnessAction {
    /// Make a new witness key, saved to a file only you can read. Prints its address.
    Keygen { out: PathBuf },
    /// Register a witness key (signs and pays with --keypair, which becomes its operator).
    Register {
        #[arg(long)]
        key_file: PathBuf,
        #[arg(long)]
        name: String,
        /// The witness service's public base URL (https).
        #[arg(long)]
        endpoint: String,
        /// SOL to stake (at least 0.1).
        #[arg(long, default_value_t = 0.5)]
        stake: f64,
        /// The furthest ahead (days) a new market may tie up this witness's stake.
        #[arg(long, default_value_t = 60)]
        max_obligation_days: u32,
    },
    /// Show one witness, or every registered witness.
    Show { address: Option<String> },
    /// Stop being listed in new markets and start the 7-day unbonding clock.
    Unbond { address: String },
    /// Withdraw the stake once unbonded and every market it served is done.
    Withdraw { address: String },
}

#[derive(Clone, Copy, ValueEnum)]
enum ModeArg {
    FinalResult,
    BeforeDeadline,
}

#[derive(Clone, Copy, ValueEnum)]
enum CmpArg {
    Gte,
    Gt,
    Lte,
    Lt,
    Eq,
    Ne,
}

impl CmpArg {
    fn cmp(self) -> Cmp {
        match self {
            CmpArg::Gte => Cmp::Gte,
            CmpArg::Gt => Cmp::Gt,
            CmpArg::Lte => Cmp::Lte,
            CmpArg::Lt => Cmp::Lt,
            CmpArg::Eq => Cmp::Eq,
            CmpArg::Ne => Cmp::Ne,
        }
    }
}

/// "12.5" → (125, 1): an exact decimal as an integer and its number of decimals.
fn exact_decimal(s: &str) -> Result<(i64, u8)> {
    let decimals = s.split_once('.').map(|(_, f)| f.len()).unwrap_or(0);
    let v = predicant_sdk::check::fixed_point(s, decimals as u8).ok_or_else(|| anyhow!("--number must be a plain decimal"))?;
    Ok((i64::try_from(v).map_err(|_| anyhow!("--number too large"))?, decimals as u8))
}

#[derive(Clone, Copy, ValueEnum)]
enum SideArg {
    Yes,
    No,
}
#[derive(Clone, Copy, ValueEnum)]
enum SetsAction {
    Mint,
    Redeem,
}
#[derive(Subcommand)]
enum FeedsAction {
    /// Post a feed's price update from the past (Hermes, or --update-file) as a
    /// fully verified PriceUpdateV2 account you own, and leave it open (for
    /// `observe --price-update`, or to check it). `feeds close` returns its rent.
    Post {
        /// SOL/USD, BTC/USD or ETH/USD.
        feed: String,
        /// The moment: the feed's first update at or after it (unix seconds,
        /// RFC 3339, or -10m / -2h for that long ago).
        #[arg(long, required_unless_present = "update_file", allow_hyphen_values = true)]
        at: Option<String>,
        /// Update data you already have (a Hermes answer, or its data in base64 or hex).
        #[arg(long, conflicts_with = "from_chain")]
        update_file: Option<PathBuf>,
        /// Rebuild the update from the chain's history instead of asking Hermes:
        /// the first update pushed to the feed's sponsored account at or after --at.
        #[arg(long)]
        from_chain: bool,
        /// With --from-chain: the update must be published at most this many
        /// seconds after --at (a reading window is 120 s).
        #[arg(long, default_value_t = 120)]
        within: i64,
    },
    /// Close a price update account you posted; its rent comes back to you.
    Close { account: String },
}

#[derive(Subcommand)]
enum WalletAction {
    /// Make a new wallet, saved to a file only you can read (default ~/.config/predicant/id.json).
    New {
        #[arg(long)]
        out: Option<PathBuf>,
    },
    /// Address, devnet SOL and pUSDC of your wallet (or of --owner).
    Show {
        #[arg(long)]
        owner: Option<String>,
    },
    /// Your wallet's address only, read from the keypair file (no network).
    Address,
}

#[derive(Subcommand)]
enum OpsAction {
    /// Mark markets as test markets on the gateway (POST /v1/ops/test-markets): an
    /// off-chain mark that keeps them out of the app's lists. `--clear` removes it.
    TagTest {
        /// Market addresses (at most 500).
        #[arg(required = true)]
        markets: Vec<String>,
        /// Clear the mark instead.
        #[arg(long)]
        clear: bool,
    },
}

#[derive(Subcommand)]
enum FaucetAction {
    /// Get 100 pUSDC from the gateway's devnet faucet (once per wallet per hour).
    Claim {
        /// Send to this address instead of your wallet's.
        #[arg(long)]
        to: Option<String>,
    },
    /// Faucet operator: create a new 6-decimal test-dollar mint whose authority is the keypair.
    Init,
    /// Faucet operator: mint test dollars to an owner (needs the mint authority).
    Mint {
        to: String,
        #[arg(long, default_value_t = 1000.0)]
        amount: f64,
    },
}

impl SideArg {
    fn code(self) -> u8 {
        match self {
            SideArg::Yes => side::YES,
            SideArg::No => side::NO,
        }
    }
}

struct Ctx {
    rpc: Rpc,
    keypair: Option<PathBuf>,
    collateral: Option<String>,
    json: bool,
    witness_urls: HashMap<String, String>,
    http: reqwest::Client,
    /// Hermes, for price updates from the past.
    hermes_url: String,
    /// Hermes's API key (PYTH_API_KEY), if set.
    pyth_key: Option<String>,
}

impl Ctx {
    fn signer(&self) -> Result<Keypair> {
        let p = self.keypair.clone().ok_or_else(|| anyhow!("this command needs --keypair (or PREDICANT_KEYPAIR)"))?;
        tx::load_keypair(&p).map_err(|e| anyhow!(e))
    }

    /// A progress line for people (stderr, so --json output stays clean; silent with --json).
    fn progress(&self, line: &str) {
        if !self.json {
            eprintln!("{line}");
        }
    }

    fn out(&self, human: impl FnOnce() -> String, v: Value) {
        if self.json {
            println!("{}", serde_json::to_string_pretty(&v).unwrap());
        } else {
            println!("{}", human());
        }
    }

    async fn load(&self, market: &str) -> Result<(Pubkey, Market)> {
        let key = parse_pubkey(market).map_err(|e| anyhow!(e))?;
        let m = client::market(&self.rpc, &key).await?.ok_or_else(|| anyhow!("no Predicant market at {key}"))?;
        Ok((key, m))
    }

    async fn send(&self, ixs: Vec<Instruction>, payer: &Keypair, extra: &[&Keypair]) -> Result<tx::Sent> {
        let mut all = vec![ix::compute_limit(1_000_000)];
        all.extend(ixs);
        // The same text as ever, with the failure's cause kept for the bots' reports.
        tx::send(&self.rpc, &all, payer, extra, false).await.map_err(|e| anyhow::Error::new(botops::SendFailure::of(&e)))
    }

    /// Current on-chain clock: (slot, unix time).
    async fn clock(&self) -> Result<(u64, i64)> {
        let sysvar = Pubkey::from_str("SysvarC1ock11111111111111111111111111111111").unwrap();
        let a = self.rpc.account(&sysvar).await?.ok_or_else(|| anyhow!("no clock"))?;
        let slot = u64::from_le_bytes(a.data[0..8].try_into().unwrap());
        let ts = i64::from_le_bytes(a.data[32..40].try_into().unwrap());
        Ok((slot, ts))
    }
}

/// `predicant badges [claim|burn]`.
async fn badges_cmd(c: &Ctx, gateway: &str, action: Option<BadgeAction>, owner: Option<String>) -> Result<()> {
    use predicant_badges::catalog;
    let gw = gateway.trim_end_matches('/');
    let resolve = |badge: &str, tier: Option<&str>| -> Result<(&'static catalog::Badge, u8)> {
        let b = catalog::by_slug(badge).ok_or_else(|| anyhow!("no badge called {badge} (see `predicant badges`)"))?;
        let t = match tier {
            Some(t) => catalog::tier_by_name(t).ok_or_else(|| anyhow!("no tier called {t}: bronze, silver or gold"))?,
            None => catalog::NONE,
        };
        if !catalog::tier_ok(b, t) {
            if b.tiered {
                bail!("{} needs --tier bronze, silver or gold", b.name);
            }
            bail!("{} has no tiers", b.name);
        }
        Ok((b, t))
    };
    match action {
        None => {
            let owner = match owner {
                Some(o) => parse_pubkey(&o).map_err(|e| anyhow!(e))?,
                None => c.signer().context("no wallet yet: run `predicant wallet new` (or pass --owner)")?.pubkey(),
            };
            let url = format!("{gw}/v1/badges/{owner}");
            let v = gateway_json(c.http.get(&url), &url).await?;
            c.out(|| badges_human(&v), v.clone());
        }
        Some(BadgeAction::Claim { badge, tier }) => {
            let kp = c.signer()?;
            let (b, t) = resolve(&badge, tier.as_deref())?;
            let url = format!("{gw}/v1/tx/claim-badge");
            let body = json!({"owner": kp.pubkey().to_string(), "badge": b.slug, "tier": catalog::tier_name(t).filter(|n| *n != "none")});
            let v = gateway_json(c.http.post(&url).json(&body), &url).await?;
            let b64 = v["transaction"].as_str().ok_or_else(|| anyhow!("the gateway sent no transaction"))?;
            use base64::Engine;
            let wire = base64::engine::general_purpose::STANDARD.decode(b64).context("the gateway's transaction isn't base64")?;
            let d = predicant_badges::txcheck::check_claim(&wire, &kp.pubkey(), b.id, t).map_err(|e| anyhow!("refusing to sign: {e}"))?;
            let sig = kp.sign_message(&d.message);
            let mut signed = vec![1u8];
            signed.extend_from_slice(sig.as_ref());
            signed.extend_from_slice(&d.message);
            c.progress(&format!("Minting {} ...", catalog::display_name(b, t)));
            let signature = send_signed(c, &signed).await?;
            let mint = predicant_badges::client::mint(b.id, t, &kp.pubkey());
            c.out(
                || format!("Minted {}.\nmint      {mint}\nsignature {signature}", catalog::display_name(b, t)),
                json!({"signature": signature, "mint": mint.to_string(), "badge": b.slug, "tier": catalog::tier_name(t), "evidence": v.get("evidence")}),
            );
        }
        Some(BadgeAction::Burn { badge, tier, yes }) => {
            let kp = c.signer()?;
            let (b, t) = resolve(&badge, tier.as_deref())?;
            if !yes {
                bail!("burning {} can't be undone and it can't be minted again; add --yes to go ahead", catalog::display_name(b, t));
            }
            let sent = c.send(predicant_badges::client::burn_and_close(&kp.pubkey(), b.id, t), &kp, &[]).await?;
            c.out(
                || format!("Burned {} and closed its account.\nsignature {}", catalog::display_name(b, t), sent.signature),
                json!({"signature": sent.signature, "badge": b.slug, "tier": catalog::tier_name(t), "burned": true}),
            );
        }
    }
    Ok(())
}

/// A gateway request's JSON body, or its error in words.
async fn gateway_json(req: reqwest::RequestBuilder, url: &str) -> Result<Value> {
    let resp = req.timeout(Duration::from_secs(60)).send().await.with_context(|| format!("no gateway at {url} (set --gateway or PREDICANT_GATEWAY)"))?;
    let status = resp.status();
    let body = resp.text().await?;
    let v: Value = serde_json::from_str(&body).with_context(|| format!("{url} answered {status} with something that isn't JSON"))?;
    if !status.is_success() {
        bail!("{}", v["error"].as_str().unwrap_or(status.as_str()));
    }
    Ok(v)
}

/// Send signed wire bytes and wait until confirmed.
async fn send_signed(c: &Ctx, wire: &[u8]) -> Result<String> {
    let signature = c.rpc.send_transaction(wire).await.map_err(|e| anyhow!("{e}"))?;
    let start = std::time::Instant::now();
    while start.elapsed() < Duration::from_secs(40) {
        if let Ok(st) = c.rpc.signature_statuses(std::slice::from_ref(&signature)).await {
            if let Some(Some(s)) = st.first() {
                if let Some(e) = &s.err {
                    bail!("the transaction failed: {e}");
                }
                if matches!(s.confirmation_status.as_deref(), Some("confirmed") | Some("finalized")) {
                    return Ok(signature);
                }
            }
        }
        tokio::time::sleep(Duration::from_millis(300)).await;
    }
    bail!("not confirmed in time; it may still land (signature {signature})")
}

fn badges_human(v: &Value) -> String {
    let mut out = format!("{} claimable, {} held\n", v["claimable"], v["owned"]);
    for b in v["badges"].as_array().into_iter().flatten() {
        let name = match b["tier"].as_str() {
            Some(t) => format!("{} ({t})", b["name"].as_str().unwrap_or("?")),
            None => b["name"].as_str().unwrap_or("?").to_string(),
        };
        out.push_str(&format!(
            "{name:<22} {:<9} {:<24} {}\n",
            b["state"].as_str().unwrap_or("?"),
            b["progress"]["text"].as_str().unwrap_or(""),
            b["description"].as_str().unwrap_or("")
        ));
    }
    if v["attested_available"] == false {
        out.push_str("\nThis gateway can't vouch for badges right now: only Called It, Market Maker and Witness can be minted.\n");
    }
    out
}

fn units(x: f64, decimals: u8) -> u64 {
    (x * 10f64.powi(decimals as i32)).round() as u64
}
/// What's left of a buy budget to size the order with, once the market's
/// placement fee (charged on top of the order's limit) is set aside.
fn budget_after_order_fee(budget: u64, m: &predicant_sdk::Market) -> Result<u64> {
    match budget.checked_sub(m.order_fee) {
        Some(b) if b > 0 => Ok(b),
        _ => bail!("the budget doesn't cover this market's placement fee of {:.4}", display(m.order_fee, m.collateral_decimals)),
    }
}

fn display(x: u64, decimals: u8) -> f64 {
    x as f64 / 10f64.powi(decimals as i32)
}

fn parse_time(s: &str, now: i64) -> Result<i64> {
    if let Some(rel) = s.strip_prefix('+') {
        if rel.len() < 2 || !rel.is_ascii() {
            bail!("relative time looks like +10m, +2h or +3d");
        }
        let (n, unit) = rel.split_at(rel.len() - 1);
        let n: i64 = n.parse().context("relative time")?;
        let mult = match unit {
            "s" => 1,
            "m" => 60,
            "h" => 3600,
            "d" => 86_400,
            _ => bail!("use s, m, h or d"),
        };
        return Ok(now + n * mult);
    }
    if let Ok(ts) = s.parse::<i64>() {
        return Ok(ts);
    }
    Ok(chrono::DateTime::parse_from_rfc3339(s).context("close time")?.timestamp())
}

/// `--trading-end`: like `parse_time`, plus `-1h` meaning that long before close.
fn parse_trading_end(s: &str, now: i64, close_ts: i64) -> Result<i64> {
    let t = match s.strip_prefix('-') {
        Some(rel) => close_ts - (parse_time(&format!("+{rel}"), 0)?),
        None => parse_time(s, now)?,
    };
    if t <= now || t > close_ts {
        bail!("--trading-end must be after now and no later than the close time");
    }
    Ok(t)
}

/// Update data from a file: a Hermes answer (JSON), or its binary data as
/// base64, hex or raw bytes.
fn read_update_file(path: &std::path::Path) -> Result<predicant_sdk::pyth_post::AccumulatorUpdate> {
    use base64::Engine;
    use predicant_sdk::pyth_post::{hermes_binary, parse_accumulator};
    let raw = std::fs::read(path).with_context(|| format!("read {}", path.display()))?;
    if raw.starts_with(b"PNAU") {
        return parse_accumulator(&raw).map_err(|e| anyhow!(e));
    }
    let text = String::from_utf8(raw).context("the update file is neither update data nor text")?;
    let text = text.trim();
    let bytes = if text.starts_with('{') {
        let v: Value = serde_json::from_str(text).context("the update file isn't valid JSON")?;
        hermes_binary(&v).map_err(|e| anyhow!(e))?
    } else if let Ok(b) = hex::decode(text.trim_start_matches("0x")) {
        b
    } else {
        base64::engine::general_purpose::STANDARD.decode(text).context("the update file isn't base64, hex or a Hermes answer")?
    };
    parse_accumulator(&bytes).map_err(|e| anyhow!(e))
}

/// The feed's first update at or after `at`, from Hermes (`--hermes-url`, PYTH_API_KEY).
async fn hermes_fetch(c: &Ctx, feed_id: &[u8; 32], at: i64) -> Result<predicant_sdk::pyth_post::AccumulatorUpdate> {
    predicant_sdk::pyth_post::hermes_update(&c.http, &c.hermes_url, c.pyth_key.as_deref(), feed_id, at).await.map_err(|e| anyhow!(e))
}

/// The first update of market `m`'s feed pushed at or after `at` (and by the
/// end of its reading window), rebuilt from the chain's history through `--rpc`.
async fn chain_update(
    c: &Ctx,
    history: &predicant_sdk::pyth_history::ChainHistory,
    m: &Market,
    at: i64,
    now: i64,
) -> Result<predicant_sdk::pyth_history::Found> {
    let Rule::PythPrice { feed_id, .. } = &m.rule else { bail!("not a price market") };
    let feed_account = client::pyth_account_for(&m.rule).ok_or_else(|| anyhow!("no known sponsored account for this feed"))?;
    let until = predicant_sdk::readings::window_end(m).unwrap_or(at);
    history.update_at(&c.rpc, &feed_account, feed_id, at, until, now, predicant_sdk::pyth_history::MAX_CALLS).await.map_err(|e| anyhow!("{} ({} RPC calls)", e.reason, e.calls))
}

enum HistoryPost {
    Posted { slots: Vec<u8>, posted: predicant_sdk::pyth_post::Posted },
    /// The update can't fill any reading now.
    NotPostable(predicant_sdk::pyth_post::PriceMessage),
}

/// The reading slots `update` can fill in market `m` now.
fn history_slots(
    m: &Market,
    rd: Option<&predicant_sdk::PriceReadings>,
    now: i64,
    slot: u64,
    update: &predicant_sdk::pyth_post::AccumulatorUpdate,
) -> Result<(Vec<u8>, predicant_sdk::pyth_post::PriceMessage)> {
    let Rule::PythPrice { feed_id, expo, max_conf_bps, .. } = &m.rule else { bail!("not a price market") };
    let (_, msg) = update.for_feed(feed_id).ok_or_else(|| anyhow!("the update data has no price for this market's feed"))?;
    if msg.expo != *expo {
        bail!("the update's exponent ({}) isn't the market's ({expo})", msg.expo);
    }
    // The program refuses a reading whose confidence band is too wide (as observe_pyth checks).
    if msg.price == 0 || (msg.conf as u128) * 10_000 > (*max_conf_bps as u128) * (msg.price.unsigned_abs() as u128) {
        return Ok((vec![], msg));
    }
    Ok((predicant_sdk::readings::postable(m, rd, msg.publish_time, msg.prev_publish_time, now, slot), msg))
}

/// Post `update` as every reading of market `key` it can fill now, in one
/// transaction with the receiver's `post_update`, then close its accounts.
#[allow(clippy::too_many_arguments)]
async fn post_history_reading(
    c: &Ctx,
    kp: &Keypair,
    key: &Pubkey,
    m: &Market,
    rd: Option<&predicant_sdk::PriceReadings>,
    now: i64,
    slot: u64,
    update: &predicant_sdk::pyth_post::AccumulatorUpdate,
    open: &predicant_sdk::pyth_post::OpenAccounts,
) -> Result<HistoryPost> {
    let (slots, msg) = history_slots(m, rd, now, slot, update)?;
    if slots.is_empty() {
        return Ok(HistoryPost::NotPostable(msg));
    }
    let Rule::PythPrice { feed_id, .. } = &m.rule else { bail!("not a price market") };
    let me = kp.pubkey();
    let observe = |pu: &Pubkey| slots.iter().map(|&i| ix::observe_pyth(key, &me, pu, i)).collect::<Vec<_>>();
    let posted = predicant_sdk::pyth_post::post(&c.rpc, kp, update, feed_id, &observe, false, open).await.map_err(|e| anyhow!(e))?;
    Ok(HistoryPost::Posted { slots, posted })
}

fn sent_json(s: &tx::Sent) -> Value {
    json!({ "signature": s.signature, "processed_ms": s.processed_ms, "confirmed_ms": s.confirmed_ms })
}

fn sent_line(s: &tx::Sent) -> String {
    format!(
        "  tx {}  (seen in {} ms, confirmed in {} ms)",
        s.signature,
        s.processed_ms.map(|x| x.to_string()).unwrap_or("?".into()),
        s.confirmed_ms.map(|x| x.to_string()).unwrap_or("?".into())
    )
}

/// Warnings as lines for people: "  [serious] text".
fn warning_lines(ws: &[warnings::Warning]) -> String {
    ws.iter().map(|w| format!("  [{}] {}", w.severity.name(), w.text)).collect::<Vec<_>>().join("\n")
}

/// "2 serious, 1 caution" (empty when there are none).
fn warning_counts(ws: &[warnings::Warning]) -> String {
    [warnings::Severity::Serious, warnings::Severity::Caution, warnings::Severity::Info]
        .iter()
        .filter_map(|sev| {
            let n = ws.iter().filter(|w| w.severity == *sev).count();
            (n > 0).then(|| format!("{n} {}", sev.name()))
        })
        .collect::<Vec<_>>()
        .join(", ")
}

fn secs_text(v: &Value) -> String {
    match v["median"].as_f64() {
        None => "–".into(),
        Some(x) => format!("median {} (n={})", render::fmt_duration(x.round() as i64), v["n"]),
    }
}

fn stats_human(v: &Value) -> String {
    let pct = |x: &Value| x.as_f64().map(|f| format!("{:.1}%", f * 100.0)).unwrap_or_else(|| "–".into());
    let mut out = format!(
        "Pilot stats at slot {} ({} known demo/bot/operator keys).\nOurs: {} of markets, {} of orders, {} of volume, {} of witness readings.\n",
        v["slot"], v["known_keys"], pct(&v["share_ours"]["markets"]), pct(&v["share_ours"]["orders"]),
        pct(&v["share_ours"]["volume"]), pct(&v["share_ours"]["witness_readings"])
    );
    for (name, label) in [("others", "Everyone else (organic)"), ("ours", "Ours (demo, bots, operators)")] {
        let s = &v[name];
        let m = &s["markets"];
        let o = &s["orders"];
        let w = &s["witnesses"];
        let r = &o["refunds_by_reason"];
        out += &format!(
            "\n{label}\n  markets      {} created, {} trading, {} awaiting result, {} settled (YES {}, NO {}, INVALID {}; INVALID rate {})\n  \
             settlement   close→settle {}; close→first payout {}\n  \
             disputes     {} web challenges, {} price readings replaced, {} retractions\n  \
             orders       {} placed, {} filled, {} refunded (limit {}, result {}, stale {}); {} traders\n  \
             execution    cost vs price before batch: median {} bps; fee median {} bps\n  \
             witnesses    {} readings paid, FETCH_FAILED {}, fetch→post {}\n",
            m["created"], m["trading"], m["awaiting_result"], m["settled"], m["yes"], m["no"], m["invalid"], pct(&m["invalid_rate"]),
            secs_text(&s["settlement"]["close_to_settle_secs"]), secs_text(&s["settlement"]["close_to_first_payout_secs"]),
            s["disputes"]["web_challenges"], s["disputes"]["price_readings_replaced"], s["disputes"]["retractions"],
            o["placed"], o["filled"], o["refunded"], r["limit"], r["result"], r["stale"], o["unique_traders"],
            s["execution"]["cost_vs_pre_batch_price_bps"]["median"], s["execution"]["fee_bps"]["median"],
            w["readings_paid"], pct(&w["fetch_failed_share"]), secs_text(&w["reading_to_post_secs"]),
        );
        for src in s["sources"].as_array().cloned().unwrap_or_default() {
            let not_final = src["not_final"].as_u64().unwrap_or(0);
            let early = if not_final > 0 { format!(" ({not_final} taken before the result was final, left out)") } else { String::new() };
            out += &format!("  source       {}: {} readings, {} readable{early}\n", src["host"].as_str().unwrap_or("?"), src["readings"], pct(&src["success_rate"]));
        }
    }
    out
}

/// GET /v1/trades as lines: time, trader, what, price, status, market.
/// Base units of a 6-decimal dollar as "+$1.23" / "−$1.23".
fn signed_usd(base: i64) -> String {
    let sign = if base > 0 { "+" } else if base < 0 { "−" } else { "" };
    format!("{sign}${:.2}", base.unsigned_abs() as f64 / 1e6)
}

fn history_human(v: &Value) -> String {
    let s = &v["summary"];
    let r = &v["record"];
    let base = |x: &Value| x.as_u64().unwrap_or(0) as f64 / 1e6;
    let mut out = format!(
        "Gain or loss {} (realized {}, open {}) · spent ${:.2}, got back ${:.2}, holding ${:.2} · fees ${:.2}\n",
        signed_usd(s["pnl"].as_i64().unwrap_or(0)),
        signed_usd(s["realized"].as_i64().unwrap_or(0)),
        signed_usd(s["open_pnl"].as_i64().unwrap_or(0)),
        base(&s["cost"]),
        base(&s["received"]),
        base(&s["value"]),
        base(&s["fees"]),
    );
    let rate = r["win_rate"].as_f64().map(|w| format!(" ({:.0}% won)", w * 100.0)).unwrap_or_default();
    out += &format!("{} markets, {} settled: {} won, {} lost, {} even{}\n", r["markets"], r["settled"], r["won"], r["lost"], r["even"], rate);
    for (label, k) in [("Best", "best"), ("Worst", "worst")] {
        if let Some(b) = r[k].as_object() {
            out += &format!("{label}: {} {}\n", signed_usd(b["pnl"].as_i64().unwrap_or(0)), b["title"].as_str().unwrap_or("?"));
        }
    }
    let cal = &v["calibration"];
    if cal["shares"].as_u64().unwrap_or(0) > 0 {
        out += "\nBuys by price paid (settled YES/NO markets): how often the side won\n";
        for b in cal["buckets"].as_array().cloned().unwrap_or_default() {
            if b["orders"].as_u64().unwrap_or(0) == 0 {
                continue;
            }
            out += &format!(
                "  {:>3.0}–{:<3.0}¢  {:>3} orders  paid {:>4.1}¢ on average  won {:>3.0}%\n",
                b["from"].as_f64().unwrap_or(0.0) * 100.0,
                b["to"].as_f64().unwrap_or(0.0) * 100.0,
                b["orders"],
                b["avg_price"].as_f64().unwrap_or(0.0) * 100.0,
                b["won_rate"].as_f64().unwrap_or(0.0) * 100.0,
            );
        }
    }
    let inc = &v["income"];
    let mut lines = vec![];
    for (label, k) in [("Settlement bounties", "settle_bounties"), ("Keeper rewards", "keeper_rewards"), ("Witness pay", "witness_pay")] {
        if inc[k]["count"].as_u64().unwrap_or(0) > 0 {
            lines.push(format!("  {label}: ${:.2} ({}×)", base(&inc[k]["amount"]), inc[k]["count"]));
        }
    }
    if inc["slash_rewards_lamports"]["count"].as_u64().unwrap_or(0) > 0 {
        lines.push(format!("  Slash rewards: {:.4} SOL", inc["slash_rewards_lamports"]["amount"].as_u64().unwrap_or(0) as f64 / 1e9));
    }
    if inc["creator"]["markets"].as_u64().unwrap_or(0) > 0 {
        lines.push(format!(
            "  Markets you created: {} · subsidy ${:.2} · trading fees earned ${:.2}",
            inc["creator"]["markets"],
            base(&inc["creator"]["subsidy"]),
            base(&inc["creator"]["fees_earned"])
        ));
    }
    if !lines.is_empty() {
        out += "\nOther income\n";
        out += &lines.join("\n");
        out += "\n";
    }
    let rows = v["markets"].as_array().cloned().unwrap_or_default();
    if rows.is_empty() {
        out += "\nNo trades yet.\n";
    } else {
        out += "\n";
    }
    for m in rows {
        let result = match m["result"].as_str() {
            Some("open") => "open".to_string(),
            Some(r) => format!("{r}, settled {}", m["outcome"].as_str().unwrap_or("?").to_uppercase()),
            None => "?".into(),
        };
        out += &format!(
            "{:>10}  {:<22} {}\n",
            signed_usd(m["pnl"].as_i64().unwrap_or(0)),
            result,
            m["title"].as_str().or(m["market"].as_str()).unwrap_or("?"),
        );
    }
    out
}

fn trades_human(v: &Value) -> String {
    let s = &v["summary"];
    let mut out = format!(
        "{} trades in the last hour · {:.2} traded in 24 h · {} traders in 24 h\n",
        s["trades_1h"], s["volume_24h"].as_u64().unwrap_or(0) as f64 / 1e6, s["traders_24h"]
    );
    let rows = v["trades"].as_array().cloned().unwrap_or_default();
    if rows.is_empty() {
        out += "No trades yet.\n";
    }
    let now = v["now"].as_i64().unwrap_or(0);
    for t in rows {
        let when = match t["ts"].as_i64() {
            Some(ts) if now > 0 => format!("{} ago", render::fmt_duration((now - ts).max(0))),
            Some(ts) => ts.to_string(),
            None => "?".into(),
        };
        let trader = t["trader"].as_str().unwrap_or("?");
        let short = if trader.len() > 10 { format!("{}…{}", &trader[..4], &trader[trader.len() - 4..]) } else { trader.to_string() };
        let price = t["price"].as_f64().map(|p| format!(" @ {:.1}¢", p * 100.0)).unwrap_or_default();
        out += &format!(
            "{:>12}  {:<10} {} {:.2} {}{}  {}  {}\n",
            when,
            short,
            t["action"].as_str().unwrap_or("?"),
            t["shares"].as_u64().unwrap_or(0) as f64 / 1e6,
            t["side"].as_str().unwrap_or("?").to_uppercase(),
            price,
            t["status"].as_str().unwrap_or("?"),
            t["title"].as_str().or(t["market"].as_str()).unwrap_or("?"),
        );
    }
    if let Some(next) = v["next"].as_str() {
        out += &format!("More: --before {next}\n");
    }
    out
}

/// Check tags the way the program will, with a message for people.
fn checked_tags(raw: &[String]) -> Result<Vec<String>> {
    predicant_sdk::normalize_tags(raw).map_err(|e| anyhow!(predicant_sdk::tag_error_text(e)))
}

/// Whether `ixs` (plus the compute-limit instruction `Ctx::send` adds) fit in one transaction.
fn fits_one_tx(ixs: &[Instruction], payer: &Pubkey) -> bool {
    let mut all = vec![ix::compute_limit(1_000_000)];
    all.extend_from_slice(ixs);
    tx::wire(&tx::message(&all, payer, Default::default()), &[]).len() <= tx::LEGACY_TX_LIMIT
}

fn tags_words(tags: &[String]) -> String {
    tags.iter().map(|t| format!("#{t}")).collect::<Vec<_>>().join(" ")
}

pub fn market_json(key: &Pubkey, m: &Market) -> Value {
    let d = m.collateral_decimals;
    json!({
        "address": key.to_string(),
        "event_id": hex::encode(m.event_id),
        "creator": m.creator.to_string(),
        "title": render::market_title(m),
        "rule_kind": render::rule_kind(&m.rule),
        "rule_text": render::market_rule_text(&m),
        "close_ts": m.close_ts,
        "status": predicant_sdk::market_status(&m, predicant_sdk::health::unix_now()),
        "outcome": outcome_name(m.outcome),
        "price_yes": predicant_sdk::price_yes(m),
        "liquidity": display(m.b, d),
        "subsidy": display(m.subsidy, d),
        "fee_bps": m.fee_bps,
        "volume": display(m.volume, d),
        "trades": m.trades,
        "yes_mint": m.yes_mint.to_string(),
        "no_mint": m.no_mint.to_string(),
        "collateral_mint": m.collateral_mint.to_string(),
        "next_batch_id": m.next_batch_id,
        "open_batch_live": m.open_batch_live,
        "open_batch_close_slot": m.open_batch_close_slot,
        "observation": if m.has_observation { json!({"value": m.obs_value.to_string(), "publish_time": m.obs_publish_time, "by": m.obs_by.to_string(), "challenge_end_slot": m.challenge_end_slot}) } else { Value::Null },
        "opened": m.opened,
        "rule": predicant_sdk::view::rule_json(&m.rule),
        // Price markets: the token, its volume check and the opening price.
        "opening": price_open_json(m),
    })
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt().with_env_filter(tracing_subscriber::EnvFilter::from_default_env()).with_writer(std::io::stderr).init();
    let cli = Cli::parse();
    let witness_urls = attest::parse_overrides(cli.witness_urls.iter().map(String::as_str)).map_err(|e| anyhow!("--witness-url: {e}"))?;
    let c = Ctx {
        rpc: Rpc::new(&cli.rpc),
        keypair: cli.keypair.or_else(default_keypair),
        collateral: cli.collateral,
        json: cli.json,
        witness_urls,
        http: reqwest::Client::builder().user_agent("predicant-cli").build()?,
        hermes_url: cli.hermes_url.clone(),
        pyth_key: std::env::var("PYTH_API_KEY").ok().map(|k| k.trim().to_string()).filter(|k| !k.is_empty()),
    };
    match cli.cmd {
        Cmd::Wallet { action } => match action {
            WalletAction::New { out } => {
                let out = out.or_else(default_wallet_path).ok_or_else(|| anyhow!("no home directory; pass --out"))?;
                if out.exists() {
                    bail!("{} already exists; not overwriting a wallet", out.display());
                }
                if let Some(dir) = out.parent() {
                    std::fs::create_dir_all(dir)?;
                }
                let kp = Keypair::new();
                {
                    use std::io::Write;
                    use std::os::unix::fs::OpenOptionsExt;
                    let mut f = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&out)?;
                    writeln!(f, "{}", serde_json::to_string(&kp.to_bytes().to_vec())?)?;
                }
                let addr = kp.pubkey().to_string();
                c.out(
                    || {
                        format!(
                            "New wallet saved to {} (mode 600). Keep it private.\naddress {addr}\n\nNext:\n  devnet SOL for fees: https://faucet.solana.com (choose devnet, paste the address)\n  100 pUSDC to trade:  predicant faucet claim",
                            out.display()
                        )
                    },
                    json!({"address": addr, "file": out.display().to_string()}),
                );
            }
            WalletAction::Address => {
                let addr = c.signer()?.pubkey().to_string();
                c.out(|| addr.clone(), json!({"address": addr}));
            }
            WalletAction::Show { owner } => {
                let owner = match owner {
                    Some(o) => parse_pubkey(&o).map_err(|e| anyhow!(e))?,
                    None => c.signer().context("no wallet yet: run `predicant wallet new` (or pass --keypair)")?.pubkey(),
                };
                let lamports = c.rpc.balance(&owner).await?;
                let mint = parse_pubkey(c.collateral.as_deref().unwrap_or(PUSDC_MINT)).map_err(|e| anyhow!(e))?;
                let cash = client::token_balance(&c.rpc, &pda::ata(&owner, &mint, &TOKEN_PROGRAM)).await.unwrap_or(0);
                c.out(
                    || format!("address {owner}\nSOL     {:.4}\npUSDC   {:.2}", lamports as f64 / 1e9, cash as f64 / 1e6),
                    json!({"address": owner.to_string(), "lamports": lamports, "pusdc": cash, "mint": mint.to_string()}),
                );
            }
        },
        Cmd::Faucet { action: FaucetAction::Claim { to } } => {
            let to = match to {
                Some(t) => parse_pubkey(&t).map_err(|e| anyhow!(e))?.to_string(),
                None => c.signer().context("no wallet yet: run `predicant wallet new` (or pass --keypair or --to)")?.pubkey().to_string(),
            };
            let url = format!("{}/v1/faucet", cli.gateway.trim_end_matches('/'));
            let resp = c.http.post(&url).json(&json!({"owner": to})).timeout(Duration::from_secs(60)).send().await.with_context(|| format!("no faucet at {url}"))?;
            let status = resp.status();
            let v: Value = resp.json().await.unwrap_or(Value::Null);
            if !status.is_success() {
                bail!("the faucet didn't send ({status}): {}", v.get("error").and_then(|e| e.as_str()).unwrap_or("no reason given"));
            }
            c.out(|| format!("100 pUSDC on its way to {to}.\nsignature {}", v.get("signature").and_then(|s| s.as_str()).unwrap_or("?")), v.clone());
        }
        Cmd::Stats => {
            let url = format!("{}/v1/stats", cli.gateway.trim_end_matches('/'));
            let resp = c.http.get(&url).timeout(Duration::from_secs(30)).send().await.with_context(|| format!("no gateway at {url} (set --gateway or PREDICANT_GATEWAY)"))?;
            let status = resp.status();
            let body = resp.text().await?;
            let v: Value = serde_json::from_str(&body).with_context(|| format!("{url} answered {status} with something that isn't JSON"))?;
            if !status.is_success() {
                bail!("{url}: {}", v["error"].as_str().unwrap_or(status.as_str()));
            }
            c.out(|| stats_human(&v), v.clone());
        }
        Cmd::Trades { market, limit, before } => {
            if let Some(m) = &market {
                parse_pubkey(m).map_err(|e| anyhow!(e))?;
            }
            let mut url = reqwest::Url::parse(&format!("{}/v1/trades", cli.gateway.trim_end_matches('/'))).context("--gateway is not a URL")?;
            {
                let mut q = url.query_pairs_mut();
                q.append_pair("limit", &limit.clamp(1, 200).to_string());
                if let Some(m) = &market {
                    q.append_pair("market", m);
                }
                if let Some(b) = &before {
                    q.append_pair("before", b);
                }
            }
            let resp = c.http.get(url.clone()).timeout(Duration::from_secs(30)).send().await.with_context(|| format!("no gateway at {url} (set --gateway or PREDICANT_GATEWAY)"))?;
            let status = resp.status();
            let body = resp.text().await?;
            let v: Value = serde_json::from_str(&body).with_context(|| format!("{url} answered {status} with something that isn't JSON"))?;
            if !status.is_success() {
                bail!("{url}: {}", v["error"].as_str().unwrap_or(status.as_str()));
            }
            c.out(|| trades_human(&v), v.clone());
        }
        Cmd::Badges { action, owner } => badges_cmd(&c, &cli.gateway, action, owner).await?,
        Cmd::Ops { action: OpsAction::TagTest { markets, clear } } => {
            for m in &markets {
                parse_pubkey(m).map_err(|e| anyhow!(e))?;
            }
            let token = std::env::var("PREDICANT_OPS_TOKEN").ok().map(|t| t.trim().to_string()).filter(|t| !t.is_empty());
            let token = token.context("set PREDICANT_OPS_TOKEN to the gateway's operator token (e.g. through `secret exec`)")?;
            let url = format!("{}/v1/ops/test-markets", cli.gateway.trim_end_matches('/'));
            let req = c.http.post(&url).bearer_auth(token).json(&json!({"markets": markets, "test": !clear}));
            let v = gateway_json(req, &url).await?;
            c.out(
                || {
                    let what = if clear { "No longer test markets" } else { "Marked as test markets" };
                    let mut s = format!("{what}: {} ({} changed; {} test markets now).", markets.len(), v["changed"], v["total"]);
                    if let Some(n) = v["not_indexed"].as_array().filter(|a| !a.is_empty()) {
                        s.push_str(&format!("\nNot indexed by the gateway yet (marked all the same): {}", n.iter().filter_map(|x| x.as_str()).collect::<Vec<_>>().join(", ")));
                    }
                    s
                },
                v.clone(),
            );
        }
        Cmd::History { owner } => {
            let owner = match owner {
                Some(o) => parse_pubkey(&o).map_err(|e| anyhow!(e))?,
                None => c.signer().context("no wallet yet: run `predicant wallet new` (or pass --owner)")?.pubkey(),
            };
            let url = format!("{}/v1/history/{owner}", cli.gateway.trim_end_matches('/'));
            let v = gateway_json(c.http.get(&url), &url).await?;
            c.out(|| history_human(&v), v.clone());
        }
        Cmd::Info => {
            let slot = c.rpc.slot("confirmed").await?;
            c.out(
                || format!("program {}\nrpc {}\nslot {}", predicant_sdk::PROGRAM_ID, cli.rpc, slot),
                json!({"program_id": predicant_sdk::PROGRAM_ID.to_string(), "rpc": cli.rpc, "slot": slot}),
            );
        }
        Cmd::Markets { status: want, tag, limit } => {
            let ms = client::markets(&c.rpc).await?;
            let now = predicant_sdk::health::unix_now();
            let want_tag = tag.as_deref().map(|t| checked_tags(&[t.to_string()]).map(|v| v[0].clone())).transpose()?;
            // One query for every market's tags; none (an older program) reads as untagged.
            let all_tags = client::all_market_tags(&c.rpc).await.unwrap_or_default();
            let no_tags: Vec<String> = vec![];
            let tags_of = |k: &Pubkey| all_tags.get(k).unwrap_or(&no_tags);
            let rows: Vec<(Pubkey, Market)> = ms
                .into_iter()
                .filter(|(_, m)| want.as_deref().map(|w| predicant_sdk::market_status(m, now) == w).unwrap_or(true))
                .filter(|(k, _)| want_tag.as_ref().map(|t| tags_of(k).contains(t)).unwrap_or(true))
                .take(limit)
                .collect();
            // Warnings: the witness registry and SOL price once for the whole list (vault balances not read).
            let any_web = rows.iter().any(|(_, m)| matches!(m.rule, Rule::WebProof { .. }));
            let records = if any_web { Some(client::witnesses(&c.rpc).await?) } else { None };
            let price = if any_web { client::sol_price(&c.rpc).await } else { None };
            let mints: Vec<Pubkey> = rows.iter().map(|(_, m)| m.collateral_mint).collect();
            let freeze = client::mint_freeze_authorities(&c.rpc, &mints).await;
            let ctx = warnings::Context { witnesses: records.as_deref(), vault_balance: None, sol_price: price, collateral_freeze_authority: None };
            let ws: Vec<Vec<warnings::Warning>> = rows
                .iter()
                .map(|(_, m)| {
                    let ctx = warnings::Context { collateral_freeze_authority: freeze.get(&m.collateral_mint).copied(), ..ctx };
                    warnings::market_warnings(m, &ctx)
                })
                .collect();
            c.out(
                || {
                    if rows.is_empty() {
                        return match &want_tag {
                            Some(t) => format!("No markets tagged {t}."),
                            None => "No markets yet.".into(),
                        };
                    }
                    rows.iter()
                        .zip(&ws)
                        .map(|((k, m), w)| {
                            let counts = warning_counts(w);
                            let tags = tags_of(k);
                            format!(
                                "{:>5.1}%  {:<9} {}\n        {}{}{}",
                                predicant_sdk::price_yes(m) * 100.0,
                                if m.status == status::SETTLED { outcome_name(m.outcome) } else { predicant_sdk::market_status(m, now) },
                                render::market_title(m),
                                k,
                                if tags.is_empty() { String::new() } else { format!("  {}", tags_words(tags)) },
                                if counts.is_empty() { String::new() } else { format!("\n        warnings: {counts}") }
                            )
                        })
                        .collect::<Vec<_>>()
                        .join("\n")
                },
                json!({"markets": rows.iter().zip(&ws).map(|((k, m), w)| {
                    let mut v = market_json(k, m);
                    v["warnings"] = warnings::warnings_json(w);
                    v["tags"] = json!(tags_of(k));
                    v
                }).collect::<Vec<_>>()}),
            );
        }
        Cmd::Verify { market, preview } => {
            let key = parse_pubkey(&market).map_err(|e| anyhow!(e))?;
            let l = predicant_sdk::verify::load(&c.rpc, &key).await.map_err(|e| anyhow!("{e}"))?;
            let mut v = predicant_sdk::verify::report(&l, &predicant_sdk::verify::Untrusted::of(&l));
            if preview {
                c.progress("Asking the market's witnesses (or reading the Pyth price) for a preview…");
                v["preview"] = predicant_sdk::verify::preview(&c.rpc, &l.market, &c.witness_urls).await;
            }
            c.out(|| predicant_sdk::verify::human(&v), v.clone());
            if v["verified"] != true {
                std::process::exit(1);
            }
        }
        Cmd::Show { market } => {
            let (key, m) = c.load(&market).await?;
            let (slot, now) = c.clock().await?;
            let open = client::open_batch(&c.rpc, &key, &m, slot).await?;
            let ws = client::market_warnings(&c.rpc, &key, &m).await?;
            let tags = client::market_tags(&c.rpc, &key).await?;
            let mut v = market_json(&key, &m);
            v["warnings"] = warnings::warnings_json(&ws);
            v["tags"] = json!(tags);
            v["open_batch"] = open.as_ref().map(|b| json!({"id": b.id, "close_slot": b.close_slot, "orders": b.orders.len()})).unwrap_or(Value::Null);
            v["slot"] = json!(slot);
            c.out(
                || {
                    let mut s = format!(
                        "{}\nYES {:.1}%   status {}   outcome {}\n\n{} {}\n\nCloses {} ({}).",
                        render::market_title(&m),
                        predicant_sdk::price_yes(&m) * 100.0,
                        predicant_sdk::market_status(&m, predicant_sdk::health::unix_now()),
                        outcome_name(m.outcome),
                        render::market_rule_text(&m),
                        match render::schedule_text(&m) {
                            Some(t) => format!("{t} {}", render::invalid_text(&m)),
                            None => render::invalid_text(&m),
                        },
                        render::fmt_time(m.close_ts),
                        if now >= m.close_ts { "closed".to_string() } else { format!("in {} s", m.close_ts - now) }
                    );
                    s += &price_open_words(&m);
                    if let Some(t) = render::stake_cap_text(&m) {
                        s += &format!("\n{t}");
                    }
                    if !tags.is_empty() {
                        s += &format!("\nTags: {}", tags_words(&tags));
                    }
                    if let Some(b) = &open {
                        s += &format!("\nBatch {} is open with {} orders; it closes at slot {} (now {}).", b.id, b.orders.len(), b.close_slot, slot);
                    }
                    if m.has_observation {
                        s += &format!("\nObserved value {} published at {} by {}.", m.obs_value, render::fmt_time(m.obs_publish_time), m.obs_by);
                    }
                    if !ws.is_empty() {
                        s += &format!("\n\nWarnings ({}):\n{}", warning_counts(&ws), warning_lines(&ws));
                    }
                    s
                },
                v,
            );
        }
        Cmd::Create { kind, p } => {
            let r = create_market(&c, kind, p).await?;
            c.out(|| r.human.clone(), r.json.clone());
        }
        Cmd::Open { market } => {
            let kp = c.signer()?;
            let (key, m) = c.load(&market).await?;
            if m.opened {
                bail!("this market is already open");
            }
            if !matches!(m.rule, Rule::PythPrice { .. }) && m.creator != kp.pubkey() {
                bail!("only the market's creator can open it");
            }
            let done = if matches!(m.rule, Rule::PythPrice { .. }) {
                open_price_market(&c, &kp, &key).await?
            } else {
                vec![open_step(&c, &kp, &key, &m).await?]
            };
            let m = client::market(&c.rpc, &key).await?.ok_or_else(|| anyhow!("market not found"))?;
            c.out(
                || format!("Opened {}\n  {}{}\n{}", render::market_title(&m), key, price_open_words(&m), done.iter().map(|s| s.line.clone()).collect::<Vec<_>>().join("\n")),
                json!({"market": key.to_string(), "opened": m.opened, "steps": done.iter().map(|s| s.json.clone()).collect::<Vec<_>>(), "opening": price_open_json(&m)}),
            );
        }
        Cmd::Quote { market, side: sd, sell, shares, budget } => {
            let (key, m) = c.load(&market).await?;
            let (slot, _) = c.clock().await?;
            let open = client::open_batch(&c.rpc, &key, &m, slot).await?;
            let d = m.collateral_decimals;
            let q = match (shares, budget) {
                (Some(s), _) => quote::quote(&m, open.as_ref(), sd.code(), !sell, units(s, d), 300),
                // The placement fee comes out of the budget before sizing.
                (None, Some(b)) if !sell => quote::shares_for_budget(&m, open.as_ref(), sd.code(), budget_after_order_fee(units(b, d), &m)?, 300),
                _ => bail!("give --shares, or --budget for a buy"),
            }
            .ok_or_else(|| anyhow!("no fill possible at that size"))?;
            let mut v = serde_json::to_value(&q)?;
            v["order_fee"] = json!(m.order_fee);
            c.out(
                || format!("{} {:.4} shares: {:.4} + fee {:.4} + placement fee {:.4}  (avg {:.4}; YES after batch {:.1}%)", if sell { "sell" } else { "buy" }, display(q.shares, d), display(q.amount, d), display(q.fee, d), display(m.order_fee, d), q.avg_price, q.price_yes_after * 100.0),
                v,
            );
        }
        Cmd::Buy { market, side: sd, shares, budget, slippage_bps } => {
            let kp = c.signer()?;
            let (key, m) = c.load(&market).await?;
            let (slot, _) = c.clock().await?;
            let open = client::open_batch(&c.rpc, &key, &m, slot).await?;
            let d = m.collateral_decimals;
            let q = match (shares, budget) {
                (Some(s), _) => quote::quote(&m, open.as_ref(), sd.code(), true, units(s, d), slippage_bps),
                // The placement fee is charged on top of the limit, so it comes out of the budget first.
                (None, Some(b)) => quote::shares_for_budget(&m, open.as_ref(), sd.code(), budget_after_order_fee(units(b, d), &m)?, slippage_bps),
                _ => bail!("give --shares or --budget"),
            }
            .ok_or_else(|| anyhow!("no fill possible at that size"))?;
            let k = MarketKeys::from_market(key, &m);
            let batch_id = client::batch_for_new_order(&m, slot);
            let s = c.send(vec![ix::place_order(&k, &kp.pubkey(), batch_id, sd.code(), true, q.shares, q.suggested_limit)], &kp, &[]).await?;
            let max_spend = q.suggested_limit.saturating_add(m.order_fee);
            c.out(
                || format!(
                    "Order in batch {batch_id}: buy {:.4} {} for at most {:.4}, plus a non-refundable placement fee of {:.4} (at most {:.4} in all). It fills at the batch price when a keeper clears it.\n{}",
                    display(q.shares, d), if sd.code() == side::YES { "YES" } else { "NO" }, display(q.suggested_limit, d), display(m.order_fee, d), display(max_spend, d), sent_line(&s)
                ),
                json!({"batch_id": batch_id, "shares": q.shares, "limit": q.suggested_limit, "order_fee": m.order_fee, "max_spend": max_spend, "quote": q, "tx": sent_json(&s)}),
            );
        }
        Cmd::Sell { market, side: sd, shares, slippage_bps } => {
            let kp = c.signer()?;
            let (key, m) = c.load(&market).await?;
            let (slot, _) = c.clock().await?;
            let open = client::open_batch(&c.rpc, &key, &m, slot).await?;
            let d = m.collateral_decimals;
            let q = quote::quote(&m, open.as_ref(), sd.code(), false, units(shares, d), slippage_bps).ok_or_else(|| anyhow!("no fill possible"))?;
            let k = MarketKeys::from_market(key, &m);
            let batch_id = client::batch_for_new_order(&m, slot);
            let mut ixs = vec![];
            if m.order_fee > 0 {
                // The placement fee is paid from the seller's collateral account.
                ixs.push(ix::create_ata_idempotent(&kp.pubkey(), &kp.pubkey(), &k.collateral_mint, &k.collateral_program));
            }
            ixs.push(ix::place_order(&k, &kp.pubkey(), batch_id, sd.code(), false, q.shares, q.suggested_limit));
            let s = c.send(ixs, &kp, &[]).await?;
            c.out(
                || format!(
                    "Order in batch {batch_id}: sell {:.4} for at least {:.4}, paying a non-refundable placement fee of {:.4} now.\n{}",
                    display(q.shares, d), display(q.suggested_limit, d), display(m.order_fee, d), sent_line(&s)
                ),
                json!({"batch_id": batch_id, "order_fee": m.order_fee, "quote": q, "tx": sent_json(&s)}),
            );
        }
        Cmd::Claim { market } => {
            let kp = c.signer()?;
            let (key, m) = c.load(&market).await?;
            let k = MarketKeys::from_market(key, &m);
            let mut done = vec![];
            for (_, b) in client::batches(&c.rpc, &key).await? {
                for (i, o) in b.orders.iter().enumerate() {
                    if o.owner == kp.pubkey() && (o.state == order_state::FILLED || o.state == order_state::EXCLUDED) {
                        let s = c.send(vec![ix::claim_order(&k, &kp.pubkey(), b.id, i as u8, &o.owner, o.side)], &kp, &[]).await?;
                        done.push(json!({"batch": b.id, "index": i, "tx": sent_json(&s)}));
                    }
                }
            }
            c.out(|| format!("Delivered {} orders.", done.len()), json!({"claimed": done}));
        }
        Cmd::Sets { market, action, amount } => {
            let kp = c.signer()?;
            let (key, m) = c.load(&market).await?;
            let k = MarketKeys::from_market(key, &m);
            let mint = matches!(action, SetsAction::Mint);
            let s = c.send(vec![ix::sets(&k, &kp.pubkey(), units(amount, m.collateral_decimals), mint)], &kp, &[]).await?;
            c.out(|| format!("{} {amount} sets.\n{}", if mint { "Minted" } else { "Redeemed" }, sent_line(&s)), json!({"tx": sent_json(&s)}));
        }
        Cmd::Observe { market, from_hermes, from_chain, update_file, .. } if from_hermes || from_chain || update_file.is_some() => {
            let kp = c.signer()?;
            let (key, m) = c.load(&market).await?;
            let Rule::PythPrice { feed_id, .. } = m.rule.clone() else { bail!("--from-hermes and --from-chain are for price markets") };
            let source = if from_chain { "the chain's history" } else { "Hermes" };
            let history = predicant_sdk::pyth_history::ChainHistory::default();
            let rd = client::price_readings(&c.rpc, &key).await?;
            let (slot, now) = c.clock().await?;
            // Each moment to post, with update data for it.
            let mut todo: Vec<(Option<u8>, predicant_sdk::pyth_post::AccumulatorUpdate)> = vec![];
            let mut skipped = vec![];
            if let Some(p) = &update_file {
                todo.push((None, read_update_file(p)?));
            } else {
                let live = match client::pyth_account_for(&m.rule) {
                    Some(a) => c.rpc.account(&a).await?.and_then(|a| predicant::pyth::parse_price_update(&a.data).ok()),
                    None => None,
                };
                let need = predicant_sdk::readings::from_history(&m, rd.as_ref(), live.map(|r| (r.publish_time, r.prev_publish_time)), now, slot, None);
                if need.is_empty() {
                    bail!("no reading needs the feed's history now: each is final, not due yet, or the live feed account can still post it (`predicant observe {key}`)");
                }
                for (i, at) in need {
                    c.progress(&format!("Asking {source} for the first update at or after {at} (reading {i}) ..."));
                    // One reading that can't be had doesn't stop the others.
                    let got = if from_chain {
                        chain_update(&c, &history, &m, at, now).await.map(|f| {
                            c.progress(&format!(
                                "Rebuilt the update published at {} ({}) from transaction {} in {} RPC calls.",
                                f.message.publish_time,
                                if f.canonical { "the first at or after the reading time" } else { "not the first: its previous update was after the reading time" },
                                f.signature,
                                f.calls
                            ));
                            f.update
                        })
                    } else {
                        hermes_fetch(&c, &feed_id, at).await
                    };
                    match got {
                        Ok(u) => todo.push((Some(i), u)),
                        Err(e) => {
                            c.progress(&format!("{source}: {e:#}"));
                            skipped.push(json!({"reading": i, "why": format!("{e:#}")}));
                        }
                    }
                }
                if todo.is_empty() {
                    bail!("{source} supplied none of the readings: {}", skipped.iter().filter_map(|s| s["why"].as_str()).collect::<Vec<_>>().join("; "));
                }
            }
            let open = predicant_sdk::pyth_post::OpenAccounts::default();
            let mut posted = vec![];
            let mut filled: Vec<u8> = vec![];
            let mut rd = rd;
            for (reading, update) in todo {
                if reading.is_some_and(|i| filled.contains(&i)) {
                    continue;
                }
                match post_history_reading(&c, &kp, &key, &m, rd.as_ref(), now, slot, &update, &open).await? {
                    HistoryPost::Posted { slots, posted: p } => {
                        c.progress(&format!("Posted the update published at {} as reading {:?}.", p.reading.publish_time, slots));
                        filled.extend(&slots);
                        posted.push(json!({
                            "readings": slots,
                            "price": p.reading.price.to_string(),
                            "expo": p.reading.expo,
                            "publish_time": p.reading.publish_time,
                            "prev_publish_time": p.reading.prev_publish_time,
                            "price_update": p.price_update.to_string(),
                            "closed": !p.kept,
                            "signatures": p.signatures,
                        }));
                        rd = client::price_readings(&c.rpc, &key).await?;
                    }
                    HistoryPost::NotPostable(msg) => skipped.push(json!({"reading": reading, "publish_time": msg.publish_time, "prev_publish_time": msg.prev_publish_time, "why": "it can't be posted now (outside the window, not earlier than what's posted, or its confidence band is too wide)"})),
                }
            }
            if posted.is_empty() {
                bail!("nothing posted: the update{} can't be posted now (outside the reading window, not earlier than the reading already posted, or too wide a confidence band)", if skipped.len() == 1 { "" } else { "s" });
            }
            c.out(
                || {
                    posted
                        .iter()
                        .map(|p| format!("Reading {} posted from the update published at {}; its accounts are closed.", p["readings"], p["publish_time"]))
                        .collect::<Vec<_>>()
                        .join("\n")
                },
                json!({"market": key.to_string(), "source": if update_file.is_some() { "file" } else if from_chain { "chain" } else { "hermes" }, "posted": posted, "skipped": skipped}),
            );
        }
        Cmd::Observe { market, price_update, .. } => {
            let kp = c.signer()?;
            let (key, m) = c.load(&market).await?;
            let target = match (&m.rule, price_update) {
                (Rule::PythPrice { .. }, Some(p)) => parse_pubkey(&p).map_err(|e| anyhow!(e))?,
                (Rule::PythPrice { .. }, None) => client::pyth_account_for(&m.rule).ok_or_else(|| anyhow!("no known account for this feed; pass --price-update"))?,
                (Rule::TokenSupply { mint, .. }, _) => *mint,
                (Rule::TokenBalance { account, .. }, _) => *account,
                (Rule::Question { .. }, _) => bail!("question markets are retired; they settle INVALID after close"),
                (Rule::WebProof { .. }, _) => bail!("web-proof markets settle from witness evidence, not a reading"),
            };
            let ixs = if matches!(m.rule, Rule::PythPrice { .. }) {
                let ixs = client::price_observe_ixs(&c.rpc, &key, &m, &kp.pubkey(), &target).await?;
                if ixs.is_empty() {
                    bail!("this Pyth update can't be posted now: readings are taken at close, +30 s and +60 s, each the first update at or after its time, and an earlier one only replaces a later one while its challenge window is open");
                }
                ixs
            } else {
                vec![ix::observe_account(&key, &kp.pubkey(), &target)]
            };
            let s = c.send(ixs, &kp, &[]).await?;
            c.out(|| format!("Reading posted.\n{}", sent_line(&s)), json!({"tx": sent_json(&s)}));
        }
        Cmd::Settle { market } => {
            let kp = c.signer()?;
            let (key, m) = c.load(&market).await?;
            let k = MarketKeys::from_market(key, &m);
            let me = kp.pubkey();
            let ixs = if matches!(m.rule, Rule::WebProof { .. }) && m.has_observation {
                let rec = c.rpc.account(&pda::web_proof(&key)).await?.and_then(|a| predicant_sdk::decode_web_proof(&a.data));
                let rec = rec.ok_or_else(|| anyhow!("web evidence record not found"))?;
                // Pubkey::default(): the bounty goes to whoever settles (too few sources in time).
                let owner = predicant::instructions::web::web_settlement(&rec).bounty_owner;
                let owner = if owner == Pubkey::default() { me } else { owner };
                vec![ix::create_ata_idempotent(&me, &owner, &k.collateral_mint, &k.collateral_program), ix::settle_web(&k, &me, &owner)]
            } else if matches!(m.rule, Rule::PythPrice { .. }) {
                client::price_settle_ixs(&c.rpc, &k, &m, &me)
                    .await?
                    .ok_or_else(|| anyhow!("not yet: a price market settles once all three readings (close, +30 s, +60 s) are posted and final, or INVALID if one is still missing {} after its window", predicant_sdk::render::duration_words(predicant::instructions::resolve::INVALID_GRACE_SECS)))?
            } else {
                let owner = if m.has_observation { m.obs_by } else { me };
                vec![ix::create_ata_idempotent(&me, &owner, &k.collateral_mint, &k.collateral_program), ix::settle(&k, &me, &owner)]
            };
            let s = c.send(ixs, &kp, &[]).await?;
            let m = client::market(&c.rpc, &key).await?.unwrap();
            c.out(|| format!("Settled: {}.\n{}", outcome_name(m.outcome).to_uppercase(), sent_line(&s)), json!({"outcome": outcome_name(m.outcome), "tx": sent_json(&s)}));
        }
        Cmd::Tag { market, tags } => {
            let tags = checked_tags(&tags)?;
            let kp = c.signer()?;
            let (key, m) = c.load(&market).await?;
            if m.creator != kp.pubkey() {
                bail!("only the market's creator can tag it");
            }
            let existing = client::market_tags(&c.rpc, &key).await?;
            if !existing.is_empty() {
                bail!("this market is already tagged {} (tags are fixed once set)", tags_words(&existing));
            }
            if !client::tags_supported(&c.rpc).await? {
                bail!("the deployed program doesn't take tags yet");
            }
            let s = c.send(vec![ix::tag_market(&kp.pubkey(), &kp.pubkey(), &key, &tags)], &kp, &[]).await?;
            c.out(
                || format!("Tagged {} {}.\n{}", render::market_title(&m), tags_words(&tags), sent_line(&s)),
                json!({"market": key.to_string(), "tags": tags, "tx": sent_json(&s)}),
            );
        }
        Cmd::Redeem { market } => {
            let kp = c.signer()?;
            let (key, m) = c.load(&market).await?;
            let k = MarketKeys::from_market(key, &m);
            let yes = client::token_balance(&c.rpc, &pda::outcome_ata(&kp.pubkey(), &m.yes_mint)).await?;
            let no = client::token_balance(&c.rpc, &pda::outcome_ata(&kp.pubkey(), &m.no_mint)).await?;
            if yes == 0 && no == 0 {
                bail!("nothing to redeem");
            }
            let s = c.send(vec![ix::create_ata_idempotent(&kp.pubkey(), &kp.pubkey(), &k.collateral_mint, &k.collateral_program), ix::redeem(&k, &kp.pubkey(), yes, no)], &kp, &[]).await?;
            c.out(|| format!("Redeemed {} YES and {} NO.\n{}", display(yes, m.collateral_decimals), display(no, m.collateral_decimals), sent_line(&s)), json!({"yes": yes, "no": no, "tx": sent_json(&s)}));
        }
        Cmd::Withdraw { market } => {
            let kp = c.signer()?;
            let (key, m) = c.load(&market).await?;
            if m.creator != kp.pubkey() {
                bail!("only the market's creator can withdraw");
            }
            let s = c.send(vec![ix::creator_withdraw(&MarketKeys::from_market(key, &m))], &kp, &[]).await?;
            c.out(|| format!("Withdrawn.\n{}", sent_line(&s)), json!({"tx": sent_json(&s)}));
        }
        Cmd::Witness { action } => witness_cmd(&c, action).await?,
        Cmd::Prove { market, dry_run } => {
            let (key, m) = c.load(&market).await?;
            let Rule::WebProof { sources, sources_needed, .. } = &m.rule else { bail!("not a web-proof market") };
            let rec = c.rpc.account(&pda::web_proof(&key)).await?.and_then(|a| predicant_sdk::decode_web_proof(&a.data));
            let (_, now) = c.clock().await?;
            let mut posted = vec![];
            let mut lines = vec![];
            let mut claim_so_far = rec.as_ref().map(|r| r.claim);
            let mut have = rec.as_ref().map(|r| r.evidence.len()).unwrap_or(0);
            for (i, src) in sources.iter().enumerate() {
                if have >= *sources_needed as usize || rec.as_ref().is_some_and(|r| r.complete || r.challenged || r.evidence.iter().any(|e| e.source as usize == i)) {
                    continue;
                }
                let g = attest::gather(&c.rpc, &m, i as u8, &c.witness_urls).await.map_err(|e| anyhow!("{e}"))?;
                // The chain's time after asking: before-deadline readings must be
                // posted within seconds of their fetch.
                let (_, now) = c.clock().await?;
                let summary = attest_summary(&g);
                lines.push(format!("source {} ({}):\n{}", i + 1, render::host_of(&src.url), summary.0));
                let Some((claim, sightings, signers)) = attest::evidence(&m, i as u8, &g, now) else { continue };
                if claim_so_far.is_some_and(|c0| c0 != claim) {
                    lines.push(format!("source {} shows the opposite of the claim already posted: a challenge (predicant challenge) would void the market", i + 1));
                    continue;
                }
                if dry_run {
                    lines.push(format!("  could post {} evidence from source {}", if claim == web_result::HOLDS { "YES" } else { "NO" }, i + 1));
                    claim_so_far = Some(claim);
                    have += 1;
                    continue;
                }
                let kp = c.signer()?;
                let k = MarketKeys::from_market(key, &m);
                let s = c.send(vec![ix::observe_web(&k, &src.url, i as u8, &kp.pubkey(), claim, sightings, &signers)], &kp, &[]).await?;
                lines.push(format!("  posted {} evidence from source {}\n{}", if claim == web_result::HOLDS { "YES" } else { "NO" }, i + 1, sent_line(&s)));
                posted.push(json!({"source": i, "claim": if claim == web_result::HOLDS { "yes" } else { "no" }, "tx": sent_json(&s)}));
                claim_so_far = Some(claim);
                have += 1;
            }
            let complete = have >= *sources_needed as usize;
            c.out(
                || format!("{}\n{} of {} needed sources {}.", lines.join("\n"), have, sources_needed, if complete { "have shown the claim" } else { "so far" }),
                json!({"posted": posted, "sources_shown": have, "sources_needed": sources_needed, "complete": complete}),
            );
            if posted.is_empty() && !dry_run && have == 0 {
                bail!("nothing to post");
            }
        }
        Cmd::Challenge { market } => {
            let kp = c.signer()?;
            let (key, m) = c.load(&market).await?;
            let rec = c.rpc.account(&pda::web_proof(&key)).await?.and_then(|a| predicant_sdk::decode_web_proof(&a.data))
                .ok_or_else(|| anyhow!("no evidence posted on this market"))?;
            let Rule::WebProof { sources, .. } = &m.rule else { bail!("not a web-proof market") };
            let mut answers = vec![];
            let mut sent = None;
            for (i, src) in sources.iter().enumerate() {
                let g = attest::gather(&c.rpc, &m, i as u8, &c.witness_urls).await.map_err(|e| anyhow!("{e}"))?;
                answers.push(format!("source {} ({}):\n{}", i + 1, render::host_of(&src.url), attest_summary(&g).0));
                if let Some((sightings, signers)) = attest::challenge(&m, &rec, i as u8, &g) {
                    sent = Some(c.send(vec![ix::contradict_web(&MarketKeys::from_market(key, &m), &src.url, i as u8, &kp.pubkey(), sightings, &signers)], &kp, &[]).await?);
                    break;
                }
            }
            let Some(s) = sent else {
                bail!("{}\nnot enough witnesses saw the opposite on any listed source when it counts (a before-deadline YES can't be challenged)", answers.join("\n"));
            };
            c.out(|| format!("Challenge posted: the market will settle INVALID.\n{}", sent_line(&s)), json!({"tx": sent_json(&s)}));
        }
        Cmd::PayWitnesses { market } => {
            let kp = c.signer()?;
            let (key, m) = c.load(&market).await?;
            let gs = attest::gather_all(&c.rpc, &m, &c.witness_urls).await.map_err(|e| anyhow!("{e}"))?;
            let (_, now) = c.clock().await?;
            let paid = pay_witnesses(&c, &kp, &key, &m, &gs, None, None, now).await?;
            c.out(|| format!("Paid {paid} witness(es)."), json!({"paid": paid}));
        }
        Cmd::Positions { owner } => {
            let owner = match owner {
                Some(o) => parse_pubkey(&o).map_err(|e| anyhow!(e))?,
                None => c.signer()?.pubkey(),
            };
            let mut rows = vec![];
            for (key, m) in client::markets(&c.rpc).await? {
                let yes = client::token_balance(&c.rpc, &pda::outcome_ata(&owner, &m.yes_mint)).await?;
                let no = client::token_balance(&c.rpc, &pda::outcome_ata(&owner, &m.no_mint)).await?;
                if yes > 0 || no > 0 {
                    rows.push((key, m, yes, no));
                }
            }
            c.out(
                || if rows.is_empty() { "No positions.".into() } else { rows.iter().map(|(k, m, y, n)| format!("{:>10.4} YES {:>10.4} NO  {} {}\n   {}", display(*y, m.collateral_decimals), display(*n, m.collateral_decimals), status_name(m.status), render::market_title(m), k)).collect::<Vec<_>>().join("\n") },
                json!({"owner": owner.to_string(), "positions": rows.iter().map(|(k, m, y, n)| json!({"market": k.to_string(), "title": render::market_title(m), "yes": y, "no": n, "status": status_name(m.status), "outcome": outcome_name(m.outcome)})).collect::<Vec<_>>()}),
            );
        }
        Cmd::Feeds { action: Some(FeedsAction::Post { feed, at, update_file, from_chain, within }) } => {
            let kp = c.signer()?;
            let f = feeds::by_symbol(&feed).ok_or_else(|| anyhow!("no known feed called {feed}"))?;
            let mut rebuilt: Option<predicant_sdk::pyth_history::Found> = None;
            let mut moment = None;
            let update = match (&update_file, &at) {
                (Some(p), _) => read_update_file(p)?,
                (None, Some(at)) => {
                    let (_, now) = c.clock().await?;
                    let t = match at.strip_prefix('-') {
                        Some(rel) => now - parse_time(&format!("+{rel}"), 0)?,
                        None => parse_time(at, now)?,
                    };
                    moment = Some(t);
                    if from_chain {
                        c.progress(&format!("Rebuilding the first update at or after {t} from the chain's history ..."));
                        let h = predicant_sdk::pyth_history::ChainHistory::default();
                        let found = h
                            .update_at(&c.rpc, &f.account(), &f.id(), t, t + within.max(0), now, predicant_sdk::pyth_history::MAX_CALLS)
                            .await
                            .map_err(|e| anyhow!("{} ({} RPC calls)", e.reason, e.calls))?;
                        let u = found.update.clone();
                        rebuilt = Some(found);
                        u
                    } else {
                        hermes_fetch(&c, &f.id(), t).await?
                    }
                }
                (None, None) => bail!("give --at or --update-file"),
            };
            c.progress("Posting the update (encoded VAA, verify, post) ...");
            let open = predicant_sdk::pyth_post::OpenAccounts::default();
            let p = predicant_sdk::pyth_post::post(&c.rpc, &kp, &update, &f.id(), &|_| vec![], true, &open).await.map_err(|e| anyhow!(e))?;
            // Read it back the way the program will.
            let a = c.rpc.account(&p.price_update).await?.ok_or_else(|| anyhow!("the price update account isn't there"))?;
            let owner_ok = a.owner == predicant_sdk::PYTH_RECEIVER;
            let r = predicant::pyth::parse_price_update(&a.data).map_err(|e| anyhow!("the posted account doesn't read as fully verified: {e:?}"))?;
            c.out(
                || {
                    format!(
                        "Posted {} at {} (published {}, previous update {}), fully verified.\naccount   {}\nrent      {:.6} SOL (close it with `predicant feeds close {}`)",
                        f.symbol,
                        render::fmt_scaled(r.price as i128, r.expo),
                        r.publish_time,
                        r.prev_publish_time,
                        p.price_update,
                        a.lamports as f64 / 1e9,
                        p.price_update
                    )
                },
                json!({
                    "feed": f.symbol,
                    "account": p.price_update.to_string(),
                    "owner_is_receiver": owner_ok,
                    "verification": "full",
                    "price": r.price.to_string(),
                    "conf": r.conf.to_string(),
                    "expo": r.expo,
                    "publish_time": r.publish_time,
                    "prev_publish_time": r.prev_publish_time,
                    "rent_lamports": a.lamports,
                    "encoded_vaa": p.encoded_vaa.to_string(),
                    "signatures": p.signatures,
                    "moment": moment,
                    "source": if update_file.is_some() { "file" } else if from_chain { "chain" } else { "hermes" },
                    "canonical": moment.map(|t| r.prev_publish_time < t),
                    "rebuilt_from": rebuilt.as_ref().map(|f| json!({"transaction": f.signature, "rpc_calls": f.calls})),
                }),
            );
        }
        Cmd::Feeds { action: Some(FeedsAction::Close { account }) } => {
            let kp = c.signer()?;
            let key = parse_pubkey(&account).map_err(|e| anyhow!(e))?;
            let a = c.rpc.account(&key).await?.ok_or_else(|| anyhow!("no account at {key}"))?;
            if a.owner != predicant_sdk::PYTH_RECEIVER {
                bail!("{key} isn't a Pyth price update account");
            }
            let before = c.rpc.balance(&kp.pubkey()).await?;
            let s = c.send(vec![predicant_sdk::pyth_post::reclaim_rent(&kp.pubkey(), &key)], &kp, &[]).await?;
            let after = c.rpc.balance(&kp.pubkey()).await?;
            let gone = c.rpc.account(&key).await?.is_none();
            c.out(
                || format!("Closed {key}: {:.6} SOL back (after the fee).\n{}", (after as f64 - before as f64) / 1e9, sent_line(&s)),
                json!({"account": key.to_string(), "closed": gone, "rent_lamports": a.lamports, "balance_change_lamports": after as i64 - before as i64, "tx": sent_json(&s)}),
            );
        }
        Cmd::Feeds { action: None } => {
            let mut rows = vec![];
            for f in feeds::FEEDS {
                if let Some(a) = c.rpc.account(&f.account()).await? {
                    if let Ok(r) = predicant::pyth::parse_price_update(&a.data) {
                        rows.push(json!({"symbol": f.symbol, "account": f.account, "price": render::fmt_scaled(r.price as i128, r.expo), "publish_time": r.publish_time}));
                    }
                }
            }
            c.out(|| rows.iter().map(|r| format!("{} {} (published {})", r["symbol"].as_str().unwrap(), r["price"].as_str().unwrap(), r["publish_time"])).collect::<Vec<_>>().join("\n"), json!({"feeds": rows}));
        }
        Cmd::Keeper { interval_ms, idle_ms, once, mut sponsors, sponsors_file, max_sol_per_pass, max_sol_per_hour, max_rent_sol_per_hour, web_deadline_secs } => {
            if let Some(path) = &sponsors_file {
                let text = std::fs::read_to_string(path).map_err(|e| anyhow!("--sponsors-file {}: {e}", path.display()))?;
                let before = sponsors.len();
                sponsors.extend(text.lines().map(|l| l.split('#').next().unwrap_or("").trim()).filter(|l| !l.is_empty()).map(String::from));
                eprintln!("keeper: {} sponsored creators from {}", sponsors.len() - before, path.display());
            }
            let kp = c.signer()?;
            eprintln!("keeper {} watching program {}", kp.pubkey(), predicant_sdk::PROGRAM_ID);
            let lamports = |sol: f64| (sol * 1e9).round() as u64;
            let state = KeeperState {
                sponsors: bots::Allowlist::new(kp.pubkey(), &sponsors).map_err(|e| anyhow!("--sponsor: {e}"))?,
                budget: std::sync::Mutex::new(bots::SolBudget::new(lamports(max_sol_per_pass), lamports(max_sol_per_hour), lamports(max_rent_sol_per_hour))),
                memo: Default::default(),
                backoff: Default::default(),
                noted_budget: Default::default(),
                sent: Default::default(),
                web_deadline: Duration::from_secs(web_deadline_secs.max(1)),
                witnesses_seen: Default::default(),
                refusals: Default::default(),
                readings: Default::default(),
                hermes: Default::default(),
                pyth_open: Default::default(),
                history: Default::default(),
                history_backoff: Default::default(),
                done: Default::default(),
                in_flight: tokio::sync::Semaphore::new(bots::BATCH_CONCURRENCY),
                batch_lane: Default::default(),
                slow_lane: Default::default(),
            };
            let _ = KEEPER_STARTED.set(std::time::Instant::now());
            predicant_sdk::health::spawn_writer("keeper", Some(kp.pubkey().to_string()));
            // First status check after 800 ms, then every 400 (not every 40), and a
            // blockhash reused for 15 s: about 3 calls a transaction instead of 9.
            predicant_sdk::tx::set_economy(800, 400, 15);
            let gateway = cli.gateway.clone();
            let (c, kp, state) = (&c, &kp, &state);
            let view_failed = |e: &anyhow::Error| {
                eprintln!("keeper pass failed: {e:#}");
                predicant_sdk::health::pass_failed(&predicant_sdk::ops::scrub(&format!("{e:#}")));
                botops::pass_failed(e);
            };
            if once {
                // One pass of each lane, the slow one after the batch lane.
                match keeper_view(c, 1).await {
                    Ok(v) => {
                        keeper_batches(c, kp, state, &v).await;
                        predicant_sdk::health::pass_ok();
                        botops::pass_ok();
                        keeper_slow(c, kp, state, &v).await;
                    }
                    Err(e) => view_failed(&e),
                }
                return Ok(());
            }
            // The newest scan: the batch lane takes one each pass, the slow lane works
            // from the newest when it is ready for another pass.
            let latest: std::sync::Mutex<Option<std::sync::Arc<KeeperView>>> = Default::default();
            let latest = &latest;
            let batch_lane = async {
                let mut seq = 0u64;
                let mut summary_at = std::time::Instant::now();
                loop {
                    // What the gateway saw before this pass: a change after it means new work.
                    let seen = if idle_ms > interval_ms { gateway_version(c, &gateway).await } else { None };
                    seq += 1;
                    let busy = match keeper_view(c, seq).await {
                        Ok(v) => {
                            let v = std::sync::Arc::new(v);
                            *locked(latest) = Some(v.clone());
                            let busy = keeper_batches(c, kp, state, &v).await;
                            predicant_sdk::health::pass_ok();
                            botops::pass_ok();
                            busy
                        }
                        Err(e) => {
                            view_failed(&e);
                            true
                        }
                    };
                    if summary_at.elapsed() >= Duration::from_secs(60) {
                        eprintln!("{}", lane_summary(state));
                        summary_at = std::time::Instant::now();
                    }
                    let fast = Duration::from_millis(interval_ms);
                    // Fast while work is near, or when the gateway can't say what changed
                    // (then every pass is a full one, as without a gateway).
                    if busy || seen.is_none() {
                        tokio::time::sleep(fast).await;
                        continue;
                    }
                    // Nothing due: look at the gateway's fingerprint each second (no RPC
                    // calls) and work as soon as anything on chain changes, or after idle_ms.
                    let idle_start = std::time::Instant::now();
                    tokio::time::sleep(fast.min(Duration::from_secs(1))).await;
                    while idle_start.elapsed() < Duration::from_millis(idle_ms) {
                        match gateway_version(c, &gateway).await {
                            Some(v) if Some(&v) == seen.as_ref() => tokio::time::sleep(Duration::from_secs(1)).await,
                            Some(_) => break,
                            None => {
                                tokio::time::sleep(fast.saturating_sub(idle_start.elapsed())).await;
                                break;
                            }
                        }
                    }
                }
            };
            let slow_lane = async {
                let mut used = 0u64;
                loop {
                    let v = locked(latest).clone();
                    match v {
                        Some(v) if v.seq != used => {
                            used = v.seq;
                            keeper_slow(c, kp, state, &v).await;
                        }
                        _ => tokio::time::sleep(Duration::from_millis(250)).await,
                    }
                }
            };
            // Both lanes in this task: neither waits for the other.
            futures::future::join(batch_lane, slow_lane).await;
        }
        Cmd::Mm { vol, edge, max_spend, interval_ms, creators, max_order_fee, max_fee_bps, max_price_age_secs, max_exposure, once } => {
            let kp = c.signer()?;
            let guards = bots::MmGuards {
                allow: bots::Allowlist::new(kp.pubkey(), &creators).map_err(|e| anyhow!("--creator: {e}"))?,
                collateral: parse_pubkey(c.collateral.as_deref().unwrap_or(PUSDC_MINT)).map_err(|e| anyhow!(e))?,
                max_order_fee,
                max_fee_bps,
                max_price_age: max_price_age_secs,
                max_exposure,
            };
            eprintln!("market maker {} (vol {vol}, edge {edge})", kp.pubkey());
            predicant_sdk::health::spawn_writer("market-maker", Some(kp.pubkey().to_string()));
            // First status check after 800 ms, then every 400 (not every 40), and a
            // blockhash reused for 15 s: about 3 calls a transaction instead of 9.
            predicant_sdk::tx::set_economy(800, 400, 15);
            loop {
                match mm_pass(&c, &kp, vol, edge, max_spend, &guards).await {
                    Ok(()) => {
                        predicant_sdk::health::pass_ok();
                        botops::pass_ok();
                    }
                    Err(e) => {
                        eprintln!("mm pass failed: {e:#}");
                        predicant_sdk::health::pass_failed(&predicant_sdk::ops::scrub(&format!("{e:#}")));
                        botops::pass_failed(&e);
                    }
                }
                if once {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(interval_ms)).await;
            }
        }
        Cmd::SeedPrices(a) => seeder::run(&c, a).await?,
        Cmd::Faucet { action } => {
            let kp = c.signer()?;
            match action {
                FaucetAction::Init => {
                    let mint = Keypair::new();
                    let lamports = c.rpc.rent_exempt_minimum(82).await?;
                    let mut data = vec![20u8, 6];
                    data.extend_from_slice(kp.pubkey().as_ref());
                    data.push(0);
                    let ixs = vec![
                        system_create_account(&kp.pubkey(), &mint.pubkey(), lamports, 82, &TOKEN_PROGRAM),
                        Instruction { program_id: TOKEN_PROGRAM, accounts: vec![anchor_lang::prelude::AccountMeta::new(mint.pubkey(), false)], data },
                    ];
                    let s = c.send(ixs, &kp, &[&mint]).await?;
                    c.out(|| format!("Test-dollar mint: {}\n{}", mint.pubkey(), sent_line(&s)), json!({"mint": mint.pubkey().to_string(), "tx": sent_json(&s)}));
                }
                FaucetAction::Mint { to, amount } => {
                    let mint = parse_pubkey(c.collateral.as_deref().ok_or_else(|| anyhow!("set --collateral"))?).map_err(|e| anyhow!(e))?;
                    let to = parse_pubkey(&to).map_err(|e| anyhow!(e))?;
                    let s = c.send(faucet_ixs(&kp.pubkey(), &mint, &to, units(amount, 6)), &kp, &[]).await?;
                    c.out(|| format!("Sent {amount} test dollars to {to}.\n{}", sent_line(&s)), json!({"tx": sent_json(&s)}));
                }
                FaucetAction::Claim { .. } => unreachable!("handled above"),
            }
        }
    }
    Ok(())
}

/// What `create` made: the market, its summary for people and its JSON.
struct Created {
    market: Pubkey,
    human: String,
    json: Value,
}

/// `predicant create`: every step of making a market (all four for a price
/// market: create, volume check, opening price, open). The price-market
/// seeder creates its markets through here too.
async fn create_market(c: &Ctx, kind: CreateKind, p: CreateParams) -> Result<Created> {
    let tags = if p.tags.is_empty() { vec![] } else { checked_tags(&p.tags)? };
    let kp = c.signer()?;
    let (_, now) = c.clock().await?;
    let close_ts = parse_time(&p.at, now)?;
    let trading_end_ts = p.trading_end.as_deref().map(|s| parse_trading_end(s, now, close_ts)).transpose()?;
    let collateral = parse_pubkey(c.collateral.as_deref().ok_or_else(|| anyhow!("set --collateral (devnet test USDC mint)"))?)
        .map_err(|e| anyhow!(e))?;
    let cmint = c.rpc.account(&collateral).await?.ok_or_else(|| anyhow!("collateral mint not found"))?;
    let decimals = cmint.data[44];
    let max_vault = 0;
    let rule = match kind {
        CreateKind::Price { feed, mint, above, below, move_up, move_down, range, witnesses, threshold, max_conf_bps, max_delay_secs } => {
            let f = feeds::by_symbol(&feed).ok_or_else(|| anyhow!("unknown feed {feed} (known: SOL/USD, BTC/USD, ETH/USD)"))?;
            let mint = match mint {
                Some(m) => parse_pubkey(&m).map_err(|e| anyhow!(e))?,
                None => f.mint(),
            };
            let test = price_test_arg(f.expo, above, below, move_up, move_down, range)?;
            let witnesses = parse_witnesses(&witnesses)?;
            let threshold = match threshold {
                Some(k) => k,
                None => default_threshold(witnesses.len()).ok_or_else(|| anyhow!("list 1 to 5 witnesses"))?,
            };
            check_panel(&witnesses, threshold)?;
            // The program refuses less than a 90 s reading window (BadRule): say so before signing.
            if let Some(why) = predicant_sdk::price_limits_problem(max_conf_bps, max_delay_secs) {
                bail!("--{}", why.replacen("max_conf_bps", "max-conf-bps", 1).replacen("max_delay_secs", "max-delay-secs", 1));
            }
            Rule::PythPrice { feed_id: f.id(), expo: f.expo, mint, test, max_conf_bps, max_delay_secs, witnesses, threshold }
        }
        CreateKind::Web {
            url, witnesses, threshold, max_age_secs, grace_secs, observe_after, mode, text, marker, guard_pointer, guard_equals,
            raw, ignore_case, pointer, find_array, find_key, find_value, field, equals, cmp, number, allow_string,
            extra_sources, sources_needed,
        } => {
            let witnesses = witnesses
                .iter()
                .map(|w| predicant_sdk::witness::parse_address(w).map_err(|e| anyhow!("bad witness address {w}: {e}")))
                .collect::<Result<Vec<_>>>()?;
            let check = if let Some(text) = text {
                let marker = marker.ok_or_else(|| anyhow!("text checks need --marker (text that must be on the page)"))?;
                WebCheck::TextContains { text, marker, visible: !raw, case_insensitive: ignore_case }
            } else {
                let select = match (pointer, find_array, find_key, find_value) {
                    (Some(pointer), None, None, None) => JsonSelect::Pointer { pointer },
                    (None, Some(array), Some(key), Some(key_value)) => JsonSelect::Find { array, key, key_value, field },
                    _ => bail!("give --text, --pointer, or --find-array with --find-key and --find-value"),
                };
                let test = match (equals, cmp, number) {
                    (Some(value), None, None) => JsonTest::Equals { value },
                    (None, Some(c), Some(n)) => {
                        let (value, decimals) = exact_decimal(&n)?;
                        JsonTest::Number { cmp: c.cmp(), value, decimals, allow_string }
                    }
                    _ => bail!("give --equals, or --cmp with --number"),
                };
                let guard = match (guard_pointer, guard_equals) {
                    (Some(pointer), Some(value)) => Some(JsonGuard { select: JsonSelect::Pointer { pointer }, value }),
                    (None, None) => None,
                    _ => bail!("give both --guard-pointer and --guard-equals"),
                };
                WebCheck::Json { guard, select, test }
            };
            // Default: the largest f with n ≥ 3f + 1, claim with n − f.
            let threshold = threshold.unwrap_or((witnesses.len() - (witnesses.len().saturating_sub(1)) / 3) as u8);
            let mode = match mode {
                ModeArg::FinalResult => WebMode::FinalResult,
                ModeArg::BeforeDeadline => WebMode::BeforeDeadline,
            };
            // Final-result markets stop trading at observe_after (default: close).
            let observe_after = match observe_after {
                Some(t) => parse_time(&t, now)?,
                None if mode == WebMode::FinalResult => close_ts,
                None => 0,
            };
            let mut sources = vec![predicant_sdk::SourceSpec { url, check }];
            for e in &extra_sources {
                let v: Value = serde_json::from_str(e).map_err(|err| anyhow!("--extra-source must be JSON {{\"url\": ..., \"check\": {{...}}}}: {err}"))?;
                let url = v.get("url").and_then(Value::as_str).ok_or_else(|| anyhow!("--extra-source needs a url"))?.to_string();
                let check = predicant_sdk::view::check_from_json(v.get("check").ok_or_else(|| anyhow!("--extra-source needs a check"))?)
                    .map_err(|err| anyhow!("--extra-source check: {err}"))?;
                sources.push(predicant_sdk::SourceSpec { url, check });
            }
            if sources.len() > 3 {
                bail!("a market lists at most 3 sources");
            }
            let sources_needed = sources_needed.unwrap_or(sources.len() as u8);
            if sources_needed == 0 || sources_needed as usize > sources.len() {
                bail!("--sources-needed must be between 1 and the number of sources ({})", sources.len());
            }
            Rule::WebProof { sources, sources_needed, witnesses, threshold, max_age_secs, grace_secs, mode, observe_after }
        }
    };
    let web = matches!(rule, Rule::WebProof { .. });
    let spec = EventSpec { version: 1, rule, close_ts };
    let params = MarketParams {
        b: units(p.liquidity, decimals),
        initial_price_bps: (p.open * 10_000.0).round() as u16,
        fee_bps: p.fee_bps,
        batch_slots: p.batch_slots,
        challenge_slots: p.challenge_slots.unwrap_or(if web {
            predicant::instructions::MIN_WEB_CHALLENGE_SLOTS
        } else {
            predicant::instructions::create_market::MIN_PRICE_CHALLENGE_SLOTS
        }),
        keeper_bounty: units(p.bounty, decimals),
        max_vault,
        witness_fee: if web { units(p.witness_fee, decimals) } else { 0 },
        clear_reward: units(p.clear_reward, decimals),
        clear_reserve: units(p.clear_reserve, decimals),
        order_fee: units(p.order_fee, decimals),
    };
    // Warnings first: what an interface would tell people about this market. Nothing is asked.
    let ws = {
        let records = if web { Some(client::witnesses(&c.rpc).await?) } else { None };
        let price = if web { client::sol_price(&c.rpc).await } else { None };
        let mut subject = warnings::Subject::of_new(kp.pubkey(), &spec.rule, &params, decimals).with_collateral(collateral);
        subject.subsidy = predicant_sdk::lmsr::opening(params.b, params.initial_price_bps).2;
        let freeze = client::mint_freeze_authorities(&c.rpc, &[collateral]).await.get(&collateral).copied();
        warnings::warnings(
            &subject,
            &warnings::Context { witnesses: records.as_deref(), vault_balance: None, sol_price: price, collateral_freeze_authority: freeze },
        )
    };
    if !c.json && !ws.is_empty() {
        eprintln!("Warnings for this market ({}):\n{}\nSee docs/MARKET-POLICY.md for what the reference app does with them.", warning_counts(&ws), warning_lines(&ws));
    }
    if !tags.is_empty() && !client::tags_supported(&c.rpc).await? {
        bail!("the deployed program doesn't take tags yet; create the market without --tag");
    }
    let cprog = cmint_owner(&c.rpc, &collateral).await?;
    let (market, ixs) = ix::create_and_open(&kp.pubkey(), &spec, &params, &collateral, &cprog);
    // The two steps go in separate transactions when they don't fit in one.
    let (create, open) = (ixs[0].clone(), ixs[1].clone());
    let price = matches!(spec.rule, Rule::PythPrice { .. });
    if price {
        c.progress(&format!("1/4  Creating the market {market}…"));
    }
    // Tags go in the create transaction when they fit, else right after it.
    let tag_ix = (!tags.is_empty()).then(|| ix::tag_market(&kp.pubkey(), &kp.pubkey(), &market, &tags));
    let tag_with_create = tag_ix.as_ref().is_some_and(|t| fits_one_tx(&[create.clone(), t.clone()], &kp.pubkey()));
    let mut first = vec![create];
    // An early end of trading must be set before the market opens: with the create step.
    if let Some(t) = trading_end_ts {
        first.push(ix::set_trading_end(&kp.pubkey(), &market, t));
    }
    let tag_with_create = tag_with_create && fits_one_tx(&[first.clone(), tag_ix.clone().into_iter().collect()].concat(), &kp.pubkey());
    if tag_with_create {
        first.extend(tag_ix.clone());
    }
    let s1 = c.send(first, &kp, &[]).await?;
    let mut steps = vec![json!({"step": if tag_with_create { "create+tag" } else { "create" }, "tx": sent_json(&s1)})];
    let mut lines = vec![sent_line(&s1)];
    if let (Some(t), false) = (tag_ix, tag_with_create) {
        let st = c.send(vec![t], &kp, &[]).await.map_err(|e| {
            anyhow!("{e:#}\nThe market {market} was created but not tagged. Tag it with: predicant tag {market} {}", tags.join(" "))
        })?;
        lines.push(sent_line(&st));
        steps.push(json!({"step": "tag", "tx": sent_json(&st)}));
    }
    if price {
        // A price market opens only after its witnesses show the token
        // qualifies and an opening price is recorded.
        let done = open_price_market(&c, &kp, &market).await.map_err(|e| {
            anyhow!("{e:#}\nThe market {market} was created but not opened. Finish with: predicant open {market}")
        })?;
        for s in done {
            lines.push(s.line.clone());
            steps.push(s.json);
        }
    } else {
        let s2 = c.send(vec![open], &kp, &[]).await?;
        lines.push(sent_line(&s2));
        steps.push(json!({"step": "open", "tx": sent_json(&s2)}));
    }
    let m = client::market(&c.rpc, &market).await?.ok_or_else(|| anyhow!("market not found after create"))?;
    let txs: Vec<Value> = steps.iter().filter_map(|s| s.get("tx").cloned()).collect();
    let human = format!(
        "Created {}\n  {}{}\n  worst-case loss {:.2}{}\n{}",
        render::market_title(&m),
        market,
        if tags.is_empty() { String::new() } else { format!("\n  tags {}", tags_words(&tags)) },
        display(m.subsidy, decimals),
        price_open_words(&m),
        lines.join("\n")
    );
    let json = json!({"market": market.to_string(), "event_id": hex::encode(spec.event_id()), "title": render::market_title(&m), "subsidy": display(m.subsidy, decimals), "warnings": warnings::warnings_json(&ws), "tx": txs, "steps": steps, "opening": price_open_json(&m), "tags": tags});
    Ok(Created { market, human, json })
}

// ---------------------------------------------------------------- price markets

/// One step of opening a market, for output.
struct Step {
    line: String,
    json: Value,
}

fn parse_witnesses(list: &[String]) -> Result<Vec<[u8; 20]>> {
    list.iter()
        .map(|w| w.trim())
        .filter(|w| !w.is_empty())
        .map(|w| predicant_sdk::witness::parse_address(w).map_err(|e| anyhow!("bad witness address {w}: {e}")))
        .collect()
}

/// The default threshold for `n` witnesses, as for web markets: the valid one
/// (k ≤ min(n, 4) with n ≥ 3f + 1, f = n − k) that tolerates the most faulty
/// witnesses.
fn default_threshold(n: usize) -> Option<u8> {
    (1..=n.min(4)).find(|&k| n > 3 * (n - k)).map(|k| k as u8)
}

/// The same panel rules the program checks at creation.
fn check_panel(witnesses: &[[u8; 20]], k: u8) -> Result<()> {
    let n = witnesses.len();
    if n == 0 || n > 5 {
        bail!("list between 1 and 5 witnesses");
    }
    if witnesses.iter().enumerate().any(|(i, w)| witnesses[..i].contains(w)) {
        bail!("a witness is listed twice");
    }
    let f = n.saturating_sub(k as usize);
    if k == 0 || k as usize > n || k > 4 || n < 3 * f + 1 {
        bail!("threshold {k} doesn't fit {n} witnesses: k ≤ 4 and n ≥ 3f + 1 with f = n − k (1–3 witnesses: all; 4: 3 or 4; 5: 4)");
    }
    Ok(())
}

/// "180.25" as an integer in units of 10^expo, refusing more decimals than the exponent keeps.
fn exact_in_expo(s: &str, expo: i32, what: &str) -> Result<i128> {
    let s = s.trim();
    let decimals = s.split_once('.').map(|(_, f)| f.len()).unwrap_or(0);
    if decimals as i64 > -(expo as i64) {
        bail!("{what} {s} has more than {} decimals", -expo);
    }
    predicant::instructions::price::decimal_in_expo(s, expo).ok_or_else(|| anyhow!("{what} {s} is not a plain positive number like 180 or 180.25"))
}

fn price_test_arg(
    expo: i32,
    above: Option<String>,
    below: Option<String>,
    move_up: Option<String>,
    move_down: Option<String>,
    range: Option<Vec<String>>,
) -> Result<PriceTest> {
    let given = [above.is_some(), below.is_some(), move_up.is_some(), move_down.is_some(), range.is_some()].iter().filter(|x| **x).count();
    if given != 1 {
        bail!("give exactly one of --above, --below, --move-up, --move-down or --range");
    }
    let price = |s: &str| -> Result<i64> { i64::try_from(exact_in_expo(s, expo, "price")?).map_err(|_| anyhow!("price {s} is too large")) };
    let pct = |s: &str| -> Result<i32> {
        let bps = i32::try_from(exact_in_expo(s, -2, "percentage")?).map_err(|_| anyhow!("percentage {s} is too large"))?;
        if bps == 0 {
            bail!("the move must be more than 0%");
        }
        Ok(bps)
    };
    Ok(if let Some(x) = above {
        PriceTest::Level { cmp: Cmp::Gte, level: price(&x)? }
    } else if let Some(x) = below {
        PriceTest::Level { cmp: Cmp::Lt, level: price(&x)? }
    } else if let Some(p) = move_up {
        let bps = pct(&p)?;
        if bps > 100_000 {
            bail!("a rise of at most 1000%");
        }
        PriceTest::Move { bps }
    } else if let Some(p) = move_down {
        let bps = pct(&p)?;
        if bps > 9_999 {
            bail!("a fall of less than 100%");
        }
        PriceTest::Move { bps: -bps }
    } else {
        let r = range.unwrap_or_default();
        let (low, high) = (price(&r[0])?, price(&r[1])?);
        if low >= high {
            bail!("--range LOW HIGH: LOW must be below HIGH");
        }
        PriceTest::Range { low, high }
    })
}

/// n − f readings showing the volume minimum, fetched recently enough that
/// the program accepts them now (with a minute's room for the transaction).
fn volume_evidence(g: &attest::Gathered, k: usize, now: i64) -> Option<(Vec<predicant_sdk::Sighting>, Vec<[u8; 20]>)> {
    use predicant::instructions::{price::VOLUME_MAX_AGE_SECS, web::CLOCK_SKEW_SECS};
    let (s, w) = g.saying_within(web_result::HOLDS, (now - VOLUME_MAX_AGE_SECS + 60, now + CLOCK_SKEW_SECS), k);
    (w.len() >= k).then_some((s, w))
}

/// n − f price readings the program accepts with a Pyth reading of `price`
/// published at `publish`: fetched within the window around it (leaving room
/// for the account to move on a little before the transaction lands) and
/// within the allowed gap of it.
fn price_evidence(g: &attest::Gathered, k: usize, expo: i32, price: i64, publish: i64) -> Option<(Vec<predicant_sdk::Sighting>, Vec<[u8; 20]>)> {
    use predicant::instructions::price as pm;
    let pyth = price as i128;
    let picked: Vec<_> = g
        .all_signed()
        .into_iter()
        .filter(|a| {
            a.result == web_result::HOLDS
                && a.sighting.fetched_at >= publish - pm::PRICE_WITNESS_WINDOW_SECS + 30
                && a.sighting.fetched_at <= publish + pm::PRICE_WITNESS_WINDOW_SECS
                && pm::decimal_in_expo(&a.sighting.extracted, expo).is_some_and(|seen| (seen - pyth).abs() * 10_000 <= pm::MAX_PRICE_GAP_BPS * pyth)
        })
        .take(k)
        .collect();
    (picked.len() >= k).then(|| picked.iter().map(|a| (a.sighting.clone(), a.address)).unzip())
}

fn usd_whole(x: i64) -> String {
    let s = x.to_string();
    let mut out = String::new();
    for (i, ch) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    format!("${out}")
}

/// A price market's opening facts in words ("" for other markets).
fn price_open_words(m: &Market) -> String {
    use predicant::instructions::price as pm;
    let Rule::PythPrice { mint, expo, .. } = &m.rule else { return String::new() };
    let mut s = format!("\n  token mint {mint}");
    s += &if m.volume_checked_ts > 0 {
        format!("\n  volume check passed {} (≥ {} a day; {})", render::fmt_time(m.volume_checked_ts), usd_whole(pm::MIN_DAILY_VOLUME_USD), (0..pm::PRICE_SOURCES).map(|i| render::host_of(&pm::market_data_url(mint, i))).collect::<Vec<_>>().join(" or "))
    } else {
        format!("\n  volume check not done yet (needs ≥ {} a day)", usd_whole(pm::MIN_DAILY_VOLUME_USD))
    };
    s += &if m.open_publish_time > 0 {
        format!("\n  opening price {} (Pyth, published {})", render::fmt_scaled(m.open_price as i128, *expo), render::fmt_time(m.open_publish_time))
    } else {
        "\n  opening price not recorded yet".to_string()
    };
    if !m.opened {
        s += "\n  not open yet: predicant open <market> finishes it";
    }
    s
}

/// A price market's opening facts as JSON (null for other markets).
fn price_open_json(m: &Market) -> Value {
    use predicant::instructions::price as pm;
    let Rule::PythPrice { mint, expo, .. } = &m.rule else { return Value::Null };
    json!({
        "mint": mint.to_string(),
        "volume_checked_ts": m.volume_checked_ts,
        "min_daily_volume_usd": pm::MIN_DAILY_VOLUME_USD,
        "volume_sources": (0..pm::PRICE_SOURCES).map(|i| pm::market_data_url(mint, i)).collect::<Vec<_>>(),
        "open_price": m.open_price.to_string(),
        "open_price_display": if m.open_publish_time > 0 { Value::from(render::fmt_scaled(m.open_price as i128, *expo)) } else { Value::Null },
        "open_publish_time": m.open_publish_time,
        "opened": m.opened,
    })
}

/// Send the open_market instruction for a created market (creator signs).
async fn open_step(c: &Ctx, kp: &Keypair, key: &Pubkey, m: &Market) -> Result<Step> {
    if m.creator != kp.pubkey() {
        bail!("the market's creator ({}) must open it: predicant open {key}", m.creator);
    }
    let spec = EventSpec { version: 1, rule: m.rule.clone(), close_ts: m.close_ts };
    // Only the accounts matter for open_market; the parameters are already on the market.
    let params = MarketParams {
        b: m.b,
        initial_price_bps: m.initial_price_bps,
        fee_bps: m.fee_bps,
        batch_slots: m.batch_slots,
        challenge_slots: m.challenge_slots,
        keeper_bounty: m.keeper_bounty,
        max_vault: 0,
        witness_fee: m.witness_fee,
        clear_reward: m.clear_reward,
        clear_reserve: m.clear_budget,
        order_fee: m.order_fee,
    };
    let (derived, ixs) = ix::create_and_open(&m.creator, &spec, &params, &m.collateral_mint, &m.collateral_program);
    if derived != *key {
        bail!("can't rebuild this market's address from its rule");
    }
    let s = c.send(vec![ixs[1].clone()], kp, &[]).await?;
    Ok(Step { line: format!("  opened (funded the worst-case loss)\n{}", sent_line(&s)), json: json!({"step": "open", "tx": sent_json(&s)}) })
}

/// Qualify and open a created price market: the volume check (unless one is
/// still fresh), the opening price (unless one is still fresh), then open.
async fn open_price_market(c: &Ctx, kp: &Keypair, key: &Pubkey) -> Result<Vec<Step>> {
    use predicant::instructions::price as pm;
    let mut done = vec![];
    let load = || async { client::market(&c.rpc, key).await?.ok_or_else(|| anyhow!("no Predicant market at {key}")) };
    let m = load().await?;
    if m.opened {
        return Ok(done);
    }
    let Rule::PythPrice { threshold, expo, mint, max_conf_bps, witnesses, .. } = m.rule.clone() else {
        bail!("not a price market");
    };
    let k = threshold as usize;
    let n = witnesses.len();
    let (_, now) = c.clock().await?;

    // 2. The token trades enough. Leave room for the remaining steps inside the
    // 10 minutes the check stays valid.
    if m.volume_checked_ts == 0 || now - m.volume_checked_ts > pm::VOLUME_MAX_AGE_SECS - 180 {
        c.progress(&format!("2/4  Asking the {n} witnesses whether token {mint} trades at least {} a day…", usd_whole(pm::MIN_DAILY_VOLUME_USD)));
        // Any one of the fixed sources is enough (another stands in if one is down or rate-limited).
        let mut found = None;
        let mut answers = vec![];
        for src in 0..pm::PRICE_SOURCES {
            let g = attest::gather_price(&c.rpc, &m, attest::PriceCheck::Volume, src, &c.witness_urls).await.map_err(|e| anyhow!("{e}"))?;
            let (_, now) = c.clock().await?;
            let summary = attest_summary(&g);
            answers.push(format!("source {} ({}):\n{}", src + 1, render::host_of(&pm::market_data_url(&mint, src)), summary.0));
            if let Some(ev) = volume_evidence(&g, k, now) {
                found = Some((src, ev, summary));
                break;
            }
        }
        let Some((src, (sightings, signers), summary)) = found else {
            bail!("the volume check needs {k} witnesses showing at least {} of daily volume on one source; they answered:\n{}", usd_whole(pm::MIN_DAILY_VOLUME_USD), answers.join("\n"));
        };
        let s = c.send(vec![ix::check_volume(key, &kp.pubkey(), src, sightings, &signers)], kp, &[]).await?;
        done.push(Step {
            line: format!("  volume check posted ({} witnesses)\n{}", signers.len(), sent_line(&s)),
            json: json!({"step": "check_volume", "witnesses": summary.1, "tx": sent_json(&s)}),
        });
    } else {
        c.progress(&format!("2/4  Volume already checked at {}.", render::fmt_time(m.volume_checked_ts)));
    }

    // 3. The opening price: a fresh Pyth reading and witness prices that agree with it.
    let m = load().await?;
    let (_, now) = c.clock().await?;
    if m.open_publish_time == 0 || now - m.open_publish_time > pm::VOLUME_MAX_AGE_SECS - 60 {
        c.progress(&format!("3/4  Asking the witnesses for the token's price and recording Pyth's as the opening price…"));
        let acct = client::pyth_account_for(&m.rule).ok_or_else(|| anyhow!("no known Pyth account for this feed"))?;
        let a = c.rpc.account(&acct).await?.ok_or_else(|| anyhow!("Pyth account {acct} not found"))?;
        let r = predicant::pyth::parse_price_update(&a.data).map_err(|_| anyhow!("{acct} is not a Pyth price update"))?;
        let (_, now) = c.clock().await?;
        if now - r.publish_time > pm::OPEN_PRICE_MAX_AGE_SECS - 10 {
            bail!(
                "Pyth's account {acct} was last updated {} s ago; the opening price must be at most {} s old. Try again shortly (on devnet only SOL/USD and BTC/USD are kept fresh).",
                now - r.publish_time,
                pm::OPEN_PRICE_MAX_AGE_SECS
            );
        }
        if r.price <= 0 || (r.conf as u128) * 10_000 > (max_conf_bps as u128) * (r.price as u128) {
            bail!("Pyth's confidence interval is wider than this market accepts right now; try again shortly");
        }
        let mut found = None;
        let mut answers = vec![];
        for src in 0..pm::PRICE_SOURCES {
            let g = attest::gather_price(&c.rpc, &m, attest::PriceCheck::Price, src, &c.witness_urls).await.map_err(|e| anyhow!("{e}"))?;
            let summary = attest_summary(&g);
            answers.push(format!("source {} ({}):\n{}", src + 1, render::host_of(&pm::market_data_url(&mint, src)), summary.0));
            if let Some(ev) = price_evidence(&g, k, expo, r.price, r.publish_time) {
                found = Some((src, ev, summary));
                break;
            }
        }
        let Some((src, (sightings, signers), summary)) = found else {
            bail!(
                "the opening price needs {k} witnesses on one source whose price is within {}% of Pyth's {} (fetched within {} s of it); they answered:\n{}",
                pm::MAX_PRICE_GAP_BPS as f64 / 100.0,
                render::fmt_scaled(r.price as i128, r.expo),
                pm::PRICE_WITNESS_WINDOW_SECS,
                answers.join("\n")
            );
        };
        let s = c.send(vec![ix::record_open_price(key, &kp.pubkey(), &acct, src, sightings, &signers)], kp, &[]).await?;
        done.push(Step {
            line: format!("  opening price {} recorded ({} witnesses agree)\n{}", render::fmt_scaled(r.price as i128, r.expo), signers.len(), sent_line(&s)),
            json: json!({"step": "record_open_price", "price_update": acct.to_string(), "pyth_price": r.price.to_string(), "pyth_publish_time": r.publish_time, "witnesses": summary.1, "tx": sent_json(&s)}),
        });
    } else {
        c.progress(&format!("3/4  Opening price already recorded at {}.", render::fmt_time(m.open_publish_time)));
    }

    // 4. Open: the creator funds the worst-case loss.
    let m = load().await?;
    c.progress("4/4  Opening the market…");
    done.push(open_step(c, kp, key, &m).await?);
    Ok(done)
}

async fn cmint_owner(rpc: &Rpc, mint: &Pubkey) -> Result<Pubkey> {
    Ok(rpc.account(mint).await?.ok_or_else(|| anyhow!("mint not found"))?.owner)
}

pub fn faucet_ixs(authority: &Pubkey, mint: &Pubkey, to: &Pubkey, amount: u64) -> Vec<Instruction> {
    let ata = pda::ata(to, mint, &TOKEN_PROGRAM);
    let mut data = vec![7u8];
    data.extend_from_slice(&amount.to_le_bytes());
    vec![
        ix::create_ata_idempotent(authority, to, mint, &TOKEN_PROGRAM),
        Instruction {
            program_id: TOKEN_PROGRAM,
            accounts: vec![
                anchor_lang::prelude::AccountMeta::new(*mint, false),
                anchor_lang::prelude::AccountMeta::new(ata, false),
                anchor_lang::prelude::AccountMeta::new_readonly(*authority, true),
            ],
            data,
        },
    ]
}

fn system_create_account(from: &Pubkey, to: &Pubkey, lamports: u64, space: u64, owner: &Pubkey) -> Instruction {
    let mut data = vec![0u8, 0, 0, 0];
    data.extend_from_slice(&lamports.to_le_bytes());
    data.extend_from_slice(&space.to_le_bytes());
    data.extend_from_slice(owner.as_ref());
    Instruction {
        program_id: anchor_lang::solana_program::system_program::ID,
        accounts: vec![anchor_lang::prelude::AccountMeta::new(*from, true), anchor_lang::prelude::AccountMeta::new(*to, true)],
        data,
    }
}

fn attest_summary(g: &attest::Gathered) -> (String, Value) {
    let mut lines = Vec::new();
    let mut js = Vec::new();
    for a in &g.attestations {
        let name = match a.result {
            web_result::HOLDS => "holds",
            web_result::DOES_NOT_HOLD => "does not hold",
            web_result::MALFORMED => "unreadable",
            _ => "fetch failed",
        };
        lines.push(format!("  {}  {name}  {}{}", predicant_sdk::witness::address_hex(&a.address), a.sighting.extracted,
            if a.reason.is_empty() { String::new() } else { format!("  ({})", a.reason) }));
        js.push(json!({"witness": predicant_sdk::witness::address_hex(&a.address), "result": name, "extracted": a.sighting.extracted, "reason": a.reason, "fetched_at": a.sighting.fetched_at}));
    }
    for (w, e) in &g.errors {
        lines.push(format!("  {w}  no answer: {e}"));
        js.push(json!({"witness": w, "error": e}));
    }
    (lines.join("\n"), json!(js))
}

/// Pay each listed witness that hasn't been paid for this market, using the
/// readings just gathered (any result counts). Returns how many were paid.
/// The keeper passes its state: paying earns it nothing and creates the
/// receipt and maybe the operator's token account, so it does this only in
/// sponsored markets and within its budget.
/// An account, from `known` (a pass's scan of every program account, plus
/// anything read with it) when given, else from the chain.
async fn account_in(c: &Ctx, known: Option<&HashMap<Pubkey, predicant_sdk::rpc::AccountData>>, key: &Pubkey) -> Result<Option<predicant_sdk::rpc::AccountData>> {
    Ok(match known {
        Some(k) => k.get(key).cloned(),
        None => c.rpc.account(key).await?,
    })
}

#[allow(clippy::too_many_arguments)]
async fn pay_witnesses(
    c: &Ctx,
    kp: &Keypair,
    key: &Pubkey,
    m: &Market,
    gs: &[attest::Gathered],
    keeper: Option<(&KeeperState, Terms, i64)>,
    known: Option<&HashMap<Pubkey, predicant_sdk::rpc::AccountData>>,
    now: i64,
) -> Result<usize> {
    if m.witness_budget == 0 {
        return Ok(0);
    }
    let Rule::WebProof { grace_secs, observe_after, .. } = &m.rule else { return Ok(0) };
    // The program pays only for a reading fetched in [start, close + grace] and not
    // in the future: anything else is refused (StatementTooOld), so don't send it.
    let (from, until) = (m.created_ts.max(*observe_after), m.close_ts + *grace_secs as i64);
    let in_window = |fetched_at: i64| fetched_at >= from && fetched_at <= until && fetched_at <= now + predicant::instructions::web::CLOCK_SKEW_SECS;
    let k = MarketKeys::from_market(*key, m);
    let mut paid = 0;
    let mut done: std::collections::HashSet<[u8; 20]> = std::collections::HashSet::new();
    // A witness is paid once per market, for a reading of any listed source.
    for (src, a) in gs.iter().enumerate().flat_map(|(i, g)| g.all_signed().into_iter().map(move |a| (i as u8, a))) {
        if !in_window(a.sighting.fetched_at) || done.contains(&a.address) {
            continue;
        }
        if let Some((st, _, _)) = keeper {
            if locked(&st.memo).pay_failed.get(&(*key, a.address)).is_some_and(|t| now - t < PAY_RETRY_SECS) {
                continue;
            }
        }
        done.insert(a.address);
        if account_in(c, known, &pda::witness_pay_receipt(key, &a.address)).await?.is_some() {
            continue;
        }
        let Some(w) = account_in(c, known, &pda::witness(&a.address)).await?.and_then(|x| predicant_sdk::decode_witness(&x.data)) else { continue };
        if let Some((st, terms, now)) = keeper {
            let creates = [
                (pda::witness_pay_receipt(key, &a.address), 8 + <predicant::state::Receipt as anchor_lang::Space>::INIT_SPACE, false),
                (k.collateral_ata(&w.operator), predicant_sdk::client::TOKEN_ACCOUNT_SPACE, true),
            ];
            if may_send(c, st, terms, 0, &creates, now).await != bots::Verdict::Send {
                continue;
            }
        }
        let ixs = vec![
            ix::create_ata_idempotent(&kp.pubkey(), &w.operator, &k.collateral_mint, &k.collateral_program),
            ix::pay_witness(&k, &kp.pubkey(), a.address, &w.operator, a.result, a.sighting.clone(), src),
        ];
        match c.send(ixs, kp, &[]).await {
            Ok(_) => {
                paid += 1;
                if keeper.is_some() {
                    botops::sent("pay_witness", key);
                }
            }
            Err(e) => {
                eprintln!("{}  paying {}: {e:#} (next try in {} min)", &key.to_string()[..8], predicant_sdk::witness::address_hex(&a.address), PAY_RETRY_SECS / 60);
                if let Some((st, _, _)) = keeper {
                    botops::send_failed("pay_witness", key, &e);
                    locked(&st.memo).pay_failed.insert((*key, a.address), now);
                }
            }
        }
    }
    Ok(paid)
}

async fn witness_cmd(c: &Ctx, action: WitnessAction) -> Result<()> {
    use predicant_sdk::witness::{address_hex, address_of, parse_address, registration_proof};
    let read_key = |p: &PathBuf| -> Result<k256::ecdsa::SigningKey> {
        let raw = std::fs::read_to_string(p).with_context(|| format!("read {}", p.display()))?;
        let bytes = hex::decode(raw.trim().trim_start_matches("0x")).context("key file must hold hex")?;
        k256::ecdsa::SigningKey::from_slice(&bytes).context("not a secp256k1 key")
    };
    match action {
        WitnessAction::Keygen { out } => {
            if out.exists() {
                bail!("{} already exists; not overwriting a key", out.display());
            }
            let key = k256::ecdsa::SigningKey::random(&mut rand::rngs::OsRng);
            {
                use std::io::Write;
                use std::os::unix::fs::OpenOptionsExt;
                let mut f = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&out)?;
                writeln!(f, "{}", hex::encode(key.to_bytes()))?;
            }
            let addr = address_hex(&address_of(key.verifying_key()));
            c.out(|| format!("Witness key saved to {} (mode 600).\naddress {addr}", out.display()), json!({"address": addr, "file": out.display().to_string()}));
        }
        WitnessAction::Register { key_file, name, endpoint, stake, max_obligation_days } => {
            let kp = c.signer()?;
            let key = read_key(&key_file)?;
            let addr = address_of(key.verifying_key());
            let proof = registration_proof(&key, &kp.pubkey());
            let lamports = (stake * 1e9).round() as u64;
            let s = c.send(vec![ix::register_witness(&kp.pubkey(), addr, proof, &name, &endpoint, lamports, max_obligation_days.saturating_mul(86_400))], &kp, &[]).await?;
            c.out(|| format!("Registered witness {} with {stake} SOL.\n{}", address_hex(&addr), sent_line(&s)), json!({"address": address_hex(&addr), "tx": sent_json(&s)}));
        }
        WitnessAction::Show { address } => {
            let list: Vec<([u8; 20], predicant_sdk::Witness)> = match address {
                Some(a) => {
                    let addr = parse_address(&a).map_err(|e| anyhow!(e))?;
                    let acct = c.rpc.account(&pda::witness(&addr)).await?.ok_or_else(|| anyhow!("not registered"))?;
                    vec![(addr, predicant_sdk::decode_witness(&acct.data).ok_or_else(|| anyhow!("not a witness account"))?)]
                }
                None => client::witnesses(&c.rpc).await?.into_iter().map(|w| (w.address, w)).collect(),
            };
            let js: Vec<Value> = list.iter().map(|(a, w)| json!({
                "address": address_hex(a), "name": w.name, "endpoint": w.endpoint, "operator": w.operator.to_string(),
                "stake_sol": w.stake as f64 / 1e9, "attestations": w.attestations, "slashed": w.slashed,
                "unbonding": w.unbond_at_slot != 0, "obligations_until": w.obligations_until,
            })).collect();
            c.out(
                || list.iter().map(|(a, w)| format!("{}  {}  {:.2} SOL  {} attestations{}{}  {}", address_hex(a), w.name, w.stake as f64 / 1e9,
                    w.attestations, if w.slashed { "  SLASHED" } else { "" }, if w.unbond_at_slot != 0 { "  unbonding" } else { "" }, w.endpoint))
                    .collect::<Vec<_>>().join("\n"),
                json!(js),
            );
        }
        WitnessAction::Unbond { address } => {
            let kp = c.signer()?;
            let addr = parse_address(&address).map_err(|e| anyhow!(e))?;
            let s = c.send(vec![ix::request_unbond(&kp.pubkey(), &addr)], &kp, &[]).await?;
            c.out(|| format!("Unbonding started.\n{}", sent_line(&s)), json!({"tx": sent_json(&s)}));
        }
        WitnessAction::Withdraw { address } => {
            let kp = c.signer()?;
            let addr = parse_address(&address).map_err(|e| anyhow!(e))?;
            let s = c.send(vec![ix::withdraw_stake(&kp.pubkey(), &addr)], &kp, &[]).await?;
            c.out(|| format!("Stake withdrawn.\n{}", sent_line(&s)), json!({"tx": sent_json(&s)}));
        }
    }
    Ok(())
}

/// What the keeper remembers between passes for web markets: when it last
/// asked each market's witnesses, and (before-deadline markets) readings that
/// the condition held taken before close, which are what can challenge a NO.
#[derive(Default)]
struct WebMemo {
    asked: HashMap<Pubkey, i64>,
    held: HashMap<(Pubkey, u8), Vec<attest::Attestation>>,
    /// When paying a witness on a market last failed: not retried for PAY_RETRY_SECS.
    pay_failed: HashMap<(Pubkey, [u8; 20]), i64>,
}

/// How long the keeper waits before trying again to pay a witness whose payment failed.
const PAY_RETRY_SECS: i64 = 600;

/// What the keeper keeps between passes. Markets are worked on concurrently,
/// in two lanes, so each part has its own lock, held only briefly (never
/// across a request).
struct KeeperState {
    /// Work recently refused as unprofitable or paying others' rent, by what it
    /// would create, so a refusal isn't re-checked with an RPC read every pass.
    refusals: std::sync::Mutex<HashMap<u64, (i64, bots::Verdict)>>,
    memo: std::sync::Mutex<WebMemo>,
    /// Markets whose web work keeps running out of time.
    backoff: std::sync::Mutex<bots::Backoff>,
    /// Markets worked whatever they pay.
    sponsors: bots::Allowlist,
    /// SOL it may still spend.
    budget: std::sync::Mutex<bots::SolBudget>,
    /// Whether this pass already said the budget ran out.
    noted_budget: std::sync::atomic::AtomicBool,
    /// Transactions this pass sent (any means more work may follow at once).
    sent: std::sync::atomic::AtomicUsize,
    /// How long one market's witnesses may take in a pass (`bots::WEB_DEADLINE`).
    web_deadline: Duration,
    /// What the keeper saw of each witness it asked (for the health report).
    witnesses_seen: std::sync::Mutex<botops::WitnessesSeen>,
    /// Why readings couldn't be posted, and which late ones were reported.
    readings: std::sync::Mutex<botops::ReadingNotes>,
    /// Price updates from Hermes by (feed, moment): the update (the past doesn't
    /// change), or when to ask again after a failure.
    hermes: std::sync::Mutex<HashMap<([u8; 32], i64), HermesMemo>>,
    /// Accounts a posting from history left open (closed on the next try).
    pyth_open: predicant_sdk::pyth_post::OpenAccounts,
    /// Updates from the past rebuilt from the chain's history, and what it learned on the way.
    history: predicant_sdk::pyth_history::ChainHistory,
    /// Price markets whose reading from the past keeps running out of time.
    history_backoff: std::sync::Mutex<bots::Backoff>,
    /// Work sent and confirmed moments ago, by (market, what): not sent again
    /// while a scan might not show it yet (`bots::RESEND_AFTER`).
    done: std::sync::Mutex<HashMap<(Pubkey, String), std::time::Instant>>,
    /// Turns for the batch lane's transactions (`bots::BATCH_CONCURRENCY` at once).
    in_flight: tokio::sync::Semaphore,
    /// How each lane's passes go (the health report's `lanes`).
    batch_lane: std::sync::Mutex<bots::LaneStats>,
    slow_lane: std::sync::Mutex<bots::LaneStats>,
}

/// A Hermes answer the keeper keeps: the update, or when to ask again.
type HermesMemo = std::result::Result<predicant_sdk::pyth_post::AccumulatorUpdate, i64>;

/// How long the keeper waits before asking Hermes again after a failure.
const HERMES_RETRY_SECS: i64 = 300;

/// How the keeper weighs one market's work: whether it sponsors the market,
/// and what its rewards are worth in SOL.
#[derive(Clone, Copy)]
struct Terms {
    sponsored: bool,
    decimals: u8,
    dollar: bool,
    sol_usd: Option<f64>,
}

impl Terms {
    fn of(st: &KeeperState, key: &Pubkey, m: &Market, sol_usd: Option<f64>) -> Self {
        Terms {
            sponsored: st.sponsors.covers(key, &m.creator),
            decimals: m.collateral_decimals,
            dollar: warnings::STABLECOINS.contains(&m.collateral_mint.to_string().as_str()),
            sol_usd,
        }
    }

    fn lamports(&self, units: u64) -> u64 {
        bots::reward_lamports(units, self.decimals, self.dollar, self.sol_usd)
    }
}

/// Whether to send a transaction paying `reward` (collateral units) that
/// creates `creates` (address, size, someone else's) if they're missing.
/// Takes its cost out of the budget when the answer is yes.
async fn may_send(c: &Ctx, st: &KeeperState, t: Terms, reward: u64, creates: &[(Pubkey, usize, bool)], now: i64) -> bots::Verdict {
    may_send_paying(c, st, t, reward, creates, bots::SIGNATURE_FEE, now).await
}

/// What the cluster charges to keep an empty account rent-exempt, asked at most
/// once an hour (the localhost endpoint keeps the answer for a day). None when it
/// can't be had: then Solana's original rate is used, which is never less.
async fn cluster_rent_empty(c: &Ctx) -> Option<u64> {
    static RENT: std::sync::Mutex<Option<(std::time::Instant, u64)>> = std::sync::Mutex::new(None);
    if let Some((at, v)) = *RENT.lock().unwrap_or_else(|e| e.into_inner()) {
        if at.elapsed() < Duration::from_secs(3_600) {
            return Some(v);
        }
    }
    let v = c.rpc.rent_exempt_minimum(0).await.ok().filter(|v| *v > 0)?;
    *RENT.lock().unwrap_or_else(|e| e.into_inner()) = Some((std::time::Instant::now(), v));
    Some(v)
}

/// `may_send` for work that costs `fee` lamports in fees (several signatures,
/// or several transactions).
async fn may_send_paying(c: &Ctx, st: &KeeperState, t: Terms, reward: u64, creates: &[(Pubkey, usize, bool)], fee: u64, now: i64) -> bots::Verdict {
    let keys: Vec<Pubkey> = creates.iter().map(|x| x.0).collect();
    // The same work refused moments ago is refused again without reading the accounts:
    // an unsponsored market's undelivered orders were re-checked every pass (about
    // 1,100 RPC calls an hour for nothing).
    let memo_key = {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        keys.hash(&mut h);
        (reward, fee, t.sponsored).hash(&mut h);
        h.finish()
    };
    if !keys.is_empty() {
        let mut memo = locked(&st.refusals);
        memo.retain(|_, (at, _)| now - *at < REFUSAL_MEMO_SECS);
        if let Some((_, v)) = memo.get(&memo_key) {
            return *v;
        }
    }
    // If they can't be read, count them as missing (the dearer case).
    let found = if keys.is_empty() { vec![] } else { c.rpc.multiple_accounts(&keys).await.unwrap_or_else(|_| keys.iter().map(|_| None).collect()) };
    let (mut own_rent, mut others_rent) = (0, 0);
    let empty = if creates.is_empty() { None } else { cluster_rent_empty(c).await };
    let rent = |len: usize| empty.map(|e| bots::rent_exempt_at(len, e)).unwrap_or_else(|| bots::rent_exempt(len));
    for ((_, len, theirs), acct) in creates.iter().zip(found) {
        if acct.is_none() {
            if *theirs {
                others_rent += rent(*len);
            } else {
                own_rent += rent(*len);
            }
        }
    }
    let crank = bots::Crank { reward: t.lamports(reward), fee, own_rent, others_rent };
    let v = bots::judge(&crank, t.sponsored, &mut locked(&st.budget), now);
    if v != bots::Verdict::Send {
        predicant_sdk::health::count("refused", bots::verdict_key(v));
    }
    // Remembered only when the answer won't change soon (the budget refills; prices
    // and rewards change slowly).
    if !keys.is_empty() && matches!(v, bots::Verdict::Unprofitable | bots::Verdict::PaysOthersRent) {
        locked(&st.refusals).insert(memo_key, (now, v));
    }
    if v == bots::Verdict::OverBudget && !st.noted_budget.swap(true, std::sync::atomic::Ordering::Relaxed) {
        eprintln!("keeper: SOL budget used up; paid work waits for the next pass");
        predicant_sdk::health::event("over_budget", predicant_sdk::health::Level::Warn, "The keeper's SOL budget is used up; paid work waits for the next pass.", None, None);
    }
    v
}

/// How long a refusal is reused before the work is judged again.
const REFUSAL_MEMO_SECS: i64 = 120;

fn locked<T>(m: &std::sync::Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Web-proof markets the keeper looks after: post evidence once enough
/// witnesses agree, challenge a claim when f + 1 witnesses' readings put it in
/// doubt (see `attest::challenge`), and pay witnesses for their readings.
#[allow(clippy::too_many_arguments)]
async fn keeper_web(
    c: &Ctx,
    kp: &Keypair,
    key: &Pubkey,
    m: &Market,
    now: i64,
    st: &KeeperState,
    sol_usd: Option<f64>,
    known: &HashMap<Pubkey, predicant_sdk::rpc::AccountData>,
) -> Result<()> {
    if !matches!(m.rule, Rule::WebProof { .. }) || !m.opened || m.status == status::SETTLED {
        return Ok(());
    }
    // Posting evidence or a challenge earns the keeper bounty; paying
    // witnesses earns nothing. Unless the market is sponsored, don't even ask
    // its witnesses when the bounty can't cover a post.
    let terms = Terms::of(st, key, m, sol_usd);
    let bounty = client::bounty(m);
    if !terms.sponsored && terms.lamports(bounty) < bots::SIGNATURE_FEE {
        return Ok(());
    }
    // Not before readings could count, nor once none can (see `bots::web_ask`).
    let Some(bots::WebAsk::Every(every)) = web_clock(m).map(|w| bots::web_ask(&w, now)) else { return Ok(()) };
    {
        let mut memo = locked(&st.memo);
        if memo.asked.get(key).is_some_and(|t| now - t < every) {
            return Ok(());
        }
        memo.asked.insert(*key, now);
    }
    let Rule::WebProof { sources, sources_needed, threshold, .. } = &m.rule else { return Ok(()) };
    let asked_at = std::time::Instant::now();
    let mut gs = attest::gather_all_known(&c.rpc, m, &c.witness_urls, Some(known)).await.map_err(|e| anyhow!("{e}"))?;
    // Asking can take a while: judge the evidence windows by the time now (the
    // pass's chain time plus what asking took, without another read).
    let now = now + asked_at.elapsed().as_secs() as i64;
    note_witnesses(st, key, &gs, now);
    let before_deadline = matches!(m.rule, Rule::WebProof { mode: WebMode::BeforeDeadline, .. });
    if before_deadline {
        let mut memo = locked(&st.memo);
        // Keep readings that it held, taken before close (one per witness and source).
        for (i, g) in gs.iter_mut().enumerate() {
            let kept = memo.held.entry((*key, i as u8)).or_default();
            for a in &g.attestations {
                if a.result == web_result::HOLDS && a.sighting.fetched_at < m.close_ts && kept.iter().all(|k| k.address != a.address) {
                    kept.push(a.clone());
                }
            }
            g.attestations.extend(kept.iter().cloned());
        }
    }
    let k = MarketKeys::from_market(*key, m);
    // The evidence record as of this pass's scan (a program account, so absent there means none yet).
    let rec = known.get(&pda::web_proof(key)).and_then(|a| predicant_sdk::decode_web_proof(&a.data));
    let open_for_evidence = (m.status == status::TRADING && !m.has_observation)
        || (m.status == status::OBSERVED && rec.as_ref().is_some_and(|r| !r.complete && !r.challenged));
    if open_for_evidence {
        // Post each source that shows the same claim, until enough agree.
        let mut claim_so_far = rec.as_ref().map(|r| r.claim);
        let mut have = rec.as_ref().map(|r| r.evidence.len()).unwrap_or(0);
        for (i, g) in gs.iter().enumerate() {
            if have >= *sources_needed as usize || rec.as_ref().is_some_and(|r| r.evidence.iter().any(|e| e.source as usize == i)) {
                continue;
            }
            let Some((claim, sightings, signers)) = attest::evidence(m, i as u8, g, now) else {
                // Before the deadline, readings from while trading is open must be
                // posted within seconds: if enough say it held but asking took too
                // long, ask again next pass rather than in `every` seconds.
                if before_deadline && g.saying(web_result::HOLDS).1.len() >= *threshold as usize {
                    locked(&st.memo).asked.remove(key);
                }
                continue;
            };
            if claim_so_far.is_some_and(|c0| c0 != claim) {
                continue;
            }
            let post = ix::observe_web(&k, &sources[i].url, i as u8, &kp.pubkey(), claim, sightings, &signers);
            // It pays for the market's evidence record and the host's source record if they're new.
            let creates = [
                (post.accounts[2].pubkey, 8 + <predicant_sdk::WebProofRecord as anchor_lang::Space>::INIT_SPACE, false),
                (post.accounts[3].pubkey, 8 + <predicant::state::WebSource as anchor_lang::Space>::INIT_SPACE, false),
            ];
            if may_send(c, st, terms, bounty, &creates, now).await != bots::Verdict::Send {
                continue;
            }
            let s = match c.send(vec![post], kp, &[]).await {
                Ok(s) => s,
                // Its readings aged past LIVE_POST_SECS before landing: not a failure,
                // fetch fresh ones and post again on the next pass.
                Err(e) if botops::cause_of(&e) == "EvidenceTooOldWhileTrading" => {
                    eprintln!("{}  web evidence landed too late to count; asking the witnesses again", &key.to_string()[..8]);
                    locked(&st.memo).asked.remove(key);
                    return Ok(());
                }
                Err(e) => {
                    botops::send_failed("web_evidence", key, &e);
                    return Err(e);
                }
            };
            botops::sent("web_evidence", key);
            predicant_sdk::health::event("evidence_posted", predicant_sdk::health::Level::Info,
                &format!("Posted {} evidence from source {} ({} witnesses).", if claim == web_result::HOLDS { "YES" } else { "NO" }, i + 1, signers.len()),
                Some(&key.to_string()), None);
            st.sent.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            println!("{}  posted {} evidence from source {} ({} witnesses, {} ms)", &key.to_string()[..8],
                if claim == web_result::HOLDS { "YES" } else { "NO" }, i + 1, signers.len(), s.confirmed_ms.unwrap_or(0));
            claim_so_far = Some(claim);
            have += 1;
        }
    }
    if m.status == status::OBSERVED {
        if let Some(rec) = rec.as_ref().filter(|r| !r.challenged) {
            // f + 1 readings that put the claim in doubt void it.
            for (i, g) in gs.iter().enumerate() {
                if let Some((sightings, signers)) = attest::challenge(m, rec, i as u8, g) {
                    let challenge = ix::contradict_web(&k, &sources[i].url, i as u8, &kp.pubkey(), sightings, &signers);
                    let creates = [(challenge.accounts[3].pubkey, 8 + <predicant::state::WebSource as anchor_lang::Space>::INIT_SPACE, false)];
                    if may_send(c, st, terms, bounty, &creates, now).await != bots::Verdict::Send {
                        break;
                    }
                    if let Err(e) = c.send(vec![challenge], kp, &[]).await {
                        botops::send_failed("challenge", key, &e);
                        return Err(e);
                    }
                    botops::sent("challenge", key);
                    predicant_sdk::health::event("challenged", predicant_sdk::health::Level::Warn,
                        &format!("Challenged the posted claim: {} witnesses saw the opposite on source {}.", signers.len(), i + 1),
                        Some(&key.to_string()), None);
                    st.sent.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    println!("{}  challenged the claim: {} witnesses saw the opposite on source {}", &key.to_string()[..8], signers.len(), i + 1);
                    break;
                }
            }
        }
    }
    let paid = pay_witnesses(c, kp, key, m, &gs, Some((st, terms, now)), Some(known), now).await?;
    if paid > 0 {
        st.sent.fetch_add(paid, std::sync::atomic::Ordering::Relaxed);
        println!("{}  paid {paid} witness(es)", &key.to_string()[..8]);
    }
    Ok(())
}

/// When this keeper started (set as it starts).
static KEEPER_STARTED: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
/// The keeper starts before the witness on this machine is listening: during
/// this long, a witness it can't connect to isn't reported as failing.
const WITNESS_STARTUP_GRACE: Duration = Duration::from_secs(60);

/// A witness that couldn't be reached at all while the keeper was starting.
fn startup_noise(e: &str) -> bool {
    let starting = KEEPER_STARTED.get().is_none_or(|t| t.elapsed() < WITNESS_STARTUP_GRACE);
    starting && (e.contains("error sending request") || e.contains("Connection refused") || e.contains("connection refused"))
}

/// For the health report: which of a market's witnesses answered, which
/// didn't (an event each), and readings of one source that disagree.
fn note_witnesses(st: &KeeperState, key: &Pubkey, gs: &[attest::Gathered], now: i64) {
    use predicant_sdk::health::{self, Level};
    let market = key.to_string();
    {
        let mut seen = locked(&st.witnesses_seen);
        for g in gs {
            for a in &g.attestations {
                seen.answered(&predicant_sdk::witness::address_hex(&a.address), now);
            }
            for (w, e) in g.errors.iter().filter(|(_, e)| !startup_noise(e)) {
                seen.failed(w, e, now);
            }
        }
    }
    for (i, g) in gs.iter().enumerate() {
        for (w, e) in g.errors.iter().filter(|(_, e)| !startup_noise(e)) {
            health::count("witness_failed", "keeper");
            health::event("witness_failed", Level::Warn, &format!("Witness {w} gave no reading of source {}: {e}", i + 1), Some(&market), Some(json!({"witness": w, "source": i})));
        }
        if let Some((yes, no)) = botops::disagreement(g) {
            health::count("disagreements", "witnesses");
            health::event("witness_disagreement", Level::Warn, &format!("Witnesses disagree on source {}: {} saw it hold, {} saw it not hold.", i + 1, yes.len(), no.len()),
                Some(&market), Some(json!({"source": i, "holds": yes, "does_not_hold": no})));
        }
    }
}

/// Price markets whose readings are late or missing: an event the first time
/// each is seen, with why (the keeper's own refusal or failure, or the state
/// of the Pyth feed account). Returns them for the health report.
fn watch_readings(st: &KeeperState, markets: &HashMap<Pubkey, Market>, known: &HashMap<Pubkey, predicant_sdk::rpc::AccountData>, now: i64) -> Vec<botops::LateReading> {
    use predicant_sdk::health::{self, Level};
    let mut out = vec![];
    for (key, m) in markets {
        if m.status == status::SETTLED || !matches!(m.rule, Rule::PythPrice { .. }) || now < m.close_ts + bots::READING_LATE_SECS {
            continue;
        }
        let rd = known.get(&pda::price_readings(key)).and_then(|a| predicant_sdk::decode_price_readings(&a.data));
        let posted: [bool; predicant_sdk::PRICE_READINGS] = std::array::from_fn(|i| rd.as_ref().is_some_and(|r| r.anchors[i].posted));
        let newest = client::pyth_account_for(&m.rule)
            .and_then(|a| known.get(&a))
            .and_then(|a| predicant::pyth::parse_price_update(&a.data).ok())
            .map(|r| r.publish_time);
        let mut notes = locked(&st.readings);
        let late = botops::late_readings(*key, m, posted, newest, notes.why(key, m.close_ts), now, bots::READING_LATE_SECS);
        for l in &late {
            let (what, kind, level) = if l.missed { (255, "readings_missed", Level::Error) } else { (l.reading, "reading_late", Level::Warn) };
            if notes.first(*key, what, now) {
                let msg = if l.missed {
                    format!("Reading {} was never posted and its window has closed: {}.", l.reading, l.why)
                } else {
                    format!("Reading {} is {} s late: {}.", l.reading, now - l.due_ts, l.why)
                };
                health::event(kind, level, &msg, Some(&key.to_string()), Some(json!({"reading": l.reading, "due_ts": l.due_ts, "why": l.why})));
            }
        }
        out.extend(late);
    }
    out.sort_by_key(|l| l.due_ts);
    out
}

/// The keeper's own sections of the health report's `ops`: the witnesses it
/// asked, markets backing off, late readings (from the batch lane's pass,
/// when given) and how each lane's passes go.
fn keeper_sections(st: &KeeperState, late: Option<&[botops::LateReading]>) {
    use predicant_sdk::health;
    let witnesses = locked(&st.witnesses_seen).json();
    health::section("witnesses", move |_| witnesses.clone());
    let waiting = locked(&st.backoff).waiting();
    let backoff = json!({
        "markets": waiting.len(),
        "max_strikes": waiting.first().map_or(0, |w| w.1),
        "slowest": waiting.iter().take(5).map(|(k, n, at)| json!({"market": k.to_string(), "strikes": n, "next_try_ts": at})).collect::<Vec<_>>(),
    });
    health::section("backoff", move |_| backoff.clone());
    if let Some(late) = late {
        let readings: Vec<Value> = late
            .iter()
            .take(10)
            .map(|l| json!({"market": l.market.to_string(), "reading": l.reading, "due_ts": l.due_ts, "missed": l.missed, "why": l.why}))
            .collect();
        health::section("late_readings", move |_| json!(readings));
    }
    let now = health::unix_now();
    let lanes = json!({"batch": locked(&st.batch_lane).json(now), "slow": locked(&st.slow_lane).json(now)});
    health::section("lanes", move |_| lanes.clone());
}

/// What one scan of the chain shows, shared by the keeper's two lanes.
struct KeeperView {
    /// Counts scans, so the slow lane can tell a new one from the last it used.
    seq: u64,
    slot: u64,
    now: i64,
    /// When `now` was read, so later work can tell the chain's time since.
    taken: std::time::Instant,
    sol_usd: Option<f64>,
    /// Every program account (price readings among them) and the Pyth feeds
    /// unsettled price markets read, so per-market work reads nothing more.
    known: HashMap<Pubkey, predicant_sdk::rpc::AccountData>,
    /// Opened markets. One never opened (a price market that never qualified,
    /// or one still being opened) has nothing to clear, observe, settle or pay.
    markets: HashMap<Pubkey, Market>,
    batches: HashMap<Pubkey, Vec<(Pubkey, predicant_sdk::Batch)>>,
}

/// Two RPC calls for the whole pass: every market and batch in one scan, and
/// the clock with the SOL price and the price markets' feeds in one read. (A
/// scan per market made a pass cost about as many calls as there were markets.)
async fn keeper_view(c: &Ctx, seq: u64) -> Result<KeeperView> {
    let snap = client::snapshot(&c.rpc).await?;
    // The SOL feed first (rewards are paid in collateral and costs in SOL), then
    // every other Pyth feed an unsettled price market reads, all in one read.
    let mut feed: Vec<Pubkey> = client::sol_feed_account().into_iter().collect();
    for (_, m) in &snap.markets {
        if let Some(acct) = client::pyth_account_for(&m.rule).filter(|a| m.opened && m.status != status::SETTLED && !feed.contains(a)) {
            feed.push(acct);
        }
    }
    let ((slot, now), extra) = client::clock_and(&c.rpc, &feed).await?;
    let sol_usd = client::sol_feed_account().and(extra.first().cloned().flatten()).and_then(|a| client::sol_price_from(&a.data));
    let client::Snapshot { markets, batches, accounts } = snap;
    let mut known: HashMap<Pubkey, predicant_sdk::rpc::AccountData> = accounts.into_iter().collect();
    for (k, a) in feed.iter().zip(extra) {
        if let Some(a) = a {
            known.insert(*k, a);
        }
    }
    let markets = markets.into_iter().filter(|(_, m)| m.opened).collect();
    Ok(KeeperView { seq, slot, now, taken: std::time::Instant::now(), sol_usd, known, markets, batches })
}

/// Whether the keeper sent `what` on `market` and saw it confirmed moments
/// ago: then a scan taken just before it landed still shows the work, and
/// sending it again would only fail.
fn recently_done(st: &KeeperState, market: &Pubkey, what: &str) -> bool {
    locked(&st.done).get(&(*market, what.to_string())).is_some_and(|t| t.elapsed() < bots::RESEND_AFTER)
}

/// One pass of the batch lane: every market's on-chain work (clearing,
/// delivering, closing batches, posting live price readings, settling),
/// worked out from the scan without another call (a market with nothing to
/// do costs nothing), then sent most urgent first (readings, clears,
/// deliveries, closing batches, settling) and oldest first, at most
/// `bots::BATCH_CONCURRENCY` transactions at a time. Independent transactions
/// don't wait on each other, a market's queued batches are cleared one after
/// another in the same pass, and nothing here waits on a witness or on the
/// chain's history: that is the slow lane's work. Each job has
/// `bots::CHAIN_DEADLINE`, and work not started within
/// `bots::BATCH_START_BUDGET` waits for the next pass, seconds later.
/// Returns whether work is due now or soon (see `bots::work_near`), or this
/// pass sent anything: then the next pass should come at the fast cadence.
async fn keeper_batches(c: &Ctx, kp: &Keypair, st: &KeeperState, v: &KeeperView) -> bool {
    use predicant_sdk::health::{self, Level};
    let started = std::time::Instant::now();
    locked(&st.batch_lane).started(health::unix_now());
    let (slot, now) = (v.slot, v.now);
    locked(&st.budget).start_pass();
    st.noted_budget.store(false, std::sync::atomic::Ordering::Relaxed);
    st.sent.store(0, std::sync::atomic::Ordering::Relaxed);
    locked(&st.done).retain(|_, t| t.elapsed() < bots::RESEND_AFTER);
    let clocks: Vec<bots::MarketClock> = v
        .markets
        .iter()
        .filter(|(_, m)| m.status != status::SETTLED)
        .map(|(k, m)| bots::MarketClock {
            close_ts: m.close_ts,
            orders_waiting: v.batches.get(k).is_some_and(|b| b.iter().any(|(_, b)| !b.orders.is_empty())),
            web_observed: matches!(m.rule, Rule::WebProof { .. }) && m.status == status::OBSERVED,
            readings_until: match &m.rule {
                Rule::PythPrice { max_delay_secs, .. } => Some(m.close_ts + *max_delay_secs as i64),
                _ => None,
            },
            invalid_at: match &m.rule {
                Rule::PythPrice { max_delay_secs, .. } => Some(m.close_ts + *max_delay_secs as i64 + predicant::instructions::resolve::INVALID_GRACE_SECS),
                Rule::WebProof { grace_secs, .. } => Some(m.close_ts + *grace_secs as i64),
                _ => None,
            },
        })
        .collect();
    let near = bots::work_near(&clocks, now);

    let me = kp.pubkey();
    let mut items = vec![];
    for (key, m) in &v.markets {
        let b = v.batches.get(key).map(Vec::as_slice).unwrap_or(&[]);
        let actions = match client::keeper_actions(&c.rpc, &me, key, m, b, slot, now, Some(&v.known)).await {
            Ok(a) => a,
            Err(e) => {
                eprintln!("{}  reading the market: {e}", &key.to_string()[..8]);
                let msg = e.to_string();
                health::failed("read_market", &predicant_sdk::ops::classify(&msg), Some(&key.to_string()), &msg, None);
                continue;
            }
        };
        // Batches queued behind the one being cleared are cleared right after it.
        let queued = if actions.iter().any(|a| bots::action_kind(&a.what) == "clear") {
            client::queued_clears(m, b, slot, now, bots::MAX_CLEARS_PER_PASS - 1)
        } else {
            vec![]
        };
        let since = |id: Option<u64>| id.and_then(|id| b.iter().find(|(_, x)| x.id == id)).map_or(0, |(_, x)| x.close_slot);
        for a in actions.into_iter().chain(queued.into_iter().map(|q| client::clear_action(&me, key, m, q, slot))) {
            if !recently_done(st, key, &a.what) {
                items.push((*key, bots::action_kind(&a.what), since(a.batch), a));
            }
        }
    }
    let jobs = bots::plan(items);
    let mut counts: std::collections::BTreeMap<&'static str, usize> = Default::default();
    counts.insert("markets", v.markets.len());
    {
        let mut by: HashMap<&'static str, std::collections::HashSet<Pubkey>> = HashMap::new();
        for j in &jobs {
            let lane = match j.urgency {
                bots::Urgency::Clear | bots::Urgency::Deliver | bots::Urgency::CloseBatch => "batch_markets",
                bots::Urgency::Reading => "reading_markets",
                bots::Urgency::Settle => "settle_markets",
            };
            by.entry(lane).or_default().insert(j.market);
            by.entry("work_markets").or_default().insert(j.market);
        }
        for (k, s) in by {
            counts.insert(k, s.len());
        }
    }
    counts.insert("transactions", jobs.iter().map(|j| j.steps.len()).sum());
    let start_by = tokio::time::Instant::now() + bots::BATCH_START_BUDGET;
    let jobs = &jobs;
    let ran = bots::bounded_until((0..jobs.len()).collect(), bots::BATCH_JOBS, bots::CHAIN_DEADLINE, start_by, |i| async move {
        let job = &jobs[i];
        let Some(m) = v.markets.get(&job.market) else { return };
        let terms = Terms::of(st, &job.market, m, v.sol_usd);
        if job.urgency != bots::Urgency::Clear {
            for a in &job.steps {
                keeper_send(c, kp, st, &job.market, terms, a, now).await;
            }
            return;
        }
        // A market's clears, in order (one can't go before the one ahead of it); each
        // cleared batch's orders are delivered at once, and the batch closed, while the
        // next is cleared: a closed batch is done within the pass.
        let batches = v.batches.get(&job.market).map(Vec::as_slice).unwrap_or(&[]);
        let mut after = futures::stream::FuturesUnordered::new();
        for a in &job.steps {
            if !keeper_send(c, kp, st, &job.market, terms, a, now).await {
                break;
            }
            if let Some((_, b)) = batches.iter().find(|(_, b)| Some(b.id) == a.batch) {
                after.push(deliver_batch(c, kp, st, &job.market, m, b, terms, now));
            }
        }
        while futures::StreamExt::next(&mut after).await.is_some() {}
    })
    .await;
    let mut timed_out = std::collections::BTreeSet::new();
    let mut deferred = 0;
    for (i, r) in ran {
        match r {
            bots::Ran::Done => {}
            bots::Ran::TimedOut => {
                timed_out.insert(jobs[i].market);
            }
            bots::Ran::NotStarted => deferred += jobs[i].steps.len(),
        }
    }
    for key in &timed_out {
        eprintln!("{}  on-chain work took longer than {} s; left for the next pass", &key.to_string()[..8], bots::CHAIN_DEADLINE.as_secs());
        health::count("timeouts", "chain");
        health::event("chain_timeout", Level::Warn, &format!("On-chain work took longer than {} s; left for the next pass.", bots::CHAIN_DEADLINE.as_secs()), Some(&key.to_string()), None);
    }
    if deferred > 0 {
        eprintln!("keeper: {deferred} transaction(s) left for the next pass (none started after {} s)", bots::BATCH_START_BUDGET.as_secs());
        health::count("timeouts", "deferred");
    }
    counts.insert("timed_out", timed_out.len());
    counts.insert("deferred", deferred);
    let late = watch_readings(st, &v.markets, &v.known, now);
    let ms = started.elapsed().as_millis() as u64;
    if ms > 10_000 {
        eprintln!("keeper: a batch-lane pass took {:.1} s ({} markets with work, {} transactions)", ms as f64 / 1e3,
            counts.get("work_markets").copied().unwrap_or(0), counts.get("transactions").copied().unwrap_or(0));
    }
    locked(&st.batch_lane).finished(health::unix_now(), ms, counts);
    keeper_sections(st, Some(&late));
    near || st.sent.load(std::sync::atomic::Ordering::Relaxed) > 0
}

/// Deliver every order of batch `b`, just cleared by this keeper (fills and
/// refunds alike; each judged like any other work), then close it if all went.
#[allow(clippy::too_many_arguments)]
async fn deliver_batch(c: &Ctx, kp: &Keypair, st: &KeeperState, key: &Pubkey, m: &Market, b: &predicant_sdk::Batch, terms: Terms, now: i64) {
    let me = kp.pubkey();
    let deliveries: Vec<client::KeeperAction> = (0..b.orders.len()).map(|i| client::deliver_action(&me, key, m, b, i)).collect();
    let sent = futures::future::join_all(deliveries.iter().map(|a| keeper_send(c, kp, st, key, terms, a, now))).await;
    if sent.iter().all(|ok| *ok) {
        keeper_send(c, kp, st, key, terms, &client::close_batch_action(key, m, b), now).await;
    }
}

/// What decides how often a web market's witnesses are asked (see `bots::web_ask`).
fn web_clock(m: &Market) -> Option<bots::WebClock> {
    let Rule::WebProof { grace_secs, observe_after, .. } = &m.rule else { return None };
    Some(bots::WebClock {
        close_ts: m.close_ts,
        grace_secs: *grace_secs as i64,
        observe_after: *observe_after,
        observed: m.status == status::OBSERVED,
        has_observation: m.has_observation,
    })
}

/// The readings a price market needs from the feed's past (see `readings::from_history`).
fn history_need(kp: &Keypair, key: &Pubkey, m: &Market, v: &KeeperView) -> Vec<(u8, i64)> {
    if !matches!(m.rule, Rule::PythPrice { .. }) || m.status == status::SETTLED || v.now < m.close_ts {
        return vec![];
    }
    let rd = v.known.get(&pda::price_readings(key)).and_then(|a| predicant_sdk::decode_price_readings(&a.data));
    let live = client::pyth_account_for(&m.rule)
        .and_then(|a| v.known.get(&a))
        .and_then(|a| predicant::pyth::parse_price_update(&a.data).ok())
        .map(|r| (r.publish_time, r.prev_publish_time));
    predicant_sdk::readings::from_history(m, rd.as_ref(), live, v.now, v.slot, Some(&kp.pubkey()))
}

/// One pass of the slow lane, beside the batch lane and never holding it up:
/// web markets' witnesses (evidence, challenges, paying them; claims in
/// their challenge window first) and price readings from the past, eight
/// markets at a time with a deadline each. Markets whose witnesses can't
/// give anything usable yet (before `observe_after`) or any more (the grace
/// period ended without a claim) aren't asked; markets whose witnesses or
/// history keep running out of time back off.
async fn keeper_slow(c: &Ctx, kp: &Keypair, st: &KeeperState, v: &KeeperView) {
    use predicant_sdk::health::{self, Level};
    let started = std::time::Instant::now();
    locked(&st.slow_lane).started(health::unix_now());
    let now = v.now;
    let mut counts: std::collections::BTreeMap<&'static str, usize> = Default::default();
    // (market, is web, in a challenge window)
    let mut work: Vec<(Pubkey, bool, bool)> = vec![];
    {
        let (web_backoff, history_backoff) = (locked(&st.backoff), locked(&st.history_backoff));
        for (k, m) in &v.markets {
            if m.status == status::SETTLED {
                continue;
            }
            if let Some(clock) = web_clock(m) {
                let key = match bots::web_ask(&clock, now) {
                    bots::WebAsk::Wait => "web_waiting",
                    bots::WebAsk::Over => "web_over",
                    bots::WebAsk::Every(_) if !web_backoff.ready(k, now) => "web_backoff",
                    bots::WebAsk::Every(_) => {
                        work.push((*k, true, clock.observed));
                        "web_markets"
                    }
                };
                *counts.entry(key).or_default() += 1;
            } else if !history_need(kp, k, m, v).is_empty() {
                if history_backoff.ready(k, now) {
                    work.push((*k, false, false));
                    *counts.entry("history_markets").or_default() += 1;
                } else {
                    *counts.entry("history_backoff").or_default() += 1;
                }
            }
        }
        // Claims in their challenge window first, then readings from the past, then
        // the other web markets; those that have run out of time before go last.
        work.sort_by_key(|(k, web, observed)| {
            let strikes = if *web { web_backoff.strikes(k) } else { history_backoff.strikes(k) };
            (!*observed, *web, strikes, *k)
        });
    }
    let results: std::sync::Mutex<Vec<(Pubkey, bool, bool)>> = Default::default();
    let results_ref = &results;
    bots::bounded(work, bots::KEEPER_CONCURRENCY, st.web_deadline.max(bots::HISTORY_DEADLINE) + Duration::from_secs(5), |(key, web, _)| async move {
        let Some(m) = v.markets.get(&key) else { return };
        let finished = if web {
            tokio::time::timeout(st.web_deadline, async {
                // The chain's time now, not at the scan: live evidence must be posted
                // within seconds of its fetch (see attest::evidence).
                let now = now + v.taken.elapsed().as_secs() as i64;
                if let Err(e) = keeper_web(c, kp, &key, m, now, st, v.sol_usd, &v.known).await {
                    eprintln!("{}  web evidence: {e:#}", &key.to_string()[..8]);
                    // A failed send was counted where it happened; anything else is asking the witnesses.
                    if e.downcast_ref::<botops::SendFailure>().is_none() {
                        let cause = botops::cause_of(&e);
                        health::failed("ask_witnesses", &cause, Some(&key.to_string()), &format!("{e:#}"), None);
                    }
                }
            })
            .await
            .is_ok()
        } else {
            let terms = Terms::of(st, &key, m, v.sol_usd);
            tokio::time::timeout(bots::HISTORY_DEADLINE, keeper_history(c, kp, st, &key, m, v.slot, now, terms, &v.known)).await.is_ok()
        };
        locked(results_ref).push((key, web, finished));
    })
    .await;
    {
        let (mut web_backoff, mut history_backoff) = (locked(&st.backoff), locked(&st.history_backoff));
        for (key, web, finished) in results.into_inner().unwrap_or_else(|e| e.into_inner()) {
            match (web, finished) {
                (true, true) => web_backoff.finished(&key),
                (false, true) => history_backoff.finished(&key),
                (true, false) => {
                    let wait = web_backoff.timed_out(key, now);
                    eprintln!("{}  witnesses took longer than {} s; trying again in {wait} s", &key.to_string()[..8], st.web_deadline.as_secs());
                    health::count("timeouts", "web");
                    health::event("witness_timeout", Level::Warn,
                        &format!("The market's witnesses took longer than {} s; trying again in {wait} s.", st.web_deadline.as_secs()),
                        Some(&key.to_string()), Some(json!({"wait_secs": wait, "strikes": web_backoff.strikes(&key)})));
                }
                (false, false) => {
                    let wait = history_backoff.timed_out(key, now);
                    eprintln!("{}  a reading from the past took longer than {} s; trying again in {wait} s", &key.to_string()[..8], bots::HISTORY_DEADLINE.as_secs());
                    health::count("timeouts", "history");
                    health::event("history_timeout", Level::Warn,
                        &format!("Taking a reading from the past took longer than {} s; trying again in {wait} s.", bots::HISTORY_DEADLINE.as_secs()),
                        Some(&key.to_string()), Some(json!({"wait_secs": wait, "strikes": history_backoff.strikes(&key)})));
                }
            }
        }
    }
    let ms = started.elapsed().as_millis() as u64;
    if ms > 60_000 {
        eprintln!("keeper: a slow-lane pass took {:.0} s ({} web markets asked, {} readings from the past)", ms as f64 / 1e3,
            counts.get("web_markets").copied().unwrap_or(0), counts.get("history_markets").copied().unwrap_or(0));
    }
    locked(&st.slow_lane).finished(health::unix_now(), ms, counts);
    keeper_sections(st, None);
}

/// A line for the log, once a minute: how the two lanes' passes went.
fn lane_summary(st: &KeeperState) -> String {
    let now = predicant_sdk::health::unix_now();
    let (b, s) = (locked(&st.batch_lane).clone(), locked(&st.slow_lane).clone());
    let (b_max, b_n) = b.window(now);
    let (s_max, s_n) = s.window(now);
    let n = |l: &bots::LaneStats, k: &str| l.counts.get(k).copied().unwrap_or(0);
    format!(
        "keeper: batch lane {b_n} passes in 10 min, last {:.1} s, slowest {:.1} s ({} markets, {} with batches to clear/deliver/close, {} transactions); slow lane {s_n} passes, last {:.1} s, slowest {:.1} s ({} web markets due, {} waiting for their result time, {} backing off, {} readings from the past){}",
        b.last_ms as f64 / 1e3, b_max as f64 / 1e3, n(&b, "markets"), n(&b, "batch_markets"), n(&b, "transactions"),
        s.last_ms as f64 / 1e3, s_max as f64 / 1e3, n(&s, "web_markets"), n(&s, "web_waiting"), n(&s, "web_backoff"), n(&s, "history_markets"),
        s.running_since.map(|t| format!("; a slow pass running for {} s", now - t)).unwrap_or_default(),
    )
}

/// The gateway's fingerprint of every program account (GET /v1/health), or
/// None when it can't be had (no gateway, another program, an old gateway).
async fn gateway_version(c: &Ctx, gateway: &str) -> Option<String> {
    let url = format!("{}/v1/health", gateway.trim_end_matches('/'));
    let v: Value = c.http.get(url).timeout(Duration::from_secs(2)).send().await.ok()?.json().await.ok()?;
    if v["program_id"].as_str() != Some(&predicant_sdk::PROGRAM_ID.to_string()) {
        return None;
    }
    v["accounts_version"].as_str().map(String::from)
}

/// Send one piece of a market's on-chain work if it pays for itself or the
/// market is sponsored, within the budget. Returns whether it went through.
async fn keeper_send(c: &Ctx, kp: &Keypair, st: &KeeperState, key: &Pubkey, terms: Terms, a: &client::KeeperAction, now: i64) -> bool {
    use predicant_sdk::health::{self, Level};
    let kind = bots::action_kind(&a.what);
    let v = may_send(c, st, terms, a.reward, &a.creates, now).await;
    if v != bots::Verdict::Send {
        tracing::debug!(market = %key, what = %a.what, verdict = ?v, "skipped");
        // A refused reading or settlement holds the market up: say so (deliveries and
        // clearing on strangers' unpaid markets are refused routinely, and only counted).
        if matches!(kind, "reading" | "settle" | "observe") {
            let reason = bots::verdict_key(v);
            if kind == "reading" {
                locked(&st.readings).note(*key, format!("the keeper refused to post it ({reason})"), now);
            }
            // Expected on a stranger's market that pays too little; a problem on a sponsored one or over budget.
            let level = if terms.sponsored || v == bots::Verdict::OverBudget { Level::Warn } else { Level::Info };
            health::event("keeper_refused", level, &format!("The keeper won't {} ({reason}).", a.what), Some(&key.to_string()),
                Some(json!({"action": kind, "reason": reason})));
        }
        return false;
    }
    // At most `bots::BATCH_CONCURRENCY` of the batch lane's transactions in flight.
    let sent = {
        let _turn = st.in_flight.acquire().await;
        c.send(a.ixs.clone(), kp, &[]).await
    };
    match sent {
        Ok(s) => {
            locked(&st.done).insert((*key, a.what.clone()), std::time::Instant::now());
            st.sent.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            botops::sent(kind, key);
            match kind {
                "reading" => health::event("reading_posted", Level::Info, &format!("Posted {}.", a.what.trim_start_matches("post ")), Some(&key.to_string()), None),
                "settle" => health::event("settled", Level::Info, &format!("Settled: {}.", a.what.trim_start_matches("settle ")), Some(&key.to_string()), None),
                _ => {}
            }
            if c.json {
                println!("{}", json!({"market": key.to_string(), "action": a.what, "tx": sent_json(&s)}));
            } else {
                println!("{}  {}  ({} ms)", &key.to_string()[..8], a.what, s.confirmed_ms.unwrap_or(0));
            }
            true
        }
        // Clearing a before-deadline batch too soon after its last order (the
        // scan's clock lagged the chain's): not a failure, the next pass clears it.
        Err(e) if kind == "clear" && botops::cause_of(&e) == "BatchWaitingForEvidenceWindow" => {
            tracing::debug!(market = %key, what = %a.what, "waiting for the evidence window");
            false
        }
        Err(e) => {
            eprintln!("{}  {} failed: {e:#}", &key.to_string()[..8], a.what);
            let cause = botops::send_failed(kind, key, &e);
            if kind == "reading" {
                locked(&st.readings).note(*key, format!("posting it failed ({cause})"), now);
            }
            false
        }
    }
}

/// Price readings the live feed account can no longer supply (the keeper was
/// late, or down, past the reading window) or can't replace, posted from the
/// feed's history: Hermes's first update at or after each reading's time,
/// posted as a fully verified update in the same transaction as the market's
/// `observe_pyth`, and closed again so its rent comes back. Same rules as other
/// work: it must pay for itself (the keeper bounty) or be in a sponsored market,
/// and it comes out of the budget.
#[allow(clippy::too_many_arguments)]
async fn keeper_history(
    c: &Ctx,
    kp: &Keypair,
    st: &KeeperState,
    key: &Pubkey,
    m: &Market,
    slot: u64,
    now: i64,
    terms: Terms,
    known: &HashMap<Pubkey, predicant_sdk::rpc::AccountData>,
) {
    let Rule::PythPrice { feed_id, .. } = &m.rule else { return };
    let tag = &key.to_string()[..8];
    let readings_key = pda::price_readings(key);
    let rd = known.get(&readings_key).and_then(|a| predicant_sdk::decode_price_readings(&a.data));
    let live = client::pyth_account_for(&m.rule)
        .and_then(|a| known.get(&a))
        .and_then(|a| predicant::pyth::parse_price_update(&a.data).ok())
        .map(|r| (r.publish_time, r.prev_publish_time));
    let need = predicant_sdk::readings::from_history(m, rd.as_ref(), live, now, slot, Some(&kp.pubkey()));
    if need.is_empty() {
        return;
    }
    // Accounts an earlier posting left open (an error or a timeout mid-way).
    if !st.pyth_open.list().is_empty() {
        if let Err(e) = st.pyth_open.close_all(&c.rpc, kp).await {
            eprintln!("{tag}  closing accounts left by an earlier posting failed: {e}");
        }
    }
    // Updates published by the window's end land up to half a minute after it:
    // the history is looked over once that's past.
    let settled_history = predicant_sdk::readings::window_end(m).is_some_and(|end| now >= end + predicant_sdk::pyth_history::LAND_SECS);
    for (i, at) in need {
        let cached = locked(&st.hermes).get(&(*feed_id, at)).cloned();
        let update = match cached {
            Some(Ok(u)) => u,
            Some(Err(retry_at)) if now < retry_at => continue,
            _ if !settled_history && c.pyth_key.is_none() => continue,
            _ => match history_update(c, st, key, m, i, at, now).await {
                Ok(u) => {
                    locked(&st.hermes).insert((*feed_id, at), Ok(u.clone()));
                    u
                }
                Err((why, retry)) => {
                    use predicant_sdk::health::{self, Level};
                    eprintln!("{tag}  reading {i} needs the feed's update at {at} from its history: {why}");
                    locked(&st.readings).note(*key, format!("reading {i} needs Pyth's history, which couldn't supply it: {why}"), now);
                    if locked(&st.readings).first(*key, 100 + i, now) {
                        health::event(
                            "history_failed",
                            if retry { Level::Warn } else { Level::Error },
                            &format!("Reading {i} couldn't be taken from Pyth's history: {why}."),
                            Some(&key.to_string()),
                            Some(json!({"reading": i, "moment": at, "why": why, "will_retry": retry})),
                        );
                    }
                    // The history won't change: a lasting no isn't asked again.
                    locked(&st.hermes).insert((*feed_id, at), Err(if retry { now + HERMES_RETRY_SECS } else { i64::MAX }));
                    continue;
                }
            },
        };
        let (slots, msg) = match history_slots(m, rd.as_ref(), now, slot, &update) {
            Ok(x) => x,
            Err(e) => {
                eprintln!("{tag}  Hermes's update at {at}: {e:#}");
                continue;
            }
        };
        if slots.is_empty() {
            // Published after the window (the feed was down), or no earlier than the posted reading.
            tracing::debug!(market = %key, at, publish_time = msg.publish_time, "history can't fill a reading");
            continue;
        }
        let me = kp.pubkey();
        let observe = |pu: &Pubkey| slots.iter().map(|&j| ix::observe_pyth(key, &me, pu, j)).collect::<Vec<_>>();
        let receiver_fee = predicant_sdk::pyth_post::update_fee(&c.rpc).await.unwrap_or(0);
        let Some(fee) = predicant_sdk::pyth_post::posting_fee(&me, &update, feed_id, &observe, false, receiver_fee) else {
            eprintln!("{tag}  Hermes's update at {at} doesn't fit in transactions");
            continue;
        };
        let creates = [(readings_key, 8 + <predicant_sdk::PriceReadings as anchor_lang::Space>::INIT_SPACE, false)];
        let v = may_send_paying(c, st, terms, client::bounty(m), &creates, fee, now).await;
        if v != bots::Verdict::Send {
            tracing::debug!(market = %key, reading = i, verdict = ?v, "history posting skipped");
            continue;
        }
        let what = format!("post the Pyth update published at {} (from its history) as reading {:?}", msg.publish_time, slots);
        match predicant_sdk::pyth_post::post(&c.rpc, kp, &update, feed_id, &observe, false, &st.pyth_open).await {
            Ok(p) => {
                st.sent.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                botops::sent("reading", key);
                if c.json {
                    println!("{}", json!({"market": key.to_string(), "action": what, "signatures": p.signatures, "price_update": p.price_update.to_string()}));
                } else {
                    println!("{tag}  {what}");
                }
                // One posting (three or four transactions) a pass keeps the market
                // inside its deadline; the next pass, seconds later, does the rest.
                break;
            }
            Err(e) => {
                eprintln!("{tag}  {what} failed: {e}");
                let cause = botops::send_failed("reading", key, &anyhow!("{e}"));
                locked(&st.readings).note(*key, format!("posting it from Pyth's history failed ({cause})"), now);
                // Don't pay for the same failing posting every pass.
                locked(&st.hermes).insert((*feed_id, at), Err(now + HERMES_RETRY_SECS));
            }
        }
    }
    // Moments no unsettled market can use any more.
    let horizon = now - predicant::instructions::resolve::INVALID_GRACE_SECS - 3_600;
    locked(&st.hermes).retain(|(_, at), _| *at >= horizon);
}

/// The update a reading at `at` needs from the past: from Hermes when there's
/// a key (`PYTH_API_KEY`), else, or when Hermes fails, rebuilt from the chain's
/// history of the feed's sponsored account (through the keeper's RPC, at most
/// `pyth_history::MAX_CALLS` calls). The error says why each source failed and
/// whether trying again later could help.
async fn history_update(
    c: &Ctx,
    st: &KeeperState,
    key: &Pubkey,
    m: &Market,
    i: u8,
    at: i64,
    now: i64,
) -> std::result::Result<predicant_sdk::pyth_post::AccumulatorUpdate, (String, bool)> {
    use predicant_sdk::health::{self, Level};
    let Rule::PythPrice { feed_id, .. } = &m.rule else { return Err(("not a price market".into(), false)) };
    let mut why = vec![];
    let mut retry = false;
    if c.pyth_key.is_some() {
        match hermes_fetch(c, feed_id, at).await {
            Ok(u) => {
                health::event("reading_recovered", Level::Info, &format!("Took reading {i}'s update from Hermes."), Some(&key.to_string()), Some(json!({"reading": i, "moment": at, "source": "hermes"})));
                return Ok(u);
            }
            Err(e) => {
                why.push(format!("Hermes: {e:#}"));
                retry = true;
            }
        }
    }
    let Some(feed_account) = client::pyth_account_for(&m.rule) else {
        why.push("no known sponsored account for this feed".into());
        return Err((why.join("; "), retry));
    };
    let until = predicant_sdk::readings::window_end(m).unwrap_or(at);
    match st.history.update_at(&c.rpc, &feed_account, feed_id, at, until, now, predicant_sdk::pyth_history::MAX_CALLS).await {
        Ok(f) => {
            let how = if f.canonical { "the first update at or after the reading time" } else { "not the first update at or after the reading time (its previous one came after it)" };
            health::event(
                "reading_recovered",
                Level::Info,
                &format!("Rebuilt reading {i}'s update from the chain's history: published at {}, {how}, in {} RPC calls.", f.message.publish_time, f.calls),
                Some(&key.to_string()),
                Some(json!({"reading": i, "moment": at, "source": "chain", "publish_time": f.message.publish_time, "canonical": f.canonical, "rpc_calls": f.calls, "transaction": f.signature})),
            );
            Ok(f.update)
        }
        Err(e) => {
            why.push(format!("chain history: {} ({} RPC calls)", e.reason, e.calls));
            Err((why.join("; "), retry || e.retry))
        }
    }
}

/// Standard normal CDF.
fn phi(x: f64) -> f64 {
    0.5 * (1.0 + erf(x / std::f64::consts::SQRT_2))
}
fn erf(x: f64) -> f64 {
    // Abramowitz–Stegun 7.1.26
    let t = 1.0 / (1.0 + 0.3275911 * x.abs());
    let y = 1.0 - (((((1.061405429 * t - 1.453152027) * t) + 1.421413741) * t - 0.284496736) * t + 0.254829592) * t * (-x * x).exp();
    if x >= 0.0 { y } else { -y }
}

/// One market-maker pass over the price markets it trusts (see `bots::MmGuards`).
async fn mm_pass(c: &Ctx, kp: &Keypair, vol: f64, edge: f64, max_spend: f64, g: &bots::MmGuards) -> Result<()> {
    // Two RPC calls a pass: one scan for every market and batch, one read for the
    // clock, the Pyth feeds the markets use and our balances in them.
    let snap = client::snapshot(&c.rpc).await?;
    let now_guess = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0);
    let markets: Vec<(Pubkey, Market)> = snap
        .markets
        .iter()
        .cloned()
        // The chain clock is read below; the local one only skips markets far past close.
        .filter(|(_, m)| m.opened && m.status == status::TRADING && now_guess < m.close_ts + 60 && matches!(m.rule, Rule::PythPrice { .. }))
        .collect();
    if markets.is_empty() {
        return Ok(());
    }
    let mut feeds: Vec<Pubkey> = markets.iter().filter_map(|(_, m)| client::pyth_account_for(&m.rule)).collect();
    feeds.sort();
    feeds.dedup();
    // Our YES and NO balances in every market ride along in the same read: a
    // market maker at its exposure cap otherwise read two accounts a market a pass.
    let mut keys = feeds.clone();
    for (_, m) in &markets {
        keys.push(pda::outcome_ata(&kp.pubkey(), &m.yes_mint));
        keys.push(pda::outcome_ata(&kp.pubkey(), &m.no_mint));
    }
    let ((slot, now), got) = client::clock_and(&c.rpc, &keys).await?;
    let fetched: HashMap<Pubkey, Vec<u8>> = keys.iter().copied().zip(got).filter_map(|(k, a)| a.map(|a| (k, a.data))).collect();
    let feed_data = &fetched;
    let held = |ata: Pubkey| fetched.get(&ata).filter(|d| d.len() >= 72).map(|d| u64::from_le_bytes(d[64..72].try_into().unwrap())).unwrap_or(0);
    let batches = &snap.batches;
    // Why markets were passed over, counted for the health report.
    let skip = |why: &str| predicant_sdk::health::count("skipped", why);
    for (key, m) in markets {
        if now >= m.close_ts - 5 {
            skip("closing");
            continue;
        }
        let Rule::PythPrice { test, expo, max_conf_bps, .. } = m.rule.clone() else { continue };
        let Some(acct) = client::pyth_account_for(&m.rule) else { continue };
        let Some(data) = feed_data.get(&acct) else {
            skip("no_price");
            continue;
        };
        let Ok(r) = predicant::pyth::parse_price_update(data) else {
            skip("no_price");
            continue;
        };
        if r.expo != expo || r.price <= 0 {
            skip("no_price");
            continue;
        }
        if let Some(why) = bots::mm_refuses(g, &key, &m, r.publish_time, now) {
            tracing::debug!(market = %key, why, "skipped");
            skip(bots::mm_reason_key(why));
            continue;
        }
        // A price the market itself would find too uncertain isn't one to trade on.
        if (r.conf as u128) * 10_000 > (max_conf_bps as u128) * (r.price as u128) {
            skip("price_uncertain");
            continue;
        }
        let s = r.price as f64;
        let tau = ((m.close_ts - now).max(1) as f64) / (365.0 * 86_400.0);
        // Lognormal chance the closing price ends at or above k.
        let p_above = |k: f64| -> f64 {
            if k <= 0.0 {
                return 1.0;
            }
            phi(((s / k).ln() - 0.5 * vol * vol * tau) / (vol * tau.sqrt()))
        };
        let fair = match test {
            PriceTest::Level { cmp: Cmp::Gte | Cmp::Gt, level } if level > 0 => p_above(level as f64),
            PriceTest::Level { cmp: Cmp::Lte | Cmp::Lt, level } if level > 0 => 1.0 - p_above(level as f64),
            PriceTest::Level { .. } => continue,
            PriceTest::Move { bps } => {
                if m.open_price <= 0 {
                    continue;
                }
                let k = m.open_price as f64 * (1.0 + bps as f64 / 10_000.0);
                if bps > 0 { p_above(k) } else { 1.0 - p_above(k) }
            }
            PriceTest::Range { low, high } => (p_above(low as f64) - p_above(high as f64)).max(0.0),
        };
        // Wait while any of our orders is still in an uncleared batch.
        let pending = batches.get(&key).map(Vec::as_slice).unwrap_or(&[]);
        if pending.iter().any(|(_, b)| b.status == predicant_sdk::batch_status::OPEN && b.orders.iter().any(|o| o.owner == kp.pubkey())) {
            skip("own_order_pending");
            continue;
        }
        // The batch collecting orders now, from the same scan (see `client::open_batch`).
        let open = if m.open_batch_live && slot < m.open_batch_close_slot && m.next_batch_id > 0 {
            pending.iter().find(|(_, b)| b.id == m.next_batch_id - 1).map(|(_, b)| b.clone())
        } else {
            None
        };
        // The price the market will be at once orders already waiting clear.
        let market_p = match open.as_ref() {
            Some(b) if !b.orders.is_empty() => {
                let (_, cl) = predicant_sdk::clearing::find_mask(&m.lmsr(), &b.orders, m.fee_rate_bps());
                predicant_sdk::lmsr::price_yes(&m.lmsr().shifted(cl.d_yes, cl.d_no)).to_num::<f64>()
            }
            _ => predicant_sdk::price_yes(&m),
        };
        let (sd, gap) = if fair > market_p + edge {
            (side::YES, fair - market_p)
        } else if fair < market_p - edge {
            (side::NO, market_p - fair)
        } else {
            skip("no_edge");
            continue;
        };
        let budget = units(max_spend * (gap / 0.2).min(1.0), m.collateral_decimals).max(10_000);
        // The placement fee is charged on top of the limit.
        let Some(sizing) = budget.checked_sub(m.order_fee).filter(|b| *b > 0) else { continue };
        let Some(q) = quote::shares_for_budget(&m, open.as_ref(), sd, sizing, 300) else { continue };
        // Don't push the price past fair value.
        let after = if sd == side::YES { q.price_yes_after } else { 1.0 - q.price_yes_after };
        let fair_side = if sd == side::YES { fair } else { 1.0 - fair };
        if after > fair_side {
            continue;
        }
        // The fees are part of the price: trade only if fair value still beats it by `edge` a share.
        if !bots::worth_it(q.shares, fair_side, q.amount, q.fee, m.order_fee, edge) {
            skip("fees_eat_edge");
            continue;
        }
        let yes = held(pda::outcome_ata(&kp.pubkey(), &m.yes_mint));
        let no = held(pda::outcome_ata(&kp.pubkey(), &m.no_mint));
        if !bots::within_exposure(yes, no, market_p, q.suggested_limit + m.order_fee, units(g.max_exposure, m.collateral_decimals)) {
            skip("exposure_cap");
            continue;
        }
        let kk = MarketKeys::from_market(key, &m);
        let batch_id = client::batch_for_new_order(&m, slot);
        match c.send(vec![ix::place_order(&kk, &kp.pubkey(), batch_id, sd, true, q.shares, q.suggested_limit)], kp, &[]).await {
            Ok(_) => {
                botops::sent("order", &key);
                println!(
                    "{}  fair {:.1}% vs market {:.1}%: ordered {} for at most {:.2} (+{:.2} placement fee)",
                    &key.to_string()[..8], fair * 100.0, market_p * 100.0, if sd == side::YES { "YES" } else { "NO" },
                    display(q.suggested_limit, m.collateral_decimals), display(m.order_fee, m.collateral_decimals)
                )
            }
            Err(e) => {
                eprintln!("{}  order failed: {e:#}", &key.to_string()[..8]);
                botops::send_failed("order", &key, &e);
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn history_reads_as_a_record_with_markets_newest_first() {
        let v = json!({
            "summary": {"pnl": 5_959_000, "realized": 5_959_000, "open_pnl": -20_000, "cost": 7_541_000, "received": 10_000_000, "value": 2_000_000, "fees": 77_000},
            "record": {"markets": 3, "settled": 2, "won": 1, "lost": 1, "even": 0, "win_rate": 0.5,
                       "best": {"market": "A", "title": "Will BOS win?", "pnl": 5_959_000}, "worst": {"market": "B", "title": "SOL ≥ $150?", "pnl": -3_536_000}},
            "calibration": {"shares": 15_000_000, "buckets": [
                {"from": 0.0, "to": 0.2, "orders": 0},
                {"from": 0.4, "to": 0.6, "orders": 1, "avg_price": 0.4, "won_rate": 1.0}]},
            "income": {"settle_bounties": {"amount": 50_000, "count": 1}, "keeper_rewards": {"amount": 0, "count": 0},
                       "witness_pay": {"amount": 0, "count": 0}, "slash_rewards_lamports": {"amount": 0, "count": 0},
                       "creator": {"markets": 0, "subsidy": 0, "fees_earned": 0}},
            "markets": [{"market": "A", "title": "Will BOS win?", "result": "won", "outcome": "yes", "pnl": 5_959_000},
                        {"market": "C", "title": "ETH ≥ $4k?", "result": "open", "pnl": -20_000}],
        });
        let out = history_human(&v);
        assert!(out.starts_with("Gain or loss +$5.96 (realized +$5.96, open −$0.02)"), "{out}");
        assert!(out.contains("3 markets, 2 settled: 1 won, 1 lost, 0 even (50% won)"), "{out}");
        assert!(out.contains("Worst: −$3.54 SOL ≥ $150?"), "{out}");
        assert!(out.contains("paid 40.0¢ on average  won 100%"), "{out}");
        assert!(!out.contains("0–20"), "empty buckets are left out: {out}");
        assert!(out.contains("Settlement bounties: $0.05 (1×)"), "{out}");
        assert!(out.contains("won, settled YES"), "{out}");
    }

    fn s(x: &str) -> Option<String> {
        Some(x.to_string())
    }

    #[test]
    fn badges_as_lines() {
        let v = json!({
            "claimable": 1, "owned": 0, "attested_available": false,
            "badges": [
                {"name": "Regular", "tier": "bronze", "state": "locked", "progress": {"text": "7 / 10 orders"}, "description": "Have 10, 50 or 250 orders filled."},
                {"name": "Market Maker", "tier": null, "state": "claimable", "progress": {"text": "1 / 1 markets"}, "description": "Create a market."}
            ]
        });
        let s = badges_human(&v);
        assert!(s.starts_with("1 claimable, 0 held"));
        assert!(s.contains("Regular (bronze)") && s.contains("7 / 10 orders"));
        assert!(s.contains("Market Maker") && s.contains("claimable"));
        assert!(s.contains("can't vouch"));
    }

    #[test]
    fn trades_as_lines() {
        let v = json!({
            "now": 1000,
            "summary": {"trades_1h": 2, "volume_24h": 3_500_000, "traders_24h": 1},
            "trades": [
                {"ts": 940, "trader": "AbCdEfGhIjKlMn", "action": "buy", "shares": 2_000_000, "side": "yes", "price": 0.615, "status": "filled", "title": "SOL/USD ≥ 80", "market": "M"},
                {"ts": null, "trader": "Zz", "action": "sell", "shares": 500_000, "side": "no", "price": null, "status": "placed", "title": null, "market": "M2"}
            ],
            "next": "M2:1:0"
        });
        let out = trades_human(&v);
        assert!(out.starts_with("2 trades in the last hour · 3.50 traded in 24 h · 1 traders in 24 h"), "{out}");
        assert!(out.contains("AbCd…KlMn"), "{out}");
        assert!(out.contains("buy 2.00 YES @ 61.5¢  filled  SOL/USD ≥ 80"), "{out}");
        assert!(out.contains("sell 0.50 NO  placed  M2"), "{out}");
        assert!(out.ends_with("More: --before M2:1:0\n"), "{out}");
        assert!(trades_human(&json!({"trades": [], "summary": {}})).contains("No trades yet."));
    }

    #[test]
    fn price_tests_from_flags() {
        assert_eq!(price_test_arg(-8, s("180.25"), None, None, None, None).unwrap(), PriceTest::Level { cmp: Cmp::Gte, level: 18_025_000_000 });
        assert_eq!(price_test_arg(-8, None, s("90000"), None, None, None).unwrap(), PriceTest::Level { cmp: Cmp::Lt, level: 9_000_000_000_000 });
        assert_eq!(price_test_arg(-8, None, None, s("5"), None, None).unwrap(), PriceTest::Move { bps: 500 });
        assert_eq!(price_test_arg(-8, None, None, None, s("2.5"), None).unwrap(), PriceTest::Move { bps: -250 });
        assert_eq!(
            price_test_arg(-8, None, None, None, None, Some(vec!["170".into(), "190.5".into()])).unwrap(),
            PriceTest::Range { low: 17_000_000_000, high: 19_050_000_000 }
        );
        assert!(price_test_arg(-8, s("1"), s("2"), None, None, None).is_err(), "two tests");
        assert!(price_test_arg(-8, None, None, None, None, None).is_err(), "no test");
        assert!(price_test_arg(-8, None, None, None, None, Some(vec!["190".into(), "170".into()])).is_err(), "low above high");
        assert!(price_test_arg(-8, None, None, s("0"), None, None).is_err(), "zero move");
        assert!(price_test_arg(-8, None, None, None, s("100"), None).is_err(), "fall of 100%");
        assert!(price_test_arg(-8, None, None, s("2.555"), None, None).is_err(), "too many decimals");
        assert!(price_test_arg(-8, s("-5"), None, None, None, None).is_err(), "negative");
    }

    #[test]
    fn tags_are_checked_like_the_program() {
        assert_eq!(checked_tags(&["NBA".into(), "Playoffs".into()]).unwrap(), vec!["nba", "playoffs"]);
        assert!(checked_tags(&[]).is_err());
        assert!(checked_tags(&["a b".into()]).unwrap_err().to_string().contains("letters, digits"));
        assert!(checked_tags(&["nba".into(), "NBA".into()]).unwrap_err().to_string().contains("twice"));
        assert!(checked_tags(&["a".into(), "b".into(), "c".into(), "d".into()]).unwrap_err().to_string().contains("1 to 3"));
        assert_eq!(tags_words(&["nba".into(), "playoffs".into()]), "#nba #playoffs");
    }

    #[test]
    fn tags_fit_in_a_create_transaction() {
        let creator = Pubkey::new_unique();
        let spec = EventSpec { version: 1, rule: Rule::TokenSupply { mint: Pubkey::new_unique(), cmp: Cmp::Gte, threshold: 1 }, close_ts: 2_000_000_000 };
        let params = MarketParams { b: 100_000_000, initial_price_bps: 5000, fee_bps: 200, batch_slots: 10, challenge_slots: 600, keeper_bounty: 0, max_vault: 0, witness_fee: 0, clear_reward: 0, clear_reserve: 0, order_fee: 10_000 };
        let (market, ixs) = ix::create_and_open(&creator, &spec, &params, &Pubkey::new_unique(), &TOKEN_PROGRAM);
        let x = "x".repeat(24);
        let tag = ix::tag_market(&creator, &creator, &market, &[x.as_str(), "b", "c"]);
        assert!(fits_one_tx(&[ixs[0].clone(), tag], &creator));
    }

    #[test]
    fn default_threshold_tolerates_the_most_faults() {
        assert_eq!((1..=6).map(default_threshold).collect::<Vec<_>>(), vec![Some(1), Some(2), Some(3), Some(3), Some(4), None]);
        assert!(check_panel(&[[1; 20], [2; 20], [3; 20], [4; 20]], 4).is_ok());
        assert!(check_panel(&[[1; 20], [2; 20], [3; 20], [4; 20]], 2).is_err());
        assert!(check_panel(&[[1; 20], [1; 20]], 2).is_err(), "duplicate");
    }

    fn att(addr: u8, fetched_at: i64, extracted: &str) -> attest::Attestation {
        attest::Attestation {
            address: [addr; 20],
            result: web_result::HOLDS,
            reason: String::new(),
            sighting: predicant_sdk::Sighting { fetched_at, http_status: 200, content_sha256: [0; 32], extracted: extracted.into(), signature: [0; 65] },
        }
    }

    #[test]
    fn opening_readings_must_agree_with_pyth() {
        // Pyth 150.00 at t = 1000.
        let g = attest::Gathered {
            attestations: vec![
                att(1, 990, "150.1"),
                att(2, 995, "160"),   // 6.7% off
                att(3, 1_100, "149.5"),
                att(4, 850, "150"),   // too early
                att(5, 1_010, "151.2"),
            ],
            errors: vec![],
        };
        let (s, w) = price_evidence(&g, 3, -8, 15_000_000_000, 1_000).unwrap();
        assert_eq!(w, vec![[1; 20], [3; 20], [5; 20]]);
        assert_eq!(s.len(), 3);
        assert!(price_evidence(&g, 4, -8, 15_000_000_000, 1_000).is_none());
        let (_, w) = volume_evidence(&g, 2, 1_100).unwrap();
        assert_eq!(w, vec![[1; 20], [2; 20]]);
        assert!(volume_evidence(&g, 2, 1_700).is_none(), "older than ten minutes");
    }
}
