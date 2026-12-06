//! LiteSVM tests: the compiled badges program next to the real, compiled
//! Predicant program (`anchor build` first), with real markets for the
//! on-chain badges.

#[path = "../../../crates/predicant-sdk/tests/common/mod.rs"]
mod common;

use anchor_lang::prelude::Pubkey;
use anchor_lang::solana_program::instruction::{AccountMeta, Instruction};
use anchor_spl::token_2022::spl_token_2022;
use anchor_spl::token_2022::spl_token_2022::extension::{
    metadata_pointer::MetadataPointer, BaseStateWithExtensions, ExtensionType, StateWithExtensions,
};
use anchor_spl::token_2022_extensions::spl_token_metadata_interface::state::TokenMetadata;
use common::*;
use predicant::pyth::PriceReading;
use predicant_badges::{catalog, client, voucher};
use predicant_sdk::ix::{self, MarketKeys};
use predicant_sdk::{feeds, pda, side, Cmp, EventSpec, MarketParams};
use solana_account::Account;
use solana_keypair::Keypair;
use solana_signer::Signer;

const BADGES_SO: &str = "predicant_badges.so";

struct B {
    h: H,
    admin: Keypair,
    attester: Keypair,
}

fn setup() -> B {
    let mut h = H::new();
    let path = format!("{}/../deploy/{BADGES_SO}", env!("CARGO_TARGET_TMPDIR"));
    let bytes = std::fs::read(&path).expect("run `anchor build` first");
    h.svm.add_program(predicant_badges::ID, &bytes).unwrap();
    // LiteSVM deploys with no upgrade authority; give it one, as a real deploy has.
    let admin = h.user(0);
    let pd = client::program_data();
    let mut acc = h.svm.get_account(&pd).unwrap();
    acc.data[12] = 1;
    acc.data[13..45].copy_from_slice(admin.pubkey().as_ref());
    h.svm.set_account(pd, acc).unwrap();
    let attester = Keypair::new();
    let mut b = B { h, admin, attester };
    let ix = client::init_config(&b.admin.pubkey(), &b.attester.pubkey());
    let admin = b.admin.insecure_clone();
    b.h.ok(&[ix], &admin, &[]);
    b
}

/// The ed25519 check plus the claim, for `owner`, with a voucher signed by `signer`.
fn attested(owner: &Pubkey, badge: u8, tier: u8, evidence: [u8; 32], expiry: i64, signer: &Keypair) -> Vec<Instruction> {
    voucher_for(owner, owner, badge, tier, evidence, expiry, signer)
}

/// A voucher made out to `voucher_wallet`, submitted by `owner`.
fn voucher_for(owner: &Pubkey, voucher_wallet: &Pubkey, badge: u8, tier: u8, evidence: [u8; 32], expiry: i64, signer: &Keypair) -> Vec<Instruction> {
    let msg = voucher::message(&predicant_badges::ID, badge, tier, voucher_wallet, &evidence, expiry);
    let sig: [u8; 64] = signer.sign_message(&msg).as_ref().try_into().unwrap();
    vec![client::ed25519_instruction(&signer.pubkey(), &sig, &msg), client::claim_attested(owner, badge, tier, evidence, expiry)]
}

fn evidence(owner: &Pubkey, badge: u8, tier: u8) -> [u8; 32] {
    voucher::evidence_hash(badge, tier, owner, &["5fakeSignatureForTests".to_string()])
}

impl B {
    fn token_amount(&self, key: &Pubkey) -> Option<u64> {
        let a = self.h.svm.get_account(key)?;
        let s = StateWithExtensions::<spl_token_2022::state::Account>::unpack(&a.data).ok()?;
        Some(s.base.amount)
    }

    fn mint_attested(&mut self, owner: &Keypair, badge: u8, tier: u8) {
        let now = self.h.now();
        let ixs = attested(&owner.pubkey(), badge, tier, evidence(&owner.pubkey(), badge, tier), now + 600, &self.attester);
        self.h.ok(&ixs, owner, &[]);
    }
}

fn transfer_checked(from: &Pubkey, mint: &Pubkey, to: &Pubkey, owner: &Pubkey) -> Instruction {
    let mut data = vec![12u8];
    data.extend_from_slice(&1u64.to_le_bytes());
    data.push(0);
    Instruction {
        program_id: spl_token_2022::ID,
        accounts: vec![
            AccountMeta::new(*from, false),
            AccountMeta::new_readonly(*mint, false),
            AccountMeta::new(*to, false),
            AccountMeta::new_readonly(*owner, true),
        ],
        data,
    }
}

// ---------------------------------------------------------------- attested

#[test]
fn a_badge_is_a_non_transferable_token_2022_nft_with_metadata() {
    let mut b = setup();
    let alice = b.h.user(0);
    b.mint_attested(&alice, catalog::REGULAR, catalog::SILVER);

    let mint_key = client::mint(catalog::REGULAR, catalog::SILVER, &alice.pubkey());
    let acc = b.h.svm.get_account(&mint_key).unwrap();
    assert_eq!(acc.owner, spl_token_2022::ID);
    let mint = StateWithExtensions::<spl_token_2022::state::Mint>::unpack(&acc.data).unwrap();
    assert_eq!(mint.base.decimals, 0);
    assert_eq!(mint.base.supply, 1);
    assert!(mint.base.mint_authority.is_none(), "nobody can mint a second one");
    assert!(mint.base.freeze_authority.is_none());
    let exts = mint.get_extension_types().unwrap();
    assert!(exts.contains(&ExtensionType::NonTransferable), "{exts:?}");
    assert!(exts.contains(&ExtensionType::MetadataPointer), "{exts:?}");
    assert!(exts.contains(&ExtensionType::TokenMetadata), "{exts:?}");
    let ptr = mint.get_extension::<MetadataPointer>().unwrap();
    assert_eq!(Option::<Pubkey>::from(ptr.metadata_address), Some(mint_key), "metadata lives in the mint");
    assert_eq!(Option::<Pubkey>::from(ptr.authority), None);
    let meta = mint.get_variable_len_extension::<TokenMetadata>().unwrap();
    assert_eq!(meta.name, "Predicant Regular (Silver)");
    assert_eq!(meta.symbol, "PBADGE");
    assert_eq!(meta.uri, "https://predicant.metavert.io/badges/regular-silver.json");
    assert_eq!(Option::<Pubkey>::from(meta.update_authority), None, "nobody can change the metadata");
    assert_eq!(meta.mint, mint_key);
    let fields: Vec<(&str, &str)> = meta.additional_metadata.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
    assert_eq!(fields, [("badge", "regular"), ("tier", "silver"), ("proof", "attested")]);

    let ta = client::token_account(catalog::REGULAR, catalog::SILVER, &alice.pubkey());
    let tacc = b.h.svm.get_account(&ta).unwrap();
    let t = StateWithExtensions::<spl_token_2022::state::Account>::unpack(&tacc.data).unwrap();
    assert_eq!((t.base.amount, t.base.owner, t.base.mint), (1, alice.pubkey(), mint_key));
    let texts = t.get_extension_types().unwrap();
    assert!(texts.contains(&ExtensionType::NonTransferableAccount), "{texts:?}");
    assert!(texts.contains(&ExtensionType::ImmutableOwner), "{texts:?}");

    let r = client::decode_receipt(&b.h.svm.get_account(&client::receipt(catalog::REGULAR, catalog::SILVER, &alice.pubkey())).unwrap().data).unwrap();
    assert_eq!((r.wallet, r.badge, r.tier, r.mint, r.proof), (alice.pubkey(), catalog::REGULAR, catalog::SILVER, mint_key, 1));
    assert_eq!(r.evidence, evidence(&alice.pubkey(), catalog::REGULAR, catalog::SILVER));
}

#[test]
fn minted_exactly_once() {
    let mut b = setup();
    let alice = b.h.user(0);
    b.mint_attested(&alice, catalog::FIRST_PREDICTION, catalog::NONE);
    let now = b.h.now();
    let again = attested(&alice.pubkey(), catalog::FIRST_PREDICTION, catalog::NONE, evidence(&alice.pubkey(), 4, 0), now + 300, &b.attester);
    b.h.fails_with(&again, &alice, &[], "already in use");
    // Another tier of a tiered badge is its own badge.
    b.mint_attested(&alice, catalog::REGULAR, catalog::BRONZE);
    b.mint_attested(&alice, catalog::REGULAR, catalog::SILVER);
    assert_eq!(b.h.supply(&client::mint(catalog::FIRST_PREDICTION, 0, &alice.pubkey())), 1);
}

#[test]
fn transfer_refused() {
    let mut b = setup();
    let alice = b.h.user(0);
    let bob = b.h.user(0);
    b.mint_attested(&alice, catalog::KEEPER, catalog::NONE);
    let mint = client::mint(catalog::KEEPER, 0, &alice.pubkey());
    let from = client::token_account(catalog::KEEPER, 0, &alice.pubkey());
    let to = pda::ata(&bob.pubkey(), &mint, &spl_token_2022::ID);
    b.h.ok(&[ix::create_ata_idempotent(&bob.pubkey(), &bob.pubkey(), &mint, &spl_token_2022::ID)], &bob, &[]);
    b.h.fails_with(&[transfer_checked(&from, &mint, &to, &alice.pubkey())], &alice, &[], "Transfer is disabled for this mint");
    assert_eq!(b.token_amount(&from), Some(1));
    assert_eq!(b.token_amount(&to), Some(0));
}

#[test]
fn burn_works_and_is_final() {
    let mut b = setup();
    let alice = b.h.user(0);
    b.mint_attested(&alice, catalog::SETTLER, catalog::NONE);
    let ta = client::token_account(catalog::SETTLER, 0, &alice.pubkey());
    let mint = client::mint(catalog::SETTLER, 0, &alice.pubkey());
    let before = b.h.svm.get_balance(&alice.pubkey()).unwrap();
    b.h.ok(&client::burn_and_close(&alice.pubkey(), catalog::SETTLER, 0), &alice, &[]);
    assert!(b.h.svm.get_account(&ta).is_none(), "token account closed");
    assert!(b.h.svm.get_balance(&alice.pubkey()).unwrap() > before, "its rent came back");
    assert_eq!(b.h.supply(&mint), 0);
    // No re-mint: the receipt stays.
    let now = b.h.now();
    let again = attested(&alice.pubkey(), catalog::SETTLER, 0, evidence(&alice.pubkey(), catalog::SETTLER, 0), now + 300, &b.attester);
    b.h.fails_with(&again, &alice, &[], "already in use");
}

#[test]
fn wrong_attester_refused() {
    let mut b = setup();
    let alice = b.h.user(0);
    let mallory = Keypair::new();
    let now = b.h.now();
    let ixs = attested(&alice.pubkey(), catalog::HAT_TRICK, 0, evidence(&alice.pubkey(), 9, 0), now + 300, &mallory);
    b.h.fails_with(&ixs, &alice, &[], "WrongAttester");
    assert!(b.h.svm.get_account(&client::receipt(catalog::HAT_TRICK, 0, &alice.pubkey())).is_none());
}

#[test]
fn expired_voucher_refused() {
    let mut b = setup();
    let alice = b.h.user(0);
    let now = b.h.now();
    let e = evidence(&alice.pubkey(), catalog::LONG_SHOT, 0);
    b.h.fails_with(&attested(&alice.pubkey(), catalog::LONG_SHOT, 0, e, now - 1, &b.attester), &alice, &[], "VoucherExpired");
    // Valid for too long (a leaked long-lived voucher).
    b.h.fails_with(&attested(&alice.pubkey(), catalog::LONG_SHOT, 0, e, now + voucher::MAX_VOUCHER_SECS + 1, &b.attester), &alice, &[], "VoucherExpired");
    // A voucher valid when signed is refused once its time has passed.
    let ixs = attested(&alice.pubkey(), catalog::LONG_SHOT, 0, e, now + 60, &b.attester);
    b.h.set_time(now + 61);
    b.h.fails_with(&ixs, &alice, &[], "VoucherExpired");
}

#[test]
fn voucher_for_another_wallet_refused() {
    let mut b = setup();
    let alice = b.h.user(0);
    let bob = b.h.user(0);
    let now = b.h.now();
    let e = evidence(&bob.pubkey(), catalog::POLYMATH, 0);
    let ixs = voucher_for(&alice.pubkey(), &bob.pubkey(), catalog::POLYMATH, 0, e, now + 300, &b.attester);
    b.h.fails_with(&ixs, &alice, &[], "VoucherMismatch");
    // A voucher altered after signing (another badge) is refused too.
    let mut ixs = attested(&alice.pubkey(), catalog::POLYMATH, 0, e, now + 300, &b.attester);
    ixs[1] = client::claim_attested(&alice.pubkey(), catalog::CONTRARIAN, 0, e, now + 300);
    b.h.fails_with(&ixs, &alice, &[], "VoucherMismatch");
}

#[test]
fn voucher_signature_must_come_just_before_and_the_claim_alone() {
    let mut b = setup();
    let alice = b.h.user(0);
    let now = b.h.now();
    let e = evidence(&alice.pubkey(), catalog::EARLY_BIRD, 0);
    // No ed25519 check at all.
    b.h.fails_with(&[client::claim_attested(&alice.pubkey(), catalog::EARLY_BIRD, 0, e, now + 300)], &alice, &[], "MissingVoucherSignature");
    // Anything else in the transaction (here a SOL transfer) is refused.
    let mut ixs = attested(&alice.pubkey(), catalog::EARLY_BIRD, 0, e, now + 300, &b.attester);
    let transfer = anchor_lang::solana_program::system_instruction::transfer(&alice.pubkey(), &b.admin.pubkey(), 1);
    ixs.insert(0, transfer);
    b.h.fails_with(&ixs, &alice, &[], "NotAlone");
    // An attested badge can't be claimed as on-chain, nor with a tier it lacks.
    b.h.fails_with(&[client::claim_onchain(&alice.pubkey(), catalog::EARLY_BIRD, &[alice.pubkey()])], &alice, &[], "WrongProofKind");
    b.h.fails_with(&attested(&alice.pubkey(), catalog::EARLY_BIRD, catalog::GOLD, e, now + 300, &b.attester), &alice, &[], "UnknownBadge");
    b.h.fails_with(&attested(&alice.pubkey(), catalog::REGULAR, catalog::NONE, e, now + 300, &b.attester), &alice, &[], "UnknownBadge");
}

#[test]
fn config_is_set_once_by_the_upgrade_authority() {
    let mut b = setup();
    let mallory = b.h.user(0);
    let admin = b.admin.insecure_clone();
    // Already set: a second init fails, even by the upgrade authority.
    b.h.fails_with(&[client::init_config(&admin.pubkey(), &mallory.pubkey())], &admin, &[], "already in use");
    // Only the upgrade authority can rotate the attester.
    b.h.fails_with(&[client::set_attester(&mallory.pubkey(), &mallory.pubkey())], &mallory, &[], "ConstraintRaw");
    let fresh = Keypair::new();
    b.h.ok(&[client::set_attester(&admin.pubkey(), &fresh.pubkey())], &admin, &[]);
    let alice = b.h.user(0);
    let now = b.h.now();
    let e = evidence(&alice.pubkey(), catalog::KEEPER, 0);
    b.h.fails_with(&attested(&alice.pubkey(), catalog::KEEPER, 0, e, now + 300, &b.attester), &alice, &[], "WrongAttester");
    b.h.ok(&attested(&alice.pubkey(), catalog::KEEPER, 0, e, now + 300, &fresh), &alice, &[]);
    // Turning attested badges off.
    b.h.ok(&[client::set_attester(&admin.pubkey(), &Pubkey::default())], &admin, &[]);
    let bob = b.h.user(0);
    let e = evidence(&bob.pubkey(), catalog::KEEPER, 0);
    b.h.fails_with(&attested(&bob.pubkey(), catalog::KEEPER, 0, e, now + 300, &fresh), &bob, &[], "NoAttester");
}

#[test]
fn config_init_refused_for_anyone_but_the_upgrade_authority() {
    let mut h = H::new();
    let path = format!("{}/../deploy/{BADGES_SO}", env!("CARGO_TARGET_TMPDIR"));
    h.svm.add_program(predicant_badges::ID, &std::fs::read(&path).unwrap()).unwrap();
    let mallory = h.user(0);
    // LiteSVM's deploy has no upgrade authority: nobody can set the config.
    h.fails_with(&[client::init_config(&mallory.pubkey(), &mallory.pubkey())], &mallory, &[], "ConstraintRaw");
}

// ---------------------------------------------------------------- on-chain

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

fn reading(price_e8: i64, publish_time: i64) -> PriceReading {
    let feed_id = feeds::by_symbol("SOL/USD").unwrap().id();
    PriceReading { feed_id, price: price_e8, conf: 1_000_000, expo: -8, publish_time, prev_publish_time: publish_time - 1 }
}

/// A real SOL/USD market: Alice buys YES, Bob buys NO, it settles YES (median 81 ≥ 80).
struct Settled {
    k: MarketKeys,
    creator: Keypair,
    alice: Keypair,
    bob: Keypair,
}

fn settled_market(b: &mut B) -> Settled {
    let h = &mut b.h;
    let creator = h.user(1_000 * USDC);
    let alice = h.user(100 * USDC);
    let bob = h.user(100 * USDC);
    let keeper = h.user(0);
    let close = h.now() + 3_600;
    let spec = EventSpec {
        version: 1,
        rule: sol_price_rule(predicant_sdk::PriceTest::Level { cmp: Cmp::Gte, level: 80 * 100_000_000 }),
        close_ts: close,
    };
    let k = h.open_market(&creator, &spec, &params(), 72 * 100_000_000);
    h.ok(&[ix::place_order(&k, &alice.pubkey(), 0, side::YES, true, 20 * USDC, 15 * USDC)], &alice, &[]);
    h.ok(&[ix::place_order(&k, &bob.pubkey(), 0, side::NO, true, 10 * USDC, 8 * USDC)], &bob, &[]);
    h.warp(5);
    let ata = ix::create_ata_idempotent(&keeper.pubkey(), &keeper.pubkey(), &k.collateral_mint, &k.collateral_program);
    h.ok(&[ata, ix::clear_batch(&k, &keeper.pubkey(), 0)], &keeper, &[]);
    let batch = h.batch(&k.market, 0);
    for (i, o) in batch.orders.iter().enumerate() {
        h.ok(&[ix::claim_order(&k, &keeper.pubkey(), 0, i as u8, &o.owner, o.side)], &keeper, &[]);
    }
    let s = Settled { k, creator, alice, bob };
    // Market Maker before settlement: refused.
    let mm = client::claim_onchain(&s.creator.pubkey(), catalog::MARKET_MAKER, &[s.k.market]);
    b.h.fails_with(&[mm], &s.creator, &[], "NotSettled");

    let h = &mut b.h;
    h.set_time(close + 70);
    for (i, (p, t)) in [(81, close + 2), (82, close + 31), (83, close + 61)].into_iter().enumerate() {
        let acct = Keypair::new().pubkey();
        h.set_pyth(&acct, reading(p * 100_000_000, t));
        h.ok(&[ix::observe_pyth(&s.k.market, &keeper.pubkey(), &acct, i as u8)], &keeper, &[]);
    }
    h.warp(predicant::instructions::create_market::MIN_PRICE_CHALLENGE_SLOTS as u64);
    h.ok(&[ix::settle_price(&s.k, &keeper.pubkey(), &keeper.pubkey())], &keeper, &[]);
    assert_eq!(h.market(&s.k.market).outcome, predicant_sdk::outcome::YES);
    s
}

#[test]
fn called_it_and_market_maker_from_a_real_settled_market() {
    let mut b = setup();
    let s = settled_market(&mut b);
    let alice_yes = pda::outcome_ata(&s.alice.pubkey(), &s.k.yes_mint);
    let bob_no = pda::outcome_ata(&s.bob.pubkey(), &s.k.no_mint);

    // Market Maker: only the creator.
    b.h.fails_with(&[client::claim_onchain(&s.alice.pubkey(), catalog::MARKET_MAKER, &[s.k.market])], &s.alice, &[], "NotCreator");
    b.h.ok(&[client::claim_onchain(&s.creator.pubkey(), catalog::MARKET_MAKER, &[s.k.market])], &s.creator, &[]);
    assert_eq!(b.token_amount(&client::token_account(catalog::MARKET_MAKER, 0, &s.creator.pubkey())), Some(1));

    // Called It: holding the winning side.
    b.h.fails_with(&[client::claim_onchain(&s.bob.pubkey(), catalog::CALLED_IT, &[s.k.market, bob_no])], &s.bob, &[], "NoWinningTokens");
    // Someone else's winning tokens don't count.
    b.h.fails_with(&[client::claim_onchain(&s.bob.pubkey(), catalog::CALLED_IT, &[s.k.market, alice_yes])], &s.bob, &[], "NoWinningTokens");
    b.h.fails_with(&[client::claim_onchain(&s.alice.pubkey(), catalog::CALLED_IT, &[s.k.market])], &s.alice, &[], "MissingProof");
    b.h.ok(&[client::claim_onchain(&s.alice.pubkey(), catalog::CALLED_IT, &[s.k.market, alice_yes])], &s.alice, &[]);
    let r = client::decode_receipt(&b.h.svm.get_account(&client::receipt(catalog::CALLED_IT, 0, &s.alice.pubkey())).unwrap().data).unwrap();
    assert_eq!((r.proof, r.evidence), (0, s.k.market.to_bytes()));
    // Once only, even from another winning market.
    b.h.fails_with(&[client::claim_onchain(&s.alice.pubkey(), catalog::CALLED_IT, &[s.k.market, alice_yes])], &s.alice, &[], "already in use");
    // Redeeming afterwards still works (the badge only read the tokens).
    b.h.ok(&[ix::redeem(&s.k, &s.alice.pubkey(), 20 * USDC, 0)], &s.alice, &[]);
}

#[test]
fn a_non_predicant_account_passed_as_proof_is_refused() {
    let mut b = setup();
    let s = settled_market(&mut b);
    // A byte-for-byte copy of a real settled market whose creator is Mallory,
    // owned by another program: the owner check refuses it.
    let mallory = b.h.user(0);
    let mut fake = b.h.svm.get_account(&s.k.market).unwrap();
    let mut m = b.h.market(&s.k.market);
    m.creator = mallory.pubkey();
    let mut data = vec![];
    anchor_lang::AccountSerialize::try_serialize(&m, &mut data).unwrap();
    fake.data = data;
    fake.owner = Pubkey::new_unique();
    let fake_key = Pubkey::new_unique();
    b.h.svm.set_account(fake_key, fake.clone()).unwrap();
    b.h.fails_with(&[client::claim_onchain(&mallory.pubkey(), catalog::MARKET_MAKER, &[fake_key])], &mallory, &[], "NotPredicant");

    // A Predicant account of the wrong type (a witness record for a market) is refused.
    let readings = pda::price_readings(&s.k.market);
    b.h.fails_with(&[client::claim_onchain(&mallory.pubkey(), catalog::MARKET_MAKER, &[readings])], &mallory, &[], "BadProofAccount");

    // A token account forged by another program for Called It.
    let mut tok = b.h.svm.get_account(&pda::outcome_ata(&s.alice.pubkey(), &s.k.yes_mint)).unwrap();
    tok.data[32..64].copy_from_slice(mallory.pubkey().as_ref());
    let forged = Pubkey::new_unique();
    b.h.svm.set_account(forged, Account { owner: Pubkey::new_unique(), ..tok }).unwrap();
    b.h.fails_with(&[client::claim_onchain(&mallory.pubkey(), catalog::CALLED_IT, &[s.k.market, forged])], &mallory, &[], "BadProofAccount");
}

#[test]
fn witness_badge_for_an_active_witness_operator() {
    let mut b = setup();
    let operator = b.h.user(0);
    let key = k256::ecdsa::SigningKey::from_slice(&[77u8; 32]).unwrap();
    let addr = predicant_sdk::witness::address_of(key.verifying_key());
    let proof = predicant_sdk::witness::registration_proof(&key, &operator.pubkey());
    b.h.ok(&[ix::register_witness(&operator.pubkey(), addr, proof, "Test witness", "https://w.example/attest", 500_000_000, 0)], &operator, &[]);
    let w = pda::witness(&addr);
    let other = b.h.user(0);
    b.h.fails_with(&[client::claim_onchain(&other.pubkey(), catalog::WITNESS, &[w])], &other, &[], "NotActiveWitness");
    b.h.ok(&[client::claim_onchain(&operator.pubkey(), catalog::WITNESS, &[w])], &operator, &[]);
    assert_eq!(b.token_amount(&client::token_account(catalog::WITNESS, 0, &operator.pubkey())), Some(1));
}

#[test]
fn a_claim_costs_the_fee_plus_rent_and_fits_the_compute_budget() {
    let mut b = setup();
    let alice = b.h.user(0);
    let before = b.h.svm.get_balance(&alice.pubkey()).unwrap();
    let now = b.h.now();
    let ixs = attested(&alice.pubkey(), catalog::HIGH_ROLLER, catalog::GOLD, evidence(&alice.pubkey(), 6, 3), now + 600, &b.attester);
    let meta = b.h.ok(&ixs, &alice, &[]);
    let spent = before - b.h.svm.get_balance(&alice.pubkey()).unwrap();
    let rent: u64 = [
        client::mint(catalog::HIGH_ROLLER, 3, &alice.pubkey()),
        client::token_account(catalog::HIGH_ROLLER, 3, &alice.pubkey()),
        client::receipt(catalog::HIGH_ROLLER, 3, &alice.pubkey()),
    ]
    .iter()
    .map(|k| b.h.svm.get_account(k).unwrap().lamports)
    .sum();
    let fee = spent - rent;
    println!("claim: {} compute units, rent {rent} lamports, fee {fee} lamports", meta.compute_units_consumed);
    assert!(fee <= 20_000, "only the transaction fee beyond rent: {fee}");
    assert!(rent < 10_000_000, "rent under 0.01 SOL: {rent}");
    assert!(meta.compute_units_consumed < 400_000);
}

#[test]
fn the_voucher_check_must_be_the_instruction_just_before_the_claim() {
    let mut b = setup();
    let alice = b.h.user(0);
    let now = b.h.now();
    let e = evidence(&alice.pubkey(), catalog::SURE_THING, 0);
    let mut ixs = attested(&alice.pubkey(), catalog::SURE_THING, 0, e, now + 300, &b.attester);
    // A compute-budget instruction between them.
    let mut d = vec![3u8];
    d.extend_from_slice(&1u64.to_le_bytes());
    ixs.insert(1, Instruction { program_id: anchor_lang::pubkey!("ComputeBudget111111111111111111111111111111"), accounts: vec![], data: d });
    b.h.fails_with(&ixs, &alice, &[], "MissingVoucherSignature");
}

// ------------------------------------------------- addresses funded beforehand

/// What an attacker can do to any address: send it lamports. A transfer must
/// leave a new account rent-exempt (at 0 bytes, ~0.00089 SOL), so smaller
/// balances are put in place directly.
fn send_lamports(b: &mut B, to: &Pubkey, lamports: u64) {
    if lamports >= b.h.svm.minimum_balance_for_rent_exemption(0) {
        let mallory = b.h.user(0);
        let ix = anchor_lang::solana_program::system_instruction::transfer(&mallory.pubkey(), to, lamports);
        b.h.ok(&[ix], &mallory, &[]);
    } else {
        b.h.svm.set_account(*to, Account { lamports, data: vec![], owner: anchor_lang::system_program::ID, executable: false, rent_epoch: 0 }).unwrap();
    }
    let acc = b.h.svm.get_account(to).unwrap();
    assert_eq!((acc.lamports, acc.owner, acc.data.len()), (lamports, anchor_lang::system_program::ID, 0));
}

/// The badge's mint is a complete badge and rent-exempt at its final size.
fn assert_badge_minted(b: &B, owner: &Pubkey, badge: u8, tier: u8) {
    let mint_key = client::mint(badge, tier, owner);
    let acc = b.h.svm.get_account(&mint_key).unwrap();
    assert_eq!(acc.owner, spl_token_2022::ID);
    assert!(acc.lamports >= b.h.svm.minimum_balance_for_rent_exemption(acc.data.len()), "mint is rent-exempt");
    let mint = StateWithExtensions::<spl_token_2022::state::Mint>::unpack(&acc.data).unwrap();
    assert_eq!((mint.base.decimals, mint.base.supply), (0, 1));
    assert!(mint.base.mint_authority.is_none());
    let exts = mint.get_extension_types().unwrap();
    for e in [ExtensionType::NonTransferable, ExtensionType::MetadataPointer, ExtensionType::TokenMetadata] {
        assert!(exts.contains(&e), "{e:?} missing: {exts:?}");
    }
    let meta = mint.get_variable_len_extension::<TokenMetadata>().unwrap();
    assert_eq!(meta.mint, mint_key);
    assert_eq!(meta.additional_metadata.len(), 3);
    assert_eq!(b.token_amount(&client::token_account(badge, tier, owner)), Some(1));
    assert!(b.h.svm.get_account(&client::receipt(badge, tier, owner)).is_some());
}

#[test]
fn lamports_sent_to_the_badge_address_first_dont_block_the_claim() {
    let mut b = setup();
    let alice = b.h.user(0);

    // One lamport: the claim pays the rest of the rent.
    let dust_mint = client::mint(catalog::REGULAR, catalog::SILVER, &alice.pubkey());
    send_lamports(&mut b, &dust_mint, 1);
    b.mint_attested(&alice, catalog::REGULAR, catalog::SILVER);
    assert_badge_minted(&b, &alice.pubkey(), catalog::REGULAR, catalog::SILVER);

    // The least a transfer can send to a new address.
    let min_mint = client::mint(catalog::REGULAR, catalog::GOLD, &alice.pubkey());
    let least = b.h.svm.minimum_balance_for_rent_exemption(0);
    send_lamports(&mut b, &min_mint, least);
    b.mint_attested(&alice, catalog::REGULAR, catalog::GOLD);
    assert_badge_minted(&b, &alice.pubkey(), catalog::REGULAR, catalog::GOLD);

    // More than the rent: the claim pays none of the mint's rent, and keeps the gift.
    let rich_mint = client::mint(catalog::HIGH_ROLLER, catalog::GOLD, &alice.pubkey());
    let gift = b.h.svm.minimum_balance_for_rent_exemption(1_000);
    send_lamports(&mut b, &rich_mint, gift);
    let before = b.h.svm.get_balance(&alice.pubkey()).unwrap();
    b.mint_attested(&alice, catalog::HIGH_ROLLER, catalog::GOLD);
    assert_badge_minted(&b, &alice.pubkey(), catalog::HIGH_ROLLER, catalog::GOLD);
    assert_eq!(b.h.svm.get_balance(&rich_mint).unwrap(), gift, "no top-up when already rent-exempt");
    let spent = before - b.h.svm.get_balance(&alice.pubkey()).unwrap();
    let other_rent: u64 = [client::token_account(catalog::HIGH_ROLLER, 3, &alice.pubkey()), client::receipt(catalog::HIGH_ROLLER, 3, &alice.pubkey())]
        .iter()
        .map(|k| b.h.svm.get_account(k).unwrap().lamports)
        .sum();
    assert!(spent - other_rent <= 20_000, "only the fee beyond the token account and receipt: {}", spent - other_rent);

    // Claiming again still fails, as before.
    let now = b.h.now();
    let again = attested(&alice.pubkey(), catalog::REGULAR, catalog::SILVER, evidence(&alice.pubkey(), catalog::REGULAR, catalog::SILVER), now + 300, &b.attester);
    b.h.fails_with(&again, &alice, &[], "already in use");
}

#[test]
fn lamports_sent_to_every_claim_address_first_dont_block_an_onchain_claim() {
    let mut b = setup();
    let operator = b.h.user(0);
    let key = k256::ecdsa::SigningKey::from_slice(&[78u8; 32]).unwrap();
    let addr = predicant_sdk::witness::address_of(key.verifying_key());
    let proof = predicant_sdk::witness::registration_proof(&key, &operator.pubkey());
    b.h.ok(&[ix::register_witness(&operator.pubkey(), addr, proof, "Test witness", "https://w.example/attest", 500_000_000, 0)], &operator, &[]);
    let w = pda::witness(&addr);
    // The mint, the token account and the receipt: every address the claim creates.
    for k in [
        client::mint(catalog::WITNESS, 0, &operator.pubkey()),
        client::token_account(catalog::WITNESS, 0, &operator.pubkey()),
        client::receipt(catalog::WITNESS, 0, &operator.pubkey()),
    ] {
        let least = b.h.svm.minimum_balance_for_rent_exemption(0);
        send_lamports(&mut b, &k, least);
    }
    b.h.ok(&[client::claim_onchain(&operator.pubkey(), catalog::WITNESS, &[w])], &operator, &[]);
    assert_badge_minted(&b, &operator.pubkey(), catalog::WITNESS, 0);
    for k in [client::token_account(catalog::WITNESS, 0, &operator.pubkey()), client::receipt(catalog::WITNESS, 0, &operator.pubkey())] {
        let a = b.h.svm.get_account(&k).unwrap();
        assert!(a.lamports >= b.h.svm.minimum_balance_for_rent_exemption(a.data.len()));
    }
    b.h.fails_with(&[client::claim_onchain(&operator.pubkey(), catalog::WITNESS, &[w])], &operator, &[], "already in use");
}

#[test]
fn a_badge_address_already_in_use_still_fails_the_claim() {
    // Only this program can sign for the address, so these can't happen on
    // chain; the claim must still refuse rather than take such an account over.
    let mut b = setup();
    let alice = b.h.user(0);
    let rent = b.h.svm.minimum_balance_for_rent_exemption(16);
    let m = client::mint(catalog::REGULAR, catalog::BRONZE, &alice.pubkey());
    b.h.svm.set_account(m, Account { lamports: rent, data: vec![0; 16], owner: anchor_lang::system_program::ID, executable: false, rent_epoch: 0 }).unwrap();
    let now = b.h.now();
    let ixs = attested(&alice.pubkey(), catalog::REGULAR, catalog::BRONZE, evidence(&alice.pubkey(), catalog::REGULAR, catalog::BRONZE), now + 300, &b.attester);
    b.h.fails_with(&ixs, &alice, &[], "already in use");

    let m = client::mint(catalog::REGULAR, catalog::GOLD, &alice.pubkey());
    b.h.svm.set_account(m, Account { lamports: rent, data: vec![], owner: Pubkey::new_unique(), executable: false, rent_epoch: 0 }).unwrap();
    let ixs = attested(&alice.pubkey(), catalog::REGULAR, catalog::GOLD, evidence(&alice.pubkey(), catalog::REGULAR, catalog::GOLD), now + 300, &b.attester);
    b.h.fails_with(&ixs, &alice, &[], "already in use");
}
