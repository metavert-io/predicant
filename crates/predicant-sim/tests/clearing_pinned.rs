//! Tests that pin the program's batch search to its exact choices, plus two
//! behaviours the property tests can't see (found by mutation testing).
//!
//! The program runs `clearing::find_mask` itself when it clears a batch, so
//! which orders fill is consensus behaviour: a change to the search (its
//! evaluation budget, where a cut may fall, the order it tries a tier's parts
//! in) changes who gets filled on chain, even when every result is still a
//! valid clearing. The property tests only check validity; these tests fail on
//! any change. If you changed the search on purpose, rerun with
//! `PREDICANT_PRINT_PINS=1 cargo test -p predicant-sim --test clearing_pinned -- --nocapture`
//! and update the pinned values, and say why in the commit.

use anchor_lang::prelude::Pubkey;
use predicant::clearing::{self, Clearing};
use predicant::lmsr::{self, State};
use predicant::state::{order_state, side, Order};

const SHARE: u64 = 1_000_000;

fn order(side: u8, is_buy: bool, shares: u64, limit: u64) -> Order {
    Order { owner: Pubkey::new_from_array([7; 32]), side, is_buy, shares, limit, state: order_state::PENDING, amount: 0, fee: 0 }
}

fn print_pins() -> bool {
    std::env::var_os("PREDICANT_PRINT_PINS").is_some()
}

/// splitmix64: the same batches on every machine.
struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
    fn chance(&mut self, pct: u64) -> bool {
        self.below(100) < pct
    }
}

/// FNV-1a over everything a clearing decides.
#[derive(Default)]
struct Digest(u64);
impl Digest {
    fn add(&mut self, v: u128) {
        if self.0 == 0 {
            self.0 = 0xcbf2_9ce4_8422_2325;
        }
        for byte in v.to_le_bytes() {
            self.0 = (self.0 ^ byte as u64).wrapping_mul(0x0100_0000_01b3);
        }
    }
    fn clearing(&mut self, mask: u32, c: &Clearing) {
        self.add(mask as u128);
        self.add(c.price_yes.num);
        self.add(c.price_no.num);
        self.add(c.d_yes as u128);
        self.add(c.d_no as u128);
        for f in &c.fills {
            self.add(f.state as u128);
            self.add(f.amount as u128);
            self.add(f.fee as u128);
        }
    }
}

#[test]
fn opening_puts_the_offset_on_the_likelier_side() {
    // Offsets are never negative: the side the market opens in favour of
    // carries the whole offset (whole units, so it can round to 0 for a tiny
    // b near even odds), the other side none.
    for b in [1_000u64, 20 * SHARE, 1_000_000_000_000] {
        assert_eq!(lmsr::opening(b, 5_000).0, 0);
        assert_eq!(lmsr::opening(b, 5_000).1, 0);
        for bps in [100u16, 2_500, 4_999, 5_001, 7_500, 9_900] {
            let (q_yes, q_no, _) = lmsr::opening(b, bps);
            let (favoured, other) = if bps > 5_000 { (q_yes, q_no) } else { (q_no, q_yes) };
            assert!(favoured >= 0 && other == 0, "b {b}, {bps} bps: ({q_yes}, {q_no})");
            assert!(favoured > 0 || b == 1_000, "b {b}, {bps} bps: ({q_yes}, {q_no})");
        }
    }
}

#[test]
fn a_tier_that_does_not_fit_whole_fills_its_smaller_orders() {
    // Four YES buys at exactly the same per-share limit: 2, 2, 5 and 30
    // shares. All four together push the price past the limit; the 9 shares
    // of the smaller three fit. The search tries a tier's parts smallest
    // first, and identical orders (the two 2-share ones) as one part, so the
    // 30-share order can't keep the others out, whatever the arrival order.
    let s = State { q_yes: 0, q_no: 0, b: 20 * SHARE };
    let probe = clearing::clear(&s, &[order(side::YES, true, 9 * SHARE, 9 * SHARE + 9 * SHARE / 50)], 0, 200).unwrap();
    // A whole-share limit just above what 9 shares cost each, fee included.
    let per = (probe.fills[0].amount + probe.fills[0].fee) * 1_001 / 9_000 + 1;
    let sizes = [2u64, 2, 5, 30];
    for perm in [[0usize, 1, 2, 3], [3, 2, 1, 0], [2, 3, 0, 1], [3, 0, 2, 1], [0, 3, 1, 2], [2, 0, 3, 1]] {
        let orders: Vec<Order> = perm.iter().map(|&k| order(side::YES, true, sizes[k] * SHARE, sizes[k] * per)).collect();
        assert!(clearing::clear(&s, &orders, 0, 200).is_err(), "the whole tier must not fit");
        let (mask, c) = clearing::find_mask(&s, &orders, 200);
        let big = perm.iter().position(|&k| k == 3).unwrap();
        assert_eq!(mask, 1 << big, "only the 30-share order is left out ({perm:?})");
        assert_eq!(c.filled, 3);
    }
}

#[test]
fn an_order_exactly_at_its_limit_fills() {
    // A limit is inclusive: an order whose cost (or proceeds) after the fee
    // equals its limit exactly fills. Each side and direction, alone.
    let s = State { q_yes: 3 * SHARE as i128, q_no: 0, b: 20 * SHARE };
    for (sd, buy) in [(side::YES, true), (side::YES, false), (side::NO, true), (side::NO, false)] {
        let shares = 4 * SHARE;
        let loose = if buy { shares + shares / 50 } else { 0 };
        let probe = clearing::clear(&s, &[order(sd, buy, shares, loose)], 0, 200).unwrap();
        let f = probe.fills[0];
        assert!(f.fee > 0);
        let exact = if buy { f.amount + f.fee } else { f.amount - f.fee };
        let orders = [order(sd, buy, shares, exact)];
        let c = clearing::clear(&s, &orders, 0, 200).unwrap_or_else(|e| panic!("side {sd}, buy {buy}: {e:?}"));
        assert_eq!(c.fills[0].state, order_state::FILLED);
        assert_eq!(clearing::find_mask(&s, &orders, 200).0, 0, "find_mask keeps it in");
        // One unit stricter and it can't fill.
        let stricter = [order(sd, buy, shares, if buy { exact - 1 } else { exact + 1 })];
        assert_eq!(clearing::clear(&s, &stricter, 0, 200), Err(clearing::ClearError::LimitNotMet(0)));
        // Only the side that traded records a price (trade.rs stores e12()).
        assert_eq!((c.yes_traded, c.no_traded), (sd == side::YES, sd == side::NO));
        let p = if sd == side::YES { c.price_yes } else { c.price_no };
        assert_eq!(p.e12() as u128, p.num, "prices are already on the 1e-12 grid");
    }
    assert_eq!(clearing::GroupPrice { num: 1, den: 3 }.e12(), 333_333_333_334, "rounded up");
    assert_eq!(clearing::GroupPrice { num: 1, den: 0 }.e12(), 0);
}

#[test]
fn a_search_that_runs_out_of_budget_gives_its_pinned_answer() {
    // The program's own hard case: 32 buys alternating sides with limits 1%
    // apart. The search runs out of its MAX_EVALUATIONS budget, which caps the
    // compute a clearing can take, and returns the best valid set it saw.
    let s = State { q_yes: 0, q_no: 0, b: 20 * SHARE };
    let orders: Vec<Order> = (0..32u64)
        .map(|i| {
            let sh = 3 * SHARE;
            let l = (3 * SHARE * (40 + i) / 100).min(sh + sh / 50 + 1);
            order(if i % 2 == 0 { side::YES } else { side::NO }, true, sh, l)
        })
        .collect();
    let (mask, c) = clearing::find_mask(&s, &orders, 200);
    assert!(clearing::clear(&s, &orders, mask, 200).is_ok());
    let mut d = Digest::default();
    d.clearing(mask, &c);
    if print_pins() {
        println!("budget case: mask {mask:#034b}, digest {:#018x}", d.0);
    }
    assert_eq!(mask, PINNED_BUDGET_MASK, "find_mask's choice changed");
    assert_eq!(d.0, PINNED_BUDGET_DIGEST, "the clearing changed");
}

const PINNED_BUDGET_MASK: u32 = u32::MAX; // everyone left out and refunded
const PINNED_BUDGET_DIGEST: u64 = 0xf30d_24db_8cfc_ff51;

/// One seeded batch: limits near the market price so the search has work to
/// do, with identical twins, equal per-share limits at different sizes, and
/// hard cases (all buys, alternating sides, limits close together).
fn batch(rng: &mut Rng) -> (State, Vec<Order>, u16) {
    let b = [SHARE, 20 * SHARE, 1_000 * SHARE, 1_000_000 * SHARE][rng.below(4) as usize];
    let (qy, qn, _) = lmsr::opening(b, 100 + rng.below(9_801) as u16);
    let s = State { q_yes: qy + (rng.below(4 * b) as i128), q_no: qn + (rng.below(4 * b) as i128), b };
    let fee = [0u16, 100, 200, 700][rng.below(4) as usize];
    let p_yes = lmsr::price_yes(&s).to_num::<f64>();
    let n = 1 + rng.below(32) as usize;
    let hard = rng.chance(20);
    let mut orders: Vec<Order> = Vec::with_capacity(n);
    for i in 0..n {
        if i > 0 && rng.chance(20) {
            orders.push(orders[i - 1]); // an identical twin
            continue;
        }
        let (yes, buy) = if hard { (i % 2 == 0, true) } else { (rng.chance(50), rng.chance(60)) };
        let shares = if rng.chance(70) { (1 + rng.below(b / SHARE * 2 + 2)) * SHARE } else { SHARE + rng.below(b * 2) };
        let shares = shares.min(clearing::MAX_ORDER_SHARES);
        let p = if yes { p_yes } else { 1.0 - p_yes };
        // Buyers bid around 95–125% of the price, sellers ask 75–105%.
        let base = if buy { 0.95 } else { 0.75 };
        let factor = if hard { 0.4 + i as f64 / 100.0 } else { base + rng.below(3_001) as f64 / 10_000.0 };
        let max = if buy { shares + shares / 50 + 1 } else { shares };
        let mut limit = ((shares as f64 * p * factor) as u64).min(max);
        if i > 0 && rng.chance(15) {
            // Same per-share limit as the previous order, another size: one tier, two parts.
            let prev = orders[i - 1];
            if prev.side == (if yes { side::YES } else { side::NO }) && prev.is_buy == buy {
                limit = ((prev.limit as u128 * shares as u128 / prev.shares as u128) as u64).min(max);
            }
        }
        orders.push(order(if yes { side::YES } else { side::NO }, buy, shares, if buy { limit.max(1) } else { limit }));
    }
    (s, orders, fee)
}

#[test]
fn seeded_batches_clear_exactly_as_pinned() {
    let mut rng = Rng(0x5052_4544_4943_414E); // "PREDICAN"
    let mut d = Digest::default();
    let (mut partial, mut all_out, mut all_in) = (0, 0, 0);
    for _ in 0..400 {
        let (s, orders, fee) = batch(&mut rng);
        let (mask, c) = clearing::find_mask(&s, &orders, fee);
        d.clearing(mask, &c);
        match mask.count_ones() as usize {
            0 => all_in += 1,
            k if k == orders.len() => all_out += 1,
            _ => partial += 1,
        }
    }
    if print_pins() {
        println!("seeded batches: digest {:#018x} ({partial} partial, {all_out} all left out, {all_in} all filled)", d.0);
    }
    // The batches exercise the search, not just the easy cases.
    assert!(partial >= 100 && all_in >= 20, "{partial} partial, {all_out} all left out, {all_in} all filled");
    assert_eq!(d.0, PINNED_SEEDED_DIGEST, "find_mask's choices changed");
}

const PINNED_SEEDED_DIGEST: u64 = 0x99cf_3fd2_8803_a91e;

/// A reported finding, measured: how often find_mask's choice breaks
/// clear()'s exclusion rule, and how often it refunds every order in a batch
/// although at least one order would fill on its own (it gives up when its
/// evaluation budget runs out and it has seen no valid set). Neither breaks a
/// limit or the vault; both cost traders fills. Pinned so a change to the
/// search shows up here as a change in these counts.
#[test]
fn how_often_the_search_gives_up() {
    let mut rng = Rng(0x5052_4544_4943_414E);
    let (mut lone, mut twins, mut all_out, mut all_out_but_one_fits) = (0, 0, 0, 0);
    for _ in 0..4_000 {
        let (s, orders, fee) = batch(&mut rng);
        let (mask, _) = clearing::find_mask(&s, &orders, fee);
        if let Err(clearing::ClearError::BadExclusion(e)) = clearing::clear(&s, &orders, mask, fee) {
            let x = orders[e];
            let n = orders.iter().filter(|o| o.side == x.side && o.is_buy == x.is_buy && o.shares == x.shares && o.limit == x.limit).count();
            if n > 1 {
                twins += 1
            } else {
                lone += 1
            }
        }
        if mask.count_ones() as usize == orders.len() && orders.len() > 1 {
            all_out += 1;
            if (0..orders.len()).any(|i| clearing::clear(&s, &orders, mask & !(1u32 << i), fee).is_ok()) {
                all_out_but_one_fits += 1;
            }
        }
    }
    let got = (lone, twins, all_out, all_out_but_one_fits);
    if print_pins() {
        println!("of 4000 batches: (lone bad exclusions, twin bad exclusions, all left out, all left out though one fits) = {got:?}");
    }
    assert_eq!(got, (0, 4, 1_250, 280));
}
