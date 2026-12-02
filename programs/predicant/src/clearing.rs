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

/// Price for a group that moved `net` shares and pays `cost` (signed).
pub fn group_price(net: i128, cost: Fx, mid_price: Fx) -> GroupPrice {
    if net == 0 {
        return GroupPrice::from_fx(mid_price);
    }
    // Round the group's payment in the market's favour: up when it pays, and
    // towards zero when the market pays it.
    let paid = cost.ceil();
    if paid != Fx::ZERO && ((paid > Fx::ZERO) != (net > 0)) {
        return GroupPrice { num: 0, den: 1 };
    }
    GroupPrice { num: paid.unsigned_abs().to_num::<u128>(), den: net.unsigned_abs() }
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

/// Clear `orders` against `state`, leaving out the orders whose bit is set in `mask`.
pub fn clear(state: &lmsr::State, orders: &[Order], mask: u32, fee_bps: u16) -> Result<Clearing, ClearError> {
    let n = orders.len();
    let left_out = |i: usize| i < 32 && mask & (1u32 << i) != 0;
    let fee_bps = fee_bps as u128;

    let mut d_yes: i128 = 0;
    let mut d_no: i128 = 0;
    for (i, o) in orders.iter().enumerate() {
        if left_out(i) {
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

    for (i, o) in orders.iter().enumerate() {
        if left_out(i) {
            c.fills[i] = Fill { state: order_state::EXCLUDED, amount: 0, fee: 0 };
            c.excluded += 1;
            continue;
        }
        let p = if o.side == side::YES { price_yes } else { price_no };
        let shares = o.shares as u128;
        let (amount, fee) = if o.is_buy {
            let amount = mul_div_ceil(shares, p.num, p.den)?;
            let fee = mul_div_ceil(amount, fee_bps, 10_000)?;
            if amount + fee > o.limit as u128 {
                return Err(ClearError::LimitNotMet(i));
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
            let fee = mul_div_ceil(amount, fee_bps, 10_000)?;
            if amount < fee + o.limit as u128 {
                return Err(ClearError::LimitNotMet(i));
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

    // Only the strictest-limit orders of a group may be left out.
    for (e, x) in orders.iter().enumerate() {
        if !left_out(e) {
            continue;
        }
        for (i, o) in orders.iter().enumerate() {
            if left_out(i) || o.side != x.side || o.is_buy != x.is_buy {
                continue;
            }
            let lhs = x.limit as u128 * o.shares as u128;
            let rhs = o.limit as u128 * x.shares as u128;
            let ok = if x.is_buy { lhs <= rhs } else { lhs >= rhs };
            if !ok {
                return Err(ClearError::BadExclusion(e));
            }
        }
    }
    Ok(c)
}

/// Find the smallest set of strictest-limit orders to leave out so the batch
/// clears. Keepers call this; the program only verifies the result.
pub fn find_mask(state: &lmsr::State, orders: &[Order], fee_bps: u16) -> (u32, Clearing) {
    let mut mask = 0u32;
    loop {
        match clear(state, orders, mask, fee_bps) {
            Ok(c) => return (mask, c),
            Err(ClearError::LimitNotMet(i)) => {
                // Leave out the strictest order of i's group that is still in.
                let g = orders[i];
                let mut worst = i;
                for (j, o) in orders.iter().enumerate() {
                    if mask & (1 << j) != 0 || o.side != g.side || o.is_buy != g.is_buy {
                        continue;
                    }
                    let w = orders[worst];
                    let stricter = if g.is_buy {
                        (o.limit as u128) * (w.shares as u128) < (w.limit as u128) * (o.shares as u128)
                    } else {
                        (o.limit as u128) * (w.shares as u128) > (w.limit as u128) * (o.shares as u128)
                    };
                    if stricter {
                        worst = j;
                    }
                }
                mask |= 1 << worst;
            }
            Err(_) => {
                let all = if orders.len() >= 32 { u32::MAX } else { (1u32 << orders.len()) - 1 };
                let c = clear(state, orders, all, fee_bps).expect("empty batch clears");
                return (all, c);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use anchor_lang::prelude::Pubkey;

    fn order(side: u8, is_buy: bool, shares: u64, limit: u64) -> Order {
        Order { owner: Pubkey::new_unique(), side, is_buy, shares, limit, state: order_state::PENDING, amount: 0, fee: 0 }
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
