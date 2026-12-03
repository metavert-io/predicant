//! Logarithmic market scoring rule (Hanson, 2002) in deterministic fixed point,
//! and the single batch price Predicant's fair batches clear at
//! (`net_price_yes`).
//!
//! Cost function for a binary market with liquidity parameter `b`:
//!
//!   C(qY, qN) = b · ln(e^(qY/b) + e^(qN/b))
//!             = max(qY, qN) + b · ln(1 + e^(-|qY - qN| / b))      (stable form)
//!
//! Buying Δ shares moves the state from q to q + Δ and costs C(q + Δ) − C(q).
//! The cost depends only on the start and end states, not on the path, so a
//! batch's cost doesn't depend on the order of its trades.
//!
//! Rounding: fixed-point steps here truncate, so a computed price can sit a
//! few units of 2^-48 below the exact one. The caller rounds the per-share
//! price up for net buyers and down for net sellers on a 1e-12 grid, the
//! subsidy carries a 2-unit margin, and every clear re-checks solvency against
//! real token supplies, so the market never pays out more than it holds.
//!
//! `split` (the earlier two-group Shapley split) is no longer used on-chain;
//! the simulator and test-vector tools keep it for comparison.

use fixed::types::I80F48;

pub type Fx = I80F48;

const LN2: Fx = Fx::LN_2;

/// e^(-x) for x >= 0. Returns 0 for x > 40 (e^-40 ≈ 4e-18, below resolution).
pub fn exp_neg(x: Fx) -> Fx {
    debug_assert!(x >= Fx::ZERO);
    if x > Fx::from_num(40) {
        return Fx::ZERO;
    }
    // x = k·ln2 + r with r in [0, ln2)
    let k = (x / LN2).floor();
    let r = x - k * LN2;
    // Taylor series of e^(-r); r < 0.7 so 20 terms is far beyond resolution.
    let mut term = Fx::ONE;
    let mut sum = Fx::ONE;
    for n in 1..=20i32 {
        term = -term * r / Fx::from_num(n);
        sum += term;
        if term.abs() == Fx::ZERO {
            break;
        }
    }
    let shift: u32 = k.to_num::<i64>() as u32;
    if shift >= 79 {
        return Fx::ZERO;
    }
    sum >> shift
}

/// ln(1 + y) for y in [0, 1], via 2·atanh(y / (2 + y)).
pub fn ln1p(y: Fx) -> Fx {
    debug_assert!(y >= Fx::ZERO && y <= Fx::ONE);
    let z = y / (Fx::from_num(2) + y);
    let z2 = z * z;
    let mut power = z;
    let mut sum = Fx::ZERO;
    let mut n = 1i32;
    while n < 60 {
        let term = power / Fx::from_num(n);
        if term == Fx::ZERO {
            break;
        }
        sum += term;
        power *= z2;
        n += 2;
    }
    sum * Fx::from_num(2)
}

/// Natural log of x > 0.
pub fn ln(x: Fx) -> Fx {
    assert!(x > Fx::ZERO);
    // Bring x into [1, 2): x = m · 2^k
    let mut m = x;
    let mut k: i32 = 0;
    while m >= Fx::from_num(2) {
        m >>= 1;
        k += 1;
    }
    while m < Fx::ONE {
        m <<= 1;
        k -= 1;
    }
    Fx::from_num(k) * LN2 + ln1p(m - Fx::ONE)
}

/// Market state in share units (collateral base units). `q_*` include the
/// virtual offset that sets the opening price.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct State {
    pub q_yes: i128,
    pub q_no: i128,
    pub b: u64,
}

impl State {
    pub fn shifted(&self, d_yes: i128, d_no: i128) -> State {
        State { q_yes: self.q_yes + d_yes, q_no: self.q_no + d_no, b: self.b }
    }
}

// ---------------------------------------------------------------- fast Q64.64 core
//
// The hot path (every batch clears with several cost evaluations) runs in
// plain unsigned 64.64 fixed point: series coefficients are precomputed, so
// each evaluation needs only two 128-bit divisions. The `fixed` versions above
// remain for one-off work (opening prices) and as a reference in tests.

const ONE_Q64: u128 = 1u128 << 64;
/// 2^64 / n!
const INV_FACT: [u128; 19] = [18446744073709551616, 18446744073709551616, 9223372036854775808, 3074457345618258602, 768614336404564650, 153722867280912930, 25620477880152155, 3660068268593165, 457508533574145, 50834281508238, 5083428150823, 462129831893, 38510819324, 2962370717, 211597908, 14106527, 881657, 51862, 2881];
/// 2^64 / (2k + 1)
const INV_ODD: [u128; 22] = [18446744073709551616, 6148914691236517205, 3689348814741910323, 2635249153387078802, 2049638230412172401, 1676976733973595601, 1418980313362273201, 1229782938247303441, 1085102592571150095, 970881267037344821, 878416384462359600, 802032351030850070, 737869762948382064, 683212743470724133, 636094623231363848, 595056260442243600, 558992244657865200, 527049830677415760, 498560650640798692, 472993437787424400, 449920587163647600, 428994048225803525];
/// ln 2 in Q64.64
const LN2_Q64: u128 = 12786308645202655659;

/// e^(-x) for x >= 0 in Q64.64 (result <= 1.0).
fn exp_neg_q64(x: u128) -> u128 {
    if x >= 44 * ONE_Q64 {
        return 0;
    }
    // x = k·ln2 + r, r in [0, ln2)
    let mut r = x;
    let mut k = 0u32;
    while r >= LN2_Q64 {
        r -= LN2_Q64;
        k += 1;
    }
    // e^(-r) = Σ (-r)^n / n!, r < 0.7: 18 terms is far below one unit in 2^-64.
    let mut pos: u128 = ONE_Q64;
    let mut neg: u128 = 0;
    let mut power: u128 = ONE_Q64;
    for (n, inv) in INV_FACT.iter().enumerate().skip(1) {
        power = (power * r) >> 64;
        if power == 0 {
            break;
        }
        let term = (power * inv) >> 64;
        if n % 2 == 1 {
            neg += term;
        } else {
            pos += term;
        }
    }
    (pos - neg) >> k
}

/// ln(1 + y) for y in [0, 1] in Q64.64, via 2·atanh(y / (2 + y)).
fn ln1p_q64(y: u128) -> u128 {
    if y == 0 {
        return 0;
    }
    let z = (y << 63) / (ONE_Q64 + (y >> 1)); // y / (2 + y) <= 1/3
    let z2 = (z * z) >> 64;
    let mut power = z;
    let mut sum: u128 = 0;
    for inv in INV_ODD.iter() {
        sum += (power * inv) >> 64;
        power = (power * z2) >> 64;
        if power == 0 {
            break;
        }
    }
    sum << 1
}

/// |d| / b in Q64.64 (saturating at 44, where e^-x is below resolution).
fn ratio_q64(d: u128, b: u64) -> u128 {
    if d >= 44 * b as u128 {
        return 44 * ONE_Q64;
    }
    (d << 64) / b as u128
}

/// C(q) in base units, Q64.64, signed.
pub fn cost_q64(s: &State) -> i128 {
    let hi = s.q_yes.max(s.q_no);
    let d = (s.q_yes - s.q_no).unsigned_abs();
    let tail = ln1p_q64(exp_neg_q64(ratio_q64(d, s.b)));
    let b_part = (s.b as u128 * tail) as i128; // b · ln(1 + e^(-|d|/b)), Q64.64
    (hi << 64) + b_part
}

/// Marginal YES price in Q64.64.
pub fn price_yes_q64(s: &State) -> u128 {
    let d = s.q_yes - s.q_no;
    if d == 0 {
        return ONE_Q64 / 2;
    }
    let e = exp_neg_q64(ratio_q64(d.unsigned_abs(), s.b));
    // e / (1 + e), computed without overflow since e < 1 here
    let small = (e << 63) / ((ONE_Q64 + e) >> 1);
    if d > 0 {
        ONE_Q64 - small
    } else {
        small
    }
}

fn q64_to_fx(q: i128) -> Fx {
    Fx::from_bits(q >> 16)
}

/// C(q) in collateral base units, as fixed point.
pub fn cost(s: &State) -> Fx {
    q64_to_fx(cost_q64(s))
}

/// Marginal price of YES at state `s`, in [0, 1].
pub fn price_yes(s: &State) -> Fx {
    q64_to_fx(price_yes_q64(s) as i128)
}

/// Virtual offsets that open the market at YES price `p_bps` (100..=9900), and
/// the subsidy the creator must deposit: b · ln(1 / min(p, 1 − p)), which is the
/// most the market maker can ever lose.
pub fn opening(b: u64, p_bps: u16) -> (i128, i128, u64) {
    let p = Fx::from_num(p_bps) / Fx::from_num(10_000);
    let bf = Fx::from_num(b);
    let (q_yes, q_no) = if p_bps == 5000 {
        (0i128, 0i128)
    } else if p > Fx::from_num(0.5) {
        // e^(qY/b) / (e^(qY/b) + 1) = p  =>  qY = b · ln(p / (1 − p))
        let v = bf * ln(p / (Fx::ONE - p));
        (v.to_num::<i128>(), 0)
    } else {
        let v = bf * ln((Fx::ONE - p) / p);
        (0, v.to_num::<i128>())
    };
    let pmin = if p < Fx::ONE - p { p } else { Fx::ONE - p };
    let worst = bf * ln(Fx::ONE / pmin);
    // +2 base units of margin over the fixed-point bound
    let subsidy = worst.ceil().to_num::<u64>().saturating_add(2);
    (q_yes, q_no, subsidy)
}

/// How one batch's total cost splits between the YES group and the NO group.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Split {
    /// What the YES group pays the market (negative: the market pays them).
    pub yes: Fx,
    /// What the NO group pays the market (negative: the market pays them).
    pub no: Fx,
    /// Marginal YES price after the batch.
    pub price_yes_after: Fx,
    /// Marginal YES price at the batch midpoint (used to price a group whose net is zero).
    pub mid_price_yes: Fx,
}

/// Shapley split of a batch that moves YES by `d_yes` and NO by `d_no` shares.
pub fn split(s: &State, d_yes: i128, d_no: i128) -> Split {
    let c0 = cost_q64(s);
    let c_both = cost_q64(&s.shifted(d_yes, d_no));
    let c_yes_only = cost_q64(&s.shifted(d_yes, 0));
    let c_no_only = cost_q64(&s.shifted(0, d_no));
    let total = c_both - c0;
    // YES group's Shapley value: average of moving first and moving second.
    let yes = ((c_yes_only - c0) + (c_both - c_no_only)) / 2;
    let no = total - yes;
    Split {
        yes: q64_to_fx(yes),
        no: q64_to_fx(no),
        price_yes_after: q64_to_fx(price_yes_q64(&s.shifted(d_yes, d_no)) as i128),
        mid_price_yes: q64_to_fx(price_yes_q64(&s.shifted(d_yes / 2, d_no / 2)) as i128),
    }
}

/// The batch's single YES price: the average YES price along a move of
/// `d_net` = d_yes − d_no shares of YES (the marginal price when the batch
/// nets out). NO trades at 1 − p, so YES + NO prices always sum to 1 and
/// complete sets can't be sold into a batch at a profit. The batch's total
/// cost is still exactly C(q + d) − C(q): adding the same number of YES and NO
/// shares to an LMSR costs exactly that number of collateral units.
pub fn net_price_yes(s: &State, d_net: i128) -> Fx {
    net_price_yes_from(s, cost_q64(s), d_net)
}

/// `net_price_yes` with C(q) already computed (`base` = `cost_q64(s)`), for
/// callers that price many batches against the same state.
pub fn net_price_yes_from(s: &State, base: i128, d_net: i128) -> Fx {
    if d_net == 0 {
        return q64_to_fx(price_yes_q64(s) as i128);
    }
    let c = cost_q64(&s.shifted(d_net, 0)) - base;
    (q64_to_fx(c) / Fx::from_num(d_net)).max(Fx::ZERO).min(Fx::ONE)
}

/// Largest liquidity parameter accepted (keeps every 128-bit product in range).
pub const MAX_B: u64 = 1_000_000_000_000_000;

#[cfg(test)]
mod tests {
    use super::*;

    fn f(x: Fx) -> f64 {
        x.to_num::<f64>()
    }

    fn cost_f64(qy: f64, qn: f64, b: f64) -> f64 {
        let hi = qy.max(qn);
        hi + b * (1.0 + (-(qy - qn).abs() / b).exp()).ln()
    }

    #[test]
    fn exp_and_logs_match_f64() {
        for i in 0..400 {
            let x = i as f64 * 0.1;
            let got = f(exp_neg(Fx::from_num(x)));
            assert!((got - (-x).exp()).abs() < 1e-12, "exp_neg({x}) = {got}");
        }
        for i in 0..=100 {
            let y = i as f64 / 100.0;
            let got = f(ln1p(Fx::from_num(y)));
            assert!((got - (1.0 + y).ln()).abs() < 1e-12, "ln1p({y}) = {got}");
        }
        for x in [0.01f64, 0.5, 1.0, 1.5, 2.0, 7.3, 99.0, 12345.0] {
            let got = f(ln(Fx::from_num(x)));
            assert!((got - x.ln()).abs() < 1e-11, "ln({x}) = {got}");
        }
    }

    #[test]
    fn q64_core_matches_f64() {
        let one = (1u128 << 64) as f64;
        for i in 0..440 {
            let x = i as f64 * 0.1;
            let got = exp_neg_q64((x * one) as u128) as f64 / one;
            assert!((got - (-x).exp()).abs() < 1e-15, "exp_neg_q64({x}) = {got}");
        }
        for i in 0..=100 {
            let y = i as f64 / 100.0;
            let got = ln1p_q64((y * one) as u128) as f64 / one;
            assert!((got - (1.0 + y).ln()).abs() < 1e-15, "ln1p_q64({y}) = {got}");
        }
        for d in [-5_000_000_000i128, -1, 0, 1, 777_777, 90_000_000_000] {
            let st = State { q_yes: d, q_no: 0, b: 1_000_000_000 };
            let p = price_yes_q64(&st) as f64 / one;
            let want = 1.0 / (1.0 + (-(d as f64) / 1e9).exp());
            assert!((p - want).abs() < 1e-12, "price at d={d}: {p} vs {want}");
        }
    }

    #[test]
    fn cost_matches_f64() {
        let b = 1_000_000_000u64;
        for (qy, qn) in [(0i128, 0i128), (5_000_000_000, 0), (0, 3_000_000_000), (-2_000_000_000, 7_000_000_000), (90_000_000_000, 0)] {
            let s = State { q_yes: qy, q_no: qn, b };
            let got = f(cost(&s));
            let want = cost_f64(qy as f64, qn as f64, b as f64);
            assert!((got - want).abs() < 1e-3, "C({qy},{qn}) = {got}, want {want}");
        }
    }

    #[test]
    fn opening_price_and_subsidy() {
        let b = 100_000_000u64;
        for bps in [100u16, 2500, 5000, 7300, 9900] {
            let (qy, qn, sub) = opening(b, bps);
            let p = f(price_yes(&State { q_yes: qy, q_no: qn, b }));
            assert!((p - bps as f64 / 10_000.0).abs() < 1e-6, "bps {bps}: price {p}");
            let pm = (bps as f64 / 10_000.0).min(1.0 - bps as f64 / 10_000.0);
            let worst = b as f64 * (1.0 / pm).ln();
            assert!(sub as f64 >= worst && (sub as f64) < worst + 4.0, "subsidy {sub} vs {worst}");
        }
    }

    #[test]
    fn split_adds_up_and_is_symmetric() {
        let s = State { q_yes: 0, q_no: 0, b: 50_000_000 };
        let sp = split(&s, 20_000_000, 20_000_000);
        // Equal buys of YES and NO from 50/50: each pays the same, total = cost of 20M complete sets = 20M
        assert!((f(sp.yes) - f(sp.no)).abs() < 1e-6);
        assert!((f(sp.yes + sp.no) - 20_000_000.0).abs() < 1e-3);
        let sp2 = split(&s, 30_000_000, -10_000_000);
        let total = f(cost(&s.shifted(30_000_000, -10_000_000)) - cost(&s));
        assert!((f(sp2.yes + sp2.no) - total).abs() < 1e-6);
        assert!(f(sp2.no) < 0.0, "a NO sell is paid by the market");
    }

    #[test]
    fn bounded_loss_holds() {
        // Whatever traders do, collateral in the vault covers every outcome.
        let b = 10_000_000u64;
        let (qy0, qn0, subsidy) = opening(b, 6400);
        let s0 = State { q_yes: qy0, q_no: qn0, b };
        for (dy, dn) in [(1_000_000_000i128, 0i128), (0, 1_000_000_000), (3_000_000, 9_000_000), (77_000_000, 76_000_000)] {
            let paid = f(cost(&s0.shifted(dy, dn)) - cost(&s0)).ceil();
            let vault = subsidy as f64 + paid;
            let liability = dy.max(dn) as f64;
            assert!(vault + 1.0 >= liability, "vault {vault} < liability {liability}");
        }
    }
}
