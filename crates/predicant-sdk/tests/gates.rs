//! Release gates from the external literature review (§4, §6, §9), run
//! against the compiled program in LiteSVM.
//!
//!   gate 1  exact execution replay of cross-batch sandwiches, swept over a grid
//!   gate 2  admission and censorship: permutations, the 32-order cap, stuffing,
//!           stale refunds
//!   gate 3  resolution scenarios for web-proof markets
//!
//! Invariants are assertions; everything else is printed as tables:
//!   cargo test -p predicant-sdk --test gates -- --nocapture --test-threads=1
//!
//! What this does not show: it is one process, one simulated validator. There
//! is no network ordering, no priority fees, no leader that drops or reorders
//! transactions, no competing traders reacting. Slot and second clocks are
//! set by the test. See docs/RELEASE-GATES.md.

mod common;

use std::collections::HashMap;

use anchor_lang::prelude::Pubkey;
use anchor_lang::solana_program::instruction::Instruction;
use common::*;
use k256::ecdsa::SigningKey;
use predicant_sdk::ix::{self, MarketKeys};
use predicant_sdk::lmsr;
use predicant_sdk::witness::{address_of, registration_proof, sign_statement};
use predicant_sdk::{
    clearing, feeds, order_state, outcome, pda, side, status, web_result, Batch, Cmp, EventSpec, JsonGuard,
    JsonSelect, JsonTest, MarketParams, Order, Rule, Sighting, WebCheck, WebMode, WebStatement, TOKEN_PROGRAM,
};
use solana_keypair::Keypair;
use solana_signer::Signer;

// ====================================================================== shared

fn usd(x: i128) -> String {
    format!("{:+.6}", x as f64 / USDC as f64)
}

fn usd0(x: i128) -> String {
    format!("{:.6}", x as f64 / USDC as f64)
}

/// The largest buy limit the program accepts for `shares` (place_order).
fn max_limit(shares: u64) -> u64 {
    shares + shares / 50 + 1
}

fn sol_feed() -> [u8; 32] {
    feeds::by_symbol("SOL/USD").unwrap().id()
}

fn price_spec() -> EventSpec {
    EventSpec {
        version: 1,
        rule: sol_price_rule(predicant_sdk::PriceTest::Level { cmp: Cmp::Gte, level: 100 * 100_000_000 }),
        close_ts: NOW + 86_400,
    }
}

fn price_params(b: u64, fee_bps: u16, order_fee: u64, clear_reward: u64) -> MarketParams {
    MarketParams {
        b,
        initial_price_bps: 5000,
        fee_bps,
        batch_slots: 5,
        challenge_slots: predicant::instructions::create_market::MIN_PRICE_CHALLENGE_SLOTS,
        keeper_bounty: USDC,
        max_vault: 0,
        witness_fee: 0,
        clear_reward,
        clear_reserve: clear_reward * 1_000,
        order_fee,
    }
}

/// A price market on a fresh validator, with a neutral keeper and a relayer
/// that pushes claims.
struct Mkt {
    h: H,
    k: MarketKeys,
    creator: Keypair,
    keeper: Keypair,
    relayer: Keypair,
}

impl Mkt {
    fn new(p: &MarketParams) -> Mkt {
        let mut h = H::new();
        let creator = h.user(10_000_000 * USDC);
        let keeper = h.user(0);
        let relayer = h.user(0);
        let usdc = h.usdc;
        let _ = usdc;
        let k = h.open_market(&creator, &price_spec(), p, 72 * 100_000_000);
        Mkt { h, k, creator, keeper, relayer }
    }

    /// The batch a new order lands in (the program's own rule in place_order).
    fn open_batch_id(&self) -> u64 {
        let m = self.h.market(&self.k.market);
        if m.open_batch_live && self.h.slot() < m.open_batch_close_slot {
            m.next_batch_id - 1
        } else {
            m.next_batch_id
        }
    }

    fn try_place(&mut self, who: &Keypair, sd: u8, buy: bool, shares: u64, limit: u64) -> Result<u64, String> {
        let id = self.open_batch_id();
        let i = ix::place_order(&self.k, &who.pubkey(), id, sd, buy, shares, limit);
        match self.h.send(&[i], who, &[]) {
            Ok(_) => Ok(id),
            Err(e) => Err(e.meta.logs.join("\n")),
        }
    }

    fn place(&mut self, who: &Keypair, sd: u8, buy: bool, shares: u64, limit: u64) -> u64 {
        self.try_place(who, sd, buy, shares, limit).unwrap_or_else(|l| panic!("place_order failed:\n{l}"))
    }

    fn ensure_ata(&mut self, owner: &Keypair) {
        let (mint, prog) = (self.k.collateral_mint, self.k.collateral_program);
        self.h.ok(&[ix::create_ata_idempotent(&owner.pubkey(), &owner.pubkey(), &mint, &prog)], owner, &[]);
    }

    /// Wait for the batch to close, clear it. Returns the cleared batch and the
    /// compute units the clear used.
    fn clear(&mut self, keeper: &Keypair, id: u64) -> (Batch, u64) {
        let b = self.h.batch(&self.k.market, id);
        let s = self.h.slot();
        if s < b.close_slot {
            self.h.warp(b.close_slot - s);
        }
        self.ensure_ata(keeper);
        let meta = self.h.ok(&[ix::clear_batch(&self.k, &keeper.pubkey(), id)], keeper, &[]);
        (self.h.batch(&self.k.market, id), meta.compute_units_consumed)
    }

    fn claim_all(&mut self, id: u64) {
        let b = self.h.batch(&self.k.market, id);
        let r = self.relayer.insecure_clone();
        for (i, o) in b.orders.iter().enumerate() {
            if o.state == order_state::FILLED || o.state == order_state::EXCLUDED {
                self.h.ok(&[ix::claim_order(&self.k, &r.pubkey(), id, i as u8, &o.owner, o.side)], &r, &[]);
            }
        }
    }

    fn yes_of(&self, owner: &Pubkey) -> u64 {
        self.h.token_balance(&pda::outcome_ata(owner, &self.k.yes_mint))
    }

    fn no_of(&self, owner: &Pubkey) -> u64 {
        self.h.token_balance(&pda::outcome_ata(owner, &self.k.no_mint))
    }

    /// What the liquidity provider (creator) holds or will get back: its own
    /// collateral, the fee vault, the vault (liabilities are equal across the
    /// scenarios compared) and the unspent clearing reserve.
    fn lp_wealth(&self) -> i128 {
        let m = self.h.market(&self.k.market);
        self.h.usdc_of(&self.creator.pubkey()) as i128
            + self.h.token_balance(&pda::fee_vault(&self.k.market)) as i128
            + self.h.token_balance(&pda::vault(&self.k.market)) as i128
            + m.clear_budget as i128
    }

    fn lamports(&self, who: &Pubkey) -> u64 {
        self.h.svm.get_balance(who).unwrap_or(0)
    }
}

fn opening_state(b: u64) -> lmsr::State {
    let (q_yes, q_no, _) = lmsr::opening(b, 5000);
    lmsr::State { q_yes, q_no, b }
}

fn order(sd: u8, buy: bool, shares: u64, limit: u64) -> Order {
    Order { owner: Pubkey::new_unique(), side: sd, is_buy: buy, shares, limit, state: order_state::PENDING, amount: 0, fee: 0 }
}

/// Cost plus fee of a lone YES buy of `shares` at the opening state (the
/// program's own clearing code).
fn quote_alone(b: u64, fee_bps: u16, shares: u64) -> u64 {
    let c = clearing::clear(&opening_state(b), &[order(side::YES, true, shares, max_limit(shares))], 0, fee_bps).unwrap();
    c.fills[0].amount + c.fills[0].fee
}

/// Victim limit for a slippage tolerance in bps (None: the most the program accepts).
fn victim_limit(b: u64, fee_bps: u16, shares: u64, slip_bps: Option<u64>) -> u64 {
    let q = quote_alone(b, fee_bps, shares);
    match slip_bps {
        Some(s) => (q + (q * s).div_ceil(10_000)).min(max_limit(shares)),
        None => max_limit(shares),
    }
}

// ====================================================================== gate 1

#[derive(Clone, Copy, Debug, PartialEq)]
enum Variant {
    /// The review's sequence: attacker buys in N, victim buys in N+1, attacker
    /// sells in N+2. Needs advance knowledge of the victim's order.
    Across3,
    /// Attacker buys in N, then sells into the victim's batch N+1.
    Across2,
    /// The victim's order has landed in a collecting batch (public on-chain);
    /// the attacker joins that batch with a buy and sells in the next one.
    Join,
}

impl Variant {
    fn name(&self) -> &'static str {
        match self {
            Variant::Across3 => "across-3",
            Variant::Across2 => "across-2",
            Variant::Join => "join",
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct Roles {
    clears: bool,
    lp: bool,
}

const TRADER: Roles = Roles { clears: false, lp: false };

#[derive(Clone, Copy, Debug, PartialEq)]
enum Exit {
    SellYes,
    BuyNoThenMerge,
}

#[derive(Clone, Copy, Debug)]
struct Setup {
    b: u64,
    fee_bps: u16,
    order_fee: u64,
    clear_reward: u64,
}

impl Setup {
    fn params(&self) -> MarketParams {
        price_params(self.b, self.fee_bps, self.order_fee, self.clear_reward)
    }
}

/// A sandwich in progress: tracks the attacker's fills and the victim's.
struct Sand {
    m: Mkt,
    attacker: Keypair,
    victim: Keypair,
    clearer: Keypair,
    roles: Roles,
    a_start: i128,
    v_start: u64,
    a_sol_start: u64,
    /// Attacker's collateral in minus out from fills (before trading fees), sets included.
    a_gross: i128,
    a_trade_fees: i128,
    a_orders: u64,
    victim_fill: Option<(u8, u64, u64)>,
}

impl Sand {
    fn new(s: &Setup, roles: Roles) -> Sand {
        let mut m = Mkt::new(&s.params());
        let attacker = if roles.lp { m.creator.insecure_clone() } else { m.h.user(10_000_000 * USDC) };
        let victim = m.h.user(10_000_000 * USDC);
        let clearer = if roles.clears { attacker.insecure_clone() } else { m.keeper.insecure_clone() };
        let a_start = if roles.lp { m.lp_wealth() } else { m.h.usdc_of(&attacker.pubkey()) as i128 };
        let v_start = m.h.usdc_of(&victim.pubkey());
        let a_sol_start = m.lamports(&attacker.pubkey());
        Sand { m, attacker, victim, clearer, roles, a_start, v_start, a_sol_start, a_gross: 0, a_trade_fees: 0, a_orders: 0, victim_fill: None }
    }

    fn attacker_order(&mut self, sd: u8, buy: bool, shares: u64, limit: u64) -> u64 {
        self.a_orders += 1;
        let a = self.attacker.insecure_clone();
        self.m.place(&a, sd, buy, shares, limit)
    }

    fn victim_order(&mut self, shares: u64, limit: u64) -> u64 {
        let v = self.victim.insecure_clone();
        self.m.place(&v, side::YES, true, shares, limit)
    }

    fn run(&mut self, id: u64) {
        let c = self.clearer.insecure_clone();
        let (b, _) = self.m.clear(&c, id);
        let (a, v) = (self.attacker.pubkey(), self.victim.pubkey());
        for o in b.orders.iter() {
            if o.owner == a && o.state == order_state::FILLED {
                self.a_gross += if o.is_buy { -(o.amount as i128) } else { o.amount as i128 };
                self.a_trade_fees += o.fee as i128;
            }
            if o.owner == v {
                self.victim_fill = Some((o.state, o.amount, o.fee));
            }
        }
        self.m.claim_all(id);
    }

    /// Unwind whatever YES the attacker holds, in the next batch.
    fn exit(&mut self, how: Exit, pieces: u64) {
        let a = self.attacker.pubkey();
        let held = self.m.yes_of(&a);
        if held == 0 {
            return;
        }
        let piece = held / pieces;
        let mut id = 0;
        match how {
            Exit::SellYes => {
                for i in 0..pieces {
                    let sh = if i + 1 == pieces { held - piece * (pieces - 1) } else { piece };
                    id = self.attacker_order(side::YES, false, sh, 0);
                }
                self.run(id);
            }
            Exit::BuyNoThenMerge => {
                id = self.attacker_order(side::NO, true, held, max_limit(held));
                self.run(id);
                let got = self.m.no_of(&a).min(held);
                let att = self.attacker.insecure_clone();
                self.m.h.ok(&[ix::sets(&self.m.k, &a, got, false)], &att, &[]);
                self.a_gross += got as i128;
            }
        }
    }

    fn attacker_net(&self) -> i128 {
        let now = if self.roles.lp { self.m.lp_wealth() } else { self.m.h.usdc_of(&self.attacker.pubkey()) as i128 };
        now - self.a_start
    }

    fn victim_paid(&self) -> u64 {
        self.v_start - self.m.h.usdc_of(&self.victim.pubkey())
    }
}

/// The victim alone: what it pays, its fill, and what the LP ends with.
#[derive(Clone, Copy, Debug)]
struct Base {
    paid: u64,
    amount: u64,
    lp: i128,
}

fn baseline(s: &Setup, shares: u64, limit: u64) -> Base {
    let mut w = Sand::new(s, TRADER);
    let id = w.victim_order(shares, limit);
    w.run(id);
    let (st, amount, _) = w.victim_fill.unwrap();
    assert_eq!(st, order_state::FILLED, "the victim's own quote must fill alone");
    Base { paid: w.victim_paid(), amount, lp: w.m.lp_wealth() }
}

#[derive(Clone, Debug)]
struct Row {
    variant: &'static str,
    b: u64,
    a: u64,
    v: u64,
    slip: Option<u64>,
    fee_bps: u16,
    victim_filled: bool,
    alone_paid: u64,
    victim_extra: i128,
    victim_extra_prefee: i128,
    attacker_net: i128,
    attacker_gross: i128,
    lp_delta: i128,
    attacker_sol: u64,
    /// Batches with a fill that exist only because of the attacker (each pays
    /// the clearer the clearing reward from the LP's reserve).
    extra_batches: i128,
    clear_reward: u64,
}

fn slip_name(s: Option<u64>) -> String {
    match s {
        Some(b) => format!("{:.1}%", b as f64 / 100.0),
        None => "max".into(),
    }
}

#[allow(clippy::too_many_arguments)]
fn sandwich(
    variant: Variant,
    s: &Setup,
    roles: Roles,
    a: u64,
    a_limit: u64,
    v: u64,
    slip: Option<u64>,
    exit: Exit,
    pieces: u64,
    base: &Base,
) -> Row {
    let limit = victim_limit(s.b, s.fee_bps, v, slip);
    let mut w = Sand::new(s, roles);
    let buy = |w: &mut Sand| {
        let piece = a / pieces;
        let mut id = 0;
        for i in 0..pieces {
            let sh = if i + 1 == pieces { a - piece * (pieces - 1) } else { piece };
            let lim = if pieces == 1 { a_limit } else { max_limit(sh) };
            id = w.attacker_order(side::YES, true, sh, lim);
        }
        id
    };
    match variant {
        Variant::Across3 => {
            let id = buy(&mut w);
            w.run(id);
            let id = w.victim_order(v, limit);
            w.run(id);
            w.exit(exit, pieces);
        }
        Variant::Across2 => {
            let id = buy(&mut w);
            w.run(id);
            let id = w.victim_order(v, limit);
            let held = w.m.yes_of(&w.attacker.pubkey());
            let piece = held / pieces;
            for i in 0..pieces {
                let sh = if i + 1 == pieces { held - piece * (pieces - 1) } else { piece };
                assert_eq!(w.attacker_order(side::YES, false, sh, 0), id);
            }
            w.run(id);
        }
        Variant::Join => {
            let id = w.victim_order(v, limit);
            assert_eq!(buy(&mut w), id, "the attacker joins the victim's batch");
            w.run(id);
            w.exit(exit, pieces);
        }
    }
    let (st, amount, _) = w.victim_fill.unwrap();
    let filled = st == order_state::FILLED;
    let paid = w.victim_paid();
    // Money invariant: the victim never pays more than its limit plus the placement fee.
    assert!(paid <= limit + s.order_fee, "victim paid {paid} > limit {limit} + order fee");
    if !filled {
        assert_eq!(paid, s.order_fee, "an excluded victim is refunded all but the placement fee");
    }
    // An LP-attacker is compared with the LP's own position when the books end
    // equal: against the baseline when the victim filled, against its start
    // when the victim was refunded (the market is back where it started).
    let attacker_net = match (roles.lp, filled) {
        (true, true) => w.m.lp_wealth() - base.lp,
        _ => w.attacker_net(),
    };
    let attacker_sol = w.a_sol_start.saturating_sub(w.m.lamports(&w.attacker.pubkey()));
    Row {
        variant: variant.name(),
        b: s.b,
        a,
        v,
        slip,
        fee_bps: s.fee_bps,
        victim_filled: filled,
        alone_paid: base.paid,
        victim_extra: if filled { paid as i128 - base.paid as i128 } else { 0 },
        victim_extra_prefee: if filled { amount as i128 - base.amount as i128 } else { 0 },
        attacker_net,
        attacker_gross: w.a_gross,
        lp_delta: w.m.lp_wealth() - base.lp,
        attacker_sol,
        extra_batches: if variant == Variant::Across3 { 2 } else { 1 },
        clear_reward: s.clear_reward,
    }
}

fn print_rows(title: &str, rows: &[Row]) {
    println!("\n{title}");
    println!(
        "| variant | b | attacker A | victim V | slippage | fee bps | victim fills | victim alone pays | victim extra | attacker net | attacker profitable |"
    );
    println!("|---|---|---|---|---|---|---|---|---|---|---|");
    for r in rows {
        println!(
            "| {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} |",
            r.variant,
            r.b / USDC,
            r.a / USDC,
            r.v / USDC,
            slip_name(r.slip),
            r.fee_bps,
            if r.victim_filled { "yes" } else { "no (refunded)" },
            usd0(r.alone_paid as i128),
            if r.victim_filled { usd(r.victim_extra) } else { "n/a".into() },
            usd(r.attacker_net),
            if r.attacker_net > 0 { "YES" } else { "no" }
        );
    }
}

/// The grid: liquidity, attacker size, victim size, victim slippage, fee rate.
const GRID_B: [u64; 3] = [10, 100, 1_000];
const GRID_A: [(u64, u64); 3] = [(1, 10), (1, 2), (1, 1)]; // A = b · num/den
const GRID_V: [(u64, u64); 2] = [(1, 10), (1, 1)]; // V = b · num/den
const GRID_SLIP: [Option<u64>; 4] = [Some(50), Some(200), Some(500), None];
const GRID_FEE: [u16; 3] = [0, 200, 700];

fn grid(variant: Variant) -> Vec<Row> {
    let mut rows = Vec::new();
    let mut bases: HashMap<(u64, u64, u16, u64), Base> = HashMap::new();
    for b_usd in GRID_B {
        let b = b_usd * USDC;
        for fee_bps in GRID_FEE {
            let s = Setup { b, fee_bps, order_fee: USDC / 100, clear_reward: USDC / 100 };
            for (vn, vd) in GRID_V {
                let v = b * vn / vd;
                for slip in GRID_SLIP {
                    let limit = victim_limit(b, fee_bps, v, slip);
                    let base = *bases.entry((b, v, fee_bps, limit)).or_insert_with(|| baseline(&s, v, limit));
                    for (an, ad) in GRID_A {
                        let a = b * an / ad;
                        let r = sandwich(variant, &s, TRADER, a, max_limit(a), v, slip, Exit::SellYes, 1, &base);
                        rows.push(r);
                    }
                }
            }
        }
    }
    rows
}

fn check_grid_invariants(rows: &[Row], order_fee: u64) {
    let mut worst_rounding = 0i128;
    for r in rows {
        if r.victim_filled {
            // The LP loses nothing to the sandwich itself (it gains fees and
            // rounding); at most it pays one clearing reward per extra batch.
            assert!(r.lp_delta >= -r.extra_batches * r.clear_reward as i128 - 2, "LP lost {} in {:?}", r.lp_delta, r);
            // Zero-sum before fees: the market ends at the same state, so the
            // attacker's gross gain is the victim's extra cost, up to rounding
            // the market keeps.
            let d = r.victim_extra_prefee - r.attacker_gross;
            assert!((0..=8).contains(&d), "victim extra {} vs attacker gross {} in {:?}", r.victim_extra_prefee, r.attacker_gross, r);
            worst_rounding = worst_rounding.max(d);
        } else {
            // Without the victim's fill the attacker's round trip can't profit.
            assert!(r.attacker_net < 0, "attacker profited with the victim excluded: {r:?}");
        }
        let _ = order_fee;
    }
    println!("largest rounding kept by the market (victim extra − attacker gross, base units): {worst_rounding}");
}

fn summarize(rows: &[Row]) {
    println!("\n| variant | slippage | fee bps | runs | victim excluded | attacker profitable | max attacker net | max victim extra (as % of alone) |");
    println!("|---|---|---|---|---|---|---|---|");
    let variant = rows[0].variant;
    for slip in GRID_SLIP {
        for fee in GRID_FEE {
            let sel: Vec<&Row> = rows.iter().filter(|r| r.slip == slip && r.fee_bps == fee).collect();
            if sel.is_empty() {
                continue;
            }
            let excl = sel.iter().filter(|r| !r.victim_filled).count();
            let prof = sel.iter().filter(|r| r.attacker_net > 0).count();
            let best = sel.iter().map(|r| r.attacker_net).max().unwrap();
            let worst_pct = sel
                .iter()
                .map(|r| r.victim_extra as f64 / r.alone_paid as f64 * 100.0)
                .fold(f64::MIN, f64::max);
            println!(
                "| {} | {} | {} | {} | {} | {} | {} | {:.2}% |",
                variant,
                slip_name(slip),
                fee,
                sel.len(),
                excl,
                prof,
                usd(best),
                worst_pct
            );
        }
    }
}

/// The review's §4 example, by the idealized continuous model (no rounding):
/// LMSR with b = 10 at 0.50, fee 0.02 · shares · p · (1 − p).
fn review_model(b: f64, a: f64, v: f64, rate: f64) -> (f64, f64) {
    let c = |q: f64| b * ((q / b).exp() + 1.0).ln();
    let fee = |cost: f64, sh: f64| rate * sh * (cost / sh) * (1.0 - cost / sh);
    let buy_a = c(a) - c(0.0);
    let victim = c(a + v) - c(a);
    let sell_a = c(a + v) - c(v);
    let alone = c(v) - c(0.0);
    let attacker = sell_a - buy_a - fee(buy_a, a) - fee(sell_a, a);
    let victim_extra = (victim + fee(victim, v)) - (alone + fee(alone, v));
    (attacker, victim_extra)
}

#[test]
fn g1_review_example_replayed_exactly() {
    // b = 10, opening 0.50, fee rate 0.02; attacker buys 5 YES, victim buys 10
    // in the next batch, attacker sells 5 in the batch after.
    let (b, a, v) = (10 * USDC, 5 * USDC, 10 * USDC);
    let (model_attacker, model_victim) = review_model(10.0, 5.0, 10.0, 0.02);
    println!("\nG1.0 review example (b=10, p0=0.50, fee rate 0.02, A=5, V=10, victim limit = program max)");
    println!("| run | attacker net | victim extra | victim fills | attacker SOL spent (lamports: tx fees + account rent) |");
    println!("|---|---|---|---|---|");
    println!("| review's idealized model (f64, no rounding) | {:+.6} | {:+.6} | yes | - |", model_attacker, model_victim);
    for (label, order_fee, clear_reward, roles) in [
        ("program, placement fee 0.01", USDC / 100, USDC / 100, TRADER),
        ("program, placement fee 0.01, attacker also clears", USDC / 100, USDC / 100, Roles { clears: true, lp: false }),
    ] {
        let s = Setup { b, fee_bps: 200, order_fee, clear_reward };
        let base = baseline(&s, v, max_limit(v));
        let r = sandwich(Variant::Across3, &s, roles, a, max_limit(a), v, None, Exit::SellYes, 1, &base);
        println!("| {label} | {} | {} | {} | {} |", usd(r.attacker_net), usd(r.victim_extra), if r.victim_filled { "yes" } else { "no" }, r.attacker_sol);
        if !roles.clears {
            // The program reproduces the idealized arithmetic to within
            // rounding, once the attacker's two placement fees are added back
            // (every order pays one; the victim's is in the baseline too).
            let net = r.attacker_net + 2 * order_fee as i128;
            assert!((net as f64 / 1e6 - model_attacker).abs() < 0.000_05, "{net} vs {model_attacker}");
            assert!((r.victim_extra as f64 / 1e6 - model_victim).abs() < 0.000_05, "{} vs {model_victim}", r.victim_extra);
        }
    }

    // Claim delivery precedes the sale: tokens from batch N can't be sold
    // until that order is claimed (by anyone).
    let s = Setup { b, fee_bps: 200, order_fee: USDC / 100, clear_reward: 0 };
    let mut w = Sand::new(&s, TRADER);
    let id = w.attacker_order(side::YES, true, a, max_limit(a));
    let k = w.m.keeper.insecure_clone();
    w.m.clear(&k, id);
    let att = w.attacker.insecure_clone();
    assert!(w.m.try_place(&att, side::YES, false, a, 0).is_err(), "selling before the claim must fail");
    w.m.claim_all(id);
    assert!(w.m.try_place(&att, side::YES, false, a, 0).is_ok());
}

fn run_grid(variant: Variant) {
    let rows = grid(variant);
    check_grid_invariants(&rows, USDC / 100);
    print_rows(&format!("G1 grid, {} (placement fee 0.01, attacker is a trader only)", variant.name()), &rows);
    summarize(&rows);
}

#[test]
fn g1_grid_across3() {
    run_grid(Variant::Across3);
}

#[test]
fn g1_grid_across2() {
    run_grid(Variant::Across2);
}

#[test]
fn g1_grid_join() {
    run_grid(Variant::Join);
}

/// Join with the largest attacker size that still lets the victim fill, the
/// attacker's per-share limit no looser than the victim's (so if the batch
/// breaks the victim's limit the attacker's order is dropped too).
fn largest_join(b: u64, fee_bps: u16, v: u64, limit: u64) -> Option<(u64, u64)> {
    let st = opening_state(b);
    let att_limit = |a: u64| ((limit as u128 * a as u128 / v as u128) as u64).min(max_limit(a));
    let fills = |a: u64| {
        let orders = [order(side::YES, true, v, limit), order(side::YES, true, a, att_limit(a))];
        clearing::find_mask(&st, &orders, fee_bps).0 == 0
    };
    if !fills(USDC) {
        return None;
    }
    let (mut lo, mut hi) = (1u64, 50 * b / USDC);
    while lo < hi {
        let mid = (lo + hi).div_ceil(2);
        if fills(mid * USDC) {
            lo = mid;
        } else {
            hi = mid - 1;
        }
    }
    Some((lo * USDC, att_limit(lo * USDC)))
}

#[test]
fn g1_grid_join_at_largest_safe_size() {
    let mut rows = Vec::new();
    let mut none = 0;
    let mut capped = 0;
    for b_usd in GRID_B {
        let b = b_usd * USDC;
        for fee_bps in GRID_FEE {
            let s = Setup { b, fee_bps, order_fee: USDC / 100, clear_reward: USDC / 100 };
            for (vn, vd) in GRID_V {
                let v = b * vn / vd;
                for slip in GRID_SLIP {
                    let limit = victim_limit(b, fee_bps, v, slip);
                    let Some((a, a_limit)) = largest_join(b, fee_bps, v, limit) else {
                        none += 1;
                        println!("join-max: b={b_usd} fee={fee_bps} V={} slip={}: not even 1 share fits", v / USDC, slip_name(slip));
                        continue;
                    };
                    // One order is at most MAX_ORDER_SHARES; keep the per-share limit.
                    let max = predicant::clearing::MAX_ORDER_SHARES;
                    let (a, a_limit) = if a > max {
                        capped += 1;
                        (max, (a_limit as u128 * max as u128 / a as u128) as u64)
                    } else {
                        (a, a_limit)
                    };
                    let base = baseline(&s, v, limit);
                    let mut r = sandwich(Variant::Join, &s, TRADER, a, a_limit, v, slip, Exit::SellYes, 1, &base);
                    r.variant = "join-max";
                    assert!(r.victim_filled, "chosen size must let the victim fill: {r:?}");
                    rows.push(r);
                }
            }
        }
    }
    check_grid_invariants(&rows, USDC / 100);
    print_rows("G1 grid, join at the largest size the victim's limit allows (attacker limit tied/stricter per share)", &rows);
    summarize(&rows);
    println!("cases where not even one share fits: {none}");
    println!("cases where the attacker was capped at the order size limit: {capped}");
}

#[test]
fn g1_self_trading_roles() {
    // The attacker as trader only; trader + clearer; and market creator (LP) +
    // trader + clearer, who gets back the trading fees (its own and the
    // victim's) and funds its own clearing rewards.
    println!("\nG1.R roles (join variant, A = b/2, V = b, placement fee 0.01, clearing reward 0.01)");
    println!("| b | fee bps | slippage | roles | victim fills | victim extra | attacker net (all roles) |");
    println!("|---|---|---|---|---|---|---|");
    for b_usd in [10u64, 100] {
        let b = b_usd * USDC;
        for fee_bps in [200u16, 700] {
            let s = Setup { b, fee_bps, order_fee: USDC / 100, clear_reward: USDC / 100 };
            for slip in [Some(200u64), None] {
                let (a, v) = (b / 2, b);
                let limit = victim_limit(b, fee_bps, v, slip);
                let base = baseline(&s, v, limit);
                let mut nets = Vec::new();
                for (name, roles) in [
                    ("trader", TRADER),
                    ("trader+clearer", Roles { clears: true, lp: false }),
                    ("LP+trader+clearer", Roles { clears: true, lp: true }),
                ] {
                    let r = sandwich(Variant::Join, &s, roles, a, max_limit(a), v, slip, Exit::SellYes, 1, &base);
                    println!(
                        "| {b_usd} | {fee_bps} | {} | {name} | {} | {} | {} |",
                        slip_name(slip),
                        if r.victim_filled { "yes" } else { "no" },
                        usd(r.victim_extra),
                        usd(r.attacker_net)
                    );
                    nets.push(r.attacker_net);
                }
                // Clearing its own batches never costs the attacker anything.
                assert!(nets[1] >= nets[0]);
            }
        }
    }
}

#[test]
fn g1_split_orders_and_opposite_groups() {
    let b = 100 * USDC;
    let s = Setup { b, fee_bps: 200, order_fee: USDC / 100, clear_reward: USDC / 100 };
    let (a, v) = (50 * USDC, 100 * USDC);
    let base = baseline(&s, v, max_limit(v));
    println!("\nG1.S split orders (join, b=100, A=50, V=100, fee 200 bps, placement fee 0.01, victim limit max)");
    println!("| attacker pieces | attacker gross (before fees) | attacker net | victim extra |");
    println!("|---|---|---|---|");
    let mut first: Option<Row> = None;
    for pieces in [1u64, 2, 5, 10] {
        let r = sandwich(Variant::Join, &s, TRADER, a, max_limit(a), v, None, Exit::SellYes, pieces, &base);
        println!("| {pieces} | {} | {} | {} |", usd(r.attacker_gross), usd(r.attacker_net), usd(r.victim_extra));
        if let Some(f) = &first {
            // Splitting changes nothing but rounding and the extra placement fees.
            assert!((r.attacker_gross - f.attacker_gross).abs() <= 2 * pieces as i128, "gross {} vs {}", r.attacker_gross, f.attacker_gross);
            assert!(r.attacker_net <= f.attacker_net - 2 * (pieces as i128 - 1) * s.order_fee as i128 + 2 * pieces as i128 + 4);
            assert!((r.victim_extra - f.victim_extra).abs() <= 2 * pieces as i128);
        } else {
            first = Some(r);
        }
    }

    // Victim splitting its own order: the same per-share price, so the same total.
    let mut w = Sand::new(&s, TRADER);
    let vv = w.victim.insecure_clone();
    let mut id = 0;
    for _ in 0..4 {
        id = w.m.place(&vv, side::YES, true, v / 4, max_limit(v / 4));
    }
    w.run(id);
    let split_paid = w.victim_paid() as i128 - 3 * s.order_fee as i128;
    println!("victim alone in one order pays {}; in four orders {} (+3 placement fees not counted)", usd0(base.paid as i128), usd0(split_paid));
    assert!((split_paid - base.paid as i128).abs() <= 4);

    // Opposite groups. Exit by buying NO and merging sets instead of selling YES.
    println!("\nG1.O opposite-side groups (join, same setup)");
    println!("| attacker route | attacker gross | attacker net | victim extra |");
    println!("|---|---|---|---|");
    let sell = sandwich(Variant::Join, &s, TRADER, a, max_limit(a), v, None, Exit::SellYes, 1, &base);
    let merge = sandwich(Variant::Join, &s, TRADER, a, max_limit(a), v, None, Exit::BuyNoThenMerge, 1, &base);
    println!("| buy YES with victim, sell YES next batch | {} | {} | {} |", usd(sell.attacker_gross), usd(sell.attacker_net), usd(sell.victim_extra));
    println!("| buy YES with victim, buy NO next batch + merge | {} | {} | {} |", usd(merge.attacker_gross), usd(merge.attacker_net), usd(merge.victim_extra));
    assert!((sell.attacker_gross - merge.attacker_gross).abs() <= 4, "YES at p and NO at 1 − p are the same trade");

    // Join by selling NO (after minting sets) instead of buying YES: it moves
    // the one batch price the same way.
    let mut w = Sand::new(&s, TRADER);
    let att = w.attacker.insecure_clone();
    w.m.h.ok(&[ix::sets(&w.m.k, &att.pubkey(), a, true)], &att, &[]);
    w.a_gross -= a as i128;
    let id = w.victim_order(v, max_limit(v));
    assert_eq!(w.attacker_order(side::NO, false, a, 0), id);
    w.run(id);
    w.exit(Exit::SellYes, 1);
    let no_join_gross = w.a_gross;
    let no_join_net = w.attacker_net();
    let no_join_extra = w.victim_paid() as i128 - base.paid as i128;
    println!("| mint sets, sell NO with victim, sell YES next batch | {} | {} | {} |", usd(no_join_gross), usd(no_join_net), usd(no_join_extra));
    assert!((no_join_gross - sell.attacker_gross).abs() <= 4);
    assert!((no_join_extra - sell.victim_extra).abs() <= 4);
}

#[test]
fn g1_ties_and_cross_group_pushes() {
    // A victim buys 10 YES with a 2% slippage limit. The attacker adds a large
    // YES buy (10× the victim's size) whose per-share limit is looser, equal or
    // stricter; then a NO sell asking an impossible price.
    let b = 100 * USDC;
    let s = Setup { b, fee_bps: 200, order_fee: USDC / 100, clear_reward: USDC / 100 };
    let v = 10 * USDC;
    let limit = victim_limit(b, 200, v, Some(200));
    println!("\nG1.T ties and cross-group pushes (b=100, V=10 at 2% slippage, attacker order 100 shares)");
    println!("| attacker order | attacker fills | victim fills | victim cost vs alone | attacker cost |");
    println!("|---|---|---|---|---|");
    let base = baseline(&s, v, limit);
    for (label, a_limit) in [("YES buy, looser per-share limit", 10 * limit + 10), ("YES buy, equal per-share limit (tie)", 10 * limit), ("YES buy, stricter per-share limit", 10 * limit - 10)] {
        let mut w = Sand::new(&s, TRADER);
        let id = w.victim_order(v, limit);
        w.attacker_order(side::YES, true, 10 * v, a_limit);
        let k = w.m.keeper.insecure_clone();
        let (bt, _) = w.m.clear(&k, id);
        w.m.claim_all(id);
        let v_state = bt.orders[0].state;
        let a_state = bt.orders[1].state;
        let a_cost = -w.attacker_net();
        println!(
            "| {label} | {} | {} | {} | {} |",
            if a_state == order_state::FILLED { "yes" } else { "no" },
            if v_state == order_state::FILLED { "yes" } else { "no (refunded)" },
            if v_state == order_state::FILLED { usd(w.victim_paid() as i128 - base.paid as i128) } else { "n/a".into() },
            usd0(a_cost)
        );
        if a_state == order_state::EXCLUDED {
            assert_eq!(a_cost, s.order_fee as i128, "an excluded order costs only its placement fee");
        }
        if v_state == order_state::EXCLUDED {
            assert_eq!(w.victim_paid(), s.order_fee);
        }
        if label.contains("stricter") {
            assert_eq!(v_state, order_state::FILLED, "a stricter attacker is dropped first");
        }
    }
    // Cross-group: a NO sell asking 1.0 per share raises the YES price; the
    // YES-buy group is trimmed first, then the doomed sell, then the victim is
    // put back.
    let mut w = Sand::new(&s, TRADER);
    let att = w.attacker.insecure_clone();
    w.m.h.ok(&[ix::sets(&w.m.k, &att.pubkey(), 100 * USDC, true)], &att, &[]);
    let id = w.victim_order(v, limit);
    w.attacker_order(side::NO, false, 100 * USDC, 100 * USDC);
    let k = w.m.keeper.insecure_clone();
    let (bt, _) = w.m.clear(&k, id);
    w.m.claim_all(id);
    println!(
        "| NO sell asking 1.0/share | {} | {} | {} | {} |",
        if bt.orders[1].state == order_state::FILLED { "yes" } else { "no" },
        if bt.orders[0].state == order_state::FILLED { "yes" } else { "no" },
        usd(w.victim_paid() as i128 - base.paid as i128),
        usd0(s.order_fee as i128)
    );
    assert_eq!(bt.orders[0].state, order_state::FILLED, "an order that can never fill can't push the victim out");
    assert_eq!(w.victim_paid(), base.paid);
}

#[test]
fn g1_bug_a_large_unfillable_order_cannot_exclude_a_fillable_one() {
    let b = 100 * USDC;
    let s = Setup { b, fee_bps: 200, order_fee: USDC / 100, clear_reward: USDC / 100 };
    let v = 10 * USDC;
    let limit = victim_limit(b, 200, v, Some(200));
    let mut w = Sand::new(&s, TRADER);
    let id = w.victim_order(v, limit);
    w.attacker_order(side::YES, true, 10 * v, 10 * limit + 10);
    let k = w.m.keeper.insecure_clone();
    let (bt, _) = w.m.clear(&k, id);
    assert_eq!(bt.orders[1].state, order_state::EXCLUDED, "the blocker can't fill at its own size");
    assert_eq!(bt.orders[0].state, order_state::FILLED, "the victim would fill alone, so it should fill");
}

// ====================================================================== gate 2

/// A fixed set: (side, is_buy, shares, limit). Includes a tie (orders 1 and 2
/// ask the same 0.60 per share) and a group that must be trimmed.
fn perm_set() -> Vec<(u8, bool, u64, u64)> {
    vec![
        (side::YES, true, 40 * USDC, 26_400_000),
        (side::YES, true, 20 * USDC, 12_000_000),
        (side::YES, true, 10 * USDC, 6_000_000),
        (side::NO, true, 15 * USDC, 6_750_000),
        (side::YES, false, 10 * USDC, 5_000_000),
        (side::NO, false, 10 * USDC, 0),
    ]
}

fn permutations(n: usize) -> Vec<Vec<usize>> {
    fn go(prefix: &mut Vec<usize>, left: &mut Vec<usize>, out: &mut Vec<Vec<usize>>) {
        if left.is_empty() {
            out.push(prefix.clone());
            return;
        }
        for i in 0..left.len() {
            let x = left.remove(i);
            prefix.push(x);
            go(prefix, left, out);
            prefix.pop();
            left.insert(i, x);
        }
    }
    let mut out = Vec::new();
    go(&mut Vec::new(), &mut (0..n).collect(), &mut out);
    out
}

type Outcome = (Vec<(u8, u64, u64)>, u64, u64);

fn run_permutation(perm: &[usize]) -> Outcome {
    let mut m = Mkt::new(&price_params(50 * USDC, 200, USDC / 100, 0));
    let set = perm_set();
    let users: Vec<Keypair> = set.iter().map(|_| m.h.user(1_000 * USDC)).collect();
    for (i, o) in set.iter().enumerate() {
        if !o.1 {
            m.h.ok(&[ix::sets(&m.k, &users[i].pubkey(), o.2, true)], &users[i], &[]);
        }
    }
    let mut id = 0;
    for &i in perm {
        let o = set[i];
        id = m.place(&users[i], o.0, o.1, o.2, o.3);
    }
    let k = m.keeper.insecure_clone();
    let (b, _) = m.clear(&k, id);
    let fills = users
        .iter()
        .map(|u| {
            let o = b.orders.iter().find(|o| o.owner == u.pubkey()).unwrap();
            (o.state, o.amount, o.fee)
        })
        .collect();
    (fills, b.price_yes_e12, b.price_no_e12)
}

#[test]
fn g2_every_permutation_clears_the_same_way() {
    let perms = permutations(perm_set().len());
    let first = run_permutation(&perms[0]);
    let same: usize = std::thread::scope(|sc| {
        let handles: Vec<_> = perms
            .chunks(perms.len().div_ceil(8))
            .map(|chunk| {
                let first = &first;
                sc.spawn(move || {
                    for p in chunk {
                        assert_eq!(&run_permutation(p), first, "arrival order {p:?} changed the fills");
                    }
                    chunk.len()
                })
            })
            .collect();
        handles.into_iter().map(|h| h.join().unwrap()).sum()
    });
    let filled = first.0.iter().filter(|f| f.0 == order_state::FILLED).count();
    let excluded = first.0.iter().filter(|f| f.0 == order_state::EXCLUDED).count();
    assert!(filled > 0 && excluded > 0, "the set must exercise both fills and exclusions");
    println!("\nG2.P permutations: {same} of {} arrival orders of 6 orders cleared identically on-chain", perms.len());
    println!("| order | side | buy | shares | limit | state | amount | fee |");
    println!("|---|---|---|---|---|---|---|---|");
    for (i, (o, f)) in perm_set().iter().zip(first.0.iter()).enumerate() {
        println!(
            "| {i} | {} | {} | {} | {} | {} | {} | {} |",
            if o.0 == side::YES { "YES" } else { "NO" },
            o.1,
            o.2 / USDC,
            usd0(o.3 as i128),
            if f.0 == order_state::FILLED { "filled" } else { "excluded" },
            usd0(f.1 as i128),
            usd0(f.2 as i128)
        );
    }
    println!("batch price YES {:.6}, NO {:.6}", first.1 as f64 / 1e12, first.2 as f64 / 1e12);

    // The same clearing code off-chain, 8 orders, all 40,320 arrival orders.
    let st = opening_state(50 * USDC);
    let mut set8: Vec<Order> = perm_set().iter().map(|o| order(o.0, o.1, o.2, o.3)).collect();
    set8.push(order(side::NO, true, 5 * USDC, 2_250_000));
    set8.push(order(side::YES, true, 5 * USDC, 3_000_000)); // ties orders 1 and 2
    let fills_of = |orders: &[Order], idx: &[usize]| {
        let shuffled: Vec<Order> = idx.iter().map(|&i| orders[i]).collect();
        let (_, c) = clearing::find_mask(&st, &shuffled, 200);
        let mut by_role = vec![(0u8, 0u64, 0u64); orders.len()];
        for (pos, &i) in idx.iter().enumerate() {
            by_role[i] = (c.fills[pos].state, c.fills[pos].amount, c.fills[pos].fee);
        }
        (by_role, c.price_yes, c.price_no)
    };
    let p8 = permutations(8);
    let ref8 = fills_of(&set8, &p8[0]);
    for p in &p8 {
        assert_eq!(fills_of(&set8, p), ref8);
    }
    println!("off-chain find_mask: all {} arrival orders of 8 orders cleared identically", p8.len());
}

/// 40 would-be orders for one batch (buys only), with assorted limits.
fn candidates() -> Vec<(u8, u64, u64)> {
    (0..40u64)
        .map(|i| {
            let sd = if i % 4 == 3 { side::NO } else { side::YES };
            let shares = (1 + i % 5) * USDC;
            let per_share_e4 = 4_500 + 100 * ((i * 7) % 20); // 0.45 .. 0.64
            (sd, shares, shares * per_share_e4 / 10_000)
        })
        .collect()
}

fn shuffled(n: usize, seed: u64) -> Vec<usize> {
    let mut v: Vec<usize> = (0..n).collect();
    let mut x = seed;
    for i in (1..n).rev() {
        x = x.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        v.swap(i, (x >> 33) as usize % (i + 1));
    }
    v
}

#[test]
fn g2_the_cap_admits_by_arrival_and_stuffing_costs_placement_fees() {
    let c = candidates();
    let per_share = |i: usize| c[i].2 as f64 / c[i].1 as f64;
    let mut loosest: Vec<usize> = (0..40).collect();
    loosest.sort_by(|&a, &b| per_share(b).partial_cmp(&per_share(a)).unwrap());
    let mut strictest = loosest.clone();
    strictest.reverse();
    let arrivals: Vec<(&str, Vec<usize>)> = vec![
        ("index order", (0..40).collect()),
        ("reverse", (0..40).rev().collect()),
        ("loosest limits first", loosest),
        ("strictest limits first", strictest),
        ("shuffle seed 1", shuffled(40, 1)),
        ("shuffle seed 2", shuffled(40, 2)),
        ("shuffle seed 3", shuffled(40, 3)),
    ];
    println!("\nG2.A admission under the 32-order cap: 40 buy orders arrive for one batch (b=50, fee 200 bps, placement fee 0.01)");
    println!("| arrival | admitted | rejected (BatchFull, never on-chain) | filled | excluded + refunded | YES price |");
    println!("|---|---|---|---|---|---|");
    let mut filled_sets = std::collections::BTreeSet::new();
    for (name, arr) in &arrivals {
        let mut m = Mkt::new(&price_params(50 * USDC, 200, USDC / 100, 0));
        let users: Vec<Keypair> = (0..40).map(|_| m.h.user(100 * USDC)).collect();
        let (mut admitted, mut rejected, mut id) = (0, 0, 0);
        for &i in arr {
            match m.try_place(&users[i], c[i].0, true, c[i].1, c[i].2) {
                Ok(b) => {
                    admitted += 1;
                    id = b;
                }
                Err(logs) => {
                    assert!(logs.contains("BatchFull"), "unexpected failure:\n{logs}");
                    rejected += 1;
                }
            }
        }
        assert_eq!((admitted, rejected), (32, 8));
        let k = m.keeper.insecure_clone();
        let (b, _) = m.clear(&k, id);
        let filled: Vec<usize> = (0..40).filter(|&i| b.orders.iter().any(|o| o.owner == users[i].pubkey() && o.state == order_state::FILLED)).collect();
        let excluded = b.orders.iter().filter(|o| o.state == order_state::EXCLUDED).count();
        m.claim_all(id);
        for (i, u) in users.iter().enumerate() {
            let paid = 100 * USDC - m.h.usdc_of(&u.pubkey());
            let o = b.orders.iter().find(|o| o.owner == u.pubkey());
            match o {
                None => assert_eq!(paid, 0, "a rejected order costs nothing"),
                Some(o) if o.state == order_state::EXCLUDED => assert_eq!(paid, USDC / 100, "excluded: refunded but the placement fee"),
                Some(o) => assert_eq!(paid, o.amount + o.fee + USDC / 100, "order {i}"),
            }
        }
        println!("| {name} | {admitted} | {rejected} | {} | {excluded} | {:.6} |", filled.len(), b.price_yes_e12 as f64 / 1e12);
        filled_sets.insert(filled);
    }
    println!("distinct sets of filled orders across the {} arrival orders: {}", arrivals.len(), filled_sets.len());

    // Stuffing: one attacker takes all 32 places with orders that can't fill.
    println!("\nG2.S stuffing a batch: 32 one-share buys at 1 base unit each (can't fill); a victim then tries to order");
    println!("| placement fee | attacker collateral cost per batch | attacker SOL per batch (lamports, after closing the batch) | victim's order | clear compute units | clearing reward paid |");
    println!("|---|---|---|---|---|---|");
    for order_fee in [USDC / 100, USDC / 10] {
        let mut m = Mkt::new(&price_params(50 * USDC, 200, order_fee, order_fee));
        let att = m.h.user(100 * USDC);
        let victim = m.h.user(100 * USDC);
        let (u0, l0) = (m.h.usdc_of(&att.pubkey()), m.lamports(&att.pubkey()));
        let mut id = 0;
        for _ in 0..32 {
            id = m.place(&att, side::YES, true, USDC, 1);
        }
        let blocked = m.try_place(&victim, side::YES, true, 10 * USDC, 6 * USDC);
        assert!(blocked.as_ref().is_err_and(|l| l.contains("BatchFull")));
        let k = m.keeper.insecure_clone();
        let kb = m.h.usdc_of(&k.pubkey());
        let (b, cu) = m.clear(&k, id);
        assert!(b.orders.iter().all(|o| o.state == order_state::EXCLUDED));
        m.claim_all(id);
        let ki = ix::close_batch(&m.k, id, &att.pubkey());
        let r = m.relayer.insecure_clone();
        m.h.ok(&[ki], &r, &[]);
        let cost = u0 - m.h.usdc_of(&att.pubkey());
        assert_eq!(cost, 32 * order_fee, "stuffing costs exactly the burned placement fees");
        let reward = m.h.usdc_of(&k.pubkey()) - kb;
        assert_eq!(reward, 0, "no clearing reward for a batch with no fill");
        // The victim gets in the next batch unless the attacker stuffs that one too.
        assert!(m.try_place(&victim, side::YES, true, 10 * USDC, 6 * USDC).is_ok());
        println!(
            "| {} | {} | {} | rejected: BatchFull | {cu} | {} |",
            usd0(order_fee as i128),
            usd0(cost as i128),
            l0 as i128 - m.lamports(&att.pubkey()) as i128,
            usd0(reward as i128)
        );
    }
    println!("(per hour, if the attacker wins every race to open a batch and batches are 5 slots at 200 ms: 3,600 batches × 32 × placement fee)");
}

#[test]
fn g2_stale_batches_refund_everything_and_pay_no_reward() {
    println!("\nG2.R stale refunds: one fillable order; the batch is cleared 1,500 or 1,501 slots after it closed");
    println!("| cleared at | order state | trader cost | keeper paid |");
    println!("|---|---|---|---|");
    for late in [1_500u64, 1_501] {
        let mut m = Mkt::new(&price_params(50 * USDC, 200, USDC / 100, USDC / 100));
        let t = m.h.user(100 * USDC);
        let id = m.place(&t, side::YES, true, 10 * USDC, 6 * USDC);
        let close = m.h.batch(&m.k.market, id).close_slot;
        m.h.warp(close + late - m.h.slot());
        let k = m.keeper.insecure_clone();
        m.ensure_ata(&k);
        let kb = m.h.usdc_of(&k.pubkey());
        m.h.ok(&[ix::clear_batch(&m.k, &k.pubkey(), id)], &k, &[]);
        let b = m.h.batch(&m.k.market, id);
        m.claim_all(id);
        let cost = 100 * USDC - m.h.usdc_of(&t.pubkey());
        let paid = m.h.usdc_of(&k.pubkey()) - kb;
        let st = b.orders[0].state;
        println!("| close + {late} | {} | {} | {} |", if st == order_state::FILLED { "filled" } else { "excluded (stale)" }, usd0(cost as i128), usd0(paid as i128));
        if late > 1_500 {
            assert_eq!(st, order_state::EXCLUDED);
            assert_eq!(cost, USDC / 100, "refunded all but the placement fee");
            assert_eq!(paid, 0);
        } else {
            assert_eq!(st, order_state::FILLED);
        }
    }
}

type Pattern = (&'static str, Box<dyn Fn(u64) -> (u8, u64, u64)>);

/// Patterns that make the program's exclusion search work hardest.
fn compute_patterns() -> Vec<Pattern> {
    vec![
        ("32 YES buys, distinct limits, none can fill", Box::new(|i| (side::YES, (5 + i) * USDC, USDC + i))),
        ("32 YES buys, limits rising, about half fill", Box::new(|i| (side::YES, 2 * USDC, 2 * USDC * (40 + 2 * i) / 100))),
        ("alternating YES/NO, steps of 2%", Box::new(|i| (if i % 2 == 0 { side::YES } else { side::NO }, 3 * USDC, 3 * USDC * (35 + 2 * i) / 100))),
        ("16 tied pairs", Box::new(|i| (side::YES, 2 * USDC, 2 * USDC * (40 + 2 * (i / 2)) / 100))),
        ("alternating YES/NO, steps of 1%", Box::new(|i| (if i % 2 == 0 { side::YES } else { side::NO }, 3 * USDC, 3 * USDC * (40 + i) / 100))),
        ("alternating YES/NO, steps of 3%", Box::new(|i| (if i % 2 == 0 { side::YES } else { side::NO }, 3 * USDC, 3 * USDC * (20 + 3 * i) / 100))),
        ("alternating YES/NO, 10-share orders", Box::new(|i| (if i % 2 == 0 { side::YES } else { side::NO }, 10 * USDC, 10 * USDC * (35 + 2 * i) / 100))),
        ("YES block then NO block", Box::new(|i| (if i < 16 { side::YES } else { side::NO }, 3 * USDC, 3 * USDC * (35 + 4 * (i % 16)) / 100))),
        ("alternating, sizes growing", Box::new(|i| (if i % 2 == 0 { side::YES } else { side::NO }, (1 + i) * USDC, (1 + i) * USDC * (35 + 2 * i) / 100))),
    ]
}

/// Fill one batch with a pattern (b = 20, fee 200 bps, placement fee 0.01) and
/// try to clear it normally. Returns the market, the batch id, and the compute
/// units used or the failure.
fn stuff_pattern(f: &dyn Fn(u64) -> (u8, u64, u64)) -> (Mkt, u64, Result<u64, String>) {
    let mut m = Mkt::new(&price_params(20 * USDC, 200, USDC / 100, 0));
    let mut id = 0;
    for i in 0..32u64 {
        let u = m.h.user(100 * USDC);
        let (sd, shares, limit) = f(i);
        id = m.place(&u, sd, true, shares, limit.clamp(1, max_limit(shares)));
    }
    let close = m.h.batch(&m.k.market, id).close_slot;
    m.h.warp(close - m.h.slot());
    let k = m.keeper.insecure_clone();
    m.ensure_ata(&k);
    let r = match m.h.send(&[ix::clear_batch(&m.k, &k.pubkey(), id)], &k, &[]) {
        Ok(meta) => Ok(meta.compute_units_consumed),
        Err(e) => Err(e.meta.logs.iter().find(|l| l.contains("exceeded") || l.contains("failed")).cloned().unwrap_or_default()),
    };
    (m, id, r)
}

#[test]
fn g2_adversarial_full_batches_compute_and_stale_fallback() {
    println!("\nG2.C compute for full adversarial batches (transaction limit 1,400,000)");
    println!("| pattern | normal clear | filled | stale clear after 1,501 slots |");
    println!("|---|---|---|---|");
    let mut over = 0;
    for (name, f) in compute_patterns() {
        let (mut m, id, r) = stuff_pattern(&*f);
        match r {
            Ok(cu) => {
                let filled = m.h.batch(&m.k.market, id).orders.iter().filter(|o| o.state == order_state::FILLED).count();
                println!("| {name} | {cu} CU | {filled} | not needed |");
            }
            Err(_) => {
                over += 1;
                // The market isn't stuck: after STALE_BATCH_SLOTS anyone clears
                // it with every order refunded (placement fees still burned).
                // Meanwhile a later batch can take orders but can't clear.
                let t = m.h.user(100 * USDC);
                let next = m.place(&t, side::YES, true, 2 * USDC, 2 * USDC);
                assert_eq!(next, id + 1);
                m.h.warp(5);
                let k = m.keeper.insecure_clone();
                m.h.fails_with(&[ix::clear_batch(&m.k, &k.pubkey(), next)], &k, &[], "ClearOutOfOrder");
                m.h.warp(1_501 - 5);
                let meta = m.h.ok(&[ix::clear_batch(&m.k, &k.pubkey(), id)], &k, &[]);
                let b = m.h.batch(&m.k.market, id);
                assert!(b.orders.iter().all(|o| o.state == order_state::EXCLUDED));
                assert!(meta.compute_units_consumed < 1_400_000);
                // The later batch clears normally once the stuck one is gone
                // (if it is cleared within its own 1,500 slots).
                m.h.ok(&[ix::clear_batch(&m.k, &k.pubkey(), next)], &k, &[]);
                assert_eq!(m.h.batch(&m.k.market, next).orders[0].state, order_state::FILLED);
                println!("| {name} | exceeds 1,400,000 CU | - | {} CU, all 32 refunded; next batch waited 1,501 slots |", meta.compute_units_consumed);
            }
        }
    }
    println!("patterns that can't be cleared normally: {over}");
}

#[test]
fn g2_bug_every_full_batch_clears_within_compute() {
    for (name, f) in compute_patterns() {
        let (_, _, r) = stuff_pattern(&*f);
        assert!(r.is_ok(), "{name}: {r:?}");
    }
}

// ====================================================================== gate 3

const URL: &str = "https://statsapi.mlb.com/api/v1.1/game/776496/feed/live";
const CH_SLOTS: u32 = 600;
const GRACE: u32 = 3_600;
const MAX_AGE: u32 = 300;
const WITNESS_FEE: u64 = USDC / 2;
const BOUNTY: u64 = USDC;
const CONFIGS: [(usize, u8); 5] = [(1, 1), (2, 2), (3, 3), (4, 3), (5, 4)];

struct W {
    key: SigningKey,
    addr: [u8; 20],
    operator: Keypair,
}

fn web_check() -> WebCheck {
    WebCheck::Json {
        guard: Some(JsonGuard {
            select: JsonSelect::Pointer { pointer: "/gameData/status/abstractGameState".into() },
            value: "\"Final\"".into(),
        }),
        select: JsonSelect::Pointer { pointer: "/liveData/linescore/teams/home/isWinner".into() },
        test: JsonTest::Equals { value: "true".into() },
    }
}

fn web_spec(ws: &[W], threshold: u8, close: i64, mode: WebMode) -> EventSpec {
    EventSpec {
        version: 1,
        rule: Rule::WebProof {
            sources: vec![predicant_sdk::SourceSpec { url: URL.into(), check: web_check() }],
            sources_needed: 1,
            witnesses: ws.iter().map(|w| w.addr).collect(),
            threshold,
            max_age_secs: MAX_AGE,
            grace_secs: GRACE,
            mode,
            // Final-result markets stop trading by observe_after, which must be set.
            observe_after: if mode == WebMode::FinalResult { NOW + 80 } else { 0 },
        },
        close_ts: close,
    }
}

fn web_params() -> MarketParams {
    MarketParams {
        b: 50 * USDC,
        initial_price_bps: 5000,
        fee_bps: 0,
        batch_slots: 5,
        challenge_slots: CH_SLOTS,
        keeper_bounty: BOUNTY,
        max_vault: 0,
        witness_fee: WITNESS_FEE,
        clear_reward: 0,
        clear_reserve: 0,
        order_fee: USDC / 100,
    }
}

/// A web-proof market listing `n` fresh witnesses with claim threshold `k`.
struct Web {
    h: H,
    creator: Keypair,
    ws: Vec<W>,
    k: MarketKeys,
    close: i64,
    f: usize,
}

impl Web {
    fn new(n: usize, thr: u8, mode: WebMode) -> Web {
        let mut h = H::new();
        let creator = h.user(1_000 * USDC);
        let ws: Vec<W> = (1..=n as u8).map(|seed| register(&mut h, seed, 0)).collect();
        let close = NOW + 7_200;
        let usdc = h.usdc;
        let (m, ixs) = ix::create_and_open(&creator.pubkey(), &web_spec(&ws, thr, close, mode), &web_params(), &usdc, &TOKEN_PROGRAM);
        h.ok(&ixs, &creator, &[]);
        let k = MarketKeys::from_market(m, &h.market(&m));
        Web { h, creator, ws, k, close, f: n - thr as usize }
    }

    fn sighting(&self, w: usize, t: i64, result: u8) -> Sighting {
        signed(&self.ws[w], t, result)
    }

    fn claim(&self, by: &Pubkey, result: u8, readings: &[(usize, i64)]) -> Instruction {
        let s = readings.iter().map(|&(w, t)| self.sighting(w, t, result)).collect();
        let who: Vec<[u8; 20]> = readings.iter().map(|&(w, _)| self.ws[w].addr).collect();
        ix::observe_web(&self.k, URL, 0, by, result, s, &who)
    }

    fn challenge(&self, by: &Pubkey, result: u8, readings: &[(usize, i64)]) -> Instruction {
        let s = readings.iter().map(|&(w, t)| self.sighting(w, t, result)).collect();
        let who: Vec<[u8; 20]> = readings.iter().map(|&(w, _)| self.ws[w].addr).collect();
        ix::contradict_web(&self.k, URL, 0, by, s, &who)
    }

    fn try_tx(&mut self, i: Instruction, payer: &Keypair) -> Result<(), String> {
        self.h.send(&[i], payer, &[]).map(|_| ()).map_err(|e| e.meta.logs.join("\n"))
    }

    /// Settle (with or without a claim record); the bounty goes to `bounty_owner`.
    fn try_settle(&mut self, by: &Keypair, bounty_owner: &Pubkey) -> Result<(), String> {
        let usdc = self.h.usdc;
        let has_record = self.h.svm.get_account(&pda::web_proof(&self.k.market)).is_some();
        let s = if has_record { ix::settle_web(&self.k, &by.pubkey(), bounty_owner) } else { ix::settle(&self.k, &by.pubkey(), bounty_owner) };
        let ata = ix::create_ata_idempotent(&by.pubkey(), bounty_owner, &usdc, &TOKEN_PROGRAM);
        self.h.send(&[ata, s], by, &[]).map(|_| ()).map_err(|e| e.meta.logs.join("\n"))
    }

    fn outcome(&self) -> u8 {
        let m = self.h.market(&self.k.market);
        assert_eq!(m.status, status::SETTLED);
        m.outcome
    }

    /// Settle at the end of the challenge window, checking that one slot
    /// earlier is refused. Returns the slots between the claim and settlement.
    fn settle_after_window(&mut self, by: &Keypair, bounty_owner: &Pubkey) -> u64 {
        let m = self.h.market(&self.k.market);
        let (obs, end) = (m.obs_slot, m.challenge_end_slot);
        self.h.warp(end - 1 - self.h.slot());
        let e = self.try_settle(by, bounty_owner).unwrap_err();
        assert!(e.contains("ChallengeWindowOpen"));
        self.h.warp(1);
        self.try_settle(by, bounty_owner).unwrap();
        end - obs
    }
}

fn register(h: &mut H, seed: u8, horizon: u32) -> W {
    let key = SigningKey::from_slice(&[seed; 32]).unwrap();
    let addr = address_of(key.verifying_key());
    let operator = h.user(0);
    let proof = registration_proof(&key, &operator.pubkey());
    h.ok(&[ix::register_witness(&operator.pubkey(), addr, proof, &format!("Witness {seed}"), "https://w.example/attest", 500_000_000, horizon)], &operator, &[]);
    W { key, addr, operator }
}

fn statement(t: i64, result: u8, page: u8, http_status: u16) -> WebStatement {
    let extracted = match result {
        web_result::HOLDS => "true",
        web_result::DOES_NOT_HOLD => "false",
        _ => "",
    };
    WebStatement { version: 2, url: URL.into(), check: web_check(), fetched_at: t, http_status, content_sha256: [page; 32], extracted: extracted.into(), result }
}

/// A witness's own signed reading at `t`.
fn signed(w: &W, t: i64, result: u8) -> Sighting {
    let http = if result == web_result::FETCH_FAILED { 503 } else { 200 };
    let st = statement(t, result, result, http);
    Sighting { fetched_at: t, http_status: http, content_sha256: st.content_sha256, extracted: st.extracted.clone(), signature: sign_statement(&w.key, &st) }
}

fn outcome_name(o: u8) -> &'static str {
    match o {
        outcome::YES => "YES",
        outcome::NO => "NO",
        outcome::INVALID => "INVALID",
        _ => "?",
    }
}

struct WRow {
    config: String,
    scenario: &'static str,
    truth: &'static str,
    outcome: String,
    challenger: String,
    locked: String,
    next: &'static str,
}

fn print_wrows(title: &str, rows: &[WRow]) {
    println!("\n{title}");
    println!("| n/k (f) | scenario | true result | outcome | challenger net | trading halt → settlement | who can act next |");
    println!("|---|---|---|---|---|---|---|");
    for r in rows {
        println!("| {} | {} | {} | {} | {} | {} | {} |", r.config, r.scenario, r.truth, r.outcome, r.challenger, r.locked, r.next);
    }
}

fn slots_text(s: u64) -> String {
    format!("{s} slots after the claim (~{} s at 200 ms)", s / 5)
}

/// One scenario on one configuration. Times: the result is final on the
/// source at T = NOW + 100; witnesses read it just after.
fn web_scenario(n: usize, thr: u8, which: &str) -> WRow {
    let mut w = Web::new(n, thr, WebMode::FinalResult);
    let f = w.f;
    let t = NOW + 100;
    let claimant = w.h.user(0);
    let challenger = w.h.user(0);
    let anyone = w.h.user(0);
    let claim_by = |w: &Web, ids: &[usize], at: i64, r: u8| w.claim(&claimant.pubkey(), r, &ids.iter().enumerate().map(|(j, &i)| (i, at + j as i64)).collect::<Vec<_>>());
    let k: Vec<usize> = (n - thr as usize..n).collect(); // the claim's signers: the last k witnesses
    let mut row = WRow { config: format!("{n}/{thr} ({f})"), scenario: "", truth: "YES", outcome: String::new(), challenger: "-".into(), locked: String::new(), next: "" };
    let (c_usdc, c_sol) = (w.h.usdc_of(&challenger.pubkey()), w.lamports_of(&challenger.pubkey()));
    match which {
        "trustworthy source" => {
            w.h.set_time(t + 20);
            let i = claim_by(&w, &k, t + 5, web_result::HOLDS);
            w.try_tx(i, &claimant).unwrap();
            let slots = w.settle_after_window(&anyone, &claimant.pubkey());
            row.locked = slots_text(slots);
            row.next = "anyone settles; bounty to the claimant";
            assert_eq!(w.outcome(), outcome::YES);
        }
        "honest contradiction (same minute)" | "mutable source: flips for 30 s inside the minute, reverts" => {
            // f + 1 witnesses honestly read the opposite within 60 s of the claim's readings.
            w.h.set_time(t + 20);
            let i = claim_by(&w, &k, t + 5, web_result::HOLDS);
            w.try_tx(i, &claimant).unwrap();
            w.h.set_time(t + 60);
            let dissent: Vec<(usize, i64)> = (0..=f).map(|j| (j, t + 30 + j as i64)).collect();
            let i = w.challenge(&challenger.pubkey(), web_result::DOES_NOT_HOLD, &dissent);
            w.try_tx(i, &challenger).unwrap();
            let slots = w.settle_after_window(&anyone, &challenger.pubkey());
            row.locked = slots_text(slots);
            row.next = "anyone settles; bounty to the challenger";
            assert_eq!(w.outcome(), outcome::INVALID, "f + 1 honest dissenters always void the claim");
        }
        "mutable source: flips 120 s after the claim's readings" => {
            w.h.set_time(t + 20);
            let i = claim_by(&w, &k, t + 5, web_result::HOLDS);
            w.try_tx(i, &claimant).unwrap();
            w.h.set_time(t + 200);
            let dissent: Vec<(usize, i64)> = (0..=f).map(|j| (j, t + 125 + j as i64)).collect();
            let i = w.challenge(&challenger.pubkey(), web_result::DOES_NOT_HOLD, &dissent);
            let e = w.try_tx(i, &challenger).unwrap_err();
            assert!(e.contains("StatementTooOld"), "outside the minute a reading is not a contradiction");
            let slots = w.settle_after_window(&anyone, &claimant.pubkey());
            row.locked = slots_text(slots);
            row.next = "anyone settles; a later flip only counts as a retraction report (no effect on payout)";
            assert_eq!(w.outcome(), outcome::YES);
        }
        "source outage (every fetch fails)" => {
            row.truth = "unknown";
            w.h.set_time(t + 20);
            // FETCH_FAILED readings are paid service but never evidence.
            let failed: Vec<Sighting> = k.iter().map(|&i| w.sighting(i, t + 5, web_result::FETCH_FAILED)).collect();
            let who: Vec<[u8; 20]> = k.iter().map(|&i| w.ws[i].addr).collect();
            let i = ix::observe_web(&w.k, URL, 0, &claimant.pubkey(), web_result::HOLDS, failed.clone(), &who);
            assert!(w.try_tx(i, &claimant).unwrap_err().contains("CheckDidNotHold"));
            let usdc = w.h.usdc;
            for (j, &i) in k.iter().enumerate() {
                let op = w.ws[i].operator.pubkey();
                let pay = ix::pay_witness(&w.k, &anyone.pubkey(), w.ws[i].addr, &op, web_result::FETCH_FAILED, failed[j].clone(), 0);
                w.h.ok(&[ix::create_ata_idempotent(&anyone.pubkey(), &op, &usdc, &TOKEN_PROGRAM), pay], &anyone, &[]);
                assert_eq!(w.h.usdc_of(&op), WITNESS_FEE, "a failed fetch is still paid");
            }
            let close = w.close;
            w.h.set_time(close + GRACE as i64);
            assert!(w.try_settle(&anyone, &anyone.pubkey()).unwrap_err().contains("NothingToSettle"));
            w.h.set_time(close + GRACE as i64 + 1);
            w.try_settle(&anyone, &anyone.pubkey()).unwrap();
            assert_eq!(w.outcome(), outcome::INVALID);
            row.locked = format!("close − 15 s → close + grace ({GRACE} s)");
            row.next = "anyone settles INVALID and takes the bounty; witnesses paid for failed fetches";
        }
        "coordinated silence (nobody posts)" => {
            let close = w.close;
            w.h.set_time(close + GRACE as i64);
            assert!(w.try_settle(&anyone, &anyone.pubkey()).unwrap_err().contains("NothingToSettle"));
            w.h.set_time(close + GRACE as i64 + 1);
            w.try_settle(&anyone, &anyone.pubkey()).unwrap();
            assert_eq!(w.outcome(), outcome::INVALID);
            row.locked = format!("close − 15 s → close + grace ({GRACE} s)");
            row.next = "anyone settles INVALID and takes the bounty; creator reclaims witness budget a day later";
        }
        "claim censored until after close + grace" => {
            let close = w.close;
            w.h.set_time(close + GRACE as i64 + 1);
            let i = claim_by(&w, &k, close + GRACE as i64 - 10, web_result::HOLDS);
            assert!(w.try_tx(i, &claimant).unwrap_err().contains("StatementTooOld"));
            w.try_settle(&anyone, &anyone.pubkey()).unwrap();
            assert_eq!(w.outcome(), outcome::INVALID);
            row.locked = format!("close − 15 s → close + grace ({GRACE} s)");
            row.next = "nobody can post evidence any more; anyone settles INVALID";
        }
        "challenge censored past the window" => {
            w.h.set_time(t + 20);
            let i = claim_by(&w, &k, t + 5, web_result::HOLDS);
            w.try_tx(i, &claimant).unwrap();
            let end = w.h.market(&w.k.market).challenge_end_slot;
            w.h.warp(end - w.h.slot());
            let dissent: Vec<(usize, i64)> = (0..=f).map(|j| (j, t + 30 + j as i64)).collect();
            let i = w.challenge(&challenger.pubkey(), web_result::DOES_NOT_HOLD, &dissent);
            assert!(w.try_tx(i, &challenger).unwrap_err().contains("WrongPhase"));
            w.try_settle(&anyone, &claimant.pubkey()).unwrap();
            row.truth = "in doubt";
            assert_eq!(w.outcome(), outcome::YES, "a challenge that lands after the window has no effect");
            row.locked = slots_text(end - w.h.market(&w.k.market).obs_slot);
            row.next = "delaying the challenge by the window (600 slots) keeps the claim";
        }
        _ => unreachable!("{which}"),
    }
    let du = w.h.usdc_of(&challenger.pubkey()) as i128 - c_usdc as i128;
    let ds = c_sol as i128 - w.lamports_of(&challenger.pubkey()) as i128;
    if du != 0 || ds != 0 {
        row.challenger = format!("{} USDC{}, −{ds} lamports", usd(du), if du > 0 { " (bounty)" } else { "" });
    }
    row.outcome = outcome_name(w.outcome()).into();
    row.scenario = match which {
        "trustworthy source" => "trustworthy source",
        "honest contradiction (same minute)" => "honest contradiction (same minute)",
        "mutable source: flips for 30 s inside the minute, reverts" => "mutable source: flips for 30 s inside the minute, reverts",
        "mutable source: flips 120 s after the claim's readings" => "mutable source: flips 120 s after the claim's readings",
        "source outage (every fetch fails)" => "source outage (every fetch fails)",
        "coordinated silence (nobody posts)" => "coordinated silence (nobody posts)",
        "claim censored until after close + grace" => "claim censored until after close + grace",
        _ => "challenge censored past the window",
    };
    let _ = &w.creator;
    row
}

impl Web {
    fn lamports_of(&self, who: &Pubkey) -> u64 {
        self.h.svm.get_balance(who).unwrap_or(0)
    }
}

#[test]
fn g3_resolution_scenario_matrix() {
    let scenarios = [
        "trustworthy source",
        "honest contradiction (same minute)",
        "mutable source: flips for 30 s inside the minute, reverts",
        "mutable source: flips 120 s after the claim's readings",
        "source outage (every fetch fails)",
        "coordinated silence (nobody posts)",
        "claim censored until after close + grace",
        "challenge censored past the window",
    ];
    let mut rows = Vec::new();
    for (n, k) in CONFIGS {
        for s in scenarios {
            rows.push(web_scenario(n, k, s));
        }
    }
    print_wrows("G3.M web-proof scenarios (FinalResult mode, grace 3,600 s, challenge window 600 slots, bounty 1 USDC)", &rows);
}

#[test]
fn g3_collusion_thresholds() {
    // For every configuration and every number c of colluding witnesses:
    //  - a false claim (truth NO, they sign YES) posts iff c ≥ k; then only
    //    n − c ≤ f honest witnesses remain, one short of a challenge;
    //  - a false challenge against a true claim forces INVALID iff c ≥ f + 1;
    //  - no liar is slashable: their false readings carry different seconds
    //    from anything else they signed.
    println!("\nG3.C colluding witnesses (c of n lie; claim needs k = n − f, challenge needs f + 1)");
    println!("| n/k (f) | colluders c | false claim posts | honest left can void it | settles | false challenge voids a true claim (poster gets the bounty) | liar slashable |");
    println!("|---|---|---|---|---|---|---|");
    for (n, thr) in CONFIGS {
        let f = n - thr as usize;
        for c in 1..=n {
            // False claim.
            let mut w = Web::new(n, thr, WebMode::FinalResult);
            let (p, anyone) = (w.h.user(0), w.h.user(0));
            let t = NOW + 100;
            w.h.set_time(t + 20);
            // A claim carries exactly k readings.
            let liars: Vec<(usize, i64)> = (0..c.min(thr as usize)).map(|i| (i, t + i as i64)).collect();
            let i = w.claim(&p.pubkey(), web_result::HOLDS, &liars);
            let posted = w.try_tx(i, &p).is_ok();
            assert_eq!(posted, c >= thr as usize, "n={n} k={thr} c={c}");
            let (mut honest_voids, mut settled) = (false, "-".to_string());
            if posted {
                let honest: Vec<(usize, i64)> = (c..n).map(|i| (i, t + 10 + i as i64)).collect();
                if !honest.is_empty() {
                    let i = w.challenge(&anyone.pubkey(), web_result::DOES_NOT_HOLD, &honest);
                    honest_voids = w.try_tx(i, &anyone).is_ok();
                }
                assert!(!honest_voids, "only n − c ≤ f honest witnesses remain");
                w.settle_after_window(&anyone, &p.pubkey());
                settled = format!("{} (false)", outcome_name(w.outcome()));
                assert_eq!(w.outcome(), outcome::YES);
            }
            // False challenge against a true claim signed by the last k witnesses.
            let mut w = Web::new(n, thr, WebMode::FinalResult);
            let (p, liar_poster) = (w.h.user(0), w.h.user(0));
            w.h.set_time(t + 20);
            let signers: Vec<(usize, i64)> = (n - thr as usize..n).map(|i| (i, t + i as i64)).collect();
            let i = w.claim(&p.pubkey(), web_result::HOLDS, &signers);
            w.try_tx(i, &p).unwrap();
            w.h.set_time(t + 50);
            let lies: Vec<(usize, i64)> = (0..c.min(4)).map(|i| (i, t + 20 + i as i64)).collect();
            let i = w.challenge(&liar_poster.pubkey(), web_result::DOES_NOT_HOLD, &lies);
            let voided = w.try_tx(i, &liar_poster).is_ok();
            assert_eq!(voided, c > f, "n={n} k={thr} c={c}");
            if voided {
                // The false challenge settles INVALID and its poster takes the bounty.
                w.settle_after_window(&p, &liar_poster.pubkey());
                assert_eq!(w.outcome(), outcome::INVALID);
                assert_eq!(w.h.usdc_of(&liar_poster.pubkey()), BOUNTY);
            }
            // A liar who also signed the true claim: its two readings carry
            // different seconds, so they prove nothing.
            let liar = 0usize;
            let yes_t = if liar >= n - thr as usize { t + liar as i64 } else { t + 1 };
            let a = statement(yes_t, web_result::HOLDS, web_result::HOLDS, 200);
            let b = statement(t + 20, web_result::DOES_NOT_HOLD, web_result::DOES_NOT_HOLD, 200);
            let rep = w.h.user(0);
            let sl = ix::slash_witness(&rep.pubkey(), &w.ws[liar].addr, a.clone(), sign_statement(&w.ws[liar].key, &a), b.clone(), sign_statement(&w.ws[liar].key, &b));
            let slashable = w.try_tx(sl, &rep).is_ok();
            assert!(!slashable);
            println!(
                "| {n}/{thr} ({f}) | {c} | {} | {} | {settled} | {} | {} |",
                if posted { "yes" } else { "no" },
                if posted { if honest_voids { "yes" } else { "no" } } else { "-" },
                if voided { "yes" } else { "no" },
                if slashable { "yes" } else { "no" }
            );
        }
    }
}

#[test]
fn g3_timing_late_submission_stake_reuse_and_restart() {
    println!("\nG3.T timing, stake reuse and restarts (4 witnesses, k = 3, f = 1 unless noted)");
    println!("| case | result |");
    println!("|---|---|");
    let t = NOW + 100;

    // Late submission: a reading is good for max_age seconds after its fetch.
    let mut w = Web::new(4, 3, WebMode::FinalResult);
    let p = w.h.user(0);
    w.h.set_time(t + MAX_AGE as i64 + 1);
    let i = w.claim(&p.pubkey(), web_result::HOLDS, &[(1, t), (2, t), (3, t)]);
    let late = w.try_tx(i, &p).unwrap_err();
    assert!(late.contains("StatementTooOld"));
    w.h.set_time(t + MAX_AGE as i64);
    let i = w.claim(&p.pubkey(), web_result::HOLDS, &[(1, t), (2, t + 1), (3, t + 2)]);
    w.try_tx(i, &p).unwrap();
    println!("| reading fetched at T, posted at T + {MAX_AGE} s | accepted |");
    println!("| reading fetched at T, posted at T + {} s | refused (StatementTooOld); a fresh fetch is needed |", MAX_AGE + 1);

    // A claim that lands in the last second of grace still gets a full challenge window.
    let mut w = Web::new(4, 3, WebMode::FinalResult);
    let (p, ch) = (w.h.user(0), w.h.user(0));
    let edge = w.close + GRACE as i64;
    w.h.set_time(edge);
    let i = w.claim(&p.pubkey(), web_result::HOLDS, &[(1, edge - 10), (2, edge - 9), (3, edge - 8)]);
    w.try_tx(i, &p).unwrap();
    w.h.warp(100);
    w.h.set_time(edge + 40);
    let i = w.challenge(&ch.pubkey(), web_result::DOES_NOT_HOLD, &[(0, edge - 5), (1, edge - 4)]);
    w.try_tx(i, &ch).unwrap();
    println!("| claim posted at close + grace exactly | accepted; challenge still possible for 600 slots after it |");

    // BeforeDeadline: a YES reading fetched before close must be posted within max_age.
    let mut w = Web::new(4, 3, WebMode::BeforeDeadline);
    let p = w.h.user(0);
    let close = w.close;
    w.h.set_time(close - 5 + MAX_AGE as i64 + 1);
    let i = w.claim(&p.pubkey(), web_result::HOLDS, &[(1, close - 5), (2, close - 5), (3, close - 5)]);
    assert!(w.try_tx(i, &p).unwrap_err().contains("StatementTooOld"));
    println!("| before-deadline YES fetched at close − 5 s, posted max_age + 1 s later | refused (StatementTooOld) |");

    // Stake reuse: one set of witnesses backs many markets; colluding k settle
    // all of them falsely and nothing they signed is slashable.
    let mut h = H::new();
    let creator = h.user(100_000 * USDC);
    let ws: Vec<W> = (1..=4u8).map(|s| register(&mut h, s, 0)).collect();
    let stake_before: Vec<u64> = ws.iter().map(|w| h.svm.get_balance(&pda::witness(&w.addr)).unwrap()).collect();
    let usdc = h.usdc;
    let markets = 10usize;
    let mut keys = Vec::new();
    let mut subsidies = 0u64;
    for j in 0..markets {
        let spec = web_spec(&ws, 3, NOW + 7_200 + j as i64, WebMode::FinalResult);
        let (m, ixs) = ix::create_and_open(&creator.pubkey(), &spec, &web_params(), &usdc, &TOKEN_PROGRAM);
        h.ok(&ixs, &creator, &[]);
        subsidies += h.market(&m).subsidy;
        keys.push(MarketKeys::from_market(m, &h.market(&m)));
    }
    let poster = h.user(0);
    h.set_time(t + 20);
    for k in &keys {
        let s: Vec<Sighting> = (0..3).map(|i| signed(&ws[i], t + i as i64, web_result::HOLDS)).collect();
        let who: Vec<[u8; 20]> = ws[..3].iter().map(|w| w.addr).collect();
        h.ok(&[ix::observe_web(k, URL, 0, &poster.pubkey(), web_result::HOLDS, s, &who)], &poster, &[]);
    }
    h.warp(CH_SLOTS as u64);
    for k in &keys {
        h.ok(&[ix::create_ata_idempotent(&poster.pubkey(), &poster.pubkey(), &usdc, &TOKEN_PROGRAM), ix::settle_web(k, &poster.pubkey(), &poster.pubkey())], &poster, &[]);
        assert_eq!(h.market(&k.market).outcome, outcome::YES);
    }
    let stake_after: Vec<u64> = ws.iter().map(|w| h.svm.get_balance(&pda::witness(&w.addr)).unwrap()).collect();
    assert_eq!(stake_before, stake_after, "no penalty applies to a false reading that isn't an equivocation");
    println!(
        "| same 4 witnesses (0.5 SOL stake each) listed by {markets} markets; 3 colluders settle all {markets} | all settled YES; stake unchanged; LP subsidies at risk {} USDC; poster earned {} USDC bounties |",
        usd0(subsidies as i128),
        usd0(h.usdc_of(&poster.pubkey()) as i128)
    );
    // Horizon: nobody can list a witness further ahead than it allowed.
    let short = register(&mut h, 9, 7 * 86_400);
    let mut far = web_spec(std::slice::from_ref(&short), 1, NOW + 30 * 86_400, WebMode::FinalResult);
    if let Rule::WebProof { observe_after, .. } = &mut far.rule {
        *observe_after = far.close_ts;
    }
    let (_, ixs) = ix::create_and_open(&creator.pubkey(), &far, &web_params(), &usdc, &TOKEN_PROGRAM);
    h.fails_with(&ixs, &creator, &[], "WitnessHorizon");
    println!("| witness with a 7-day horizon listed by a market closing in 30 days | refused (WitnessHorizon) |");

    // Restart: one witness offline when the result appears.
    for (n, thr) in [(4usize, 3u8), (3, 3)] {
        let mut w = Web::new(n, thr, WebMode::FinalResult);
        let p = w.h.user(0);
        w.h.set_time(t + 20);
        let online: Vec<(usize, i64)> = (1..n).map(|i| (i, t + i as i64)).collect();
        let i = w.claim(&p.pubkey(), web_result::HOLDS, &online[..online.len().min(thr as usize)]);
        let ok_without = w.try_tx(i, &p).is_ok();
        assert_eq!(ok_without, n - 1 >= thr as usize);
        let mut after = "claim posted without it".to_string();
        if !ok_without {
            // Back up an hour later: a fresh reading from every witness settles it.
            w.h.set_time(t + 3_600);
            let all: Vec<(usize, i64)> = (0..n).map(|i| (i, t + 3_590 + i as i64)).collect();
            let i = w.claim(&p.pubkey(), web_result::HOLDS, &all);
            w.try_tx(i, &p).unwrap();
            after = "claim impossible while it is down; posted after it came back (before close + grace)".into();
        }
        // It can still be paid for its own reading after the restart.
        let usdc = w.h.usdc;
        let op = w.ws[0].operator.pubkey();
        let r = signed(&w.ws[0], w.h.now() - 1, web_result::HOLDS);
        let pay = ix::pay_witness(&w.k, &p.pubkey(), w.ws[0].addr, &op, web_result::HOLDS, r, 0);
        w.h.ok(&[ix::create_ata_idempotent(&p.pubkey(), &op, &usdc, &TOKEN_PROGRAM), pay], &p, &[]);
        println!("| {n}/{thr}: one witness restarts while the result appears | {after}; it is paid for its reading after restart |");
    }

    // Restart hazard: a witness that loses its state and fetches again within
    // the same second, getting different bytes for the same result.
    let mut h = H::new();
    let w0 = register(&mut h, 1, 0);
    let rep = h.user(0);
    let a = statement(t, web_result::HOLDS, 1, 200);
    let b = statement(t, web_result::HOLDS, 2, 200);
    let same_second = h.send(&[ix::slash_witness(&rep.pubkey(), &w0.addr, a.clone(), sign_statement(&w0.key, &a), b.clone(), sign_statement(&w0.key, &b))], &rep, &[]).is_ok();
    let c = statement(t + 1, web_result::HOLDS, 2, 200);
    let w1 = register(&mut h, 2, 0);
    let a1 = statement(t, web_result::HOLDS, 1, 200);
    let next_second = h.send(&[ix::slash_witness(&rep.pubkey(), &w1.addr, a1.clone(), sign_statement(&w1.key, &a1), c.clone(), sign_statement(&w1.key, &c))], &rep, &[]).is_ok();
    assert!(!next_second, "readings from different seconds are never an equivocation");
    println!(
        "| restarted witness re-signs the same second, same result, different page bytes | slashable: {} (stake 0.5 SOL: half to reporter, half burned) |",
        if same_second { "yes" } else { "no" }
    );
    println!("| restarted witness re-signs one second later | slashable: no |");
}
