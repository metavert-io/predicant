//! Property tests on the program's own clearing code (`predicant::clearing`).
//! Keep the whole file under a minute in a debug build.

use predicant_sim::props::{self, Impl, Mismatch};
use predicant_sim::rng::Rng;
use predicant_sim::strategies::{self, Audit};
use predicant_sim::*;

/// Every simulated batch conserves collateral to the base unit, every fill
/// meets its limit, excluded orders pay nothing, and the vault stays solvent.
#[test]
fn collateral_is_conserved_and_limits_hold() {
    let mut audit = Audit::default();
    for (i, &(b, fee, p0)) in [(100.0, 0u16, 5000u16), (100.0, 700, 1000), (1000.0, 200, 9000), (10000.0, 200, 5000)].iter().enumerate() {
        let mut st = strategies::BaseStats::default();
        strategies::baseline_run(b, fee, p0, 7 + i as u64, 60, &mut st, &mut audit);
    }
    // Attacks, spam and settlement paths too.
    let _ = strategies::run_attack(100.0, 5000, 200, 50, None, strategies::Variant::RideAlong, strategies::Role::CreatorKeeper, 200 * DEC, &mut audit);
    let _ = strategies::spam_batches(100.0, 5000, 200, strategies::Role::Outsider, 3, &mut audit);
    let _ = strategies::run_set_attack(100.0, 5000, 200, 100, None, 100 * DEC, false, &mut audit);
    // With a placement fee and a clearing reserve.
    let mut m = Market::new(100.0, 5000, 200).with_order_fee(10_000).with_clear_reward(50_000, 1_000_000);
    let t = m.add_agent(usdc(100.0));
    for _ in 0..5 {
        m.place(t, side::YES, true, DEC, 1).unwrap();
        m.place(t, side::NO, true, 3 * DEC, 3 * DEC).unwrap();
        m.clear(KEEPER);
    }
    m.settle(predicant::state::outcome::INVALID);
    audit.take(&m);
    assert!(audit.batches > 200);
    assert!(audit.violations.is_empty(), "{:#?}", audit.violations);
}

/// A batch's 33rd order is refused, and 32 never-fillable orders are all left
/// out, refunded in full and charged no trading fee.
#[test]
fn spam_orders_are_excluded_free_of_trading_fee() {
    let mut m = Market::new(1000.0, 5000, 200);
    let a = m.add_agent(usdc(10.0));
    for _ in 0..32 {
        m.place(a, side::YES, true, DEC, 1).unwrap();
    }
    assert!(m.place(a, side::YES, true, DEC, 1).is_err());
    let r = m.clear(KEEPER);
    assert_eq!(r.clearing.excluded, 32);
    assert_eq!(r.clearing.fees_total, 0);
    assert_eq!(m.accounts[a].cash, usdc(10.0) as i128);
    assert!(m.violations.is_empty(), "{:?}", m.violations);
}

/// Inside one batch everyone on a side pays the same price per share: joining
/// a victim's batch earlier or later gives no better price (no in-batch front-running).
#[test]
fn same_batch_same_price() {
    let mut rng = Rng::new(3);
    for _ in 0..200 {
        let mut m = Market::new(100.0 + rng.f64() * 1000.0, 1000 + rng.range(0, 8000) as u16, [0, 200, 700][rng.range(0, 2) as usize]);
        let x = m.add_agent(usdc(1e6));
        let y = m.add_agent(usdc(1e6));
        let (sx, sy) = (DEC * rng.range(1, 300), DEC * rng.range(1, 300));
        m.place(x, side::YES, true, sx, 2 * sx).unwrap();
        m.place(y, side::YES, true, sy, 2 * sy).unwrap();
        let r = m.clear(KEEPER);
        // amounts are ceil(shares × p): per-share prices agree to within one base unit per share
        assert!((r.per_share(0) - r.per_share(1)).abs() <= 1.0 / sx.min(sy) as f64 + 1e-9);
    }
}

/// Shuffling the orders of a batch must not change the prices or who fills.
#[test]
fn clearing_is_permutation_invariant() {
    let mut rng = Rng::new(11);
    let mut failures = Vec::new();
    for _ in 0..1500 {
        let n = rng.range(2, 8) as usize;
        let c = props::random_case(&mut rng, n);
        if let Some(e) = props::permutation_check(Impl::Current, &c, &mut rng, 4) {
            failures.push(format!("{e}\n{}", c.describe()));
        }
    }
    assert!(failures.is_empty(), "{} of 1500 batches depend on order arrival; first:\n{}", failures.len(), failures[0]);
}

/// Ties: identical orders must be treated identically (all in or all out).
#[test]
fn tied_orders_are_treated_alike() {
    let mut rng = Rng::new(5);
    let mut failures = Vec::new();
    for _ in 0..800 {
        if let Some(c) = props::tie_check(Impl::Current, &mut rng) {
            failures.push(c.describe());
        }
    }
    assert!(failures.is_empty(), "{} of 800 batches split identical orders; first:\n{}", failures.len(), failures[0]);
}

fn brute(imp: Impl, cases: usize) -> (Vec<String>, Vec<String>, usize) {
    let mut rng = Rng::new(17);
    let (mut invalid, mut not_minimal, mut fewer) = (Vec::new(), Vec::new(), 0usize);
    for _ in 0..cases {
        let n = rng.range(1, 6) as usize;
        let c = props::random_case(&mut rng, n);
        match props::brute_force(imp, &c) {
            None => {}
            Some(Mismatch::Invalid { mask }) => invalid.push(format!("mask {mask:#b}\n{}", c.describe())),
            Some(Mismatch::NotMinimalSubset { found, better }) => not_minimal.push(format!("found {found:#b}, valid subset {better:#b}\n{}", c.describe())),
            Some(Mismatch::FewerExist { .. }) => fewer += 1,
        }
    }
    eprintln!("brute force ({imp:?}): {cases} batches, {} invalid, {} not minimal, {fewer} with a smaller non-subset mask", invalid.len(), not_minimal.len());
    (invalid, not_minimal, fewer)
}

/// Brute force over every exclusion mask for batches of up to 6 orders:
/// whatever find_mask returns, `clear` must accept (every kept limit met, only
/// the strictest orders of a group left out).
#[test]
fn find_mask_result_is_always_valid() {
    let (invalid, _, _) = brute(Impl::Current, 3000);
    assert!(invalid.is_empty(), "find_mask returned a mask clear() rejects:\n{}", invalid[0]);
}

/// The stated rule ("leave out the fewest strictest-limit orders"): no order
/// find_mask leaves out could be put back with every limit still met.
/// FAILS on the current find_mask (about 4% of these batches; see REPORT.md
/// section 7): once a group is trimmed its orders never come back, even when a
/// later trim of another group makes room for them.
#[test]
fn find_mask_leaves_out_no_order_that_could_fill() {
    let (_, not_minimal, _) = brute(Impl::Current, 3000);
    assert!(not_minimal.is_empty(), "{} batches leave out an order that could fill; first:\n{}", not_minimal.len(), not_minimal[0]);
}

/// The candidate fix (find_mask, then put back left-out tiers singly or in
/// cross-group pairs while every limit stays met) removes almost all of them.
#[test]
fn readmission_pass_is_valid_and_nearly_minimal() {
    let (invalid, not_minimal, _) = brute(Impl::Readmit, 3000);
    assert!(invalid.is_empty());
    assert!(not_minimal.len() <= 3, "{} not minimal; first:\n{}", not_minimal.len(), not_minimal[0]);
}

/// Free displacement: a victim buys 10 YES (b = 1,000, 50/50, 200 bps, 1%
/// slippage). An attacker adds a 41-share NO sell asking 1.0 per share, which
/// can never fill. It raises the batch's YES price past the victim's limit; the
/// YES-buy group is trimmed first (victim out), then the NO-sell group (attacker
/// out). Both are refunded; the attacker pays no trading fee.
fn doomed_case() -> props::Case {
    let m = Market::new(1000.0, 5000, 200);
    let (_, _, limit) = m.quote(side::YES, true, 10 * DEC, Some(100)).unwrap();
    props::Case {
        state: m.st,
        orders: vec![props::order(side::YES, true, 10 * DEC, limit), props::order(side::NO, false, 41 * DEC, 41 * DEC)],
        fee: 200,
    }
}

#[test]
fn a_doomed_order_cannot_displace_a_victim() {
    let c = doomed_case();
    let m = props::find(Impl::Current, &c.state, &c.orders, c.fee).mask;
    assert_eq!(m & 1, 0, "victim left out by an order that never fills\n{}", c.describe());
}

#[test]
fn readmission_stops_doomed_order_displacement() {
    let c = doomed_case();
    // the victim alone fills
    assert!(clearing::clear(&c.state, &c.orders[..1], 0, c.fee).is_ok());
    let cur = props::find(Impl::Current, &c.state, &c.orders, c.fee).mask;
    let fix = props::find(Impl::Readmit, &c.state, &c.orders, c.fee).mask;
    eprintln!("doomed case: current mask {cur:#b}, with readmission {fix:#b}\n{}", c.describe());
    assert_eq!(fix, 0b10, "with readmission only the doomed order is left out");
}

/// One YES plus one NO must never sell for more than 1 (or buy for less than 1)
/// in the same batch, beyond the 1e-12 price grid's rounding.
#[test]
fn complete_sets_cannot_be_extracted() {
    for fee in [0u16, 200, 700] {
        let c = props::codex_set_case(fee);
        let profit = props::set_sale_profit(Impl::Current, &c);
        assert!(profit <= 0, "fee {fee}: selling 1,000 minted sets into a 1,000-share YES buy at b=100 profits {profit} base units\n{}", c.describe());
    }
    let mut rng = Rng::new(23);
    let mut failures = Vec::new();
    for _ in 0..1500 {
        let n = rng.range(2, 8) as usize;
        let c = props::random_case(&mut rng, n);
        if let Some(e) = props::set_price_check(Impl::Current, &c, 2) {
            failures.push(format!("{e}\n{}", c.describe()));
        }
    }
    assert!(failures.is_empty(), "{} of 1500 batches misprice a complete set; first:\n{}", failures.len(), failures[0]);
}
