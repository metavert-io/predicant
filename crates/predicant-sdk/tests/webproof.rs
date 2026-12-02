mod common;

use common::*;
use k256::ecdsa::SigningKey;
use predicant_sdk::ix::{self, MarketKeys};
use predicant_sdk::witness::{address_of, registration_proof, sign_statement};
use predicant_sdk::{
    outcome, pda, status, web_result, EventSpec, JsonGuard, JsonSelect, JsonTest, MarketParams, Rule, Sighting,
    WebCheck, WebMode, WebStatement,
};
use solana_keypair::Keypair;
use solana_signer::Signer;

const URL: &str = "https://statsapi.mlb.com/api/v1.1/game/776496/feed/live";
const WON: &str = "true";
const LOST: &str = "false";
const CHALLENGE_SLOTS: u32 = 300;
const GRACE: u32 = 3_600;
const MAX_AGE: u32 = 300;
/// The bond floor: 10 whole tokens (2% of these small vaults is less).
const BOND: u64 = 10 * USDC;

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

/// "The home team won": only readable once the game is final.
fn check() -> WebCheck {
    WebCheck::Json {
        guard: Some(JsonGuard {
            select: JsonSelect::Pointer { pointer: "/gameData/status/abstractGameState".into() },
            value: "\"Final\"".into(),
        }),
        select: JsonSelect::Pointer { pointer: "/liveData/linescore/teams/home/isWinner".into() },
        test: JsonTest::Equals { value: WON.into() },
    }
}

fn spec(ws: &[&W], threshold: u8, close: i64, mode: WebMode) -> EventSpec {
    EventSpec {
        version: 1,
        rule: Rule::WebProof {
            url: URL.into(),
            check: check(),
            witnesses: ws.iter().map(|w| w.addr).collect(),
            threshold,
            max_age_secs: MAX_AGE,
            grace_secs: GRACE,
            mode,
        },
        close_ts: close,
    }
}

fn params() -> MarketParams {
    MarketParams { b: 50 * USDC, initial_price_bps: 5000, fee_bps: 0, batch_slots: 2, challenge_slots: CHALLENGE_SLOTS, keeper_bounty: USDC, max_vault: 0 }
}

fn market(h: &mut H, creator: &Keypair, ws: &[&W], threshold: u8, close: i64, mode: WebMode) -> MarketKeys {
    let usdc = h.usdc;
    let (m, ixs) = ix::create_and_open(&creator.pubkey(), &spec(ws, threshold, close, mode), &params(), &usdc, &predicant_sdk::TOKEN_PROGRAM);
    h.ok(&ixs, creator, &[]);
    MarketKeys::from_market(m, &h.market(&m))
}

fn statement(fetched_at: i64, extracted: &str, result: u8, page: u8) -> WebStatement {
    WebStatement { version: 2, url: URL.into(), check: check(), fetched_at, http_status: 200, content_sha256: [page; 32], extracted: extracted.into(), result }
}

/// A witness's own signed sighting: it saw `extracted` at `fetched_at`.
fn sighting(w: &W, fetched_at: i64, extracted: &str, result: u8) -> Sighting {
    let st = statement(fetched_at, extracted, result, fetched_at as u8);
    Sighting { fetched_at, http_status: 200, content_sha256: st.content_sha256, extracted: extracted.into(), signature: sign_statement(&w.key, &st) }
}

fn yes(w: &W, t: i64) -> Sighting {
    sighting(w, t, WON, web_result::HOLDS)
}

fn no(w: &W, t: i64) -> Sighting {
    sighting(w, t, LOST, web_result::DOES_NOT_HOLD)
}

fn settle_web(h: &mut H, k: &MarketKeys, by: &Keypair, bounty_owner: &anchor_lang::prelude::Pubkey) {
    let usdc = h.usdc;
    h.ok(&[ix::create_ata_idempotent(&by.pubkey(), bounty_owner, &usdc, &predicant_sdk::TOKEN_PROGRAM), ix::settle_web(k, &by.pubkey(), bounty_owner)], by, &[]);
}

fn record(h: &H, k: &MarketKeys) -> predicant_sdk::WebProofRecord {
    predicant_sdk::decode_web_proof(&h.svm.get_account(&pda::web_proof(&k.market)).unwrap().data).unwrap()
}

fn source(h: &H) -> predicant_sdk::WebSource {
    let host = predicant::state::url_host(URL).unwrap();
    predicant_sdk::decode_web_source(&h.svm.get_account(&pda::web_source(&host)).unwrap().data).unwrap()
}

fn witness_state(h: &H, w: &W) -> predicant_sdk::Witness {
    predicant_sdk::decode_witness(&h.svm.get_account(&pda::witness(&w.addr)).unwrap().data).unwrap()
}

#[test]
fn final_result_two_of_three_settles_yes_and_the_bond_comes_back() {
    let mut h = H::new();
    let creator = h.user(1_000 * USDC);
    let poster = h.user(20 * USDC);
    let (w1, w2, w3) = (witness(&mut h, 1), witness(&mut h, 2), witness(&mut h, 3));
    let close = NOW + 7_200;
    let k = market(&mut h, &creator, &[&w1, &w2, &w3], 2, close, WebMode::FinalResult);
    // The game ended early: final-result evidence counts before close.
    h.set_time(NOW + 100);
    let obs = |s: Vec<Sighting>, who: &[[u8; 20]]| ix::observe_web(&k, URL, &poster.pubkey(), web_result::HOLDS, s, who);
    // One witness is not enough; the same witness twice doesn't count twice.
    h.fails_with(&[obs(vec![yes(&w1, NOW + 90)], &[w1.addr])], &poster, &[], "NotEnoughWitnesses");
    assert!(h.send(&[obs(vec![yes(&w1, NOW + 90), yes(&w1, NOW + 91)], &[w1.addr, w1.addr])], &poster, &[]).is_err());
    // A sighting signed as "did not hold" can't be passed off as "held".
    let mut forged = no(&w1, NOW + 90);
    forged.extracted = WON.into();
    h.fails_with(&[obs(vec![forged, yes(&w2, NOW + 92)], &[w1.addr, w2.addr])], &poster, &[], "NotEnoughWitnesses");
    // Fetched before the market existed.
    h.fails_with(&[obs(vec![yes(&w1, NOW - 1), yes(&w2, NOW + 92)], &[w1.addr, w2.addr])], &poster, &[], "StatementTooOld");
    // An outsider's signature doesn't count.
    let outsider = W { key: SigningKey::from_slice(&[9u8; 32]).unwrap(), addr: [0u8; 20], operator: h.user(0) };
    let alien = address_of(outsider.key.verifying_key());
    h.fails_with(&[obs(vec![yes(&w1, NOW + 90), yes(&outsider, NOW + 91)], &[w1.addr, alien])], &poster, &[], "NotEnoughWitnesses");

    // Two listed witnesses, each signing its own fetch (different times, different page hashes).
    h.ok(&[obs(vec![yes(&w2, NOW + 88), yes(&w3, NOW + 95)], &[w2.addr, w3.addr])], &poster, &[]);
    assert_eq!(h.market(&k.market).status, status::OBSERVED, "evidence stops trading");
    assert_eq!(h.usdc_of(&poster.pubkey()), 20 * USDC - BOND, "the claim locks a bond");
    h.fails_with(&[ix::settle_web(&k, &poster.pubkey(), &poster.pubkey())], &poster, &[], "ChallengeWindowOpen");
    h.warp(CHALLENGE_SLOTS as u64);
    settle_web(&mut h, &k, &poster, &poster.pubkey());
    assert_eq!(h.market(&k.market).outcome, outcome::YES);
    h.ok(&[ix::collect_bond(&k, &poster.pubkey())], &poster, &[]);
    assert_eq!(h.usdc_of(&poster.pubkey()), 21 * USDC, "bond back, plus the bounty");
    h.fails_with(&[ix::collect_bond(&k, &poster.pubkey())], &poster, &[], "NothingToClaim");
    let rec = record(&h, &k);
    assert_eq!(rec.sightings.iter().map(|x| x.address).collect::<Vec<_>>(), vec![w2.addr, w3.addr]);
    assert_eq!(witness_state(&h, &w2).attestations, 1);
    let s = source(&h);
    assert_eq!((s.host.as_str(), s.sightings[web_result::HOLDS as usize]), ("statsapi.mlb.com", 2));
}

#[test]
fn each_witness_reports_the_value_it_saw() {
    // A live number can move between two witnesses' fetches; only the result must agree.
    let mut h = H::new();
    let creator = h.user(1_000 * USDC);
    let poster = h.user(20 * USDC);
    let (w1, w2) = (witness(&mut h, 1), witness(&mut h, 2));
    let k = market(&mut h, &creator, &[&w1, &w2], 2, NOW + 3_600, WebMode::BeforeDeadline);
    h.set_time(NOW + 100);
    let a = sighting(&w1, NOW + 90, "101", web_result::HOLDS);
    let b = sighting(&w2, NOW + 92, "102", web_result::HOLDS);
    h.ok(&[ix::observe_web(&k, URL, &poster.pubkey(), web_result::HOLDS, vec![a, b], &[w1.addr, w2.addr])], &poster, &[]);
    let rec = record(&h, &k);
    assert_eq!((rec.sightings[0].sighting.extracted.as_str(), rec.sightings[1].sighting.extracted.as_str()), ("101", "102"));
}

#[test]
fn before_deadline_no_waits_for_late_yes_and_silence_is_invalid() {
    let mut h = H::new();
    let creator = h.user(1_000 * USDC);
    let keeper = h.user(20 * USDC);
    let w1 = witness(&mut h, 1);
    let close = NOW + 600;
    let a = market(&mut h, &creator, &[&w1], 1, close, WebMode::BeforeDeadline);
    h.fails_with(&[ix::settle(&a, &keeper.pubkey(), &keeper.pubkey())], &keeper, &[], "NothingToSettle");
    let claim_no = |k: &MarketKeys, t: i64| ix::observe_web(k, URL, &keeper.pubkey(), web_result::DOES_NOT_HOLD, vec![no(&w1, t)], &[w1.addr]);
    // NO only once every YES reading fetched before close has had its chance (close + max_age).
    h.set_time(close + 60);
    h.fails_with(&[claim_no(&a, close + 50)], &keeper, &[], "NotClosed");
    // A YES reading fetched before close can still be posted then.
    let late_yes = ix::observe_web(&a, URL, &keeper.pubkey(), web_result::HOLDS, vec![yes(&w1, close - 10)], &[w1.addr]);
    let fetched_after = ix::observe_web(&a, URL, &keeper.pubkey(), web_result::HOLDS, vec![yes(&w1, close + 10)], &[w1.addr]);
    h.fails_with(&[fetched_after], &keeper, &[], "StatementTooOld");
    h.set_time(close + MAX_AGE as i64 + 10);
    h.fails_with(&[late_yes], &keeper, &[], "StatementTooOld");
    h.ok(&[claim_no(&a, close + MAX_AGE as i64)], &keeper, &[]);
    h.warp(CHALLENGE_SLOTS as u64);
    settle_web(&mut h, &a, &keeper, &keeper.pubkey());
    assert_eq!(h.market(&a.market).outcome, outcome::NO);

    // Market B: nobody posts readable evidence (say the site is down). After the grace period: INVALID.
    h.set_time(NOW);
    let b = market(&mut h, &creator, &[&w1], 1, close + 10, WebMode::BeforeDeadline);
    h.set_time(close + 10 + GRACE as i64);
    h.fails_with(&[ix::settle(&b, &keeper.pubkey(), &keeper.pubkey())], &keeper, &[], "NothingToSettle");
    h.set_time(close + 11 + GRACE as i64);
    h.fails_with(&[claim_no(&b, close + GRACE as i64)], &keeper, &[], "StatementTooOld");
    let usdc = h.usdc;
    h.ok(&[ix::create_ata_idempotent(&keeper.pubkey(), &keeper.pubkey(), &usdc, &predicant_sdk::TOKEN_PROGRAM), ix::settle(&b, &keeper.pubkey(), &keeper.pubkey())], &keeper, &[]);
    assert_eq!(h.market(&b.market).outcome, outcome::INVALID);
}

/// 2-of-3 market. w1 and w2 claim YES at t; then w3 and w1 saw "lost" within
/// a minute (n − k + 1 = 2 are needed to challenge).
fn challenged(h: &mut H) -> (MarketKeys, Keypair, Keypair, [W; 3]) {
    let creator = h.user(1_000 * USDC);
    let claimant = h.user(20 * USDC);
    let challenger = h.user(20 * USDC);
    let ws = [witness(h, 1), witness(h, 2), witness(h, 3)];
    let k = market(h, &creator, &[&ws[0], &ws[1], &ws[2]], 2, NOW + 3_600, WebMode::FinalResult);
    h.set_time(NOW + 100);
    h.ok(&[ix::observe_web(&k, URL, &claimant.pubkey(), web_result::HOLDS, vec![yes(&ws[0], NOW + 95), yes(&ws[1], NOW + 96)], &[ws[0].addr, ws[1].addr])], &claimant, &[]);
    h.set_time(NOW + 170);
    let challenge = |s: Vec<Sighting>, who: &[[u8; 20]]| ix::contradict_web(&k, URL, &challenger.pubkey(), s, who);
    // One witness can't challenge a 2-of-3 claim; readings from another minute don't count.
    h.fails_with(&[challenge(vec![no(&ws[2], NOW + 120)], &[ws[2].addr])], &challenger, &[], "NotEnoughWitnesses");
    h.fails_with(&[challenge(vec![no(&ws[2], NOW + 160), no(&ws[0], NOW + 120)], &[ws[2].addr, ws[0].addr])], &challenger, &[], "StatementTooOld");
    h.ok(&[challenge(vec![no(&ws[2], NOW + 120), no(&ws[0], NOW + 121)], &[ws[2].addr, ws[0].addr])], &challenger, &[]);
    assert_eq!(h.usdc_of(&challenger.pubkey()), 20 * USDC - BOND, "the challenge locks a matching bond");
    h.fails_with(&[challenge(vec![no(&ws[1], NOW + 122), no(&ws[2], NOW + 123)], &[ws[1].addr, ws[2].addr])], &challenger, &[], "AlreadySettled");
    (k, claimant, challenger, ws)
}

#[test]
fn a_fishing_challenge_loses_its_bond_to_the_claimant() {
    let mut h = H::new();
    let (k, claimant, challenger, ws) = challenged(&mut h);
    let recheck = |result: u8, s: Vec<Sighting>, who: &[[u8; 20]]| ix::recheck_web(&k.market, URL, &claimant.pubkey(), result, s, who);
    h.set_time(NOW + 400);
    // Re-check evidence must be fetched after the challenge, by as many witnesses as the claim needed.
    h.fails_with(&[recheck(web_result::HOLDS, vec![yes(&ws[1], NOW + 150), yes(&ws[2], NOW + 390)], &[ws[1].addr, ws[2].addr])], &claimant, &[], "StatementTooOld");
    h.fails_with(&[recheck(web_result::HOLDS, vec![yes(&ws[2], NOW + 390)], &[ws[2].addr])], &claimant, &[], "NotEnoughWitnesses");
    h.ok(&[recheck(web_result::HOLDS, vec![yes(&ws[2], NOW + 390), yes(&ws[1], NOW + 391)], &[ws[2].addr, ws[1].addr])], &claimant, &[]);
    h.warp(CHALLENGE_SLOTS as u64);
    h.fails_with(&[ix::settle_web(&k, &claimant.pubkey(), &claimant.pubkey())], &claimant, &[], "ChallengeWindowOpen");
    h.set_time(NOW + 170 + 1_800);
    settle_web(&mut h, &k, &claimant, &claimant.pubkey());
    assert_eq!(h.market(&k.market).outcome, outcome::YES);
    h.ok(&[ix::collect_bond(&k, &claimant.pubkey())], &claimant, &[]);
    assert_eq!(h.usdc_of(&claimant.pubkey()), 20 * USDC + BOND + USDC, "claimant: own bond, the challenger's bond, bounty");
    h.fails_with(&[ix::collect_bond(&k, &challenger.pubkey())], &challenger, &[], "NothingToClaim");
    let s = source(&h);
    assert_eq!((s.disagreements, s.retractions), (1, 0));
}

#[test]
fn a_source_that_changes_its_answer_settles_invalid_and_refunds_both() {
    let mut h = H::new();
    let (k, claimant, challenger, ws) = challenged(&mut h);
    h.set_time(NOW + 400);
    let r = |s: Vec<Sighting>, who: &[[u8; 20]]| ix::recheck_web(&k.market, URL, &challenger.pubkey(), web_result::DOES_NOT_HOLD, s, who);
    h.ok(&[r(vec![no(&ws[0], NOW + 395), no(&ws[2], NOW + 396)], &[ws[0].addr, ws[2].addr])], &challenger, &[]);
    h.fails_with(&[r(vec![no(&ws[0], NOW + 397), no(&ws[1], NOW + 398)], &[ws[0].addr, ws[1].addr])], &challenger, &[], "AlreadySettled");
    h.warp(CHALLENGE_SLOTS as u64);
    h.set_time(NOW + 170 + 1_800);
    let settler = h.user(0);
    settle_web(&mut h, &k, &settler, &settler.pubkey());
    assert_eq!(h.market(&k.market).outcome, outcome::INVALID, "a source that said both things decides neither");
    h.ok(&[ix::collect_bond(&k, &challenger.pubkey())], &challenger, &[]);
    h.ok(&[ix::collect_bond(&k, &claimant.pubkey())], &claimant, &[]);
    assert_eq!(h.usdc_of(&challenger.pubkey()), 20 * USDC, "nobody was shown to have lied: bonds back");
    assert_eq!(h.usdc_of(&claimant.pubkey()), 20 * USDC);
    let s = source(&h);
    assert_eq!((s.disagreements, s.retractions), (1, 1));
}

#[test]
fn a_recheck_with_no_answer_or_both_answers_refunds_both_bonds() {
    for both in [false, true] {
        let mut h = H::new();
        let (k, claimant, challenger, ws) = challenged(&mut h);
        if both {
            h.set_time(NOW + 400);
            h.ok(&[ix::recheck_web(&k.market, URL, &claimant.pubkey(), web_result::HOLDS, vec![yes(&ws[1], NOW + 390), yes(&ws[2], NOW + 391)], &[ws[1].addr, ws[2].addr])], &claimant, &[]);
            h.ok(&[ix::recheck_web(&k.market, URL, &challenger.pubkey(), web_result::DOES_NOT_HOLD, vec![no(&ws[0], NOW + 392), no(&ws[2], NOW + 393)], &[ws[0].addr, ws[2].addr])], &challenger, &[]);
        }
        h.warp(CHALLENGE_SLOTS as u64);
        h.set_time(NOW + 170 + 1_800);
        h.fails_with(&[ix::recheck_web(&k.market, URL, &claimant.pubkey(), web_result::HOLDS, vec![yes(&ws[0], NOW + 1_960), yes(&ws[1], NOW + 1_961)], &[ws[0].addr, ws[1].addr])], &claimant, &[], "WrongPhase");
        let settler = h.user(0);
        settle_web(&mut h, &k, &settler, &settler.pubkey());
        assert_eq!(h.market(&k.market).outcome, outcome::INVALID);
        assert_eq!(h.usdc_of(&settler.pubkey()), USDC, "nobody was shown right: the bounty goes to the settler");
        h.ok(&[ix::collect_bond(&k, &claimant.pubkey())], &claimant, &[]);
        h.ok(&[ix::collect_bond(&k, &challenger.pubkey())], &challenger, &[]);
        assert_eq!(h.usdc_of(&claimant.pubkey()), 20 * USDC);
        assert_eq!(h.usdc_of(&challenger.pubkey()), 20 * USDC);
    }
}

#[test]
fn an_unbonding_witness_still_serves_the_markets_it_joined() {
    let mut h = H::new();
    let creator = h.user(1_000 * USDC);
    let poster = h.user(20 * USDC);
    let (w1, w2) = (witness(&mut h, 1), witness(&mut h, 2));
    let close = NOW + 3_600;
    let k = market(&mut h, &creator, &[&w1, &w2], 2, close, WebMode::FinalResult);
    assert_eq!(witness_state(&h, &w1).obligations_until, close + GRACE as i64 + 4 * 3_600);
    // w1 starts unbonding (say it holds the losing side and wants the market to go INVALID).
    let op = w1.operator.insecure_clone();
    h.ok(&[ix::request_unbond(&op.pubkey(), &w1.addr)], &op, &[]);
    // It can't be listed in new markets…
    let usdc = h.usdc;
    let (_, ixs) = ix::create_and_open(&creator.pubkey(), &spec(&[&w1, &w2], 2, close + 1, WebMode::FinalResult), &params(), &usdc, &predicant_sdk::TOKEN_PROGRAM);
    h.fails_with(&ixs, &creator, &[], "WitnessInactive");
    // …but its signatures still count for this one, and its stake stays locked past the unbonding period.
    h.set_time(NOW + 100);
    h.ok(&[ix::observe_web(&k, URL, &poster.pubkey(), web_result::HOLDS, vec![yes(&w1, NOW + 90), yes(&w2, NOW + 91)], &[w1.addr, w2.addr])], &poster, &[]);
    h.warp(3_024_000);
    h.fails_with(&[ix::withdraw_stake(&op.pubkey(), &w1.addr)], &op, &[], "StakeLocked");
    h.set_time(close + GRACE as i64 + 4 * 3_600 + 1);
    h.ok(&[ix::withdraw_stake(&op.pubkey(), &w1.addr)], &op, &[]);
}

#[test]
fn retractions_need_a_yes_settled_market_and_one_of_its_witnesses() {
    let mut h = H::new();
    let creator = h.user(1_000 * USDC);
    let poster = h.user(20 * USDC);
    let reporter = h.user(0);
    let (w1, w2) = (witness(&mut h, 1), witness(&mut h, 2));
    let k = market(&mut h, &creator, &[&w1], 1, NOW + 3_600, WebMode::FinalResult);
    h.set_time(NOW + 100);
    h.ok(&[ix::observe_web(&k, URL, &poster.pubkey(), web_result::HOLDS, vec![yes(&w1, NOW + 90)], &[w1.addr])], &poster, &[]);
    let later = statement(NOW + 500, LOST, web_result::DOES_NOT_HOLD, 7);
    h.set_time(NOW + 600);
    // Not settled yet.
    h.fails_with(&[ix::report_retraction(&reporter.pubkey(), &k.market, later.clone(), sign_statement(&w1.key, &later), &w1.addr)], &reporter, &[], "NotSettled");
    h.warp(CHALLENGE_SLOTS as u64);
    settle_web(&mut h, &k, &poster, &poster.pubkey());
    // A registered witness that isn't one of the market's doesn't count.
    h.fails_with(&[ix::report_retraction(&reporter.pubkey(), &k.market, later.clone(), sign_statement(&w2.key, &later), &w2.addr)], &reporter, &[], "NotEnoughWitnesses");
    h.ok(&[ix::report_retraction(&reporter.pubkey(), &k.market, later.clone(), sign_statement(&w1.key, &later), &w1.addr)], &reporter, &[]);
    assert_eq!(source(&h).retractions, 1);
}

#[test]
fn contradictory_signatures_cost_the_witness_its_stake() {
    let mut h = H::new();
    let creator = h.user(1_000 * USDC);
    let reporter = h.user(0);
    let (w1, w2) = (witness(&mut h, 1), witness(&mut h, 2));
    let a = statement(NOW, WON, web_result::HOLDS, 5);
    let b = statement(NOW, LOST, web_result::DOES_NOT_HOLD, 5);
    h.fails_with(&[ix::slash_witness(&reporter.pubkey(), &w1.addr, a.clone(), sign_statement(&w1.key, &a), a.clone(), sign_statement(&w1.key, &a))], &reporter, &[], "NoEquivocation");
    h.fails_with(&[ix::slash_witness(&reporter.pubkey(), &w1.addr, a.clone(), sign_statement(&w1.key, &a), b.clone(), sign_statement(&w2.key, &b))], &reporter, &[], "BadSignature");
    let before = h.svm.get_balance(&reporter.pubkey()).unwrap();
    h.ok(&[ix::slash_witness(&reporter.pubkey(), &w1.addr, a.clone(), sign_statement(&w1.key, &a), b.clone(), sign_statement(&w1.key, &b))], &reporter, &[]);
    let after = h.svm.get_balance(&reporter.pubkey()).unwrap();
    assert!(after > before + 240_000_000, "reporter gets half of the 0.5 SOL stake; the rest is burned");
    let w = witness_state(&h, &w1);
    assert!(w.slashed && w.stake == 0);
    let usdc = h.usdc;
    let (_, ixs) = ix::create_and_open(&creator.pubkey(), &spec(&[&w1], 1, NOW + 600, WebMode::FinalResult), &params(), &usdc, &predicant_sdk::TOKEN_PROGRAM);
    h.fails_with(&ixs, &creator, &[], "WitnessInactive");
}

#[test]
fn market_rules_are_validated() {
    let mut h = H::new();
    let creator = h.user(1_000 * USDC);
    let ws = [witness(&mut h, 1), witness(&mut h, 2), witness(&mut h, 3)];
    let all = [&ws[0], &ws[1], &ws[2]];
    let usdc = h.usdc;
    let try_spec = |h: &mut H, s: EventSpec, p: MarketParams| {
        let (_, ixs) = ix::create_and_open(&creator.pubkey(), &s, &p, &usdc, &predicant_sdk::TOKEN_PROGRAM);
        h.fails_with(&ixs, &creator, &[], "BadRule");
    };
    let edit = |f: &dyn Fn(&mut Rule)| {
        let mut s = spec(&all, 2, NOW + 600, WebMode::FinalResult);
        f(&mut s.rule);
        s
    };
    // A simple majority isn't enough: 1 of 3 could settle alone and 2 honest witnesses couldn't answer it.
    try_spec(&mut h, spec(&all, 1, NOW + 600, WebMode::FinalResult), params());
    // Too short a challenge window for web evidence.
    try_spec(&mut h, spec(&all, 2, NOW + 600, WebMode::FinalResult), MarketParams { challenge_slots: 10, ..params() });
    // Grace period too short.
    try_spec(&mut h, edit(&|r| if let Rule::WebProof { grace_secs, .. } = r { *grace_secs = 10 }), params());
    // A final-result market needs a guard saying when the page is final.
    try_spec(&mut h, edit(&|r| if let Rule::WebProof { check: WebCheck::Json { guard, .. }, .. } = r { *guard = None }), params());
    // A text check needs a page marker.
    try_spec(&mut h, edit(&|r| if let Rule::WebProof { check, .. } = r {
        *check = WebCheck::TextContains { text: "Nationals win".into(), marker: " ".into(), visible: true, case_insensitive: false };
    }), params());
    // A Find selector needs a pointer key.
    try_spec(&mut h, edit(&|r| if let Rule::WebProof { check: WebCheck::Json { select, .. }, .. } = r {
        *select = JsonSelect::Find { array: "/dates/0/games".into(), key: "gamePk".into(), key_value: "776496".into(), field: "/status".into() };
    }), params());
    // Not https.
    try_spec(&mut h, edit(&|r| if let Rule::WebProof { url, .. } = r { *url = "http://statsapi.mlb.com/api/v1/schedule".into() }), params());
    // The fee rate is capped at 0.07.
    let (_, ixs) = ix::create_and_open(&creator.pubkey(), &spec(&all, 2, NOW + 600, WebMode::FinalResult), &MarketParams { fee_bps: 701, ..params() }, &usdc, &predicant_sdk::TOKEN_PROGRAM);
    h.fails_with(&ixs, &creator, &[], "FeeTooHigh");
}

#[test]
fn registration_needs_the_key_and_stake_unbonds_slowly() {
    let mut h = H::new();
    let thief = h.user(0);
    let key = SigningKey::from_slice(&[4u8; 32]).unwrap();
    let addr = address_of(key.verifying_key());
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
    let p = MarketParams { max_vault: 250 * USDC, ..params() };
    let usdc = h.usdc;
    let (_, ixs) = ix::create_and_open(&creator.pubkey(), &spec, &p, &usdc, &predicant_sdk::TOKEN_PROGRAM);
    h.fails_with(&ixs, &creator, &[], "QuestionsRetired");
}
