//! Sequence invariants: the compiled program in LiteSVM, driven through random
//! sequences of orders, clears, claims, complete-set mints and burns, then
//! settlement (YES, NO or INVALID), redemptions and the creator's withdrawal,
//! in random order. After every step the money and the tokens are checked
//! against the market's own books and the batches' orders:
//!
//! - the vault holds at least what it owes (every YES or every NO share that
//!   exists or is owed; after settlement, what the outcome pays);
//! - the escrow holds every refund and payment owed to orders plus its reserve,
//!   and the outcome escrows hold exactly the shares of sells not yet settled;
//! - YES and NO supplies equal the tokens holders and escrows hold, and the
//!   shares owed to filled buys match the market's pending counts;
//! - the collateral mint's supply equals the balances of every account that
//!   can hold it (nothing leaks);
//! - nobody is paid twice: a second claim fails, every redemption pays exactly
//!   what the outcome says, and redemptions plus the creator's withdrawals never
//!   exceed the vault at settlement, which ends empty once everyone is paid.
//!
//! Seeded and quick by default. A longer run:
//!   PREDICANT_INVARIANT_SEEDS=200 PREDICANT_INVARIANT_STEPS=400 cargo test -p predicant-sdk --test invariants

mod common;

use anchor_lang::prelude::Pubkey;
use common::*;
use predicant::pyth::PriceReading;
use predicant::state::batch_status;
use predicant_sdk::ix::{self, MarketKeys};
use predicant_sdk::{feeds, order_state, outcome, pda, side, Cmp, EventSpec, MarketParams, TOKEN_PROGRAM};
use solana_keypair::Keypair;
use solana_signer::Signer;

/// splitmix64: a fixed, dependency-free stream per seed.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n.max(1)
    }
    fn range(&mut self, lo: u64, hi: u64) -> u64 {
        lo + self.below(hi - lo + 1)
    }
    fn chance(&mut self, pct: u64) -> bool {
        self.below(100) < pct
    }
}

fn env_or(name: &str, default: u64) -> u64 {
    std::env::var(name).ok().and_then(|v| v.parse().ok()).unwrap_or(default)
}

const LEVEL_USD: i64 = 80;

struct World {
    h: H,
    k: MarketKeys,
    creator: Keypair,
    keeper: Keypair,
    traders: Vec<Keypair>,
    close: i64,
    /// Settlement: the vault then, and what has left it since.
    settled_vault: Option<u64>,
    paid_since_settle: u64,
    stats: Stats,
}

#[derive(Default, Debug)]
struct Stats {
    placed: u64,
    place_refused: u64,
    clears: u64,
    filled: u64,
    claims: u64,
    sets: u64,
    redeems: u64,
    withdrawals: u64,
}

impl World {
    fn new(rng: &mut Rng) -> World {
        let mut h = H::new();
        let creator = h.user(100_000 * USDC);
        let keeper = h.user(0);
        let traders: Vec<Keypair> = (0..5).map(|_| h.user(3_000 * USDC)).collect();
        let close = NOW + 6 * 3_600;
        let spec = EventSpec {
            version: 1,
            rule: sol_price_rule(predicant_sdk::PriceTest::Level { cmp: Cmp::Gte, level: LEVEL_USD * 100_000_000 }),
            close_ts: close,
        };
        // At least the program's minimum (one cent).
        let order_fee = [USDC / 100, USDC / 10, USDC / 2][rng.below(3) as usize];
        let clear_reward = if rng.chance(50) { order_fee / 2 } else { 0 };
        let p = MarketParams {
            b: [10, 100, 1_000, 20_000][rng.below(4) as usize] * USDC,
            initial_price_bps: rng.range(300, 9_700) as u16,
            fee_bps: [0, 100, 200, 700][rng.below(4) as usize],
            batch_slots: 5,
            challenge_slots: predicant::instructions::create_market::MIN_PRICE_CHALLENGE_SLOTS,
            keeper_bounty: 2 * USDC,
            max_vault: 0,
            witness_fee: 0,
            clear_reward,
            clear_reserve: clear_reward * 20,
            order_fee,
        };
        let k = h.open_market(&creator, &spec, &p, 72 * 100_000_000);
        World { h, k, creator, keeper, traders, close, settled_vault: None, paid_since_settle: 0, stats: Stats::default() }
    }

    fn holders(&self) -> Vec<Pubkey> {
        let mut v: Vec<_> = self.traders.iter().map(|t| t.pubkey()).collect();
        v.push(self.creator.pubkey());
        v.push(self.keeper.pubkey());
        v
    }

    fn outcome_balance(&self, owner: &Pubkey, sd: u8) -> u64 {
        self.h.token_balance(&pda::outcome_ata(owner, &self.k.outcome_mint(sd)))
    }

    /// The batch the next order joins (as place_order decides).
    fn open_batch(&self) -> u64 {
        let m = self.h.market(&self.k.market);
        if m.open_batch_live && self.h.slot() < m.open_batch_close_slot { m.next_batch_id - 1 } else { m.next_batch_id }
    }

    fn batches(&self) -> Vec<(u64, predicant_sdk::Batch)> {
        let m = self.h.market(&self.k.market);
        (0..m.next_batch_id)
            .filter_map(|id| self.h.svm.get_account(&pda::batch(&self.k.market, id)).map(|a| (id, predicant_sdk::decode_batch(&a.data).unwrap())))
            .collect()
    }

    // ------------------------------------------------------------ actions

    fn place(&mut self, rng: &mut Rng) {
        let t = self.traders[rng.below(self.traders.len() as u64) as usize].insecure_clone();
        let sd = if rng.chance(50) { side::YES } else { side::NO };
        let held = self.outcome_balance(&t.pubkey(), sd);
        let sell = held >= USDC && rng.chance(35);
        let (shares, limit) = if sell {
            let shares = rng.range(USDC, held.min(400 * USDC));
            // The least it will take: from nothing to about the full share value.
            (shares, shares / 100 * rng.below(101))
        } else {
            let shares = rng.range(USDC, 300 * USDC);
            let most = shares + shares / 50 + 1;
            (shares, (most / 100 * rng.range(5, 100)).max(1))
        };
        let id = self.open_batch();
        match self.h.send(&[ix::place_order(&self.k, &t.pubkey(), id, sd, !sell, shares, limit)], &t, &[]) {
            Ok(_) => self.stats.placed += 1,
            // Out of money, batch full, too close to the end of trading: all legitimate refusals.
            Err(_) => self.stats.place_refused += 1,
        }
    }

    /// Clear the oldest batch if it has closed. A closed batch must always clear.
    fn clear(&mut self) -> bool {
        let m = self.h.market(&self.k.market);
        if m.next_to_clear >= m.next_batch_id {
            return false;
        }
        let id = m.next_to_clear;
        if self.h.slot() < self.h.batch(&self.k.market, id).close_slot {
            return false;
        }
        let keeper = self.keeper.insecure_clone();
        let ata = ix::create_ata_idempotent(&keeper.pubkey(), &keeper.pubkey(), &self.k.collateral_mint, &self.k.collateral_program);
        self.h.ok(&[ata, ix::clear_batch(&self.k, &keeper.pubkey(), id)], &keeper, &[]);
        let b = self.h.batch(&self.k.market, id);
        self.stats.clears += 1;
        self.stats.filled += b.orders.iter().filter(|o| o.state == order_state::FILLED).count() as u64;
        true
    }

    /// Claim one order from a cleared batch; a second claim of it must fail.
    fn claim(&mut self, rng: &mut Rng) -> bool {
        let open: Vec<(u64, usize, predicant_sdk::Order)> = self
            .batches()
            .into_iter()
            .filter(|(_, b)| b.status == batch_status::CLEARED)
            .flat_map(|(id, b)| b.orders.into_iter().enumerate().filter(|(_, o)| o.state != order_state::CLAIMED).map(move |(i, o)| (id, i, o)))
            .collect();
        if open.is_empty() {
            return false;
        }
        let (id, i, o) = open[rng.below(open.len() as u64) as usize];
        let keeper = self.keeper.insecure_clone();
        let before = self.h.usdc_of(&o.owner);
        self.h.ok(&[ix::claim_order(&self.k, &keeper.pubkey(), id, i as u8, &o.owner, o.side)], &keeper, &[]);
        let got = self.h.usdc_of(&o.owner) - before;
        let want = match (o.state, o.is_buy) {
            (order_state::FILLED, true) => o.limit - o.amount - o.fee,
            (order_state::FILLED, false) => o.amount - o.fee,
            (order_state::EXCLUDED, true) => o.limit,
            _ => 0,
        };
        assert_eq!(got, want, "claim {id}/{i} paid {got}, owed {want}");
        self.h.fails_with(&[ix::claim_order(&self.k, &keeper.pubkey(), id, i as u8, &o.owner, o.side)], &keeper, &[], "AlreadyClaimed");
        self.stats.claims += 1;
        true
    }

    fn sets(&mut self, rng: &mut Rng) {
        let t = self.traders[rng.below(self.traders.len() as u64) as usize].insecure_clone();
        let both = self.outcome_balance(&t.pubkey(), side::YES).min(self.outcome_balance(&t.pubkey(), side::NO));
        let (amount, mint) = if both > 0 && rng.chance(50) { (rng.range(1, both), false) } else { (rng.range(1, 50 * USDC), true) };
        if self.h.send(&[ix::sets(&self.k, &t.pubkey(), amount, mint)], &t, &[]).is_ok() {
            self.stats.sets += 1;
        }
    }

    fn step_time(&mut self, rng: &mut Rng) {
        let slots = rng.range(1, 7);
        let ts = self.h.now() + rng.below(20) as i64;
        self.h.warp(slots);
        self.h.set_time(ts.min(self.close - 1));
    }

    // ------------------------------------------------------------ settlement

    fn settle(&mut self, rng: &mut Rng) {
        // Every batch clears first (a stale one refunds everyone).
        self.h.set_time(self.close);
        for _ in 0..200 {
            self.h.warp(6);
            if !self.clear() && self.h.market(&self.k.market).next_to_clear >= self.h.market(&self.k.market).next_batch_id {
                break;
            }
            self.check();
        }
        let keeper = self.keeper.insecure_clone();
        let result = rng.below(3);
        if result == 2 {
            // No reading in time: INVALID at the averaged price after the grace period.
            self.h.set_time(self.close + 120 + predicant::instructions::resolve::INVALID_GRACE_SECS + 1);
            self.h.ok(&[ix::settle(&self.k, &keeper.pubkey(), &keeper.pubkey())], &keeper, &[]);
        } else {
            let price = if result == 0 { LEVEL_USD + 1 } else { LEVEL_USD - 1 } * 100_000_000;
            let feed = feeds::by_symbol("SOL/USD").unwrap().id();
            let reading = |t: i64| PriceReading { feed_id: feed, price, conf: 1_000_000, expo: -8, publish_time: t, prev_publish_time: t - 1 };
            self.h.set_time(self.close + 70);
            let accts: Vec<_> = (0..3).map(|_| Keypair::new().pubkey()).collect();
            for (i, (a, t)) in accts.iter().zip([self.close + 2, self.close + 31, self.close + 61]).enumerate() {
                self.h.set_pyth(a, reading(t));
                self.h.ok(&[ix::observe_pyth(&self.k.market, &keeper.pubkey(), a, i as u8)], &keeper, &[]);
            }
            self.h.warp(predicant::instructions::create_market::MIN_PRICE_CHALLENGE_SLOTS as u64);
            self.h.ok(&[ix::settle_price(&self.k, &keeper.pubkey(), &keeper.pubkey())], &keeper, &[]);
        }
        let m = self.h.market(&self.k.market);
        let want = [outcome::YES, outcome::NO, outcome::INVALID][result as usize];
        assert_eq!(m.outcome, want);
        self.settled_vault = Some(self.h.token_balance(&pda::vault(&self.k.market)));
    }

    /// Redeem part or all of someone's tokens; it pays exactly what the outcome says.
    fn redeem(&mut self, rng: &mut Rng) -> bool {
        let holders = self.holders();
        let who: Vec<_> = holders.iter().filter(|o| self.outcome_balance(o, side::YES) + self.outcome_balance(o, side::NO) > 0).collect();
        if who.is_empty() {
            return false;
        }
        let owner = *who[rng.below(who.len() as u64) as usize];
        let signer = self.signer_of(&owner);
        let (hy, hn) = (self.outcome_balance(&owner, side::YES), self.outcome_balance(&owner, side::NO));
        let take = |rng: &mut Rng, h: u64| if h == 0 { 0 } else if rng.chance(60) { h } else { rng.range(0, h) };
        let (mut y, mut n) = (take(rng, hy), take(rng, hn));
        if y == 0 && n == 0 {
            // Something must be redeemed: all of one side.
            if hy > 0 { y = hy } else { n = hn }
        }
        let m = self.h.market(&self.k.market);
        let want = match m.outcome {
            outcome::YES => y,
            outcome::NO => n,
            _ => predicant::invalid::payout(y, n, m.invalid_yes_ppm()),
        };
        let before = self.h.usdc_of(&owner);
        self.h.ok(&[ix::redeem(&self.k, &owner, y, n)], &signer, &[]);
        let got = self.h.usdc_of(&owner) - before;
        assert_eq!(got, want, "redeem of {y} YES + {n} NO paid {got}, outcome says {want}");
        // Redeeming more than is held fails: the tokens are gone.
        self.h.fails_with(&[ix::redeem(&self.k, &owner, hy - y + 1, 0)], &signer, &[], "");
        self.paid_since_settle += got;
        self.stats.redeems += 1;
        true
    }

    fn withdraw(&mut self) {
        let creator = self.creator.insecure_clone();
        let vault = pda::vault(&self.k.market);
        let v0 = self.h.token_balance(&vault);
        if self.h.send(&[ix::creator_withdraw(&self.k)], &creator, &[]).is_ok() {
            self.paid_since_settle += v0 - self.h.token_balance(&vault);
            self.stats.withdrawals += 1;
        }
    }

    fn signer_of(&self, owner: &Pubkey) -> Keypair {
        if *owner == self.creator.pubkey() {
            return self.creator.insecure_clone();
        }
        if *owner == self.keeper.pubkey() {
            return self.keeper.insecure_clone();
        }
        self.traders.iter().find(|t| t.pubkey() == *owner).unwrap().insecure_clone()
    }

    // ------------------------------------------------------------ the invariants

    fn check(&self) {
        let h = &self.h;
        let k = &self.k;
        let m = h.market(&k.market);
        let vault = h.token_balance(&pda::vault(&k.market));
        let escrow = h.token_balance(&pda::escrow(&k.market));
        let (ys, ns) = (h.supply(&k.yes_mint) as u128, h.supply(&k.no_mint) as u128);

        // What the batches say is owed, derived from their orders.
        let (mut owed, mut pend_yes, mut pend_no, mut esc_yes, mut esc_no, mut open_buys) = (0u128, 0u64, 0u64, 0u64, 0u64, 0u64);
        for (_, b) in self.batches() {
            if b.status == batch_status::OPEN {
                owed += b.order_fees as u128;
            }
            for o in &b.orders {
                let yes = o.side == side::YES;
                match (b.status, o.state, o.is_buy) {
                    (batch_status::OPEN, _, true) => {
                        owed += o.limit as u128;
                        open_buys += o.limit;
                    }
                    (batch_status::OPEN, _, false) => *(if yes { &mut esc_yes } else { &mut esc_no }) += o.shares,
                    (_, order_state::FILLED, true) => {
                        owed += (o.limit - o.amount - o.fee) as u128;
                        *(if yes { &mut pend_yes } else { &mut pend_no }) += o.shares;
                    }
                    (_, order_state::FILLED, false) => owed += (o.amount - o.fee) as u128,
                    (_, order_state::EXCLUDED, true) => owed += o.limit as u128,
                    (_, order_state::EXCLUDED, false) => *(if yes { &mut esc_yes } else { &mut esc_no }) += o.shares,
                    _ => {}
                }
            }
        }
        assert_eq!((m.pending_yes, m.pending_no), (pend_yes, pend_no), "pending shares disagree with the filled, unclaimed buys");
        assert_eq!(m.escrowed_buys, open_buys, "escrowed_buys disagrees with the open batches' buy limits");
        assert_eq!(h.token_balance(&pda::escrow_yes(&k.market)), esc_yes, "YES escrow holds other than the unsettled sells");
        assert_eq!(h.token_balance(&pda::escrow_no(&k.market)), esc_no, "NO escrow holds other than the unsettled sells");
        assert!(escrow as u128 >= owed + m.escrow_reserved as u128, "escrow {escrow} < owed {owed} + reserved {}", m.escrow_reserved);

        // Supplies are exactly the tokens held.
        let holders = self.holders();
        let held_yes: u128 = holders.iter().map(|o| self.outcome_balance(o, side::YES) as u128).sum::<u128>() + esc_yes as u128;
        let held_no: u128 = holders.iter().map(|o| self.outcome_balance(o, side::NO) as u128).sum::<u128>() + esc_no as u128;
        assert_eq!((ys, ns), (held_yes, held_no), "outcome supply != tokens held");

        // The vault covers what it owes.
        let (ly, ln) = (ys + m.pending_yes as u128, ns + m.pending_no as u128);
        let owes = if m.status == predicant_sdk::status::SETTLED {
            match m.outcome {
                outcome::YES => ly,
                outcome::NO => ln,
                _ => predicant::invalid::liability(ly, ln, m.invalid_yes_ppm()),
            }
        } else {
            ly.max(ln)
        };
        assert!(vault as u128 >= owes, "vault {vault} < owed {owes}");
        if m.status != predicant_sdk::status::SETTLED {
            assert_eq!(m.vault_tracked, vault, "the market's vault books disagree with the vault");
        }

        // No collateral leaks: the mint's supply is the sum of every account that can hold it.
        let mut accounts = holders.iter().map(|o| pda::ata(o, &h.usdc, &TOKEN_PROGRAM)).collect::<Vec<_>>();
        accounts.extend([pda::vault(&k.market), pda::escrow(&k.market), pda::fee_vault(&k.market)]);
        let total: u128 = accounts.iter().map(|a| h.token_balance(a) as u128).sum();
        assert_eq!(total, h.supply(&h.usdc) as u128, "collateral outside the known accounts");

        // After settlement, payouts never exceed what the vault held.
        if let Some(v) = self.settled_vault {
            assert!(self.paid_since_settle <= v, "paid {} from a vault of {v}", self.paid_since_settle);
            assert_eq!(vault, v - self.paid_since_settle, "the vault moved other than by payouts");
        }
    }
}

fn run(seed: u64, steps: u64) -> Stats {
    let mut rng = Rng(seed);
    let mut w = World::new(&mut rng);
    w.check();
    for _ in 0..steps {
        match rng.below(100) {
            0..=44 => w.place(&mut rng),
            45..=64 => w.step_time(&mut rng),
            65..=79 => {
                w.clear();
            }
            80..=91 => {
                // Leave some claims for after settlement.
                if rng.chance(70) {
                    w.claim(&mut rng);
                }
            }
            _ => w.sets(&mut rng),
        }
        w.check();
    }
    w.settle(&mut rng);
    w.check();
    // Claims, redemptions and withdrawals in random order until everyone is paid.
    for _ in 0..10_000 {
        let r = rng.below(10);
        let did = match r {
            0..=4 => w.claim(&mut rng),
            5..=8 => w.redeem(&mut rng),
            _ => {
                w.withdraw();
                true
            }
        };
        w.check();
        if !did && !w.claim(&mut rng) && !w.redeem(&mut rng) {
            break;
        }
    }
    // Everyone is paid: no tokens left, nothing owed, and the creator's last
    // withdrawal empties the vault.
    assert_eq!((w.h.supply(&w.k.yes_mint), w.h.supply(&w.k.no_mint)), (0, 0));
    w.withdraw();
    w.check();
    assert_eq!(w.h.token_balance(&pda::vault(&w.k.market)), 0, "the vault keeps money nobody can claim");
    w.stats
}

#[test]
fn random_sequences_keep_every_invariant() {
    let seeds = env_or("PREDICANT_INVARIANT_SEEDS", 6);
    let steps = env_or("PREDICANT_INVARIANT_STEPS", 120);
    let mut total = Stats::default();
    for seed in 0..seeds {
        let s = run(0xC0FFEE + seed, steps);
        total.placed += s.placed;
        total.place_refused += s.place_refused;
        total.clears += s.clears;
        total.filled += s.filled;
        total.claims += s.claims;
        total.sets += s.sets;
        total.redeems += s.redeems;
        total.withdrawals += s.withdrawals;
    }
    eprintln!("{total:?}");
    // Not vacuous: the runs really trade, clear, claim and redeem.
    assert!(total.filled >= seeds * 10, "too few fills: {total:?}");
    assert!(total.placed > total.place_refused, "most orders were refused: {total:?}");
    assert!(total.redeems >= seeds && total.claims >= seeds * 10, "{total:?}");
}
