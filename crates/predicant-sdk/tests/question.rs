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
        challenge_slots: 30,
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
    h.fails_with(&[ix::post_bond(&k, &proposer.pubkey(), 0, outcome::YES)], &proposer, &[], "NotClosed");
    h.set_time(close);
    h.ok(&[ix::post_bond(&k, &proposer.pubkey(), 0, outcome::YES)], &proposer, &[]);
    assert_eq!(h.market(&k.market).status, status::PROPOSED);
    h.fails_with(&[ix::settle_question(&k, &proposer.pubkey())], &proposer, &[], "ChallengeWindowOpen");
    h.warp(30);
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
    h.ok(&[ix::post_bond(&k, &liar.pubkey(), 0, outcome::NO)], &liar, &[]);
    // A dispute must pick a different outcome and post twice the bond.
    h.fails_with(&[ix::post_bond(&k, &honest.pubkey(), 1, outcome::NO)], &honest, &[], "BadOutcome");
    h.ok(&[ix::post_bond(&k, &honest.pubkey(), 1, outcome::YES)], &honest, &[]);
    h.ok(&[ix::post_bond(&k, &liar2.pubkey(), 2, outcome::NO)], &liar2, &[]);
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
    h.warp(30);
    h.fails_with(&[ix::reveal_vote(&k, &v1.pubkey(), outcome::NO, s1)], &v1, &[], "BadReveal");
    h.ok(&[ix::reveal_vote(&k, &v1.pubkey(), outcome::YES, s1)], &v1, &[]);
    h.ok(&[ix::reveal_vote(&k, &v2.pubkey(), outcome::YES, s2)], &v2, &[]);
    h.ok(&[ix::reveal_vote(&k, &v3.pubkey(), outcome::NO, s3)], &v3, &[]);
    h.warp(30);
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
