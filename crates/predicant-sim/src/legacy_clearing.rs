//! The clearing code as it was at the branch head (commit ec0248d) before the
//! single-price and canonical-exclusion changes, kept verbatim (tests removed)
//! so the report can show "before" and "after" on the same batches.
#![allow(dead_code)]


use predicant::lmsr::{self, Fx};
use predicant::state::{order_state, side, Order};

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
    let split = lmsr::split(state, d_yes, d_no);
    let price_yes = group_price(d_yes, split.yes, split.mid_price_yes);
    let price_no = group_price(d_no, split.no, Fx::ONE - split.mid_price_yes);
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
            Ok((c, 0)) => return (mask, c),
            Ok((_, v)) => v,
            Err(_) => break,
        };
        // The group of the first unmet order.
        let g = orders[violators.trailing_zeros() as usize];
        let mut members: Vec<usize> = (0..orders.len())
            .filter(|&j| !left_out(mask, j) && orders[j].side == g.side && orders[j].is_buy == g.is_buy)
            .collect();
        // Loosest first, strictest last (stable on ties).
        members.sort_by(|&a, &b| {
            if stricter(&orders[a], &orders[b]) {
                core::cmp::Ordering::Greater
            } else if stricter(&orders[b], &orders[a]) {
                core::cmp::Ordering::Less
            } else {
                core::cmp::Ordering::Equal
            }
        });
        let drop_mask = |keep: usize| members[keep..].iter().fold(0u32, |m, &j| m | (1u32 << j));
        let group_ok = |keep: usize| -> bool {
            match evaluate(state, orders, mask | drop_mask(keep), fee_rate_bps) {
                Ok((_, v)) => members[..keep].iter().all(|&j| v & (1u32 << j) == 0),
                Err(_) => false,
            }
        };
        // Largest `keep` in [0, len) whose loosest `keep` orders all fill.
        let (mut lo, mut hi) = (0usize, members.len() - 1);
        while lo < hi {
            let mid = (lo + hi + 1) / 2;
            if group_ok(mid) {
                lo = mid;
            } else {
                hi = mid - 1;
            }
        }
        mask |= drop_mask(lo);
    }
    // Could not settle on a set: leave everything out (always clears).
    let (c, _) = evaluate(state, orders, all, fee_rate_bps).expect("an empty batch always clears");
    (all, c)
}

