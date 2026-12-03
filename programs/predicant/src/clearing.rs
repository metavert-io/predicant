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

/// (Earlier two-group pricing, kept for the simulator; clearing uses `side_price`.)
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

/// floor(x / c), c > 0. The divisors here are powers of ten (1e12, 1e16):
/// shifting out c's factors of two first, floor(x / (2^k·m)) =
/// floor(floor(x / 2^k) / m), usually leaves numbers that fit in 64 bits, and
/// a 64-bit division is one instruction on-chain where a 128-bit one is a
/// long software routine. Same result either way.
fn div_floor(x: u128, c: u128) -> u128 {
    let k = c.trailing_zeros();
    let (xs, m) = (x >> k, c >> k);
    if xs <= u64::MAX as u128 && m <= u64::MAX as u128 {
        ((xs as u64) / (m as u64)) as u128
    } else {
        x / c
    }
}

fn mul_div_ceil(a: u128, b: u128, c: u128) -> Result<u128, ClearError> {
    if c == 0 {
        return Err(ClearError::Overflow);
    }
    let x = a.checked_mul(b).ok_or(ClearError::Overflow)?;
    if x == 0 {
        return Ok(0);
    }
    // ceil(x / c) = floor((x − 1) / c) + 1 for x > 0.
    Ok(div_floor(x - 1, c) + 1)
}

fn mul_div_floor(a: u128, b: u128, c: u128) -> Result<u128, ClearError> {
    if c == 0 {
        return Err(ClearError::Overflow);
    }
    Ok(div_floor(a.checked_mul(b).ok_or(ClearError::Overflow)?, c))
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
    check_exclusions(state, orders, mask, fee_rate_bps)?;
    Ok(c)
}

/// Most price evaluations one clearing may use, so every batch clears within
/// a transaction's compute limit (measured: about 40,000 units for an
/// evaluation of 32 orders, given `MAX_ORDER_SHARES`). If the search for a set of orders runs out,
/// every order is left out and refunded; if putting orders back runs out,
/// the set found so far stands.
pub const MAX_EVALUATIONS: u32 = 26;

/// Largest order, in shares' base units. It keeps every price and fee
/// product within the fast 64-bit division path, so an evaluation's cost has
/// a known ceiling. Bigger trades are split into several orders.
pub const MAX_ORDER_SHARES: u64 = 1_000_000_000;

/// Spend one evaluation from the budget; false once it runs out.
fn spend(budget: &mut u32) -> bool {
    if *budget == 0 {
        return false;
    }
    *budget -= 1;
    true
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

/// What the search prices against: the state and its cost C(q) (the same for
/// every candidate set), the orders, the fee, and the orders' indexes sorted
/// once, loosest limit first within each group.
struct Search<'a> {
    state: &'a lmsr::State,
    base: i128,
    orders: &'a [Order],
    fee_rate_bps: u16,
    sorted: Small<usize>,
}

impl<'a> Search<'a> {
    fn new(state: &'a lmsr::State, orders: &'a [Order], fee_rate_bps: u16) -> Self {
        // Insertion sort: at most 32 items, and no deep call chains (the
        // standard sort nests calls past the program's call-depth limit).
        // Grouped first: "stricter" only compares orders of one group.
        let group_of = |o: &Order| GROUPS.iter().position(|&(sd, buy)| o.side == sd && o.is_buy == buy).unwrap_or(4);
        let after = |a: &Order, b: &Order| {
            let (ga, gb) = (group_of(a), group_of(b));
            ga > gb || (ga == gb && stricter(a, b))
        };
        let mut sorted = Small::new();
        for i in 0..orders.len() {
            sorted.push(i);
            let mut j = sorted.len - 1;
            while j > 0 && after(&orders[sorted.items[j - 1]], &orders[sorted.items[j]]) {
                sorted.items.swap(j - 1, j);
                j -= 1;
            }
        }
        Search { state, base: lmsr::cost_q64(state), orders, fee_rate_bps, sorted }
    }

    fn violators(&self, mask: u32) -> Result<u32, ClearError> {
        violators_from(self.state, self.base, self.orders, mask, self.fee_rate_bps)
    }

    /// The orders of one group that are (or aren't) left out, loosest first,
    /// equal limits in index order.
    fn group(&self, mask: u32, sd: u8, buy: bool, want_left_out: bool) -> Small<usize> {
        let mut m = Small::new();
        for &i in self.sorted.as_slice() {
            let o = &self.orders[i];
            if o.side == sd && o.is_buy == buy && left_out(mask, i) == want_left_out {
                m.push(i);
            }
        }
        m
    }

    /// The left-out orders of one group as tiers (equal per-share limits
    /// together), loosest first.
    fn left_out_tiers(&self, mask: u32, sd: u8, buy: bool) -> Small<u32> {
        let members = self.group(mask, sd, buy, true);
        let mut tiers = Small::new();
        for (k, &j) in members.as_slice().iter().enumerate() {
            if k == 0 || stricter(&self.orders[j], &self.orders[members.items[k - 1]]) {
                tiers.push(0);
            }
            tiers.items[tiers.len - 1] |= 1u32 << j;
        }
        tiers
    }

    /// The orders of one tier (equal per-share limits) split into parts of
    /// equal size, smallest first: orders in one part are identical but for
    /// their owners, so they still stand or fall together.
    fn tier_parts(&self, tier: u32) -> Small<u32> {
        let mut parts: Small<u32> = Small::new();
        let mut sizes: Small<u64> = Small::new();
        for &i in self.sorted.as_slice() {
            if tier & (1u32 << i) == 0 {
                continue;
            }
            let shares = self.orders[i].shares;
            match sizes.as_slice().iter().position(|&s| s == shares) {
                Some(k) => parts.items[k] |= 1u32 << i,
                None => {
                    // Keep parts ordered by size (insertion).
                    let mut k = sizes.len;
                    sizes.push(shares);
                    parts.push(1u32 << i);
                    while k > 0 && sizes.items[k - 1] > sizes.items[k] {
                        sizes.items.swap(k - 1, k);
                        parts.items.swap(k - 1, k);
                        k -= 1;
                    }
                }
            }
        }
        parts
    }

    /// One evaluation within the budget: `None` once it is spent, else
    /// whether every limit is met.
    fn fits(&self, mask: u32, budget: &mut u32) -> Option<bool> {
        if !spend(budget) {
            return None;
        }
        Some(self.violators(mask) == Ok(0))
    }
}

/// The included orders whose limit is not met when the orders in `mask` are
/// left out: the same prices and rounding as `evaluate`, but nothing is built
/// (the search runs this many times, and the program's heap is never freed).
fn violators(state: &lmsr::State, orders: &[Order], mask: u32, fee_rate_bps: u16) -> Result<u32, ClearError> {
    violators_from(state, lmsr::cost_q64(state), orders, mask, fee_rate_bps)
}

fn violators_from(state: &lmsr::State, base: i128, orders: &[Order], mask: u32, fee_rate_bps: u16) -> Result<u32, ClearError> {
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
    let p = lmsr::net_price_yes_from(state, base, d_yes - d_no);
    let price_yes = side_price(d_yes, p);
    let price_no = side_price(d_no, Fx::ONE - p);
    let mut v = 0u32;
    for (i, o) in orders.iter().enumerate() {
        if left_out(mask, i) {
            continue;
        }
        let p = if o.side == side::YES { price_yes } else { price_no };
        let shares = o.shares as u128;
        let unmet = if o.is_buy {
            let amount = mul_div_ceil(shares, p.num, p.den)?;
            amount + fee(amount, p, fee_rate_bps)? > o.limit as u128
        } else {
            let amount = mul_div_floor(shares, p.num, p.den)?;
            amount < fee(amount, p, fee_rate_bps)? + o.limit as u128
        };
        if unmet {
            v |= 1u32 << i;
        }
    }
    Ok(v)
}

/// An order may be left out only if it is among the strictest of its group,
/// or if it doesn't fit: putting it back would break a limit.
fn check_exclusions(state: &lmsr::State, orders: &[Order], mask: u32, fee_rate_bps: u16) -> Result<(), ClearError> {
    for (e, x) in orders.iter().enumerate() {
        if !left_out(mask, e) {
            continue;
        }
        let blocks = orders.iter().enumerate().any(|(i, o)| {
            !left_out(mask, i) && o.side == x.side && o.is_buy == x.is_buy && stricter(o, x)
        });
        if blocks && violators(state, orders, mask & !(1u32 << e), fee_rate_bps) == Ok(0) {
            return Err(ClearError::BadExclusion(e));
        }
    }
    Ok(())
}

const GROUPS: [(u8, bool); 4] = [(side::YES, true), (side::YES, false), (side::NO, true), (side::NO, false)];

/// Up to 32 order indexes (or tier masks) on the stack: the search must not
/// allocate.
#[derive(Clone, Copy)]
struct Small<T: Copy + Default> {
    items: [T; 32],
    len: usize,
}

impl<T: Copy + Default> Small<T> {
    fn new() -> Self {
        Small { items: [T::default(); 32], len: 0 }
    }
    fn push(&mut self, x: T) {
        self.items[self.len] = x;
        self.len += 1;
    }
    fn as_slice(&self) -> &[T] {
        &self.items[..self.len]
    }
}

/// After trimming, put back what now fits. Each group's left-out tiers are
/// tried loosest first; a tier that doesn't fit (it would break a limit,
/// often its own, because of its size) is passed over, so an order that can
/// never fill can't keep a fillable one out. Then the loosest tiers of two
/// groups together (opposite flows can make room for each other). Repeats
/// while anything goes back, within the evaluation budget.
fn readmit(x: &Search, mut mask: u32, budget: &mut u32) -> u32 {
    loop {
        let mut progressed = false;
        for &(sd, buy) in GROUPS.iter() {
            'tiers: for &t in x.left_out_tiers(mask, sd, buy).as_slice() {
                match x.fits(mask & !t, budget) {
                    None => return mask,
                    Some(true) => {
                        mask &= !t;
                        progressed = true;
                        break;
                    }
                    Some(false) => {
                        // A tier that doesn't fit whole may fit in part:
                        // its smallest orders first, so one oversized order at
                        // the same limit can't keep the others out. A part
                        // that doesn't fit means the bigger ones won't either.
                        let parts = x.tier_parts(t);
                        if parts.len > 1 {
                            for &part in parts.as_slice() {
                                match x.fits(mask & !part, budget) {
                                    None => return mask,
                                    Some(true) => {
                                        mask &= !part;
                                        progressed = true;
                                        break 'tiers;
                                    }
                                    Some(false) => break,
                                }
                            }
                        }
                    }
                }
            }
        }
        if !progressed {
            let mut loosest: Small<u32> = Small::new();
            for &(sd, buy) in GROUPS.iter() {
                if let Some(&t) = x.left_out_tiers(mask, sd, buy).as_slice().first() {
                    loosest.push(t);
                }
            }
            let l = loosest.as_slice();
            'pairs: for i in 0..l.len() {
                for j in i + 1..l.len() {
                    match x.fits(mask & !(l[i] | l[j]), budget) {
                        None => return mask,
                        Some(true) => {
                            mask &= !(l[i] | l[j]);
                            progressed = true;
                            break 'pairs;
                        }
                        Some(false) => {}
                    }
                }
            }
        }
        if !progressed {
            return mask;
        }
    }
}

/// Decide which orders cannot fill. Within a group (same side, same
/// direction) everyone pays one price, so the orders that fill are normally
/// the ones with the loosest limits; when a group has an unmet limit, binary
/// search finds the fewest strictest orders to leave out of it. Repeat until
/// every remaining limit is met, then put back whatever fits. At most
/// `MAX_EVALUATIONS` price evaluations. The program runs this itself at
/// clearing.
pub fn find_mask(state: &lmsr::State, orders: &[Order], fee_rate_bps: u16) -> (u32, Clearing) {
    assert!(orders.len() <= 32, "a batch holds at most 32 orders");
    let all = if orders.len() >= 32 { u32::MAX } else { (1u32 << orders.len()) - 1 };
    let x = Search::new(state, orders, fee_rate_bps);
    let mut budget = MAX_EVALUATIONS;
    let mut mask = 0u32;
    let mut settled = None;
    // The best set seen that meets every limit (fewest left out, first found),
    // used if the budget runs out before the search settles.
    let mut best: Option<u32> = None;
    let consider = |best: &mut Option<u32>, m: u32| {
        if best.is_none_or(|b| m.count_ones() < b.count_ones()) {
            *best = Some(m);
        }
    };
    for _ in 0..16 {
        if !spend(&mut budget) {
            break;
        }
        let v = match x.violators(mask) {
            Ok(0) => {
                settled = Some(readmit(&x, mask, &mut budget));
                break;
            }
            Ok(v) => v,
            Err(_) => break,
        };
        // The first group, in a fixed order (YES buys, YES sells, NO buys,
        // NO sells), that has an unmet limit — never "whichever arrived first".
        let (g_side, g_buy) = *GROUPS
            .iter()
            .find(|(sd, buy)| (0..orders.len()).any(|j| v & (1u32 << j) != 0 && orders[j].side == *sd && orders[j].is_buy == *buy))
            .expect("a violator belongs to some group");
        let members = x.group(mask, g_side, g_buy, false);
        let members = members.as_slice();
        // Orders with the same per-share limit are kept or left out together,
        // so arrival order never decides between them: a cut may only fall
        // where the limit changes.
        let mut cuts: Small<usize> = Small::new();
        for i in 0..members.len() {
            if i == 0 || stricter(&orders[members[i]], &orders[members[i - 1]]) {
                cuts.push(i);
            }
        }
        let cuts = cuts.as_slice();
        let drop_mask = |keep: usize| members[keep..].iter().fold(0u32, |m, &j| m | (1u32 << j));
        // The largest cut whose kept (loosest) orders all fill; cut 0 keeps none.
        let (mut lo, mut hi) = (0usize, cuts.len() - 1);
        while lo < hi {
            let mid = (lo + hi + 1) / 2;
            let ok = if !spend(&mut budget) {
                false
            } else {
                match x.violators(mask | drop_mask(cuts[mid])) {
                    Ok(v) => {
                        if v == 0 {
                            consider(&mut best, mask | drop_mask(cuts[mid]));
                        }
                        members[..cuts[mid]].iter().all(|&j| v & (1u32 << j) == 0)
                    }
                    Err(_) => false,
                }
            };
            if ok {
                lo = mid;
            } else {
                hi = mid - 1;
            }
        }
        mask |= drop_mask(cuts[lo]);
    }
    if let Some(m) = settled {
        if let Ok((c, 0)) = evaluate(state, orders, m, fee_rate_bps) {
            return (m, c);
        }
    }
    // Ran out of budget before settling: the best set already seen, if any.
    if let Some(m) = best {
        if let Ok((c, 0)) = evaluate(state, orders, m, fee_rate_bps) {
            return (m, c);
        }
    }
    // Nothing found: leave everything out (always clears; every order is
    // refunded).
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
    fn fast_division_matches_plain_division() {
        let mut x: u128 = 0x9E37_79B9_7F4A_7C15;
        for i in 0..200_000u128 {
            x = x.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407 + i);
            for c in [1u128, 3, E12, E12 * 10_000, 7 * E12, u64::MAX as u128 + 5] {
                for v in [x, x >> 20, x >> 40, x >> 60, x >> 80, i] {
                    assert_eq!(div_floor(v, c), v / c, "{v} / {c}");
                }
            }
        }
    }

    #[test]
    fn an_oversized_order_at_the_same_limit_cannot_push_out_a_smaller_one() {
        // Equal per-share limits are one tier; the big one can't fill at the
        // price its own size creates. The victim still fills.
        let s = lmsr::State { q_yes: 0, q_no: 0, b: 20_000_000 };
        let alone = clear(&s, &[order(side::YES, true, 2_000_000, u64::MAX / 4)], 0, 200).unwrap();
        let victim_limit = (alone.fills[0].amount + alone.fills[0].fee) * 102 / 100;
        let victim = order(side::YES, true, 2_000_000, victim_limit);
        let attacker = order(side::YES, true, 20_000_000, victim_limit * 10);
        for orders in [[victim, attacker], [attacker, victim]] {
            let (mask, c) = find_mask(&s, &orders, 200);
            let v = if orders[0].shares == 2_000_000 { 0 } else { 1 };
            assert_eq!(mask, 1u32 << (1 - v));
            assert_eq!(c.fills[v].state, order_state::FILLED);
            assert!(clear(&s, &orders, mask, 200).is_ok());
        }
    }

    #[test]
    fn running_out_of_evaluations_still_gives_a_valid_clearing() {
        // 32 orders alternating sides with limits 1% apart: trimming one side
        // hurts the other, and the search runs out of budget. Whatever it
        // returns (the best valid set it saw, else everyone refunded) clears.
        let u = 1_000_000u64;
        let s = lmsr::State { q_yes: 0, q_no: 0, b: 20 * u };
        let orders: Vec<Order> = (0..32u64)
            .map(|i| {
                let sh = 3 * u;
                let l = (3 * u * (40 + i) / 100).min(sh + sh / 50 + 1);
                order(if i % 2 == 0 { side::YES } else { side::NO }, true, sh, l)
            })
            .collect();
        let (mask, _) = find_mask(&s, &orders, 200);
        assert!(clear(&s, &orders, mask, 200).is_ok());
    }

    #[test]
    fn a_large_order_that_cant_fill_cannot_push_out_a_smaller_one_in_its_group() {
        // Same group, looser per-share limit, but too big to fill at the price
        // its own size creates: it must not take the victim out with it.
        let s = lmsr::State { q_yes: 0, q_no: 0, b: 20_000_000 };
        let alone = clear(&s, &[order(side::YES, true, 2_000_000, u64::MAX / 4)], 0, 200).unwrap();
        let victim_limit = (alone.fills[0].amount + alone.fills[0].fee) * 102 / 100;
        let victim = order(side::YES, true, 2_000_000, victim_limit);
        let attacker = order(side::YES, true, 20_000_000, victim_limit * 10 + 10);
        for orders in [[victim, attacker], [attacker, victim]] {
            let (mask, c) = find_mask(&s, &orders, 200);
            let v = if orders[0].shares == 2_000_000 { 0 } else { 1 };
            assert_eq!(mask, 1u32 << (1 - v), "only the order that can't fill is left out");
            assert_eq!(c.fills[v].state, order_state::FILLED);
            assert!(clear(&s, &orders, mask, 200).is_ok(), "the exclusion is valid");
        }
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
