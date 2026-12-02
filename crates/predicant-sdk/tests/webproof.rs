mod common;

use common::*;
use k256::ecdsa::SigningKey;
use predicant_sdk::ix::{self, MarketKeys};
use predicant_sdk::witness::{address_of, registration_proof, sign_statement};
use predicant_sdk::{outcome, pda, status, Cmp, EventSpec, MarketParams, Rule, WebCheck, WebStatement};
use solana_keypair::Keypair;
use solana_signer::Signer;

const URL: &str = "https://hackathons.solana.com/api/perps/results.json";

struct W {
    key: SigningKey,
    addr: [u8; 20],
    operator: Keypair,
}

fn witness(h: &mut H, seed: u8) -> W {
    let key = SigningKey::from_slice(&[seed; 32]).unwrap();
    let addr = address_of(key.verifying_key());
    let operator = h.user(0);
    let proof = registration_proof(&key, &operator.pubkey());
    h.ok(&[ix::register_witness(&operator.pubkey(), addr, proof, &format!("Witness {seed}"), "https://w.example/attest", 500_000_000)], &operator, &[]);
    W { key, addr, operator }
}

fn check() -> WebCheck {
    WebCheck::JsonEquals { pointer: "/status".into(), value: "\"announced\"".into() }
}

fn market(h: &mut H, creator: &Keypair, ws: &[&W], threshold: u8, close: i64) -> MarketKeys {
    let spec = EventSpec {
        version: 1,
        rule: Rule::WebProof { url: URL.into(), check: check(), witnesses: ws.iter().map(|w| w.addr).collect(), threshold, max_age_secs: 300 },
        close_ts: close,
    };
    let params = MarketParams { b: 50 * USDC, initial_price_bps: 5000, fee_bps: 0, batch_slots: 2, challenge_slots: 0, keeper_bounty: USDC, max_vault: 0 };
    let usdc = h.usdc;
    let (m, ixs) = ix::create_and_open(&creator.pubkey(), &spec, &params, &usdc, &predicant_sdk::TOKEN_PROGRAM);
    h.ok(&ixs, creator, &[]);
    MarketKeys::from_market(m, &h.market(&m))
}

/// A witness's own sighting of the page (fetched at `fetched_at`).
fn sighting(w: &W, fetched_at: i64) -> predicant_sdk::Sighting {
    let st = statement(fetched_at, true);
    predicant_sdk::Sighting { fetched_at, http_status: 200, content_sha256: st.content_sha256, signature: sign_statement(&w.key, &st) }
}

const EXTRACTED: &str = "\"announced\"";

fn statement(fetched_at: i64, holds: bool) -> WebStatement {
    WebStatement {
        version: 1,
        url: URL.into(),
        check: check(),
        fetched_at,
        http_status: 200,
        content_sha256: [5u8; 32],
        extracted: "\"announced\"".into(),
        holds,
    }
}

#[test]
fn two_of_three_witnesses_settle_yes_without_any_vote() {
    let mut h = H::new();
    let creator = h.user(1_000 * USDC);
    let poster = h.user(0);
    let (w1, w2, w3) = (witness(&mut h, 1), witness(&mut h, 2), witness(&mut h, 3));
    let close = NOW + 3_600;
    let k = market(&mut h, &creator, &[&w1, &w2, &w3], 2, close);
    h.set_time(NOW + 100);
    let obs = |sights: Vec<predicant_sdk::Sighting>, who: &[[u8; 20]], extracted: &str| {
        ix::observe_web(&k.market, &poster.pubkey(), extracted, sights, who)
    };
    // One witness is not enough; the same witness twice doesn't count twice.
    h.fails_with(&[obs(vec![sighting(&w1, NOW + 90)], &[w1.addr], EXTRACTED)], &poster, &[], "NotEnoughWitnesses");
    assert!(h.send(&[obs(vec![sighting(&w1, NOW + 90), sighting(&w1, NOW + 91)], &[w1.addr, w1.addr], EXTRACTED)], &poster, &[]).is_err());
    // A sighting signed for a different extracted value, or one where the check failed, doesn't verify as this witness.
    h.fails_with(&[obs(vec![sighting(&w1, NOW + 90), sighting(&w2, NOW + 92)], &[w1.addr, w2.addr], "\"pending\"")], &poster, &[], "NotEnoughWitnesses");
    let failed = { let st = statement(NOW + 90, false); predicant_sdk::Sighting { fetched_at: NOW + 90, http_status: 200, content_sha256: st.content_sha256, signature: sign_statement(&w1.key, &st) } };
    h.fails_with(&[obs(vec![failed, sighting(&w2, NOW + 92)], &[w1.addr, w2.addr], EXTRACTED)], &poster, &[], "NotEnoughWitnesses");
    // Too old: fetched more than max_age before posting (or before the market existed).
    h.fails_with(&[obs(vec![sighting(&w1, NOW - 1), sighting(&w2, NOW + 92)], &[w1.addr, w2.addr], EXTRACTED)], &poster, &[], "StatementTooOld");
    // An outsider's signature doesn't count.
    let outsider = W { key: SigningKey::from_slice(&[9u8; 32]).unwrap(), addr: [0u8; 20], operator: h.user(0) };
    let alien_addr = address_of(outsider.key.verifying_key());
    h.fails_with(&[obs(vec![sighting(&w1, NOW + 90), sighting(&outsider, NOW + 91)], &[w1.addr, alien_addr], EXTRACTED)], &poster, &[], "NotEnoughWitnesses");

    // Two listed witnesses, each signing only its own fetch (different times, different page hashes): YES.
    let mut s3 = sighting(&w3, NOW + 95);
    let st3 = { let mut st = statement(NOW + 95, true); st.content_sha256 = [6u8; 32]; st };
    s3.content_sha256 = st3.content_sha256;
    s3.signature = sign_statement(&w3.key, &st3);
    h.ok(&[obs(vec![sighting(&w2, NOW + 88), s3], &[w2.addr, w3.addr], EXTRACTED)], &poster, &[]);
    let m = h.market(&k.market);
    assert_eq!(m.status, status::OBSERVED);
    let usdc = h.usdc;
    h.ok(&[ix::create_ata_idempotent(&poster.pubkey(), &poster.pubkey(), &usdc, &predicant_sdk::TOKEN_PROGRAM), ix::settle(&k, &poster.pubkey(), &poster.pubkey())], &poster, &[]);
    assert_eq!(h.market(&k.market).outcome, outcome::YES);
    assert_eq!(h.usdc_of(&poster.pubkey()), USDC, "the bounty goes to whoever posted the proof");
    // The proof stays on-chain, and the witnesses' records count it.
    let rec = predicant_sdk::decode_web_proof(&h.svm.get_account(&pda::web_proof(&k.market)).unwrap().data).unwrap();
    assert_eq!(rec.sightings.iter().map(|x| x.address).collect::<Vec<_>>(), vec![w2.addr, w3.addr]);
    assert_eq!(rec.extracted, EXTRACTED);
    let w = predicant_sdk::decode_witness(&h.svm.get_account(&pda::witness(&w2.addr)).unwrap().data).unwrap();
    assert_eq!(w.attestations, 1);
    let _ = w1.operator;
}

#[test]
fn no_proof_before_close_settles_no() {
    let mut h = H::new();
    let creator = h.user(1_000 * USDC);
    let keeper = h.user(0);
    let w1 = witness(&mut h, 1);
    let close = NOW + 600;
    let k = market(&mut h, &creator, &[&w1], 1, close);
    let usdc = h.usdc;
    h.fails_with(&[ix::settle(&k, &keeper.pubkey(), &keeper.pubkey())], &keeper, &[], "NothingToSettle");
    h.set_time(close);
    // A proof after close is too late.
    let late = ix::observe_web(&k.market, &keeper.pubkey(), EXTRACTED, vec![sighting(&w1, close - 10)], &[w1.addr]);
    h.fails_with(&[late], &keeper, &[], "TradingClosed");
    h.ok(&[ix::create_ata_idempotent(&keeper.pubkey(), &keeper.pubkey(), &usdc, &predicant_sdk::TOKEN_PROGRAM), ix::settle(&k, &keeper.pubkey(), &keeper.pubkey())], &keeper, &[]);
    assert_eq!(h.market(&k.market).outcome, outcome::NO);
}

#[test]
fn contradictory_signatures_cost_the_witness_its_stake() {
    let mut h = H::new();
    let creator = h.user(1_000 * USDC);
    let reporter = h.user(0);
    let (w1, w2) = (witness(&mut h, 1), witness(&mut h, 2));
    let a = statement(NOW, true);
    let mut b = a.clone();
    b.holds = false;
    // Two statements that agree are not equivocation.
    h.fails_with(&[ix::slash_witness(&reporter.pubkey(), &w1.addr, a.clone(), sign_statement(&w1.key, &a), a.clone(), sign_statement(&w1.key, &a))], &reporter, &[], "NoEquivocation");
    // Another witness's signature doesn't implicate this one.
    h.fails_with(&[ix::slash_witness(&reporter.pubkey(), &w1.addr, a.clone(), sign_statement(&w1.key, &a), b.clone(), sign_statement(&w2.key, &b))], &reporter, &[], "BadSignature");
    let before = h.svm.get_balance(&reporter.pubkey()).unwrap();
    h.ok(&[ix::slash_witness(&reporter.pubkey(), &w1.addr, a.clone(), sign_statement(&w1.key, &a), b.clone(), sign_statement(&w1.key, &b))], &reporter, &[]);
    let after = h.svm.get_balance(&reporter.pubkey()).unwrap();
    assert!(after > before + 240_000_000, "reporter gets half of the 0.5 SOL stake");
    let w = predicant_sdk::decode_witness(&h.svm.get_account(&pda::witness(&w1.addr)).unwrap().data).unwrap();
    assert!(w.slashed && w.stake == 0);
    // A slashed witness can't be listed in a new market.
    let spec = EventSpec { version: 1, rule: Rule::WebProof { url: URL.into(), check: check(), witnesses: vec![w1.addr], threshold: 1, max_age_secs: 300 }, close_ts: NOW + 600 };
    let params = MarketParams { b: 50 * USDC, initial_price_bps: 5000, fee_bps: 0, batch_slots: 2, challenge_slots: 0, keeper_bounty: USDC, max_vault: 0 };
    let usdc = h.usdc;
    let (_, ixs) = ix::create_and_open(&creator.pubkey(), &spec, &params, &usdc, &predicant_sdk::TOKEN_PROGRAM);
    h.fails_with(&ixs, &creator, &[], "WitnessInactive");
}

#[test]
fn registration_needs_the_key_and_stake_unbonds_slowly() {
    let mut h = H::new();
    let thief = h.user(0);
    let key = SigningKey::from_slice(&[4u8; 32]).unwrap();
    let addr = address_of(key.verifying_key());
    // A proof made for someone else can't be reused.
    let owner = h.user(0);
    let proof = registration_proof(&key, &owner.pubkey());
    h.fails_with(&[ix::register_witness(&thief.pubkey(), addr, proof, "Stolen", "https://x.example", 500_000_000)], &thief, &[], "BadSignature");
    h.ok(&[ix::register_witness(&owner.pubkey(), addr, proof, "Mine", "https://x.example", 500_000_000)], &owner, &[]);
    h.ok(&[ix::request_unbond(&owner.pubkey(), &addr)], &owner, &[]);
    h.fails_with(&[ix::withdraw_stake(&owner.pubkey(), &addr)], &owner, &[], "StakeLocked");
    h.warp(3_024_000);
    let before = h.svm.get_balance(&owner.pubkey()).unwrap();
    h.ok(&[ix::withdraw_stake(&owner.pubkey(), &addr)], &owner, &[]);
    assert!(h.svm.get_balance(&owner.pubkey()).unwrap() > before + 490_000_000);
}

#[test]
fn questions_decided_by_votes_are_retired() {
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
    h.fails_with(&ixs, &creator, &[], "QuestionsRetired");
    let _ = Cmp::Eq;
}
