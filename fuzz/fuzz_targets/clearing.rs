//! Batch clearing over any batch the fuzzer finds (orders place_order would
//! accept): find_mask never panics, its choice meets every limit, left-out
//! orders pay nothing, every fill is at its side's one price, totals add up,
//! and the market collects what the curve charges (to within one base unit).
//!
//! clear()'s exclusion rule (a looser order may not be left out while a
//! stricter one fills) is checked only with PREDICANT_STRICT_EXCLUSIONS=1:
//! find_mask breaks it in two known ways, a reported finding pinned in
//! crates/predicant-sim/tests/props_clearing.rs. In strict mode only the
//! identical-twins case is accepted.
#![no_main]

use anchor_lang::prelude::Pubkey;
use arbitrary::Arbitrary;
use libfuzzer_sys::fuzz_target;
use predicant::clearing::{self, MAX_ORDER_SHARES};
use predicant::lmsr::{self, State, MAX_B};
use predicant::state::{order_state, side, Order};
use std::sync::OnceLock;

fn strict_exclusions() -> bool {
    static STRICT: OnceLock<bool> = OnceLock::new();
    *STRICT.get_or_init(|| std::env::var_os("PREDICANT_STRICT_EXCLUSIONS").is_some())
}

#[derive(Arbitrary, Debug)]
struct RawOrder {
    yes: bool,
    buy: bool,
    shares: u64,
    frac: u32,
}

#[derive(Arbitrary, Debug)]
struct Input {
    b: u64,
    bps: u16,
    x: u64,
    y: u64,
    fee: u16,
    orders: Vec<RawOrder>,
}

const SHARE: u64 = 1_000_000;

fuzz_target!(|i: Input| {
    if i.orders.is_empty() {
        return;
    }
    let b = 1_000 + i.b % (MAX_B - 999);
    let (qy, qn, _) = lmsr::opening(b, 100 + i.bps % 9_801);
    let s = State { q_yes: qy + (i.x >> 22) as i128, q_no: qn + (i.y >> 22) as i128, b };
    let fee = i.fee % 701;
    let orders: Vec<Order> = i
        .orders
        .iter()
        .take(32)
        .map(|r| {
            let shares = SHARE + r.shares % (MAX_ORDER_SHARES - SHARE + 1);
            let max = if r.buy { shares + shares / 50 + 1 } else { shares };
            let limit = (max as u128 * (r.frac % 1_000_001) as u128 / 1_000_000) as u64;
            Order {
                owner: Pubkey::new_from_array([7; 32]),
                side: if r.yes { side::YES } else { side::NO },
                is_buy: r.buy,
                shares,
                limit: if r.buy { limit.max(1) } else { limit },
                state: order_state::PENDING,
                amount: 0,
                fee: 0,
            }
        })
        .collect();

    let (mask, c) = clearing::find_mask(&s, &orders, fee);
    // clear() judges each left-out order alone; find_mask keeps identical
    // orders together (see crates/predicant-sim/tests/props_clearing.rs,
    // identical_orders_stand_or_fall_together). In strict mode anything else
    // is a bad exclusion.
    match clearing::clear(&s, &orders, mask, fee) {
        Ok(got) => assert_eq!(got, c, "clear() prices find_mask's choice differently"),
        Err(clearing::ClearError::BadExclusion(_)) if !strict_exclusions() => {}
        Err(clearing::ClearError::BadExclusion(e)) => {
            let x = &orders[e];
            let twins = orders
                .iter()
                .enumerate()
                .filter(|(k, o)| mask & (1 << k) != 0 && o.side == x.side && o.is_buy == x.is_buy && o.shares == x.shares && o.limit == x.limit)
                .fold(0u32, |m, (k, _)| m | (1 << k));
            assert!(
                twins.count_ones() > 1 && matches!(clearing::clear(&s, &orders, mask & !twins, fee), Err(clearing::ClearError::LimitNotMet(_))),
                "order {e} left out though it fits: mask {mask:#b}, {s:?}, fee {fee}, orders {:?}",
                orders.iter().map(|o| (o.side, o.is_buy, o.shares, o.limit)).collect::<Vec<_>>()
            );
        }
        Err(e) => panic!("clear() rejects find_mask's choice {mask:#b}: {e:?}, {s:?}, fee {fee}"),
    }
    let (mut buys, mut sells, mut fees) = (0u128, 0u128, 0u128);
    for (k, (o, f)) in orders.iter().zip(&c.fills).enumerate() {
        if mask & (1 << k) != 0 {
            assert_eq!((f.state, f.amount, f.fee), (order_state::EXCLUDED, 0, 0));
            continue;
        }
        let p = if o.side == side::YES { c.price_yes } else { c.price_no };
        let x = o.shares as u128 * p.num;
        if o.is_buy {
            assert_eq!(f.amount as u128, x.div_ceil(p.den));
            assert!(f.amount + f.fee <= o.limit, "buy over its limit");
            buys += f.amount as u128;
        } else {
            assert_eq!(f.amount as u128, x / p.den);
            assert!(f.amount >= f.fee + o.limit, "sell under its limit");
            sells += f.amount as u128;
        }
        fees += f.fee as u128;
    }
    assert_eq!((c.buys_total, c.sells_total, c.fees_total), (buys, sells, fees));
    let curve = lmsr::cost_q64(&s.shifted(c.d_yes, c.d_no)) - lmsr::cost_q64(&s);
    assert!((buys as i128 - sells as i128 + 1) << 64 > curve, "the market collects less than the curve");
});
