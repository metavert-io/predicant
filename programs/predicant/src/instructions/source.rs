//! Integrity records for web sources. The counters move only with evidence
//! used in markets (claims and challenges, in web.rs) and with retractions
//! shown by f + 1 of a market's own witnesses, each counted once per source,
//! and only from markets whose panel tolerates a faulty witness.

use anchor_lang::prelude::*;

use crate::errors::PredicantError;
use crate::events::*;
use crate::instructions::web::{challenge_threshold, counts_for_record, verify_sightings, web_rule, CLOCK_SKEW_SECS};
use crate::state::*;

// ---------------------------------------------------------------- report_retraction

#[derive(Accounts)]
#[instruction(host_hash: [u8; 32], source_index: u8)]
pub struct ReportRetraction<'info> {
    #[account(mut)]
    pub reporter: Signer<'info>,
    pub market: Box<Account<'info, Market>>,
    #[account(seeds = [WebProofRecord::SEED, market.key().as_ref()], bump = record.bump)]
    pub record: Box<Account<'info, WebProofRecord>>,
    #[account(
        init_if_needed, payer = reporter, space = 8 + WebSource::INIT_SPACE,
        seeds = [WebSource::SEED, host_hash.as_ref()], bump,
    )]
    pub source: Box<Account<'info, WebSource>>,
    /// One retraction counted per market and source.
    #[account(
        init, payer = reporter, space = 8 + Receipt::INIT_SPACE,
        seeds = [Receipt::SEED, b"retraction", market.key().as_ref(), &[source_index]], bump,
    )]
    pub receipt: Box<Account<'info, Receipt>>,
    pub system_program: Program<'info, System>,
    // remaining_accounts: the Witness account of each signer, in sighting order (writable)
}

/// After a final-result market settled YES, f + 1 of its own witnesses fetched
/// listed source `source_index` again and the value that settled it is gone or
/// different. Only a source whose readings were part of the winning evidence
/// can be charged with a retraction.
pub fn report_retraction<'info>(
    ctx: Context<'info, ReportRetraction<'info>>,
    host_hash_arg: [u8; 32],
    source_index: u8,
    sightings: Vec<Sighting>,
) -> Result<()> {
    let clock = Clock::get()?;
    let m = &ctx.accounts.market;
    let rule = web_rule(m)?.with_source(source_index)?;
    // A before-deadline YES only says the condition held at some moment, so a
    // later reading that it no longer holds is not a retraction.
    require!(rule.mode == WebMode::FinalResult, PredicantError::WrongRule);
    require!(m.status == status::SETTLED && m.outcome == outcome::YES, PredicantError::NotSettled);
    require!(counts_for_record(&rule), PredicantError::NotEnoughWitnesses);
    let r = &ctx.accounts.record;
    require!(r.claim == web_result::HOLDS, PredicantError::StatementMismatch);
    require!(r.evidence.iter().any(|e| e.source == source_index), PredicantError::StatementMismatch);
    let host = url_host(&rule.url).ok_or(PredicantError::BadRule)?;
    require!(host_hash(&host) == host_hash_arg, PredicantError::StatementMismatch);
    // Fetched after the evidence was posted, and not in the future.
    let after = r.posted_ts.max(r.completed_ts) + 1;
    let recorded = verify_sightings(
        ctx.remaining_accounts,
        ctx.program_id,
        &rule,
        &sightings,
        web_result::DOES_NOT_HOLD,
        after,
        clock.unix_timestamp + CLOCK_SKEW_SECS,
        clock.slot,
    )?;
    require!(
        recorded.len() >= challenge_threshold(rule.witnesses.len(), rule.threshold),
        PredicantError::NotEnoughWitnesses
    );
    ctx.accounts.receipt.bump = ctx.bumps.receipt;
    let s = &mut ctx.accounts.source;
    if s.first_seen_slot == 0 {
        s.host = host.clone();
        s.bump = ctx.bumps.source;
        s.first_seen_slot = clock.slot;
    }
    s.last_seen_slot = clock.slot;
    s.retractions = s.retractions.saturating_add(1);
    emit!(SourceRetraction { source: s.key(), host, market: ctx.accounts.market.key(), witness: recorded[0].address });
    Ok(())
}
