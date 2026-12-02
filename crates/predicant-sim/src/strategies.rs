//! The experiments. Each returns tables; `main` writes them to CSV and Markdown.

use crate::rng::Rng;
use crate::*;
use predicant::state::outcome;

pub const BS: [f64; 3] = [100.0, 1_000.0, 10_000.0];
pub const FEES: [u16; 3] = [0, 200, 700];
pub const P0S: [u16; 3] = [1000, 5000, 9000];
/// Victim slippage: Some(bps) or None (limit = most a buy can ever cost).
pub const SLIPS: [Option<u16>; 3] = [Some(100), Some(500), None];
pub const VICTIM_SHARES: [u64; 4] = [1, 10, 100, 1000];

pub fn slip_name(s: Option<u16>) -> String {
    match s {
        Some(b) => format!("{}%", b as f64 / 100.0),
        None => "none".into(),
    }
}

#[derive(Clone, Debug, Default)]
pub struct Table {
    pub name: String,
    pub headers: Vec<String>,
    pub rows: Vec<Vec<String>>,
}

impl Table {
    pub fn new(name: &str, headers: &[&str]) -> Table {
        Table { name: name.into(), headers: headers.iter().map(|s| s.to_string()).collect(), rows: Vec::new() }
    }
    pub fn push(&mut self, row: Vec<String>) {
        assert_eq!(row.len(), self.headers.len());
        self.rows.push(row);
    }
    pub fn csv(&self) -> String {
        let mut s = self.headers.join(",") + "\n";
        for r in &self.rows {
            s += &(r.join(",") + "\n");
        }
        s
    }
    pub fn md(&self) -> String {
        let mut s = format!("| {} |\n|{}\n", self.headers.join(" | "), "---|".repeat(self.headers.len()));
        for r in &self.rows {
            s += &format!("| {} |\n", r.join(" | "));
        }
        s
    }
}

pub fn f(x: f64, d: usize) -> String {
    format!("{x:.d$}")
}

/// Totals across every simulated market, for the conservation report.
#[derive(Clone, Debug, Default)]
pub struct Audit {
    pub markets: u64,
    pub batches: u64,
    pub checks: u64,
    pub violations: Vec<String>,
}

impl Audit {
    pub fn take(&mut self, m: &Market) {
        self.markets += 1;
        self.batches += m.batches;
        self.checks += m.checks;
        for v in &m.violations {
            if self.violations.len() < 50 {
                self.violations.push(v.clone());
            }
        }
    }
}

// ------------------------------------------------------------------ 1. honest baseline

#[derive(Clone, Debug, Default)]
pub struct BaseStats {
    pub lp_pnl: Vec<f64>,
    pub lp_fees: Vec<f64>,
    pub err_final: Vec<f64>,
    pub err_mean: Vec<f64>,
    /// Orders and exclusions per slippage choice (index into the run's `slips`).
    pub orders: [u64; 8],
    pub excluded: [u64; 8],
    pub volume: f64,
}

pub fn mean(v: &[f64]) -> f64 {
    if v.is_empty() { 0.0 } else { v.iter().sum::<f64>() / v.len() as f64 }
}
pub fn se(v: &[f64]) -> f64 {
    if v.len() < 2 {
        return 0.0;
    }
    let m = mean(v);
    (v.iter().map(|x| (x - m).powi(2)).sum::<f64>() / (v.len() - 1) as f64).sqrt() / (v.len() as f64).sqrt()
}

/// One honest market: informed traders (30%) with noisy signals of the true
/// probability, noise traders (70%) with log-normal sizes (median 20 shares).
/// Half the orders use 1% slippage, half 5%.
pub fn baseline_run(b: f64, fee: u16, p0: u16, seed: u64, batches: usize, st: &mut BaseStats, audit: &mut Audit) {
    baseline_run_slips(b, fee, p0, seed, batches, &[100, 500], st, audit)
}

/// As `baseline_run`, with each order's slippage drawn uniformly from `slips` (bps).
pub fn baseline_run_slips(b: f64, fee: u16, p0: u16, seed: u64, batches: usize, slips: &[u16], st: &mut BaseStats, audit: &mut Audit) {
    let mut rng = Rng::new(seed);
    let pi = 0.05 + 0.9 * rng.f64();
    let mut m = Market::new(b, p0, fee);
    let traders: Vec<usize> = (0..40).map(|_| m.add_agent(usdc(1_000_000.0))).collect();
    let mut errs = Vec::new();
    let mut fees = 0.0;
    for _ in 0..batches {
        let n = rng.poisson(3.0).min(32) as usize;
        let mut slip_of = Vec::new();
        for _ in 0..n {
            let ag = traders[rng.range(0, traders.len() as u64 - 1) as usize];
            let slip_i = rng.range(0, slips.len() as u64 - 1) as usize;
            let slip = slips[slip_i];
            let p = m.price();
            let (sd, is_buy, shares) = if rng.chance(0.3) {
                let s = (pi + 0.05 * rng.normal()).clamp(0.02, 0.98);
                if (s - p).abs() < 0.01 {
                    continue;
                }
                let target = p + 0.5 * (s - p);
                let mv = shares_to_move(m.st.b, p, target).abs();
                let sz = whole_shares(mv.min(2000.0 * DEC as f64));
                let (want, other) = if s > p { (side::YES, side::NO) } else { (side::NO, side::YES) };
                let held = if other == side::YES { m.accounts[ag].yes } else { m.accounts[ag].no };
                if held >= DEC as i128 {
                    (other, false, (held as u64).min(sz) / DEC * DEC)
                } else {
                    (want, true, sz)
                }
            } else {
                let sd = if rng.chance(0.5) { side::YES } else { side::NO };
                let sz = whole_shares((20.0 * (rng.normal()).exp()).clamp(1.0, 2000.0) * DEC as f64);
                let held = if sd == side::YES { m.accounts[ag].yes } else { m.accounts[ag].no };
                if held >= DEC as i128 && rng.chance(0.4) {
                    (sd, false, (held as u64).min(sz) / DEC * DEC)
                } else {
                    (sd, true, sz)
                }
            };
            let Some((_, _, limit)) = m.quote(sd, is_buy, shares, Some(slip)) else { continue };
            if m.place(ag, sd, is_buy, shares, limit).is_ok() {
                slip_of.push(slip_i);
            }
        }
        let r = m.clear(KEEPER);
        fees += r.creator_fee as f64 / DEC as f64;
        for (i, &si) in slip_of.iter().enumerate() {
            st.orders[si] += 1;
            if !r.filled(i) {
                st.excluded[si] += 1;
            }
        }
        st.volume += (r.clearing.buys_total + r.clearing.sells_total) as f64 / DEC as f64;
        errs.push((m.price() - pi).abs());
    }
    let out = if rng.chance(pi) { outcome::YES } else { outcome::NO };
    m.settle(out);
    let lp = m.creator_pnl();
    st.lp_pnl.push(lp);
    st.lp_fees.push(fees);
    st.err_final.push((m.price() - pi).abs());
    st.err_mean.push(mean(&errs[errs.len() / 2..]));
    audit.take(&m);
}

/// Exclusion rate by slippage setting in honest flow.
pub fn slippage_exclusions(audit: &mut Audit) -> Table {
    let slips = [50u16, 100, 200, 300, 500];
    let mut t = Table::new("slippage_exclusions", &["b", "fee_bps", "excl_0.5pct", "excl_1pct", "excl_2pct", "excl_3pct", "excl_5pct"]);
    for &b in &BS {
        for &fee in &[200u16] {
            let mut st = BaseStats::default();
            for p0 in P0S {
                for s in 0..20 {
                    baseline_run_slips(b, fee, p0, 5000 + s, 200, &slips, &mut st, audit);
                }
            }
            let mut row = vec![f(b, 0), fee.to_string()];
            for k in 0..slips.len() {
                row.push(f(st.excluded[k] as f64 / st.orders[k].max(1) as f64, 4));
            }
            t.push(row);
        }
    }
    t
}

pub fn baseline(seeds: u64, batches: usize, audit: &mut Audit) -> (Table, [f64; 2]) {
    let mut t = Table::new(
        "baseline",
        &["b", "fee_bps", "p0", "LP_PnL_mean", "LP_PnL_se", "LP_PnL_per_b", "LP_fee_income", "volume", "abs_err_final", "abs_err_2nd_half", "excl_rate_1pct", "excl_rate_5pct"],
    );
    let mut excl = [(0u64, 0u64); 2];
    for &b in &BS {
        for &fee in &FEES {
            for &p0 in &P0S {
                let mut st = BaseStats::default();
                for s in 0..seeds {
                    baseline_run(b, fee, p0, 1000 + s, batches, &mut st, audit);
                }
                for k in 0..2 {
                    excl[k].0 += st.excluded[k];
                    excl[k].1 += st.orders[k];
                }
                t.push(vec![
                    f(b, 0),
                    fee.to_string(),
                    f(p0 as f64 / 1e4, 1),
                    f(mean(&st.lp_pnl), 2),
                    f(se(&st.lp_pnl), 2),
                    f(mean(&st.lp_pnl) / b, 4),
                    f(mean(&st.lp_fees), 2),
                    f(st.volume / seeds as f64, 0),
                    f(mean(&st.err_final), 4),
                    f(mean(&st.err_mean), 4),
                    f(st.excluded[0] as f64 / st.orders[0].max(1) as f64, 4),
                    f(st.excluded[1] as f64 / st.orders[1].max(1) as f64, 4),
                ]);
            }
        }
    }
    let rates = [excl[0].0 as f64 / excl[0].1.max(1) as f64, excl[1].0 as f64 / excl[1].1.max(1) as f64];
    (t, rates)
}

// ------------------------------------------------------------------ 2. displacement

fn victim_market(b: f64, p0: u16, fee: u16, v: u64, slip: Option<u16>) -> (Market, usize, usize, u64) {
    let mut m = Market::new(b, p0, fee);
    let victim = m.add_agent(usdc(10.0 * v as f64 + 10.0));
    let attacker = m.add_agent(0);
    let shares = v * DEC;
    let (_, _, limit) = m.quote(side::YES, true, shares, slip).expect("quote");
    m.place(victim, side::YES, true, shares, limit).unwrap();
    (m, victim, attacker, limit)
}

/// Is the victim (order 0) left out when an attacker adds a YES buy of `a` base units?
fn displaces(m: &Market, a: u64) -> bool {
    let mut orders = m.pending_orders();
    orders.push(props::order(side::YES, true, a, a * 2));
    let (mask, _) = clearing::find_mask(&m.st, &orders, m.fee_bps);
    mask & 1 != 0 && mask & 2 == 0
}

/// Smallest whole-share YES buy that pushes the victim out, if any (capped at 100·b).
pub fn min_displacement(m: &Market) -> Option<u64> {
    let cap = m.st.b * 100;
    let mut hi = DEC;
    while !displaces(m, hi) {
        hi *= 2;
        if hi > cap {
            return None;
        }
    }
    let mut lo = (hi / 2 / DEC).max(1) * DEC;
    if displaces(m, lo) {
        return Some(lo);
    }
    while hi - lo > DEC {
        let mid = ((lo + hi) / 2 / DEC) * DEC;
        if displaces(m, mid) { hi = mid } else { lo = mid }
    }
    Some(hi)
}

pub fn displacement(audit: &mut Audit) -> Table {
    let mut t = Table::new(
        "displacement",
        &["b", "fee_bps", "p0", "victim_shares", "victim_over_b", "slippage", "attacker_shares", "attacker_over_b", "attacker_cost_usdc", "cost_per_victim_share", "victim_excluded"],
    );
    for &b in &BS {
        for &fee in &FEES {
            for &p0 in &P0S {
                for &v in &VICTIM_SHARES {
                    for &slip in &SLIPS {
                        let (mut m, _victim, attacker, _) = victim_market(b, p0, fee, v, slip);
                        let a = min_displacement(&m);
                        let row_head = vec![f(b, 0), fee.to_string(), f(p0 as f64 / 1e4, 1), v.to_string(), f(v as f64 / b, 4), slip_name(slip)];
                        match a {
                            None => {
                                let mut r = row_head;
                                r.extend(["never".into(), "-".into(), "-".into(), "-".into(), "false".into()]);
                                t.push(r);
                                let _ = m.clear(KEEPER);
                                audit.take(&m);
                            }
                            Some(a) => {
                                m.fund(attacker, a * 2);
                                let start = m.accounts[attacker].cash;
                                m.place(attacker, side::YES, true, a, a * 2).unwrap();
                                let r1 = m.clear(KEEPER);
                                let excluded = !r1.filled(0);
                                m.place(attacker, side::YES, false, a, 0).unwrap();
                                m.clear(KEEPER);
                                let cost = to_usdc(start - m.accounts[attacker].cash);
                                let mut r = row_head;
                                r.extend([
                                    (a / DEC).to_string(),
                                    f(a as f64 / DEC as f64 / b, 4),
                                    f(cost, 4),
                                    f(cost / v as f64, 5),
                                    excluded.to_string(),
                                ]);
                                t.push(r);
                                audit.take(&m);
                            }
                        }
                    }
                }
            }
        }
    }
    t
}

// ------------------------------------------------------------------ 3/5. ride-along and sandwich

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Variant {
    /// Join the victim's batch on the same side, sell in the next batch.
    RideAlong,
    /// Buy in the batch before (anticipating the victim), sell in the victim's batch.
    FrontSellInto,
    /// Buy in the batch before, sell in the batch after.
    FrontAndBack,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    Outsider,
    /// The attacker also clears every batch (keeps 20% of all fees).
    OutsiderKeeper,
    /// The market creator (receives 80% of fees).
    Creator,
    /// The creator who also clears every batch (gets 100% of fees back).
    CreatorKeeper,
}

pub const ROLES: [Role; 4] = [Role::Outsider, Role::OutsiderKeeper, Role::Creator, Role::CreatorKeeper];
pub const VARIANTS: [Variant; 3] = [Variant::RideAlong, Variant::FrontSellInto, Variant::FrontAndBack];

#[derive(Clone, Debug)]
pub struct AttackOutcome {
    pub pnl: f64,
    pub victim_filled: bool,
    pub victim_paid: f64,
    /// |attacker per-share − victim per-share| when both bought in the same batch.
    pub same_batch_gap: Option<f64>,
}

/// Run one attack of size `a` (base units, 0 = no attack). P&L is the attacker's
/// cash change, minus what the same agent would have gained without attacking
/// (fee income for the creator, keeper rewards).
pub fn run_attack(b: f64, p0: u16, fee: u16, v: u64, slip: Option<u16>, variant: Variant, role: Role, a: u64, audit: &mut Audit) -> AttackOutcome {
    let mut m = Market::new(b, p0, fee);
    let victim = m.add_agent(usdc(2.0 * v as f64 + 10.0));
    let attacker = match role {
        Role::Creator | Role::CreatorKeeper => CREATOR,
        _ => m.add_agent(0),
    };
    let keeper = match role {
        Role::OutsiderKeeper | Role::CreatorKeeper => attacker,
        _ => KEEPER,
    };
    let budget = a.saturating_mul(2) + DEC;
    m.fund(attacker, budget);
    let start = m.accounts[attacker].cash;
    let vs = v * DEC;
    // Victim quotes against the market before any attacker trade.
    let (_, _, vlimit) = m.quote(side::YES, true, vs, slip).unwrap();
    let mut gap = None;
    let vres: Option<(bool, f64)>;
    let record_victim = |r: &BatchResult, vi: usize, ai: Option<usize>, gap: &mut Option<f64>| {
        let filled = r.filled(vi);
        let f = r.clearing.fills[vi];
        if let Some(ai) = ai {
            if filled && r.filled(ai) {
                *gap = Some((r.per_share(vi) - r.per_share(ai)).abs());
            }
        }
        (filled, if filled { to_usdc(f.amount as i128 + f.fee as i128) } else { 0.0 })
    };
    if a == 0 {
        m.place(victim, side::YES, true, vs, vlimit).unwrap();
        let r = m.clear(keeper);
        vres = Some(record_victim(&r, 0, None, &mut gap));
    } else {
        match variant {
            Variant::RideAlong => {
                m.place(victim, side::YES, true, vs, vlimit).unwrap();
                m.place(attacker, side::YES, true, a, a * 2).unwrap();
                let r = m.clear(keeper);
                vres = Some(record_victim(&r, 0, Some(1), &mut gap));
                let held = m.accounts[attacker].yes as u64;
                if held > 0 {
                    m.place(attacker, side::YES, false, held, 0).unwrap();
                    m.clear(keeper);
                }
            }
            Variant::FrontSellInto | Variant::FrontAndBack => {
                m.place(attacker, side::YES, true, a, a * 2).unwrap();
                m.clear(keeper);
                m.place(victim, side::YES, true, vs, vlimit).unwrap();
                let held = m.accounts[attacker].yes as u64;
                if variant == Variant::FrontSellInto {
                    m.place(attacker, side::YES, false, held, 0).unwrap();
                    let r = m.clear(keeper);
                    vres = Some(record_victim(&r, 0, None, &mut gap));
                } else {
                    let r = m.clear(keeper);
                    vres = Some(record_victim(&r, 0, None, &mut gap));
                    m.place(attacker, side::YES, false, held, 0).unwrap();
                    m.clear(keeper);
                }
            }
        }
    }
    assert_eq!(m.accounts[attacker].yes, 0, "attacker should end flat");
    let pnl = to_usdc(m.accounts[attacker].cash - start);
    audit.take(&m);
    let (victim_filled, victim_paid) = vres.unwrap();
    AttackOutcome { pnl, victim_filled, victim_paid, same_batch_gap: gap }
}

pub fn attack_grid(b: f64, v: u64) -> Vec<u64> {
    let mut g: Vec<u64> = Vec::new();
    for k in [0.001, 0.002, 0.005, 0.01, 0.02, 0.03, 0.05, 0.07, 0.1, 0.15, 0.2, 0.3, 0.5, 0.7, 1.0, 1.5, 2.0, 3.0, 5.0, 10.0, 20.0] {
        g.push(whole_shares(k * b * DEC as f64));
    }
    for k in [0.25, 0.5, 1.0, 2.0, 4.0] {
        g.push(whole_shares(k * v as f64 * DEC as f64));
    }
    g.sort();
    g.dedup();
    g
}

#[derive(Clone, Debug)]
pub struct Best {
    pub a: u64,
    pub pnl: f64,
    pub victim_extra: f64,
    pub victim_filled: bool,
}

/// Best attack size for one setting. `victim_extra` is what the victim paid
/// above the no-attack price (NaN if the victim was left out).
pub fn best_attack(b: f64, p0: u16, fee: u16, v: u64, slip: Option<u16>, variant: Variant, role: Role, audit: &mut Audit, max_gap: &mut f64) -> Best {
    let base = run_attack(b, p0, fee, v, slip, variant, role, 0, audit);
    let mut best = Best { a: 0, pnl: 0.0, victim_extra: 0.0, victim_filled: true };
    for a in attack_grid(b, v) {
        let o = run_attack(b, p0, fee, v, slip, variant, role, a, audit);
        if let Some(g) = o.same_batch_gap {
            *max_gap = max_gap.max(g);
        }
        // The attack's own gain: the creator/keeper roles also earn from the victim
        // without attacking, so subtract the no-attack baseline.
        let pnl = o.pnl - base.pnl;
        if pnl > best.pnl {
            best = Best {
                a,
                pnl,
                victim_extra: if o.victim_filled { o.victim_paid - base.victim_paid } else { f64::NAN },
                victim_filled: o.victim_filled,
            };
        }
    }
    best
}

pub fn sandwich(audit: &mut Audit) -> (Table, f64) {
    let mut t = Table::new(
        "sandwich",
        &["b", "fee_bps", "p0", "victim_shares", "victim_over_b", "slippage", "variant", "best_attacker_shares", "best_pnl_usdc", "victim_extra_cost_usdc", "victim_extra_pct", "victim_filled"],
    );
    let mut max_gap = 0.0f64;
    for &b in &BS {
        for &fee in &FEES {
            for &p0 in &P0S {
                for &v in &VICTIM_SHARES {
                    for &slip in &SLIPS {
                        for &var in &VARIANTS {
                            let best = best_attack(b, p0, fee, v, slip, var, Role::Outsider, audit, &mut max_gap);
                            let base = run_attack(b, p0, fee, v, slip, var, Role::Outsider, 0, audit);
                            t.push(vec![
                                f(b, 0),
                                fee.to_string(),
                                f(p0 as f64 / 1e4, 1),
                                v.to_string(),
                                f(v as f64 / b, 4),
                                slip_name(slip),
                                format!("{var:?}"),
                                (best.a / DEC).to_string(),
                                f(best.pnl, 4),
                                f(best.victim_extra, 4),
                                f(100.0 * best.victim_extra / base.victim_paid, 2),
                                best.victim_filled.to_string(),
                            ]);
                        }
                    }
                }
            }
        }
    }
    (t, max_gap)
}

/// Smallest victim size (as a fraction of b) at which some sandwich variant makes
/// money for each role, at p0 = 0.5 and b = 1000.
pub fn creator_thresholds(audit: &mut Audit) -> Table {
    let ratios = [0.002, 0.005, 0.01, 0.02, 0.03, 0.04, 0.06, 0.08, 0.1, 0.12, 0.15, 0.2, 0.25, 0.3, 0.4, 0.5, 0.7, 1.0];
    let mut t = Table::new("creator", &["fee_bps", "slippage", "role", "min_victim_over_b_profitable", "theory_4_x_effective_rate", "pnl_at_v_0.1b", "pnl_at_v_0.3b"]);
    let b = 1000.0;
    let mut gap = 0.0;
    for &fee in &FEES {
        for &slip in &[Some(500u16), None] {
            for &role in &ROLES {
                let mut first = None;
                let mut at = |ratio: f64, audit: &mut Audit| -> f64 {
                    let v = (ratio * b).round().max(1.0) as u64;
                    VARIANTS
                        .iter()
                        .map(|&var| best_attack(b, 5000, fee, v, slip, var, role, audit, &mut gap).pnl)
                        .fold(0.0, f64::max)
                };
                for &r in &ratios {
                    if at(r, audit) > 0.0005 {
                        first = Some(r);
                        break;
                    }
                }
                let eff = match role {
                    Role::Outsider => 1.0,
                    Role::OutsiderKeeper => 0.8,
                    Role::Creator => 0.2,
                    Role::CreatorKeeper => 0.0,
                };
                t.push(vec![
                    fee.to_string(),
                    slip_name(slip),
                    format!("{role:?}"),
                    first.map(|r| f(r, 3)).unwrap_or_else(|| "> 1.0".into()),
                    f(4.0 * fee as f64 / 1e4 * eff, 3),
                    f(at(0.1, audit), 3),
                    f(at(0.3, audit), 3),
                ]);
            }
        }
    }
    t
}

// ------------------------------------------------------------------ 4. capacity spam

/// Real clearing of the two cheapest spam batches. Returns (excluded-spam cost,
/// crossing-spam cost per batch in USDC, fills, excluded) for one market.
pub fn spam_batches(b: f64, p0: u16, fee: u16, role: Role, rounds: usize, audit: &mut Audit) -> (f64, f64, u32, u32) {
    // (a) 32 one-share buys with a 1-base-unit limit: all excluded.
    let mut m = Market::new(b, p0, fee);
    let att = match role {
        Role::Creator | Role::CreatorKeeper => CREATOR,
        _ => m.add_agent(0),
    };
    let keeper = if matches!(role, Role::OutsiderKeeper | Role::CreatorKeeper) { att } else { KEEPER };
    m.fund(att, usdc(1000.0));
    let start = m.accounts[att].cash;
    let mut excluded = 0;
    for _ in 0..rounds {
        for _ in 0..MAX_ORDERS {
            m.place(att, side::YES, true, DEC, 1).unwrap();
        }
        assert!(m.place(att, side::YES, true, DEC, 1).is_err(), "a 33rd order must be refused");
        let r = m.clear(keeper);
        excluded += r.clearing.excluded as u32;
    }
    let cost_a = to_usdc(start - m.accounts[att].cash) / rounds as f64;
    audit.take(&m);
    // (b) 16 one-share buys + 16 one-share sells of YES: all fill, net zero.
    let mut m = Market::new(b, p0, fee);
    let att = match role {
        Role::Creator | Role::CreatorKeeper => CREATOR,
        _ => m.add_agent(0),
    };
    let keeper = if matches!(role, Role::OutsiderKeeper | Role::CreatorKeeper) { att } else { KEEPER };
    m.fund(att, usdc(1000.0));
    m.mint_sets(att, 16 * DEC);
    let p_start = m.price();
    let v0 = m.value(att, p_start);
    let mut filled = 0;
    for _ in 0..rounds {
        for _ in 0..16 {
            m.place(att, side::YES, true, DEC, 2 * DEC).unwrap();
        }
        for _ in 0..16 {
            m.place(att, side::YES, false, DEC, 0).unwrap();
        }
        let r = m.clear(keeper);
        filled += r.clearing.filled as u32;
    }
    let cost_b = (v0 - m.value(att, m.price())) / rounds as f64;
    audit.take(&m);
    (cost_a, cost_b, filled, excluded)
}

pub fn spam_mechanics(audit: &mut Audit) -> Table {
    let mut t = Table::new("spam_mechanics", &["b", "p0", "fee_bps", "role", "excluded_spam_cost_per_batch_usdc", "orders_excluded", "crossing_spam_cost_per_batch_usdc", "orders_filled"]);
    for &b in &[100.0, 10_000.0] {
        for &p0 in &[5000u16, 1000] {
            for &fee in &FEES {
                for &role in &ROLES {
                    let (a, c, fl, ex) = spam_batches(b, p0, fee, role, 20, audit);
                    t.push(vec![f(b, 0), f(p0 as f64 / 1e4, 1), fee.to_string(), format!("{role:?}"), f(a, 6), ex.to_string(), f(c, 6), fl.to_string()]);
                }
            }
        }
    }
    t
}

/// Time-stepped blockage: honest orders arrive (Poisson, `rate` per second); the
/// spammer floods a fraction `duty` of batches (it opens the batch with 32
/// orders in its first slot, so every honest order in that window bounces and
/// retries at the next batch). Returns (mean honest delay s, p95 delay s, batches blocked per hour).
pub fn spam_timeline(batch_slots: u64, rate: f64, duty: f64, hours: f64, seed: u64) -> (f64, f64, f64) {
    let mut rng = Rng::new(seed);
    let slot_s = 0.4;
    let total_slots = (hours * 3600.0 / slot_s) as u64;
    let mut waiting: Vec<f64> = Vec::new(); // arrival times of honest orders not yet in a batch
    let mut delays: Vec<f64> = Vec::new();
    let mut blocked = 0u64;
    let mut slot = 0u64;
    while slot < total_slots {
        // A batch opens at `slot` and collects for `batch_slots` slots.
        let spam = rng.chance(duty);
        if spam {
            blocked += 1;
        }
        let mut room = if spam { 0 } else { MAX_ORDERS };
        for s in slot..slot + batch_slots {
            let t = s as f64 * slot_s;
            let k = rng.poisson(rate * slot_s);
            for _ in 0..k {
                waiting.push(t + rng.f64() * slot_s);
            }
            // retrying orders (arrived earlier) get in first
            let mut i = 0;
            while i < waiting.len() && room > 0 {
                if waiting[i] <= t + slot_s {
                    delays.push(t.max(waiting[i]) - waiting[i]);
                    waiting.remove(i);
                    room -= 1;
                } else {
                    i += 1;
                }
            }
        }
        slot += batch_slots;
    }
    let end = slot as f64 * slot_s;
    for w in waiting {
        delays.push(end - w);
    }
    delays.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let p95 = delays.get(delays.len() * 95 / 100).copied().unwrap_or(0.0);
    (mean(&delays), p95, blocked as f64 / hours)
}

// ------------------------------------------------------------------ 6. resolution race

/// The informed trader's best single buy of YES once YES is certain: returns
/// (shares, trader profit, LP loss) using real clearing. `batches` splits the
/// buy over that many consecutive batches (each myopically optimal).
pub fn race_jump(b: f64, p_pre: u16, fee: u16, batches: usize, audit: &mut Audit) -> (f64, f64, f64) {
    let mut m = Market::new(b, p_pre, fee);
    let tr = m.add_agent(usdc(1e9));
    let start = m.accounts[tr].cash;
    let mut bought = 0u64;
    for _ in 0..batches {
        // Choose the target price p' maximizing shares − cost − fee for this batch.
        let p = m.price();
        let mut best = (0u64, 0.0f64);
        let mut targets: Vec<f64> = (1..=60).map(|i| 1.0 - (1.0 - p) * 0.9f64.powi(i)).collect();
        targets.retain(|&x| x < 0.999_999 && x > p);
        for tp in targets {
            let sh = whole_shares(shares_to_move(m.st.b, p, tp));
            let Some((amt, fe, _)) = m.quote(side::YES, true, sh, None) else { continue };
            let gain = sh as f64 - amt as f64 - fe as f64;
            if gain > best.1 {
                best = (sh, gain);
            }
        }
        if best.0 == 0 {
            break;
        }
        m.place(tr, side::YES, true, best.0, 2 * best.0).unwrap();
        m.clear(KEEPER);
        bought += best.0;
    }
    m.settle(outcome::YES);
    let trader = to_usdc(m.accounts[tr].cash - start);
    let lp = m.creator_pnl();
    audit.take(&m);
    (bought as f64 / DEC as f64, trader, -lp)
}

pub fn race_table(audit: &mut Audit) -> Table {
    let mut t = Table::new("race_jump", &["b", "fee_bps", "p_before", "batches_used", "trader_shares", "trader_profit", "LP_loss", "LP_loss_over_b", "max_loss_b_ln_1_over_p"]);
    for &b in &BS {
        for &fee in &FEES {
            for &p in &P0S {
                for &k in &[1usize, 5] {
                    let (sh, tp, lp) = race_jump(b, p, fee, k, audit);
                    t.push(vec![
                        f(b, 0),
                        fee.to_string(),
                        f(p as f64 / 1e4, 1),
                        k.to_string(),
                        f(sh, 0),
                        f(tp, 2),
                        f(lp, 2),
                        f(lp / b, 4),
                        f((1e4 / p as f64).ln(), 4),
                    ]);
                }
            }
        }
    }
    t
}

/// LP loss vs halt delay D: the informed trader reacts `r` seconds after the
/// outcome is known; an order placed before the halt still clears (clear_batch
/// does not check market status). Returns the fraction of markets where the
/// trader gets in, from a random phase of the batch clock.
pub fn race_delay(d: f64, r_mean: f64, batch_slots: u64, seed: u64, trials: usize) -> f64 {
    let mut rng = Rng::new(seed);
    let mut got_in = 0;
    for _ in 0..trials {
        // reaction time: exponential with mean r_mean, at least one slot
        let r = (-(1.0 - rng.f64()).ln() * r_mean).max(0.4);
        // Halt lands at T + D (+ up to one slot of jitter). The order needs to land before the halt.
        let halt = d + rng.f64() * 0.4;
        // A full batch (32 orders) would bounce the order; ignore (spam covered elsewhere).
        let _phase = rng.range(0, batch_slots.max(1) - 1);
        if r < halt {
            got_in += 1;
        }
    }
    got_in as f64 / trials as f64
}

/// In-play drift: the true probability follows a binary option on a Brownian
/// path over `secs` seconds (π_t = Φ(X_t / sqrt(T − t))), ending at 0 or 1. An
/// arbitrageur sees π_t and trades each batch to it (less the fee); noise
/// traders add flow. Returns (LP P&L, LP fee income, arbitrageur P&L).
pub fn race_drift(b: f64, fee: u16, p0: u16, secs: f64, batch_slots: u64, trade_during: bool, seed: u64, audit: &mut Audit) -> (f64, f64, f64) {
    let mut rng = Rng::new(seed);
    let mut m = Market::new(b, p0, fee);
    let arb = m.add_agent(usdc(1e9));
    let noise: Vec<usize> = (0..10).map(|_| m.add_agent(usdc(1e7))).collect();
    let arb0 = m.accounts[arb].cash;
    let dt = batch_slots as f64 * 0.4;
    let steps = (secs / dt) as usize;
    let p = p0 as f64 / 1e4;
    // X_0 such that Φ(X_0 / sqrt(T)) = p
    let mut x = inv_phi(p) * secs.sqrt();
    let mut fees = 0.0;
    let rate = fee as f64 / 1e4;
    for i in 0..steps {
        x += rng.normal() * dt.sqrt();
        let left = secs - (i + 1) as f64 * dt;
        let pi = if left <= 0.0 { if x > 0.0 { 1.0 } else { 0.0 } } else { phi(x / left.sqrt()) };
        if !trade_during {
            continue;
        }
        // noise
        for _ in 0..rng.poisson(0.5) {
            let ag = noise[rng.range(0, 9) as usize];
            let sd = if rng.chance(0.5) { side::YES } else { side::NO };
            let sz = whole_shares((20.0 * rng.normal().exp()).clamp(1.0, 500.0) * DEC as f64);
            if let Some((_, _, lim)) = m.quote(sd, true, sz, Some(500)) {
                let _ = m.place(ag, sd, true, sz, lim);
            }
        }
        // arbitrage toward π, stopping where the fee eats the edge
        let pm = m.price();
        let pi_c = pi.clamp(0.0005, 0.9995);
        let buy_yes_to = pi_c - rate * pi_c * (1.0 - pi_c);
        let buy_no_to = pi_c + rate * pi_c * (1.0 - pi_c);
        if buy_yes_to > pm + 0.0005 {
            let sh = whole_shares(shares_to_move(m.st.b, pm, buy_yes_to));
            if let Some((_, _, lim)) = m.quote(side::YES, true, sh, Some(200)) {
                let _ = m.place(arb, side::YES, true, sh, lim);
            }
        } else if buy_no_to < pm - 0.0005 {
            let sh = whole_shares(-shares_to_move(m.st.b, pm, buy_no_to));
            if let Some((_, _, lim)) = m.quote(side::NO, true, sh, Some(200)) {
                let _ = m.place(arb, side::NO, true, sh, lim);
            }
        }
        let r = m.clear(KEEPER);
        fees += r.creator_fee as f64 / DEC as f64;
    }
    let out = if x > 0.0 { outcome::YES } else { outcome::NO };
    m.settle(out);
    let lp = m.creator_pnl();
    let a = to_usdc(m.accounts[arb].cash - arb0);
    audit.take(&m);
    (lp, fees, a)
}

pub fn phi(z: f64) -> f64 {
    0.5 * (1.0 + erf(z / std::f64::consts::SQRT_2))
}

fn erf(x: f64) -> f64 {
    // Abramowitz–Stegun 7.1.26
    let t = 1.0 / (1.0 + 0.3275911 * x.abs());
    let y = 1.0 - (((((1.061405429 * t - 1.453152027) * t) + 1.421413741) * t - 0.284496736) * t + 0.254829592) * t * (-x * x).exp();
    if x >= 0.0 { y } else { -y }
}

pub fn inv_phi(p: f64) -> f64 {
    // bisection is plenty here
    let (mut lo, mut hi) = (-10.0, 10.0);
    for _ in 0..100 {
        let mid = 0.5 * (lo + hi);
        if phi(mid) < p { lo = mid } else { hi = mid }
    }
    0.5 * (lo + hi)
}

// ------------------------------------------------------------------ complete-set extraction

/// The victim buys (or, with `victim_sells`, sells) `v` YES shares; in the same
/// batch the attacker sells `a` YES and `a` NO from freshly minted sets (or buys
/// `a` of each and redeems). The attacker ends flat; returns (profit, victim filled, victim paid/received).
pub fn run_set_attack(b: f64, p0: u16, fee: u16, v: u64, slip: Option<u16>, a: u64, victim_sells: bool, audit: &mut Audit) -> (f64, bool, f64) {
    let mut m = Market::new(b, p0, fee);
    let victim = m.add_agent(usdc(2.0 * v as f64 + 10.0));
    let att = m.add_agent(0);
    m.fund(att, 3 * a + DEC);
    let start = m.accounts[att].cash;
    let vs = v * DEC;
    if victim_sells {
        m.mint_sets(victim, vs);
    }
    let (_, _, vlimit) = m.quote(side::YES, !victim_sells, vs, slip).unwrap();
    m.place(victim, side::YES, !victim_sells, vs, vlimit).unwrap();
    if a > 0 {
        if victim_sells {
            m.place(att, side::YES, true, a, a + a / 4 + 1).unwrap();
            m.place(att, side::NO, true, a, a + a / 4 + 1).unwrap();
        } else {
            m.mint_sets(att, a);
            m.place(att, side::YES, false, a, 0).unwrap();
            m.place(att, side::NO, false, a, 0).unwrap();
        }
    }
    let r = m.clear(KEEPER);
    let f0 = r.clearing.fills[0];
    let vpaid = if r.filled(0) { to_usdc(f0.amount as i128 + if victim_sells { -(f0.fee as i128) } else { f0.fee as i128 }) } else { 0.0 };
    let filled = r.filled(0);
    // Unwind whatever is left into sets and redeem.
    let acc = &m.accounts[att];
    let sets = acc.yes.min(acc.no);
    if sets > 0 {
        m.redeem_sets(att, sets as u64);
    }
    let acc = &m.accounts[att];
    let pnl = to_usdc(acc.cash - start) + to_usdc(acc.yes) * m.price() + to_usdc(acc.no) * (1.0 - m.price());
    audit.take(&m);
    (pnl, filled, vpaid)
}

pub fn set_extraction(audit: &mut Audit) -> Table {
    let mut t = Table::new(
        "set_extraction",
        &["b", "fee_bps", "p0", "victim", "victim_shares", "victim_over_b", "slippage", "best_attacker_sets", "best_pnl_usdc", "pnl_pct_of_victim_notional", "victim_loss_usdc", "victim_filled"],
    );
    for &b in &BS {
        for &fee in &FEES {
            for &p0 in &P0S {
                for &v in &VICTIM_SHARES {
                    for &slip in &SLIPS {
                        for &sells in &[false, true] {
                            let (_, _, base_paid) = run_set_attack(b, p0, fee, v, slip, 0, sells, audit);
                            let mut best = (0u64, 0.0f64, true, base_paid);
                            for a in attack_grid(b, v) {
                                let (pnl, filled, paid) = run_set_attack(b, p0, fee, v, slip, a, sells, audit);
                                if pnl > best.1 {
                                    best = (a, pnl, filled, paid);
                                }
                            }
                            let loss = if !best.2 { 0.0 } else if sells { base_paid - best.3 } else { best.3 - base_paid };
                            t.push(vec![
                                f(b, 0),
                                fee.to_string(),
                                f(p0 as f64 / 1e4, 1),
                                if sells { "sells YES".into() } else { "buys YES".into() },
                                v.to_string(),
                                f(v as f64 / b, 4),
                                slip_name(slip),
                                (best.0 / DEC).to_string(),
                                f(best.1, 4),
                                f(100.0 * best.1 / base_paid.max(1e-9), 2),
                                f(loss, 4),
                                best.2.to_string(),
                            ]);
                        }
                    }
                }
            }
        }
    }
    t
}

// ------------------------------------------------------------------ clearing-reserve farming

/// A keeper who places one 1-share order per batch (alternating buy and sell,
/// so it stays flat) to give the batch a fill, then clears it and collects the
/// clearing reward. Returns the farmer's profit per batch (USDC).
pub fn reserve_farming(b: f64, fee: u16, order_fee: u64, reward: u64, rounds: usize, audit: &mut Audit) -> f64 {
    let mut m = Market::new(b, 5000, fee).with_order_fee(order_fee).with_clear_reward(reward, reward * rounds as u64 * 2);
    let farmer = m.add_agent(usdc(1000.0));
    m.mint_sets(farmer, DEC);
    let v0 = m.value(farmer, m.price());
    for i in 0..rounds {
        if i % 2 == 0 {
            m.place(farmer, side::YES, true, DEC, 2 * DEC).unwrap();
        } else {
            m.place(farmer, side::YES, false, DEC, 0).unwrap();
        }
        m.clear(farmer);
    }
    let pnl = (m.value(farmer, m.price()) - v0) / rounds as f64;
    audit.take(&m);
    pnl
}

// ------------------------------------------------------------------ free displacement with a doomed order

/// A YES-buy victim; the attacker adds a NO sell of `a` shares (from minted
/// sets) whose limit can never be met (it asks 1.0 per share). The sell pushes
/// the batch's YES price up; if the YES-buy group is trimmed before the NO-sell
/// group is looked at, the victim is left out and the attacker's order is then
/// left out too: refunded, no trading fee. Returns whether the victim was left
/// out under (current, readmit) for a given `a`.
pub fn doomed_displaces(m: &Market, a: u64) -> (bool, bool) {
    let mut orders = m.pending_orders();
    orders.push(props::order(side::NO, false, a, a));
    let cur = props::find(props::Impl::Current, &m.st, &orders, m.fee_bps).mask;
    let fix = props::find(props::Impl::Readmit, &m.st, &orders, m.fee_bps).mask;
    (cur & 1 != 0, fix & 1 != 0)
}

pub fn doomed_displacement(audit: &mut Audit) -> Table {
    let mut t = Table::new(
        "doomed_displacement",
        &["b", "fee_bps", "p0", "victim_shares", "slippage", "doomed_NO_sell_shares", "attacker_cost_usdc", "attacker_fills", "victim_left_out_current", "victim_left_out_with_readmit"],
    );
    for &b in &BS {
        for &fee in &FEES {
            for &p0 in &P0S {
                for &v in &VICTIM_SHARES {
                    for &slip in &SLIPS {
                        let (mut m, _victim, attacker, _) = victim_market(b, p0, fee, v, slip);
                        // smallest a (doubling then bisection) that leaves the victim out
                        let cap = m.st.b * 100;
                        let mut hi = DEC;
                        while !doomed_displaces(&m, hi).0 && hi <= cap {
                            hi *= 2;
                        }
                        let head = vec![f(b, 0), fee.to_string(), f(p0 as f64 / 1e4, 1), v.to_string(), slip_name(slip)];
                        if hi > cap {
                            let mut r = head;
                            r.extend(["never".into(), "-".into(), "-".into(), "false".into(), "false".into()]);
                            t.push(r);
                            m.clear(KEEPER);
                            audit.take(&m);
                            continue;
                        }
                        let mut lo = (hi / 2 / DEC).max(1) * DEC;
                        if !doomed_displaces(&m, lo).0 {
                            while hi - lo > DEC {
                                let mid = (lo + hi) / 2 / DEC * DEC;
                                if doomed_displaces(&m, mid).0 { hi = mid } else { lo = mid }
                            }
                        } else {
                            hi = lo;
                        }
                        let a = hi;
                        let (_, fixed_out) = doomed_displaces(&m, a);
                        // Execute through the real clearing and ledger.
                        m.fund(attacker, a);
                        m.mint_sets(attacker, a);
                        let start = m.value(attacker, 0.5) ;
                        m.place(attacker, side::NO, false, a, a).unwrap();
                        let r = m.clear(KEEPER);
                        m.redeem_sets(attacker, a);
                        let cost = start - m.value(attacker, 0.5);
                        let mut row = head;
                        row.extend([
                            (a / DEC).to_string(),
                            f(cost, 6),
                            (r.clearing.filled as usize - usize::from(r.filled(0))).to_string(),
                            (!r.filled(0)).to_string(),
                            fixed_out.to_string(),
                        ]);
                        t.push(row);
                        audit.take(&m);
                    }
                }
            }
        }
    }
    t
}
