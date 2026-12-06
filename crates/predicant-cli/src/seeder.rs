//! The price-market seeder (`predicant seed-prices`): keeps a few Pyth price
//! markets open near the live price, so the devnet site always has crypto
//! markets worth trading instead of stale, one-sided ones.
//!
//! Each pass reads the live SOL/USD and BTC/USD prices from Pyth's sponsored
//! accounts and plans dollar levels about 3% and 7% above and below them
//! ("above" markets on the levels over the price, "below" markets on the ones
//! under it), rounded to round numbers, closing at 21:00 UTC tomorrow, on the
//! coming Friday and at the end of the month. It skips any market that already
//! exists (same feed, comparison, level and close, or a level within
//! `min_gap_pct` of one), any level the price is already past, and stops at a
//! daily limit, a SOL floor and when collateral runs low. Every market goes
//! through `create_market`, the code `predicant create price` runs: create,
//! the witnesses' volume check, the opening price, open. Settled markets it
//! created are withdrawn from, which returns their leftover collateral.
//!
//! The planning is pure (this file's first half, tested below); the pass
//! (second half) reads the chain, sends, and reports like the other bots.

use std::collections::HashSet;

use anchor_lang::prelude::Pubkey;
use chrono::{Datelike, Duration as CDuration, NaiveDate, Weekday};
use predicant_sdk::feeds::{self, Feed};
use predicant_sdk::{Cmp, PriceTest, Rule};
use serde_json::{json, Value};

// ---------------------------------------------------------------- planning (pure)

/// How long each market runs: tomorrow, the coming Friday, the month's end.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Horizon {
    Daily,
    Weekly,
    Monthly,
}

impl Horizon {
    pub fn parse(s: &str) -> Option<Horizon> {
        match s.trim().to_ascii_lowercase().as_str() {
            "daily" | "day" => Some(Horizon::Daily),
            "weekly" | "week" => Some(Horizon::Weekly),
            "monthly" | "month" => Some(Horizon::Monthly),
            _ => None,
        }
    }

    /// Also the market's tag.
    pub fn name(self) -> &'static str {
        match self {
            Horizon::Daily => "daily",
            Horizon::Weekly => "weekly",
            Horizon::Monthly => "monthly",
        }
    }
}

/// Which way a market asks: YES if the closing price is at or above the level
/// (`--above`), or below it (`--below`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Side {
    Above,
    Below,
}

impl Side {
    pub fn name(self) -> &'static str {
        match self {
            Side::Above => "above",
            Side::Below => "below",
        }
    }

    /// The side a level test counts as (equal and not-equal tests: neither).
    pub fn of(cmp: Cmp) -> Option<Side> {
        match cmp {
            Cmp::Gte | Cmp::Gt => Some(Side::Above),
            Cmp::Lte | Cmp::Lt => Some(Side::Below),
            _ => None,
        }
    }
}

/// When markets close and stop trading.
#[derive(Clone, Copy, Debug)]
pub struct Schedule {
    /// Hour of the day (UTC) every market closes at.
    pub close_hour: u32,
    /// Trading stops this many seconds before close (`--trading-end -1h`).
    pub stop_before: i64,
    /// A market must leave at least this long for trading; else its close moves on.
    pub min_trading: i64,
}

fn at_hour(d: NaiveDate, hour: u32) -> i64 {
    d.and_hms_opt(hour.min(23), 0, 0).expect("valid time").and_utc().timestamp()
}

fn last_day_of_month(year: i32, month: u32) -> NaiveDate {
    let (y, m) = if month == 12 { (year + 1, 1) } else { (year, month + 1) };
    NaiveDate::from_ymd_opt(y, m, 1).expect("valid date") - CDuration::days(1)
}

/// Each horizon's close (unix seconds), in the order asked:
/// - daily: 21:00 UTC tomorrow, or the first day after it that leaves
///   `min_trading` before trading stops;
/// - weekly: the first Friday 21:00 after the daily close (on Thursday and
///   Friday that is next week's: tomorrow is already the daily);
/// - monthly: the month's last day at 21:00, if it falls after the daily
///   close and isn't the weekly close; else the next month's.
pub fn closes(now: i64, horizons: &[Horizon], s: &Schedule) -> Vec<(Horizon, i64)> {
    let today = chrono::DateTime::from_timestamp(now, 0).map(|t| t.date_naive()).unwrap_or_default();
    let enough = |close: i64| close - s.stop_before - now >= s.min_trading;
    let mut d = today + CDuration::days(1);
    while !enough(at_hour(d, s.close_hour)) {
        d += CDuration::days(1);
    }
    let daily = at_hour(d, s.close_hour);
    let mut f = d + CDuration::days(1);
    while f.weekday() != Weekday::Fri {
        f += CDuration::days(1);
    }
    let weekly = at_hour(f, s.close_hour);
    let (mut y, mut m) = (today.year(), today.month());
    let monthly = loop {
        let c = at_hour(last_day_of_month(y, m), s.close_hour);
        let clashes = horizons.contains(&Horizon::Weekly) && c == weekly;
        if c > daily && !clashes && enough(c) {
            break c;
        }
        (y, m) = if m == 12 { (y + 1, 1) } else { (y, m + 1) };
    };
    horizons
        .iter()
        .map(|h| {
            (*h, match h {
                Horizon::Daily => daily,
                Horizon::Weekly => weekly,
                Horizon::Monthly => monthly,
            })
        })
        .collect()
}

/// The round-number step for a level `pct` percent from `spot`: 1, 2.5 or 5
/// times a power of ten, the largest no bigger than the distance divided by
/// 1.6, so a level lands within a third of the distance of its aim (a 3%
/// level between 2% and 4%). BTC at $46,000: $500 at 3%, $1,000 at 7%; SOL
/// at $62: $1 at 3%, $2.50 at 7%; SOL at $150: $2.50 and $5. At least a cent.
pub fn nice_step(spot: f64, pct: f64) -> f64 {
    let target = spot * pct.abs() / 100.0 / 1.6;
    if target.is_nan() || target <= 0.01 {
        return 0.01;
    }
    let mut best = 0.01;
    let mut p = 0.01f64;
    while p <= target {
        for m in [1.0, 2.5, 5.0] {
            let s = p * m;
            if s <= target * (1.0 + 1e-9) {
                best = s;
            }
        }
        p *= 10.0;
    }
    best
}

/// The level `pct` percent from `spot` on `side` (over the price for above,
/// under it for below), rounded to `nice_step`, in the feed's units (10^expo).
/// Always strictly on its side of the price; None if it would be zero or less.
pub fn level_for(spot: i64, expo: i32, pct: f64, side: Side) -> Option<i64> {
    if spot <= 0 || pct <= 0.0 || !(-12..=0).contains(&expo) {
        return None;
    }
    let scale = 10f64.powi(-expo);
    let dollars = spot as f64 / scale;
    let step = ((nice_step(dollars, pct) * scale).round() as i64).max(1);
    let factor = match side {
        Side::Above => 1.0 + pct / 100.0,
        Side::Below => 1.0 - pct / 100.0,
    };
    let mut level = ((spot as f64 * factor) / step as f64).round() as i64 * step;
    match side {
        Side::Above if level <= spot => level = (spot / step + 1) * step,
        Side::Below if level >= spot => level = (spot - 1).div_euclid(step) * step,
        _ => {}
    }
    (level > 0).then_some(level)
}

/// A level as the CLI takes it: "47500", "62.5", "0.0125".
pub fn level_text(units: i64, expo: i32) -> String {
    if expo >= 0 {
        return (units as i128 * 10i128.pow(expo as u32)).to_string();
    }
    let d = (-expo) as u32;
    let base = 10i64.pow(d);
    let (whole, frac) = (units / base, units % base);
    if frac == 0 {
        return whole.to_string();
    }
    let f = format!("{frac:0width$}", width = d as usize);
    format!("{whole}.{}", f.trim_end_matches('0'))
}

/// A level for people: "$47,500", "$62.50".
pub fn money(units: i64, expo: i32) -> String {
    let t = level_text(units, expo);
    let (whole, frac) = t.split_once('.').unwrap_or((&t, ""));
    let mut out = String::new();
    for (i, ch) in whole.chars().enumerate() {
        if i > 0 && (whole.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    match frac.len() {
        0 => format!("${out}"),
        1 => format!("${out}.{frac}0"),
        _ => format!("${out}.{frac}"),
    }
}

/// The word people know a feed's token by, for its tag: bitcoin, solana.
pub fn asset_tag(symbol: &str) -> String {
    let base = symbol.split('/').next().unwrap_or(symbol).to_ascii_lowercase();
    match base.as_str() {
        "btc" => "bitcoin".into(),
        "sol" => "solana".into(),
        "eth" => "ethereum".into(),
        _ => base.chars().filter(|c| c.is_ascii_alphanumeric()).take(24).collect(),
    }
}

/// A feed's live price.
#[derive(Clone, Copy)]
pub struct Spot {
    pub feed: &'static Feed,
    pub price: i64,
    pub expo: i32,
}

/// A price market already on chain, as far as planning cares.
#[derive(Clone, Debug, PartialEq)]
pub struct Existing {
    pub market: Pubkey,
    pub feed: &'static str,
    pub side: Side,
    pub level: i64,
    pub close_ts: i64,
}

impl Existing {
    /// A level price market (`--above`/`--below`) on a known feed; anything else is None.
    pub fn of(market: Pubkey, m: &predicant_sdk::Market) -> Option<Existing> {
        let Rule::PythPrice { feed_id, test: PriceTest::Level { cmp, level }, .. } = &m.rule else { return None };
        Some(Existing { market, feed: feeds::by_id(feed_id)?.symbol, side: Side::of(*cmp)?, level: *level, close_ts: m.close_ts })
    }
}

/// A market the seeder would create.
#[derive(Clone, Debug, PartialEq)]
pub struct Candidate {
    pub feed: &'static str,
    pub side: Side,
    pub level: i64,
    pub expo: i32,
    /// How far from the price it was aimed, in percent.
    pub pct: f64,
    pub horizon: Horizon,
    pub close_ts: i64,
    pub trading_end_ts: i64,
}

impl Candidate {
    pub fn tags(&self) -> Vec<String> {
        vec!["crypto".into(), asset_tag(self.feed), self.horizon.name().into()]
    }

    /// "BTC/USD above $47,500 at 2026-12-07 21:00:00 UTC (daily)".
    pub fn words(&self) -> String {
        format!("{} {} {} at {} ({})", self.feed, self.side.name(), money(self.level, self.expo), predicant_sdk::render::fmt_time(self.close_ts), self.horizon.name())
    }

    pub fn json(&self) -> Value {
        json!({
            "feed": self.feed,
            "side": self.side.name(),
            "level": level_text(self.level, self.expo),
            "pct_from_spot": self.pct,
            "horizon": self.horizon.name(),
            "close_ts": self.close_ts,
            "close": predicant_sdk::render::fmt_time(self.close_ts),
            "trading_end_ts": self.trading_end_ts,
            "tags": self.tags(),
        })
    }
}

/// Why a planned market wasn't created.
#[derive(Clone, Debug, PartialEq)]
pub enum Skip {
    /// The same feed, comparison, level and close is on chain.
    Exists(Pubkey),
    /// One on the same feed, side and close is within `min_gap_pct` of the price.
    NearExisting(Pubkey),
    /// The price is already past the level by more than `max_past_pct`.
    Lopsided,
    /// Today's limit is used up.
    DailyLimit,
    /// Markets were created less than an hour ago (at most one pass an hour).
    Recent,
    LowSol,
    LowCollateral,
}

impl Skip {
    /// The health report's key (`hours.skipped`, docs/OPS.md).
    pub fn key(&self) -> &'static str {
        match self {
            Skip::Exists(_) => "exists",
            Skip::NearExisting(_) => "near_existing",
            Skip::Lopsided => "lopsided",
            Skip::DailyLimit => "daily_limit",
            Skip::Recent => "recent_pass",
            Skip::LowSol => "low_sol",
            Skip::LowCollateral => "low_collateral",
        }
    }

    pub fn words(&self) -> String {
        match self {
            Skip::Exists(m) => format!("already on chain ({m})"),
            Skip::NearExisting(m) => format!("a market close to this level exists ({m})"),
            Skip::Lopsided => "the price is already past this level".into(),
            Skip::DailyLimit => "today's limit is used up".into(),
            Skip::Recent => "markets were created less than an hour ago".into(),
            Skip::LowSol => "the wallet is at its SOL floor".into(),
            Skip::LowCollateral => "the wallet's collateral is running low".into(),
        }
    }
}

/// What levels to aim at and what to leave out.
#[derive(Clone, Debug)]
pub struct Levels {
    /// Percent from the price, each above and below it (default 3 and 7).
    pub pcts: Vec<f64>,
    /// Leave out a level the price is already past by more than this (percent).
    pub max_past_pct: f64,
    /// Leave out a level within this many percent (of the price) of an
    /// existing market's level on the same feed, side and close.
    pub min_gap_pct: f64,
}

/// Whether the price is past `level` (on the YES side) by more than `max_past_pct`.
pub fn lopsided(spot: i64, level: i64, side: Side, max_past_pct: f64) -> bool {
    let past = match side {
        Side::Above => spot - level,
        Side::Below => level - spot,
    };
    level > 0 && past as f64 * 100.0 > max_past_pct * level as f64
}

/// Every market worth creating now, most useful first (the nearest levels for
/// every horizon before the farther ones), and those left out with why.
pub fn plan(spots: &[Spot], closes: &[(Horizon, i64)], existing: &[Existing], lv: &Levels, stop_before: i64) -> (Vec<Candidate>, Vec<(Candidate, Skip)>) {
    let mut pcts = lv.pcts.clone();
    pcts.retain(|p| *p > 0.0);
    pcts.sort_by(|a, b| a.partial_cmp(b).unwrap());
    pcts.dedup();
    let (mut make, mut skipped) = (Vec::<Candidate>::new(), vec![]);
    for pct in &pcts {
        for (horizon, close_ts) in closes {
            for spot in spots {
                for side in [Side::Above, Side::Below] {
                    let Some(level) = level_for(spot.price, spot.expo, *pct, side) else { continue };
                    let c = Candidate { feed: spot.feed.symbol, side, level, expo: spot.expo, pct: *pct, horizon: *horizon, close_ts: *close_ts, trading_end_ts: close_ts - stop_before };
                    let same = |e_feed: &str, e_side: Side, e_close: i64| e_feed == c.feed && e_side == side && e_close == c.close_ts;
                    // abs_diff: levels are any i64 on chain, so a subtraction could overflow.
                    let gap = |l: i64| (l.abs_diff(level) as f64) * 100.0 < lv.min_gap_pct * spot.price as f64;
                    // Two aims rounding to the same level, or one too close to another planned.
                    if make.iter().any(|m| same(m.feed, m.side, m.close_ts) && (m.level == level || gap(m.level))) {
                        continue;
                    }
                    let skip = if lopsided(spot.price, level, side, lv.max_past_pct) {
                        Some(Skip::Lopsided)
                    } else if let Some(e) = existing.iter().find(|e| same(e.feed, e.side, e.close_ts) && e.level == level) {
                        Some(Skip::Exists(e.market))
                    } else {
                        existing.iter().find(|e| same(e.feed, e.side, e.close_ts) && gap(e.level)).map(|e| Skip::NearExisting(e.market))
                    };
                    match skip {
                        Some(s) => skipped.push((c, s)),
                        None => make.push(c),
                    }
                }
            }
        }
    }
    (make, skipped)
}

/// What the seeder may spend.
#[derive(Clone, Copy, Debug)]
pub struct Budget {
    pub max_per_day: usize,
    /// Lamports the wallet keeps.
    pub min_sol: u64,
    /// Collateral (base units) kept back beyond what the markets need.
    pub collateral_reserve: u64,
}

/// What the wallet has, and what its markets did lately.
#[derive(Clone, Copy, Debug, Default)]
pub struct Standing {
    pub lamports: u64,
    pub collateral: u64,
    /// This creator's markets created in the last 24 hours.
    pub created_24h: usize,
    pub last_created_ts: Option<i64>,
}

/// How many markets may be created now, and why not more (None: the plan
/// itself is the limit). `check_recent` (the first pass after a start, or a
/// one-off run) refuses when markets were created less than an hour ago, so a
/// restart can't make a second pass within the hour.
pub fn allowance(b: &Budget, s: &Standing, cost: u64, sol_cost: u64, now: i64, check_recent: bool) -> (usize, Option<Skip>) {
    if check_recent && s.last_created_ts.is_some_and(|t| now - t < 3_600) {
        return (0, Some(Skip::Recent));
    }
    let left = b.max_per_day.saturating_sub(s.created_24h);
    let by_sol = s.lamports.saturating_sub(b.min_sol) / sol_cost.max(1);
    let by_collateral = s.collateral.saturating_sub(b.collateral_reserve) / cost.max(1);
    let n = (left as u64).min(by_sol).min(by_collateral) as usize;
    // The first limit reached says why.
    let why = if by_sol as usize == n && (by_sol as usize) < left && by_sol <= by_collateral {
        Some(Skip::LowSol)
    } else if by_collateral as usize == n && (by_collateral as usize) < left {
        Some(Skip::LowCollateral)
    } else {
        Some(Skip::DailyLimit)
    };
    (n, why)
}

/// Whether the wallet can still pay for one more market (checked again before each).
pub fn can_afford(b: &Budget, lamports: u64, collateral: u64, cost: u64, sol_cost: u64) -> Option<Skip> {
    if lamports < b.min_sol.saturating_add(sol_cost) {
        Some(Skip::LowSol)
    } else if collateral < b.collateral_reserve.saturating_add(cost) {
        Some(Skip::LowCollateral)
    } else {
        None
    }
}

/// What opening one market takes from the creator, in collateral base units:
/// the subsidy (the market maker's worst-case loss), the keeper bounty, the
/// witness budget and the clearing reserve (what `open_market` transfers).
pub fn market_cost(b: u64, open_bps: u16, bounty: u64, witness_budget: u64, clear_reserve: u64) -> u64 {
    predicant_sdk::lmsr::opening(b, open_bps).2.saturating_add(bounty).saturating_add(witness_budget).saturating_add(clear_reserve)
}

/// SOL a market is assumed to cost when none has been measured: rent for its
/// accounts (market, two outcome mints, five token accounts, tags) and fees.
pub const SOL_PER_MARKET_FALLBACK: u64 = 30_000_000;

/// The `predicant create price` arguments for `c` (after `predicant`).
pub fn create_args(c: &Candidate, witnesses: &[String], threshold: Option<u8>, liquidity: f64) -> Vec<String> {
    let mut a: Vec<String> = vec!["create".into(), "price".into(), "--feed".into(), c.feed.into()];
    a.push(format!("--{}", c.side.name()));
    a.push(level_text(c.level, c.expo));
    for w in witnesses {
        a.push("--witness".into());
        a.push(w.clone());
    }
    if let Some(k) = threshold {
        a.push("--threshold".into());
        a.push(k.to_string());
    }
    a.extend(["--at".into(), c.close_ts.to_string(), "--trading-end".into(), c.trading_end_ts.to_string(), "--liquidity".into(), format!("{liquidity}")]);
    for t in c.tags() {
        a.push("--tag".into());
        a.push(t);
    }
    a
}

/// Markets this creator made that are settled and done clearing: withdrawing
/// from them returns their leftover collateral (the program closes no
/// accounts, so their rent stays where it is).
pub fn withdrawable(markets: &[(Pubkey, predicant_sdk::Market)], creator: &Pubkey, done: &HashSet<Pubkey>) -> Vec<Pubkey> {
    let mut v: Vec<(i64, Pubkey)> = markets
        .iter()
        .filter(|(k, m)| {
            m.creator == *creator
                && matches!(m.rule, Rule::PythPrice { .. })
                && m.status == predicant_sdk::status::SETTLED
                && m.next_to_clear == m.next_batch_id
                && !done.contains(k)
        })
        .map(|(k, m)| (m.close_ts, *k))
        .collect();
    v.sort();
    v.into_iter().map(|(_, k)| k).collect()
}

// ---------------------------------------------------------------- the pass

use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{anyhow, bail, Context, Result};
use clap::Parser;
use predicant_sdk::client::{self, parse_pubkey};
use predicant_sdk::health::{self, Level};
use predicant_sdk::ix::{self, MarketKeys};
use predicant_sdk::{pda, status};
use solana_keypair::Keypair;
use solana_signer::Signer;

use crate::{botops, Ctx};

/// A Pyth price older than this (seconds) isn't used to plan levels.
pub const STALE_PRICE_SECS: i64 = 120;
/// Passes are at least this far apart (seconds): at most one an hour.
pub const MIN_INTERVAL_SECS: u64 = 3_600;

/// `predicant seed-prices`.
#[derive(clap::Args, Clone, Debug)]
pub struct SeedArgs {
    /// Show what it would create and withdraw; send nothing (no keypair needed with --creator).
    #[arg(long)]
    pub dry_run: bool,
    /// Keep running: a pass every --interval-secs (at least an hour). The server's seeder.
    #[arg(long = "loop")]
    pub run_loop: bool,
    #[arg(long, env = "PREDICANT_SEEDER_INTERVAL_SECS", default_value_t = MIN_INTERVAL_SECS)]
    pub interval_secs: u64,
    /// Plan for this creator's markets instead of --keypair's (with --dry-run only).
    #[arg(long)]
    pub creator: Option<String>,
    /// Pyth feeds to seed (devnet keeps only SOL/USD and BTC/USD fresh).
    #[arg(long = "feed", env = "PREDICANT_SEEDER_FEEDS", value_delimiter = ',', default_values_t = ["BTC/USD".to_string(), "SOL/USD".to_string()])]
    pub feeds: Vec<String>,
    /// Percent from the live price for the levels, each above and below it.
    #[arg(long = "level-pct", env = "PREDICANT_SEEDER_LEVELS", value_delimiter = ',', default_values_t = [3.0, 7.0])]
    pub levels: Vec<f64>,
    /// daily (21:00 UTC tomorrow), weekly (the coming Friday), monthly (the month's last day).
    #[arg(long = "horizon", env = "PREDICANT_SEEDER_HORIZONS", value_delimiter = ',', default_values_t = ["daily".to_string(), "weekly".to_string(), "monthly".to_string()])]
    pub horizons: Vec<String>,
    /// Hour of the day (UTC) the markets close.
    #[arg(long, default_value_t = 21)]
    pub close_hour: u32,
    /// Trading stops this long before close (the CLI's `--trading-end -1h`: a price
    /// market's last stretch mostly pays traders who see the reading coming).
    #[arg(long, env = "PREDICANT_SEEDER_STOP_BEFORE", default_value = "1h")]
    pub stop_before: String,
    /// A market must leave at least this many hours of trading; else it closes a day (week, month) later.
    #[arg(long, default_value_t = 6.0)]
    pub min_trading_hours: f64,
    /// Most markets this creator makes in any 24 hours.
    #[arg(long, env = "PREDICANT_SEEDER_MAX_PER_DAY", default_value_t = 8)]
    pub max_per_day: usize,
    /// Stop creating when the wallet's SOL would fall below this.
    #[arg(long, env = "PREDICANT_SEEDER_MIN_SOL", default_value_t = 0.5)]
    pub min_sol: f64,
    /// Collateral kept back beyond what the markets need, in whole units.
    #[arg(long, env = "PREDICANT_SEEDER_COLLATERAL_RESERVE", default_value_t = 0.0)]
    pub collateral_reserve: f64,
    /// Leave out a level the price is already past by more than this many percent.
    #[arg(long, default_value_t = 1.0)]
    pub max_past_pct: f64,
    /// Leave out a level within this many percent of the price from an existing
    /// market's on the same feed, side and close.
    #[arg(long, default_value_t = 2.0)]
    pub min_gap_pct: f64,
    /// Liquidity (LMSR b) of each market, as `create --liquidity`.
    #[arg(long, env = "PREDICANT_SEEDER_LIQUIDITY", default_value_t = 100.0)]
    pub liquidity: f64,
    /// The witnesses each market lists (0x…, repeat or comma-separate). Default: the
    /// witnesses --witness-url points at (on the server, its own).
    #[arg(long = "witness", env = "PREDICANT_SEEDER_WITNESSES", value_delimiter = ',')]
    pub witnesses: Vec<String>,
    /// Witnesses whose readings each check needs (default as `create price`: 3 of 4).
    #[arg(long)]
    pub threshold: Option<u8>,
    /// Most settled markets withdrawn from in one pass.
    #[arg(long, default_value_t = 10)]
    pub max_withdraws: usize,
}

/// What the seeder keeps between passes.
pub struct State {
    pub creator: Pubkey,
    pub kp: Option<Keypair>,
    /// Settled markets withdrawn from (or with nothing to take).
    pub done: HashSet<Pubkey>,
    /// The last pass's summary, for the health report's `seeder` section.
    pub last: Arc<Mutex<Value>>,
}

fn horizons_of(a: &SeedArgs) -> Result<Vec<Horizon>> {
    let mut hs = vec![];
    for h in &a.horizons {
        let h = Horizon::parse(h).ok_or_else(|| anyhow!("--horizon {h}: use daily, weekly or monthly"))?;
        if !hs.contains(&h) {
            hs.push(h);
        }
    }
    hs.sort();
    Ok(hs)
}

fn duration_secs(s: &str) -> Result<i64> {
    let t = s.trim().trim_start_matches(['-', '+']);
    crate::parse_time(&format!("+{t}"), 0).with_context(|| format!("--stop-before {s}: use e.g. 30m or 1h"))
}

/// The panel every market lists: --witness, else the witnesses --witness-url
/// names (sorted, so the markets' addresses don't depend on the order).
/// Each must be registered, staked and not leaving.
async fn panel(c: &Ctx, a: &SeedArgs) -> Result<Vec<String>> {
    let mut list: Vec<String> = a.witnesses.iter().map(|w| w.trim().to_string()).filter(|w| !w.is_empty()).collect();
    if list.is_empty() {
        list = c.witness_urls.keys().cloned().collect();
        list.sort();
    }
    if list.is_empty() {
        bail!("give the witnesses the markets list: --witness 0x… (or PREDICANT_SEEDER_WITNESSES), or --witness-url for this machine's own");
    }
    let registry = client::witnesses(&c.rpc).await?;
    for w in &list {
        let addr = predicant_sdk::witness::parse_address(w).map_err(|e| anyhow!("bad witness address {w}: {e}"))?;
        match registry.iter().find(|r| r.address == addr) {
            Some(r) if r.can_attest() && r.unbond_at_slot == 0 => {}
            Some(_) => bail!("witness {w} is unstaked, slashed or leaving; markets can't list it"),
            None => bail!("witness {w} isn't registered"),
        }
    }
    Ok(list)
}

/// The `create` command for `cand`, parsed as the command line would be.
fn parsed_create(cand: &Candidate, witnesses: &[String], a: &SeedArgs) -> Result<(crate::CreateKind, crate::CreateParams)> {
    let args = create_args(cand, witnesses, a.threshold, a.liquidity);
    let cli = crate::Cli::try_parse_from(std::iter::once("predicant".to_string()).chain(args)).map_err(|e| anyhow!("{e}"))?;
    match cli.cmd {
        crate::Cmd::Create { kind, p } => Ok((kind, p)),
        _ => unreachable!("create_args builds a create command"),
    }
}

/// SOL one market cost, measured from the newest opened price market's
/// accounts (rent) plus its four transactions' fees.
async fn measured_sol_cost(c: &Ctx, markets: &[(Pubkey, predicant_sdk::Market)]) -> Option<(u64, Pubkey)> {
    let (key, _) = markets.iter().filter(|(_, m)| m.opened && matches!(m.rule, Rule::PythPrice { .. })).max_by_key(|(_, m)| m.created_ts)?;
    let m = &markets.iter().find(|(k, _)| k == key)?.1;
    let keys = [*key, m.yes_mint, m.no_mint, pda::vault(key), pda::fee_vault(key), pda::escrow(key), pda::escrow_yes(key), pda::escrow_no(key), pda::market_tags(key)];
    let got = c.rpc.multiple_accounts(&keys).await.ok()?;
    let rent: u64 = got.iter().flatten().map(|a| a.lamports).sum();
    (rent > 0).then_some((rent + 4 * crate::bots::SIGNATURE_FEE, *key))
}

/// Collateral a creator_withdraw would take from a settled market: its fees,
/// what the vault holds beyond what winners can still claim, and the unused
/// clearing reserve (the program's own sums, `creator_withdraw`).
async fn claimable(c: &Ctx, key: &Pubkey, m: &predicant_sdk::Market) -> Result<u64> {
    let keys = [pda::fee_vault(key), pda::vault(key), m.yes_mint, m.no_mint];
    let got = c.rpc.multiple_accounts(&keys).await?;
    let amount = |i: usize| got[i].as_ref().filter(|a| a.data.len() >= 72).map(|a| u64::from_le_bytes(a.data[64..72].try_into().unwrap())).unwrap_or(0);
    let supply = |i: usize| got[i].as_ref().filter(|a| a.data.len() >= 44).map(|a| u64::from_le_bytes(a.data[36..44].try_into().unwrap())).unwrap_or(0);
    let (yes, no) = (supply(2) as u128 + m.pending_yes as u128, supply(3) as u128 + m.pending_no as u128);
    let liability = match m.outcome {
        predicant_sdk::outcome::YES => yes,
        predicant_sdk::outcome::NO => no,
        _ => predicant::invalid::liability(yes, no, m.invalid_yes_ppm()),
    };
    let residual = (amount(1) as u128).saturating_sub(liability) as u64;
    let leftovers = if m.next_to_clear == m.next_batch_id { m.clear_budget } else { 0 };
    Ok(amount(0).saturating_add(residual).saturating_add(leftovers))
}

/// A stand-in address for a market that failed before it had one (for the
/// failure streak in the health report).
fn candidate_key(cand: &Candidate) -> Pubkey {
    use sha2::{Digest, Sha256};
    Pubkey::new_from_array(Sha256::digest(cand.words().as_bytes()).into())
}

fn paused(why: &Skip, lamports: u64, collateral: u64, d: u8) {
    if matches!(why, Skip::LowSol | Skip::LowCollateral) {
        health::event(
            "seeder_paused",
            Level::Warn,
            &format!("Not creating price markets: {} ({:.3} SOL, {:.2} collateral).", why.words(), lamports as f64 / 1e9, crate::display(collateral, d)),
            None,
            Some(json!({"reason": why.key(), "lamports": lamports, "collateral": collateral})),
        );
    }
}

/// One pass: plan, create (unless `dry_run`), withdraw. Returns the report.
pub async fn pass(c: &Ctx, st: &mut State, a: &SeedArgs, check_recent: bool) -> Result<Value> {
    let dry_run = a.dry_run || st.kp.is_none();
    let hs = horizons_of(a)?;
    let stop_before = duration_secs(&a.stop_before)?;
    let sched = Schedule { close_hour: a.close_hour, stop_before, min_trading: (a.min_trading_hours * 3_600.0) as i64 };
    let witnesses = panel(c, a).await?;
    let (_, now) = c.clock().await?;
    let collateral = parse_pubkey(c.collateral.as_deref().unwrap_or(crate::PUSDC_MINT)).map_err(|e| anyhow!(e))?;
    let cmint = c.rpc.account(&collateral).await?.ok_or_else(|| anyhow!("collateral mint {collateral} not found"))?;
    let (d, cprog) = (cmint.data[44], cmint.owner);
    let markets = client::markets(&c.rpc).await?;

    // The live prices.
    let mut spots = vec![];
    let mut prices = vec![];
    for sym in &a.feeds {
        let f = feeds::by_symbol(sym).ok_or_else(|| anyhow!("unknown feed {sym} (known: SOL/USD, BTC/USD, ETH/USD)"))?;
        let reading = c.rpc.account(&f.account()).await?.and_then(|acc| predicant::pyth::parse_price_update(&acc.data).ok());
        match reading {
            Some(r) if r.price > 0 && now - r.publish_time <= STALE_PRICE_SECS => {
                prices.push(json!({"feed": f.symbol, "price": level_text(r.price, r.expo), "publish_time": r.publish_time, "fresh": true}));
                spots.push(Spot { feed: f, price: r.price, expo: r.expo });
            }
            Some(r) => {
                prices.push(json!({"feed": f.symbol, "price": level_text(r.price, r.expo), "publish_time": r.publish_time, "fresh": false}));
                health::count("skipped", "stale_price");
            }
            None => prices.push(json!({"feed": f.symbol, "price": null, "fresh": false})),
        }
    }

    // What's on chain: open markets anyone made, and this creator's own (opened or not),
    // in this collateral only: anyone can open markets in a token of their own, and those
    // mustn't keep the seeder from making the real ones.
    let mine = |m: &predicant_sdk::Market| m.creator == st.creator;
    let existing: Vec<Existing> = markets
        .iter()
        .filter(|(_, m)| m.status == status::TRADING && m.close_ts > now && (m.opened || mine(m)) && m.collateral_mint == collateral)
        .filter_map(|(k, m)| Existing::of(*k, m))
        .collect();
    let standing = Standing {
        lamports: c.rpc.balance(&st.creator).await?,
        collateral: client::token_balance(&c.rpc, &pda::ata(&st.creator, &collateral, &cprog)).await.unwrap_or(0),
        created_24h: markets.iter().filter(|(_, m)| mine(m) && m.created_ts > now - 86_400).count(),
        last_created_ts: markets.iter().filter(|(_, m)| mine(m)).map(|(_, m)| m.created_ts).max(),
    };
    let closes = closes(now, &hs, &sched);
    let lv = Levels { pcts: a.levels.clone(), max_past_pct: a.max_past_pct, min_gap_pct: a.min_gap_pct };
    let (make, mut skipped) = plan(&spots, &closes, &existing, &lv, stop_before);

    // What a market costs: collateral from the create command's own defaults, SOL as measured.
    let cost = match make.first() {
        Some(cand) => {
            let (_, p) = parsed_create(cand, &witnesses, a)?;
            market_cost(crate::units(p.liquidity, d), (p.open * 10_000.0).round() as u16, crate::units(p.bounty, d), 0, crate::units(p.clear_reserve, d))
        }
        None => market_cost(crate::units(a.liquidity, d), 5_000, crate::units(1.0, d), 0, crate::units(1.0, d)),
    };
    let (sol_cost, sol_from) = match measured_sol_cost(c, &markets).await {
        Some((l, k)) => (l, Some(k)),
        None => (SOL_PER_MARKET_FALLBACK, None),
    };
    let budget = Budget { max_per_day: a.max_per_day, min_sol: (a.min_sol * 1e9).round() as u64, collateral_reserve: crate::units(a.collateral_reserve, d) };
    let (allowed, limit) = allowance(&budget, &standing, cost, sol_cost, now, check_recent);
    if allowed == 0 && !make.is_empty() && !dry_run {
        if let Some(why) = &limit {
            paused(why, standing.lamports, standing.collateral, d);
        }
    }

    // This creator's markets that were created but never opened (a witness
    // didn't answer, say): finished first, while trading time is left.
    let unopened: Vec<Pubkey> = markets
        .iter()
        .filter(|(_, m)| mine(m) && !m.opened && m.status == status::TRADING && matches!(m.rule, Rule::PythPrice { .. }) && m.trading_end() > now + 900)
        .map(|(k, _)| *k)
        .collect();

    let mut used = 0usize;
    let mut resumed = vec![];
    let mut created = vec![];
    let mut failures = 0usize;
    let mut stop: Option<Skip> = None;
    let kp = st.kp.as_ref();
    // Finishing a market already created doesn't count against the daily limit or the
    // hour between passes (its creation already did): only the money floors apply.
    let mut resume_collateral = standing.collateral;
    for key in &unopened {
        if stop.is_some() || failures >= 3 || can_afford(&budget, standing.lamports, resume_collateral, cost, 0).is_some() {
            break;
        }
        resume_collateral = resume_collateral.saturating_sub(cost);
        if dry_run {
            resumed.push(json!({"market": key.to_string(), "status": "would_open"}));
            continue;
        }
        let kp = kp.expect("not a dry run");
        match crate::open_price_market(c, kp, key).await {
            Ok(_) => {
                botops::sent("open_market", key);
                resumed.push(json!({"market": key.to_string(), "status": "opened"}));
            }
            Err(e) => {
                failures += 1;
                let cause = botops::send_failed("open_market", key, &e);
                resumed.push(json!({"market": key.to_string(), "status": "failed", "cause": cause, "error": predicant_sdk::ops::scrub(&format!("{e:#}"))}));
            }
        }
    }
    for cand in make {
        let mut row = cand.json();
        row["command"] = json!(format!("predicant {}", create_args(&cand, &witnesses, a.threshold, a.liquidity).join(" ")));
        if let Some(why) = &stop {
            skipped.push((cand, why.clone()));
            continue;
        }
        if used >= allowed {
            skipped.push((cand, limit.clone().unwrap_or(Skip::DailyLimit)));
            continue;
        }
        if failures >= 3 {
            // Witnesses or the RPC are struggling: try again next pass.
            continue;
        }
        used += 1;
        if dry_run {
            row["status"] = json!("would_create");
            created.push(row);
            continue;
        }
        // (create_market signs with the same --keypair.)
        // Check the wallet and the price again: earlier markets took their share, and the price moves.
        let lamports = c.rpc.balance(&st.creator).await?;
        let coll = client::token_balance(&c.rpc, &pda::ata(&st.creator, &collateral, &cprog)).await.unwrap_or(0);
        if let Some(why) = can_afford(&budget, lamports, coll, cost, sol_cost) {
            paused(&why, lamports, coll, d);
            stop = Some(why.clone());
            skipped.push((cand, why));
            continue;
        }
        if let Some(f) = feeds::by_symbol(cand.feed) {
            if let Some(r) = c.rpc.account(&f.account()).await?.and_then(|acc| predicant::pyth::parse_price_update(&acc.data).ok()) {
                if lopsided(r.price, cand.level, cand.side, a.max_past_pct) {
                    skipped.push((cand, Skip::Lopsided));
                    continue;
                }
            }
        }
        c.progress(&format!("seeder: creating {}", cand.words()));
        let made = async {
            let (kind, p) = parsed_create(&cand, &witnesses, a)?;
            crate::create_market(c, kind, p).await
        }
        .await;
        match made {
            Ok(r) => {
                botops::sent("create_market", &r.market);
                let spent = lamports.saturating_sub(c.rpc.balance(&st.creator).await.unwrap_or(lamports));
                health::event(
                    "market_seeded",
                    Level::Info,
                    &format!("Created {}.", cand.words()),
                    Some(&r.market.to_string()),
                    Some(json!({"feed": cand.feed, "side": cand.side.name(), "level": level_text(cand.level, cand.expo), "close_ts": cand.close_ts, "horizon": cand.horizon.name(), "lamports": spent})),
                );
                row["status"] = json!("created");
                row["market"] = json!(r.market.to_string());
                row["lamports_spent"] = json!(spent);
                row["result"] = r.json;
                eprintln!("seeder: created {} {}", r.market, cand.words());
            }
            Err(e) => {
                failures += 1;
                let cause = botops::send_failed("create_market", &candidate_key(&cand), &e);
                row["status"] = json!("failed");
                row["cause"] = json!(cause);
                row["error"] = json!(predicant_sdk::ops::scrub(&format!("{e:#}")));
                eprintln!("seeder: {} failed ({cause}): {e:#}", cand.words());
            }
        }
        created.push(row);
    }

    // Settled markets: take back what's left in them.
    let mut withdrawn = vec![];
    for key in withdrawable(&markets, &st.creator, &st.done).into_iter().take(a.max_withdraws) {
        let Some((_, m)) = markets.iter().find(|(k, _)| *k == key) else { continue };
        // A failed read is retried next pass; only a real zero marks the market done.
        let amount = match claimable(c, &key, m).await {
            Ok(a) => a,
            Err(e) => {
                eprintln!("seeder: couldn't read what's left in {key}: {e:#}");
                continue;
            }
        };
        if amount == 0 {
            st.done.insert(key);
            continue;
        }
        let mut row = json!({"market": key.to_string(), "amount": crate::display(amount, d)});
        if dry_run {
            row["status"] = json!("would_withdraw");
            withdrawn.push(row);
            continue;
        }
        let kp = kp.expect("not a dry run");
        match c.send(vec![ix::creator_withdraw(&MarketKeys::from_market(key, m))], kp, &[]).await {
            Ok(s) => {
                st.done.insert(key);
                botops::sent("withdraw", &key);
                health::event("withdrawn", Level::Info, &format!("Withdrew {:.2} from a settled market.", crate::display(amount, d)), Some(&key.to_string()), Some(json!({"amount": amount})));
                row["status"] = json!("withdrawn");
                row["tx"] = crate::sent_json(&s);
            }
            Err(e) if format!("{e:#}").contains("NothingToClaim") => {
                st.done.insert(key);
                continue;
            }
            Err(e) => {
                let cause = botops::send_failed("withdraw", &key, &e);
                row["status"] = json!("failed");
                row["cause"] = json!(cause);
            }
        }
        withdrawn.push(row);
    }

    if !dry_run {
        for (_, s) in &skipped {
            health::count("skipped", s.key());
        }
    }
    let report = json!({
        "creator": st.creator.to_string(),
        "dry_run": dry_run,
        "now": now,
        "prices": prices,
        "closes": closes.iter().map(|(h, t)| (h.name().to_string(), json!({"close_ts": t, "close": predicant_sdk::render::fmt_time(*t)}))).collect::<serde_json::Map<_, _>>(),
        "witnesses": witnesses,
        "threshold": a.threshold,
        "wallet": {"lamports": standing.lamports, "sol": standing.lamports as f64 / 1e9, "collateral": crate::display(standing.collateral, d)},
        "budget": {
            "max_per_day": a.max_per_day,
            "created_24h": standing.created_24h,
            "last_created_ts": standing.last_created_ts,
            "allowed_now": allowed,
            "limit": limit.as_ref().map(|s| s.key()),
            "collateral_per_market": crate::display(cost, d),
            "lamports_per_market": sol_cost,
            "lamports_measured_from": sol_from.map(|k| k.to_string()),
            "min_sol": a.min_sol,
        },
        "resumed": resumed,
        "create": created,
        "skipped": skipped.iter().map(|(c, s)| { let mut v = c.json(); v["reason"] = json!(s.key()); v["why"] = json!(s.words()); v }).collect::<Vec<_>>(),
        "withdraw": withdrawn,
    });
    *st.last.lock().unwrap_or_else(|e| e.into_inner()) = json!({
        "last_pass_ts": now,
        "created_24h": standing.created_24h + created.iter().filter(|r| r["status"] == "created").count(),
        "max_per_day": a.max_per_day,
        "limit": limit.as_ref().map(|s| s.key()),
        "sol": standing.lamports as f64 / 1e9,
        "collateral": crate::display(standing.collateral, d),
        "closes": report["closes"].clone(),
    });
    Ok(report)
}

/// The report for people.
pub fn human(r: &Value) -> String {
    let mut out = vec![];
    let dry = r["dry_run"].as_bool().unwrap_or(false);
    let prices: Vec<String> = r["prices"].as_array().into_iter().flatten().map(|p| format!("{} {}{}", p["feed"].as_str().unwrap_or("?"), p["price"].as_str().unwrap_or("none"), if p["fresh"] == true { "" } else { " (stale: not used)" })).collect();
    out.push(format!("Prices: {}", prices.join(", ")));
    let b = &r["budget"];
    out.push(format!(
        "Wallet {}: {:.3} SOL, {:.2} collateral. {} of {} markets made in the last 24 hours; {} allowed now (about {:.2} collateral and {:.4} SOL each).",
        r["creator"].as_str().unwrap_or("?"),
        r["wallet"]["sol"].as_f64().unwrap_or(0.0),
        r["wallet"]["collateral"].as_f64().unwrap_or(0.0),
        b["created_24h"],
        b["max_per_day"],
        b["allowed_now"],
        b["collateral_per_market"].as_f64().unwrap_or(0.0),
        b["lamports_per_market"].as_u64().unwrap_or(0) as f64 / 1e9,
    ));
    let rows = |key: &str| r[key].as_array().cloned().unwrap_or_default();
    for x in rows("resumed") {
        out.push(format!("  {} unopened market {}", x["status"].as_str().unwrap_or("?").replace('_', " "), x["market"].as_str().unwrap_or("?")));
    }
    let create = rows("create");
    out.push(if create.is_empty() { "Nothing to create.".into() } else { format!("{}:", if dry { "Would create" } else { "Created" }) });
    for x in &create {
        out.push(format!(
            "  {:<13} {} {} {} at {} ({}, {}% from the price){}",
            x["status"].as_str().unwrap_or("?").replace('_', " "),
            x["feed"].as_str().unwrap_or("?"),
            x["side"].as_str().unwrap_or("?"),
            x["level"].as_str().unwrap_or("?"),
            x["close"].as_str().unwrap_or("?"),
            x["horizon"].as_str().unwrap_or("?"),
            x["pct_from_spot"],
            x["market"].as_str().map(|m| format!("  {m}")).or_else(|| x["error"].as_str().map(|e| format!("  {e}"))).unwrap_or_default(),
        ));
    }
    let skipped = rows("skipped");
    if !skipped.is_empty() {
        out.push("Left out:".into());
        for x in &skipped {
            out.push(format!("  {} {} {} at {}: {}", x["feed"].as_str().unwrap_or("?"), x["side"].as_str().unwrap_or("?"), x["level"].as_str().unwrap_or("?"), x["close"].as_str().unwrap_or("?"), x["why"].as_str().unwrap_or("?")));
        }
    }
    for x in rows("withdraw") {
        out.push(format!("  {} {} from {}", x["status"].as_str().unwrap_or("?").replace('_', " "), x["amount"], x["market"].as_str().unwrap_or("?")));
    }
    out.join("\n")
}

/// `predicant seed-prices`: one pass, or with --loop one an hour for good.
pub async fn run(c: &Ctx, a: SeedArgs) -> Result<()> {
    let kp = if a.dry_run && a.creator.is_some() { None } else { Some(c.signer()?) };
    let creator = match (&a.creator, &kp) {
        (Some(s), None) => parse_pubkey(s).map_err(|e| anyhow!("--creator: {e}"))?,
        (Some(_), Some(_)) => bail!("--creator is only for --dry-run (it plans for another wallet without its key)"),
        (None, Some(k)) => k.pubkey(),
        (None, None) => unreachable!(),
    };
    let mut st = State { creator, kp, done: HashSet::new(), last: Arc::new(Mutex::new(Value::Null)) };
    if a.run_loop {
        let last = st.last.clone();
        health::spawn_writer("seeder", Some(creator.to_string()));
        health::section("seeder", move |_| last.lock().unwrap_or_else(|e| e.into_inner()).clone());
        predicant_sdk::tx::set_economy(800, 400, 15);
        eprintln!("seeder {creator}: a pass every {} s{}", a.interval_secs.max(MIN_INTERVAL_SECS), if a.dry_run { " (dry run)" } else { "" });
    }
    let mut first = true;
    loop {
        let started = std::time::Instant::now();
        match pass(c, &mut st, &a, first).await {
            Ok(r) => {
                health::pass_ok();
                botops::pass_ok();
                c.out(|| human(&r), r.clone());
            }
            Err(e) => {
                if !a.run_loop {
                    return Err(e);
                }
                eprintln!("seeder pass failed: {e:#}");
                health::pass_failed(&predicant_sdk::ops::scrub(&format!("{e:#}")));
                botops::pass_failed(&e);
            }
        }
        first = false;
        if !a.run_loop {
            return Ok(());
        }
        let every = Duration::from_secs(a.interval_secs.max(MIN_INTERVAL_SECS));
        tokio::time::sleep(every.saturating_sub(started.elapsed())).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ts(s: &str) -> i64 {
        chrono::DateTime::parse_from_rfc3339(s).unwrap().timestamp()
    }

    const SCHED: Schedule = Schedule { close_hour: 21, stop_before: 3_600, min_trading: 6 * 3_600 };
    const ALL: [Horizon; 3] = [Horizon::Daily, Horizon::Weekly, Horizon::Monthly];

    fn closes_at(now: &str, s: &Schedule) -> Vec<String> {
        closes(ts(now), &ALL, s).into_iter().map(|(_, c)| predicant_sdk::render::fmt_time(c)).collect()
    }

    #[test]
    fn closes_are_tomorrow_the_coming_friday_and_month_end() {
        // Sunday 6 December 2026.
        assert_eq!(closes_at("2026-12-06T14:30:00Z", &SCHED), ["2026-12-07 21:00:00 UTC", "2026-12-11 21:00:00 UTC", "2026-12-31 21:00:00 UTC"]);
        // Just before midnight: still tomorrow (the 7th), not the day after.
        assert_eq!(closes_at("2026-12-06T23:59:00Z", &SCHED)[0], "2026-12-07 21:00:00 UTC");
        // Thursday: tomorrow is Friday, so the weekly is next Friday.
        assert_eq!(closes_at("2026-12-10T09:00:00Z", &SCHED)[..2], ["2026-12-11 21:00:00 UTC", "2026-12-18 21:00:00 UTC"]);
        // Friday evening, after the close: next Friday.
        assert_eq!(closes_at("2026-12-11T22:00:00Z", &SCHED)[1], "2026-12-18 21:00:00 UTC");
        // The 30th: tomorrow is the month's end, so the monthly moves to January's.
        assert_eq!(closes_at("2026-12-30T10:00:00Z", &SCHED), ["2026-12-31 21:00:00 UTC", "2027-01-01 21:00:00 UTC", "2027-01-31 21:00:00 UTC"]);
        // A Friday month end (30 April 2027) is the weekly: the monthly moves on to May's.
        assert_eq!(closes_at("2027-04-26T10:00:00Z", &SCHED)[1..], ["2027-04-30 21:00:00 UTC", "2027-05-31 21:00:00 UTC"]);
        // Without a weekly, the month's end stays.
        let only = closes(ts("2027-04-26T10:00:00Z"), &[Horizon::Monthly], &SCHED);
        assert_eq!(predicant_sdk::render::fmt_time(only[0].1), "2027-04-30 21:00:00 UTC");
        // February in a leap year.
        assert_eq!(closes_at("2028-02-10T10:00:00Z", &SCHED)[2], "2028-02-29 21:00:00 UTC");
    }

    #[test]
    fn a_close_too_soon_for_the_minimum_trading_time_moves_a_day() {
        // 23:00 UTC: tomorrow 21:00 is 22 h away, trading stops an hour before it: 21 h.
        let long = Schedule { min_trading: 24 * 3_600, ..SCHED };
        assert_eq!(closes_at("2026-12-06T23:00:00Z", &long)[0], "2026-12-08 21:00:00 UTC");
        // Exactly enough is enough.
        let exact = Schedule { min_trading: 21 * 3_600, ..SCHED };
        assert_eq!(closes_at("2026-12-06T23:00:00Z", &exact)[0], "2026-12-07 21:00:00 UTC");
        // The weekly is still the first Friday after the (moved) daily.
        assert_eq!(closes_at("2026-12-06T23:00:00Z", &long)[1], "2026-12-11 21:00:00 UTC");
        // The month end must leave the minimum too: on the 31st at noon, January's.
        assert_eq!(closes_at("2026-12-31T12:00:00Z", &SCHED)[2], "2027-01-31 21:00:00 UTC");
    }

    #[test]
    fn steps_are_round_numbers_that_scale_with_the_distance() {
        assert_eq!(nice_step(46_000.0, 3.0), 500.0);
        assert_eq!(nice_step(46_000.0, 7.0), 1_000.0);
        assert_eq!(nice_step(150.0, 3.0), 2.5);
        assert_eq!(nice_step(150.0, 7.0), 5.0);
        assert_eq!(nice_step(61.24, 3.0), 1.0);
        assert_eq!(nice_step(61.24, 7.0), 2.5);
        assert_eq!(nice_step(100_000.0, 3.0), 1_000.0);
        assert_eq!(nice_step(0.2, 3.0), 0.01, "at least a cent");
    }

    const E8: i64 = 100_000_000;

    #[test]
    fn levels_land_near_their_aim_on_their_side_of_the_price() {
        let btc = 46_101 * E8 + 75_636_466;
        assert_eq!(level_text(level_for(btc, -8, 3.0, Side::Above).unwrap(), -8), "47500");
        assert_eq!(level_text(level_for(btc, -8, 3.0, Side::Below).unwrap(), -8), "44500");
        assert_eq!(level_text(level_for(btc, -8, 7.0, Side::Above).unwrap(), -8), "49000");
        assert_eq!(level_text(level_for(btc, -8, 7.0, Side::Below).unwrap(), -8), "43000");
        let sol = 150 * E8;
        assert_eq!(level_text(level_for(sol, -8, 3.0, Side::Above).unwrap(), -8), "155");
        assert_eq!(level_text(level_for(sol, -8, 3.0, Side::Below).unwrap(), -8), "145");
        assert_eq!(level_text(level_for(sol, -8, 7.0, Side::Above).unwrap(), -8), "160");
        assert_eq!(level_text(level_for(sol, -8, 7.0, Side::Below).unwrap(), -8), "140");
        let sol = 61 * E8 + 23_961_882;
        assert_eq!(level_text(level_for(sol, -8, 3.0, Side::Above).unwrap(), -8), "63");
        assert_eq!(level_text(level_for(sol, -8, 7.0, Side::Below).unwrap(), -8), "57.5");
        // A tiny distance never lands on or across the price.
        let near_above = level_for(sol, -8, 0.1, Side::Above).unwrap();
        let near_below = level_for(sol, -8, 0.1, Side::Below).unwrap();
        assert!(near_above > sol && near_below < sol, "{near_above} {near_below}");
        // Rounding onto the price itself: one step (a cent) out.
        assert_eq!(level_for(100 * E8, -8, 0.001, Side::Above), Some(100 * E8 + 1_000_000));
        assert_eq!(level_for(100 * E8, -8, 0.001, Side::Below), Some(100 * E8 - 1_000_000));
        assert_eq!(level_for(0, -8, 3.0, Side::Above), None);
        assert_eq!(level_for(E8, -8, 0.0, Side::Above), None);
    }

    #[test]
    fn levels_read_as_the_cli_takes_them_and_as_people_do() {
        assert_eq!(level_text(4_750_000_000_000, -8), "47500");
        assert_eq!(level_text(6_250_000_000, -8), "62.5");
        assert_eq!(level_text(1_250_000, -8), "0.0125");
        assert_eq!(money(4_750_000_000_000, -8), "$47,500");
        assert_eq!(money(6_250_000_000, -8), "$62.50");
        assert_eq!(money(100_012_500_000, -8), "$1,000.125");
        assert_eq!(asset_tag("BTC/USD"), "bitcoin");
        assert_eq!(asset_tag("SOL/USD"), "solana");
    }

    fn spot(symbol: &str, price: i64) -> Spot {
        Spot { feed: feeds::by_symbol(symbol).unwrap(), price, expo: -8 }
    }

    fn lv() -> Levels {
        Levels { pcts: vec![7.0, 3.0], max_past_pct: 1.0, min_gap_pct: 1.0 }
    }

    #[test]
    fn the_plan_puts_near_levels_first_and_tags_each_market() {
        let closes = vec![(Horizon::Daily, 1_000_000), (Horizon::Weekly, 2_000_000)];
        let (make, skipped) = plan(&[spot("BTC/USD", 46_000 * E8), spot("SOL/USD", 150 * E8)], &closes, &[], &lv(), 3_600);
        assert!(skipped.is_empty());
        assert_eq!(make.len(), 16, "2 distances × 2 horizons × 2 feeds × 2 sides");
        let first: Vec<String> = make.iter().take(4).map(|c| c.words()).collect();
        assert!(first[0].starts_with("BTC/USD above $47,500"), "{first:?}");
        assert!(first[1].starts_with("BTC/USD below $44,500"), "{first:?}");
        assert!(first[2].starts_with("SOL/USD above $155 "), "{first:?}");
        assert!(make[..8].iter().all(|c| c.pct == 3.0) && make[8..].iter().all(|c| c.pct == 7.0));
        assert_eq!(make[0].tags(), ["crypto", "bitcoin", "daily"]);
        assert_eq!(make[4].tags(), ["crypto", "bitcoin", "weekly"]);
        assert_eq!(make[0].trading_end_ts, 1_000_000 - 3_600);
        for c in &make {
            predicant_sdk::normalize_tags(&c.tags()).expect("tags the program takes");
        }
    }

    #[test]
    fn markets_already_there_or_close_to_one_are_skipped() {
        let closes = vec![(Horizon::Daily, 1_000_000)];
        let (a, b) = (Pubkey::new_unique(), Pubkey::new_unique());
        let existing = vec![
            // The exact market: same feed, side, level and close.
            Existing { market: a, feed: "BTC/USD", side: Side::Above, level: 47_500 * E8, close_ts: 1_000_000 },
            // $200 from the planned $44,500: within 1% of a $46,000 price.
            Existing { market: b, feed: "BTC/USD", side: Side::Below, level: 44_700 * E8, close_ts: 1_000_000 },
            // Other closes, sides or feeds don't count.
            Existing { market: Pubkey::new_unique(), feed: "BTC/USD", side: Side::Above, level: 49_000 * E8, close_ts: 2_000_000 },
            Existing { market: Pubkey::new_unique(), feed: "SOL/USD", side: Side::Above, level: 49_000 * E8, close_ts: 1_000_000 },
            Existing { market: Pubkey::new_unique(), feed: "BTC/USD", side: Side::Below, level: 49_000 * E8, close_ts: 1_000_000 },
        ];
        let (make, skipped) = plan(&[spot("BTC/USD", 46_000 * E8)], &closes, &existing, &lv(), 3_600);
        assert_eq!(skipped.iter().map(|(c, s)| (level_text(c.level, -8), s.clone())).collect::<Vec<_>>(), vec![("47500".into(), Skip::Exists(a)), ("44500".into(), Skip::NearExisting(b))]);
        assert_eq!(make.iter().map(|c| (c.side, level_text(c.level, -8))).collect::<Vec<_>>(), vec![(Side::Above, "49000".into()), (Side::Below, "43000".into())]);
        // A second pass after creating them plans nothing new.
        let mut all = existing.clone();
        all.extend(make.iter().map(|c| Existing { market: Pubkey::new_unique(), feed: c.feed, side: c.side, level: c.level, close_ts: c.close_ts }));
        assert!(plan(&[spot("BTC/USD", 46_000 * E8)], &closes, &all, &lv(), 3_600).0.is_empty());
        // The price moved 0.4%: same rounded levels, or within the gap, so still nothing.
        assert!(plan(&[spot("BTC/USD", 46_200 * E8)], &closes, &all, &lv(), 3_600).0.is_empty());
        // It moved 5%: new levels near the new price.
        let (moved, _) = plan(&[spot("BTC/USD", 43_700 * E8)], &closes, &all, &lv(), 3_600);
        assert!(!moved.is_empty());
    }

    #[test]
    fn extreme_levels_on_chain_dont_break_the_plan() {
        // Anyone can open a market at any i64 level; the gap check mustn't overflow
        // (overflow checks are on in release builds) or treat it as close.
        let closes = vec![(Horizon::Daily, 1_000_000)];
        let existing: Vec<Existing> = [i64::MIN, i64::MIN + 1, i64::MAX]
            .into_iter()
            .flat_map(|level| {
                [Side::Above, Side::Below].map(|side| Existing { market: Pubkey::new_unique(), feed: "BTC/USD", side, level, close_ts: 1_000_000 })
            })
            .collect();
        let (make, _) = plan(&[spot("BTC/USD", 46_000 * E8)], &closes, &existing, &lv(), 3_600);
        let (alone, _) = plan(&[spot("BTC/USD", 46_000 * E8)], &closes, &[], &lv(), 3_600);
        assert_eq!(make.len(), alone.len());
    }

    #[test]
    fn levels_the_price_is_already_past_are_lopsided() {
        assert!(lopsided(46_000, 45_000, Side::Above, 1.0), "2.2% past an above level");
        assert!(!lopsided(46_000, 45_600, Side::Above, 1.0), "0.9% past is within 1%");
        assert!(!lopsided(46_000, 47_000, Side::Above, 1.0), "not past at all");
        assert!(lopsided(44_000, 45_000, Side::Below, 1.0));
        assert!(!lopsided(46_000, 45_000, Side::Below, 1.0));
        // Asking for levels at 0% (on the price) with a negative tolerance: all lopsided.
        let lv = Levels { pcts: vec![0.5], max_past_pct: -1.0, min_gap_pct: 0.0 };
        let (make, skipped) = plan(&[spot("BTC/USD", 46_000 * E8)], &[(Horizon::Daily, 1)], &[], &lv, 0);
        assert!(make.is_empty());
        assert!(skipped.iter().all(|(_, s)| *s == Skip::Lopsided) && skipped.len() == 2);
    }

    #[test]
    fn budget_guards_cap_the_day_and_keep_the_floors() {
        let b = Budget { max_per_day: 8, min_sol: 500_000_000, collateral_reserve: 0 };
        let cost = market_cost(100_000_000, 5_000, 1_000_000, 0, 1_000_000);
        assert!((71_000_000..71_400_000).contains(&cost), "subsidy 69.31 + bounty 1 + clearing reserve 1: {cost}");
        let sol = 25_000_000;
        let rich = Standing { lamports: 2_000_000_000, collateral: 10_000_000_000, created_24h: 0, last_created_ts: None };
        assert_eq!(allowance(&b, &rich, cost, sol, 10_000, true), (8, Some(Skip::DailyLimit)));
        // Five made in the last day: three left.
        assert_eq!(allowance(&b, &Standing { created_24h: 5, last_created_ts: Some(0), ..rich }, cost, sol, 10_000, true), (3, Some(Skip::DailyLimit)));
        assert_eq!(allowance(&b, &Standing { created_24h: 9, ..rich }, cost, sol, 10_000, true), (0, Some(Skip::DailyLimit)));
        // Created 59 minutes ago: not this pass (after a restart, or a second run by hand)...
        assert_eq!(allowance(&b, &Standing { last_created_ts: Some(10_000 - 3_540), ..rich }, cost, sol, 10_000, true), (0, Some(Skip::Recent)));
        // ...but the loop's own next pass, an hour after the last one started, goes ahead.
        assert_eq!(allowance(&b, &Standing { last_created_ts: Some(10_000 - 3_000), ..rich }, cost, sol, 10_000, false).0, 8);
        // 0.55 SOL with a 0.5 floor: two markets' worth of SOL.
        assert_eq!(allowance(&b, &Standing { lamports: 550_000_000, ..rich }, cost, sol, 10_000, true), (2, Some(Skip::LowSol)));
        assert_eq!(allowance(&b, &Standing { lamports: 400_000_000, ..rich }, cost, sol, 10_000, true), (0, Some(Skip::LowSol)));
        // 150 pUSDC: two markets' worth of collateral; with 100 kept back, none.
        assert_eq!(allowance(&b, &Standing { collateral: 150_000_000, ..rich }, cost, sol, 10_000, true), (2, Some(Skip::LowCollateral)));
        let keep = Budget { collateral_reserve: 100_000_000, ..b };
        assert_eq!(allowance(&keep, &Standing { collateral: 150_000_000, ..rich }, cost, sol, 10_000, true), (0, Some(Skip::LowCollateral)));
        // Checked again before each market.
        assert_eq!(can_afford(&b, 520_000_000, 10_000_000_000, cost, sol), Some(Skip::LowSol));
        assert_eq!(can_afford(&b, 600_000_000, 70_000_000, cost, sol), Some(Skip::LowCollateral));
        assert_eq!(can_afford(&b, 600_000_000, 80_000_000, cost, sol), None);
    }

    #[test]
    fn create_args_are_a_create_price_command() {
        let c = Candidate { feed: "BTC/USD", side: Side::Below, level: 44_500 * E8, expo: -8, pct: 3.0, horizon: Horizon::Weekly, close_ts: 2_000_000, trading_end_ts: 1_996_400 };
        let a = create_args(&c, &["0xaa".into(), "0xbb".into()], Some(2), 100.0);
        assert_eq!(
            a.join(" "),
            "create price --feed BTC/USD --below 44500 --witness 0xaa --witness 0xbb --threshold 2 --at 2000000 --trading-end 1996400 --liquidity 100 --tag crypto --tag bitcoin --tag weekly"
        );
    }

    #[test]
    fn only_its_own_settled_and_cleared_markets_are_withdrawn_from() {
        use anchor_lang::{AnchorDeserialize, Space};
        let zeros = vec![0u8; predicant_sdk::Market::INIT_SPACE + 64];
        let base = || {
            let mut m = predicant_sdk::Market::deserialize(&mut &zeros[..]).unwrap();
            m.rule = Rule::PythPrice {
                feed_id: feeds::by_symbol("SOL/USD").unwrap().id(),
                expo: -8,
                mint: Pubkey::default(),
                test: PriceTest::Level { cmp: Cmp::Gte, level: 1 },
                max_conf_bps: 100,
                max_delay_secs: 120,
                witnesses: vec![],
                threshold: 1,
            };
            m
        };
        let me = Pubkey::new_unique();
        let mk = |creator: Pubkey, status: u8, cleared: bool, close: i64| {
            let mut m = base();
            m.creator = creator;
            m.status = status;
            m.close_ts = close;
            m.next_batch_id = 3;
            m.next_to_clear = if cleared { 3 } else { 2 };
            (Pubkey::new_unique(), m)
        };
        let ms = vec![
            mk(me, predicant_sdk::status::SETTLED, true, 20),
            mk(me, predicant_sdk::status::SETTLED, true, 10),
            mk(me, predicant_sdk::status::SETTLED, false, 5),
            mk(me, predicant_sdk::status::TRADING, true, 5),
            mk(Pubkey::new_unique(), predicant_sdk::status::SETTLED, true, 5),
        ];
        let got = withdrawable(&ms, &me, &HashSet::new());
        assert_eq!(got, vec![ms[1].0, ms[0].0], "oldest first");
        assert_eq!(withdrawable(&ms, &me, &HashSet::from([ms[1].0])), vec![ms[0].0], "done once");
        // Existing reads level markets only.
        let e = Existing::of(ms[0].0, &ms[0].1).unwrap();
        assert_eq!((e.feed, e.side, e.level), ("SOL/USD", Side::Above, 1));
    }
}
