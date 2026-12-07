mod common;

use common::*;
use k256::ecdsa::SigningKey;
use predicant_sdk::ix::{self, MarketKeys};
use predicant_sdk::witness::{address_of, registration_proof, sign_statement};
use predicant_sdk::{
    outcome, pda, status, web_result, EventSpec, JsonGuard, JsonSelect, JsonTest, MarketParams, Rule, Sighting,
    WebCheck, WebMode, WebStatement,
};
use predicant::instructions::web::LIVE_POST_SECS;
use solana_keypair::Keypair;
use solana_signer::Signer;

const URL: &str = "https://statsapi.mlb.com/api/v1.1/game/776496/feed/live";
const WON: &str = "true";
const LOST: &str = "false";
const CHALLENGE_SLOTS: u32 = 600;
const GRACE: u32 = 3_600;
const MAX_AGE: u32 = 300;
const WITNESS_FEE: u64 = USDC / 2;

struct W {
    key: SigningKey,
    addr: [u8; 20],
    operator: Keypair,
}

fn witness_with_horizon(h: &mut H, seed: u8, horizon: u32) -> W {
    let key = SigningKey::from_slice(&[seed; 32]).unwrap();
    let addr = address_of(key.verifying_key());
    let operator = h.user(0);
    let proof = registration_proof(&key, &operator.pubkey());
    h.ok(&[ix::register_witness(&operator.pubkey(), addr, proof, &format!("Witness {seed}"), "https://w.example/attest", 500_000_000, horizon)], &operator, &[]);
    W { key, addr, operator }
}

fn witness(h: &mut H, seed: u8) -> W {
    witness_with_horizon(h, seed, 0)
}

/// A witness registered with `stake` lamports.
fn witness_staked(h: &mut H, seed: u8, stake: u64) -> W {
    let key = SigningKey::from_slice(&[seed; 32]).unwrap();
    let addr = address_of(key.verifying_key());
    let operator = h.user(0);
    let proof = registration_proof(&key, &operator.pubkey());
    h.ok(&[ix::register_witness(&operator.pubkey(), addr, proof, &format!("Witness {seed}"), "https://w.example/attest", stake, 0)], &operator, &[]);
    W { key, addr, operator }
}

/// Mark a witness slashed in place (as if an equivocation had been reported).
fn mark_slashed(h: &mut H, w: &W) {
    use anchor_lang::{AccountDeserialize, AccountSerialize};
    let key = pda::witness(&w.addr);
    let mut acct = h.svm.get_account(&key).unwrap();
    let mut wit = predicant::state::Witness::try_deserialize(&mut &acct.data[..]).unwrap();
    wit.slashed = true;
    let mut buf = Vec::new();
    wit.try_serialize(&mut buf).unwrap();
    acct.data[..buf.len()].copy_from_slice(&buf);
    h.svm.set_account(key, acct).unwrap();
}

fn witnesses(h: &mut H, n: u8) -> Vec<W> {
    (1..=n).map(|i| witness(h, i)).collect()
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

fn spec_with(ws: &[&W], threshold: u8, close: i64, mode: WebMode, observe_after: i64) -> EventSpec {
    EventSpec {
        version: 1,
        rule: Rule::WebProof {
            sources: vec![predicant_sdk::SourceSpec { url: URL.into(), check: check() }],
            sources_needed: 1,
            witnesses: ws.iter().map(|w| w.addr).collect(),
            threshold,
            max_age_secs: MAX_AGE,
            grace_secs: GRACE,
            mode,
            observe_after,
        },
        close_ts: close,
    }
}

/// Final-result markets stop trading at observe_after, which must be set: by
/// default here, 80 s after creation (time to trade, then evidence counts).
const RESULT_FROM: i64 = NOW + 80;

fn spec(ws: &[&W], threshold: u8, close: i64, mode: WebMode) -> EventSpec {
    spec_with(ws, threshold, close, mode, if mode == WebMode::FinalResult { RESULT_FROM } else { 0 })
}

fn params() -> MarketParams {
    MarketParams {
        b: 50 * USDC,
        initial_price_bps: 5000,
        fee_bps: 0,
        batch_slots: 5,
        challenge_slots: CHALLENGE_SLOTS,
        keeper_bounty: USDC,
        max_vault: 0,
        witness_fee: WITNESS_FEE,
        clear_reward: 0,
        clear_reserve: 0,
        order_fee: USDC / 100,
    }
}

fn create(h: &mut H, creator: &Keypair, s: EventSpec) -> MarketKeys {
    let usdc = h.usdc;
    let (m, ixs) = ix::create_and_open(&creator.pubkey(), &s, &params(), &usdc, &predicant_sdk::TOKEN_PROGRAM);
    h.ok(&ixs, creator, &[]);
    MarketKeys::from_market(m, &h.market(&m))
}

fn refs(ws: &[W]) -> Vec<&W> {
    ws.iter().collect()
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

fn claim(k: &MarketKeys, by: &Keypair, result: u8, readings: Vec<(&W, i64)>) -> anchor_lang::solana_program::instruction::Instruction {
    let s = readings.iter().map(|(w, t)| if result == web_result::HOLDS { yes(w, *t) } else { no(w, *t) }).collect();
    let who: Vec<[u8; 20]> = readings.iter().map(|(w, _)| w.addr).collect();
    ix::observe_web(k, URL, 0, &by.pubkey(), result, s, &who)
}

fn challenge(k: &MarketKeys, by: &Keypair, result: u8, readings: Vec<(&W, i64)>) -> anchor_lang::solana_program::instruction::Instruction {
    let s = readings.iter().map(|(w, t)| if result == web_result::HOLDS { yes(w, *t) } else { no(w, *t) }).collect();
    let who: Vec<[u8; 20]> = readings.iter().map(|(w, _)| w.addr).collect();
    ix::contradict_web(k, URL, 0, &by.pubkey(), s, &who)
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
fn three_of_four_settles_yes_and_tolerates_one_faulty_witness() {
    let mut h = H::new();
    let creator = h.user(1_000 * USDC);
    let poster = h.user(0);
    let ws = witnesses(&mut h, 4);
    let close = NOW + 7_200;
    let k = create(&mut h, &creator, spec(&refs(&ws), 3, close, WebMode::FinalResult));
    h.set_time(NOW + 100);
    // One faulty witness can't claim on its own; two aren't enough either (n − f = 3).
    h.fails_with(&[claim(&k, &poster, web_result::HOLDS, vec![(&ws[0], NOW + 90)])], &poster, &[], "NotEnoughWitnesses");
    h.fails_with(&[claim(&k, &poster, web_result::HOLDS, vec![(&ws[0], NOW + 90), (&ws[1], NOW + 91)])], &poster, &[], "NotEnoughWitnesses");
    // A sighting signed as "did not hold" can't be passed off as "held".
    let mut forged = no(&ws[0], NOW + 90);
    forged.extracted = WON.into();
    let who = [ws[0].addr, ws[1].addr, ws[2].addr];
    h.fails_with(&[ix::observe_web(&k, URL, 0, &poster.pubkey(), web_result::HOLDS, vec![forged, yes(&ws[1], NOW + 91), yes(&ws[2], NOW + 92)], &who)], &poster, &[], "NotEnoughWitnesses");
    // Fetched before the market existed.
    h.fails_with(&[claim(&k, &poster, web_result::HOLDS, vec![(&ws[0], NOW - 1), (&ws[1], NOW + 91), (&ws[2], NOW + 92)])], &poster, &[], "StatementTooOld");
    // Three of four, each signing its own fetch: YES. The fourth witness can be offline.
    h.ok(&[claim(&k, &poster, web_result::HOLDS, vec![(&ws[1], NOW + 88), (&ws[2], NOW + 95), (&ws[3], NOW + 96)])], &poster, &[]);
    assert_eq!(h.market(&k.market).status, status::OBSERVED, "evidence stops trading");
    // One faulty witness alone can't void it (a challenge needs f + 1 = 2).
    h.set_time(NOW + 150);
    h.fails_with(&[challenge(&k, &poster, web_result::DOES_NOT_HOLD, vec![(&ws[0], NOW + 100)])], &poster, &[], "NotEnoughWitnesses");
    h.fails_with(&[ix::settle_web(&k, &poster.pubkey(), &poster.pubkey())], &poster, &[], "ChallengeWindowOpen");
    h.warp(CHALLENGE_SLOTS as u64);
    settle_web(&mut h, &k, &poster, &poster.pubkey());
    assert_eq!(h.market(&k.market).outcome, outcome::YES);
    assert_eq!(h.usdc_of(&poster.pubkey()), USDC, "the bounty goes to whoever posted the evidence");
    assert_eq!(witness_state(&h, &ws[2]).attestations, 1);
    let s = source(&h);
    assert_eq!((s.host.as_str(), s.proofs, s.sightings[web_result::HOLDS as usize]), ("statsapi.mlb.com", 1, 3));
}

#[test]
fn a_same_minute_disagreement_settles_invalid_and_nothing_is_forfeited() {
    // The page flickered: three witnesses saw "won", two saw "lost" within the minute.
    let mut h = H::new();
    let creator = h.user(1_000 * USDC);
    let claimant = h.user(0);
    let challenger = h.user(0);
    let ws = witnesses(&mut h, 4);
    let k = create(&mut h, &creator, spec(&refs(&ws), 3, NOW + 3_600, WebMode::FinalResult));
    h.set_time(NOW + 100);
    h.ok(&[claim(&k, &claimant, web_result::HOLDS, vec![(&ws[0], NOW + 95), (&ws[1], NOW + 96), (&ws[2], NOW + 97)])], &claimant, &[]);
    h.set_time(NOW + 170);
    // Readings from another minute don't count as the same moment.
    h.fails_with(&[challenge(&k, &challenger, web_result::DOES_NOT_HOLD, vec![(&ws[3], NOW + 160), (&ws[0], NOW + 165)])], &challenger, &[], "StatementTooOld");
    h.ok(&[challenge(&k, &challenger, web_result::DOES_NOT_HOLD, vec![(&ws[3], NOW + 120), (&ws[0], NOW + 121)])], &challenger, &[]);
    h.fails_with(&[challenge(&k, &challenger, web_result::DOES_NOT_HOLD, vec![(&ws[1], NOW + 122), (&ws[3], NOW + 123)])], &challenger, &[], "AlreadySettled");
    h.warp(CHALLENGE_SLOTS as u64);
    settle_web(&mut h, &k, &challenger, &challenger.pubkey());
    assert_eq!(h.market(&k.market).outcome, outcome::INVALID);
    assert_eq!(h.usdc_of(&challenger.pubkey()), USDC, "the bounty goes to the challenger who showed the doubt");
    assert_eq!(h.usdc_of(&claimant.pubkey()), 0, "the claimant loses nothing (it locked nothing)");
    let s = source(&h);
    assert_eq!((s.disagreements, s.proofs), (1, 0));
}

#[test]
fn thresholds_must_tolerate_a_declared_number_of_faults() {
    let mut h = H::new();
    let creator = h.user(1_000 * USDC);
    let ws = witnesses(&mut h, 5);
    let usdc = h.usdc;
    let attempt = |h: &mut H, n: usize, k: u8| {
        let s = spec(&ws.iter().take(n).collect::<Vec<_>>(), k, NOW + 600, WebMode::FinalResult);
        let (_, ixs) = ix::create_and_open(&creator.pubkey(), &s, &params(), &usdc, &predicant_sdk::TOKEN_PROGRAM);
        h.send(&ixs, &creator, &[]).is_ok()
    };
    // 2 of 3 would claim to tolerate a fault that 3 witnesses can't (n ≥ 3f + 1 fails).
    assert!(!attempt(&mut h, 3, 2));
    assert!(!attempt(&mut h, 5, 3));
    assert!(!attempt(&mut h, 5, 5), "at most four sightings per claim, so evidence fits one transaction");
    assert!(attempt(&mut h, 1, 1));
    assert!(attempt(&mut h, 3, 3));
    assert!(attempt(&mut h, 4, 3));
    assert!(attempt(&mut h, 5, 4));
}

#[test]
fn four_sightings_with_long_values_fit_in_one_transaction() {
    let mut h = H::new();
    let creator = h.user(1_000 * USDC);
    let payer = h.user(0);
    let ws = witnesses(&mut h, 5);
    let k = create(&mut h, &creator, spec(&refs(&ws), 4, NOW + 3_600, WebMode::FinalResult));
    let long = "x".repeat(64);
    let s: Vec<Sighting> = ws.iter().take(4).map(|w| sighting(w, NOW + 50, &long, web_result::HOLDS)).collect();
    let who: Vec<[u8; 20]> = ws.iter().take(4).map(|w| w.addr).collect();
    let ixs = vec![ix::compute_limit(1_000_000), ix::observe_web(&k, URL, 0, &payer.pubkey(), web_result::HOLDS, s, &who)];
    let msg = predicant_sdk::tx::message(&ixs, &payer.pubkey(), Default::default());
    let wire = predicant_sdk::tx::wire(&msg, &[[0u8; 64]]);
    assert!(wire.len() <= 1_232, "evidence transaction is {} bytes", wire.len());
}

#[test]
fn observe_after_keeps_early_readings_out() {
    let mut h = H::new();
    let creator = h.user(1_000 * USDC);
    let poster = h.user(0);
    let ws = witnesses(&mut h, 1);
    let game_end = NOW + 1_000;
    let k = create(&mut h, &creator, spec_with(&refs(&ws), 1, NOW + 3_600, WebMode::FinalResult, game_end));
    h.set_time(game_end + 100);
    h.fails_with(&[claim(&k, &poster, web_result::HOLDS, vec![(&ws[0], game_end - 10)])], &poster, &[], "StatementTooOld");
    h.ok(&[claim(&k, &poster, web_result::HOLDS, vec![(&ws[0], game_end + 90)])], &poster, &[]);
}

#[test]
fn witnesses_are_paid_once_for_any_timely_reading() {
    let mut h = H::new();
    let creator = h.user(1_000 * USDC);
    let relayer = h.user(0);
    let ws = witnesses(&mut h, 4);
    let close = NOW + 600;
    let k = create(&mut h, &creator, spec(&refs(&ws), 3, close, WebMode::FinalResult));
    let usdc = h.usdc;
    let pay = |w: &W, result: u8, s: Sighting| ix::pay_witness(&k, &relayer.pubkey(), w.addr, &w.operator.pubkey(), result, s, 0);
    let ata = |w: &W| ix::create_ata_idempotent(&relayer.pubkey(), &w.operator.pubkey(), &usdc, &predicant_sdk::TOKEN_PROGRAM);
    h.set_time(NOW + 100);
    // A failed fetch is still paid service; anyone can submit it; it pays the operator.
    let failed = { let st = WebStatement { http_status: 0, ..statement(NOW + 90, "", web_result::FETCH_FAILED, 0) };
                   Sighting { fetched_at: NOW + 90, http_status: 0, content_sha256: st.content_sha256, extracted: String::new(), signature: sign_statement(&ws[0].key, &st) } };
    h.ok(&[ata(&ws[0]), pay(&ws[0], web_result::FETCH_FAILED, failed.clone())], &relayer, &[]);
    assert_eq!(h.usdc_of(&ws[0].operator.pubkey()), WITNESS_FEE);
    // Once per witness per market.
    assert!(h.send(&[pay(&ws[0], web_result::HOLDS, yes(&ws[0], NOW + 95))], &relayer, &[]).is_err());
    // Someone else's signature, or a reading from before the market, doesn't pay.
    let outsider = W { key: SigningKey::from_slice(&[9u8; 32]).unwrap(), addr: ws[1].addr, operator: h.user(0) };
    h.fails_with(&[ata(&ws[1]), pay(&ws[1], web_result::HOLDS, yes(&outsider, NOW + 95))], &relayer, &[], "BadSignature");
    h.fails_with(&[ata(&ws[1]), pay(&ws[1], web_result::HOLDS, yes(&ws[1], NOW - 5))], &relayer, &[], "StatementTooOld");
    h.ok(&[ata(&ws[1]), pay(&ws[1], web_result::HOLDS, yes(&ws[1], NOW + 95))], &relayer, &[]);
    assert_eq!(h.market(&k.market).witness_budget, 2 * WITNESS_FEE);
    // Settle INVALID (no evidence); after the pay window the creator takes back what's left.
    h.set_time(close + GRACE as i64 + 1);
    h.ok(&[ix::create_ata_idempotent(&relayer.pubkey(), &relayer.pubkey(), &usdc, &predicant_sdk::TOKEN_PROGRAM), ix::settle(&k, &relayer.pubkey(), &relayer.pubkey())], &relayer, &[]);
    let before = h.usdc_of(&creator.pubkey());
    h.ok(&[ix::creator_withdraw(&k)], &creator, &[]);
    let early = h.usdc_of(&creator.pubkey()) - before;
    h.set_time(close + GRACE as i64 + 86_400 + 1);
    let before = h.usdc_of(&creator.pubkey());
    h.ok(&[ix::creator_withdraw(&k)], &creator, &[]);
    assert_eq!(h.usdc_of(&creator.pubkey()) - before, 2 * WITNESS_FEE, "unspent witness budget comes back after the pay window");
    assert!(early > 0);
}

#[test]
fn nobody_can_tie_up_a_witness_beyond_its_horizon() {
    let mut h = H::new();
    let creator = h.user(1_000 * USDC);
    let w = witness_with_horizon(&mut h, 1, 7 * 86_400);
    let usdc = h.usdc;
    let far = spec(&[&w], 1, NOW + 30 * 86_400, WebMode::FinalResult);
    let (_, ixs) = ix::create_and_open(&creator.pubkey(), &far, &params(), &usdc, &predicant_sdk::TOKEN_PROGRAM);
    h.fails_with(&ixs, &creator, &[], "WitnessHorizon");
    let near = spec(&[&w], 1, NOW + 3 * 86_400, WebMode::FinalResult);
    let (_, ixs) = ix::create_and_open(&creator.pubkey(), &near, &params(), &usdc, &predicant_sdk::TOKEN_PROGRAM);
    h.ok(&ixs, &creator, &[]);
    // The obligation covers close, grace and the challenge window.
    let until = witness_state(&h, &w).obligations_until;
    assert_eq!(until, NOW + 3 * 86_400 + GRACE as i64 + CHALLENGE_SLOTS as i64 + 3_600);
}

#[test]
fn before_deadline_no_waits_for_late_yes_and_silence_is_invalid() {
    let mut h = H::new();
    let creator = h.user(1_000 * USDC);
    let keeper = h.user(0);
    let ws = witnesses(&mut h, 1);
    let w1 = &ws[0];
    let close = NOW + 600;
    let a = create(&mut h, &creator, spec(&[w1], 1, close, WebMode::BeforeDeadline));
    h.fails_with(&[ix::settle(&a, &keeper.pubkey(), &keeper.pubkey())], &keeper, &[], "NothingToSettle");
    h.set_time(close + 60);
    h.fails_with(&[claim(&a, &keeper, web_result::DOES_NOT_HOLD, vec![(w1, close + 50)])], &keeper, &[], "NotClosed");
    h.fails_with(&[claim(&a, &keeper, web_result::HOLDS, vec![(w1, close + 10)])], &keeper, &[], "StatementTooOld");
    h.set_time(close + MAX_AGE as i64 + 10);
    h.fails_with(&[claim(&a, &keeper, web_result::HOLDS, vec![(w1, close - 10)])], &keeper, &[], "StatementTooOld");
    h.ok(&[claim(&a, &keeper, web_result::DOES_NOT_HOLD, vec![(w1, close + MAX_AGE as i64)])], &keeper, &[]);
    h.warp(CHALLENGE_SLOTS as u64);
    settle_web(&mut h, &a, &keeper, &keeper.pubkey());
    assert_eq!(h.market(&a.market).outcome, outcome::NO);

    h.set_time(NOW);
    let b = create(&mut h, &creator, spec(&[w1], 1, close + 10, WebMode::BeforeDeadline));
    h.set_time(close + 10 + GRACE as i64);
    h.fails_with(&[ix::settle(&b, &keeper.pubkey(), &keeper.pubkey())], &keeper, &[], "NothingToSettle");
    h.set_time(close + 11 + GRACE as i64);
    h.fails_with(&[claim(&b, &keeper, web_result::DOES_NOT_HOLD, vec![(w1, close + GRACE as i64)])], &keeper, &[], "StatementTooOld");
    let usdc = h.usdc;
    h.ok(&[ix::create_ata_idempotent(&keeper.pubkey(), &keeper.pubkey(), &usdc, &predicant_sdk::TOKEN_PROGRAM), ix::settle(&b, &keeper.pubkey(), &keeper.pubkey())], &keeper, &[]);
    assert_eq!(h.market(&b.market).outcome, outcome::INVALID);
}

#[test]
fn an_unbonding_witness_still_serves_the_markets_it_joined() {
    let mut h = H::new();
    let creator = h.user(1_000 * USDC);
    let poster = h.user(0);
    let ws = witnesses(&mut h, 3);
    let close = NOW + 3_600;
    let k = create(&mut h, &creator, spec(&refs(&ws), 3, close, WebMode::FinalResult));
    let op = ws[0].operator.insecure_clone();
    h.ok(&[ix::request_unbond(&op.pubkey(), &ws[0].addr)], &op, &[]);
    let usdc = h.usdc;
    let (_, ixs) = ix::create_and_open(&creator.pubkey(), &spec(&refs(&ws), 3, close + 1, WebMode::FinalResult), &params(), &usdc, &predicant_sdk::TOKEN_PROGRAM);
    h.fails_with(&ixs, &creator, &[], "WitnessInactive");
    h.set_time(NOW + 100);
    h.ok(&[claim(&k, &poster, web_result::HOLDS, vec![(&ws[0], NOW + 90), (&ws[1], NOW + 91), (&ws[2], NOW + 92)])], &poster, &[]);
    h.warp(3_024_000);
    h.fails_with(&[ix::withdraw_stake(&op.pubkey(), &ws[0].addr)], &op, &[], "StakeLocked");
    h.set_time(witness_state(&h, &ws[0]).obligations_until + 1);
    h.ok(&[ix::withdraw_stake(&op.pubkey(), &ws[0].addr)], &op, &[]);
}

fn retraction(k: &MarketKeys, by: &Keypair, readings: Vec<(&W, i64)>) -> anchor_lang::solana_program::instruction::Instruction {
    let s = readings.iter().map(|(w, t)| no(w, *t)).collect();
    let who: Vec<[u8; 20]> = readings.iter().map(|(w, _)| w.addr).collect();
    ix::report_retraction(&by.pubkey(), &k.market, URL, 0, s, &who)
}

#[test]
fn retractions_need_a_yes_settled_market_and_f_plus_one_of_its_witnesses() {
    let mut h = H::new();
    let creator = h.user(1_000 * USDC);
    let poster = h.user(0);
    let reporter = h.user(0);
    let ws = witnesses(&mut h, 4);
    let k = create(&mut h, &creator, spec(&refs(&ws), 3, NOW + 3_600, WebMode::FinalResult));
    h.set_time(NOW + 100);
    h.ok(&[claim(&k, &poster, web_result::HOLDS, vec![(&ws[0], NOW + 90), (&ws[1], NOW + 91), (&ws[2], NOW + 92)])], &poster, &[]);
    h.set_time(NOW + 600);
    h.fails_with(&[retraction(&k, &reporter, vec![(&ws[0], NOW + 500), (&ws[3], NOW + 501)])], &reporter, &[], "NotSettled");
    h.warp(CHALLENGE_SLOTS as u64);
    settle_web(&mut h, &k, &poster, &poster.pubkey());
    // One witness isn't enough (f + 1 = 2), nor a reading from before the evidence was posted.
    h.fails_with(&[retraction(&k, &reporter, vec![(&ws[0], NOW + 500)])], &reporter, &[], "NotEnoughWitnesses");
    h.fails_with(&[retraction(&k, &reporter, vec![(&ws[0], NOW + 99), (&ws[3], NOW + 500)])], &reporter, &[], "StatementTooOld");
    h.ok(&[retraction(&k, &reporter, vec![(&ws[0], NOW + 500), (&ws[3], NOW + 501)])], &reporter, &[]);
    assert_eq!(source(&h).retractions, 1);
    // Counted once per market and source.
    h.warp(1);
    assert!(h.send(&[retraction(&k, &reporter, vec![(&ws[1], NOW + 502), (&ws[2], NOW + 503)])], &reporter, &[]).is_err());
    assert_eq!(source(&h).retractions, 1);
}

#[test]
fn a_panel_with_no_fault_tolerance_moves_no_source_record() {
    let mut h = H::new();
    let creator = h.user(1_000 * USDC);
    let poster = h.user(0);
    let reporter = h.user(0);
    let ws = witnesses(&mut h, 1);
    let k = create(&mut h, &creator, spec(&[&ws[0]], 1, NOW + 3_600, WebMode::FinalResult));
    h.set_time(NOW + 100);
    h.ok(&[claim(&k, &poster, web_result::HOLDS, vec![(&ws[0], NOW + 90)])], &poster, &[]);
    let before = source(&h);
    assert_eq!((before.proofs, before.sightings[web_result::HOLDS as usize]), (0, 0), "a 1-of-1 market doesn't count");
    h.warp(CHALLENGE_SLOTS as u64);
    h.set_time(NOW + 600);
    settle_web(&mut h, &k, &poster, &poster.pubkey());
    h.fails_with(&[retraction(&k, &reporter, vec![(&ws[0], NOW + 500)])], &reporter, &[], "NotEnoughWitnesses");
}

#[test]
fn contradictory_signatures_cost_the_witness_its_stake() {
    let mut h = H::new();
    let creator = h.user(1_000 * USDC);
    let reporter = h.user(0);
    let ws = witnesses(&mut h, 2);
    let a = statement(NOW, WON, web_result::HOLDS, 5);
    let b = statement(NOW, LOST, web_result::DOES_NOT_HOLD, 5);
    h.fails_with(&[ix::slash_witness(&reporter.pubkey(), &ws[0].addr, a.clone(), sign_statement(&ws[0].key, &a), a.clone(), sign_statement(&ws[0].key, &a))], &reporter, &[], "NoEquivocation");
    h.fails_with(&[ix::slash_witness(&reporter.pubkey(), &ws[0].addr, a.clone(), sign_statement(&ws[0].key, &a), b.clone(), sign_statement(&ws[1].key, &b))], &reporter, &[], "BadSignature");
    let before = h.svm.get_balance(&reporter.pubkey()).unwrap();
    h.ok(&[ix::slash_witness(&reporter.pubkey(), &ws[0].addr, a.clone(), sign_statement(&ws[0].key, &a), b.clone(), sign_statement(&ws[0].key, &b))], &reporter, &[]);
    assert!(h.svm.get_balance(&reporter.pubkey()).unwrap() > before + 240_000_000, "reporter gets half; the rest is burned");
    assert!(witness_state(&h, &ws[0]).slashed);
    let usdc = h.usdc;
    let (_, ixs) = ix::create_and_open(&creator.pubkey(), &spec(&[&ws[0]], 1, NOW + 600, WebMode::FinalResult), &params(), &usdc, &predicant_sdk::TOKEN_PROGRAM);
    h.fails_with(&ixs, &creator, &[], "WitnessInactive");
}

#[test]
fn market_rules_are_validated() {
    let mut h = H::new();
    let creator = h.user(1_000 * USDC);
    let ws = witnesses(&mut h, 4);
    let all = refs(&ws);
    let usdc = h.usdc;
    let try_spec = |h: &mut H, s: EventSpec, p: MarketParams| {
        let (_, ixs) = ix::create_and_open(&creator.pubkey(), &s, &p, &usdc, &predicant_sdk::TOKEN_PROGRAM);
        h.fails_with(&ixs, &creator, &[], "BadRule");
    };
    let edit = |f: &dyn Fn(&mut Rule)| {
        let mut s = spec(&all, 3, NOW + 600, WebMode::FinalResult);
        f(&mut s.rule);
        s
    };
    try_spec(&mut h, spec(&all, 3, NOW + 600, WebMode::FinalResult), MarketParams { challenge_slots: 10, ..params() });
    try_spec(&mut h, edit(&|r| if let Rule::WebProof { grace_secs, .. } = r { *grace_secs = 10 }), params());
    try_spec(&mut h, edit(&|r| if let Rule::WebProof { sources, .. } = r { if let WebCheck::Json { guard, .. } = &mut sources[0].check { *guard = None } }), params());
    try_spec(&mut h, edit(&|r| if let Rule::WebProof { sources, .. } = r {
        sources[0].check = WebCheck::TextContains { text: "Nationals win".into(), marker: " ".into(), visible: true, case_insensitive: false };
    }), params());
    try_spec(&mut h, edit(&|r| if let Rule::WebProof { sources, .. } = r {
        if let WebCheck::Json { select, .. } = &mut sources[0].check {
            *select = JsonSelect::Find { array: "/dates/0/games".into(), key: "gamePk".into(), key_value: "776496".into(), field: "/status".into() };
        }
    }), params());
    try_spec(&mut h, edit(&|r| if let Rule::WebProof { sources, .. } = r {
        if let WebCheck::Json { select, .. } = &mut sources[0].check {
            *select = JsonSelect::Pointer { pointer: format!("/{}", "a".repeat(100)) };
        }
    }), params());
    try_spec(&mut h, edit(&|r| if let Rule::WebProof { sources, .. } = r { sources[0].url = "https://user@statsapi.mlb.com/api".into() }), params());
    try_spec(&mut h, edit(&|r| if let Rule::WebProof { observe_after, .. } = r { *observe_after = NOW + 100 * 86_400 }), params());
    try_spec(&mut h, spec(&all, 3, NOW + 600, WebMode::FinalResult), MarketParams { clear_reward: 2, clear_reserve: 1, ..params() });
    let (_, ixs) = ix::create_and_open(&creator.pubkey(), &spec(&all, 3, NOW + 600, WebMode::FinalResult), &MarketParams { fee_bps: 701, ..params() }, &usdc, &predicant_sdk::TOKEN_PROGRAM);
    h.fails_with(&ixs, &creator, &[], "FeeTooHigh");
    // Every order pays at least 0.01 to be placed (a batch can't be stuffed for free).
    let (_, ixs) = ix::create_and_open(&creator.pubkey(), &spec(&all, 3, NOW + 600, WebMode::FinalResult), &MarketParams { order_fee: USDC / 100 - 1, ..params() }, &usdc, &predicant_sdk::TOKEN_PROGRAM);
    h.fails_with(&ixs, &creator, &[], "OrderFeeTooLow");
    // A final-result market needs observe_after set, after it opens (it stops trading then).
    try_spec(&mut h, edit(&|r| if let Rule::WebProof { observe_after, .. } = r { *observe_after = 0 }), params());
    // At creation it leaves no trading time at all.
    let (_, ixs) = ix::create_and_open(&creator.pubkey(), &edit(&|r| if let Rule::WebProof { observe_after, .. } = r { *observe_after = NOW }), &params(), &usdc, &predicant_sdk::TOKEN_PROGRAM);
    h.fails_with(&ixs, &creator, &[], "BadCloseTime");
    // Before-deadline: a NO claim needs at least five minutes after the last
    // reading that could still show YES.
    let bd = |grace: u32| {
        let mut s = spec(&all, 3, NOW + 600, WebMode::BeforeDeadline);
        if let Rule::WebProof { grace_secs, .. } = &mut s.rule {
            *grace_secs = grace;
        }
        s
    };
    try_spec(&mut h, bd(MAX_AGE + 299), params());
    let (_, ixs) = ix::create_and_open(&creator.pubkey(), &bd(MAX_AGE + 300), &params(), &usdc, &predicant_sdk::TOKEN_PROGRAM);
    h.ok(&ixs, &creator, &[]);
    // Trading must last at least a minute.
    let (_, ixs) = ix::create_and_open(&creator.pubkey(), &spec(&all, 3, NOW + 70, WebMode::BeforeDeadline), &params(), &usdc, &predicant_sdk::TOKEN_PROGRAM);
    h.fails_with(&ixs, &creator, &[], "BadCloseTime");
}

#[test]
fn a_claim_carries_exactly_k_readings() {
    // Extra readings would let a poster pick which ones set the refund cutoff.
    let mut h = H::new();
    let creator = h.user(1_000 * USDC);
    let poster = h.user(0);
    let ws = witnesses(&mut h, 4);
    let k = create(&mut h, &creator, spec(&refs(&ws), 3, NOW + 3_600, WebMode::FinalResult));
    h.set_time(NOW + 100);
    let four = vec![(&ws[0], NOW + 90), (&ws[1], NOW + 91), (&ws[2], NOW + 92), (&ws[3], NOW + 93)];
    h.fails_with(&[claim(&k, &poster, web_result::HOLDS, four)], &poster, &[], "NotEnoughWitnesses");
    h.fails_with(&[claim(&k, &poster, web_result::HOLDS, vec![(&ws[0], NOW + 90), (&ws[1], NOW + 91)])], &poster, &[], "NotEnoughWitnesses");
    h.ok(&[claim(&k, &poster, web_result::HOLDS, vec![(&ws[0], NOW + 90), (&ws[1], NOW + 91), (&ws[2], NOW + 92)])], &poster, &[]);
}

#[test]
fn one_backdated_reading_does_not_move_the_refund_cutoff() {
    // n = 4, k = 3, f = 1: the cutoff is the second-earliest fetch, so one
    // faulty witness dating its reading early can't refund honest orders.
    let mut h = H::new();
    let creator = h.user(1_000 * USDC);
    let trader = h.user(100 * USDC);
    let keeper = h.user(0);
    let ws = witnesses(&mut h, 4);
    let k = create(&mut h, &creator, spec(&refs(&ws), 3, NOW + 3_600, WebMode::BeforeDeadline));
    h.set_time(NOW + 205);
    h.ok(&[ix::place_order(&k, &trader.pubkey(), 0, predicant_sdk::side::YES, true, 10 * USDC, 10 * USDC)], &trader, &[]);
    h.warp(10);
    h.set_time(NOW + 230);
    h.ok(&[claim(&k, &keeper, web_result::HOLDS, vec![(&ws[0], NOW + 200), (&ws[1], NOW + 225), (&ws[2], NOW + 226)])], &keeper, &[]);
    assert_eq!(h.market(&k.market).obs_first_fetched, NOW + 225);
    h.set_time(NOW + 205 + LIVE_POST_SECS + 1);
    let usdc = h.usdc;
    h.ok(&[ix::create_ata_idempotent(&keeper.pubkey(), &keeper.pubkey(), &usdc, &predicant_sdk::TOKEN_PROGRAM), ix::clear_batch(&k, &keeper.pubkey(), 0)], &keeper, &[]);
    assert_eq!(h.batch(&k.market, 0).orders[0].state, predicant_sdk::order_state::FILLED, "placed before the supported fetch time");
}

#[test]
fn tokens_sent_straight_to_the_vault_do_not_fill_its_cap() {
    let mut h = H::new();
    let creator = h.user(1_000 * USDC);
    let trader = h.user(100 * USDC);
    let ws = witnesses(&mut h, 1);
    let s = spec(&[&ws[0]], 1, NOW + 3_600, WebMode::FinalResult);
    let usdc = h.usdc;
    let p = MarketParams { max_vault: 200 * USDC, ..params() };
    let (m, ixs) = ix::create_and_open(&creator.pubkey(), &s, &p, &usdc, &predicant_sdk::TOKEN_PROGRAM);
    h.ok(&ixs, &creator, &[]);
    let k = MarketKeys::from_market(m, &h.market(&m));
    // Someone sends the vault enough to reach the cap.
    let auth = h.mint_authority.insecure_clone();
    h.ok(&[common::spl_mint_to(&usdc, &predicant_sdk::pda::vault(&m), &auth.pubkey(), 200 * USDC)], &auth, &[]);
    h.ok(&[ix::place_order(&k, &trader.pubkey(), 0, predicant_sdk::side::YES, true, 10 * USDC, 10 * USDC)], &trader, &[]);
}

#[test]
fn registration_needs_the_key_and_stake_unbonds_slowly() {
    let mut h = H::new();
    let thief = h.user(0);
    let key = SigningKey::from_slice(&[4u8; 32]).unwrap();
    let addr = address_of(key.verifying_key());
    let owner = h.user(0);
    let proof = registration_proof(&key, &owner.pubkey());
    h.fails_with(&[ix::register_witness(&thief.pubkey(), addr, proof, "Stolen", "https://x.example", 500_000_000, 0)], &thief, &[], "BadSignature");
    h.ok(&[ix::register_witness(&owner.pubkey(), addr, proof, "Mine", "https://x.example", 500_000_000, 0)], &owner, &[]);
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
    let p = MarketParams { max_vault: 250 * USDC, witness_fee: 0, ..params() };
    let usdc = h.usdc;
    let (_, ixs) = ix::create_and_open(&creator.pubkey(), &spec, &p, &usdc, &predicant_sdk::TOKEN_PROGRAM);
    h.fails_with(&ixs, &creator, &[], "QuestionsRetired");
}

#[test]
fn an_order_in_the_same_transaction_as_the_evidence_is_refunded() {
    // The snipe: see the condition hold, then in one transaction buy the
    // winner and post the evidence that stops everyone else trading. (A
    // final-result market can't be sniped this way: it stops trading before
    // the first reading that counts.)
    let mut h = H::new();
    let creator = h.user(1_000 * USDC);
    let sniper = h.user(100 * USDC);
    let keeper = h.user(0);
    let ws = witnesses(&mut h, 1);
    let k = create(&mut h, &creator, spec(&[&ws[0]], 1, NOW + 3_600, WebMode::BeforeDeadline));
    h.set_time(NOW + 100);
    let buy = ix::place_order(&k, &sniper.pubkey(), 0, predicant_sdk::side::YES, true, 50 * USDC, 50 * USDC);
    h.ok(&[buy, claim(&k, &sniper, web_result::HOLDS, vec![(&ws[0], NOW + 95)])], &sniper, &[]);
    h.warp(6);
    let usdc = h.usdc;
    h.ok(&[ix::create_ata_idempotent(&keeper.pubkey(), &keeper.pubkey(), &usdc, &predicant_sdk::TOKEN_PROGRAM), ix::clear_batch(&k, &keeper.pubkey(), 0)], &keeper, &[]);
    let b = h.batch(&k.market, 0);
    assert_eq!(b.orders[0].state, predicant_sdk::order_state::EXCLUDED, "the batch was still open when the result arrived");
}

#[test]
fn orders_placed_after_the_evidence_was_fetched_are_refunded() {
    // The condition is visible on the source at T; a trader buys at T + 5,
    // its batch closes, and only then is evidence fetched at T posted.
    let mut h = H::new();
    let creator = h.user(1_000 * USDC);
    let trader = h.user(100 * USDC);
    let keeper = h.user(0);
    let ws = witnesses(&mut h, 1);
    let k = create(&mut h, &creator, spec(&[&ws[0]], 1, NOW + 3_600, WebMode::BeforeDeadline));
    h.set_time(NOW + 105);
    h.ok(&[ix::place_order(&k, &trader.pubkey(), 0, predicant_sdk::side::YES, true, 50 * USDC, 50 * USDC)], &trader, &[]);
    h.warp(10);
    h.set_time(NOW + 130);
    h.ok(&[claim(&k, &keeper, web_result::HOLDS, vec![(&ws[0], NOW + 100)])], &keeper, &[]);
    let usdc = h.usdc;
    h.ok(&[ix::create_ata_idempotent(&keeper.pubkey(), &keeper.pubkey(), &usdc, &predicant_sdk::TOKEN_PROGRAM), ix::clear_batch(&k, &keeper.pubkey(), 0)], &keeper, &[]);
    assert_eq!(h.batch(&k.market, 0).orders[0].state, predicant_sdk::order_state::EXCLUDED);
}

#[test]
fn challenges_only_count_readings_the_rule_would_accept() {
    let mut h = H::new();
    let creator = h.user(1_000 * USDC);
    let claimant = h.user(0);
    let challenger = h.user(0);
    let ws = witnesses(&mut h, 4);
    let game_end = NOW + 1_000;
    let k = create(&mut h, &creator, spec_with(&refs(&ws), 3, NOW + 3_600, WebMode::FinalResult, game_end));
    h.set_time(game_end + 20);
    h.ok(&[claim(&k, &claimant, web_result::HOLDS, vec![(&ws[0], game_end + 5), (&ws[1], game_end + 6), (&ws[2], game_end + 7)])], &claimant, &[]);
    // Readings from before observe_after never count, not even against a claim.
    h.fails_with(&[challenge(&k, &challenger, web_result::DOES_NOT_HOLD, vec![(&ws[3], game_end - 30), (&ws[0], game_end - 29)])], &challenger, &[], "StatementTooOld");
    // Nor do readings dated in the future.
    h.fails_with(&[challenge(&k, &challenger, web_result::DOES_NOT_HOLD, vec![(&ws[3], game_end + 60), (&ws[0], game_end + 61)])], &challenger, &[], "StatementTooOld");
    h.ok(&[challenge(&k, &challenger, web_result::DOES_NOT_HOLD, vec![(&ws[3], game_end + 8), (&ws[0], game_end + 9)])], &challenger, &[]);
}

#[test]
fn a_before_deadline_yes_cant_be_voided_by_readings_after_close() {
    let mut h = H::new();
    let creator = h.user(1_000 * USDC);
    let claimant = h.user(0);
    let challenger = h.user(0);
    let ws = witnesses(&mut h, 4);
    let close = NOW + 600;
    // observe_after at or past close would make YES impossible.
    let bad = spec_with(&refs(&ws), 3, close, WebMode::BeforeDeadline, close);
    let usdc = h.usdc;
    let (_, ixs) = ix::create_and_open(&creator.pubkey(), &bad, &params(), &usdc, &predicant_sdk::TOKEN_PROGRAM);
    h.fails_with(&ixs, &creator, &[], "BadRule");
    let k = create(&mut h, &creator, spec(&refs(&ws), 3, close, WebMode::BeforeDeadline));
    h.set_time(close + 5);
    h.ok(&[claim(&k, &claimant, web_result::HOLDS, vec![(&ws[0], close - 25), (&ws[1], close - 24), (&ws[2], close - 23)])], &claimant, &[]);
    // The question was whether it held at some point before the deadline: a
    // page that later stops showing it (or a source that lags) contradicts
    // nothing, before or after close. The claim settles at once.
    h.fails_with(&[challenge(&k, &challenger, web_result::DOES_NOT_HOLD, vec![(&ws[3], close + 5), (&ws[0], close + 6)])], &challenger, &[], "NotChallengeable");
    h.fails_with(&[challenge(&k, &challenger, web_result::DOES_NOT_HOLD, vec![(&ws[3], close - 20), (&ws[0], close - 19)])], &challenger, &[], "NotChallengeable");
    settle_web(&mut h, &k, &claimant, &claimant.pubkey());
    assert_eq!(h.market(&k.market).outcome, outcome::YES);
}

#[test]
fn a_before_deadline_no_is_challenged_by_a_pre_close_holds_reading() {
    let mut h = H::new();
    let creator = h.user(1_000 * USDC);
    let claimant = h.user(0);
    let challenger = h.user(0);
    let ws = witnesses(&mut h, 4);
    let close = NOW + 600;
    let k = create(&mut h, &creator, spec(&refs(&ws), 3, close, WebMode::BeforeDeadline));
    let grace = close + 400;
    h.set_time(grace);
    h.ok(&[claim(&k, &claimant, web_result::DOES_NOT_HOLD, vec![(&ws[0], grace - 30), (&ws[1], grace - 29), (&ws[2], grace - 28)])], &claimant, &[]);
    // A HOLDS reading after close proves nothing about the deadline...
    h.fails_with(&[challenge(&k, &challenger, web_result::HOLDS, vec![(&ws[3], close + 5), (&ws[0], close + 6)])], &challenger, &[], "StatementTooOld");
    // ...but f + 1 witnesses who saw it hold before close do.
    h.ok(&[challenge(&k, &challenger, web_result::HOLDS, vec![(&ws[3], close - 60), (&ws[0], close - 59)])], &challenger, &[]);
}

#[test]
fn a_final_result_market_stops_trading_before_its_first_reading_counts() {
    let mut h = H::new();
    let creator = h.user(1_000 * USDC);
    let trader = h.user(100 * USDC);
    let ws = witnesses(&mut h, 1);
    let k = create(&mut h, &creator, spec(&[&ws[0]], 1, NOW + 3_600, WebMode::FinalResult));
    let end = h.market(&k.market).trading_end();
    assert_eq!(end, RESULT_FROM - predicant::state::PRE_CLOSE_HALT_SECS - predicant::state::batch_secs_bound(params().batch_slots));
    h.set_time(end - 1);
    h.ok(&[ix::place_order(&k, &trader.pubkey(), 0, predicant_sdk::side::YES, true, USDC, USDC)], &trader, &[]);
    h.set_time(end);
    h.warp(1);
    h.fails_with(&[ix::place_order(&k, &trader.pubkey(), 0, predicant_sdk::side::YES, true, USDC, USDC)], &trader, &[], "TradingClosed");
}

#[test]
fn a_before_deadline_market_records_no_retractions() {
    let mut h = H::new();
    let creator = h.user(1_000 * USDC);
    let poster = h.user(0);
    let reporter = h.user(0);
    let ws = witnesses(&mut h, 4);
    let close = NOW + 600;
    let k = create(&mut h, &creator, spec(&refs(&ws), 3, close, WebMode::BeforeDeadline));
    h.set_time(close + 5);
    h.ok(&[claim(&k, &poster, web_result::HOLDS, vec![(&ws[0], close - 25), (&ws[1], close - 24), (&ws[2], close - 23)])], &poster, &[]);
    settle_web(&mut h, &k, &poster, &poster.pubkey());
    assert_eq!(h.market(&k.market).outcome, outcome::YES);
    h.set_time(close + 600);
    h.fails_with(&[retraction(&k, &reporter, vec![(&ws[0], close + 500), (&ws[3], close + 501)])], &reporter, &[], "WrongRule");
}

// ---------------------------------------------------------------- several sources

const URL2: &str = "https://scores.example.net/api/game/776496";

fn two_sources(ws: &[&W], threshold: u8, close: i64, needed: u8) -> EventSpec {
    let mut s = spec(ws, threshold, close, WebMode::FinalResult);
    if let Rule::WebProof { sources, sources_needed, .. } = &mut s.rule {
        sources.push(predicant_sdk::SourceSpec { url: URL2.into(), check: check() });
        *sources_needed = needed;
    }
    s
}

/// A witness's signed reading of the second source.
fn sighting2(w: &W, fetched_at: i64, extracted: &str, result: u8) -> Sighting {
    let st = WebStatement { version: 2, url: URL2.into(), check: check(), fetched_at, http_status: 200, content_sha256: [fetched_at as u8; 32], extracted: extracted.into(), result };
    Sighting { fetched_at, http_status: 200, content_sha256: st.content_sha256, extracted: extracted.into(), signature: sign_statement(&w.key, &st) }
}

fn post2(k: &MarketKeys, by: &Keypair, result: u8, readings: Vec<(&W, i64)>, contradict: bool) -> anchor_lang::solana_program::instruction::Instruction {
    let text = if result == web_result::HOLDS { WON } else { LOST };
    let s = readings.iter().map(|(w, t)| sighting2(w, *t, text, result)).collect();
    let who: Vec<[u8; 20]> = readings.iter().map(|(w, _)| w.addr).collect();
    if contradict { ix::contradict_web(k, URL2, 1, &by.pubkey(), s, &who) } else { ix::observe_web(k, URL2, 1, &by.pubkey(), result, s, &who) }
}

#[test]
fn with_any_one_of_two_sources_the_second_stands_in_and_a_disagreeing_one_voids() {
    let mut h = H::new();
    let creator = h.user(1_000 * USDC);
    let poster = h.user(0);
    let ws = witnesses(&mut h, 4);
    // The first source is down: the second settles it.
    let a = create(&mut h, &creator, two_sources(&refs(&ws), 3, NOW + 3_600, 1));
    h.set_time(NOW + 100);
    h.ok(&[post2(&a, &poster, web_result::HOLDS, vec![(&ws[0], NOW + 90), (&ws[1], NOW + 91), (&ws[2], NOW + 92)], false)], &poster, &[]);
    assert!(record(&h, &a).complete);
    h.warp(CHALLENGE_SLOTS as u64);
    settle_web(&mut h, &a, &poster, &poster.pubkey());
    assert_eq!(h.market(&a.market).outcome, outcome::YES);
    // A claim on the first source, contradicted by f + 1 readings of the second.
    h.set_time(NOW);
    let b = create(&mut h, &creator, two_sources(&refs(&ws), 3, NOW + 3_601, 1));
    h.set_time(NOW + 100);
    h.ok(&[claim(&b, &poster, web_result::HOLDS, vec![(&ws[0], NOW + 90), (&ws[1], NOW + 91), (&ws[2], NOW + 92)])], &poster, &[]);
    let challenger = h.user(0);
    h.ok(&[post2(&b, &challenger, web_result::DOES_NOT_HOLD, vec![(&ws[3], NOW + 93), (&ws[0], NOW + 94)], true)], &challenger, &[]);
    let r = record(&h, &b);
    assert!(r.challenged);
    assert_eq!(r.challenge_source, 1);
    h.warp(CHALLENGE_SLOTS as u64);
    settle_web(&mut h, &b, &challenger, &challenger.pubkey());
    assert_eq!(h.market(&b.market).outcome, outcome::INVALID);
}

#[test]
fn when_every_source_must_agree_one_alone_settles_nothing() {
    let mut h = H::new();
    let creator = h.user(1_000 * USDC);
    let poster = h.user(0);
    let keeper = h.user(0);
    let ws = witnesses(&mut h, 4);
    let close = NOW + 3_600;
    let k = create(&mut h, &creator, two_sources(&refs(&ws), 3, close, 2));
    h.set_time(NOW + 100);
    h.ok(&[claim(&k, &poster, web_result::HOLDS, vec![(&ws[0], NOW + 90), (&ws[1], NOW + 91), (&ws[2], NOW + 92)])], &poster, &[]);
    assert!(!record(&h, &k).complete);
    // The second source has to show the same claim; it can't be posted twice.
    h.fails_with(&[post2(&k, &poster, web_result::DOES_NOT_HOLD, vec![(&ws[0], NOW + 95), (&ws[1], NOW + 96), (&ws[2], NOW + 97)], false)], &poster, &[], "StatementMismatch");
    h.fails_with(&[claim(&k, &poster, web_result::HOLDS, vec![(&ws[0], NOW + 93), (&ws[1], NOW + 94), (&ws[2], NOW + 95)])], &poster, &[], "StatementMismatch");
    // Not settled while it waits for the second source.
    h.warp(CHALLENGE_SLOTS as u64 * 2);
    h.fails_with(&[ix::settle_web(&k, &keeper.pubkey(), &keeper.pubkey())], &keeper, &[], "NothingToSettle");
    h.ok(&[post2(&k, &poster, web_result::HOLDS, vec![(&ws[1], NOW + 98), (&ws[2], NOW + 99), (&ws[3], NOW + 100)], false)], &poster, &[]);
    assert!(record(&h, &k).complete);
    h.warp(CHALLENGE_SLOTS as u64);
    settle_web(&mut h, &k, &poster, &poster.pubkey());
    assert_eq!(h.market(&k.market).outcome, outcome::YES);

    // Only one source ever shows it: INVALID after the evidence deadline.
    h.set_time(NOW);
    let j = create(&mut h, &creator, two_sources(&refs(&ws), 3, close + 1, 2));
    h.set_time(NOW + 100);
    h.ok(&[claim(&j, &poster, web_result::HOLDS, vec![(&ws[0], NOW + 90), (&ws[1], NOW + 91), (&ws[2], NOW + 92)])], &poster, &[]);
    h.set_time(close + 2 + GRACE as i64);
    settle_web(&mut h, &j, &keeper, &keeper.pubkey());
    assert_eq!(h.market(&j.market).outcome, outcome::INVALID);
}

// ------------------------------------------------------------ the stake cap

/// The harness's SOL/USD price, less its confidence, as open_market values it.
fn harness_sol_floor() -> u64 {
    (SOL_USD_E8 - SOL_USD_E8 / 2_000) as u64
}

fn params_capped(max_vault: u64) -> MarketParams {
    MarketParams { max_vault, ..params() }
}

#[test]
fn a_web_market_holds_at_most_twenty_times_its_cheapest_quorums_stake() {
    let mut h = H::new();
    // 0.2, 0.5, 1 and 3 SOL; three must sign, so the cheapest quorum is the three lowest.
    let ws = [witness_staked(&mut h, 1, 200_000_000), witness_staked(&mut h, 2, 500_000_000), witness_staked(&mut h, 3, SOL), witness_staked(&mut h, 4, 3 * SOL)];
    let creator = h.user(1_000 * USDC);
    let usdc = h.usdc;
    let open = |h: &mut H, seed: i64, max_vault: u64| {
        let s = spec(&refs(&ws), 3, NOW + 3_600 + seed, WebMode::BeforeDeadline);
        let (m, ixs) = ix::create_and_open(&creator.pubkey(), &s, &params_capped(max_vault), &usdc, &predicant_sdk::TOKEN_PROGRAM);
        h.ok(&ixs, &creator, &[]);
        h.market(&m)
    };
    let quorum = 1_700_000_000;
    let cap = predicant::stake_cap::cap(quorum, harness_sol_floor(), 6);
    // 20 × 1.7 SOL × $149.925 = $5,097.45.
    assert_eq!(cap, 5_097_450_000);
    // No vault cap of its own: the stake cap becomes it.
    let m = open(&mut h, 0, 0);
    assert_eq!((m.quorum_stake, m.stake_cap, m.max_vault), (quorum, cap, cap));
    // One above the stake cap is clamped to it.
    let m = open(&mut h, 1, 1_000_000 * USDC);
    assert_eq!(m.max_vault, cap);
    // One below it is kept.
    let m = open(&mut h, 2, 200 * USDC);
    assert_eq!((m.stake_cap, m.max_vault), (cap, 200 * USDC));
}

#[test]
fn a_web_market_at_its_stake_cap_takes_no_more_buys() {
    let mut h = H::new();
    // One witness at the minimum stake: 20 × 0.1 SOL × $149.925 = $299.85.
    let w = witness_staked(&mut h, 1, 100_000_000);
    let creator = h.user(1_000 * USDC);
    let alice = h.user(1_000 * USDC);
    let k = create(&mut h, &creator, spec(&[&w], 1, NOW + 3_600, WebMode::BeforeDeadline));
    let m = h.market(&k.market);
    assert_eq!(m.max_vault, 299_850_000);
    // Room left: the cap less the subsidy already in the vault.
    let room = m.max_vault - m.vault_tracked;
    h.fails_with(&[ix::place_order(&k, &alice.pubkey(), 0, predicant_sdk::side::YES, true, 300 * USDC, room + 1)], &alice, &[], "SecurityBudgetFull");
    h.ok(&[ix::place_order(&k, &alice.pubkey(), 0, predicant_sdk::side::YES, true, 300 * USDC, room)], &alice, &[]);
    h.fails_with(&[ix::place_order(&k, &alice.pubkey(), 0, predicant_sdk::side::NO, true, USDC, 1)], &alice, &[], "SecurityBudgetFull");
}

#[test]
fn only_witnesses_that_can_attest_count_toward_the_quorum() {
    let mut h = H::new();
    let ws = [witness_staked(&mut h, 1, 200_000_000), witness_staked(&mut h, 2, 500_000_000), witness_staked(&mut h, 3, SOL), witness_staked(&mut h, 4, 3 * SOL)];
    let creator = h.user(1_000 * USDC);
    let usdc = h.usdc;
    let s = spec(&refs(&ws), 3, NOW + 3_600, WebMode::BeforeDeadline);
    let (m, ixs) = ix::create_and_open(&creator.pubkey(), &s, &params(), &usdc, &predicant_sdk::TOKEN_PROGRAM);
    h.ok(&ixs[..1], &creator, &[]);
    // The lowest-staked witness is slashed after creation: the quorum is the other three.
    mark_slashed(&mut h, &ws[0]);
    h.ok(&ixs[1..], &creator, &[]);
    assert_eq!(h.market(&m).quorum_stake, 500_000_000 + SOL + 3 * SOL);

    // Two of four slashed: three signatures can never be found, so it doesn't open.
    let s = spec(&refs(&ws[1..]), 3, NOW + 3_601, WebMode::BeforeDeadline);
    let (_, ixs) = ix::create_and_open(&creator.pubkey(), &s, &params(), &usdc, &predicant_sdk::TOKEN_PROGRAM);
    h.ok(&ixs[..1], &creator, &[]);
    mark_slashed(&mut h, &ws[1]);
    h.fails_with(&ixs[1..], &creator, &[], "StakeQuorumMissing");
}

#[test]
fn opening_a_web_market_needs_a_fresh_sol_price_and_its_witnesses() {
    let mut h = H::new();
    let w = witness_staked(&mut h, 1, 100_000_000);
    let creator = h.user(1_000 * USDC);
    let usdc = h.usdc;
    let s = spec(&[&w], 1, NOW + 3_600, WebMode::BeforeDeadline);
    let (_, ixs) = ix::create_and_open(&creator.pubkey(), &s, &params(), &usdc, &predicant_sdk::TOKEN_PROGRAM);
    h.ok(&ixs[..1], &creator, &[]);
    // Without the price and witness accounts.
    let mut bare = ixs[1].clone();
    bare.accounts.truncate(bare.accounts.len() - 2);
    h.fails_with(&[bare], &creator, &[], "StakeAccountsMissing");
    // The witness where the price belongs.
    let mut swapped = ixs[1].clone();
    let n = swapped.accounts.len();
    swapped.accounts.swap(n - 1, n - 2);
    h.fails_with(&[swapped], &creator, &[], "BadPriceUpdate");
    // Another witness in place of the listed one.
    let mut other = ixs[1].clone();
    other.accounts[n - 1].pubkey = pda::witness(&[9; 20]);
    h.fails_with(&[other], &creator, &[], "StakeAccountsMissing");
    // A price more than 10 minutes old.
    h.sol_usd = None;
    h.set_time(NOW + 601);
    h.fails_with(&ixs[1..], &creator, &[], "StakePriceStale");
    // At $1 a SOL, 20 × 0.1 SOL is $2: less than the subsidy, so no order could ever fit.
    h.sol_usd = Some(100_000_000);
    h.refresh_sol_usd();
    h.fails_with(&ixs[1..], &creator, &[], "StakeTooSmall");
    h.sol_usd = Some(SOL_USD_E8);
    h.refresh_sol_usd();
    h.ok(&ixs[1..], &creator, &[]);
}

// ---------------------------------------------------------------- trading on a known result

fn clear(k: &MarketKeys, keeper: &Keypair, id: u64) -> anchor_lang::solana_program::instruction::Instruction {
    ix::clear_batch(k, &keeper.pubkey(), id)
}

#[test]
fn a_reading_from_while_trading_is_open_must_be_posted_within_30_seconds() {
    let mut h = H::new();
    let creator = h.user(1_000 * USDC);
    let poster = h.user(0);
    let ws = witnesses(&mut h, 4);
    let k = create(&mut h, &creator, spec(&refs(&ws), 3, NOW + 3_600, WebMode::BeforeDeadline));
    let t = NOW + 500;
    // Well within max_age (300 s), but trading is open: refused.
    h.set_time(t + LIVE_POST_SECS + 1);
    h.fails_with(&[claim(&k, &poster, web_result::HOLDS, vec![(&ws[0], t + 5), (&ws[1], t + 5), (&ws[2], t)])], &poster, &[], "EvidenceTooOldWhileTrading");
    h.set_time(t + LIVE_POST_SECS);
    h.ok(&[claim(&k, &poster, web_result::HOLDS, vec![(&ws[0], t + 5), (&ws[1], t + 5), (&ws[2], t)])], &poster, &[]);
    assert_eq!(h.market(&k.market).status, status::OBSERVED);
}

#[test]
fn nobody_can_buy_on_a_fetched_yes_let_the_batch_clear_and_post_later() {
    // The attack: fetch YES readings at T, buy YES at T + 1, let the batch
    // clear, then post the readings (while trading, or just after it ends).
    let mut h = H::new();
    let creator = h.user(1_000 * USDC);
    let trader = h.user(100 * USDC);
    let keeper = h.user(0);
    let ws = witnesses(&mut h, 4);
    let close = NOW + 600;
    let k = create(&mut h, &creator, spec(&refs(&ws), 3, close, WebMode::BeforeDeadline));
    let end = h.market(&k.market).trading_end();
    let t = end - 120;
    h.set_time(t + 1);
    h.ok(&[ix::place_order(&k, &trader.pubkey(), 0, predicant_sdk::side::YES, true, 10 * USDC, 10 * USDC)], &trader, &[]);
    h.warp(6);
    let usdc = h.usdc;
    let ata = ix::create_ata_idempotent(&keeper.pubkey(), &keeper.pubkey(), &usdc, &predicant_sdk::TOKEN_PROGRAM);
    // The batch has closed, but it fills only LIVE_POST_SECS after its last order.
    h.set_time(t + 1 + LIVE_POST_SECS);
    let c = clear(&k, &keeper, 0);
    h.fails_with(&[ata.clone(), c.clone()], &keeper, &[], "BatchWaitingForEvidenceWindow");
    h.set_time(t + 2 + LIVE_POST_SECS);
    h.ok(&[ata, c], &keeper, &[]);
    assert_eq!(h.batch(&k.market, 0).orders[0].state, predicant_sdk::order_state::FILLED);
    // By now the readings fetched at T are too old to post while trading...
    h.fails_with(&[claim(&k, &keeper, web_result::HOLDS, vec![(&ws[0], t), (&ws[1], t), (&ws[2], t)])], &keeper, &[], "EvidenceTooOldWhileTrading");
    // ...and after trading ends, though they are within max_age (300 s).
    h.set_time(end + 5);
    h.fails_with(&[claim(&k, &keeper, web_result::HOLDS, vec![(&ws[0], t), (&ws[1], t), (&ws[2], t)])], &keeper, &[], "EvidenceTooOldWhileTrading");
    // Readings fetched once no order can come keep max_age.
    h.set_time(end + 200);
    h.ok(&[claim(&k, &keeper, web_result::HOLDS, vec![(&ws[0], end), (&ws[1], end + 1), (&ws[2], end + 2)])], &keeper, &[]);
}

#[test]
fn a_batch_still_waiting_when_the_evidence_lands_is_refunded_at_once() {
    let mut h = H::new();
    let creator = h.user(1_000 * USDC);
    let trader = h.user(100 * USDC);
    let keeper = h.user(0);
    let ws = witnesses(&mut h, 1);
    let k = create(&mut h, &creator, spec(&[&ws[0]], 1, NOW + 3_600, WebMode::BeforeDeadline));
    h.set_time(NOW + 100);
    h.ok(&[ix::place_order(&k, &trader.pubkey(), 0, predicant_sdk::side::YES, true, 10 * USDC, 10 * USDC)], &trader, &[]);
    h.warp(6);
    h.set_time(NOW + 110);
    h.ok(&[claim(&k, &keeper, web_result::HOLDS, vec![(&ws[0], NOW + 100)])], &keeper, &[]);
    // Caught by the result: the refund needs no wait.
    let usdc = h.usdc;
    h.ok(&[ix::create_ata_idempotent(&keeper.pubkey(), &keeper.pubkey(), &usdc, &predicant_sdk::TOKEN_PROGRAM), clear(&k, &keeper, 0)], &keeper, &[]);
    assert_eq!(h.batch(&k.market, 0).orders[0].state, predicant_sdk::order_state::EXCLUDED);
}

#[test]
fn final_result_batches_clear_without_the_wait() {
    let mut h = H::new();
    let creator = h.user(1_000 * USDC);
    let trader = h.user(100 * USDC);
    let keeper = h.user(0);
    let ws = witnesses(&mut h, 1);
    let k = create(&mut h, &creator, spec(&[&ws[0]], 1, NOW + 3_600, WebMode::FinalResult));
    h.set_time(NOW + 10);
    h.ok(&[ix::place_order(&k, &trader.pubkey(), 0, predicant_sdk::side::YES, true, 10 * USDC, 10 * USDC)], &trader, &[]);
    h.warp(6);
    let usdc = h.usdc;
    h.ok(&[ix::create_ata_idempotent(&keeper.pubkey(), &keeper.pubkey(), &usdc, &predicant_sdk::TOKEN_PROGRAM), clear(&k, &keeper, 0)], &keeper, &[]);
    assert_eq!(h.batch(&k.market, 0).orders[0].state, predicant_sdk::order_state::FILLED);
}

#[test]
fn a_later_source_read_before_the_first_post_must_be_live_too() {
    // Two sources must agree. Source 1 is posted at P (stopping trading);
    // source 2's readings from before P are held to LIVE_POST_SECS, ones from
    // after P keep max_age.
    let mut h = H::new();
    let creator = h.user(1_000 * USDC);
    let poster = h.user(0);
    let ws = witnesses(&mut h, 4);
    let mut s = spec(&refs(&ws), 3, NOW + 3_600, WebMode::BeforeDeadline);
    if let Rule::WebProof { sources, sources_needed, .. } = &mut s.rule {
        sources.push(predicant_sdk::SourceSpec { url: URL2.into(), check: check() });
        *sources_needed = 2;
    }
    let k = create(&mut h, &creator, s);
    let p = NOW + 500;
    h.set_time(p);
    h.ok(&[claim(&k, &poster, web_result::HOLDS, vec![(&ws[0], p - 5), (&ws[1], p - 4), (&ws[2], p - 3)])], &poster, &[]);
    h.set_time(p + 100);
    h.fails_with(&[post2(&k, &poster, web_result::HOLDS, vec![(&ws[0], p - 10), (&ws[1], p - 9), (&ws[2], p - 8)], false)], &poster, &[], "EvidenceTooOldWhileTrading");
    h.ok(&[post2(&k, &poster, web_result::HOLDS, vec![(&ws[0], p + 1), (&ws[1], p + 2), (&ws[2], p + 3)], false)], &poster, &[]);
    assert!(record(&h, &k).complete);
}

#[test]
fn token_2022_collateral_is_refused_even_with_a_permanent_delegate() {
    use anchor_lang::solana_program::instruction::{AccountMeta, Instruction};
    let mut h = H::new();
    let creator = h.user(1_000 * USDC);
    let ws = witnesses(&mut h, 1);
    // A Token-2022 mint with a permanent delegate (extension 12), who could
    // move tokens out of any account, the market's vault included.
    let mint = Keypair::new();
    let space = 165 + 1 + 4 + 32;
    let lamports = h.svm.minimum_balance_for_rent_exemption(space);
    let t22 = predicant_sdk::TOKEN_2022_PROGRAM;
    let create_acct = system_create_account(&creator.pubkey(), &mint.pubkey(), lamports, space as u64, &t22);
    let mut d = vec![35u8];
    d.extend_from_slice(creator.pubkey().as_ref());
    let delegate = Instruction { program_id: t22, accounts: vec![AccountMeta::new(mint.pubkey(), false)], data: d };
    let mut d = vec![20u8, 6];
    d.extend_from_slice(creator.pubkey().as_ref());
    d.push(0);
    let init = Instruction { program_id: t22, accounts: vec![AccountMeta::new(mint.pubkey(), false)], data: d };
    h.ok(&[create_acct, delegate, init], &creator, &[&mint]);
    let (_, ixs) = ix::create_and_open(&creator.pubkey(), &spec(&[&ws[0]], 1, NOW + 3_600, WebMode::FinalResult), &params(), &mint.pubkey(), &t22);
    h.fails_with(&ixs, &creator, &[], "UnsupportedCollateral");
}
