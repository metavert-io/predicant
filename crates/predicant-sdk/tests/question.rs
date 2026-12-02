mod common;

use common::*;
use predicant_sdk::ix::{self, MarketKeys};
use predicant_sdk::{outcome, side, status, EventSpec, MarketParams, Rule};
use solana_signer::Signer;

fn question_market(h: &mut H, creator: &solana_keypair::Keypair, close: i64) -> MarketKeys {
    let spec = EventSpec {
        version: 1,
        rule: Rule::Question {
            text: "Will the Solana Foundation announce hackathon winners by 15 December 2026?".into(),
            source: "hackathons.solana.com".into(),
            proposal_bond: 10 * USDC,
        },
        close_ts: close,
    };
    let params = MarketParams {
        b: 50 * USDC,
        initial_price_bps: 5000,
        fee_bps: 0,
        batch_slots: 2,
        challenge_slots: 18_000,
        keeper_bounty: USDC,
        max_vault: 250 * USDC,
    };
    let usdc = h.usdc;
    let (market, ixs) = ix::create_and_open(&creator.pubkey(), &spec, &params, &usdc, &predicant_sdk::TOKEN_PROGRAM);
    h.ok(&ixs, creator, &[]);
    MarketKeys::from_market(market, &h.market(&market))
}

#[test]
fn undisputed_proposal_stands() {
    let mut h = H::new();
    let creator = h.user(1_000 * USDC);
    let proposer = h.user(100 * USDC);
    let close = NOW + 600;
    let k = question_market(&mut h, &creator, close);
    h.fails_with(&[ix::post_bond(&k, &proposer.pubkey(), 0, outcome::YES, "https://hackathons.solana.com/hackathons/perps-and-prediction-markets", [7u8; 32])], &proposer, &[], "NotClosed");
    h.set_time(close);
    h.ok(&[ix::post_bond(&k, &proposer.pubkey(), 0, outcome::YES, "https://hackathons.solana.com/hackathons/perps-and-prediction-markets", [7u8; 32])], &proposer, &[]);
    assert_eq!(h.market(&k.market).status, status::PROPOSED);
    h.fails_with(&[ix::settle_question(&k, &proposer.pubkey())], &proposer, &[], "ChallengeWindowOpen");
    h.warp(18_000);
    h.ok(&[ix::settle_question(&k, &proposer.pubkey())], &proposer, &[]);
    assert_eq!(h.market(&k.market).outcome, outcome::YES);
    let before = h.usdc_of(&proposer.pubkey());
    h.ok(&[ix::claim_bond(&k, &proposer.pubkey(), 0)], &proposer, &[]);
    assert_eq!(h.usdc_of(&proposer.pubkey()) - before, 10 * USDC);
}

#[test]
fn disputes_escalate_to_a_vote_and_losers_pay_winners() {
    let mut h = H::new();
    let creator = h.user(1_000 * USDC);
    let liar = h.user(100 * USDC);
    let honest = h.user(100 * USDC);
    let liar2 = h.user(100 * USDC);
    let v1 = h.user(100 * USDC);
    let v2 = h.user(100 * USDC);
    let v3 = h.user(100 * USDC);
    let trader = h.user(300 * USDC);
    let close = NOW + 600;
    let k = question_market(&mut h, &creator, close);

    // Security budget: a buy that would push the vault past 250 USDC is refused.
    h.fails_with(&[ix::place_order(&k, &trader.pubkey(), 0, side::YES, true, 400 * USDC, 260 * USDC)], &trader, &[], "SecurityBudgetFull");

    h.set_time(close);
    h.ok(&[ix::post_bond(&k, &liar.pubkey(), 0, outcome::NO, "https://hackathons.solana.com/hackathons/perps-and-prediction-markets", [7u8; 32])], &liar, &[]);
    // A dispute must pick a different outcome and post twice the bond.
    h.fails_with(&[ix::post_bond(&k, &honest.pubkey(), 1, outcome::NO, "https://hackathons.solana.com/hackathons/perps-and-prediction-markets", [7u8; 32])], &honest, &[], "BadOutcome");
    h.ok(&[ix::post_bond(&k, &honest.pubkey(), 1, outcome::YES, "https://hackathons.solana.com/hackathons/perps-and-prediction-markets", [7u8; 32])], &honest, &[]);
    h.ok(&[ix::post_bond(&k, &liar2.pubkey(), 2, outcome::NO, "https://hackathons.solana.com/hackathons/perps-and-prediction-markets", [7u8; 32])], &liar2, &[]);
    let m = h.market(&k.market);
    assert_eq!(m.status, status::VOTING);
    assert_eq!(m.bond_totals[outcome::NO as usize], 50 * USDC);
    assert_eq!(m.bond_totals[outcome::YES as usize], 20 * USDC);

    // Votes: two for YES (30 + 20), one for NO (40). YES wins 50 to 40.
    let s1 = [1u8; 32];
    let s2 = [2u8; 32];
    let s3 = [3u8; 32];
    h.ok(&[ix::commit_vote(&k, &v1.pubkey(), ix::vote_commitment(outcome::YES, &s1, &v1.pubkey()), 30 * USDC)], &v1, &[]);
    h.ok(&[ix::commit_vote(&k, &v2.pubkey(), ix::vote_commitment(outcome::YES, &s2, &v2.pubkey()), 20 * USDC)], &v2, &[]);
    h.ok(&[ix::commit_vote(&k, &v3.pubkey(), ix::vote_commitment(outcome::NO, &s3, &v3.pubkey()), 40 * USDC)], &v3, &[]);
    h.fails_with(&[ix::reveal_vote(&k, &v1.pubkey(), outcome::YES, s1)], &v1, &[], "WrongPhase");
    h.warp(18_000);
    h.fails_with(&[ix::reveal_vote(&k, &v1.pubkey(), outcome::NO, s1)], &v1, &[], "BadReveal");
    h.ok(&[ix::reveal_vote(&k, &v1.pubkey(), outcome::YES, s1)], &v1, &[]);
    h.ok(&[ix::reveal_vote(&k, &v2.pubkey(), outcome::YES, s2)], &v2, &[]);
    h.ok(&[ix::reveal_vote(&k, &v3.pubkey(), outcome::NO, s3)], &v3, &[]);
    h.warp(18_000);
    h.ok(&[ix::settle_question(&k, &v1.pubkey())], &v1, &[]);
    assert_eq!(h.market(&k.market).outcome, outcome::YES);

    // Honest disputer: 20 back + all 50 of the NO bonds.
    let b = h.usdc_of(&honest.pubkey());
    h.ok(&[ix::claim_bond(&k, &honest.pubkey(), 1)], &creator, &[]);
    assert_eq!(h.usdc_of(&honest.pubkey()) - b, 70 * USDC);
    let b = h.usdc_of(&liar.pubkey());
    h.ok(&[ix::claim_bond(&k, &liar.pubkey(), 0)], &creator, &[]);
    assert_eq!(h.usdc_of(&liar.pubkey()), b, "losing bond pays nothing");
    h.fails_with(&[ix::claim_bond(&k, &liar.pubkey(), 0)], &creator, &[], "AlreadyClaimed");

    // Voters: v1 gets 30 + 40·30/50 = 54, v2 gets 20 + 40·20/50 = 36, v3 nothing.
    let b = h.usdc_of(&v1.pubkey());
    h.ok(&[ix::claim_vote(&k, &v1.pubkey())], &creator, &[]);
    assert_eq!(h.usdc_of(&v1.pubkey()) - b, 54 * USDC);
    let b = h.usdc_of(&v2.pubkey());
    h.ok(&[ix::claim_vote(&k, &v2.pubkey())], &creator, &[]);
    assert_eq!(h.usdc_of(&v2.pubkey()) - b, 36 * USDC);
    let b = h.usdc_of(&v3.pubkey());
    h.ok(&[ix::claim_vote(&k, &v3.pubkey())], &creator, &[]);
    assert_eq!(h.usdc_of(&v3.pubkey()), b);
}

#[test]
fn a_tied_vote_returns_every_stake_and_bond() {
    let mut h = H::new();
    let creator = h.user(1_000 * USDC);
    let a = h.user(100 * USDC);
    let b = h.user(100 * USDC);
    let c = h.user(100 * USDC);
    let v1 = h.user(100 * USDC);
    let v2 = h.user(100 * USDC);
    let close = NOW + 600;
    let k = question_market(&mut h, &creator, close);
    h.set_time(close);
    h.ok(&[ix::post_bond(&k, &a.pubkey(), 0, outcome::YES, "https://hackathons.solana.com/hackathons/perps-and-prediction-markets", [7u8; 32])], &a, &[]);
    h.ok(&[ix::post_bond(&k, &b.pubkey(), 1, outcome::NO, "https://hackathons.solana.com/hackathons/perps-and-prediction-markets", [7u8; 32])], &b, &[]);
    h.ok(&[ix::post_bond(&k, &c.pubkey(), 2, outcome::YES, "https://hackathons.solana.com/hackathons/perps-and-prediction-markets", [7u8; 32])], &c, &[]);
    let (s1, s2) = ([7u8; 32], [8u8; 32]);
    h.ok(&[ix::commit_vote(&k, &v1.pubkey(), ix::vote_commitment(outcome::YES, &s1, &v1.pubkey()), 25 * USDC)], &v1, &[]);
    h.ok(&[ix::commit_vote(&k, &v2.pubkey(), ix::vote_commitment(outcome::NO, &s2, &v2.pubkey()), 25 * USDC)], &v2, &[]);
    h.warp(18_000);
    h.ok(&[ix::reveal_vote(&k, &v1.pubkey(), outcome::YES, s1)], &v1, &[]);
    h.ok(&[ix::reveal_vote(&k, &v2.pubkey(), outcome::NO, s2)], &v2, &[]);
    h.warp(18_000);
    h.ok(&[ix::settle_question(&k, &v1.pubkey())], &v1, &[]);
    let m = h.market(&k.market);
    assert_eq!(m.outcome, outcome::INVALID);
    assert!(m.tied);
    for (who, round, amount) in [(&a, 0u8, 10 * USDC), (&b, 1, 20 * USDC), (&c, 2, 40 * USDC)] {
        let before = h.usdc_of(&who.pubkey());
        h.ok(&[ix::claim_bond(&k, &who.pubkey(), round)], &creator, &[]);
        assert_eq!(h.usdc_of(&who.pubkey()) - before, amount);
    }
    for v in [&v1, &v2] {
        let before = h.usdc_of(&v.pubkey());
        h.ok(&[ix::claim_vote(&k, &v.pubkey())], &creator, &[]);
        assert_eq!(h.usdc_of(&v.pubkey()) - before, 25 * USDC);
    }
}

#[test]
fn bonds_are_returned_when_nobody_bonded_the_result() {
    let mut h = H::new();
    let creator = h.user(1_000 * USDC);
    let a = h.user(100 * USDC);
    let b = h.user(100 * USDC);
    let c = h.user(100 * USDC);
    let v = h.user(100 * USDC);
    let close = NOW + 600;
    let k = question_market(&mut h, &creator, close);
    h.set_time(close);
    h.ok(&[ix::post_bond(&k, &a.pubkey(), 0, outcome::YES, "https://hackathons.solana.com/hackathons/perps-and-prediction-markets", [7u8; 32])], &a, &[]);
    h.ok(&[ix::post_bond(&k, &b.pubkey(), 1, outcome::INVALID, "https://hackathons.solana.com/hackathons/perps-and-prediction-markets", [7u8; 32])], &b, &[]);
    h.ok(&[ix::post_bond(&k, &c.pubkey(), 2, outcome::YES, "https://hackathons.solana.com/hackathons/perps-and-prediction-markets", [7u8; 32])], &c, &[]);
    let s = [9u8; 32];
    h.ok(&[ix::commit_vote(&k, &v.pubkey(), ix::vote_commitment(outcome::NO, &s, &v.pubkey()), 5 * USDC)], &v, &[]);
    h.warp(18_000);
    h.ok(&[ix::reveal_vote(&k, &v.pubkey(), outcome::NO, s)], &v, &[]);
    h.warp(18_000);
    h.ok(&[ix::settle_question(&k, &v.pubkey())], &v, &[]);
    assert_eq!(h.market(&k.market).outcome, outcome::NO);
    let before = h.usdc_of(&b.pubkey());
    h.ok(&[ix::claim_bond(&k, &b.pubkey(), 1)], &creator, &[]);
    assert_eq!(h.usdc_of(&b.pubkey()) - before, 20 * USDC, "no bond backed NO, so every bond comes back");
}

#[test]
fn complete_sets_respect_the_security_budget() {
    let mut h = H::new();
    let creator = h.user(1_000 * USDC);
    let whale = h.user(1_000 * USDC);
    let k = question_market(&mut h, &creator, NOW + 600);
    h.fails_with(&[ix::sets(&k, &whale.pubkey(), 300 * USDC, true)], &whale, &[], "SecurityBudgetFull");
    h.ok(&[ix::sets(&k, &whale.pubkey(), 100 * USDC, true)], &whale, &[]);
}

#[test]
fn evidence_is_stored_and_holdings_are_disclosed() {
    let mut h = H::new();
    let creator = h.user(1_000 * USDC);
    let proposer = h.user(100 * USDC);
    let voter = h.user(100 * USDC);
    let close = NOW + 600;
    let k = question_market(&mut h, &creator, close);
    // The voter holds 7 YES before voting (minted as complete sets).
    h.ok(&[ix::sets(&k, &voter.pubkey(), 7 * USDC, true)], &voter, &[]);
    h.set_time(close);
    // Evidence is required.
    h.fails_with(&[ix::post_bond(&k, &proposer.pubkey(), 0, outcome::YES, "", [0u8; 32])], &proposer, &[], "BadEvidence");
    h.ok(&[ix::post_bond(&k, &proposer.pubkey(), 0, outcome::YES, "https://example.org/winners", [9u8; 32])], &proposer, &[]);
    let bond = predicant_sdk::decode_bond(&h.svm.get_account(&predicant_sdk::pda::bond(&k.market, 0)).unwrap().data).unwrap();
    assert_eq!(bond.evidence_uri, "https://example.org/winners");
    assert_eq!(bond.evidence_hash, [9u8; 32]);
    let liar = h.user(100 * USDC);
    let other = h.user(100 * USDC);
    h.ok(&[ix::post_bond(&k, &liar.pubkey(), 1, outcome::NO, "https://example.org/nothing", [0u8; 32])], &liar, &[]);
    h.ok(&[ix::post_bond(&k, &other.pubkey(), 2, outcome::YES, "https://example.org/winners", [9u8; 32])], &other, &[]);
    let s = [4u8; 32];
    h.ok(&[ix::commit_vote(&k, &voter.pubkey(), ix::vote_commitment(outcome::YES, &s, &voter.pubkey()), 5 * USDC)], &voter, &[]);
    let v = predicant_sdk::decode_vote(&h.svm.get_account(&predicant_sdk::pda::vote(&k.market, &voter.pubkey())).unwrap().data).unwrap();
    assert_eq!(v.yes_held, 7 * USDC);
    assert_eq!(v.no_held, 7 * USDC);
}

#[test]
fn question_markets_need_a_real_challenge_window() {
    let mut h = H::new();
    let creator = h.user(1_000 * USDC);
    let spec = EventSpec {
        version: 1,
        rule: Rule::Question { text: "Will it happen?".into(), source: "x".into(), proposal_bond: 10 * USDC },
        close_ts: NOW + 600,
    };
    let params = MarketParams { b: 50 * USDC, initial_price_bps: 5000, fee_bps: 0, batch_slots: 2, challenge_slots: 300, keeper_bounty: USDC, max_vault: 250 * USDC };
    let usdc = h.usdc;
    let (_, ixs) = ix::create_and_open(&creator.pubkey(), &spec, &params, &usdc, &predicant_sdk::TOKEN_PROGRAM);
    h.fails_with(&ixs, &creator, &[], "BadRule");
}
