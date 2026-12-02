//! Property checks on the clearing code: brute force over every exclusion mask
//! for small batches, permutation invariance, tie handling and complete-set
//! consistency. Each check can run against the program's current code, the
//! code at the branch head before the single-price change (`Legacy`), or the
//! current code plus a re-admission pass (`Readmit`, a candidate fix).

use crate::rng::Rng;
use crate::{clearing, legacy_clearing, lmsr, order_state, side, Order, DEC};
use anchor_lang::prelude::Pubkey;

pub fn order(sd: u8, is_buy: bool, shares: u64, limit: u64) -> Order {
    Order { owner: Pubkey::default(), side: sd, is_buy, shares, limit, state: 0, amount: 0, fee: 0 }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Impl {
    /// `predicant::clearing` as it is in the working tree.
    Current,
    /// The branch-head clearing (Shapley split, first-violator-by-index).
    Legacy,
    /// Current `find_mask`, then put back any left-out order (loosest first in
    /// its group) whose return keeps every limit met, until nothing changes.
    Readmit,
}

/// The parts of a clearing the checks look at.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Out {
    pub mask: u32,
    /// (state, amount, fee) per order
    pub fills: Vec<(u8, u64, u64)>,
    /// YES / NO price per share on the 1e-12 grid
    pub py: u128,
    pub pn: u128,
}

fn e12(num: u128, den: u128) -> u128 {
    if den == 0 { 0 } else { num * clearing::E12 / den }
}

pub fn find(imp: Impl, st: &lmsr::State, orders: &[Order], fee: u16) -> Out {
    match imp {
        Impl::Current => {
            let (mask, c) = clearing::find_mask(st, orders, fee);
            Out { mask, fills: c.fills.iter().map(|f| (f.state, f.amount, f.fee)).collect(), py: e12(c.price_yes.num, c.price_yes.den), pn: e12(c.price_no.num, c.price_no.den) }
        }
        Impl::Legacy => {
            let (mask, c) = legacy_clearing::find_mask(st, orders, fee);
            Out { mask, fills: c.fills.iter().map(|f| (f.state, f.amount, f.fee)).collect(), py: e12(c.price_yes.num, c.price_yes.den), pn: e12(c.price_no.num, c.price_no.den) }
        }
        Impl::Readmit => {
            let (mask, _) = clearing::find_mask(st, orders, fee);
            let mask = readmit(st, orders, fee, mask);
            let c = clearing::clear(st, orders, mask, fee).expect("readmit keeps a valid mask");
            Out { mask, fills: c.fills.iter().map(|f| (f.state, f.amount, f.fee)).collect(), py: e12(c.price_yes.num, c.price_yes.den), pn: e12(c.price_no.num, c.price_no.den) }
        }
    }
}

pub fn valid(imp: Impl, st: &lmsr::State, orders: &[Order], fee: u16, mask: u32) -> bool {
    match imp {
        Impl::Legacy => legacy_clearing::clear(st, orders, mask, fee).is_ok(),
        _ => clearing::clear(st, orders, mask, fee).is_ok(),
    }
}

/// Per-share limit of `a` is stricter than `b`'s (same rule as the program).
fn stricter(a: &Order, b: &Order) -> bool {
    let lhs = a.limit as u128 * b.shares as u128;
    let rhs = b.limit as u128 * a.shares as u128;
    if a.is_buy { lhs < rhs } else { lhs > rhs }
}

/// Re-admission pass: for each group, try to put back its loosest left-out
/// orders (all orders tied at that limit together). Keep any return that leaves
/// every limit met. Repeat until nothing changes.
pub fn readmit(st: &lmsr::State, orders: &[Order], fee: u16, mut mask: u32) -> u32 {
    let groups = [(side::YES, true), (side::YES, false), (side::NO, true), (side::NO, false)];
    loop {
        // The loosest left-out tier of each group (orders tied at that limit together).
        let tiers: Vec<u32> = groups
            .iter()
            .filter_map(|&(sd, buy)| {
                let out: Vec<usize> = (0..orders.len()).filter(|&i| mask & (1 << i) != 0 && orders[i].side == sd && orders[i].is_buy == buy).collect();
                let &loosest = out.iter().find(|&&i| !out.iter().any(|&j| stricter(&orders[i], &orders[j])))?;
                Some(
                    out.iter()
                        .filter(|&&j| !stricter(&orders[j], &orders[loosest]) && !stricter(&orders[loosest], &orders[j]))
                        .fold(0u32, |m, &j| m | (1 << j)),
                )
            })
            .collect();
        // Try each tier alone, then pairs of tiers from different groups
        // (a buy and a sell that only fit together).
        let mut trials: Vec<u32> = tiers.clone();
        for i in 0..tiers.len() {
            for j in i + 1..tiers.len() {
                trials.push(tiers[i] | tiers[j]);
            }
        }
        let Some(t) = trials.into_iter().find(|&t| clearing::clear(st, orders, mask & !t, fee).is_ok()) else {
            return mask;
        };
        mask &= !t;
    }
}

#[derive(Clone, Debug)]
pub struct Case {
    pub state: lmsr::State,
    pub orders: Vec<Order>,
    pub fee: u16,
}

impl Case {
    pub fn describe(&self) -> String {
        let mut s = format!(
            "state q_yes={} q_no={} b={} (YES price {:.4}), fee {} bps\n",
            self.state.q_yes,
            self.state.q_no,
            self.state.b,
            lmsr::price_yes(&self.state).to_num::<f64>(),
            self.fee
        );
        for (i, o) in self.orders.iter().enumerate() {
            s += &format!(
                "  #{i}: {} {} shares={} limit={} ({:.4}/share)\n",
                if o.is_buy { "BUY " } else { "SELL" },
                if o.side == side::YES { "YES" } else { "NO " },
                o.shares,
                o.limit,
                o.limit as f64 / o.shares as f64
            );
        }
        s
    }
}

/// A random batch of `n` orders in a shallow market, with limits close to each
/// order's stand-alone quote so that groups interact.
pub fn random_case(rng: &mut Rng, n: usize) -> Case {
    let b = DEC * rng.range(20, 200);
    let skew = (rng.f64() * 4.0 - 2.0) * b as f64;
    let state = lmsr::State { q_yes: skew.max(0.0) as i128, q_no: (-skew).max(0.0) as i128, b };
    let fee = [0u16, 200, 700][rng.range(0, 2) as usize];
    let mut orders = Vec::with_capacity(n);
    for _ in 0..n {
        let sd = if rng.chance(0.5) { side::YES } else { side::NO };
        let is_buy = rng.chance(0.6);
        let shares = DEC * rng.range(1, (b / DEC / 2).max(2));
        let alone = clearing::find_mask(&state, &[order(sd, is_buy, shares, if is_buy { u64::MAX / 4 } else { 0 })], fee).1;
        let f = alone.fills[0];
        let jitter = 1.0 + (rng.f64() * 0.5 - 0.2);
        let limit = if is_buy {
            (((f.amount + f.fee) as f64) * jitter).max(1.0) as u64
        } else {
            (((f.amount.saturating_sub(f.fee)) as f64) / jitter) as u64
        };
        orders.push(order(sd, is_buy, shares, limit));
    }
    Case { state, orders, fee }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Mismatch {
    /// find_mask's result is rejected by `clear` (an unmet limit or a bad exclusion).
    Invalid { mask: u32 },
    /// Some orders find_mask leaves out could be put back with every limit still met
    /// (a valid mask that is a strict subset of find_mask's).
    NotMinimalSubset { found: u32, better: u32 },
    /// A valid mask with fewer exclusions exists (not a subset of find_mask's).
    FewerExist { found: u32, better: u32 },
}

/// Brute force: enumerate every mask that `clear` accepts and compare with `find_mask`.
pub fn brute_force(imp: Impl, c: &Case) -> Option<Mismatch> {
    let n = c.orders.len();
    assert!(n <= 12);
    let found = find(imp, &c.state, &c.orders, c.fee).mask;
    if !valid(imp, &c.state, &c.orders, c.fee, found) {
        return Some(Mismatch::Invalid { mask: found });
    }
    let mut best: Option<u32> = None;
    let mut subset: Option<u32> = None;
    for m in 0..(1u32 << n) {
        if !valid(imp, &c.state, &c.orders, c.fee, m) {
            continue;
        }
        if m != found && m & found == m && subset.is_none_or(|s| m.count_ones() < s.count_ones()) {
            subset = Some(m);
        }
        if best.is_none_or(|bm| m.count_ones() < bm.count_ones()) {
            best = Some(m);
        }
    }
    if let Some(s) = subset {
        return Some(Mismatch::NotMinimalSubset { found, better: s });
    }
    let best = best.expect("excluding everything is always valid");
    if best.count_ones() < found.count_ones() {
        return Some(Mismatch::FewerExist { found, better: best });
    }
    None
}

fn has_ties(c: &Case) -> bool {
    for i in 0..c.orders.len() {
        for j in 0..i {
            let (a, b) = (&c.orders[i], &c.orders[j]);
            if a.side == b.side && a.is_buy == b.is_buy && a.limit as u128 * b.shares as u128 == b.limit as u128 * a.shares as u128 {
                return true;
            }
        }
    }
    false
}

/// Shuffle the orders and compare prices and the fill set (mapped back to the
/// original indices). Returns a description of the first difference.
pub fn permutation_check(imp: Impl, c: &Case, rng: &mut Rng, rounds: usize) -> Option<String> {
    let o0 = find(imp, &c.state, &c.orders, c.fee);
    let ties = has_ties(c);
    for _ in 0..rounds {
        let mut perm: Vec<usize> = (0..c.orders.len()).collect();
        rng.shuffle(&mut perm);
        let shuffled: Vec<Order> = perm.iter().map(|&i| c.orders[i].clone()).collect();
        let o1 = find(imp, &c.state, &shuffled, c.fee);
        let mut back = 0u32;
        for (k, &i) in perm.iter().enumerate() {
            if o1.mask & (1u32 << k) != 0 {
                back |= 1u32 << i;
            }
        }
        if back != o0.mask && !ties {
            return Some(format!("fill set differs: original mask {:#b}, permuted {back:#b} (perm {perm:?})", o0.mask));
        }
        if (o1.py, o1.pn) != (o0.py, o0.pn) && (back == o0.mask || ties) {
            return Some(format!("prices differ: {}/{} vs {}/{} (perm {perm:?})", o0.py, o0.pn, o1.py, o1.pn));
        }
    }
    None
}

/// A batch with a duplicated order inserted at a random place: the two copies
/// must be treated alike. Returns the case if they are not.
pub fn tie_check(imp: Impl, rng: &mut Rng) -> Option<Case> {
    let n = rng.range(2, 5) as usize;
    let mut c = random_case(rng, n);
    let dup = c.orders[0].clone();
    let at = rng.range(1, c.orders.len() as u64) as usize;
    c.orders.insert(at, dup);
    let m = find(imp, &c.state, &c.orders, c.fee).mask;
    if (m & 1 != 0) != (m & (1 << at) != 0) { Some(c) } else { None }
}

/// Complete-set consistency of one clearing: if a YES sell and a NO sell both
/// fill, one share of each must not pay out more than 1 (else minting a set and
/// selling both sides is free money); if a YES buy and a NO buy both fill, one
/// of each must not cost less than 1 (else buying both and redeeming is). The
/// prices are on a 1e-12 grid, so up to `tol` grid units of rounding are allowed.
pub fn set_price_check(imp: Impl, c: &Case, tol: u128) -> Option<String> {
    let o = find(imp, &c.state, &c.orders, c.fee);
    let filled = |sd: u8, buy: bool| c.orders.iter().enumerate().any(|(i, x)| o.mask & (1u32 << i) == 0 && x.side == sd && x.is_buy == buy);
    let sum = o.py + o.pn;
    if filled(side::YES, false) && filled(side::NO, false) && sum > clearing::E12 + tol {
        return Some(format!("sellers of both sides paid {:.12} + {:.12} = {:.12} per set", o.py as f64 / 1e12, o.pn as f64 / 1e12, sum as f64 / 1e12));
    }
    if filled(side::YES, true) && filled(side::NO, true) && sum + tol < clearing::E12 {
        return Some(format!("buyers of both sides paid {:.12} + {:.12} = {:.12} per set", o.py as f64 / 1e12, o.pn as f64 / 1e12, sum as f64 / 1e12));
    }
    None
}

/// The Codex reproduction: b = 100, 50/50, a 1,000-share YES buy, and an
/// attacker selling 1,000 YES + 1,000 NO (from minted sets) into it.
pub fn codex_set_case(fee: u16) -> Case {
    set_case(100, 1_000, 1_000, fee)
}

/// b, a YES buy of `v` shares (open limit), and `a` YES + `a` NO sold from minted sets.
pub fn set_case(b: u64, v: u64, a: u64, fee: u16) -> Case {
    Case {
        state: lmsr::State { q_yes: 0, q_no: 0, b: b * DEC },
        orders: vec![order(side::YES, true, v * DEC, 2 * v * DEC), order(side::YES, false, a * DEC, 0), order(side::NO, false, a * DEC, 0)],
        fee,
    }
}

/// Attacker's profit in collateral from selling `a` YES and `a` NO (one minted
/// set each, cost `a`) in the batch: sell proceeds after fees minus `a`.
/// Orders 1 and 2 of the case must be the attacker's.
pub fn set_sale_profit(imp: Impl, c: &Case) -> i128 {
    let o = find(imp, &c.state, &c.orders, c.fee);
    let mut got = 0i128;
    for i in [1usize, 2] {
        let (st, amount, fee) = o.fills[i];
        if st != order_state::FILLED {
            return 0; // left out: the attacker gets the tokens back and redeems the sets
        }
        got += amount as i128 - fee as i128;
    }
    got - c.orders[1].shares as i128
}

/// Remove orders one at a time while `still_fails` keeps failing.
pub fn shrink(c: &Case, still_fails: impl Fn(&Case) -> bool) -> Case {
    let mut cur = c.clone();
    loop {
        let mut progressed = false;
        for i in 0..cur.orders.len() {
            if cur.orders.len() <= 1 {
                break;
            }
            let mut t = cur.clone();
            t.orders.remove(i);
            if still_fails(&t) {
                cur = t;
                progressed = true;
                break;
            }
        }
        if !progressed {
            return cur;
        }
    }
}
