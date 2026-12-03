//! Quotes computed with exactly the code the program runs at clearing time.

use anchor_lang::prelude::Pubkey;
use serde::Serialize;

use crate::clearing;
use crate::{order_state, Batch, Market, Order};

#[derive(Debug, Clone, Serialize)]
pub struct Quote {
    /// "yes" or "no"
    pub side: &'static str,
    /// "buy" or "sell"
    pub action: &'static str,
    #[serde(skip)]
    pub side_code: u8,
    #[serde(skip)]
    pub is_buy: bool,
    pub shares: u64,
    /// Collateral paid (buy) or received before fee (sell), in base units.
    pub amount: u64,
    pub fee: u64,
    /// Average price per share, 0..1.
    pub avg_price: f64,
    /// Marginal YES price after this batch would clear.
    pub price_yes_after: f64,
    /// How many other pending orders in the open batch were included.
    pub batch_orders: usize,
    /// Suggested limit (amount + fee + `slippage_bps`) for a buy, or minimum for a sell.
    pub suggested_limit: u64,
}

/// Quote an order as if it were added to the open batch (pass `None` when no batch is open).
pub fn quote(m: &Market, open_batch: Option<&Batch>, side: u8, is_buy: bool, shares: u64, slippage_bps: u16) -> Option<Quote> {
    let mut orders: Vec<Order> = open_batch
        .map(|b| b.orders.iter().filter(|o| o.state == order_state::PENDING).cloned().collect())
        .unwrap_or_default();
    if orders.len() >= predicant::state::MAX_ORDERS {
        return None; // the open batch is full; the order would go in the next one
    }
    if shares > predicant::clearing::MAX_ORDER_SHARES {
        return None; // larger than one order may be; split it
    }
    let others = orders.len();
    orders.push(Order {
        owner: Pubkey::default(),
        side,
        is_buy,
        shares,
        limit: if is_buy { u64::MAX / 4 } else { 0 },
        state: order_state::PENDING,
        amount: 0,
        fee: 0,
    });
    let state = m.lmsr();
    let (mask, c) = clearing::find_mask(&state, &orders, m.fee_rate_bps());
    let me = orders.len() - 1;
    if mask & (1u32 << me) != 0 {
        return None;
    }
    let f = c.fills[me];
    let after = predicant::lmsr::price_yes(&state.shifted(c.d_yes, c.d_no)).to_num::<f64>();
    let slip = |x: u64, up: bool| {
        let d = (x as u128 * slippage_bps as u128 / 10_000) as u64;
        if up { x.saturating_add(d) } else { x.saturating_sub(d) }
    };
    // A buy's limit can't exceed what the shares could ever cost (the program refuses more).
    let cap = max_buy_limit(shares);
    let suggested_limit =
        if is_buy { slip(f.amount + f.fee, true).min(cap) } else { slip(f.amount.saturating_sub(f.fee), false) };
    Some(Quote {
        side: if side == crate::side::YES { "yes" } else { "no" },
        action: if is_buy { "buy" } else { "sell" },
        side_code: side,
        is_buy,
        shares,
        amount: f.amount,
        fee: f.fee,
        avg_price: if shares > 0 { f.amount as f64 / shares as f64 } else { 0.0 },
        price_yes_after: after,
        batch_orders: others,
        suggested_limit,
    })
}

/// Largest number of shares a buyer can get for `budget` (fee included) while
/// leaving `slippage_bps` of headroom for other orders in the batch, by
/// bisection. The returned quote's `suggested_limit` is the budget, capped at
/// the most the program accepts for that many shares. `None` when the budget
/// can't buy one whole share (the program's minimum order).
///
/// The budget excludes the market's placement fee (`order_fee`): callers
/// subtract it first, since the program charges it on top of the limit.
pub fn shares_for_budget(m: &Market, open_batch: Option<&Batch>, side: u8, budget: u64, slippage_bps: u16) -> Option<Quote> {
    let target = (budget as u128 * 10_000 / (10_000 + slippage_bps as u128)) as u64;
    // Grow the upper bound until it costs more than the budget (cheap outcomes
    // can cost far less than 0.01 per share).
    let mut hi = target.max(1);
    for _ in 0..40 {
        match quote(m, open_batch, side, true, hi, 0) {
            Some(q) if q.amount + q.fee <= target => hi = hi.saturating_mul(2),
            _ => break,
        }
    }
    let mut lo = 0u64;
    let mut best = None;
    for _ in 0..64 {
        if lo >= hi {
            break;
        }
        let mid = lo + (hi - lo).div_ceil(2);
        match quote(m, open_batch, side, true, mid, 0) {
            Some(q) if q.amount + q.fee <= target => {
                lo = mid;
                best = Some(q);
            }
            _ => hi = mid - 1,
        }
    }
    let one_share = 10u64.saturating_pow(m.collateral_decimals as u32);
    best.filter(|q| q.shares >= one_share).map(|mut q| {
        q.suggested_limit = budget.min(max_buy_limit(q.shares));
        q
    })
}

/// The largest limit the program accepts on a buy of `shares` (no share costs
/// more than 1 plus the highest fee).
pub fn max_buy_limit(shares: u64) -> u64 {
    shares.saturating_add(shares / 50).saturating_add(1)
}
