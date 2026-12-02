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
pub mod crypto;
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
    pub fn create_market<'info>(
        ctx: Context<'info, CreateMarket<'info>>,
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
    /// Register a witness key (with proof that the caller holds it) and its SOL stake.
    pub fn register_witness(
        ctx: Context<RegisterWitness>,
        address: [u8; 20],
        proof: [u8; 65],
        name: String,
        endpoint: String,
        stake: u64,
    ) -> Result<()> {
        witness::register_witness(ctx, address, proof, name, endpoint, stake)
    }

    pub fn add_stake(ctx: Context<ManageWitness>, amount: u64) -> Result<()> {
        witness::add_stake(ctx, amount)
    }

    pub fn update_witness(ctx: Context<ManageWitness>, name: String, endpoint: String) -> Result<()> {
        witness::update_witness(ctx, name, endpoint)
    }

    /// Stop attesting; the stake unlocks after the unbonding period.
    pub fn request_unbond(ctx: Context<ManageWitness>) -> Result<()> {
        witness::request_unbond(ctx)
    }

    pub fn withdraw_stake(ctx: Context<ManageWitness>) -> Result<()> {
        witness::withdraw_stake(ctx)
    }

    /// Anyone may submit two contradictory statements a witness signed about the
    /// same fetch: the witness loses its stake (half to the reporter, half burned).
    pub fn slash_witness(
        ctx: Context<SlashWitness>,
        a: state::WebStatement,
        sig_a: [u8; 65],
        b: state::WebStatement,
        sig_b: [u8; 65],
    ) -> Result<()> {
        witness::slash_witness(ctx, a, sig_a, b, sig_b)
    }

    /// Post witness evidence for a web-proof market's outcome: `claim` HOLDS
    /// (YES, readings before close) or DOES_NOT_HOLD (NO, readings at or after
    /// close, within the grace period). A contradiction window follows.
    pub fn observe_web<'info>(
        ctx: Context<'info, ObserveWeb<'info>>,
        host_hash: [u8; 32],
        claim: u8,
        sightings: Vec<state::Sighting>,
    ) -> Result<()> {
        web::observe_web(ctx, host_hash, claim, sightings)
    }

    /// During the contradiction window, post opposite evidence from the same
    /// moment with a matching bond. Opens a re-check period.
    pub fn contradict_web<'info>(
        ctx: Context<'info, ContradictWeb<'info>>,
        host_hash: [u8; 32],
        sightings: Vec<state::Sighting>,
    ) -> Result<()> {
        web::contradict_web(ctx, host_hash, sightings)
    }

    /// During a re-check, post fresh evidence agreeing with the claim or the challenge.
    pub fn recheck_web<'info>(
        ctx: Context<'info, RecheckWeb<'info>>,
        host_hash: [u8; 32],
        result: u8,
        sightings: Vec<state::Sighting>,
    ) -> Result<()> {
        web::recheck_web(ctx, host_hash, result, sightings)
    }

    /// After settlement, collect a claim or challenge bond (returned or won).
    pub fn collect_bond(ctx: Context<CollectBond>) -> Result<()> {
        web::collect_bond(ctx)
    }

    /// Count a witness-signed sighting of a web source (once per statement).
    pub fn report_source<'info>(
        ctx: Context<'info, ReportSource<'info>>,
        host_hash: [u8; 32],
        digest: [u8; 32],
        statement: state::WebStatement,
        sig: [u8; 65],
    ) -> Result<()> {
        source::report_source(ctx, host_hash, digest, statement, sig)
    }

    /// Two registered witnesses saw different things from the same source within a minute.
    pub fn report_disagreement<'info>(
        ctx: Context<'info, ReportDisagreement<'info>>,
        host_hash: [u8; 32],
        pair: [u8; 32],
        a: state::WebStatement,
        sig_a: [u8; 65],
        b: state::WebStatement,
        sig_b: [u8; 65],
    ) -> Result<()> {
        source::report_disagreement(ctx, host_hash, pair, a, sig_a, b, sig_b)
    }

    /// After a market settled YES, the source no longer shows what settled it.
    pub fn report_retraction<'info>(
        ctx: Context<'info, ReportRetraction<'info>>,
        host_hash: [u8; 32],
        statement: state::WebStatement,
        sig: [u8; 65],
    ) -> Result<()> {
        source::report_retraction(ctx, host_hash, statement, sig)
    }

    /// Creator takes fees, and after settlement any collateral beyond what winners can claim.
    pub fn creator_withdraw(ctx: Context<CreatorWithdraw>) -> Result<()> {
        resolve::creator_withdraw(ctx)
    }
}
