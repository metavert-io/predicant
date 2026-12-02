//! Pure batch-clearing logic, shared by the on-chain program and every client
//! (keepers use it to choose which orders to leave out; APIs use it to quote).

use crate::lmsr::{self, Fx};
use crate::state::{order_state, side, Order};

pub const E12: u128 = 1_000_000_000_000;

/// A group's price as a rational: the amount for `s` shares is s·num/den.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GroupPrice {
    pub num: u128,
    pub den: u128,
}

impl GroupPrice {
    pub fn from_fx(p: Fx) -> GroupPrice {
        let clamped = p.max(Fx::ZERO).min(Fx::ONE);
        let num = (clamped * Fx::from_num(E12 as u64)).ceil().to_num::<u128>();
        GroupPrice { num, den: E12 }
    }
    pub fn e12(&self) -> u64 {
        if self.den == 0 {
            return 0;
        }
        let v = (self.num.saturating_mul(E12)).div_ceil(self.den);
        v.min(u64::MAX as u128) as u64
    }
}

/// Price per share for a group that moved `net` shares and pays `cost`
/// (signed), on a 1e-12 grid. It is rounded in the market's favour: up when
/// the group buys on net (buyers pay at least the LMSR cost), down when it
/// sells on net (the market pays out at most the LMSR cost). Buyers in the
/// group then pay ceil(shares·p) and sellers receive floor(shares·p), so the
/// market always collects at least what the curve charges.
pub fn group_price(net: i128, cost: Fx, mid_price: Fx) -> GroupPrice {
    if net == 0 {
        return GroupPrice::from_fx(mid_price);
    }
    let p = (cost / Fx::from_num(net)).max(Fx::ZERO).min(Fx::ONE);
    let scaled = p * Fx::from_num(E12 as u64);
    let num = if net > 0 { scaled.ceil() } else { scaled.floor() };
    GroupPrice { num: num.to_num::<u128>(), den: E12 }
}

/// A side's per-share price on the 1e-12 grid, rounded in the market's
/// favour: up when the side buys on net, down when it sells on net.
pub fn side_price(net: i128, p: Fx) -> GroupPrice {
    let scaled = p.max(Fx::ZERO).min(Fx::ONE) * Fx::from_num(E12 as u64);
    let num = if net < 0 { scaled.floor() } else { scaled.ceil() };
    GroupPrice { num: num.to_num::<u128>(), den: E12 }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClearError {
    /// The order at this index does not meet its limit at the clearing price.
    LimitNotMet(usize),
    /// A left-out order had a looser limit than an included one in its group.
    BadExclusion(usize),
    Overflow,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Fill {
    pub state: u8,
    pub amount: u64,
    pub fee: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Clearing {
    pub fills: Vec<Fill>,
    pub d_yes: i128,
    pub d_no: i128,
    pub price_yes: GroupPrice,
    pub price_no: GroupPrice,
    pub buys_total: u128,
    pub sells_total: u128,
    pub fees_total: u128,
    pub minted_yes: u64,
    pub minted_no: u64,
    pub burned_yes: u64,
    pub burned_no: u64,
    pub filled: u8,
    pub excluded: u8,
    pub yes_traded: bool,
    pub no_traded: bool,
}

fn mul_div_ceil(a: u128, b: u128, c: u128) -> Result<u128, ClearError> {
    if c == 0 {
        return Err(ClearError::Overflow);
    }
    Ok(a.checked_mul(b).ok_or(ClearError::Overflow)?.div_ceil(c))
}

fn mul_div_floor(a: u128, b: u128, c: u128) -> Result<u128, ClearError> {
    if c == 0 {
        return Err(ClearError::Overflow);
    }
    Ok(a.checked_mul(b).ok_or(ClearError::Overflow)? / c)
}

/// The trading fee on one fill, prediction-market style: rate × shares × p ×
/// (1 − p), rounded up — largest at 50/50 and shrinking toward certainty, and
/// the same whether you buy YES at p or NO at 1 − p (so minting a complete
/// set and selling the other side costs the same). Computed from the fill's
/// cost (`amount` = shares × p) as amount × (1 − p) × rate.
pub fn fee(amount: u128, p: GroupPrice, rate_bps: u16) -> Result<u128, ClearError> {
    if rate_bps == 0 || amount == 0 {
        return Ok(0);
    }
    let one_minus = p.den.checked_sub(p.num).ok_or(ClearError::Overflow)?;
    let den = p.den.checked_mul(10_000).ok_or(ClearError::Overflow)?;
    mul_div_ceil(amount.checked_mul(one_minus).ok_or(ClearError::Overflow)?, rate_bps as u128, den)
}

/// Clear `orders` against `state`, leaving out the orders whose bit is set in `mask`.
pub fn clear(state: &lmsr::State, orders: &[Order], mask: u32, fee_rate_bps: u16) -> Result<Clearing, ClearError> {
    let (c, violators) = evaluate(state, orders, mask, fee_rate_bps)?;
    if violators != 0 {
        return Err(ClearError::LimitNotMet(violators.trailing_zeros() as usize));
    }
    check_exclusions(orders, mask)?;
    Ok(c)
}

fn left_out(mask: u32, i: usize) -> bool {
    i < 32 && mask & (1u32 << i) != 0
}

/// Price every included order; returns the clearing and the set of included
/// orders whose limit is not met at their group's price.
fn evaluate(state: &lmsr::State, orders: &[Order], mask: u32, fee_rate_bps: u16) -> Result<(Clearing, u32), ClearError> {
    let n = orders.len();
    let mut d_yes: i128 = 0;
    let mut d_no: i128 = 0;
    for (i, o) in orders.iter().enumerate() {
        if left_out(mask, i) {
            continue;
        }
        let s = if o.is_buy { o.shares as i128 } else { -(o.shares as i128) };
        if o.side == side::YES {
            d_yes += s;
        } else {
            d_no += s;
        }
    }
    // One price for the batch: YES at p, NO at 1 − p, each rounded against
    // its group (up for net buyers, down for net sellers).
    let p = lmsr::net_price_yes(state, d_yes - d_no);
    let price_yes = side_price(d_yes, p);
    let price_no = side_price(d_no, Fx::ONE - p);
    let mut c = Clearing {
        fills: vec![Fill::default(); n],
        d_yes,
        d_no,
        price_yes,
        price_no,
        buys_total: 0,
        sells_total: 0,
        fees_total: 0,
        minted_yes: 0,
        minted_no: 0,
        burned_yes: 0,
        burned_no: 0,
        filled: 0,
        excluded: 0,
        yes_traded: false,
        no_traded: false,
    };
    let mut violators = 0u32;
    for (i, o) in orders.iter().enumerate() {
        if left_out(mask, i) {
            c.fills[i] = Fill { state: order_state::EXCLUDED, amount: 0, fee: 0 };
            c.excluded += 1;
            continue;
        }
        let p = if o.side == side::YES { price_yes } else { price_no };
        let shares = o.shares as u128;
        let (amount, fee) = if o.is_buy {
            let amount = mul_div_ceil(shares, p.num, p.den)?;
            let fee = fee(amount, p, fee_rate_bps)?;
            if amount + fee > o.limit as u128 {
                violators |= 1u32 << i;
            }
            c.buys_total += amount;
            if o.side == side::YES {
                c.minted_yes = c.minted_yes.checked_add(o.shares).ok_or(ClearError::Overflow)?;
            } else {
                c.minted_no = c.minted_no.checked_add(o.shares).ok_or(ClearError::Overflow)?;
            }
            (amount, fee)
        } else {
            let amount = mul_div_floor(shares, p.num, p.den)?;
            let fee = fee(amount, p, fee_rate_bps)?;
            if amount < fee + o.limit as u128 {
                violators |= 1u32 << i;
            }
            c.sells_total += amount;
            if o.side == side::YES {
                c.burned_yes = c.burned_yes.checked_add(o.shares).ok_or(ClearError::Overflow)?;
            } else {
                c.burned_no = c.burned_no.checked_add(o.shares).ok_or(ClearError::Overflow)?;
            }
            (amount, fee)
        };
        c.fees_total += fee;
        if o.side == side::YES {
            c.yes_traded = true;
        } else {
            c.no_traded = true;
        }
        c.fills[i] = Fill {
            state: order_state::FILLED,
            amount: u64::try_from(amount).map_err(|_| ClearError::Overflow)?,
            fee: u64::try_from(fee).map_err(|_| ClearError::Overflow)?,
        };
        c.filled += 1;
    }
    Ok((c, violators))
}

/// Per-share limit of `a` is stricter than `b`'s (buy: lower; sell: higher).
fn stricter(a: &Order, b: &Order) -> bool {
    let lhs = a.limit as u128 * b.shares as u128;
    let rhs = b.limit as u128 * a.shares as u128;
    if a.is_buy { lhs < rhs } else { lhs > rhs }
}

/// Only the strictest-limit orders of a group may be left out.
fn check_exclusions(orders: &[Order], mask: u32) -> Result<(), ClearError> {
    for (e, x) in orders.iter().enumerate() {
        if !left_out(mask, e) {
            continue;
        }
        for (i, o) in orders.iter().enumerate() {
            if left_out(mask, i) || o.side != x.side || o.is_buy != x.is_buy {
                continue;
            }
            if stricter(o, x) {
                return Err(ClearError::BadExclusion(e));
            }
        }
    }
    Ok(())
}

/// After trimming, put back what now fits: each group's loosest left-out tier
/// (orders with equal limits together), alone or paired with another group's
/// tier, while every limit is still met. Without this, an order that could
/// never fill could push a victim out and then be left out itself. At most
/// four rounds, to bound compute.
fn readmit(state: &lmsr::State, orders: &[Order], fee_rate_bps: u16, mut mask: u32, mut best: Clearing) -> (u32, Clearing) {
    let groups = [(side::YES, true), (side::YES, false), (side::NO, true), (side::NO, false)];
    for _ in 0..4 {
        let mut tiers = [0u32; 4];
        let mut count = 0;
        for &(sd, buy) in groups.iter() {
            let out = |i: usize| left_out(mask, i) && orders[i].side == sd && orders[i].is_buy == buy;
            let Some(loosest) = (0..orders.len()).find(|&i| out(i) && !(0..orders.len()).any(|j| out(j) && stricter(&orders[i], &orders[j]))) else {
                continue;
            };
            tiers[count] = (0..orders.len())
                .filter(|&j| out(j) && !stricter(&orders[j], &orders[loosest]) && !stricter(&orders[loosest], &orders[j]))
                .fold(0u32, |m, j| m | (1u32 << j));
            count += 1;
        }
        let mut found = None;
        'search: for i in 0..count {
            for j in i..count {
                let t = if i == j { tiers[i] } else { tiers[i] | tiers[j] };
                if let Ok(c) = clear(state, orders, mask & !t, fee_rate_bps) {
                    found = Some((t, c));
                    break 'search;
                }
            }
        }
        match found {
            Some((t, c)) => {
                mask &= !t;
                best = c;
            }
            None => break,
        }
    }
    (mask, best)
}

/// Decide which orders cannot fill. Within a group (same side, same
/// direction) everyone pays one price, so the orders that fill are always the
/// ones with the loosest limits; when a group has an unmet limit, binary
/// search finds the fewest strictest orders to leave out of it. Repeat until
/// every remaining limit is met. The program runs this itself at clearing.
pub fn find_mask(state: &lmsr::State, orders: &[Order], fee_rate_bps: u16) -> (u32, Clearing) {
    assert!(orders.len() <= 32, "a batch holds at most 32 orders");
    let all = if orders.len() >= 32 { u32::MAX } else { (1u32 << orders.len()) - 1 };
    let mut mask = 0u32;
    for _ in 0..16 {
        let violators = match evaluate(state, orders, mask, fee_rate_bps) {
            Ok((c, 0)) => return readmit(state, orders, fee_rate_bps, mask, c),
            Ok((_, v)) => v,
            Err(_) => break,
        };
        // The first group, in a fixed order (YES buys, YES sells, NO buys,
        // NO sells), that has an unmet limit — never "whichever arrived first".
        let groups = [(side::YES, true), (side::YES, false), (side::NO, true), (side::NO, false)];
        let (g_side, g_buy) = *groups
            .iter()
            .find(|(sd, buy)| (0..orders.len()).any(|j| violators & (1u32 << j) != 0 && orders[j].side == *sd && orders[j].is_buy == *buy))
            .expect("a violator belongs to some group");
        let mut members: Vec<usize> = (0..orders.len())
            .filter(|&j| !left_out(mask, j) && orders[j].side == g_side && orders[j].is_buy == g_buy)
            .collect();
        // Loosest first, strictest last.
        members.sort_by(|&a, &b| {
            if stricter(&orders[a], &orders[b]) {
                core::cmp::Ordering::Greater
            } else if stricter(&orders[b], &orders[a]) {
                core::cmp::Ordering::Less
            } else {
                core::cmp::Ordering::Equal
            }
        });
        // Orders with the same per-share limit are kept or left out together,
        // so arrival order never decides between them: a cut may only fall
        // where the limit changes.
        let cuts: Vec<usize> = (0..members.len())
            .filter(|&i| i == 0 || stricter(&orders[members[i]], &orders[members[i - 1]]))
            .collect();
        let drop_mask = |keep: usize| members[keep..].iter().fold(0u32, |m, &j| m | (1u32 << j));
        let group_ok = |keep: usize| -> bool {
            match evaluate(state, orders, mask | drop_mask(keep), fee_rate_bps) {
                Ok((_, v)) => members[..keep].iter().all(|&j| v & (1u32 << j) == 0),
                Err(_) => false,
            }
        };
        // The largest cut whose kept (loosest) orders all fill; cut 0 keeps none.
        let (mut lo, mut hi) = (0usize, cuts.len() - 1);
        while lo < hi {
            let mid = (lo + hi + 1) / 2;
            if group_ok(cuts[mid]) {
                lo = mid;
            } else {
                hi = mid - 1;
            }
        }
        let lo = cuts[lo];
        mask |= drop_mask(lo);
    }
    // Could not settle on a set: leave everything out (always clears).
    let (c, _) = evaluate(state, orders, all, fee_rate_bps).expect("an empty batch always clears");
    (all, c)
}

#[cfg(test)]
mod tests {
    use super::*;
    use anchor_lang::prelude::Pubkey;

    fn order(side: u8, is_buy: bool, shares: u64, limit: u64) -> Order {
        Order { owner: Pubkey::new_unique(), side, is_buy, shares, limit, state: order_state::PENDING, amount: 0, fee: 0 }
    }

    #[test]
    fn an_order_that_can_never_fill_cannot_push_a_victim_out() {
        // The simulation's repro: a NO sell asking 1.0/share raises the batch
        // price, the victim's group is trimmed first, then the attacker's.
        let s = lmsr::State { q_yes: 0, q_no: 0, b: 1_000_000_000 };
        let victim = order(side::YES, true, 10_000_000, 5_113_125);
        let doomed = order(side::NO, false, 41_000_000, 41_000_000);
        let (mask, c) = find_mask(&s, &[victim, doomed], 200);
        assert_eq!(mask, 0b10, "the victim fills; only the order that can't fill is left out");
        assert_eq!(c.filled, 1);
        // And the second repro: a fillable order left out after another group's trim.
        let s2 = lmsr::State { q_yes: 182_178_141, q_no: 0, b: 174_000_000 };
        let orders = [
            order(side::YES, false, 12_000_000, 7_998_908),
            order(side::NO, true, 61_000_000, 17_506_632),
            order(side::YES, false, 79_000_000, 49_798_100),
        ];
        let (m2, _) = find_mask(&s2, &orders, 0);
        assert_eq!(m2, 0b010);
    }

    #[test]
    fn complete_sets_cannot_be_sold_into_a_batch_for_profit() {
        // A large pending YES buy; an attacker mints 1,000 complete sets (cost
        // 1,000) and sells both sides into the same batch.
        let s = lmsr::State { q_yes: 0, q_no: 0, b: 100_000_000 };
        let orders = vec![
            order(side::YES, true, 1_000_000_000, 2_000_000_000),
            order(side::YES, false, 1_000_000_000, 0),
            order(side::NO, false, 1_000_000_000, 0),
        ];
        let c = clear(&s, &orders, 0, 0).unwrap();
        assert!(c.price_yes.num + c.price_no.num <= E12, "YES + NO price {} > 1", c.price_yes.num + c.price_no.num);
        let proceeds = c.fills[1].amount as u128 + c.fills[2].amount as u128;
        assert!(proceeds <= 1_000_000_000, "selling a complete set pays {proceeds} > 1,000,000,000");
        // The victim pays what it would have paid alone.
        let alone = clear(&s, &orders[..1], 0, 0).unwrap();
        assert!(c.fills[0].amount.abs_diff(alone.fills[0].amount) <= 1);
        // And the market still collects at least the LMSR cost of the batch.
        let exact = lmsr::cost(&s.shifted(0, -1_000_000_000)) - lmsr::cost(&s);
        let net_in = c.buys_total as i128 - c.sells_total as i128;
        assert!(net_in as f64 >= exact.to_num::<f64>() - 1.0);
    }

    #[test]
    fn exclusions_do_not_depend_on_arrival_order() {
        // Two YES buys with the same per-share limit (0.60): 100 shares and 1 share.
        let s = lmsr::State { q_yes: 0, q_no: 0, b: 100_000_000 };
        let big = order(side::YES, true, 100_000_000, 60_000_000);
        let small = order(side::YES, true, 1_000_000, 600_000);
        let (m1, c1) = find_mask(&s, &[big, small], 0);
        let (m2, c2) = find_mask(&s, &[small, big], 0);
        assert_eq!(m1.count_ones(), m2.count_ones());
        assert_eq!((c1.filled, c1.price_yes), (c2.filled, c2.price_yes));
        // Mixed groups violating at once: shuffled batches clear the same way.
        let a = vec![
            order(side::YES, true, 30_000_000, 18_000_000),
            order(side::NO, true, 30_000_000, 12_000_000),
            order(side::YES, false, 10_000_000, 6_000_000),
            order(side::NO, true, 5_000_000, 3_000_000),
            order(side::YES, true, 5_000_000, 3_000_000),
        ];
        let mut b = a.clone();
        b.reverse();
        let (_, ca) = find_mask(&s, &a, 200);
        let (_, cb) = find_mask(&s, &b, 200);
        assert_eq!((ca.filled, ca.price_yes, ca.price_no, ca.fees_total), (cb.filled, cb.price_yes, cb.price_no, cb.fees_total));
    }

    #[test]
    fn fee_is_rate_times_p_times_one_minus_p() {
        let s = lmsr::State { q_yes: 0, q_no: 0, b: 1_000_000_000_000 };
        // A tiny order in a deep market trades at ~0.5: fee ≈ 0.02 × 1e6 × 0.25 = 5,000.
        let orders = vec![order(side::YES, true, 1_000_000, 2_000_000)];
        let c = clear(&s, &orders, 0, 200).unwrap();
        assert!((4_999..=5_002).contains(&c.fills[0].fee), "fee {}", c.fills[0].fee);
        assert_eq!(c.fees_total, c.fills[0].fee as u128);
        // Near certainty the fee shrinks: at p ≈ 0.95 it is ≈ 0.02 × 0.0475 per share.
        let skew = lmsr::State { q_yes: 2_944_438_979_166, q_no: 0, b: 1_000_000_000_000 };
        let c3 = clear(&skew, &orders, 0, 200).unwrap();
        assert!((940..=960).contains(&c3.fills[0].fee), "fee {}", c3.fills[0].fee);
        // Buying NO at ~0.05 there costs the same fee as buying YES at ~0.95.
        let no = vec![order(side::NO, true, 1_000_000, 2_000_000)];
        let c4 = clear(&skew, &no, 0, 200).unwrap();
        assert!(c4.fills[0].fee.abs_diff(c3.fills[0].fee) <= 2, "{} vs {}", c4.fills[0].fee, c3.fills[0].fee);
        // A limit that covers the cost but not the fee is not met.
        let tight = vec![order(side::YES, true, 1_000_000, 502_000)];
        assert!(clear(&s, &tight, 0, 200).is_err());
        assert!(clear(&s, &tight, 0, 0).is_ok());
        // Sellers pay it too, out of what they receive.
        let sell = vec![order(side::NO, false, 1_000_000, 0)];
        assert!((4_999..=5_002).contains(&clear(&s, &sell, 0, 200).unwrap().fills[0].fee));
    }

    #[test]
    fn same_price_within_group_and_order_does_not_matter() {
        let s = lmsr::State { q_yes: 0, q_no: 0, b: 100_000_000 };
        let a = vec![
            order(side::YES, true, 10_000_000, 10_000_000),
            order(side::NO, true, 5_000_000, 5_000_000),
            order(side::YES, true, 30_000_000, 30_000_000),
        ];
        let mut b = a.clone();
        b.reverse();
        let ca = clear(&s, &a, 0, 100).unwrap();
        let cb = clear(&s, &b, 0, 100).unwrap();
        assert_eq!(ca.price_yes, cb.price_yes);
        assert_eq!(ca.price_no, cb.price_no);
        assert_eq!(ca.buys_total, cb.buys_total);
        // Per-share price identical for both YES buyers (up to 1 unit of rounding).
        let p0 = ca.fills[0].amount as f64 / 10_000_000.0;
        let p2 = ca.fills[2].amount as f64 / 30_000_000.0;
        assert!((p0 - p2).abs() < 1e-6);
        // Market collects at least the LMSR cost of the batch.
        let exact = lmsr::cost(&s.shifted(40_000_000, 5_000_000)) - lmsr::cost(&s);
        assert!(ca.buys_total as f64 >= exact.to_num::<f64>());
    }

    #[test]
    fn keeper_leaves_out_only_strict_orders() {
        let s = lmsr::State { q_yes: 0, q_no: 0, b: 50_000_000 };
        let orders = vec![
            order(side::YES, true, 20_000_000, 20_000_000),
            order(side::YES, true, 20_000_000, 9_000_000), // wants < 0.45 per share: too strict
            order(side::YES, true, 20_000_000, 20_000_000),
        ];
        let (mask, c) = find_mask(&s, &orders, 0);
        assert_eq!(mask, 0b010);
        assert_eq!(c.filled, 2);
        // Leaving out a loose order instead is rejected.
        assert!(matches!(clear(&s, &orders, 0b001, 0), Err(_)));
    }

    #[test]
    fn nearly_cancelling_group_trades_near_the_mid_price() {
        let s = lmsr::State { q_yes: 0, q_no: 0, b: 50_000_000 };
        let orders = vec![
            order(side::YES, true, 10_000_000, 10_000_000),
            order(side::YES, false, 9_999_999, 0),
        ];
        let c = clear(&s, &orders, 0, 0).unwrap();
        let p = c.fills[0].amount as f64 / 10_000_000.0;
        assert!((p - 0.5).abs() < 0.01, "price {p} should be near 0.5, not 0 or 1");
        assert!(c.buys_total >= c.sells_total);
    }

    #[test]
    fn crossing_buyers_and_sellers_net_out() {
        let s = lmsr::State { q_yes: 0, q_no: 0, b: 50_000_000 };
        let orders = vec![
            order(side::YES, true, 10_000_000, 10_000_000),
            order(side::YES, false, 10_000_000, 0),
        ];
        let c = clear(&s, &orders, 0, 0).unwrap();
        assert_eq!(c.d_yes, 0);
        assert!(c.buys_total >= c.sells_total);
        assert!(c.buys_total - c.sells_total <= 1);
    }
}
