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

// ---------------------------------------------------------------- Question markets

pub use predicant::instructions::question::vote_commitment;

/// Propose (round 0) or dispute (round = current + 1) a Question market's
/// outcome, with a link to the evidence and its SHA-256 (zeros if not hashed).
pub fn post_bond(
    k: &MarketKeys,
    poster: &Pubkey,
    round: u8,
    choice: u8,
    evidence_uri: &str,
    evidence_hash: [u8; 32],
) -> Instruction {
    ix(
        acc::PostBond {
            poster: *poster,
            market: k.market,
            bond: pda::bond(&k.market, round),
            collateral_mint: k.collateral_mint,
            poster_collateral: k.collateral_ata(poster),
            escrow: pda::escrow(&k.market),
            collateral_program: k.collateral_program,
            system_program: system_program::ID,
        }
        .to_account_metas(None),
        data::PostBond { round, choice, evidence_uri: evidence_uri.to_string(), evidence_hash }.data(),
    )
}

pub fn commit_vote(k: &MarketKeys, voter: &Pubkey, commitment: [u8; 32], stake: u64) -> Instruction {
    ix(
        acc::CommitVote {
            voter: *voter,
            market: k.market,
            vote: pda::vote(&k.market, voter),
            collateral_mint: k.collateral_mint,
            voter_collateral: k.collateral_ata(voter),
            escrow: pda::escrow(&k.market),
            voter_yes: pda::outcome_ata(voter, &k.yes_mint),
            voter_no: pda::outcome_ata(voter, &k.no_mint),
            collateral_program: k.collateral_program,
            system_program: system_program::ID,
        }
        .to_account_metas(None),
        data::CommitVote { commitment, stake }.data(),
    )
}

pub fn reveal_vote(k: &MarketKeys, voter: &Pubkey, choice: u8, salt: [u8; 32]) -> Instruction {
    ix(
        acc::RevealVote { voter: *voter, market: k.market, vote: pda::vote(&k.market, voter) }.to_account_metas(None),
        data::RevealVote { choice, salt }.data(),
    )
}

pub fn settle_question(k: &MarketKeys, settler: &Pubkey) -> Instruction {
    ix(
        acc::SettleQuestion {
            settler: *settler,
            market: k.market,
            collateral_mint: k.collateral_mint,
            escrow: pda::escrow(&k.market),
            bounty_to: k.collateral_ata(settler),
            collateral_program: k.collateral_program,
        }
        .to_account_metas(None),
        data::SettleQuestion {}.data(),
    )
}

fn claim_stake_accounts(k: &MarketKeys, to_owner: &Pubkey, extra: Pubkey) -> Vec<AccountMeta> {
    let mut metas = acc::ClaimStake {
        market: k.market,
        collateral_mint: k.collateral_mint,
        escrow: pda::escrow(&k.market),
        to: k.collateral_ata(to_owner),
        collateral_program: k.collateral_program,
    }
    .to_account_metas(None);
    metas.push(AccountMeta::new(extra, false));
    metas
}

pub fn claim_bond(k: &MarketKeys, poster: &Pubkey, round: u8) -> Instruction {
    ix(claim_stake_accounts(k, poster, pda::bond(&k.market, round)), data::ClaimBond { round }.data())
}

pub fn claim_vote(k: &MarketKeys, voter: &Pubkey) -> Instruction {
    ix(claim_stake_accounts(k, voter, pda::vote(&k.market, voter)), data::ClaimVote { voter: *voter }.data())
}
