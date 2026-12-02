//! Settle a web-proof market from a statement signed by its witnesses.

use anchor_lang::prelude::*;

use crate::crypto;
use crate::errors::PredicantError;
use crate::events::*;
use crate::instructions::witness::statement_digest;
use crate::state::*;

/// The most a statement may be older than the moment it is posted, whatever the rule says.
pub const MAX_STATEMENT_AGE_SECS: u32 = 600;

#[derive(Accounts)]
#[instruction(host_hash: [u8; 32])]
pub struct ObserveWeb<'info> {
    #[account(mut)]
    pub observer: Signer<'info>,
    #[account(mut)]
    pub market: Box<Account<'info, Market>>,
    #[account(
        init, payer = observer, space = 8 + WebProofRecord::INIT_SPACE,
        seeds = [WebProofRecord::SEED, market.key().as_ref()], bump,
    )]
    pub record: Box<Account<'info, WebProofRecord>>,
    /// The source's integrity record (host of the market's URL).
    #[account(
        init_if_needed, payer = observer, space = 8 + WebSource::INIT_SPACE,
        seeds = [WebSource::SEED, host_hash.as_ref()], bump,
    )]
    pub source: Box<Account<'info, WebSource>>,
    pub system_program: Program<'info, System>,
    // remaining_accounts: the Witness account of each signer, in signature order (writable)
}

pub fn observe_web<'info>(
    ctx: Context<'info, ObserveWeb<'info>>,
    host_hash_arg: [u8; 32],
    extracted: String,
    sightings: Vec<Sighting>,
) -> Result<()> {
    let clock = Clock::get()?;
    let market_key = ctx.accounts.market.key();
    let (url, check, witnesses, threshold, max_age) = match &ctx.accounts.market.rule {
        Rule::WebProof { url, check, witnesses, threshold, max_age_secs } => {
            (url.clone(), check.clone(), witnesses.clone(), *threshold, *max_age_secs)
        }
        _ => return err!(PredicantError::WrongRule),
    };
    let created_ts = {
        let m = &ctx.accounts.market;
        require!(m.status == status::TRADING && !m.has_observation, PredicantError::AlreadySettled);
        // A YES must be shown on-chain before close; afterwards the market is NO.
        require!(clock.unix_timestamp < m.close_ts, PredicantError::TradingClosed);
        m.created_ts
    };
    require!(extracted.len() <= 96, PredicantError::StatementMismatch);
    let host = url_host(&url).ok_or(PredicantError::BadRule)?;
    require!(host_hash(&host) == host_hash_arg, PredicantError::StatementMismatch);
    require!(sightings.len() <= witnesses.len(), PredicantError::NotEnoughWitnesses);
    require!(ctx.remaining_accounts.len() == sightings.len(), PredicantError::NotEnoughWitnesses);
    let age_limit = max_age.min(MAX_STATEMENT_AGE_SECS) as i64;

    let mut recorded: Vec<WitnessSighting> = Vec::with_capacity(sightings.len());
    let mut latest_fetch = i64::MIN;
    for (s, info) in sightings.iter().zip(ctx.remaining_accounts.iter()) {
        require!((200..300).contains(&s.http_status), PredicantError::CheckDidNotHold);
        // The witness's own clock may run slightly ahead; allow 30 s of skew.
        require!(
            s.fetched_at >= created_ts
                && s.fetched_at <= clock.unix_timestamp + 30
                && clock.unix_timestamp - s.fetched_at <= age_limit,
            PredicantError::StatementTooOld
        );
        // The statement this witness signed about its own fetch.
        let statement = WebStatement {
            version: 1,
            url: url.clone(),
            check: check.clone(),
            fetched_at: s.fetched_at,
            http_status: s.http_status,
            content_sha256: s.content_sha256,
            extracted: extracted.clone(),
            result: web_result::HOLDS,
        };
        let address = crypto::recover_address(&statement_digest(&statement)?, &s.signature)?;
        require!(witnesses.contains(&address), PredicantError::NotEnoughWitnesses);
        require!(recorded.iter().all(|r| r.address != address), PredicantError::NotEnoughWitnesses);
        let (want, _) = Pubkey::find_program_address(&[Witness::SEED, address.as_ref()], ctx.program_id);
        require_keys_eq!(info.key(), want, PredicantError::WitnessInactive);
        let mut w: Account<Witness> = Account::try_from(info)?;
        require!(w.active(), PredicantError::WitnessInactive);
        w.attestations = w.attestations.saturating_add(1);
        w.last_attested_slot = clock.slot;
        w.exit(ctx.program_id)?;
        latest_fetch = latest_fetch.max(s.fetched_at);
        recorded.push(WitnessSighting { address, sighting: *s });
    }
    require!(recorded.len() >= threshold as usize, PredicantError::NotEnoughWitnesses);

    let src = &mut ctx.accounts.source;
    if src.first_seen_slot == 0 {
        src.host = host.clone();
        src.bump = ctx.bumps.source;
        src.first_seen_slot = clock.slot;
    }
    src.last_seen_slot = clock.slot;
    src.proofs = src.proofs.saturating_add(1);
    src.sightings[web_result::HOLDS as usize] =
        src.sightings[web_result::HOLDS as usize].saturating_add(recorded.len() as u64);

    let r = &mut ctx.accounts.record;
    r.market = market_key;
    r.bump = ctx.bumps.record;
    r.extracted = extracted.clone();
    r.sightings = recorded.clone();
    r.posted_by = ctx.accounts.observer.key();
    r.posted_slot = clock.slot;
    r.posted_ts = clock.unix_timestamp;

    let m = &mut ctx.accounts.market;
    m.has_observation = true;
    m.obs_value = 1;
    m.obs_publish_time = latest_fetch;
    m.obs_slot = clock.slot;
    m.obs_by = ctx.accounts.observer.key();
    m.challenge_end_slot = clock.slot;
    m.status = status::OBSERVED;
    emit!(WebProven {
        market: market_key,
        url,
        fetched_at: latest_fetch,
        content_sha256: recorded[0].sighting.content_sha256,
        extracted,
        signers: recorded.iter().map(|r| r.address).collect(),
        by: m.obs_by,
    });
    Ok(())
}
