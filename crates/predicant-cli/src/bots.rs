//! What the keeper and market-maker bots will and won't do, kept apart from
//! the RPC calls so each rule can be tested on its own.
//!
//! - The keeper works on markets a few at a time, each with a deadline, so a
//!   slow witness on one market can't hold up settlement on the others.
//! - It spends its own SOL only when the program pays it back for the work,
//!   unless the market is one it sponsors, and never past its budgets.
//! - The market maker trades only markets from creators it trusts, counts
//!   the fees in its edge, refuses stale prices and caps what it holds.

use std::collections::{HashMap, HashSet, VecDeque};
use std::future::Future;
use std::time::Duration;

use anchor_lang::prelude::Pubkey;
use futures::StreamExt;

// ---------------------------------------------------------------- scheduling

/// What decides how soon the keeper looks again at one unsettled, opened market.
#[derive(Clone, Copy, Debug, Default)]
pub struct MarketClock {
    pub close_ts: i64,
    /// A batch holds orders (to clear, deliver or close).
    pub orders_waiting: bool,
    /// A web market's claim is in its challenge window.
    pub web_observed: bool,
    /// The end of a price market's reading window (close + max delay).
    pub readings_until: Option<i64>,
    /// When the market can be settled INVALID for lack of evidence.
    pub invalid_at: Option<i64>,
}

/// Seconds around a moment that count as near it.
pub const NEAR_SECS: i64 = 120;

/// Whether any market has work due now or soon: then the keeper keeps its
/// fast cadence, so orders fill and readings land exactly as quickly as they
/// would if it never slowed down. Otherwise it can wait for a change.
pub fn work_near(markets: &[MarketClock], now: i64) -> bool {
    let near = |t: i64| (now - t).abs() <= NEAR_SECS;
    markets.iter().any(|m| {
        m.orders_waiting
            || m.web_observed
            || near(m.close_ts)
            // Readings (close, +30 s, +60 s), their finality and the settlement after them.
            || m.readings_until.is_some_and(|until| now >= m.close_ts && now <= until + 5 * NEAR_SECS)
            || m.invalid_at.is_some_and(|t| now >= t - NEAR_SECS && now <= t + 5 * NEAR_SECS)
    })
}

/// Markets the keeper works on at once.
pub const KEEPER_CONCURRENCY: usize = 8;
/// The most one market's on-chain work (clearing, delivering, readings,
/// settling) may take in a pass.
pub const CHAIN_DEADLINE: Duration = Duration::from_secs(20);
/// The most one market's web evidence (asking its witnesses) may take.
pub const WEB_DEADLINE: Duration = Duration::from_secs(45);

/// Run `work` for every item, at most `limit` at a time, giving each at most
/// `deadline`. Returns each item with whether it finished in time.
pub async fn bounded<K, F, Fut>(items: Vec<K>, limit: usize, deadline: Duration, work: F) -> Vec<(K, bool)>
where
    K: Clone,
    F: Fn(K) -> Fut,
    Fut: Future<Output = ()>,
{
    futures::stream::iter(items)
        .map(|k| {
            let fut = work(k.clone());
            async move { (k, tokio::time::timeout(deadline, fut).await.is_ok()) }
        })
        .buffer_unordered(limit.max(1))
        .collect()
        .await
}

/// Markets whose web work keeps running out of time wait longer before the
/// next try (1, 2, 4… minutes, at most 30), and go after the others.
#[derive(Default)]
pub struct Backoff {
    slow: HashMap<Pubkey, (u32, i64)>,
}

impl Backoff {
    const BASE_SECS: i64 = 60;
    const MAX_SECS: i64 = 1_800;

    pub fn ready(&self, key: &Pubkey, now: i64) -> bool {
        self.slow.get(key).is_none_or(|(_, at)| now >= *at)
    }

    pub fn strikes(&self, key: &Pubkey) -> u32 {
        self.slow.get(key).map_or(0, |(n, _)| *n)
    }

    /// It ran out of time: wait longer before the next try. Returns the wait.
    pub fn timed_out(&mut self, key: Pubkey, now: i64) -> i64 {
        let e = self.slow.entry(key).or_insert((0, 0));
        e.0 += 1;
        let wait = (Self::BASE_SECS << (e.0 - 1).min(10)).min(Self::MAX_SECS);
        e.1 = now + wait;
        wait
    }

    pub fn finished(&mut self, key: &Pubkey) {
        self.slow.remove(key);
    }

    /// Markets waiting out a backoff, slowest first: (market, strikes, next try).
    pub fn waiting(&self) -> Vec<(Pubkey, u32, i64)> {
        let mut v: Vec<(Pubkey, u32, i64)> = self.slow.iter().map(|(k, (n, at))| (*k, *n, *at)).collect();
        v.sort_by_key(|(k, n, _)| (std::cmp::Reverse(*n), *k));
        v
    }

    /// Markets that have never run out of time first; the slowest last.
    pub fn order(&self, keys: &mut [Pubkey]) {
        keys.sort_by_key(|k| self.strikes(k));
    }
}

// ---------------------------------------------------------------- keeper money

/// The fee for one signature (the keeper sets no priority fee).
pub const SIGNATURE_FEE: u64 = 5_000;

/// Lamports to keep an account of `len` data bytes rent-exempt at Solana's
/// original rate (3,480 lamports per byte-year, two years, 128 bytes overhead).
/// Clusters can charge less (devnet does); the keeper asks the cluster and uses
/// this only when it can't (`rent_exempt_at`).
pub fn rent_exempt(len: usize) -> u64 {
    (128 + len as u64) * 3_480 * 2
}

/// Rent-exempt lamports for `len` data bytes, given what the cluster charges for
/// an empty account (its 128 bytes of overhead): the same rate per byte.
pub fn rent_exempt_at(len: usize, empty_account: u64) -> u64 {
    ((empty_account as u128 * (128 + len as u128)) / 128) as u64
}

/// What a reward of `units` collateral base units is worth in lamports: a
/// dollar stablecoin at the SOL price, anything else (or no price) nothing.
pub fn reward_lamports(units: u64, decimals: u8, dollar: bool, sol_usd: Option<f64>) -> u64 {
    match sol_usd.filter(|p| *p > 0.0) {
        Some(p) if dollar => {
            let usd = units as f64 / 10f64.powi(decimals as i32);
            (usd / p * 1e9).floor().clamp(0.0, u64::MAX as f64) as u64
        }
        _ => 0,
    }
}

/// How much SOL the keeper may spend: per pass, per hour, and per hour on
/// other people's accounts in markets it sponsors.
pub struct SolBudget {
    per_pass: u64,
    per_hour: u64,
    rent_per_hour: u64,
    pass_spent: u64,
    /// (unix time, lamports, of which rent for other people's accounts).
    recent: VecDeque<(i64, u64, u64)>,
}

impl SolBudget {
    pub fn new(per_pass: u64, per_hour: u64, rent_per_hour: u64) -> Self {
        SolBudget { per_pass, per_hour, rent_per_hour, pass_spent: 0, recent: VecDeque::new() }
    }

    pub fn start_pass(&mut self) {
        self.pass_spent = 0;
    }

    fn last_hour(&mut self, now: i64) -> (u64, u64) {
        while self.recent.front().is_some_and(|(t, _, _)| *t <= now - 3_600) {
            self.recent.pop_front();
        }
        self.recent.iter().fold((0, 0), |(a, r), (_, x, y)| (a + x, r + y))
    }

    /// Spend `cost` (of which `rent` for other people's accounts) if every
    /// budget has room; false (nothing spent) if not.
    pub fn take(&mut self, cost: u64, rent: u64, now: i64) -> bool {
        let (hour, hour_rent) = self.last_hour(now);
        if self.pass_spent + cost > self.per_pass || hour + cost > self.per_hour || hour_rent + rent > self.rent_per_hour {
            return false;
        }
        self.pass_spent += cost;
        self.recent.push_back((now, cost, rent));
        true
    }
}

/// One transaction the keeper could send, in lamports.
#[derive(Clone, Copy, Debug, Default)]
pub struct Crank {
    /// What the program pays the keeper for it.
    pub reward: u64,
    pub fee: u64,
    /// Rent for accounts the keeper creates that nobody else owns (never returned to it).
    pub own_rent: u64,
    /// Rent for token accounts it would create for other people.
    pub others_rent: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    Send,
    /// It costs more than it pays, and the market isn't sponsored.
    Unprofitable,
    /// It would pay for someone else's account without being paid back.
    PaysOthersRent,
    /// A budget is used up.
    OverBudget,
}

/// Whether to send `c`. In a market it doesn't sponsor, the keeper sends
/// only what pays for itself (rent included), so nobody can make it pay for
/// their accounts or for work on markets that pay keepers nothing. Every
/// send, sponsored or not, comes out of the budget.
pub fn judge(c: &Crank, sponsored: bool, budget: &mut SolBudget, now: i64) -> Verdict {
    let cost = c.fee + c.own_rent + c.others_rent;
    if !sponsored && c.reward < cost {
        return if c.others_rent > 0 { Verdict::PaysOthersRent } else { Verdict::Unprofitable };
    }
    if !budget.take(cost, c.others_rent, now) {
        return Verdict::OverBudget;
    }
    Verdict::Send
}

// ---------------------------------------------------------------- reporting

/// The health report's key for a keeper action (`client::KeeperAction::what`).
pub fn action_kind(what: &str) -> &'static str {
    if what.starts_with("clear batch") {
        "clear"
    } else if what.starts_with("deliver") {
        "deliver"
    } else if what.starts_with("close batch") {
        "close_batch"
    } else if what.starts_with("post") {
        // A Pyth update posted as a price market's reading.
        "reading"
    } else if what.starts_with("settle") {
        "settle"
    } else if what.starts_with("read the on-chain") {
        "observe"
    } else {
        "other"
    }
}

/// The health report's key for a refusal.
pub fn verdict_key(v: Verdict) -> &'static str {
    match v {
        Verdict::Send => "send",
        Verdict::Unprofitable => "unprofitable",
        Verdict::PaysOthersRent => "pays_others_rent",
        Verdict::OverBudget => "over_budget",
    }
}

/// The health report's key for a reason the market maker leaves a market alone
/// (`mm_refuses`).
pub fn mm_reason_key(why: &str) -> &'static str {
    match why {
        "its creator isn't on the list" => "creator_not_listed",
        "another collateral" => "other_collateral",
        "placement fee too high" => "order_fee_too_high",
        "trading fee too high" => "trading_fee_too_high",
        "Pyth price too old" => "price_too_old",
        _ => "other",
    }
}

/// Seconds after a price market's reading time with nothing posted before the
/// keeper reports the reading late (Pyth's sponsored feeds update about once
/// a minute; a reading takes the first update at or after its time).
pub const READING_LATE_SECS: i64 = NEAR_SECS;

/// Markets the keeper (or the market maker) works for whatever they pay:
/// listed creators' markets, or listed markets.
#[derive(Clone, Debug, Default)]
pub struct Allowlist(HashSet<Pubkey>);

impl Allowlist {
    /// `own` (the bot's key) plus the listed keys.
    pub fn new(own: Pubkey, listed: &[String]) -> Result<Self, String> {
        let mut set = HashSet::from([own]);
        for s in listed.iter().map(|s| s.trim()).filter(|s| !s.is_empty()) {
            set.insert(predicant_sdk::client::parse_pubkey(s)?);
        }
        Ok(Allowlist(set))
    }

    pub fn covers(&self, market: &Pubkey, creator: &Pubkey) -> bool {
        self.0.contains(market) || self.0.contains(creator)
    }
}

// ---------------------------------------------------------------- market maker

/// What the market maker refuses.
#[derive(Clone, Debug)]
pub struct MmGuards {
    /// Only markets from these creators (or these markets).
    pub allow: Allowlist,
    /// Only markets in this collateral.
    pub collateral: Pubkey,
    /// The most placement fee it pays per order, in whole collateral units.
    pub max_order_fee: f64,
    /// The highest trading fee it pays.
    pub max_fee_bps: u16,
    /// The oldest Pyth price it trades on, in seconds.
    pub max_price_age: i64,
    /// The most it holds in one market, valued at the market's price, in whole units.
    pub max_exposure: f64,
}

/// Why the market maker leaves a market alone, if it does.
pub fn mm_refuses(g: &MmGuards, key: &Pubkey, m: &predicant_sdk::Market, publish_time: i64, now: i64) -> Option<&'static str> {
    let scale = 10f64.powi(m.collateral_decimals as i32);
    if !g.allow.covers(key, &m.creator) {
        Some("its creator isn't on the list")
    } else if m.collateral_mint != g.collateral {
        Some("another collateral")
    } else if m.order_fee as f64 > g.max_order_fee * scale {
        Some("placement fee too high")
    } else if m.fee_rate_bps() > g.max_fee_bps {
        Some("trading fee too high")
    } else if now - publish_time > g.max_price_age {
        Some("Pyth price too old")
    } else {
        None
    }
}

/// Whether buying `shares` (base units, each paying one collateral base unit
/// if it wins) at `amount` plus trading fee `fee` plus placement fee
/// `order_fee` is expected to beat fair value by at least `edge` per share.
pub fn worth_it(shares: u64, fair_side: f64, amount: u64, fee: u64, order_fee: u64, edge: f64) -> bool {
    let expected = shares as f64 * fair_side;
    let cost = amount as f64 + fee as f64 + order_fee as f64;
    expected - cost >= edge * shares as f64
}

/// Whether holding `yes` and `no` shares (valued at `price_yes`) plus a new
/// order costing `new_cost` stays within `cap` (all in base units).
pub fn within_exposure(yes: u64, no: u64, price_yes: f64, new_cost: u64, cap: u64) -> bool {
    let held = yes as f64 * price_yes + no as f64 * (1.0 - price_yes);
    held + new_cost as f64 <= cap as f64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_keeper_stays_quick_only_while_work_is_near() {
        let close = 10_000;
        let price = MarketClock { close_ts: close, readings_until: Some(close + 90), invalid_at: Some(close + 90 + 86_400), ..Default::default() };
        // Hours before close, nothing waiting: it can slow down.
        assert!(!work_near(&[price], close - 3_600));
        // Close is near, or the readings are being taken and settled.
        assert!(work_near(&[price], close - 60));
        assert!(work_near(&[price], close + 45));
        assert!(work_near(&[price], close + 600));
        // Waiting out the grace period for a reading that never came: slow.
        assert!(!work_near(&[price], close + 3 * 3_600));
        // ...until INVALID is near.
        assert!(work_near(&[price], close + 90 + 86_400 - 30));
        // Orders waiting in a batch, or a web claim being challenged: quick.
        assert!(work_near(&[MarketClock { orders_waiting: true, ..price }], close - 3_600));
        assert!(work_near(&[MarketClock { web_observed: true, ..price }], close - 3_600));
        assert!(!work_near(&[], close));
    }
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    #[tokio::test]
    async fn slow_markets_do_not_hold_up_the_others() {
        // 20 markets, 10 of them waiting on a witness that never answers.
        let done = Arc::new(AtomicUsize::new(0));
        let started = std::time::Instant::now();
        let out = bounded((0..20).collect::<Vec<u32>>(), 8, Duration::from_millis(200), |i| {
            let done = done.clone();
            async move {
                if i % 2 == 0 {
                    std::future::pending::<()>().await;
                }
                done.fetch_add(1, Ordering::SeqCst);
            }
        })
        .await;
        assert_eq!(done.load(Ordering::SeqCst), 10, "every answering market finished");
        assert_eq!(out.iter().filter(|(_, ok)| !ok).count(), 10, "the hanging ones were cut off");
        assert!(out.iter().all(|(i, ok)| *ok == (i % 2 == 1)));
        // Serially that would never end; eight at a time it takes two deadlines.
        assert!(started.elapsed() < Duration::from_millis(1_000), "{:?}", started.elapsed());
    }

    #[test]
    fn markets_that_keep_timing_out_back_off_and_go_last() {
        let (a, b, c) = (Pubkey::new_unique(), Pubkey::new_unique(), Pubkey::new_unique());
        let mut bo = Backoff::default();
        assert!(bo.ready(&a, 0));
        assert_eq!(bo.timed_out(a, 1_000), 60);
        assert!(!bo.ready(&a, 1_059) && bo.ready(&a, 1_060));
        assert_eq!(bo.timed_out(a, 1_060), 120);
        assert_eq!(bo.timed_out(a, 1_180), 240);
        for _ in 0..10 {
            bo.timed_out(a, 2_000);
        }
        assert_eq!(bo.timed_out(a, 5_000), 1_800, "at most half an hour");
        bo.timed_out(b, 5_000);
        let mut keys = vec![a, b, c];
        bo.order(&mut keys);
        assert_eq!(keys, vec![c, b, a], "never slow first, slowest last");
        assert_eq!(bo.waiting().iter().map(|(k, n, _)| (*k, *n)).collect::<Vec<_>>(), vec![(a, 14), (b, 1)], "slowest first");
        bo.finished(&a);
        assert!(bo.ready(&a, 5_001) && bo.strikes(&a) == 0, "an answer clears the record");
    }

    #[test]
    fn reports_name_actions_refusals_and_skips() {
        // The texts client::keeper_actions writes.
        assert_eq!(action_kind("clear batch 3 (2 filled, 0 left out)"), "clear");
        assert_eq!(action_kind("deliver order 1 of batch 3"), "deliver");
        assert_eq!(action_kind("close batch 3"), "close_batch");
        assert_eq!(action_kind("post the Pyth update published at 100 as reading [0]"), "reading");
        assert_eq!(action_kind("settle on the median of the three readings"), "settle");
        assert_eq!(action_kind("settle INVALID (a reading is missing)"), "settle");
        assert_eq!(action_kind("read the on-chain value"), "observe");
        assert_eq!(action_kind("something new"), "other");
        assert_eq!(verdict_key(Verdict::OverBudget), "over_budget");
        assert_eq!(verdict_key(Verdict::PaysOthersRent), "pays_others_rent");
        // Every reason mm_refuses gives has its own key.
        for why in ["its creator isn't on the list", "another collateral", "placement fee too high", "trading fee too high", "Pyth price too old"] {
            assert_ne!(mm_reason_key(why), "other", "{why}");
        }
    }

    fn budget() -> SolBudget {
        SolBudget::new(20_000_000, 500_000_000, 50_000_000)
    }

    #[test]
    fn keeper_skips_cranks_that_cost_more_than_they_pay() {
        let mut b = budget();
        let clear_for_nothing = Crank { reward: 0, fee: SIGNATURE_FEE, ..Default::default() };
        assert_eq!(judge(&clear_for_nothing, false, &mut b, 0), Verdict::Unprofitable, "a zero-fee batch on a stranger's market");
        assert_eq!(judge(&clear_for_nothing, true, &mut b, 0), Verdict::Send, "a sponsored market is worked anyway");
        let paid = Crank { reward: 20_000, fee: SIGNATURE_FEE, ..Default::default() };
        assert_eq!(judge(&paid, false, &mut b, 0), Verdict::Send, "a reward that covers the fee");
        let first_reading = Crank { reward: 10_000, fee: SIGNATURE_FEE, own_rent: rent_exempt(200), ..Default::default() };
        assert_eq!(judge(&first_reading, false, &mut b, 0), Verdict::Unprofitable, "the account's rent counts too");
    }

    #[test]
    fn keeper_never_funds_strangers_accounts_without_being_paid() {
        let mut b = budget();
        let ata = rent_exempt(predicant_sdk::client::TOKEN_ACCOUNT_SPACE);
        // The cluster's own rate: devnet's 2,575 lamports per byte (674,650 for 134 bytes).
        assert_eq!(rent_exempt_at(134, 128 * 2_575), 674_650);
        assert_eq!(rent_exempt_at(200, rent_exempt(0)), rent_exempt(200));
        assert!((2_000_000..2_200_000).contains(&ata), "{ata}");
        // Delivering a fill to a fresh owner creates their token accounts and pays nothing.
        let deliver = Crank { reward: 0, fee: SIGNATURE_FEE, others_rent: 2 * ata, ..Default::default() };
        assert_eq!(judge(&deliver, false, &mut b, 0), Verdict::PaysOthersRent);
        // Once their accounts exist it is only the fee, still unpaid.
        let deliver = Crank { others_rent: 0, ..deliver };
        assert_eq!(judge(&deliver, false, &mut b, 0), Verdict::Unprofitable);
        // A bounty that covers the bounty owner's new account is fine.
        let settle = Crank { reward: ata + SIGNATURE_FEE, fee: SIGNATURE_FEE, others_rent: ata, ..Default::default() };
        assert_eq!(judge(&settle, false, &mut b, 0), Verdict::Send);
    }

    #[test]
    fn keeper_spending_stops_at_its_budgets() {
        let mut b = SolBudget::new(12_000, 20_000, 6_000);
        let fee = Crank { reward: 0, fee: 5_000, ..Default::default() };
        assert_eq!(judge(&fee, true, &mut b, 0), Verdict::Send);
        assert_eq!(judge(&fee, true, &mut b, 0), Verdict::Send);
        assert_eq!(judge(&fee, true, &mut b, 0), Verdict::OverBudget, "per pass");
        b.start_pass();
        assert_eq!(judge(&fee, true, &mut b, 10), Verdict::Send);
        assert_eq!(judge(&fee, true, &mut b, 10), Verdict::Send);
        b.start_pass();
        assert_eq!(judge(&fee, true, &mut b, 20), Verdict::OverBudget, "per hour");
        b.start_pass();
        assert_eq!(judge(&fee, true, &mut b, 3_601), Verdict::Send, "the hour moves on");
        // Sponsored rent for other people's accounts has its own, smaller cap.
        let mut b = SolBudget::new(u64::MAX / 4, u64::MAX / 4, 6_000);
        let rent = Crank { reward: 0, fee: 0, others_rent: 4_000, ..Default::default() };
        assert_eq!(judge(&rent, true, &mut b, 0), Verdict::Send);
        assert_eq!(judge(&rent, true, &mut b, 0), Verdict::OverBudget);
        assert_eq!(judge(&fee, true, &mut b, 0), Verdict::Send, "other work goes on");
    }

    #[test]
    fn rewards_count_only_in_dollars_with_a_price() {
        // 1 pUSDC (6 decimals) at $200 a SOL is 0.005 SOL.
        assert_eq!(reward_lamports(1_000_000, 6, true, Some(200.0)), 5_000_000);
        assert_eq!(reward_lamports(1_000_000, 6, false, Some(200.0)), 0, "not a dollar token");
        assert_eq!(reward_lamports(1_000_000, 6, true, None), 0, "no SOL price");
    }

    fn market(creator: Pubkey, collateral: Pubkey) -> predicant_sdk::Market {
        use anchor_lang::{AnchorDeserialize, Space};
        let zeros = vec![0u8; predicant_sdk::Market::INIT_SPACE + 64];
        let mut m = predicant_sdk::Market::deserialize(&mut &zeros[..]).unwrap();
        m.creator = creator;
        m.collateral_mint = collateral;
        m.collateral_decimals = 6;
        m.order_fee = 10_000;
        m.fee_bps = 100;
        m
    }

    #[test]
    fn mm_trades_only_trusted_cheap_fresh_markets() {
        let (me, friend, stranger, usdc) = (Pubkey::new_unique(), Pubkey::new_unique(), Pubkey::new_unique(), Pubkey::new_unique());
        let g = MmGuards {
            allow: Allowlist::new(me, &[friend.to_string()]).unwrap(),
            collateral: usdc,
            max_order_fee: 0.05,
            max_fee_bps: 200,
            max_price_age: 60,
            max_exposure: 50.0,
        };
        let key = Pubkey::new_unique();
        assert_eq!(mm_refuses(&g, &key, &market(me, usdc), 1_000, 1_010), None);
        assert_eq!(mm_refuses(&g, &key, &market(friend, usdc), 1_000, 1_010), None);
        assert_eq!(mm_refuses(&g, &key, &market(stranger, usdc), 1_000, 1_010), Some("its creator isn't on the list"));
        assert_eq!(mm_refuses(&g, &key, &market(me, Pubkey::new_unique()), 1_000, 1_010), Some("another collateral"));
        let mut m = market(me, usdc);
        m.order_fee = 2_500_000; // half of a 5-unit order
        assert_eq!(mm_refuses(&g, &key, &m, 1_000, 1_010), Some("placement fee too high"));
        let mut m = market(me, usdc);
        m.fee_bps = 700;
        assert_eq!(mm_refuses(&g, &key, &m, 1_000, 1_010), Some("trading fee too high"));
        assert_eq!(mm_refuses(&g, &key, &market(me, usdc), 1_000, 1_061), Some("Pyth price too old"));
    }

    #[test]
    fn mm_skips_trades_whose_fees_eat_the_edge() {
        // 10 shares at 0.50 with fair value 0.55: a 0.05 gap, above a 0.03 edge.
        let (shares, amount) = (10_000_000, 5_000_000);
        assert!(worth_it(shares, 0.55, amount, 0, 0, 0.03), "no fees: worth it");
        assert!(!worth_it(shares, 0.55, amount, 50_000, 200_000, 0.03), "1% trading fee and a 0.20 placement fee leave 0.025 a share");
        assert!(!worth_it(shares, 0.55, amount, 0, 2_500_000, 0.03), "a placement fee of half the order");
    }

    #[test]
    fn mm_caps_what_it_holds_in_one_market() {
        let cap = 50_000_000;
        assert!(within_exposure(0, 0, 0.5, 5_000_000, cap));
        assert!(within_exposure(80_000_000, 0, 0.5, 5_000_000, cap), "40 held + 5");
        assert!(!within_exposure(100_000_000, 0, 0.5, 1_000_000, cap), "50 held already");
        assert!(!within_exposure(0, 60_000_000, 0.2, 5_000_000, cap), "NO valued at 0.8");
    }
}
