//! Integrity records for web sources. The counters move only with evidence
//! used in markets (claims and challenges, in web.rs) and with retractions
//! reported by a market's own witnesses, each counted once.

use anchor_lang::prelude::*;

use crate::crypto;
use crate::errors::PredicantError;
use crate::events::*;
use crate::instructions::witness::statement_digest;
use crate::state::*;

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
        // A before-deadline YES only says the condition held at some moment,
        // so a later reading that it no longer holds is not a retraction.
        Rule::WebProof { sources, witnesses, mode: WebMode::FinalResult, .. } => {
            // Any listed source can show the value it once gave is gone.
            let s = sources
                .iter()
                .find(|s| s.url == statement.url && s.check == statement.check)
                .ok_or(PredicantError::StatementMismatch)?;
            (s.url.clone(), s.check.clone(), witnesses.clone())
        }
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
