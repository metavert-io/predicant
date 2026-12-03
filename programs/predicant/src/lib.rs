//! Predicant: an open prediction-market protocol on Solana where code settles
//! every outcome.
//!
//! - Markets are defined by an immutable rule whose hash is the event id.
//! - Trading happens in fair batches against an LMSR market maker funded by the
//!   creator, whose worst-case loss is fixed before the market opens.
//! - Outcomes are settled from Pyth readings verified on-chain or from web
//!   pages read by staked witnesses under a declared fault tolerance, by
//!   anyone, with no admin key anywhere in the program.

#![allow(unexpected_cfgs)]
#![allow(clippy::result_large_err)]

use anchor_lang::prelude::*;

pub mod clearing;
pub mod crypto;
pub mod errors;
pub mod events;
pub mod instructions;
pub mod invalid;
pub mod lmsr;
pub mod pyth;
pub mod stake_cap;
pub mod state;
pub mod tags;
pub mod util;

use instructions::*;
use state::{EventSpec, MarketParams};

declare_id!("9eStGuv98oXBk3oLQv3SAJ5JacNh5ET5NVLAWtWUBhjy");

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
    /// Web-proof markets pass the SOL/USD price account and their listed
    /// witnesses as remaining accounts: the market's money is capped at 20
    /// times its cheapest quorum's stake (see `stake_cap`).
    pub fn open_market(ctx: Context<OpenMarket>) -> Result<()> {
        create_market::open_handler(ctx)
    }

    /// Before opening, the creator may stop trading before close
    /// (`trading_end_ts`, created < it <= close; 0 = at close).
    pub fn set_trading_end(ctx: Context<SetTradingEnd>, trading_end_ts: i64) -> Result<()> {
        create_market::set_trading_end_handler(ctx, trading_end_ts)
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

    /// Post a verified Pyth reading for one of a price market's three reading times.
    pub fn observe_pyth(ctx: Context<ObservePyth>, slot_index: u8) -> Result<()> {
        resolve::observe_pyth(ctx, slot_index)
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

    /// Register a witness key (with proof that the caller holds it) and its SOL stake.
    pub fn register_witness(
        ctx: Context<RegisterWitness>,
        address: [u8; 20],
        proof: [u8; 65],
        name: String,
        endpoint: String,
        stake: u64,
        max_obligation_secs: u32,
    ) -> Result<()> {
        witness::register_witness(ctx, address, proof, name, endpoint, stake, max_obligation_secs)
    }

    pub fn add_stake(ctx: Context<ManageWitness>, amount: u64) -> Result<()> {
        witness::add_stake(ctx, amount)
    }

    pub fn update_witness(ctx: Context<ManageWitness>, name: String, endpoint: String, max_obligation_secs: u32) -> Result<()> {
        witness::update_witness(ctx, name, endpoint, max_obligation_secs)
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
        source: u8,
        claim: u8,
        sightings: Vec<state::Sighting>,
    ) -> Result<()> {
        web::observe_web(ctx, host_hash, source, claim, sightings)
    }

    /// During the challenge window, post f + 1 listed witnesses' opposite
    /// readings (final result: from around the claim; before-deadline NO: that
    /// the condition held before close). The market will settle INVALID. A
    /// before-deadline YES can't be challenged.
    pub fn contradict_web<'info>(
        ctx: Context<'info, ContradictWeb<'info>>,
        host_hash: [u8; 32],
        source: u8,
        sightings: Vec<state::Sighting>,
    ) -> Result<()> {
        web::contradict_web(ctx, host_hash, source, sightings)
    }

    /// Price markets: witnesses show the token's daily volume meets the minimum.
    pub fn check_volume<'info>(ctx: Context<'info, CheckVolume<'info>>, source: u8, sightings: Vec<state::Sighting>) -> Result<()> {
        price::check_volume(ctx, source, sightings)
    }

    /// Price markets: a fresh verified Pyth reading becomes the opening price,
    /// with witnesses showing the token's price agrees with it.
    pub fn record_open_price<'info>(ctx: Context<'info, RecordOpenPrice<'info>>, source: u8, sightings: Vec<state::Sighting>) -> Result<()> {
        price::record_open_price(ctx, source, sightings)
    }

    /// Pay a listed witness its fixed fee for one timely signed reading (any result).
    pub fn pay_witness(ctx: Context<PayWitness>, address: [u8; 20], result: u8, sighting: state::Sighting, source: u8) -> Result<()> {
        web::pay_witness(ctx, address, result, sighting, source)
    }

    /// After a final-result market settled YES, f + 1 of its witnesses show a
    /// source that supplied the evidence no longer shows what settled it.
    pub fn report_retraction<'info>(
        ctx: Context<'info, ReportRetraction<'info>>,
        host_hash: [u8; 32],
        source_index: u8,
        sightings: Vec<state::Sighting>,
    ) -> Result<()> {
        source::report_retraction(ctx, host_hash, source_index, sightings)
    }

    /// The market's creator attaches 1–3 tags (lowercased; letters, digits and
    /// single hyphens; 1–24 characters each). Once only, in any status.
    pub fn tag_market(ctx: Context<TagMarket>, tags: Vec<String>) -> Result<()> {
        tag::tag_market(ctx, tags)
    }

    /// Creator takes fees, and after settlement any collateral beyond what winners can claim.
    pub fn creator_withdraw(ctx: Context<CreatorWithdraw>) -> Result<()> {
        resolve::creator_withdraw(ctx)
    }
}
