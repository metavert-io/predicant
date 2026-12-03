//! Price markets: the volume gate, the opening price, and the three tests
//! (a level, a move from the opening price, a range).
mod common;

use common::*;
use predicant::pyth::PriceReading;
use predicant_sdk::ix::{self, MarketKeys};
use predicant_sdk::{feeds, outcome, web_result, Cmp, EventSpec, MarketParams, PriceTest, Rule};
use solana_keypair::Keypair;
use solana_signer::Signer;

const E8: i64 = 100_000_000;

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

fn spec(test: PriceTest, close_ts: i64) -> EventSpec {
    EventSpec { version: 1, rule: sol_price_rule(test), close_ts }
}

fn sol() -> &'static feeds::Feed {
    feeds::by_symbol("SOL/USD").unwrap()
}

fn reading(price: i64, publish_time: i64, prev: i64) -> PriceReading {
    PriceReading { feed_id: sol().id(), price, conf: 1_000_000, expo: -8, publish_time, prev_publish_time: prev }
}

/// Create (not open) a price market; returns its keys and the open instruction.
fn create_only(h: &mut H, creator: &Keypair, s: &EventSpec) -> (anchor_lang::prelude::Pubkey, anchor_lang::solana_program::instruction::Instruction) {
    let usdc = h.usdc;
    let (market, ixs) = ix::create_and_open(&creator.pubkey(), s, &params(), &usdc, &predicant_sdk::TOKEN_PROGRAM);
    h.ok(&ixs[..1], creator, &[]);
    h.ensure_price_witness();
    (market, ixs[1].clone())
}

fn volume(h: &mut H, market: &anchor_lang::prelude::Pubkey, by: &Keypair, fetched_at: i64, text: &str, result: u8) -> anchor_lang::solana_program::instruction::Instruction {
    let _ = h;
    let s = price_sighting(&sol().mint(), true, fetched_at, text, result);
    ix::check_volume(market, &by.pubkey(), 0, vec![s], &[price_witness_addr()])
}

fn open_price(h: &mut H, market: &anchor_lang::prelude::Pubkey, by: &Keypair, pyth: i64, pyth_time: i64, seen: &str, seen_at: i64) -> anchor_lang::solana_program::instruction::Instruction {
    let acct = anchor_lang::prelude::Pubkey::new_unique();
    h.set_pyth(&acct, reading(pyth, pyth_time, pyth_time - 1));
    let s = price_sighting(&sol().mint(), false, seen_at, seen, web_result::HOLDS);
    ix::record_open_price(market, &by.pubkey(), &acct, 0, vec![s], &[price_witness_addr()])
}

/// Close the market with `price` as the feed's only update after close (the
/// first one after each reading time, so all three are final), and settle it.
fn settle_at(h: &mut H, k: &MarketKeys, price: i64) -> u8 {
    let close = h.market(&k.market).close_ts;
    let keeper = h.user(0);
    h.set_time(close + 65);
    let acct = anchor_lang::prelude::Pubkey::new_unique();
    h.set_pyth(&acct, reading(price, close + 61, close - 1));
    h.ok(&(0..3).map(|i| ix::observe_pyth(&k.market, &keeper.pubkey(), &acct, i)).collect::<Vec<_>>(), &keeper, &[]);
    let usdc = h.usdc;
    h.ok(
        &[
            ix::create_ata_idempotent(&keeper.pubkey(), &keeper.pubkey(), &usdc, &predicant_sdk::TOKEN_PROGRAM),
            ix::settle_price(k, &keeper.pubkey(), &keeper.pubkey()),
        ],
        &keeper,
        &[],
    );
    h.market(&k.market).outcome
}

#[test]
fn a_price_market_opens_only_after_its_volume_and_price_are_shown() {
    let mut h = H::new();
    let creator = h.user(1_000 * USDC);
    let s = spec(PriceTest::Level { cmp: Cmp::Gte, level: 80 * E8 }, NOW + 3_600);
    let (market, open) = create_only(&mut h, &creator, &s);
    h.fails_with(std::slice::from_ref(&open), &creator, &[], "VolumeNotChecked");
    let now = h.now();
    let v = volume(&mut h, &market, &creator, now - 30, "294010286.63858014", web_result::HOLDS);
    h.ok(&[v], &creator, &[]);
    h.fails_with(std::slice::from_ref(&open), &creator, &[], "OpenPriceMissing");
    let p = open_price(&mut h, &market, &creator, 72 * E8, now - 5, "72.12", now - 40);
    h.ok(&[p], &creator, &[]);
    h.ok(&[open], &creator, &[]);
    let m = h.market(&market);
    assert!(m.opened);
    assert_eq!(m.open_price, 72 * E8);
}

#[test]
fn the_volume_reading_must_be_recent_and_must_hold() {
    let mut h = H::new();
    let creator = h.user(1_000 * USDC);
    let s = spec(PriceTest::Level { cmp: Cmp::Gte, level: 80 * E8 }, NOW + 3_600);
    let (market, open) = create_only(&mut h, &creator, &s);
    let now = h.now();
    // Older than ten minutes.
    let old = volume(&mut h, &market, &creator, now - 700, "294010286.6", web_result::HOLDS);
    h.fails_with(&[old], &creator, &[], "StatementTooOld");
    // A witness's reading that the volume is below the minimum can't be passed off as one that meets it.
    let mut low = price_sighting(&sol().mint(), true, now - 10, "46867635.98", web_result::DOES_NOT_HOLD);
    low.extracted = "46867635.98".into();
    let ixn = ix::check_volume(&market, &creator.pubkey(), 0, vec![low], &[price_witness_addr()]);
    h.fails_with(&[ixn], &creator, &[], "NotEnoughWitnesses");
    // A good reading, then the market waits too long to open: the check has to be redone.
    let v = volume(&mut h, &market, &creator, now - 10, "294010286.6", web_result::HOLDS);
    h.ok(&[v], &creator, &[]);
    h.set_time(now + 700);
    let later = h.now();
    let p = open_price(&mut h, &market, &creator, 72 * E8, later - 5, "72.00", later - 5);
    h.ok(&[p], &creator, &[]);
    h.fails_with(&[open], &creator, &[], "VolumeNotChecked");
}

#[test]
fn the_witnessed_price_must_agree_with_pyth() {
    let mut h = H::new();
    let creator = h.user(1_000 * USDC);
    let s = spec(PriceTest::Move { bps: 500 }, NOW + 3_600);
    let (market, _) = create_only(&mut h, &creator, &s);
    let now = h.now();
    // 3% away from the feed: a different token (or a bad reading).
    let far = open_price(&mut h, &market, &creator, 72 * E8, now - 5, "74.16", now - 5);
    h.fails_with(&[far], &creator, &[], "PriceMismatch");
    // A stale Pyth reading isn't an opening price.
    let stale = open_price(&mut h, &market, &creator, 72 * E8, now - 120, "72.00", now - 120);
    h.fails_with(&[stale], &creator, &[], "OpenPriceMissing");
    // Readings too far from the Pyth reading in time.
    let apart = open_price(&mut h, &market, &creator, 72 * E8, now - 5, "72.00", now - 300);
    h.fails_with(&[apart], &creator, &[], "StatementTooOld");
    // 1.5% away is within the 2% tolerance.
    let near = open_price(&mut h, &market, &creator, 72 * E8, now - 5, "73.08", now - 5);
    h.ok(&[near], &creator, &[]);
}

#[test]
fn a_move_market_compares_the_close_with_the_opening_price() {
    for (bps, close, want) in [
        (500, 7_560_000_000i64, outcome::YES),  // +5.0% exactly
        (500, 7_559_999_999, outcome::NO),
        (-500, 6_840_000_000, outcome::YES), // −5.0% exactly
        (-500, 6_840_000_001, outcome::NO),
    ] {
        let mut h = H::new();
        let creator = h.user(1_000 * USDC);
        let k = h.open_market(&creator, &spec(PriceTest::Move { bps }, NOW + 3_600), &params(), 72 * E8);
        assert_eq!(settle_at(&mut h, &k, close), want, "bps {bps}, close {close}");
    }
}

#[test]
fn a_range_market_includes_its_low_end_only() {
    for (close, want) in [(70 * E8, outcome::YES), (7_999_999_999, outcome::YES), (80 * E8, outcome::NO), (6_999_999_999, outcome::NO)] {
        let mut h = H::new();
        let creator = h.user(1_000 * USDC);
        let k = h.open_market(&creator, &spec(PriceTest::Range { low: 70 * E8, high: 80 * E8 }, NOW + 3_600), &params(), 72 * E8);
        assert_eq!(settle_at(&mut h, &k, close), want, "close {close}");
    }
}

#[test]
fn price_rules_are_validated() {
    let mut h = H::new();
    let creator = h.user(1_000 * USDC);
    let usdc = h.usdc;
    let bad = |test: PriceTest| spec(test, NOW + 3_600);
    for s in [bad(PriceTest::Move { bps: 0 }), bad(PriceTest::Range { low: 80 * E8, high: 70 * E8 })] {
        let (_, ixs) = ix::create_and_open(&creator.pubkey(), &s, &params(), &usdc, &predicant_sdk::TOKEN_PROGRAM);
        h.fails_with(&ixs[..1], &creator, &[], "BadRule");
    }
    let mut s = bad(PriceTest::Level { cmp: Cmp::Gte, level: E8 });
    if let Rule::PythPrice { witnesses, .. } = &mut s.rule {
        witnesses.clear();
    }
    let (_, ixs) = ix::create_and_open(&creator.pubkey(), &s, &params(), &usdc, &predicant_sdk::TOKEN_PROGRAM);
    h.fails_with(&ixs[..1], &creator, &[], "BadRule");
}

#[test]
fn a_feed_only_pairs_with_its_own_token() {
    let mut h = H::new();
    let creator = h.user(1_000 * USDC);
    let mut s = spec(PriceTest::Level { cmp: Cmp::Gte, level: 80 * E8 }, NOW + 3_600);
    // SOL/USD named on cbBTC: a liquid token can't vouch for another feed.
    if let Rule::PythPrice { mint, .. } = &mut s.rule {
        *mint = feeds::by_symbol("BTC/USD").unwrap().mint();
    }
    let usdc = h.usdc;
    let (_, ixs) = ix::create_and_open(&creator.pubkey(), &s, &params(), &usdc, &predicant_sdk::TOKEN_PROGRAM);
    h.fails_with(&ixs[..1], &creator, &[], "FeedNotForMint");
}

#[test]
fn price_markets_leave_room_for_three_readings() {
    let mut h = H::new();
    let creator = h.user(1_000 * USDC);
    let mut s = spec(PriceTest::Level { cmp: Cmp::Gte, level: 80 * E8 }, NOW + 3_600);
    if let Rule::PythPrice { max_delay_secs, .. } = &mut s.rule {
        *max_delay_secs = 60;
    }
    let usdc = h.usdc;
    let (_, ixs) = ix::create_and_open(&creator.pubkey(), &s, &params(), &usdc, &predicant_sdk::TOKEN_PROGRAM);
    h.fails_with(&ixs[..1], &creator, &[], "BadRule");
}

#[test]
fn only_the_creator_posts_the_opening_checks() {
    // Otherwise anyone could re-post a fresher volume check or opening price
    // before the market opens and move the opening price the creator funded.
    let mut h = H::new();
    let creator = h.user(1_000 * USDC);
    let stranger = h.user(10 * USDC);
    let s = spec(PriceTest::Level { cmp: Cmp::Gte, level: 80 * E8 }, NOW + 3_600);
    let (market, open) = create_only(&mut h, &creator, &s);
    let now = h.now();
    let v = volume(&mut h, &market, &stranger, now - 30, "294010286.63858014", web_result::HOLDS);
    h.fails_with(&[v], &stranger, &[], "WrongOwner");
    let v = volume(&mut h, &market, &creator, now - 30, "294010286.63858014", web_result::HOLDS);
    h.ok(&[v], &creator, &[]);
    let p = open_price(&mut h, &market, &stranger, 72 * E8, now - 5, "72.12", now - 40);
    h.fails_with(&[p], &stranger, &[], "WrongOwner");
    let p = open_price(&mut h, &market, &creator, 72 * E8, now - 5, "72.12", now - 40);
    h.ok(&[p], &creator, &[]);
    h.ok(&[open], &creator, &[]);
}

#[test]
fn an_unopened_market_takes_no_readings() {
    // A market that never opened has no opening price; a reading posted after
    // close must not let it be opened and settled at once.
    let mut h = H::new();
    let creator = h.user(1_000 * USDC);
    let keeper = h.user(0);
    let close = NOW + 3_600;
    let s = spec(PriceTest::Level { cmp: Cmp::Gte, level: 80 * E8 }, close);
    let (market, _open) = create_only(&mut h, &creator, &s);
    h.set_time(close + 65);
    let acct = anchor_lang::prelude::Pubkey::new_unique();
    h.set_pyth(&acct, reading(81 * E8, close + 61, close - 1));
    h.fails_with(&[ix::observe_pyth(&market, &keeper.pubkey(), &acct, 0)], &keeper, &[], "WrongPhase");
}
