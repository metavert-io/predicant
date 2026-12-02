//! `predicant`: every Predicant action from the command line, plus the keeper
//! and market-maker bots. Every command takes `--json`.

use std::path::PathBuf;
use std::str::FromStr;
use std::time::Duration;

use anchor_lang::prelude::Pubkey;
use anchor_lang::solana_program::instruction::Instruction;
use anyhow::{anyhow, bail, Context, Result};
use clap::{Parser, Subcommand, ValueEnum};
use predicant_sdk::client::{self, parse_pubkey};
use predicant_sdk::ix::{self, MarketKeys};
use predicant_sdk::rpc::Rpc;
use predicant_sdk::{
    feeds, order_state, outcome, outcome_name, pda, quote, render, side, status, status_name, tx, Cmp, EventSpec, Market,
    MarketParams, Rule, TOKEN_PROGRAM,
};
use serde_json::{json, Value};
use solana_keypair::Keypair;
use solana_signer::Signer;

#[derive(Parser)]
#[command(name = "predicant", version, about = "Open prediction markets on Solana, settled by code")]
struct Cli {
    /// Solana JSON-RPC endpoint.
    #[arg(long, env = "PREDICANT_RPC", default_value = "https://api.devnet.solana.com", global = true)]
    rpc: String,
    /// Keypair file that signs and pays.
    #[arg(long, env = "PREDICANT_KEYPAIR", global = true)]
    keypair: Option<PathBuf>,
    /// Collateral mint for new markets (devnet test USDC).
    #[arg(long, env = "PREDICANT_COLLATERAL", global = true)]
    collateral: Option<String>,
    /// Print machine-readable JSON.
    #[arg(long, global = true)]
    json: bool,
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// List markets.
    Markets {
        #[arg(long)]
        status: Option<String>,
        #[arg(long, default_value_t = 50)]
        limit: usize,
    },
    /// Show one market: rule in words, price, batch, observation.
    Show { market: String },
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
        #[arg(long, default_value_t = 300)]
        slippage_bps: u16,
    },
    /// Sell YES or NO shares (joins the open batch).
    Sell {
        market: String,
        side: SideArg,
        #[arg(long)]
        shares: f64,
        #[arg(long, default_value_t = 300)]
        slippage_bps: u16,
    },
    /// Deliver your cleared orders (keepers usually do this for you).
    Claim { market: String },
    /// Mint or redeem complete YES+NO sets at exactly 1 collateral each.
    Sets { market: String, action: SetsAction, amount: f64 },
    /// Post the deciding reading (Pyth or on-chain account) after close.
    Observe {
        market: String,
        /// A specific PriceUpdateV2 account (defaults to the sponsored feed account).
        #[arg(long)]
        price_update: Option<String>,
    },
    /// Settle a market whose reading is final (or INVALID if none arrived in time).
    Settle { market: String },
    /// Redeem everything you hold in a settled market.
    Redeem { market: String },
    /// Market creator: withdraw fees and, after settlement, leftover collateral.
    Withdraw { market: String },
    /// Question markets: propose an outcome, or dispute with twice the bond.
    /// The evidence link is stored on-chain with its SHA-256 (fetched now unless given).
    Bond {
        market: String,
        choice: ChoiceArg,
        #[arg(long)]
        evidence: String,
        /// SHA-256 of the evidence (hex); by default the CLI fetches the link and hashes it.
        #[arg(long)]
        evidence_sha256: Option<String>,
    },
    /// Question markets: commit a staked vote (prints the salt to keep).
    VoteCommit { market: String, choice: ChoiceArg, stake: f64 },
    /// Question markets: reveal a committed vote.
    VoteReveal { market: String, choice: ChoiceArg, salt: String },
    /// Question markets: collect a bond's payout after settlement.
    ClaimBond { market: String, round: u8, #[arg(long)] poster: Option<String> },
    /// Question markets: collect a vote's payout after settlement.
    ClaimVote { market: String, #[arg(long)] voter: Option<String> },
    /// Your positions.
    Positions { owner: Option<String> },
    /// Live Pyth prices of known feeds.
    Feeds,
    /// Run a keeper: clear batches, deliver orders, post readings, settle. Earns fees and bounties.
    Keeper {
        #[arg(long, default_value_t = 1000)]
        interval_ms: u64,
        /// Run one pass and exit.
        #[arg(long)]
        once: bool,
    },
    /// Run a market-maker bot on SOL/USD price markets (fair value from Pyth and volatility).
    Mm {
        /// Annualised volatility used for fair value.
        #[arg(long, default_value_t = 0.6)]
        vol: f64,
        /// Minimum edge (probability points) before trading.
        #[arg(long, default_value_t = 0.03)]
        edge: f64,
        /// Most collateral per order.
        #[arg(long, default_value_t = 5.0)]
        max_spend: f64,
        #[arg(long, default_value_t = 4000)]
        interval_ms: u64,
    },
    /// Devnet test USDC: create the mint (`init`) or mint to an address.
    Faucet {
        #[command(subcommand)]
        action: FaucetAction,
    },
    /// Program and network facts.
    Info,
}

#[derive(Subcommand)]
enum CreateKind {
    /// YES if a Pyth price is above/below a threshold at close.
    Price {
        #[arg(long, default_value = "SOL/USD")]
        feed: String,
        /// YES if price ≥ this.
        #[arg(long, conflicts_with = "below")]
        above: Option<f64>,
        /// YES if price < this.
        #[arg(long)]
        below: Option<f64>,
        #[arg(long, default_value_t = 100)]
        max_conf_bps: u16,
        #[arg(long, default_value_t = 120)]
        max_delay_secs: u32,
    },
    /// YES if a token account holds at least N tokens at close.
    Balance {
        #[arg(long)]
        account: String,
        #[arg(long)]
        at_least: f64,
        #[arg(long, default_value_t = 6)]
        decimals: u8,
    },
    /// YES if a mint's supply is at least N at close.
    Supply {
        #[arg(long)]
        mint: String,
        #[arg(long)]
        at_least: f64,
        #[arg(long, default_value_t = 6)]
        decimals: u8,
    },
    /// A question in words, settled by bonded proposals and, if disputed, a staked vote.
    Question {
        #[arg(long)]
        text: String,
        #[arg(long)]
        source: String,
        #[arg(long, default_value_t = 10.0)]
        bond: f64,
        /// Most collateral the vault may hold (≤ 25× bond).
        #[arg(long, default_value_t = 200.0)]
        max_vault: f64,
    },
}

#[derive(clap::Args)]
struct CreateParams {
    /// Close time: RFC 3339, unix seconds, or relative like +10m, +2h, +3d.
    #[arg(long, global = true, default_value = "+1h")]
    at: String,
    /// Liquidity (LMSR b) in collateral units.
    #[arg(long, global = true, default_value_t = 100.0)]
    liquidity: f64,
    /// Opening YES probability.
    #[arg(long, global = true, default_value_t = 0.5)]
    open: f64,
    #[arg(long, global = true, default_value_t = 100)]
    fee_bps: u16,
    #[arg(long, global = true, default_value_t = 10)]
    batch_slots: u16,
    #[arg(long, global = true, default_value_t = 150)]
    challenge_slots: u32,
    /// Paid to the keeper whose reading decides the market.
    #[arg(long, global = true, default_value_t = 1.0)]
    bounty: f64,
}

#[derive(Clone, Copy, ValueEnum)]
enum SideArg {
    Yes,
    No,
}
#[derive(Clone, Copy, ValueEnum)]
enum ChoiceArg {
    Yes,
    No,
    Invalid,
}
#[derive(Clone, Copy, ValueEnum)]
enum SetsAction {
    Mint,
    Redeem,
}
#[derive(Subcommand)]
enum FaucetAction {
    /// Create a new 6-decimal test USDC mint whose authority is the keypair.
    Init,
    /// Mint test USDC to an owner.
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
impl ChoiceArg {
    fn code(self) -> u8 {
        match self {
            ChoiceArg::Yes => outcome::YES,
            ChoiceArg::No => outcome::NO,
            ChoiceArg::Invalid => outcome::INVALID,
        }
    }
}

struct Ctx {
    rpc: Rpc,
    keypair: Option<PathBuf>,
    collateral: Option<String>,
    json: bool,
}

impl Ctx {
    fn signer(&self) -> Result<Keypair> {
        let p = self.keypair.clone().ok_or_else(|| anyhow!("this command needs --keypair (or PREDICANT_KEYPAIR)"))?;
        tx::load_keypair(&p).map_err(|e| anyhow!(e))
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
        tx::send(&self.rpc, &all, payer, extra, false).await.map_err(|e| match e.program_error() {
            Some(name) => anyhow!("{name}: {e}"),
            None => anyhow!("{e}"),
        })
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

fn units(x: f64, decimals: u8) -> u64 {
    (x * 10f64.powi(decimals as i32)).round() as u64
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

pub fn market_json(key: &Pubkey, m: &Market) -> Value {
    let d = m.collateral_decimals;
    json!({
        "address": key.to_string(),
        "event_id": hex::encode(m.event_id),
        "creator": m.creator.to_string(),
        "title": render::market_title(m),
        "rule_kind": render::rule_kind(&m.rule),
        "rule_text": render::rule_text(&m.rule, m.close_ts),
        "close_ts": m.close_ts,
        "status": status_name(m.status),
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
    })
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt().with_env_filter(tracing_subscriber::EnvFilter::from_default_env()).with_writer(std::io::stderr).init();
    let cli = Cli::parse();
    let c = Ctx { rpc: Rpc::new(&cli.rpc), keypair: cli.keypair, collateral: cli.collateral, json: cli.json };
    match cli.cmd {
        Cmd::Info => {
            let slot = c.rpc.slot("confirmed").await?;
            c.out(
                || format!("program {}\nrpc {}\nslot {}", predicant_sdk::PROGRAM_ID, cli.rpc, slot),
                json!({"program_id": predicant_sdk::PROGRAM_ID.to_string(), "rpc": cli.rpc, "slot": slot}),
            );
        }
        Cmd::Markets { status: want, limit } => {
            let ms = client::markets(&c.rpc).await?;
            let rows: Vec<(Pubkey, Market)> = ms
                .into_iter()
                .filter(|(_, m)| want.as_deref().map(|w| status_name(m.status) == w).unwrap_or(true))
                .take(limit)
                .collect();
            c.out(
                || {
                    if rows.is_empty() {
                        return "No markets yet.".into();
                    }
                    rows.iter()
                        .map(|(k, m)| {
                            format!(
                                "{:>5.1}%  {:<9} {}\n        {}",
                                predicant_sdk::price_yes(m) * 100.0,
                                if m.status == status::SETTLED { outcome_name(m.outcome) } else { status_name(m.status) },
                                render::market_title(m),
                                k
                            )
                        })
                        .collect::<Vec<_>>()
                        .join("\n")
                },
                json!({"markets": rows.iter().map(|(k, m)| market_json(k, m)).collect::<Vec<_>>()}),
            );
        }
        Cmd::Show { market } => {
            let (key, m) = c.load(&market).await?;
            let (slot, now) = c.clock().await?;
            let open = client::open_batch(&c.rpc, &key, &m, slot).await?;
            let mut v = market_json(&key, &m);
            v["open_batch"] = open.as_ref().map(|b| json!({"id": b.id, "close_slot": b.close_slot, "orders": b.orders.len()})).unwrap_or(Value::Null);
            v["slot"] = json!(slot);
            c.out(
                || {
                    let mut s = format!(
                        "{}\nYES {:.1}%   status {}   outcome {}\n\n{}\n\nCloses {} ({}).",
                        render::market_title(&m),
                        predicant_sdk::price_yes(&m) * 100.0,
                        status_name(m.status),
                        outcome_name(m.outcome),
                        render::rule_text(&m.rule, m.close_ts),
                        render::fmt_time(m.close_ts),
                        if now >= m.close_ts { "closed".to_string() } else { format!("in {} s", m.close_ts - now) }
                    );
                    if let Some(b) = &open {
                        s += &format!("\nBatch {} is open with {} orders; it closes at slot {} (now {}).", b.id, b.orders.len(), b.close_slot, slot);
                    }
                    if m.has_observation {
                        s += &format!("\nObserved value {} published at {} by {}.", m.obs_value, render::fmt_time(m.obs_publish_time), m.obs_by);
                    }
                    s
                },
                v,
            );
        }
        Cmd::Create { kind, p } => {
            let kp = c.signer()?;
            let (_, now) = c.clock().await?;
            let close_ts = parse_time(&p.at, now)?;
            let collateral = parse_pubkey(c.collateral.as_deref().ok_or_else(|| anyhow!("set --collateral (devnet test USDC mint)"))?)
                .map_err(|e| anyhow!(e))?;
            let cmint = c.rpc.account(&collateral).await?.ok_or_else(|| anyhow!("collateral mint not found"))?;
            let decimals = cmint.data[44];
            let mut max_vault = 0;
            let rule = match kind {
                CreateKind::Price { feed, above, below, max_conf_bps, max_delay_secs } => {
                    let f = feeds::by_symbol(&feed).ok_or_else(|| anyhow!("unknown feed {feed}"))?;
                    let (cmp, x) = match (above, below) {
                        (Some(x), None) => (Cmp::Gte, x),
                        (None, Some(x)) => (Cmp::Lt, x),
                        _ => bail!("give --above or --below"),
                    };
                    Rule::PythPrice {
                        feed_id: f.id(),
                        cmp,
                        threshold: (x * 10f64.powi(-f.expo)).round() as i64,
                        expo: f.expo,
                        max_conf_bps,
                        max_delay_secs,
                    }
                }
                CreateKind::Balance { account, at_least, decimals: d } => Rule::TokenBalance {
                    account: parse_pubkey(&account).map_err(|e| anyhow!(e))?,
                    cmp: Cmp::Gte,
                    threshold: units(at_least, d),
                },
                CreateKind::Supply { mint, at_least, decimals: d } => Rule::TokenSupply {
                    mint: parse_pubkey(&mint).map_err(|e| anyhow!(e))?,
                    cmp: Cmp::Gte,
                    threshold: units(at_least, d),
                },
                CreateKind::Question { text, source, bond, max_vault: mv } => {
                    max_vault = units(mv, decimals);
                    Rule::Question { text, source, proposal_bond: units(bond, decimals) }
                }
            };
            let spec = EventSpec { version: 1, rule, close_ts };
            let params = MarketParams {
                b: units(p.liquidity, decimals),
                initial_price_bps: (p.open * 10_000.0).round() as u16,
                fee_bps: p.fee_bps,
                batch_slots: p.batch_slots,
                challenge_slots: p.challenge_slots,
                keeper_bounty: units(p.bounty, decimals),
                max_vault,
            };
            let cprog = cmint_owner(&c.rpc, &collateral).await?;
            let (market, ixs) = ix::create_and_open(&kp.pubkey(), &spec, &params, &collateral, &cprog);
            // The two steps go in separate transactions when they don't fit in one.
            let (create, open) = (ixs[0].clone(), ixs[1].clone());
            let s1 = c.send(vec![create], &kp, &[]).await?;
            let s2 = c.send(vec![open], &kp, &[]).await?;
            let m = client::market(&c.rpc, &market).await?.ok_or_else(|| anyhow!("market not found after create"))?;
            c.out(
                || format!("Created {}\n  {}\n  worst-case loss {:.2}\n{}\n{}", render::market_title(&m), market, display(m.subsidy, decimals), sent_line(&s1), sent_line(&s2)),
                json!({"market": market.to_string(), "event_id": hex::encode(spec.event_id()), "title": render::market_title(&m), "subsidy": display(m.subsidy, decimals), "tx": [sent_json(&s1), sent_json(&s2)]}),
            );
        }
        Cmd::Quote { market, side: sd, sell, shares, budget } => {
            let (key, m) = c.load(&market).await?;
            let (slot, _) = c.clock().await?;
            let open = client::open_batch(&c.rpc, &key, &m, slot).await?;
            let d = m.collateral_decimals;
            let q = match (shares, budget) {
                (Some(s), _) => quote::quote(&m, open.as_ref(), sd.code(), !sell, units(s, d), 300),
                (None, Some(b)) if !sell => quote::shares_for_budget(&m, open.as_ref(), sd.code(), units(b, d), 300),
                _ => bail!("give --shares, or --budget for a buy"),
            }
            .ok_or_else(|| anyhow!("no fill possible at that size"))?;
            c.out(
                || format!("{} {:.4} shares: {:.4} + fee {:.4}  (avg {:.4}; YES after batch {:.1}%)", if sell { "sell" } else { "buy" }, display(q.shares, d), display(q.amount, d), display(q.fee, d), q.avg_price, q.price_yes_after * 100.0),
                serde_json::to_value(&q)?,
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
                (None, Some(b)) => quote::shares_for_budget(&m, open.as_ref(), sd.code(), units(b, d), slippage_bps),
                _ => bail!("give --shares or --budget"),
            }
            .ok_or_else(|| anyhow!("no fill possible at that size"))?;
            let k = MarketKeys::from_market(key, &m);
            let batch_id = client::batch_for_new_order(&m, slot);
            let s = c.send(vec![ix::place_order(&k, &kp.pubkey(), batch_id, sd.code(), true, q.shares, q.suggested_limit)], &kp, &[]).await?;
            c.out(
                || format!("Order in batch {batch_id}: buy {:.4} {} for at most {:.4}. It fills at the batch price when a keeper clears it.\n{}", display(q.shares, d), if sd.code() == side::YES { "YES" } else { "NO" }, display(q.suggested_limit, d), sent_line(&s)),
                json!({"batch_id": batch_id, "shares": q.shares, "limit": q.suggested_limit, "quote": q, "tx": sent_json(&s)}),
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
            let s = c.send(vec![ix::place_order(&k, &kp.pubkey(), batch_id, sd.code(), false, q.shares, q.suggested_limit)], &kp, &[]).await?;
            c.out(
                || format!("Order in batch {batch_id}: sell {:.4} for at least {:.4}.\n{}", display(q.shares, d), display(q.suggested_limit, d), sent_line(&s)),
                json!({"batch_id": batch_id, "quote": q, "tx": sent_json(&s)}),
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
        Cmd::Observe { market, price_update } => {
            let kp = c.signer()?;
            let (key, m) = c.load(&market).await?;
            let target = match (&m.rule, price_update) {
                (Rule::PythPrice { .. }, Some(p)) => parse_pubkey(&p).map_err(|e| anyhow!(e))?,
                (Rule::PythPrice { .. }, None) => client::pyth_account_for(&m.rule).ok_or_else(|| anyhow!("no known account for this feed; pass --price-update"))?,
                (Rule::TokenSupply { mint, .. }, _) => *mint,
                (Rule::TokenBalance { account, .. }, _) => *account,
                (Rule::Question { .. }, _) => bail!("question markets settle by `bond`"),
            };
            let ixx = if matches!(m.rule, Rule::PythPrice { .. }) { ix::observe_pyth(&key, &kp.pubkey(), &target) } else { ix::observe_account(&key, &kp.pubkey(), &target) };
            let s = c.send(vec![ixx], &kp, &[]).await?;
            c.out(|| format!("Reading posted.\n{}", sent_line(&s)), json!({"tx": sent_json(&s)}));
        }
        Cmd::Settle { market } => {
            let kp = c.signer()?;
            let (key, m) = c.load(&market).await?;
            let k = MarketKeys::from_market(key, &m);
            let ixs = if matches!(m.rule, Rule::Question { .. }) {
                vec![ix::create_ata_idempotent(&kp.pubkey(), &kp.pubkey(), &k.collateral_mint, &k.collateral_program), ix::settle_question(&k, &kp.pubkey())]
            } else {
                let owner = if m.has_observation { m.obs_by } else { kp.pubkey() };
                vec![ix::create_ata_idempotent(&kp.pubkey(), &owner, &k.collateral_mint, &k.collateral_program), ix::settle(&k, &kp.pubkey(), &owner)]
            };
            let s = c.send(ixs, &kp, &[]).await?;
            let m = client::market(&c.rpc, &key).await?.unwrap();
            c.out(|| format!("Settled: {}.\n{}", outcome_name(m.outcome).to_uppercase(), sent_line(&s)), json!({"outcome": outcome_name(m.outcome), "tx": sent_json(&s)}));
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
        Cmd::Bond { market, choice, evidence, evidence_sha256 } => {
            let kp = c.signer()?;
            let (key, m) = c.load(&market).await?;
            let round = if m.status == status::TRADING { 0 } else { m.dispute_round + 1 };
            let hash: [u8; 32] = match evidence_sha256 {
                Some(h) => hex::decode(h.trim()).ok().and_then(|v| v.try_into().ok()).ok_or_else(|| anyhow!("--evidence-sha256 must be 64 hex characters"))?,
                None => {
                    use sha2::Digest;
                    let body = reqwest::get(&evidence).await.context("fetch evidence")?.bytes().await?;
                    sha2::Sha256::digest(&body).into()
                }
            };
            let s = c.send(vec![ix::post_bond(&MarketKeys::from_market(key, &m), &kp.pubkey(), round, choice.code(), &evidence, hash)], &kp, &[]).await?;
            c.out(
                || format!("Bond posted (round {round}) with evidence {evidence} (sha256 {}).\n{}", hex::encode(hash), sent_line(&s)),
                json!({"round": round, "evidence": evidence, "evidence_sha256": hex::encode(hash), "tx": sent_json(&s)}),
            );
        }
        Cmd::VoteCommit { market, choice, stake } => {
            let kp = c.signer()?;
            let (key, m) = c.load(&market).await?;
            let salt: [u8; 32] = rand::random();
            let commitment = ix::vote_commitment(choice.code(), &salt, &kp.pubkey());
            // Save the salt before sending: without it the vote cannot be revealed.
            let dir = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default().join(".config/predicant/votes");
            std::fs::create_dir_all(&dir)?;
            let file = dir.join(format!("{}-{}.json", key, kp.pubkey()));
            std::fs::write(&file, serde_json::to_string_pretty(&json!({"market": key.to_string(), "voter": kp.pubkey().to_string(), "choice": format!("{:?}", choice.code()), "salt": hex::encode(salt)}))?)?;
            eprintln!("salt saved to {}", file.display());
            let s = c.send(vec![ix::commit_vote(&MarketKeys::from_market(key, &m), &kp.pubkey(), commitment, units(stake, m.collateral_decimals))], &kp, &[]).await?;
            let salt_hex = hex::encode(salt);
            c.out(|| format!("Vote committed. Keep this salt to reveal later:\n  {salt_hex}\n{}", sent_line(&s)), json!({"salt": salt_hex, "tx": sent_json(&s)}));
        }
        Cmd::VoteReveal { market, choice, salt } => {
            let kp = c.signer()?;
            let (key, m) = c.load(&market).await?;
            let raw = hex::decode(salt.trim()).context("salt must be hex")?;
            let sb: [u8; 32] = raw.try_into().map_err(|_| anyhow!("salt must be 32 bytes (64 hex characters)"))?;
            let s = c.send(vec![ix::reveal_vote(&MarketKeys::from_market(key, &m), &kp.pubkey(), choice.code(), sb)], &kp, &[]).await?;
            c.out(|| format!("Vote revealed.\n{}", sent_line(&s)), json!({"tx": sent_json(&s)}));
        }
        Cmd::ClaimBond { market, round, poster } => {
            let kp = c.signer()?;
            let (key, m) = c.load(&market).await?;
            let k = MarketKeys::from_market(key, &m);
            let poster = match poster { Some(p) => parse_pubkey(&p).map_err(|e| anyhow!(e))?, None => kp.pubkey() };
            let s = c.send(vec![ix::create_ata_idempotent(&kp.pubkey(), &poster, &k.collateral_mint, &k.collateral_program), ix::claim_bond(&k, &poster, round)], &kp, &[]).await?;
            c.out(|| format!("Bond paid out.\n{}", sent_line(&s)), json!({"tx": sent_json(&s)}));
        }
        Cmd::ClaimVote { market, voter } => {
            let kp = c.signer()?;
            let (key, m) = c.load(&market).await?;
            let k = MarketKeys::from_market(key, &m);
            let voter = match voter { Some(p) => parse_pubkey(&p).map_err(|e| anyhow!(e))?, None => kp.pubkey() };
            let s = c.send(vec![ix::create_ata_idempotent(&kp.pubkey(), &voter, &k.collateral_mint, &k.collateral_program), ix::claim_vote(&k, &voter)], &kp, &[]).await?;
            c.out(|| format!("Vote paid out.\n{}", sent_line(&s)), json!({"tx": sent_json(&s)}));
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
        Cmd::Feeds => {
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
        Cmd::Keeper { interval_ms, once } => {
            let kp = c.signer()?;
            eprintln!("keeper {} watching program {}", kp.pubkey(), predicant_sdk::PROGRAM_ID);
            loop {
                if let Err(e) = keeper_pass(&c, &kp).await {
                    eprintln!("keeper pass failed: {e:#}");
                }
                if once {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(interval_ms)).await;
            }
        }
        Cmd::Mm { vol, edge, max_spend, interval_ms } => {
            let kp = c.signer()?;
            eprintln!("market maker {} (vol {vol}, edge {edge})", kp.pubkey());
            loop {
                if let Err(e) = mm_pass(&c, &kp, vol, edge, max_spend).await {
                    eprintln!("mm pass failed: {e:#}");
                }
                tokio::time::sleep(Duration::from_millis(interval_ms)).await;
            }
        }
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
                    c.out(|| format!("Test USDC mint: {}\n{}", mint.pubkey(), sent_line(&s)), json!({"mint": mint.pubkey().to_string(), "tx": sent_json(&s)}));
                }
                FaucetAction::Mint { to, amount } => {
                    let mint = parse_pubkey(c.collateral.as_deref().ok_or_else(|| anyhow!("set --collateral"))?).map_err(|e| anyhow!(e))?;
                    let to = parse_pubkey(&to).map_err(|e| anyhow!(e))?;
                    let s = c.send(faucet_ixs(&kp.pubkey(), &mint, &to, units(amount, 6)), &kp, &[]).await?;
                    c.out(|| format!("Sent {amount} test USDC to {to}.\n{}", sent_line(&s)), json!({"tx": sent_json(&s)}));
                }
            }
        }
    }
    Ok(())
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

async fn keeper_pass(c: &Ctx, kp: &Keypair) -> Result<()> {
    let (slot, now) = c.clock().await?;
    for (key, m) in client::markets(&c.rpc).await? {
        if m.status == status::SETTLED && m.next_to_clear == m.next_batch_id {
            // still deliver any unclaimed orders below
        }
        let actions = client::keeper_actions(&c.rpc, &kp.pubkey(), &key, &m, slot, now).await?;
        for a in actions {
            match c.send(a.ixs, kp, &[]).await {
                Ok(s) => {
                    if c.json {
                        println!("{}", json!({"market": key.to_string(), "action": a.what, "tx": sent_json(&s)}));
                    } else {
                        println!("{}  {}  ({} ms)", &key.to_string()[..8], a.what, s.confirmed_ms.unwrap_or(0));
                    }
                }
                Err(e) => eprintln!("{}  {} failed: {e:#}", &key.to_string()[..8], a.what),
            }
        }
    }
    Ok(())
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

async fn mm_pass(c: &Ctx, kp: &Keypair, vol: f64, edge: f64, max_spend: f64) -> Result<()> {
    let (slot, now) = c.clock().await?;
    for (key, m) in client::markets(&c.rpc).await? {
        if !m.opened || m.status != status::TRADING || now >= m.close_ts - 5 {
            continue;
        }
        let Rule::PythPrice { cmp, threshold, expo, .. } = m.rule.clone() else { continue };
        let Some(acct) = client::pyth_account_for(&m.rule) else { continue };
        let Some(a) = c.rpc.account(&acct).await? else { continue };
        let Ok(r) = predicant::pyth::parse_price_update(&a.data) else { continue };
        if r.expo != expo || r.price <= 0 || threshold <= 0 {
            continue;
        }
        let s = r.price as f64;
        let k = threshold as f64;
        let tau = ((m.close_ts - now).max(1) as f64) / (365.0 * 86_400.0);
        let d2 = ((s / k).ln() - 0.5 * vol * vol * tau) / (vol * tau.sqrt());
        let p_above = phi(d2);
        let fair = match cmp {
            Cmp::Gte | Cmp::Gt => p_above,
            Cmp::Lte | Cmp::Lt => 1.0 - p_above,
        };
        // Wait while any of our orders is still in an uncleared batch.
        let pending = client::batches(&c.rpc, &key).await?;
        if pending.iter().any(|(_, b)| b.status == predicant_sdk::batch_status::OPEN && b.orders.iter().any(|o| o.owner == kp.pubkey())) {
            continue;
        }
        let open = client::open_batch(&c.rpc, &key, &m, slot).await?;
        // The price the market will be at once orders already waiting clear.
        let market_p = match open.as_ref() {
            Some(b) if !b.orders.is_empty() => {
                let (_, cl) = predicant_sdk::clearing::find_mask(&m.lmsr(), &b.orders, m.fee_bps);
                predicant_sdk::lmsr::price_yes(&m.lmsr().shifted(cl.d_yes, cl.d_no)).to_num::<f64>()
            }
            _ => predicant_sdk::price_yes(&m),
        };
        let (sd, gap) = if fair > market_p + edge { (side::YES, fair - market_p) } else if fair < market_p - edge { (side::NO, market_p - fair) } else { continue };
        let budget = units(max_spend * (gap / 0.2).min(1.0), m.collateral_decimals).max(10_000);
        let Some(q) = quote::shares_for_budget(&m, open.as_ref(), sd, budget, 300) else { continue };
        // Don't push the price past fair value.
        let after = if sd == side::YES { q.price_yes_after } else { 1.0 - q.price_yes_after };
        let fair_side = if sd == side::YES { fair } else { 1.0 - fair };
        if after > fair_side {
            continue;
        }
        let kk = MarketKeys::from_market(key, &m);
        let batch_id = client::batch_for_new_order(&m, slot);
        match c.send(vec![ix::place_order(&kk, &kp.pubkey(), batch_id, sd, true, q.shares, budget)], kp, &[]).await {
            Ok(_) => println!("{}  fair {:.1}% vs market {:.1}%: bought {} worth {:.2}", &key.to_string()[..8], fair * 100.0, market_p * 100.0, if sd == side::YES { "YES" } else { "NO" }, display(budget, m.collateral_decimals)),
            Err(e) => eprintln!("{}  order failed: {e:#}", &key.to_string()[..8]),
        }
    }
    Ok(())
}
