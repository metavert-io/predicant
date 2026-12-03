//! Property tests (proptest) for the program's LMSR math (`predicant::lmsr`) across every parameter
//! create_market accepts: b in [1,000, MAX_B], opening prices 1%..99%, and
//! share quantities far beyond what a market can reach.
//!
//! `PROPTEST_CASES` raises the number of cases (default 256 each).

use predicant::lmsr::{self, State, MAX_B};
use proptest::prelude::*;

const ONE: i128 = 1 << 64;

/// b spread over its whole range: small, typical and huge markets.
fn b_any() -> impl Strategy<Value = u64> {
    prop_oneof![1_000u64..1_000_000, 1_000_000u64..10_000_000_000, 10_000_000_000u64..=MAX_B]
}

/// A reachable state: the opening offsets for `bps`, then any number of
/// outstanding YES and NO shares (each up to 2^50 base units, ~10^9 whole
/// shares at 6 decimals).
fn state_any() -> impl Strategy<Value = State> {
    (b_any(), 100u16..=9900, 0i128..(1 << 50), 0i128..(1 << 50)).prop_map(|(b, bps, x, y)| {
        let (qy, qn, _) = lmsr::opening(b, bps);
        State { q_yes: qy + x, q_no: qn + y, b }
    })
}

fn mirror(s: &State) -> State {
    State { q_yes: s.q_no, q_no: s.q_yes, b: s.b }
}

proptest! {
    /// The YES price is a probability, and YES and NO prices sum to 1 (NO's
    /// price is the mirror state's YES price) to within 2 units of 2^-64.
    #[test]
    fn prices_are_probabilities_summing_to_one(s in state_any()) {
        let p = lmsr::price_yes_q64(&s) as i128;
        let q = lmsr::price_yes_q64(&mirror(&s)) as i128;
        prop_assert!((0..=ONE).contains(&p));
        prop_assert!((p + q - ONE).abs() <= 2, "p {} + q {} != 1", p, q);
    }

    /// Buying YES never lowers the YES price or the cost; buying NO never raises the YES price.
    #[test]
    fn monotonic_in_quantity(s in state_any(), d in 1i128..(1 << 40)) {
        let up = s.shifted(d, 0);
        prop_assert!(lmsr::price_yes_q64(&up) >= lmsr::price_yes_q64(&s));
        prop_assert!(lmsr::cost_q64(&up) >= lmsr::cost_q64(&s));
        let down = s.shifted(0, d);
        prop_assert!(lmsr::price_yes_q64(&down) <= lmsr::price_yes_q64(&s));
        prop_assert!(lmsr::cost_q64(&down) >= lmsr::cost_q64(&s));
    }

    /// Adding k YES and k NO shares (k complete sets) costs exactly k: the
    /// identity the single batch price relies on. Exact in Q64.64.
    #[test]
    fn complete_sets_cost_exactly_their_count(s in state_any(), k in -(1i128 << 40)..(1 << 40)) {
        prop_assert_eq!(lmsr::cost_q64(&s.shifted(k, k)), lmsr::cost_q64(&s) + (k << 64));
    }

    /// C(q) sits between max(qY, qN) and max(qY, qN) + b·ln 2.
    #[test]
    fn cost_is_bounded_by_the_larger_side(s in state_any()) {
        let c = lmsr::cost_q64(&s);
        let hi = s.q_yes.max(s.q_no) << 64;
        let ln2_b = (std::f64::consts::LN_2 * s.b as f64 * ONE as f64) as i128;
        prop_assert!(c >= hi, "C {} < max {}", c, hi);
        // f64 holds ~53 bits; allow its relative error on the b·ln2 part.
        prop_assert!(c <= hi + ln2_b + (ln2_b >> 40) + 4, "C {} > max + b ln2", c);
    }

    /// Path independence: a batch that moves YES by dy and NO by dn costs the
    /// same in one step as in two, and the batch price times the net move plus
    /// the NO leg reproduces that cost (to fixed-point rounding).
    #[test]
    fn batch_cost_is_path_independent(s in state_any(), dy in -(1i128 << 36)..(1 << 36), dn in -(1i128 << 36)..(1 << 36)) {
        let end = s.shifted(dy, dn);
        let direct = lmsr::cost_q64(&end) - lmsr::cost_q64(&s);
        let mid = s.shifted(dy, 0);
        let two_step = (lmsr::cost_q64(&mid) - lmsr::cost_q64(&s)) + (lmsr::cost_q64(&end) - lmsr::cost_q64(&mid));
        prop_assert_eq!(direct, two_step);
        // Through the net price: dn sets plus a YES-only move of dy - dn.
        let p = lmsr::net_price_yes(&s, dy - dn);
        let via_price = (dy - dn) as f64 * p.to_num::<f64>() + dn as f64;
        let want = direct as f64 / ONE as f64;
        prop_assert!((via_price - want).abs() <= 1e-6 * want.abs().max(1.0) + 1e-3, "{} vs {}", via_price, want);
    }

    /// The batch price is an average along the move, so it lies between the
    /// marginal prices before and after it (and inside [0, 1]).
    #[test]
    fn batch_price_lies_between_the_marginal_prices(s in state_any(), d in -(1i128 << 40)..(1 << 40)) {
        let p = lmsr::net_price_yes(&s, d).to_num::<f64>();
        let a = lmsr::price_yes(&s).to_num::<f64>();
        let b = lmsr::price_yes(&s.shifted(d, 0)).to_num::<f64>();
        let (lo, hi) = if a < b { (a, b) } else { (b, a) };
        prop_assert!((0.0..=1.0).contains(&p));
        prop_assert!(p >= lo - 1e-9 && p <= hi + 1e-9, "{} not in [{}, {}]", p, lo, hi);
    }

    /// Opening at any allowed price: the market shows that price, and the
    /// subsidy covers the worst case b·ln(1 / min(p, 1 − p)) with at most a few
    /// units to spare.
    #[test]
    fn opening_price_and_subsidy(b in b_any(), bps in 100u16..=9900) {
        let (qy, qn, sub) = lmsr::opening(b, bps);
        let p = lmsr::price_yes(&State { q_yes: qy, q_no: qn, b }).to_num::<f64>();
        let want = bps as f64 / 10_000.0;
        // The offsets are whole base units, so the price can be off by up to
        // p(1 − p)/b (about 1e-5 at the smallest b); the subsidy still covers
        // the real offsets (subsidy_plus_payments_cover_every_outcome).
        let tol = want * (1.0 - want) / b as f64 + 1e-9;
        prop_assert!((p - want).abs() <= tol, "opened at {} not {}", p, want);
        let worst = b as f64 * (1.0 / want.min(1.0 - want)).ln();
        let slack = worst * 1e-12 + 1.0;
        prop_assert!(sub as f64 >= worst - slack, "subsidy {} < worst {}", sub, worst);
        prop_assert!((sub as f64) < worst + 4.0 + slack, "subsidy {} far above worst {}", sub, worst);
    }

    /// Bounded loss: from the opening state, whatever shares are outstanding,
    /// the subsidy plus what traders paid the curve covers the larger side
    /// (every winning share pays 1). Exact Q64.64 arithmetic, no tolerance.
    #[test]
    fn subsidy_plus_payments_cover_every_outcome(b in b_any(), bps in 100u16..=9900, x in 0i128..(1 << 50), y in 0i128..(1 << 50)) {
        let (qy, qn, sub) = lmsr::opening(b, bps);
        let s0 = State { q_yes: qy, q_no: qn, b };
        let paid = lmsr::cost_q64(&s0.shifted(x, y)) - lmsr::cost_q64(&s0);
        let vault = ((sub as i128) << 64) + paid;
        prop_assert!(vault >= x.max(y) << 64, "vault {} < liability {} (b {}, bps {})", vault >> 64, x.max(y), b, bps);
    }

    /// The fast Q64.64 core agrees with f64 to 1e-12 wherever f64 is accurate.
    #[test]
    fn price_matches_the_logistic(b in b_any(), r in -40.0f64..40.0) {
        let d = (r * b as f64) as i128;
        let p = lmsr::price_yes_q64(&State { q_yes: d, q_no: 0, b }) as f64 / ONE as f64;
        let want = 1.0 / (1.0 + (-(d as f64) / b as f64).exp());
        prop_assert!((p - want).abs() < 1e-12, "{} vs {}", p, want);
    }
}
