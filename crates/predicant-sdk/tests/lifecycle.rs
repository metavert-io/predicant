mod common;

use common::*;
use predicant::pyth::PriceReading;
use predicant_sdk::ix::{self, MarketKeys};
use predicant_sdk::{feeds, order_state, outcome, pda, side, status, Cmp, EventSpec, MarketParams, Rule};
use solana_keypair::Keypair;
use solana_signer::Signer;

fn sol_feed() -> [u8; 32] {
    feeds::by_symbol("SOL/USD").unwrap().id()
}

fn price_spec(close_ts: i64, threshold_usd: i64) -> EventSpec {
    EventSpec {
        version: 1,
        rule: Rule::PythPrice {
            feed_id: sol_feed(),
            cmp: Cmp::Gte,
            threshold: threshold_usd * 100_000_000,
            expo: -8,
            max_conf_bps: 100,
            max_delay_secs: 60,
        },
        close_ts,
    }
}

fn params() -> MarketParams {
    MarketParams {
        b: 100 * USDC,
        initial_price_bps: 5000,
        fee_bps: 100,
        batch_slots: 5,
        challenge_slots: 20,
        keeper_bounty: 2 * USDC,
        max_vault: 0,
    }
}

fn reading(price_usd_e8: i64, publish_time: i64) -> PriceReading {
    PriceReading { feed_id: sol_feed(), price: price_usd_e8, conf: 1_000_000, expo: -8, publish_time }
}

fn create(h: &mut H, creator: &Keypair, spec: &EventSpec, p: &MarketParams) -> MarketKeys {
    let usdc = h.usdc;
    let (market, ixs) = ix::create_and_open(&creator.pubkey(), spec, p, &usdc, &predicant_sdk::TOKEN_PROGRAM);
    h.ok(&ixs, creator, &[]);
    let m = h.market(&market);
    MarketKeys::from_market(market, &m)
}

/// Clear the batch (the program decides what fills), then push every claim.
/// Returns the indexes of the orders the program left out.
fn clear_and_claim(h: &mut H, k: &MarketKeys, keeper: &Keypair, batch_id: u64) -> Vec<usize> {
    let ata = ix::create_ata_idempotent(&keeper.pubkey(), &keeper.pubkey(), &k.collateral_mint, &k.collateral_program);
    h.ok(&[ata, ix::clear_batch(k, &keeper.pubkey(), batch_id)], keeper, &[]);
    let b = h.batch(&k.market, batch_id);
    let left_out = b.orders.iter().enumerate().filter(|(_, o)| o.state == order_state::EXCLUDED).map(|(i, _)| i).collect();
    for (i, o) in b.orders.iter().enumerate() {
        h.ok(&[ix::claim_order(k, &keeper.pubkey(), batch_id, i as u8, &o.owner, o.side)], keeper, &[]);
    }
    left_out
}

#[test]
fn price_market_full_lifecycle() {
    let mut h = H::new();
    let creator = h.user(1_000 * USDC);
    let alice = h.user(500 * USDC);
    let bob = h.user(500 * USDC);
    let carol = h.user(500 * USDC);
    let keeper = h.user(0);
    let close = NOW + 3_600;
    let spec = price_spec(close, 80);
    let k = create(&mut h, &creator, &spec, &params());

    let m = h.market(&k.market);
    assert!(m.opened);
    // Worst-case loss for a 50/50 open is b·ln2 ≈ 69.31 USDC.
    assert_eq!(m.subsidy, 69_314_721);
    assert_eq!(h.token_balance(&pda::vault(&k.market)), m.subsidy);
    assert_eq!(h.token_balance(&pda::escrow(&k.market)), 2 * USDC);

    // Batch 0: Alice and Carol buy YES, Bob buys NO, Carol with a limit too tight to fill.
    h.ok(&[ix::place_order(&k, &alice.pubkey(), 0, side::YES, true, 50 * USDC, 40 * USDC)], &alice, &[]);
    h.ok(&[ix::place_order(&k, &bob.pubkey(), 0, side::NO, true, 20 * USDC, 15 * USDC)], &bob, &[]);
    h.ok(&[ix::place_order(&k, &carol.pubkey(), 0, side::YES, true, 30 * USDC, 3 * USDC)], &carol, &[]);
    // Not clearable before the batch closes.
    h.fails_with(&[ix::clear_batch(&k, &keeper.pubkey(), 0)], &keeper, &[], "BatchStillOpen");
    h.warp(5);
    // The program, not the keeper, decides what fills.
    let left_out = clear_and_claim(&mut h, &k, &keeper, 0);
    assert_eq!(left_out, vec![2], "only Carol's too-tight order is left out");

    let b = h.batch(&k.market, 0);
    assert!(b.orders.iter().all(|o| o.state == order_state::CLAIMED));
    assert!(b.price_yes_e12 > 500_000_000_000 && b.price_yes_e12 < 1_000_000_000_000);
    assert_eq!(h.token_balance(&pda::outcome_ata(&alice.pubkey(), &k.yes_mint)), 50 * USDC);
    assert_eq!(h.token_balance(&pda::outcome_ata(&bob.pubkey(), &k.no_mint)), 20 * USDC);
    assert_eq!(h.usdc_of(&carol.pubkey()), 500 * USDC, "Carol is refunded in full");
    assert!(h.usdc_of(&keeper.pubkey()) > 0, "keeper earns a share of fees");
    let alice_paid = 500 * USDC - h.usdc_of(&alice.pubkey());
    let b0 = h.batch(&k.market, 0);
    assert_eq!(alice_paid, b0.orders[0].amount + b0.orders[0].fee);

    // Complete sets never move the price.
    let p_before = predicant_sdk::price_yes(&h.market(&k.market));
    h.ok(&[ix::sets(&k, &bob.pubkey(), 10 * USDC, true)], &bob, &[]);
    assert_eq!(predicant_sdk::price_yes(&h.market(&k.market)), p_before);
    h.ok(&[ix::sets(&k, &bob.pubkey(), 5 * USDC, false)], &bob, &[]);

    // Batch 1: Alice sells 20 YES.
    h.ok(&[ix::place_order(&k, &alice.pubkey(), 1, side::YES, false, 20 * USDC, 1)], &alice, &[]);
    h.warp(5);
    clear_and_claim(&mut h, &k, &keeper, 1);
    assert_eq!(h.token_balance(&pda::outcome_ata(&alice.pubkey(), &k.yes_mint)), 30 * USDC);
    h.ok(&[ix::close_batch(&k, 0, &alice.pubkey())], &keeper, &[]);

    // Trading stops at close.
    h.set_time(close);
    h.fails_with(&[ix::place_order(&k, &bob.pubkey(), 2, side::NO, true, USDC, USDC)], &bob, &[], "TradingClosed");

    // Observations: one published before close is refused; a late one is accepted,
    // then replaced by an earlier one during the challenge window.
    let feed_acct = Keypair::new().pubkey();
    let early_acct = Keypair::new().pubkey();
    h.set_pyth(&feed_acct, reading(79 * 100_000_000, close - 1));
    h.fails_with(&[ix::observe_pyth(&k.market, &keeper.pubkey(), &feed_acct)], &keeper, &[], "PublishedBeforeClose");
    h.set_time(close + 30);
    h.set_pyth(&feed_acct, reading(79 * 100_000_000, close + 20));
    h.ok(&[ix::observe_pyth(&k.market, &bob.pubkey(), &feed_acct)], &bob, &[]);
    h.set_pyth(&early_acct, reading(81 * 100_000_000, close + 2));
    h.ok(&[ix::observe_pyth(&k.market, &keeper.pubkey(), &early_acct)], &keeper, &[]);
    h.fails_with(&[ix::observe_pyth(&k.market, &bob.pubkey(), &feed_acct)], &bob, &[], "NotEarlier");
    let m = h.market(&k.market);
    assert_eq!(m.obs_publish_time, close + 2);
    assert_eq!(m.status, status::OBSERVED);

    h.fails_with(&[ix::settle(&k, &alice.pubkey(), &keeper.pubkey())], &alice, &[], "ChallengeWindowOpen");
    h.warp(20);
    let keeper_before = h.usdc_of(&keeper.pubkey());
    h.ok(&[ix::settle(&k, &alice.pubkey(), &keeper.pubkey())], &alice, &[]);
    let m = h.market(&k.market);
    assert_eq!(m.status, status::SETTLED);
    assert_eq!(m.outcome, outcome::YES, "81 ≥ 80");
    assert_eq!(h.usdc_of(&keeper.pubkey()) - keeper_before, 2 * USDC, "bounty goes to the deciding observer");

    // Redeem: YES pays 1, NO pays 0.
    let a0 = h.usdc_of(&alice.pubkey());
    h.ok(&[ix::redeem(&k, &alice.pubkey(), 30 * USDC, 0)], &alice, &[]);
    assert_eq!(h.usdc_of(&alice.pubkey()) - a0, 30 * USDC);
    let b0 = h.usdc_of(&bob.pubkey());
    h.ok(&[ix::redeem(&k, &bob.pubkey(), 5 * USDC, 25 * USDC)], &bob, &[]);
    assert_eq!(h.usdc_of(&bob.pubkey()) - b0, 5 * USDC);

    // Creator takes fees and every unit beyond what remaining winners can claim.
    let c0 = h.usdc_of(&creator.pubkey());
    h.ok(&[ix::creator_withdraw(&k)], &creator, &[]);
    assert!(h.usdc_of(&creator.pubkey()) > c0);
    let yes_left = h.supply(&k.yes_mint);
    assert_eq!(yes_left, 0);
    assert_eq!(h.token_balance(&pda::vault(&k.market)), 0);
}

#[test]
fn no_reading_in_time_settles_invalid_and_pays_half() {
    let mut h = H::new();
    let creator = h.user(1_000 * USDC);
    let alice = h.user(100 * USDC);
    let keeper = h.user(0);
    let close = NOW + 600;
    let k = create(&mut h, &creator, &price_spec(close, 90), &params());
    h.ok(&[ix::place_order(&k, &alice.pubkey(), 0, side::YES, true, 10 * USDC, 10 * USDC)], &alice, &[]);
    h.warp(5);
    clear_and_claim(&mut h, &k, &keeper, 0);
    h.set_time(close + 30);
    h.fails_with(&[ix::settle(&k, &keeper.pubkey(), &keeper.pubkey())], &keeper, &[], "NothingToSettle");
    // Past the reading window but inside the grace period: still too early for INVALID.
    h.set_time(close + 61);
    h.fails_with(&[ix::settle(&k, &keeper.pubkey(), &keeper.pubkey())], &keeper, &[], "NothingToSettle");
    h.set_time(close + 60 + 601);
    h.ok(&[ix::settle(&k, &keeper.pubkey(), &keeper.pubkey())], &keeper, &[]);
    assert_eq!(h.market(&k.market).outcome, outcome::INVALID);
    let a0 = h.usdc_of(&alice.pubkey());
    h.ok(&[ix::redeem(&k, &alice.pubkey(), 10 * USDC, 0)], &alice, &[]);
    assert_eq!(h.usdc_of(&alice.pubkey()) - a0, 5 * USDC);
}

#[test]
fn token_balance_market_settles_from_chain_state() {
    let mut h = H::new();
    let creator = h.user(1_000 * USDC);
    let funder = h.user(300 * USDC);
    let keeper = h.user(0);
    // "Will this funding account hold at least 250 USDC at close?"
    let target = pda::ata(&creator.pubkey(), &h.usdc, &predicant_sdk::TOKEN_PROGRAM);
    let close = NOW + 600;
    let spec = EventSpec {
        version: 1,
        rule: Rule::TokenBalance { account: target, cmp: Cmp::Gte, threshold: 250 * USDC },
        close_ts: close,
    };
    let k = create(&mut h, &creator, &spec, &params());
    h.set_time(close);
    h.fails_with(&[ix::observe_account(&k.market, &keeper.pubkey(), &funder.pubkey())], &keeper, &[], "WrongObservedAccount");
    h.ok(&[ix::observe_account(&k.market, &keeper.pubkey(), &target)], &keeper, &[]);
    let usdc = h.usdc;
    h.ok(&[ix::create_ata_idempotent(&keeper.pubkey(), &keeper.pubkey(), &usdc, &predicant_sdk::TOKEN_PROGRAM),
        ix::settle(&k, &keeper.pubkey(), &keeper.pubkey())], &keeper, &[]);
    let m = h.market(&k.market);
    assert_eq!(m.outcome, outcome::YES, "creator still holds > 250 USDC");
}

#[test]
fn same_event_shares_an_id_across_creators() {
    let mut h = H::new();
    let a = h.user(1_000 * USDC);
    let b = h.user(1_000 * USDC);
    let spec = price_spec(NOW + 3_600, 100);
    let ka = create(&mut h, &a, &spec, &params());
    let kb = create(&mut h, &b, &spec, &params());
    assert_ne!(ka.market, kb.market);
    assert_eq!(h.market(&ka.market).event_id, h.market(&kb.market).event_id);
    // The same creator cannot make a second market for the same event.
    let usdc = h.usdc;
    let (_, again) = ix::create_and_open(&a.pubkey(), &spec, &params(), &usdc, &predicant_sdk::TOKEN_PROGRAM);
    assert!(h.send(&again, &a, &[]).is_err());
}

#[test]
fn opening_price_sets_subsidy() {
    let mut h = H::new();
    let creator = h.user(1_000 * USDC);
    let mut p = params();
    p.initial_price_bps = 2000;
    let k = create(&mut h, &creator, &price_spec(NOW + 3_600, 120), &p);
    let m = h.market(&k.market);
    let price = predicant_sdk::price_yes(&m);
    assert!((price - 0.2).abs() < 1e-6);
    // b·ln(1/0.2) ≈ 160.94 USDC
    assert!(m.subsidy >= 160_943_791 && m.subsidy <= 160_943_795, "subsidy {}", m.subsidy);
}

#[test]
fn observation_of_chain_state_must_be_alone_and_closed_accounts_read_zero() {
    let mut h = H::new();
    let creator = h.user(1_000 * USDC);
    let keeper = h.user(0);
    let saver = h.user(0); // an empty account that will be closed before close
    let target = pda::ata(&saver.pubkey(), &h.usdc, &predicant_sdk::TOKEN_PROGRAM);
    let close = NOW + 600;
    let spec = EventSpec { version: 1, rule: Rule::TokenBalance { account: target, cmp: Cmp::Gte, threshold: 1 }, close_ts: close };
    let k = create(&mut h, &creator, &spec, &params());
    // Close the (empty) token account: CloseAccount = 9 [account, destination, owner].
    let close_ix = anchor_lang::solana_program::instruction::Instruction {
        program_id: predicant_sdk::TOKEN_PROGRAM,
        accounts: vec![
            anchor_lang::prelude::AccountMeta::new(target, false),
            anchor_lang::prelude::AccountMeta::new(saver.pubkey(), false),
            anchor_lang::prelude::AccountMeta::new_readonly(saver.pubkey(), true),
        ],
        data: vec![9],
    };
    h.ok(&[close_ix], &saver, &[]);
    h.set_time(close);
    // Bundling the observation with any other instruction is refused.
    let transfer = anchor_lang::solana_program::instruction::Instruction {
        program_id: anchor_lang::solana_program::system_program::ID,
        accounts: vec![
            anchor_lang::prelude::AccountMeta::new(keeper.pubkey(), true),
            anchor_lang::prelude::AccountMeta::new(creator.pubkey(), false),
        ],
        data: { let mut d = vec![2u8, 0, 0, 0]; d.extend_from_slice(&1u64.to_le_bytes()); d },
    };
    h.fails_with(&[transfer, ix::observe_account(&k.market, &keeper.pubkey(), &target)], &keeper, &[], "ObservationNotAlone");
    h.ok(&[ix::observe_account(&k.market, &keeper.pubkey(), &target)], &keeper, &[]);
    let m = h.market(&k.market);
    assert_eq!(m.obs_value, 0, "a closed account reads as zero");
    let usdc = h.usdc;
    h.ok(&[ix::create_ata_idempotent(&keeper.pubkey(), &keeper.pubkey(), &usdc, &predicant_sdk::TOKEN_PROGRAM), ix::settle(&k, &keeper.pubkey(), &keeper.pubkey())], &keeper, &[]);
    assert_eq!(h.market(&k.market).outcome, outcome::NO);
}

#[test]
fn price_markets_need_a_challenge_window() {
    let mut h = H::new();
    let creator = h.user(1_000 * USDC);
    let mut p = params();
    p.challenge_slots = 0;
    let usdc = h.usdc;
    let (_, ixs) = ix::create_and_open(&creator.pubkey(), &price_spec(NOW + 3_600, 90), &p, &usdc, &predicant_sdk::TOKEN_PROGRAM);
    h.fails_with(&ixs, &creator, &[], "BadRule");
}

fn worst_case_cu(n: u64) -> u64 {
    let mut h = H::new();
    let creator = h.user(1_000 * USDC);
    let keeper = h.user(0);
    let k = create(&mut h, &creator, &price_spec(NOW + 3_600, 80), &params());
    for i in 0..n {
        let u = h.user(10 * USDC);
        let side = if i % 2 == 0 { side::YES } else { side::NO };
        h.ok(&[ix::place_order(&k, &u.pubkey(), 0, side, true, 5 * USDC + i, USDC)], &u, &[]);
    }
    h.warp(5);
    match h.send(&[ix::clear_batch(&k, &keeper.pubkey(), 0)], &keeper, &[]) {
        Ok(m) => m.compute_units_consumed,
        Err(_) => u64::MAX,
    }
}

#[test]
#[ignore]
fn compute_profile() {
    for n in [1u64, 2, 4, 8, 16, 24, 32] {
        println!("{n} hopeless orders: {} CU", worst_case_cu(n));
    }
}

#[test]
fn worst_case_batch_fits_the_compute_budget() {
    let mut h = H::new();
    let creator = h.user(1_000 * USDC);
    let keeper = h.user(0);
    let k = create(&mut h, &creator, &price_spec(NOW + 3_600, 80), &params());
    // 32 orders, every one with a limit too tight to fill: the program must
    // leave all of them out, one clearing pass at a time.
    for i in 0..32u64 {
        let u = h.user(10 * USDC);
        let side = if i % 2 == 0 { side::YES } else { side::NO };
        h.ok(&[ix::place_order(&k, &u.pubkey(), 0, side, true, 5 * USDC + i, USDC)], &u, &[]);
    }
    h.warp(5);
    let meta = h.ok(&[ix::clear_batch(&k, &keeper.pubkey(), 0)], &keeper, &[]);
    println!("worst-case clear used {} compute units", meta.compute_units_consumed);
    assert!(meta.compute_units_consumed < 1_400_000);
    let b = h.batch(&k.market, 0);
    assert!(b.orders.iter().all(|o| o.state == order_state::EXCLUDED));
}

#[test]
fn dust_orders_are_refused_and_a_stale_batch_refunds_everyone() {
    let mut h = H::new();
    let creator = h.user(1_000 * USDC);
    let alice = h.user(500 * USDC);
    let keeper = h.user(0);
    let k = create(&mut h, &creator, &price_spec(NOW + 3_600, 80), &params());
    // Less than one whole share can't take one of the batch's 32 places.
    h.fails_with(&[ix::place_order(&k, &alice.pubkey(), 0, side::YES, true, USDC - 1, USDC)], &alice, &[], "ZeroAmount");
    h.ok(&[ix::place_order(&k, &alice.pubkey(), 0, side::YES, true, 50 * USDC, 40 * USDC)], &alice, &[]);
    // Nobody cleared it for ten minutes (say the search kept running out of
    // compute): anyone can then clear it with every order refunded.
    h.warp(5 + 1_500 + 1);
    let left_out = clear_and_claim(&mut h, &k, &keeper, 0);
    assert_eq!(left_out, vec![0]);
    assert_eq!(h.usdc_of(&alice.pubkey()), 500 * USDC, "refunded in full");
    assert_eq!(h.market(&k.market).next_to_clear, 1, "the market moves on");
}
