//! Market tags: the creator attaches 1–3 lowercased tags once, in any status,
//! alone or in the transaction that creates the market.
mod common;

use anchor_lang::prelude::Pubkey;
use common::*;
use predicant_sdk::{decode_market_tags, ix, pda, Cmp, EventSpec, MarketParams, MarketTags, PriceTest};
use solana_keypair::Keypair;
use solana_signer::Signer;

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

fn spec(level_usd: i64) -> EventSpec {
    EventSpec {
        version: 1,
        rule: sol_price_rule(PriceTest::Level { cmp: Cmp::Gte, level: level_usd * 100_000_000 }),
        close_ts: NOW + 3_600,
    }
}

/// Create (not open) a market; returns its address.
fn create(h: &mut H, creator: &Keypair, level_usd: i64) -> Pubkey {
    let usdc = h.usdc;
    let (market, ixs) = ix::create_and_open(&creator.pubkey(), &spec(level_usd), &params(), &usdc, &predicant_sdk::TOKEN_PROGRAM);
    h.ok(&ixs[..1], creator, &[]);
    market
}

fn tags_of(h: &H, market: &Pubkey) -> Option<MarketTags> {
    h.svm.get_account(&pda::market_tags(market)).and_then(|a| decode_market_tags(&a.data))
}

#[test]
fn tags_are_lowercased_and_fixed_once_set() {
    let mut h = H::new();
    let creator = h.user(1_000 * USDC);
    // An opened (trading) market: tags can come after creation.
    let k = h.open_market(&creator, &spec(80), &params(), 72 * 100_000_000);
    let meta = h.ok(&[ix::tag_market(&creator.pubkey(), &creator.pubkey(), &k.market, &["NBA", "Playoffs-2027"])], &creator, &[]);
    println!("tag_market used {} compute units", meta.compute_units_consumed);
    assert!(meta.compute_units_consumed < 30_000, "{} CU", meta.compute_units_consumed);

    // The program reads the creator in place from the market account.
    let m = h.svm.get_account(&k.market).unwrap();
    assert_eq!(predicant::instructions::tag::market_creator(&m.data), Some(creator.pubkey()));

    let t = tags_of(&h, &k.market).expect("tags account");
    assert_eq!(t.market, k.market);
    assert_eq!(t.tag_strings(), vec!["nba", "playoffs-2027"]);
    let acct = h.svm.get_account(&pda::market_tags(&k.market)).unwrap();
    assert_eq!(acct.data.len(), MarketTags::LEN);
    assert_eq!(acct.owner, predicant_sdk::PROGRAM_ID);
    // memcmp bytes sit at the slot offsets.
    assert_eq!(&acct.data[MarketTags::slot_offset(0)..][..4], &MarketTags::memcmp_bytes("nba")[..]);
    assert_eq!(acct.data[MarketTags::slot_offset(2)], 0);

    // The event carries the normalized tags.
    let events = predicant_sdk::events::from_logs(&meta.logs);
    assert!(events.iter().any(|e| matches!(e, predicant_sdk::events::Event::MarketTagged(ev)
        if ev.market == k.market && ev.tags == vec!["nba".to_string(), "playoffs-2027".to_string()])));

    // Once set, they can't be replaced, even by the creator.
    h.fails_with(&[ix::tag_market(&creator.pubkey(), &creator.pubkey(), &k.market, &["mlb"])], &creator, &[], "already in use");
    assert_eq!(tags_of(&h, &k.market).unwrap().tag_strings(), vec!["nba", "playoffs-2027"]);
}

#[test]
fn only_the_creator_tags_a_market() {
    let mut h = H::new();
    let creator = h.user(1_000 * USDC);
    let stranger = h.user(0);
    let market = create(&mut h, &creator, 80);

    // A stranger can't sign as creator, alone or paying.
    h.fails_with(&[ix::tag_market(&stranger.pubkey(), &stranger.pubkey(), &market, &["spam"])], &stranger, &[], "NotCreator");
    assert!(tags_of(&h, &market).is_none());

    // Someone else may pay, as long as the creator signs.
    let before = h.svm.get_balance(&creator.pubkey()).unwrap();
    h.ok(&[ix::tag_market(&stranger.pubkey(), &creator.pubkey(), &market, &["sol"])], &stranger, &[&creator]);
    assert_eq!(h.svm.get_balance(&creator.pubkey()).unwrap(), before, "the payer, not the creator, paid the rent");
    assert_eq!(tags_of(&h, &market).unwrap().tag_strings(), vec!["sol"]);
}

#[test]
fn bad_tags_are_refused() {
    let mut h = H::new();
    let creator = h.user(1_000 * USDC);
    let market = create(&mut h, &creator, 80);
    let long = "x".repeat(25);
    let cases: Vec<(Vec<&str>, &str)> = vec![
        (vec![], "BadTagCount"),
        (vec!["a", "b", "c", "d"], "BadTagCount"),
        (vec![long.as_str()], "BadTagLength"),
        (vec![""], "BadTagLength"),
        (vec!["nba", ""], "BadTagLength"),
        (vec!["nba finals"], "BadTagCharacter"),
        (vec!["nba_finals"], "BadTagCharacter"),
        (vec!["café"], "BadTagCharacter"),
        (vec!["NBA", "nba"], "DuplicateTag"),
        (vec!["-nba"], "BadTagHyphen"),
        (vec!["nba-"], "BadTagHyphen"),
        (vec!["nba--finals"], "BadTagHyphen"),
    ];
    for (tags, err) in cases {
        h.fails_with(&[ix::tag_market(&creator.pubkey(), &creator.pubkey(), &market, &tags)], &creator, &[], err);
        assert!(tags_of(&h, &market).is_none(), "{tags:?}");
    }
    // The longest allowed tag and three distinct tags pass.
    let max = "x".repeat(24);
    h.ok(&[ix::tag_market(&creator.pubkey(), &creator.pubkey(), &market, &[max.as_str(), "a-b", "9"])], &creator, &[]);
    assert_eq!(tags_of(&h, &market).unwrap().tag_strings(), vec![max, "a-b".into(), "9".into()]);
}

#[test]
fn a_market_can_be_tagged_in_the_same_transaction_it_is_created() {
    let mut h = H::new();
    let creator = h.user(1_000 * USDC);
    let usdc = h.usdc;
    let (market, ixs) = ix::create_and_open(&creator.pubkey(), &spec(90), &params(), &usdc, &predicant_sdk::TOKEN_PROGRAM);
    let tag = ix::tag_market(&creator.pubkey(), &creator.pubkey(), &market, &["SOL", "price"]);
    h.ok(&[ixs[0].clone(), tag], &creator, &[]);
    assert_eq!(h.market(&market).creator, creator.pubkey());
    assert_eq!(tags_of(&h, &market).unwrap().tag_strings(), vec!["sol", "price"]);

    // A bad tag fails the whole transaction: the market isn't created either.
    let (market2, ixs2) = ix::create_and_open(&creator.pubkey(), &spec(95), &params(), &usdc, &predicant_sdk::TOKEN_PROGRAM);
    let bad = ix::tag_market(&creator.pubkey(), &creator.pubkey(), &market2, &["sol price"]);
    h.fails_with(&[ixs2[0].clone(), bad], &creator, &[], "BadTagCharacter");
    assert!(h.svm.get_account(&market2).is_none());
}

#[test]
fn clients_can_tell_whether_the_deployed_program_takes_tags() {
    use anchor_lang::Discriminator;
    let path = format!("{}/../deploy/predicant.so", env!("CARGO_TARGET_TMPDIR"));
    let code = std::fs::read(&path).expect("run `anchor build` first");
    let disc = predicant::instruction::TagMarket::DISCRIMINATOR;
    assert!(predicant_sdk::client::code_has_instruction(&code, disc));
    // A build without tag_market: the same code with its discriminator removed.
    let at = code.windows(disc.len()).position(|w| w == disc).unwrap();
    let mut old = code.clone();
    old[at..at + disc.len()].fill(0);
    assert!(!predicant_sdk::client::code_has_instruction(&old, disc));
}
