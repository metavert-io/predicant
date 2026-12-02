//! Instruction builders for every Predicant instruction.

use anchor_lang::prelude::{AccountMeta, Pubkey};
use anchor_lang::solana_program::instruction::Instruction;
use anchor_lang::solana_program::system_program;
use anchor_lang::{InstructionData, ToAccountMetas};
use predicant::{accounts as acc, instruction as data};

use crate::pda;
use crate::{EventSpec, Market, MarketParams, ATA_PROGRAM, PROGRAM_ID, TOKEN_2022_PROGRAM};

pub const INSTRUCTIONS_SYSVAR: Pubkey = Pubkey::from_str_const("Sysvar1nstructions1111111111111111111111111");

fn ix(accounts: Vec<AccountMeta>, data: Vec<u8>) -> Instruction {
    Instruction { program_id: PROGRAM_ID, accounts, data }
}

/// Addresses of an existing market, read from its account.
#[derive(Clone, Copy, Debug)]
pub struct MarketKeys {
    pub market: Pubkey,
    pub collateral_mint: Pubkey,
    pub collateral_program: Pubkey,
    pub yes_mint: Pubkey,
    pub no_mint: Pubkey,
    pub creator: Pubkey,
}

impl MarketKeys {
    pub fn from_market(market: Pubkey, m: &Market) -> MarketKeys {
        MarketKeys {
            market,
            collateral_mint: m.collateral_mint,
            collateral_program: m.collateral_program,
            yes_mint: m.yes_mint,
            no_mint: m.no_mint,
            creator: m.creator,
        }
    }
    pub fn outcome_mint(&self, side: u8) -> Pubkey {
        if side == crate::side::YES {
            self.yes_mint
        } else {
            self.no_mint
        }
    }
    pub fn escrow_outcome(&self, side: u8) -> Pubkey {
        if side == crate::side::YES {
            pda::escrow_yes(&self.market)
        } else {
            pda::escrow_no(&self.market)
        }
    }
    pub fn collateral_ata(&self, owner: &Pubkey) -> Pubkey {
        pda::ata(owner, &self.collateral_mint, &self.collateral_program)
    }
}

/// create_market + open_market. Returns (market address, instructions).
pub fn create_and_open(
    creator: &Pubkey,
    spec: &EventSpec,
    params: &MarketParams,
    collateral_mint: &Pubkey,
    collateral_program: &Pubkey,
) -> (Pubkey, Vec<Instruction>) {
    let event_id = spec.event_id();
    let market = pda::market(&event_id, creator);
    let yes_mint = pda::yes_mint(&market);
    let no_mint = pda::no_mint(&market);
    let create = ix(
        acc::CreateMarket {
            creator: *creator,
            market,
            collateral_mint: *collateral_mint,
            yes_mint,
            no_mint,
            collateral_program: *collateral_program,
            outcome_program: TOKEN_2022_PROGRAM,
            system_program: system_program::ID,
        }
        .to_account_metas(None),
        data::CreateMarket { event_id, spec: spec.clone(), params: params.clone() }.data(),
    );
    let mut create = create;
    // Web-proof markets check that every listed witness is registered, and
    // record the market's obligation on each (so the accounts are writable).
    if let crate::Rule::WebProof { witnesses, .. } = &spec.rule {
        for w in witnesses {
            create.accounts.push(AccountMeta::new(pda::witness(w), false));
        }
    }
    let open = ix(
        acc::OpenMarket {
            creator: *creator,
            market,
            collateral_mint: *collateral_mint,
            yes_mint,
            no_mint,
            vault: pda::vault(&market),
            fee_vault: pda::fee_vault(&market),
            escrow: pda::escrow(&market),
            escrow_yes: pda::escrow_yes(&market),
            escrow_no: pda::escrow_no(&market),
            creator_collateral: pda::ata(creator, collateral_mint, collateral_program),
            collateral_program: *collateral_program,
            outcome_program: TOKEN_2022_PROGRAM,
            system_program: system_program::ID,
        }
        .to_account_metas(None),
        data::OpenMarket {}.data(),
    );
    (market, vec![create, open])
}

/// Place an order in batch `batch_id` (the open batch, or the next one).
pub fn place_order(
    k: &MarketKeys,
    owner: &Pubkey,
    batch_id: u64,
    side: u8,
    is_buy: bool,
    shares: u64,
    limit: u64,
) -> Instruction {
    let (owner_collateral, outcome_mint, owner_outcome, escrow_outcome) = if is_buy {
        (Some(k.collateral_ata(owner)), None, None, None)
    } else {
        let mint = k.outcome_mint(side);
        (None, Some(mint), Some(pda::outcome_ata(owner, &mint)), Some(k.escrow_outcome(side)))
    };
    ix(
        acc::PlaceOrder {
            owner: *owner,
            market: k.market,
            batch: pda::batch(&k.market, batch_id),
            collateral_mint: k.collateral_mint,
            vault: pda::vault(&k.market),
            escrow: pda::escrow(&k.market),
            owner_collateral,
            outcome_mint,
            owner_outcome,
            escrow_outcome,
            collateral_program: k.collateral_program,
            outcome_program: TOKEN_2022_PROGRAM,
            system_program: system_program::ID,
        }
        .to_account_metas(None),
        data::PlaceOrder { batch_id, side, is_buy, shares, limit }.data(),
    )
}

pub fn clear_batch(k: &MarketKeys, keeper: &Pubkey, batch_id: u64) -> Instruction {
    ix(
        acc::ClearBatch {
            keeper: *keeper,
            market: k.market,
            batch: pda::batch(&k.market, batch_id),
            collateral_mint: k.collateral_mint,
            yes_mint: k.yes_mint,
            no_mint: k.no_mint,
            vault: pda::vault(&k.market),
            fee_vault: pda::fee_vault(&k.market),
            escrow: pda::escrow(&k.market),
            escrow_yes: pda::escrow_yes(&k.market),
            escrow_no: pda::escrow_no(&k.market),
            keeper_collateral: k.collateral_ata(keeper),
            collateral_program: k.collateral_program,
            outcome_program: TOKEN_2022_PROGRAM,
        }
        .to_account_metas(None),
        data::ClearBatch {}.data(),
    )
}

pub fn claim_order(k: &MarketKeys, payer: &Pubkey, batch_id: u64, index: u8, owner: &Pubkey, side: u8) -> Instruction {
    let outcome_mint = k.outcome_mint(side);
    ix(
        acc::ClaimOrder {
            payer: *payer,
            market: k.market,
            batch: pda::batch(&k.market, batch_id),
            owner: *owner,
            collateral_mint: k.collateral_mint,
            outcome_mint,
            owner_collateral: k.collateral_ata(owner),
            owner_outcome: pda::outcome_ata(owner, &outcome_mint),
            escrow: pda::escrow(&k.market),
            escrow_outcome: k.escrow_outcome(side),
            collateral_program: k.collateral_program,
            outcome_program: TOKEN_2022_PROGRAM,
            associated_token_program: ATA_PROGRAM,
            system_program: system_program::ID,
        }
        .to_account_metas(None),
        data::ClaimOrder { index }.data(),
    )
}

pub fn close_batch(k: &MarketKeys, batch_id: u64, opened_by: &Pubkey) -> Instruction {
    ix(
        acc::CloseBatch { opened_by: *opened_by, batch: pda::batch(&k.market, batch_id) }.to_account_metas(None),
        data::CloseBatch {}.data(),
    )
}

pub fn sets(k: &MarketKeys, owner: &Pubkey, amount: u64, mint: bool) -> Instruction {
    ix(
        acc::Sets {
            owner: *owner,
            market: k.market,
            collateral_mint: k.collateral_mint,
            yes_mint: k.yes_mint,
            no_mint: k.no_mint,
            vault: pda::vault(&k.market),
            owner_collateral: k.collateral_ata(owner),
            owner_yes: pda::outcome_ata(owner, &k.yes_mint),
            owner_no: pda::outcome_ata(owner, &k.no_mint),
            collateral_program: k.collateral_program,
            outcome_program: TOKEN_2022_PROGRAM,
            associated_token_program: ATA_PROGRAM,
            system_program: system_program::ID,
        }
        .to_account_metas(None),
        data::Sets { amount, mint }.data(),
    )
}

pub fn observe_pyth(market: &Pubkey, observer: &Pubkey, price_update: &Pubkey) -> Instruction {
    ix(
        acc::ObservePyth { observer: *observer, market: *market, price_update: *price_update }.to_account_metas(None),
        data::ObservePyth {}.data(),
    )
}

pub fn observe_account(market: &Pubkey, observer: &Pubkey, target: &Pubkey) -> Instruction {
    ix(
        acc::ObserveAccount { observer: *observer, market: *market, target: *target, instructions: INSTRUCTIONS_SYSVAR }
            .to_account_metas(None),
        data::ObserveAccount {}.data(),
    )
}

/// `bounty_owner` is the observer whose reading decides the market, or the
/// settler when the market settles INVALID for lack of a reading.
pub fn settle(k: &MarketKeys, settler: &Pubkey, bounty_owner: &Pubkey) -> Instruction {
    ix(
        acc::Settle {
            settler: *settler,
            market: k.market,
            collateral_mint: k.collateral_mint,
            escrow: pda::escrow(&k.market),
            bounty_to: k.collateral_ata(bounty_owner),
            collateral_program: k.collateral_program,
            web_record: None,
        }
        .to_account_metas(None),
        data::Settle {}.data(),
    )
}

/// Settle a web-proof market that has a posted claim (bonds settle from its record).
/// `bounty_owner`: see `web_settlement_preview`.
pub fn settle_web(k: &MarketKeys, settler: &Pubkey, bounty_owner: &Pubkey) -> Instruction {
    ix(
        acc::Settle {
            settler: *settler,
            market: k.market,
            collateral_mint: k.collateral_mint,
            escrow: pda::escrow(&k.market),
            bounty_to: k.collateral_ata(bounty_owner),
            collateral_program: k.collateral_program,
            web_record: Some(pda::web_proof(&k.market)),
        }
        .to_account_metas(None),
        data::Settle {}.data(),
    )
}

pub fn redeem(k: &MarketKeys, owner: &Pubkey, yes: u64, no: u64) -> Instruction {
    ix(
        acc::Redeem {
            owner: *owner,
            market: k.market,
            collateral_mint: k.collateral_mint,
            yes_mint: k.yes_mint,
            no_mint: k.no_mint,
            vault: pda::vault(&k.market),
            owner_collateral: k.collateral_ata(owner),
            owner_yes: (yes > 0).then(|| pda::outcome_ata(owner, &k.yes_mint)),
            owner_no: (no > 0).then(|| pda::outcome_ata(owner, &k.no_mint)),
            collateral_program: k.collateral_program,
            outcome_program: TOKEN_2022_PROGRAM,
        }
        .to_account_metas(None),
        data::Redeem { yes, no }.data(),
    )
}

pub fn creator_withdraw(k: &MarketKeys) -> Instruction {
    ix(
        acc::CreatorWithdraw {
            creator: k.creator,
            market: k.market,
            collateral_mint: k.collateral_mint,
            yes_mint: k.yes_mint,
            no_mint: k.no_mint,
            vault: pda::vault(&k.market),
            fee_vault: pda::fee_vault(&k.market),
            creator_collateral: k.collateral_ata(&k.creator),
            collateral_program: k.collateral_program,
        }
        .to_account_metas(None),
        data::CreatorWithdraw {}.data(),
    )
}

/// Create an associated token account if it does not exist (idempotent).
pub fn create_ata_idempotent(payer: &Pubkey, owner: &Pubkey, mint: &Pubkey, token_program: &Pubkey) -> Instruction {
    Instruction {
        program_id: ATA_PROGRAM,
        accounts: vec![
            AccountMeta::new(*payer, true),
            AccountMeta::new(pda::ata(owner, mint, token_program), false),
            AccountMeta::new_readonly(*owner, false),
            AccountMeta::new_readonly(*mint, false),
            AccountMeta::new_readonly(system_program::ID, false),
            AccountMeta::new_readonly(*token_program, false),
        ],
        data: vec![1],
    }
}

/// Request a compute-unit limit (ComputeBudget SetComputeUnitLimit).
pub fn compute_limit(units: u32) -> Instruction {
    let mut d = vec![2u8];
    d.extend_from_slice(&units.to_le_bytes());
    Instruction {
        program_id: Pubkey::from_str_const("ComputeBudget111111111111111111111111111111"),
        accounts: vec![],
        data: d,
    }
}

// ---------------------------------------------------------------- witnesses and web proofs

pub fn register_witness(operator: &Pubkey, address: [u8; 20], proof: [u8; 65], name: &str, endpoint: &str, stake: u64) -> Instruction {
    ix(
        acc::RegisterWitness { operator: *operator, witness: pda::witness(&address), system_program: system_program::ID }
            .to_account_metas(None),
        data::RegisterWitness { address, proof, name: name.into(), endpoint: endpoint.into(), stake }.data(),
    )
}

fn manage(operator: &Pubkey, address: &[u8; 20]) -> Vec<AccountMeta> {
    acc::ManageWitness { operator: *operator, witness: pda::witness(address), system_program: system_program::ID }
        .to_account_metas(None)
}

pub fn add_stake(operator: &Pubkey, address: &[u8; 20], amount: u64) -> Instruction {
    ix(manage(operator, address), data::AddStake { amount }.data())
}

pub fn update_witness(operator: &Pubkey, address: &[u8; 20], name: &str, endpoint: &str) -> Instruction {
    ix(manage(operator, address), data::UpdateWitness { name: name.into(), endpoint: endpoint.into() }.data())
}

pub fn request_unbond(operator: &Pubkey, address: &[u8; 20]) -> Instruction {
    ix(manage(operator, address), data::RequestUnbond {}.data())
}

pub fn withdraw_stake(operator: &Pubkey, address: &[u8; 20]) -> Instruction {
    ix(manage(operator, address), data::WithdrawStake {}.data())
}


pub const INCINERATOR: Pubkey = Pubkey::from_str_const("1nc1nerator11111111111111111111111111111111");

pub fn slash_witness(
    reporter: &Pubkey,
    address: &[u8; 20],
    a: crate::WebStatement,
    sig_a: [u8; 65],
    b: crate::WebStatement,
    sig_b: [u8; 65],
) -> Instruction {
    ix(
        acc::SlashWitness { reporter: *reporter, witness: pda::witness(address), incinerator: INCINERATOR }
            .to_account_metas(None),
        data::SlashWitness { a, sig_a, b, sig_b }.data(),
    )
}

fn witness_metas(metas: &mut Vec<AccountMeta>, signers: &[[u8; 20]]) {
    for s in signers {
        metas.push(AccountMeta::new(pda::witness(s), false));
    }
}

/// Post witnesses' sightings as evidence for a web-proof market's outcome
/// (`claim`: `web_result::HOLDS` for YES, `DOES_NOT_HOLD` for NO) and lock the
/// claim bond from the observer's collateral account. `signers` are the
/// witness addresses in the same order as `sightings`.
#[allow(clippy::too_many_arguments)]
pub fn observe_web(
    k: &MarketKeys,
    url: &str,
    observer: &Pubkey,
    claim: u8,
    sightings: Vec<predicant::state::Sighting>,
    signers: &[[u8; 20]],
) -> Instruction {
    let (source, host_hash) = source_of(url);
    let mut metas = acc::ObserveWeb {
        observer: *observer,
        market: k.market,
        record: pda::web_proof(&k.market),
        source,
        collateral_mint: k.collateral_mint,
        vault: pda::vault(&k.market),
        escrow: pda::escrow(&k.market),
        observer_collateral: k.collateral_ata(observer),
        collateral_program: k.collateral_program,
        system_program: system_program::ID,
    }
    .to_account_metas(None);
    witness_metas(&mut metas, signers);
    ix(metas, data::ObserveWeb { host_hash, claim, sightings }.data())
}

/// Challenge a posted claim with opposite sightings from the same moment, locking a matching bond.
pub fn contradict_web(
    k: &MarketKeys,
    url: &str,
    challenger: &Pubkey,
    sightings: Vec<predicant::state::Sighting>,
    signers: &[[u8; 20]],
) -> Instruction {
    let (source, host_hash) = source_of(url);
    let mut metas = acc::ContradictWeb {
        challenger: *challenger,
        market: k.market,
        record: pda::web_proof(&k.market),
        source,
        collateral_mint: k.collateral_mint,
        escrow: pda::escrow(&k.market),
        challenger_collateral: k.collateral_ata(challenger),
        collateral_program: k.collateral_program,
    }
    .to_account_metas(None);
    witness_metas(&mut metas, signers);
    ix(metas, data::ContradictWeb { host_hash, sightings }.data())
}

/// During a re-check, post fresh sightings (`result` HOLDS or DOES_NOT_HOLD).
pub fn recheck_web(
    market: &Pubkey,
    url: &str,
    poster: &Pubkey,
    result: u8,
    sightings: Vec<predicant::state::Sighting>,
    signers: &[[u8; 20]],
) -> Instruction {
    let (source, host_hash) = source_of(url);
    let mut metas = acc::RecheckWeb { poster: *poster, market: *market, record: pda::web_proof(market), source }
        .to_account_metas(None);
    witness_metas(&mut metas, signers);
    ix(metas, data::RecheckWeb { host_hash, result, sightings }.data())
}

/// After settlement, collect a claim or challenge bond.
pub fn collect_bond(k: &MarketKeys, owner: &Pubkey) -> Instruction {
    ix(
        acc::CollectBond {
            owner: *owner,
            market: k.market,
            record: pda::web_proof(&k.market),
            collateral_mint: k.collateral_mint,
            escrow: pda::escrow(&k.market),
            owner_collateral: k.collateral_ata(owner),
            collateral_program: k.collateral_program,
        }
        .to_account_metas(None),
        data::CollectBond {}.data(),
    )
}

fn source_of(url: &str) -> (Pubkey, [u8; 32]) {
    let host = predicant::state::url_host(url).expect("https URL");
    (pda::web_source(&host), predicant::state::host_hash(&host))
}

/// Count one witness-signed sighting of a source.
pub fn report_source(reporter: &Pubkey, statement: crate::WebStatement, sig: [u8; 65], witness: &[u8; 20]) -> Instruction {
    let (source, host_hash) = source_of(&statement.url);
    let digest = crate::witness::statement_digest(&statement);
    ix(
        acc::ReportSource {
            reporter: *reporter,
            witness: pda::witness(witness),
            source,
            receipt: pda::receipt(&digest),
            system_program: system_program::ID,
        }
        .to_account_metas(None),
        data::ReportSource { host_hash, digest, statement, sig }.data(),
    )
}

/// Two registered witnesses saw different things within a minute.
pub fn report_disagreement(
    reporter: &Pubkey,
    a: crate::WebStatement,
    sig_a: [u8; 65],
    witness_a: &[u8; 20],
    b: crate::WebStatement,
    sig_b: [u8; 65],
    witness_b: &[u8; 20],
) -> Instruction {
    let (source, host_hash) = source_of(&a.url);
    let (da, db) = (crate::witness::statement_digest(&a), crate::witness::statement_digest(&b));
    let (lo, hi) = if da <= db { (da, db) } else { (db, da) };
    let pair = crate::witness::keccak(&[&lo, &hi]);
    ix(
        acc::ReportDisagreement {
            reporter: *reporter,
            witness_a: pda::witness(witness_a),
            witness_b: pda::witness(witness_b),
            source,
            receipt: pda::receipt(&pair),
            system_program: system_program::ID,
        }
        .to_account_metas(None),
        data::ReportDisagreement { host_hash, pair, a, sig_a, b, sig_b }.data(),
    )
}

/// After a market settled YES, the value that settled it is gone or changed.
pub fn report_retraction(reporter: &Pubkey, market: &Pubkey, statement: crate::WebStatement, sig: [u8; 65], witness: &[u8; 20]) -> Instruction {
    let (source, host_hash) = source_of(&statement.url);
    ix(
        acc::ReportRetraction {
            reporter: *reporter,
            market: *market,
            record: pda::web_proof(market),
            witness: pda::witness(witness),
            source,
            receipt: pda::retraction_receipt(market),
            system_program: system_program::ID,
        }
        .to_account_metas(None),
        data::ReportRetraction { host_hash, statement, sig }.data(),
    )
}

