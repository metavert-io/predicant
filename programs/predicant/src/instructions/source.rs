//! Integrity records for web sources. Anyone may report witness-signed
//! evidence about a source; each piece of evidence is counted once (a receipt
//! account marks it), so the counters can only move with real signatures.

use anchor_lang::prelude::*;

use crate::crypto;
use crate::errors::PredicantError;
use crate::events::*;
use crate::instructions::witness::statement_digest;
use crate::state::*;

/// Two witnesses' fetches this close together should see the same thing.
pub const DISAGREEMENT_WINDOW_SECS: i64 = 60;

fn touch(source: &mut WebSource, host: &str, bump: u8, slot: u64) {
    if source.first_seen_slot == 0 {
        source.host = host.to_string();
        source.bump = bump;
        source.first_seen_slot = slot;
    }
    source.last_seen_slot = slot;
}

/// The registered (not slashed) witness that signed `statement`.
fn signer_of(statement: &WebStatement, sig: &[u8; 65], witness: &AccountInfo, program_id: &Pubkey) -> Result<[u8; 20]> {
    let address = crypto::recover_address(&statement_digest(statement)?, sig)?;
    let (want, _) = Pubkey::find_program_address(&[Witness::SEED, address.as_ref()], program_id);
    require_keys_eq!(witness.key(), want, PredicantError::WitnessInactive);
    require_keys_eq!(*witness.owner, *program_id, PredicantError::WitnessInactive);
    let data = witness.try_borrow_data()?;
    let w = Witness::try_deserialize(&mut &data[..])?;
    require!(!w.slashed, PredicantError::WitnessInactive);
    Ok(address)
}

fn source_key(url: &str) -> Result<(String, [u8; 32])> {
    let host = url_host(url).ok_or(PredicantError::BadRule)?;
    let h = host_hash(&host);
    Ok((host, h))
}

// ---------------------------------------------------------------- report_source

#[derive(Accounts)]
#[instruction(host_hash: [u8; 32], digest: [u8; 32])]
pub struct ReportSource<'info> {
    #[account(mut)]
    pub reporter: Signer<'info>,
    /// CHECK: the signer's Witness account (verified in the handler).
    pub witness: UncheckedAccount<'info>,
    #[account(
        init_if_needed, payer = reporter, space = 8 + WebSource::INIT_SPACE,
        seeds = [WebSource::SEED, host_hash.as_ref()], bump,
    )]
    pub source: Box<Account<'info, WebSource>>,
    #[account(init, payer = reporter, space = 8 + Receipt::INIT_SPACE, seeds = [Receipt::SEED, digest.as_ref()], bump)]
    pub receipt: Box<Account<'info, Receipt>>,
    pub system_program: Program<'info, System>,
}

/// Count one witness-signed sighting of a source (any result).
pub fn report_source<'info>(
    ctx: Context<'info, ReportSource<'info>>,
    host_hash_arg: [u8; 32],
    digest_arg: [u8; 32],
    statement: WebStatement,
    sig: [u8; 65],
) -> Result<()> {
    let (host, hh) = source_key(&statement.url)?;
    require!(hh == host_hash_arg, PredicantError::StatementMismatch);
    require!(statement_digest(&statement)? == digest_arg, PredicantError::StatementMismatch);
    require!((1..=4).contains(&statement.result), PredicantError::StatementMismatch);
    let clock = Clock::get()?;
    require!(statement.fetched_at <= clock.unix_timestamp + 30, PredicantError::StatementTooOld);
    let address = signer_of(&statement, &sig, &ctx.accounts.witness.to_account_info(), ctx.program_id)?;
    ctx.accounts.receipt.bump = ctx.bumps.receipt;
    let s = &mut ctx.accounts.source;
    touch(s, &host, ctx.bumps.source, clock.slot);
    s.sightings[statement.result as usize] = s.sightings[statement.result as usize].saturating_add(1);
    emit!(SourceReported { source: s.key(), host, witness: address, result: statement.result, fetched_at: statement.fetched_at });
    Ok(())
}

// ---------------------------------------------------------------- report_disagreement

#[derive(Accounts)]
#[instruction(host_hash: [u8; 32], pair: [u8; 32])]
pub struct ReportDisagreement<'info> {
    #[account(mut)]
    pub reporter: Signer<'info>,
    /// CHECK: first signer's Witness account.
    pub witness_a: UncheckedAccount<'info>,
    /// CHECK: second signer's Witness account.
    pub witness_b: UncheckedAccount<'info>,
    #[account(
        init_if_needed, payer = reporter, space = 8 + WebSource::INIT_SPACE,
        seeds = [WebSource::SEED, host_hash.as_ref()], bump,
    )]
    pub source: Box<Account<'info, WebSource>>,
    #[account(init, payer = reporter, space = 8 + Receipt::INIT_SPACE, seeds = [Receipt::SEED, pair.as_ref()], bump)]
    pub receipt: Box<Account<'info, Receipt>>,
    pub system_program: Program<'info, System>,
}

/// Two different registered witnesses fetched the same URL with the same check
/// within a minute and saw different results or values.
#[allow(clippy::too_many_arguments)]
pub fn report_disagreement<'info>(
    ctx: Context<'info, ReportDisagreement<'info>>,
    host_hash_arg: [u8; 32],
    pair_arg: [u8; 32],
    a: WebStatement,
    sig_a: [u8; 65],
    b: WebStatement,
    sig_b: [u8; 65],
) -> Result<()> {
    let (host, hh) = source_key(&a.url)?;
    require!(hh == host_hash_arg, PredicantError::StatementMismatch);
    require!(a.url == b.url && a.check == b.check, PredicantError::NoEquivocation);
    require!((a.fetched_at - b.fetched_at).abs() <= DISAGREEMENT_WINDOW_SECS, PredicantError::NoEquivocation);
    // Only readable pages count: a failed fetch isn't the source contradicting itself.
    let readable = |r: u8| r == web_result::HOLDS || r == web_result::DOES_NOT_HOLD;
    require!(readable(a.result) && readable(b.result), PredicantError::NoEquivocation);
    // A live value that moved between fetches is not a disagreement; opposite results are.
    require!(a.result != b.result, PredicantError::NoEquivocation);
    let (da, db) = (statement_digest(&a)?, statement_digest(&b)?);
    let (lo, hi) = if da <= db { (da, db) } else { (db, da) };
    require!(crypto::keccak(&[&lo, &hi]) == pair_arg, PredicantError::StatementMismatch);
    let wa = signer_of(&a, &sig_a, &ctx.accounts.witness_a.to_account_info(), ctx.program_id)?;
    let wb = signer_of(&b, &sig_b, &ctx.accounts.witness_b.to_account_info(), ctx.program_id)?;
    require!(wa != wb, PredicantError::NoEquivocation);
    let clock = Clock::get()?;
    ctx.accounts.receipt.bump = ctx.bumps.receipt;
    let s = &mut ctx.accounts.source;
    touch(s, &host, ctx.bumps.source, clock.slot);
    s.disagreements = s.disagreements.saturating_add(1);
    emit!(SourceDisagreement { source: s.key(), host, witness_a: wa, witness_b: wb });
    Ok(())
}

// ---------------------------------------------------------------- report_retraction

#[derive(Accounts)]
#[instruction(host_hash: [u8; 32])]
pub struct ReportRetraction<'info> {
    #[account(mut)]
    pub reporter: Signer<'info>,
    pub market: Box<Account<'info, Market>>,
    #[account(seeds = [WebProofRecord::SEED, market.key().as_ref()], bump = record.bump)]
    pub record: Box<Account<'info, WebProofRecord>>,
    /// CHECK: the signer's Witness account.
    pub witness: UncheckedAccount<'info>,
    #[account(
        init_if_needed, payer = reporter, space = 8 + WebSource::INIT_SPACE,
        seeds = [WebSource::SEED, host_hash.as_ref()], bump,
    )]
    pub source: Box<Account<'info, WebSource>>,
    /// One retraction counted per market.
    #[account(init, payer = reporter, space = 8 + Receipt::INIT_SPACE, seeds = [Receipt::SEED, b"retraction", market.key().as_ref()], bump)]
    pub receipt: Box<Account<'info, Receipt>>,
    pub system_program: Program<'info, System>,
}

/// After a market settled YES, a registered witness fetched the page again and
/// the value that settled it is gone or different.
pub fn report_retraction<'info>(
    ctx: Context<'info, ReportRetraction<'info>>,
    host_hash_arg: [u8; 32],
    statement: WebStatement,
    sig: [u8; 65],
) -> Result<()> {
    let (url, check, witnesses) = match &ctx.accounts.market.rule {
        Rule::WebProof { url, check, witnesses, .. } => (url.clone(), check.clone(), witnesses.clone()),
        _ => return err!(PredicantError::WrongRule),
    };
    // Only a market that settled YES on this evidence can be retracted.
    let m = &ctx.accounts.market;
    require!(m.status == status::SETTLED && m.outcome == outcome::YES, PredicantError::NotSettled);
    let (host, hh) = source_key(&url)?;
    require!(hh == host_hash_arg, PredicantError::StatementMismatch);
    require!(statement.url == url && statement.check == check, PredicantError::StatementMismatch);
    require!(statement.fetched_at > ctx.accounts.record.posted_ts, PredicantError::StatementTooOld);
    let readable = statement.result == web_result::HOLDS || statement.result == web_result::DOES_NOT_HOLD;
    require!(readable, PredicantError::NoEquivocation);
    // The check no longer holds on the page that settled the market YES.
    require!(statement.result == web_result::DOES_NOT_HOLD, PredicantError::NoEquivocation);
    let address = signer_of(&statement, &sig, &ctx.accounts.witness.to_account_info(), ctx.program_id)?;
    // Reported by one of the market's own witnesses.
    require!(witnesses.contains(&address), PredicantError::NotEnoughWitnesses);
    let clock = Clock::get()?;
    ctx.accounts.receipt.bump = ctx.bumps.receipt;
    let s = &mut ctx.accounts.source;
    touch(s, &host, ctx.bumps.source, clock.slot);
    s.retractions = s.retractions.saturating_add(1);
    emit!(SourceRetraction { source: s.key(), host, market: ctx.accounts.market.key(), witness: address });
    Ok(())
}
