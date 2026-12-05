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
        rule: sol_price_rule(predicant_sdk::PriceTest::Level { cmp: Cmp::Gte, level: threshold_usd * 100_000_000 }),
        close_ts,
    }
}

fn params() -> MarketParams {
    MarketParams {
        b: 100 * USDC,
        initial_price_bps: 5000,
        fee_bps: 100,
        batch_slots: 5,
        challenge_slots: predicant::instructions::create_market::MIN_PRICE_CHALLENGE_SLOTS,
        keeper_bounty: 2 * USDC,
        max_vault: 0,
        witness_fee: 0,
        clear_reward: 0,
        clear_reserve: 0,
        order_fee: USDC / 100,
    }
}

fn reading(price_usd_e8: i64, publish_time: i64) -> PriceReading {
    PriceReading { feed_id: sol_feed(), price: price_usd_e8, conf: 1_000_000, expo: -8, publish_time, prev_publish_time: publish_time - 1 }
}

fn create(h: &mut H, creator: &Keypair, spec: &EventSpec, p: &MarketParams) -> MarketKeys {
    h.open_market(creator, spec, p, 72 * 100_000_000)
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
    assert_eq!(h.usdc_of(&carol.pubkey()), 500 * USDC - USDC / 100, "Carol is refunded all but the placement fee");
    assert!(h.usdc_of(&keeper.pubkey()) > 0, "keeper earns a share of fees");
    let alice_paid = 500 * USDC - h.usdc_of(&alice.pubkey());
    let b0 = h.batch(&k.market, 0);
    assert_eq!(alice_paid, b0.orders[0].amount + b0.orders[0].fee + USDC / 100, "fill, trading fee and placement fee");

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

    // Readings: at close, +30 s and +60 s, each the feed's first update at or
    // after its time. One published before close is refused; a late one is
    // accepted, then replaced by an earlier one during its challenge window.
    let feed_acct = Keypair::new().pubkey();
    let early_acct = Keypair::new().pubkey();
    h.set_pyth(&feed_acct, reading(79 * 100_000_000, close - 1));
    h.fails_with(&[ix::observe_pyth(&k.market, &keeper.pubkey(), &feed_acct, 0)], &keeper, &[], "PublishedBeforeClose");
    h.fails_with(&[ix::observe_pyth(&k.market, &keeper.pubkey(), &feed_acct, 3)], &keeper, &[], "BadReadingSlot");
    h.set_time(close + 30);
    h.set_pyth(&feed_acct, reading(79 * 100_000_000, close + 20));
    h.ok(&[ix::observe_pyth(&k.market, &bob.pubkey(), &feed_acct, 0)], &bob, &[]);
    h.set_pyth(&early_acct, reading(81 * 100_000_000, close + 2));
    h.ok(&[ix::observe_pyth(&k.market, &keeper.pubkey(), &early_acct, 0)], &keeper, &[]);
    h.fails_with(&[ix::observe_pyth(&k.market, &bob.pubkey(), &feed_acct, 0)], &bob, &[], "NotEarlier");
    // An update from before +30 s can't stand for the second reading, and the
    // third reading time hasn't come yet.
    h.fails_with(&[ix::observe_pyth(&k.market, &bob.pubkey(), &feed_acct, 1)], &bob, &[], "PublishedBeforeClose");
    h.fails_with(&[ix::observe_pyth(&k.market, &bob.pubkey(), &feed_acct, 2)], &bob, &[], "NotClosed");
    assert_eq!(h.market(&k.market).status, status::OBSERVED);

    // A spike at +60 s alone doesn't decide: the median of 81, 83 and 60 is 81.
    h.set_time(close + 70);
    let second = Keypair::new().pubkey();
    let third = Keypair::new().pubkey();
    h.set_pyth(&second, reading(83 * 100_000_000, close + 31));
    h.set_pyth(&third, reading(60 * 100_000_000, close + 61));
    h.ok(&[ix::observe_pyth(&k.market, &bob.pubkey(), &second, 1), ix::observe_pyth(&k.market, &bob.pubkey(), &third, 2)], &bob, &[]);
    let m = h.market(&k.market);
    assert_eq!(m.obs_value, 81 * 100_000_000, "the market shows the median");
    assert_eq!(m.obs_publish_time, close + 2);

    h.fails_with(&[ix::settle_price(&k, &alice.pubkey(), &keeper.pubkey())], &alice, &[], "ChallengeWindowOpen");
    // Leaving the readings out can't skip them.
    h.fails_with(&[ix::settle(&k, &alice.pubkey(), &keeper.pubkey())], &alice, &[], "WrongPhase");
    h.warp(predicant::instructions::create_market::MIN_PRICE_CHALLENGE_SLOTS as u64);
    // The bounty goes to whoever posted the median reading.
    h.fails_with(&[ix::settle_price(&k, &alice.pubkey(), &bob.pubkey())], &alice, &[], "WrongOwner");
    let keeper_before = h.usdc_of(&keeper.pubkey());
    h.ok(&[ix::settle_price(&k, &alice.pubkey(), &keeper.pubkey())], &alice, &[]);
    let m = h.market(&k.market);
    assert_eq!(m.status, status::SETTLED);
    assert_eq!(m.outcome, outcome::YES, "median 81 ≥ 80");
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
fn no_reading_in_time_settles_invalid_at_the_averaged_price() {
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
    h.set_time(close + 121);
    h.fails_with(&[ix::settle(&k, &keeper.pubkey(), &keeper.pubkey())], &keeper, &[], "NothingToSettle");
    let m = h.market(&k.market);
    let spot = predicant::invalid::spot_ppm(&m.lmsr());
    let expected = predicant::invalid::advance(m.price_avg_ppm, spot, m.trading_end() - m.price_avg_ts);
    h.set_time(close + 120 + predicant::instructions::resolve::INVALID_GRACE_SECS + 1);
    h.ok(&[ix::settle(&k, &keeper.pubkey(), &keeper.pubkey())], &keeper, &[]);
    let m = h.market(&k.market);
    assert_eq!(m.outcome, outcome::INVALID);
    // The price held at about 0.52 for ten minutes after half all along: the
    // average moved a little above half.
    assert_eq!(m.invalid_yes_ppm(), expected);
    assert!(expected > 500_000 && expected < 510_000, "{expected}");
    let a0 = h.usdc_of(&alice.pubkey());
    h.ok(&[ix::redeem(&k, &alice.pubkey(), 10 * USDC, 0)], &alice, &[]);
    assert_eq!(h.usdc_of(&alice.pubkey()) - a0, predicant::invalid::payout(10 * USDC, 0, expected));
}

/// Settle a price market INVALID for lack of readings and return its keys.
fn trade_then_void(h: &mut H, legacy: bool) -> (MarketKeys, Keypair, Keypair, Keypair) {
    let creator = h.user(1_000 * USDC);
    let alice = h.user(200 * USDC);
    let bob = h.user(100 * USDC);
    let keeper = h.user(0);
    let close = NOW + 24 * 3_600;
    let k = create(h, &creator, &price_spec(close, 90), &params());
    if legacy {
        // A market opened before the average existed reads it as zero.
        let mut acct = h.svm.get_account(&k.market).unwrap();
        let mut m = h.market(&k.market);
        m.price_avg_ppm = 0;
        m.price_avg_ts = 0;
        let mut data = Vec::new();
        anchor_lang::AccountSerialize::try_serialize(&m, &mut data).unwrap();
        acct.data[..data.len()].copy_from_slice(&data);
        h.svm.set_account(k.market, acct).unwrap();
    }
    // An hour in, the market moves to about 77% YES and stays there.
    h.set_time(NOW + 3_600);
    h.ok(&[ix::place_order(&k, &alice.pubkey(), 0, side::YES, true, 140 * USDC, 120 * USDC)], &alice, &[]);
    h.ok(&[ix::place_order(&k, &bob.pubkey(), 0, side::NO, true, 20 * USDC, 15 * USDC)], &bob, &[]);
    h.warp(5);
    assert!(clear_and_claim(h, &k, &keeper, 0).is_empty());
    h.set_time(close + 120 + predicant::instructions::resolve::INVALID_GRACE_SECS + 1);
    let usdc = h.usdc;
    h.ok(&[ix::create_ata_idempotent(&keeper.pubkey(), &keeper.pubkey(), &usdc, &predicant_sdk::TOKEN_PROGRAM), ix::settle(&k, &keeper.pubkey(), &keeper.pubkey())], &keeper, &[]);
    assert_eq!(h.market(&k.market).outcome, outcome::INVALID);
    (k, creator, alice, bob)
}

#[test]
fn invalid_pays_what_the_market_said_tokens_were_worth() {
    let mut h = H::new();
    let (k, creator, alice, bob) = trade_then_void(&mut h, false);
    let m = h.market(&k.market);
    let spot = predicant::invalid::spot_ppm(&m.lmsr());
    let p = m.invalid_yes_ppm();
    assert!(spot > 760_000 && spot < 780_000, "spot {spot}");
    // Half for an hour, then the spot for 23 hours: the spot dominates.
    let expected = predicant::invalid::advance(500_000, spot, m.trading_end() - (NOW + 3_600));
    assert_eq!(p, expected);
    assert!(p > 740_000 && p < spot, "{p}");
    let (ay, bn) = (h.token_balance(&pda::outcome_ata(&alice.pubkey(), &k.yes_mint)), h.token_balance(&pda::outcome_ata(&bob.pubkey(), &k.no_mint)));
    assert_eq!((ay, bn), (140 * USDC, 20 * USDC));
    let (a0, b0) = (h.usdc_of(&alice.pubkey()), h.usdc_of(&bob.pubkey()));
    h.ok(&[ix::redeem(&k, &alice.pubkey(), ay, 0)], &alice, &[]);
    h.ok(&[ix::redeem(&k, &bob.pubkey(), 0, bn)], &bob, &[]);
    let (a_paid, b_paid) = (h.usdc_of(&alice.pubkey()) - a0, h.usdc_of(&bob.pubkey()) - b0);
    assert_eq!(a_paid, ay * p as u64 / 1_000_000);
    assert_eq!(b_paid, bn * (1_000_000 - p as u64) / 1_000_000);
    assert!(a_paid > 100 * USDC && b_paid < 6 * USDC, "YES ~0.75, NO ~0.25: {a_paid} {b_paid}");
    // The creator takes the rest, and the vault is never short.
    let c0 = h.usdc_of(&creator.pubkey());
    h.ok(&[ix::creator_withdraw(&k)], &creator, &[]);
    assert!(h.usdc_of(&creator.pubkey()) > c0);
    assert_eq!(h.supply(&k.yes_mint) + h.supply(&k.no_mint), 0);
    assert!(h.token_balance(&pda::vault(&k.market)) <= 1, "at most rounding dust left");
}

#[test]
fn markets_opened_before_the_average_still_pay_half() {
    let mut h = H::new();
    let (k, creator, alice, bob) = trade_then_void(&mut h, true);
    let m = h.market(&k.market);
    assert_eq!((m.price_avg_ts, m.invalid_yes_ppm()), (0, predicant::invalid::HALF_PPM));
    let a0 = h.usdc_of(&alice.pubkey());
    h.ok(&[ix::redeem(&k, &alice.pubkey(), 140 * USDC, 0)], &alice, &[]);
    assert_eq!(h.usdc_of(&alice.pubkey()) - a0, 70 * USDC);
    let b0 = h.usdc_of(&bob.pubkey());
    h.ok(&[ix::redeem(&k, &bob.pubkey(), 0, 20 * USDC)], &bob, &[]);
    assert_eq!(h.usdc_of(&bob.pubkey()) - b0, 10 * USDC);
    h.ok(&[ix::creator_withdraw(&k)], &creator, &[]);
    assert_eq!(h.token_balance(&pda::vault(&k.market)), 0);
}

#[test]
fn trading_stops_at_the_creators_trading_end() {
    use predicant::state::{batch_secs_bound, PRE_CLOSE_HALT_SECS};
    let mut h = H::new();
    let creator = h.user(1_000 * USDC);
    let alice = h.user(100 * USDC);
    let keeper = h.user(0);
    let close = NOW + 7_200;
    let te = NOW + 3_600;
    let k = h.open_market_with(&creator, &price_spec(close, 90), &params(), 72 * 100_000_000, Some(te));
    let m = h.market(&k.market);
    assert_eq!(m.trading_end_ts, te);
    let end = m.trading_end();
    assert_eq!(end, te - PRE_CLOSE_HALT_SECS - batch_secs_bound(params().batch_slots));
    // Just before the end of trading an order goes in and clears.
    h.set_time(end - 1);
    h.ok(&[ix::place_order(&k, &alice.pubkey(), 0, side::YES, true, 10 * USDC, 10 * USDC)], &alice, &[]);
    h.warp(5);
    h.set_time(end + 30);
    assert!(clear_and_claim(&mut h, &k, &keeper, 0).is_empty(), "a batch collected before the end clears normally");
    assert_eq!(h.token_balance(&pda::outcome_ata(&alice.pubkey(), &k.yes_mint)), 10 * USDC);
    // From the end of trading on, orders are refused, though close is an hour away.
    h.set_time(end);
    h.fails_with(&[ix::place_order(&k, &alice.pubkey(), 1, side::YES, true, USDC, USDC)], &alice, &[], "TradingClosed");
    h.set_time(close - 600);
    h.fails_with(&[ix::place_order(&k, &alice.pubkey(), 1, side::NO, true, USDC, USDC)], &alice, &[], "TradingClosed");
    // The reading is still at close: no reading in time settles INVALID only
    // after close's window and grace, and the INVALID average stopped at the
    // end of trading.
    h.set_time(close + 120 + predicant::instructions::resolve::INVALID_GRACE_SECS + 1);
    let usdc = h.usdc;
    h.ok(&[ix::create_ata_idempotent(&keeper.pubkey(), &keeper.pubkey(), &usdc, &predicant_sdk::TOKEN_PROGRAM), ix::settle(&k, &keeper.pubkey(), &keeper.pubkey())], &keeper, &[]);
    let m = h.market(&k.market);
    assert_eq!(m.outcome, outcome::INVALID);
    assert_eq!(m.price_avg_ts, end);
}

#[test]
fn the_trading_end_is_the_creators_and_fixed_at_opening() {
    let mut h = H::new();
    let creator = h.user(1_000 * USDC);
    let other = h.user(0);
    let close = NOW + 7_200;
    let usdc = h.usdc;
    let (market, ixs) = ix::create_and_open(&creator.pubkey(), &price_spec(close, 90), &params(), &usdc, &predicant_sdk::TOKEN_PROGRAM);
    h.ok(&ixs[..1], &creator, &[]);
    // Not after close, not before creation or so soon trading can't happen, not by anyone else.
    h.fails_with(&[ix::set_trading_end(&creator.pubkey(), &market, close + 1)], &creator, &[], "BadCloseTime");
    h.fails_with(&[ix::set_trading_end(&creator.pubkey(), &market, NOW - 10)], &creator, &[], "BadCloseTime");
    h.fails_with(&[ix::set_trading_end(&creator.pubkey(), &market, NOW + 30)], &creator, &[], "BadCloseTime");
    h.fails_with(&[ix::set_trading_end(&other.pubkey(), &market, NOW + 3_600)], &other, &[], "ConstraintHasOne");
    h.ok(&[ix::set_trading_end(&creator.pubkey(), &market, NOW + 3_600)], &creator, &[]);
    h.ok(&[ix::set_trading_end(&creator.pubkey(), &market, 0)], &creator, &[]);
    assert_eq!(h.market(&market).trading_end_ts, 0, "0: back to trading until close");
    // A market without one trades until close, as before.
    let k = h.open_market(&creator, &price_spec(NOW + 600, 80), &params(), 72 * 100_000_000);
    let m = h.market(&k.market);
    assert_eq!((m.trading_end_ts, m.trading_end()), (0, predicant::state::trading_end(m.close_ts, 0, &m.rule, m.batch_slots)));
    // Once open, it can't change.
    h.warp(2);
    h.fails_with(&[ix::set_trading_end(&creator.pubkey(), &k.market, NOW + 300)], &creator, &[], "WrongPhase");
}

#[test]
fn price_markets_have_no_stake_cap() {
    let mut h = H::new();
    let creator = h.user(1_000 * USDC);
    let k = h.open_market(&creator, &price_spec(NOW + 3_600, 90), &params(), 72 * 100_000_000);
    let m = h.market(&k.market);
    assert_eq!((m.quorum_stake, m.stake_cap, m.max_vault), (0, 0, u64::MAX));
}

#[test]
fn token_state_markets_are_retired() {
    // A balance or supply can be staged around the reading inside one bundle.
    let mut h = H::new();
    let creator = h.user(1_000 * USDC);
    let target = pda::ata(&creator.pubkey(), &h.usdc, &predicant_sdk::TOKEN_PROGRAM);
    let spec = EventSpec { version: 1, rule: Rule::TokenBalance { account: target, cmp: Cmp::Gte, threshold: 250 * USDC }, close_ts: NOW + 600 };
    let usdc = h.usdc;
    let (_, ixs) = ix::create_and_open(&creator.pubkey(), &spec, &params(), &usdc, &predicant_sdk::TOKEN_PROGRAM);
    h.fails_with(&ixs, &creator, &[], "TokenStateRetired");
}

#[test]
fn the_first_reading_after_close_is_final_at_once() {
    let mut h = H::new();
    let creator = h.user(1_000 * USDC);
    let keeper = h.user(0);
    let close = NOW + 600;
    let k = create(&mut h, &creator, &price_spec(close, 80), &params());
    h.set_time(close + 5);
    // Its previous update was before close: no earlier valid reading can exist.
    let first = Keypair::new().pubkey();
    h.set_pyth(&first, PriceReading { prev_publish_time: close - 1, ..reading(81 * 100_000_000, close + 1) });
    h.ok(&[ix::observe_pyth(&k.market, &keeper.pubkey(), &first, 0)], &keeper, &[]);
    // Two of three readings: not yet.
    h.set_time(close + 35);
    let second = Keypair::new().pubkey();
    h.set_pyth(&second, PriceReading { prev_publish_time: close + 29, ..reading(82 * 100_000_000, close + 31) });
    h.ok(&[ix::observe_pyth(&k.market, &keeper.pubkey(), &second, 1)], &keeper, &[]);
    let usdc = h.usdc;
    let settle = [ix::create_ata_idempotent(&keeper.pubkey(), &keeper.pubkey(), &usdc, &predicant_sdk::TOKEN_PROGRAM), ix::settle_price(&k, &keeper.pubkey(), &keeper.pubkey())];
    h.fails_with(&settle, &keeper, &[], "NothingToSettle");
    h.set_time(close + 65);
    let third = Keypair::new().pubkey();
    h.set_pyth(&third, PriceReading { prev_publish_time: close + 59, ..reading(80 * 100_000_000, close + 61) });
    h.ok(&[ix::observe_pyth(&k.market, &keeper.pubkey(), &third, 2)], &keeper, &[]);
    // All three canonical: final at once, no challenge window.
    h.ok(&settle, &keeper, &[]);
    assert_eq!(h.market(&k.market).outcome, outcome::YES);
}

#[test]
fn a_missing_reading_settles_invalid_after_the_grace_period() {
    let mut h = H::new();
    let creator = h.user(1_000 * USDC);
    let keeper = h.user(0);
    let close = NOW + 600;
    let k = create(&mut h, &creator, &price_spec(close, 80), &params());
    h.set_time(close + 5);
    let first = Keypair::new().pubkey();
    h.set_pyth(&first, PriceReading { prev_publish_time: close - 1, ..reading(81 * 100_000_000, close + 1) });
    h.ok(&[ix::observe_pyth(&k.market, &keeper.pubkey(), &first, 0)], &keeper, &[]);
    let usdc = h.usdc;
    let settle = [ix::create_ata_idempotent(&keeper.pubkey(), &keeper.pubkey(), &usdc, &predicant_sdk::TOKEN_PROGRAM), ix::settle_price(&k, &keeper.pubkey(), &keeper.pubkey())];
    let grace = predicant::instructions::resolve::INVALID_GRACE_SECS;
    h.set_time(close + 120 + grace);
    h.fails_with(&settle, &keeper, &[], "NothingToSettle");
    h.set_time(close + 120 + grace + 1);
    h.ok(&settle, &keeper, &[]);
    assert_eq!(h.market(&k.market).outcome, outcome::INVALID);
}

#[test]
fn readings_posted_hours_late_after_an_outage_still_settle_the_market() {
    let mut h = H::new();
    let creator = h.user(1_000 * USDC);
    let keeper = h.user(0);
    let close = NOW + 600;
    let k = create(&mut h, &creator, &price_spec(close, 80), &params());
    // Nobody could post during the window (say the RPC was down); twenty hours later
    // a keeper posts the three canonical updates published back then.
    h.set_time(close + 20 * 3600);
    for i in 0..3u8 {
        let at = close + i as i64 * predicant_sdk::PRICE_SPACING_SECS;
        let acct = Keypair::new().pubkey();
        h.set_pyth(&acct, PriceReading { prev_publish_time: at - 1, ..reading((79 + i as i64) * 100_000_000, at + 1) });
        h.ok(&[ix::observe_pyth(&k.market, &keeper.pubkey(), &acct, i)], &keeper, &[]);
    }
    let usdc = h.usdc;
    h.ok(&[ix::create_ata_idempotent(&keeper.pubkey(), &keeper.pubkey(), &usdc, &predicant_sdk::TOKEN_PROGRAM), ix::settle_price(&k, &keeper.pubkey(), &keeper.pubkey())], &keeper, &[]);
    // The median (80) is at the line: YES, not INVALID.
    assert_eq!(h.market(&k.market).outcome, outcome::YES);
}

#[test]
fn replacing_a_reading_does_not_restart_the_window() {
    let mut h = H::new();
    let creator = h.user(1_000 * USDC);
    let keeper = h.user(0);
    let close = NOW + 600;
    let k = create(&mut h, &creator, &price_spec(close, 80), &params());
    h.set_time(close + 50);
    let late = Keypair::new().pubkey();
    h.set_pyth(&late, reading(79 * 100_000_000, close + 40));
    h.ok(&[ix::observe_pyth(&k.market, &keeper.pubkey(), &late, 0)], &keeper, &[]);
    let end = h.market(&k.market).challenge_end_slot;
    h.warp(10);
    let earlier = Keypair::new().pubkey();
    h.set_pyth(&earlier, reading(81 * 100_000_000, close + 20));
    h.ok(&[ix::observe_pyth(&k.market, &keeper.pubkey(), &earlier, 0)], &keeper, &[]);
    assert_eq!(h.market(&k.market).challenge_end_slot, end, "no endless delay by stepping back a second at a time");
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
    // Nobody cleared it for five minutes (say the search kept running out of
    // compute): anyone can then clear it with every order refunded.
    h.warp(5 + 1_500 + 1);
    let left_out = clear_and_claim(&mut h, &k, &keeper, 0);
    assert_eq!(left_out, vec![0]);
    assert_eq!(h.usdc_of(&alice.pubkey()), 500 * USDC - USDC / 100, "refunded all but the placement fee");
    assert_eq!(h.market(&k.market).next_to_clear, 1, "the market moves on");
}

#[test]
fn placement_fees_and_clearing_rewards() {
    let mut h = H::new();
    let creator = h.user(1_000 * USDC);
    let alice = h.user(500 * USDC);
    let keeper = h.user(0);
    let p = MarketParams { order_fee: USDC / 100, clear_reward: USDC / 100, clear_reserve: USDC / 100, ..params() };
    let k = create(&mut h, &creator, &price_spec(NOW + 3_600, 80), &p);
    let supply_before = h.supply(&h.usdc.clone());
    // A buy whose limit could never be met still pays the placement fee.
    h.ok(&[ix::place_order(&k, &alice.pubkey(), 0, side::YES, true, 10 * USDC, USDC)], &alice, &[]);
    assert_eq!(h.usdc_of(&alice.pubkey()), 500 * USDC - USDC - USDC / 100);
    h.warp(6);
    clear_and_claim(&mut h, &k, &keeper, 0);
    assert_eq!(h.usdc_of(&alice.pubkey()), 500 * USDC - USDC / 100, "the limit is refunded, the placement fee isn't");
    assert_eq!(h.usdc_of(&keeper.pubkey()), 0, "no reward for a batch that filled nothing");
    assert_eq!(h.token_balance(&pda::fee_vault(&k.market)), 0, "the placement fee isn't paid to anyone");
    assert_eq!(h.supply(&h.usdc.clone()), supply_before - USDC / 100, "it is burned");
    // A batch with a fill pays the clearing reward from the reserve, once.
    h.ok(&[ix::place_order(&k, &alice.pubkey(), 1, side::YES, true, 10 * USDC, 7 * USDC)], &alice, &[]);
    h.warp(6);
    clear_and_claim(&mut h, &k, &keeper, 1);
    assert!(h.usdc_of(&keeper.pubkey()) >= USDC / 100);
    assert_eq!(h.market(&k.market).clear_budget, 0);
}

#[test]
fn a_clearing_reward_above_the_placement_fee_is_refused() {
    // Otherwise a keeper could place one tiny order per batch, clear it and drain the reserve.
    let mut h = H::new();
    let creator = h.user(1_000 * USDC);
    let p = MarketParams { order_fee: USDC / 100, clear_reward: USDC / 10, clear_reserve: USDC, ..params() };
    let usdc = h.usdc;
    let (_, ixs) = ix::create_and_open(&creator.pubkey(), &price_spec(NOW + 3_600, 80), &p, &usdc, &predicant_sdk::TOKEN_PROGRAM);
    h.fails_with(&ixs, &creator, &[], "BadRule");
}

#[test]
fn buy_limits_are_capped_and_orders_stop_before_close() {
    let mut h = H::new();
    let creator = h.user(1_000 * USDC);
    let alice = h.user(500 * USDC);
    let close = NOW + 3_600;
    let k = create(&mut h, &creator, &price_spec(close, 80), &params());
    // No share can cost more than 1 plus the highest fee, so a bigger limit is refused.
    h.fails_with(&[ix::place_order(&k, &alice.pubkey(), 0, side::YES, true, 10 * USDC, 11 * USDC)], &alice, &[], "BadLimit");
    h.set_time(close - 10);
    h.fails_with(&[ix::place_order(&k, &alice.pubkey(), 0, side::YES, true, 10 * USDC, 6 * USDC)], &alice, &[], "TradingClosed");
}

#[test]
fn the_canonical_reading_replaces_a_same_second_one() {
    let mut h = H::new();
    let creator = h.user(1_000 * USDC);
    let keeper = h.user(0);
    let close = NOW + 600;
    let k = create(&mut h, &creator, &price_spec(close, 80), &params());
    h.set_time(close + 5);
    // Two updates published in the same second: the later one goes first.
    let later = Keypair::new().pubkey();
    h.set_pyth(&later, PriceReading { prev_publish_time: close + 1, ..reading(79 * 100_000_000, close + 1) });
    h.ok(&[ix::observe_pyth(&k.market, &keeper.pubkey(), &later, 0)], &keeper, &[]);
    let first_slot = h.market(&k.market).obs_slot;
    h.warp(5);
    let canonical = Keypair::new().pubkey();
    h.set_pyth(&canonical, PriceReading { prev_publish_time: close - 1, ..reading(81 * 100_000_000, close + 1) });
    h.ok(&[ix::observe_pyth(&k.market, &keeper.pubkey(), &canonical, 0)], &keeper, &[]);
    let m = h.market(&k.market);
    assert_eq!(m.obs_slot, first_slot, "a replacement doesn't move the line for refunds");
    h.set_time(close + 65);
    let (second, third) = (Keypair::new().pubkey(), Keypair::new().pubkey());
    h.set_pyth(&second, PriceReading { prev_publish_time: close + 29, ..reading(82 * 100_000_000, close + 31) });
    h.set_pyth(&third, PriceReading { prev_publish_time: close + 59, ..reading(80 * 100_000_000, close + 61) });
    h.ok(&[ix::observe_pyth(&k.market, &keeper.pubkey(), &second, 1), ix::observe_pyth(&k.market, &keeper.pubkey(), &third, 2)], &keeper, &[]);
    let usdc = h.usdc;
    h.ok(&[ix::create_ata_idempotent(&keeper.pubkey(), &keeper.pubkey(), &usdc, &predicant_sdk::TOKEN_PROGRAM), ix::settle_price(&k, &keeper.pubkey(), &keeper.pubkey())], &keeper, &[]);
    assert_eq!(h.market(&k.market).outcome, outcome::YES, "settled on the canonical update, at once");
}

#[test]
fn budget_quotes_give_limits_the_program_accepts() {
    // A near-certain side with slippage headroom: the full budget would be more
    // than the shares could ever cost, which the program refuses (BadLimit).
    let mut h = H::new();
    let creator = h.user(1_000 * USDC);
    let alice = h.user(500 * USDC);
    let p = MarketParams { initial_price_bps: 9900, order_fee: USDC / 100, clear_reward: 0, clear_reserve: 0, ..params() };
    let k = create(&mut h, &creator, &price_spec(NOW + 3_600, 80), &p);
    let m = h.market(&k.market);
    let budget = 10 * USDC;
    let q = predicant_sdk::quote::shares_for_budget(&m, None, side::YES, budget - m.order_fee, 300).unwrap();
    assert!(q.suggested_limit < budget - m.order_fee, "capped below the budget");
    assert_eq!(q.suggested_limit, predicant_sdk::quote::max_buy_limit(q.shares));
    h.ok(&[ix::place_order(&k, &alice.pubkey(), 0, side::YES, true, q.shares, q.suggested_limit)], &alice, &[]);
    assert!(500 * USDC - h.usdc_of(&alice.pubkey()) <= budget, "limit plus placement fee stay within the budget");
    // A budget that can't buy one whole share gets no quote (the program would refuse the order).
    assert!(predicant_sdk::quote::shares_for_budget(&m, None, side::YES, USDC / 2, 0).is_none());
    // With a placement fee, a sell passes the collateral account and pays the fee from it.
    let keeper = h.user(0);
    h.warp(6);
    clear_and_claim(&mut h, &k, &keeper, 0);
    let before = h.usdc_of(&alice.pubkey());
    h.ok(&[ix::place_order(&k, &alice.pubkey(), 1, side::YES, false, USDC, 1)], &alice, &[]);
    assert_eq!(h.usdc_of(&alice.pubkey()), before - USDC / 100);
}

/// Orders as the gateway builds them (the collateral account, idempotent, then
/// place_order) use well under ix::ORDER_COMPUTE_UNITS, with the same room a
/// browser leaves over what simulation measured (1.5× + 50,000 for a wallet's
/// own instructions). Wallets like Phantom price their priority fee by the
/// requested limit, so the gateway asks for this instead of 1,000,000.
#[test]
fn orders_fit_the_gateways_compute_limit() {
    let mut h = H::new();
    let creator = h.user(1_000 * USDC);
    let k = create(&mut h, &creator, &price_spec(NOW + 3_600, 80), &params());
    let room = |cu: u64| cu * 3 / 2 + 50_000;
    let mut worst = 0u64;
    let mut measure = |h: &mut H, who: &Keypair, ixs: &[anchor_lang::solana_program::instruction::Instruction], what: &str| {
        let cu = h.ok(ixs, who, &[]).compute_units_consumed;
        println!("{what}: {cu} compute units");
        worst = worst.max(cu);
    };
    let ata = |who: &Keypair| ix::create_ata_idempotent(&who.pubkey(), &who.pubkey(), &k.collateral_mint, &k.collateral_program);
    // The first order opens the batch account; later ones append to it (up to 32).
    let first = h.user(100 * USDC);
    measure(&mut h, &first, &[ata(&first), ix::place_order(&k, &first.pubkey(), 0, side::YES, true, 5 * USDC, 4 * USDC)], "first buy (opens the batch)");
    for i in 1..31u64 {
        let u = h.user(100 * USDC);
        h.ok(&[ix::place_order(&k, &u.pubkey(), 0, if i % 2 == 0 { side::YES } else { side::NO }, true, USDC, USDC)], &u, &[]);
    }
    let last = h.user(100 * USDC);
    measure(&mut h, &last, &[ata(&last), ix::place_order(&k, &last.pubkey(), 0, side::NO, true, 5 * USDC, 4 * USDC)], "32nd buy");
    // A sell with a placement fee into a fresh batch (outcome tokens from a delivered buy).
    let keeper = h.user(0);
    h.warp(6);
    clear_and_claim(&mut h, &k, &keeper, 0);
    measure(&mut h, &first, &[ata(&first), ix::place_order(&k, &first.pubkey(), 1, side::YES, false, USDC, 1)], "sell with a placement fee (opens the batch)");
    assert!(room(worst) <= ix::ORDER_COMPUTE_UNITS as u64, "{worst} CU measured: raise ORDER_COMPUTE_UNITS to at least {}", room(worst));
    assert!(ix::ORDER_COMPUTE_UNITS <= 400_000, "keep the limit near what orders use, not 1,000,000");
}

#[test]
fn the_largest_orders_still_clear_within_compute() {
    // Orders at the size cap, alternating sides, limits stepping 1%: the
    // costliest evaluations the program can be asked to do.
    let mut h = H::new();
    let creator = h.user(1_000_000 * USDC);
    let keeper = h.user(0);
    let p = MarketParams { b: 2_000 * USDC, ..params() };
    let k = create(&mut h, &creator, &price_spec(NOW + 3_600, 80), &p);
    let max = predicant::clearing::MAX_ORDER_SHARES;
    let u = h.user(2_000 * USDC);
    h.fails_with(&[ix::place_order(&k, &u.pubkey(), 0, side::YES, true, max + 1, USDC)], &u, &[], "OrderTooLarge");
    for i in 0..32u64 {
        let u = h.user(2_000 * USDC);
        let side = if i % 2 == 0 { side::YES } else { side::NO };
        let shares = max - 1_000 * i;
        let limit = (shares / 100 * (40 + i)).min(shares + shares / 50 + 1);
        h.ok(&[ix::place_order(&k, &u.pubkey(), 0, side, true, shares, limit)], &u, &[]);
    }
    h.warp(5);
    let meta = h.ok(&[ix::clear_batch(&k, &keeper.pubkey(), 0)], &keeper, &[]);
    println!("largest orders: {} compute units", meta.compute_units_consumed);
    assert!(meta.compute_units_consumed < 1_300_000);
}
