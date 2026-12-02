//! Predicant: an open prediction-market protocol on Solana where code settles
//! every outcome.
//!
//! - Markets are defined by an immutable rule whose hash is the event id.
//! - Trading happens in fair batches against an LMSR market maker funded by the
//!   creator, whose worst-case loss is fixed before the market opens.
//! - Outcomes are settled from Pyth readings verified on-chain or from SPL token
//!   state, by anyone, with no admin key anywhere in the program.

#![allow(unexpected_cfgs)]
#![allow(clippy::result_large_err)]

use anchor_lang::prelude::*;

pub mod clearing;
pub mod errors;
pub mod events;
pub mod instructions;
pub mod lmsr;
pub mod pyth;
pub mod state;
pub mod util;

use instructions::*;
use state::{EventSpec, MarketParams};

declare_id!("97v2yB83FQMAVept7n84HuchcdbRLxv9vJ9JNACwWJLT");

#[cfg(not(feature = "no-entrypoint"))]
solana_security_txt::security_txt! {
    name: "Predicant",
    project_url: "https://github.com/metavert-io/predicant",
    contacts: "link:https://github.com/metavert-io/predicant/security/advisories/new",
    policy: "https://github.com/metavert-io/predicant/blob/main/SECURITY.md",
    source_code: "https://github.com/metavert-io/predicant"
}

#[program]
pub mod predicant {
    use super::*;

    /// Create a market for an event. `event_id` must equal sha256(borsh(spec)).
    pub fn create_market(
        ctx: Context<CreateMarket>,
        event_id: [u8; 32],
        spec: EventSpec,
        params: MarketParams,
    ) -> Result<()> {
        create_market::handler(ctx, event_id, spec, params)
    }

    /// Create the market's token accounts and fund its subsidy and keeper bounty.
    pub fn open_market(ctx: Context<OpenMarket>) -> Result<()> {
        create_market::open_handler(ctx)
    }

    /// Add an order to the open batch (or open the next batch).
    pub fn place_order(
        ctx: Context<PlaceOrder>,
        batch_id: u64,
        side: u8,
        is_buy: bool,
        shares: u64,
        limit: u64,
    ) -> Result<()> {
        trade::place_order(ctx, batch_id, side, is_buy, shares, limit)
    }

    /// Clear a closed batch at one price per side. The program leaves out only
    /// the orders whose limits cannot be met; anyone may call it.
    pub fn clear_batch(ctx: Context<ClearBatch>) -> Result<()> {
        trade::clear_batch(ctx)
    }

    /// Deliver a cleared order's tokens or collateral to its owner. Anyone may call.
    pub fn claim_order(ctx: Context<ClaimOrder>, index: u8) -> Result<()> {
        trade::claim_order(ctx, index)
    }

    /// Close a fully claimed batch and return its rent to whoever opened it.
    pub fn close_batch(ctx: Context<CloseBatch>) -> Result<()> {
        trade::close_batch(ctx)
    }

    /// Mint (`mint = true`) or redeem complete YES+NO sets at exactly 1 collateral each.
    pub fn sets(ctx: Context<Sets>, amount: u64, mint: bool) -> Result<()> {
        trade::sets(ctx, amount, mint)
    }

    /// Post a verified Pyth reading for a price market.
    pub fn observe_pyth(ctx: Context<ObservePyth>) -> Result<()> {
        resolve::observe_pyth(ctx)
    }

    /// Read the rule's mint supply or token balance for an on-chain-state market.
    pub fn observe_account(ctx: Context<ObserveAccount>) -> Result<()> {
        resolve::observe_account(ctx)
    }

    /// Settle the market from its observation (or INVALID if none arrived in time).
    pub fn settle(ctx: Context<Settle>) -> Result<()> {
        resolve::settle(ctx)
    }

    /// Exchange outcome tokens for collateral after settlement.
    pub fn redeem(ctx: Context<Redeem>, yes: u64, no: u64) -> Result<()> {
        resolve::redeem(ctx, yes, no)
    }

    /// Question markets: propose an outcome (round 0) or dispute with twice the bond (later rounds).
    /// Every proposal and dispute carries a link to its evidence and the
    /// evidence's SHA-256, stored on-chain with the bond.
    pub fn post_bond(
        ctx: Context<PostBond>,
        round: u8,
        choice: u8,
        evidence_uri: String,
        evidence_hash: [u8; 32],
    ) -> Result<()> {
        question::post_bond(ctx, round, choice, evidence_uri, evidence_hash)
    }

    /// Question markets: commit a staked vote, sha256(choice || salt || voter).
    pub fn commit_vote(ctx: Context<CommitVote>, commitment: [u8; 32], stake: u64) -> Result<()> {
        question::commit_vote(ctx, commitment, stake)
    }

    /// Question markets: reveal a committed vote.
    pub fn reveal_vote(ctx: Context<RevealVote>, choice: u8, salt: [u8; 32]) -> Result<()> {
        question::reveal_vote(ctx, choice, salt)
    }

    /// Question markets: settle an undisputed proposal or a finished vote.
    pub fn settle_question(ctx: Context<SettleQuestion>) -> Result<()> {
        question::settle_question(ctx)
    }

    /// Question markets: pay a bond its share (bond account in remaining accounts).
    pub fn claim_bond<'info>(ctx: Context<'info, ClaimStake<'info>>, round: u8) -> Result<()> {
        question::claim_bond(ctx, round)
    }

    /// Question markets: pay a vote its share (vote account in remaining accounts).
    pub fn claim_vote<'info>(ctx: Context<'info, ClaimStake<'info>>, voter: Pubkey) -> Result<()> {
        question::claim_vote(ctx, voter)
    }

    /// Creator takes fees, and after settlement any collateral beyond what winners can claim.
    pub fn creator_withdraw(ctx: Context<CreatorWithdraw>) -> Result<()> {
        resolve::creator_withdraw(ctx)
    }
}
