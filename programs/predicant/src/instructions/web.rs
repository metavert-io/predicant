//! Web-proof markets: witness evidence for an outcome, bonded challenges and
//! the re-check that decides them. No votes and no judges: signatures and
//! later evidence decide, by rules fixed when the market was created.

use anchor_lang::prelude::*;
use anchor_spl::token_interface::{Mint, TokenAccount, TokenInterface};

use crate::crypto;
use crate::errors::PredicantError;
use crate::events::*;
use crate::instructions::witness::statement_digest;
use crate::state::*;
use crate::util;

/// The most a statement may be older than the moment it is posted, whatever the rule says.
pub const MAX_STATEMENT_AGE_SECS: u32 = 600;
/// A witness's clock may run slightly ahead of the chain's.
pub const CLOCK_SKEW_SECS: i64 = 30;
/// Readings this close together describe the same moment.
pub const CONTRADICTION_WINDOW_SECS: i64 = 60;
/// After a challenge, fresh evidence may be posted for this long.
pub const RECHECK_SECS: i64 = 1_800;
/// Bonds: the larger of 10 whole collateral tokens and 2% of the vault.
pub const BOND_MIN_TOKENS: u64 = 10;
pub const BOND_VAULT_BPS: u64 = 200;

pub fn bond_amount(decimals: u8, vault: u64) -> u64 {
    let floor = BOND_MIN_TOKENS.saturating_mul(10u64.saturating_pow(decimals as u32));
    let share = ((vault as u128) * (BOND_VAULT_BPS as u128) / 10_000) as u64;
    floor.max(share)
}

/// How many listed witnesses a challenge needs: enough that a quorum of `k`
/// colluding witnesses can always be answered by the honest rest (n − k + 1),
/// and never more than a claim needs.
pub fn challenge_threshold(n: usize, k: u8) -> usize {
    (n + 1).saturating_sub(k as usize).clamp(1, k.max(1) as usize)
}

pub struct WebRule {
    pub url: String,
    pub check: WebCheck,
    pub witnesses: Vec<[u8; 20]>,
    pub threshold: u8,
    pub max_age: i64,
    pub grace: i64,
    pub mode: WebMode,
}

pub fn web_rule(m: &Market) -> Result<WebRule> {
    match &m.rule {
        Rule::WebProof { url, check, witnesses, threshold, max_age_secs, grace_secs, mode } => Ok(WebRule {
            url: url.clone(),
            check: check.clone(),
            witnesses: witnesses.clone(),
            threshold: *threshold,
            max_age: (*max_age_secs).min(MAX_STATEMENT_AGE_SECS) as i64,
            grace: *grace_secs as i64,
            mode: *mode,
        }),
        _ => err!(PredicantError::WrongRule),
    }
}

/// When `claim` evidence may be fetched, given the time it is posted.
/// Returns the inclusive window for `fetched_at`.
pub fn evidence_window(r: &WebRule, claim: u8, created_ts: i64, close_ts: i64, now: i64) -> Result<(i64, i64)> {
    let fresh = now - r.max_age;
    match (r.mode, claim) {
        (WebMode::FinalResult, web_result::HOLDS | web_result::DOES_NOT_HOLD) => {
            require!(now <= close_ts + r.grace, PredicantError::StatementTooOld);
            Ok((created_ts.max(fresh), now + CLOCK_SKEW_SECS))
        }
        (WebMode::BeforeDeadline, web_result::HOLDS) => {
            // Fetched before close, posted within max_age of fetching.
            Ok((created_ts.max(fresh), (close_ts - 1).min(now + CLOCK_SKEW_SECS)))
        }
        (WebMode::BeforeDeadline, web_result::DOES_NOT_HOLD) => {
            // After every YES reading has had its chance to be posted.
            require!(now >= close_ts + r.max_age, PredicantError::NotClosed);
            require!(now <= close_ts + r.grace, PredicantError::StatementTooOld);
            Ok((close_ts.max(fresh), now + CLOCK_SKEW_SECS))
        }
        _ => err!(PredicantError::StatementMismatch),
    }
}

/// Verify `sightings` as `expected` (HOLDS or DOES_NOT_HOLD) readings of the
/// market's URL and check, each fetched in [`fetched_min`, `fetched_max`] by a
/// distinct listed witness that can attest. Returns each signer with its
/// sighting and bumps the signers' attestation counters.
#[allow(clippy::too_many_arguments)]
fn verify_sightings<'info>(
    remaining: &'info [AccountInfo<'info>],
    program_id: &Pubkey,
    rule: &WebRule,
    sightings: &[Sighting],
    expected: u8,
    fetched_min: i64,
    fetched_max: i64,
    slot: u64,
) -> Result<Vec<WitnessSighting>> {
    require!(!sightings.is_empty(), PredicantError::NotEnoughWitnesses);
    require!(sightings.len() <= rule.witnesses.len(), PredicantError::NotEnoughWitnesses);
    require!(remaining.len() == sightings.len(), PredicantError::NotEnoughWitnesses);
    let mut recorded: Vec<WitnessSighting> = Vec::with_capacity(sightings.len());
    for (s, info) in sightings.iter().zip(remaining.iter()) {
        require!((200..300).contains(&s.http_status), PredicantError::CheckDidNotHold);
        require!(s.extracted.len() <= 96, PredicantError::StatementMismatch);
        require!(s.fetched_at >= fetched_min && s.fetched_at <= fetched_max, PredicantError::StatementTooOld);
        // The statement this witness signed about its own fetch.
        let statement = WebStatement {
            version: 2,
            url: rule.url.clone(),
            check: rule.check.clone(),
            fetched_at: s.fetched_at,
            http_status: s.http_status,
            content_sha256: s.content_sha256,
            extracted: s.extracted.clone(),
            result: expected,
        };
        let address = crypto::recover_address(&statement_digest(&statement)?, &s.signature)?;
        require!(rule.witnesses.contains(&address), PredicantError::NotEnoughWitnesses);
        require!(recorded.iter().all(|r| r.address != address), PredicantError::NotEnoughWitnesses);
        let (want, _) = Pubkey::find_program_address(&[Witness::SEED, address.as_ref()], program_id);
        require_keys_eq!(info.key(), want, PredicantError::WitnessInactive);
        let mut w: Account<Witness> = Account::try_from(info)?;
        require!(w.can_attest(), PredicantError::WitnessInactive);
        w.attestations = w.attestations.saturating_add(1);
        w.last_attested_slot = slot;
        w.exit(program_id)?;
        recorded.push(WitnessSighting { address, sighting: s.clone() });
    }
    Ok(recorded)
}

fn opposite(result: u8) -> u8 {
    if result == web_result::HOLDS { web_result::DOES_NOT_HOLD } else { web_result::HOLDS }
}

// ---------------------------------------------------------------- observe_web

#[derive(Accounts)]
#[instruction(host_hash: [u8; 32])]
pub struct ObserveWeb<'info> {
    #[account(mut)]
    pub observer: Signer<'info>,
    #[account(mut, has_one = collateral_mint)]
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
    pub collateral_mint: Box<InterfaceAccount<'info, Mint>>,
    /// Sizes the bond.
    #[account(seeds = [b"vault", market.key().as_ref()], bump)]
    pub vault: Box<InterfaceAccount<'info, TokenAccount>>,
    /// Holds the bond until settlement.
    #[account(mut, seeds = [b"escrow", market.key().as_ref()], bump)]
    pub escrow: Box<InterfaceAccount<'info, TokenAccount>>,
    #[account(mut, token::mint = collateral_mint, token::authority = observer)]
    pub observer_collateral: Box<InterfaceAccount<'info, TokenAccount>>,
    pub collateral_program: Interface<'info, TokenInterface>,
    pub system_program: Program<'info, System>,
    // remaining_accounts: the Witness account of each signer, in sighting order (writable)
}

/// Claim the outcome with witness evidence (`claim` HOLDS for YES,
/// DOES_NOT_HOLD for NO) within the window the market's mode allows, and lock
/// the claim bond. Trading stops; a challenge window follows.
pub fn observe_web<'info>(
    ctx: Context<'info, ObserveWeb<'info>>,
    host_hash_arg: [u8; 32],
    claim: u8,
    sightings: Vec<Sighting>,
) -> Result<()> {
    let clock = Clock::get()?;
    let now = clock.unix_timestamp;
    let market_key = ctx.accounts.market.key();
    let rule = web_rule(&ctx.accounts.market)?;
    let (created_ts, close_ts, challenge_slots) = {
        let m = &ctx.accounts.market;
        require!(m.status == status::TRADING && !m.has_observation, PredicantError::AlreadySettled);
        (m.created_ts, m.close_ts, m.challenge_slots)
    };
    let host = url_host(&rule.url).ok_or(PredicantError::BadRule)?;
    require!(host_hash(&host) == host_hash_arg, PredicantError::StatementMismatch);
    let (fetched_min, fetched_max) = evidence_window(&rule, claim, created_ts, close_ts, now)?;
    let recorded = verify_sightings(
        ctx.remaining_accounts, ctx.program_id, &rule, &sightings, claim, fetched_min, fetched_max, clock.slot,
    )?;
    require!(recorded.len() >= rule.threshold as usize, PredicantError::NotEnoughWitnesses);

    let bond = bond_amount(ctx.accounts.collateral_mint.decimals, ctx.accounts.vault.amount);
    util::transfer(
        &ctx.accounts.collateral_program.to_account_info(),
        &ctx.accounts.observer_collateral.to_account_info(),
        &ctx.accounts.collateral_mint.to_account_info(),
        &ctx.accounts.escrow.to_account_info(),
        &ctx.accounts.observer.to_account_info(),
        bond,
        ctx.accounts.collateral_mint.decimals,
        &[],
    )?;

    let src = &mut ctx.accounts.source;
    if src.first_seen_slot == 0 {
        src.host = host.clone();
        src.bump = ctx.bumps.source;
        src.first_seen_slot = clock.slot;
    }
    src.last_seen_slot = clock.slot;
    src.sightings[claim as usize] = src.sightings[claim as usize].saturating_add(recorded.len() as u64);

    let latest = recorded.iter().map(|r| r.sighting.fetched_at).max().unwrap_or(now);
    let r = &mut ctx.accounts.record;
    r.market = market_key;
    r.bump = ctx.bumps.record;
    r.claim = claim;
    r.claim_bond = bond;
    r.sightings = recorded.clone();
    r.posted_by = ctx.accounts.observer.key();
    r.posted_slot = clock.slot;
    r.posted_ts = now;

    let m = &mut ctx.accounts.market;
    m.escrow_reserved = m.escrow_reserved.checked_add(bond).ok_or(PredicantError::Overflow)?;
    m.has_observation = true;
    m.obs_value = if claim == web_result::HOLDS { 1 } else { 2 };
    m.obs_publish_time = latest;
    m.obs_slot = clock.slot;
    m.obs_by = ctx.accounts.observer.key();
    m.challenge_end_slot = clock.slot + challenge_slots as u64;
    m.status = status::OBSERVED;
    emit!(WebProven {
        market: market_key,
        url: rule.url,
        fetched_at: latest,
        content_sha256: recorded[0].sighting.content_sha256,
        extracted: recorded[0].sighting.extracted.clone(),
        signers: recorded.iter().map(|r| r.address).collect(),
        by: m.obs_by,
    });
    Ok(())
}

// ---------------------------------------------------------------- contradict_web

#[derive(Accounts)]
#[instruction(host_hash: [u8; 32])]
pub struct ContradictWeb<'info> {
    #[account(mut)]
    pub challenger: Signer<'info>,
    #[account(mut, has_one = collateral_mint)]
    pub market: Box<Account<'info, Market>>,
    #[account(mut, seeds = [WebProofRecord::SEED, market.key().as_ref()], bump = record.bump)]
    pub record: Box<Account<'info, WebProofRecord>>,
    #[account(mut, seeds = [WebSource::SEED, host_hash.as_ref()], bump = source.bump)]
    pub source: Box<Account<'info, WebSource>>,
    pub collateral_mint: Box<InterfaceAccount<'info, Mint>>,
    #[account(mut, seeds = [b"escrow", market.key().as_ref()], bump)]
    pub escrow: Box<InterfaceAccount<'info, TokenAccount>>,
    #[account(mut, token::mint = collateral_mint, token::authority = challenger)]
    pub challenger_collateral: Box<InterfaceAccount<'info, TokenAccount>>,
    pub collateral_program: Interface<'info, TokenInterface>,
    // remaining_accounts: the Witness account of each signer, in sighting order (writable)
}

/// During the challenge window, show that enough listed witnesses (n − k + 1,
/// so a colluding quorum can always be answered) saw the opposite within a
/// minute of the claim's readings, and lock a bond equal to the claimant's.
/// That opens a re-check period.
pub fn contradict_web<'info>(
    ctx: Context<'info, ContradictWeb<'info>>,
    _host_hash: [u8; 32],
    sightings: Vec<Sighting>,
) -> Result<()> {
    let clock = Clock::get()?;
    let rule = web_rule(&ctx.accounts.market)?;
    {
        let m = &ctx.accounts.market;
        require!(m.status == status::OBSERVED && m.has_observation, PredicantError::WrongPhase);
        require!(clock.slot < m.challenge_end_slot, PredicantError::WrongPhase);
    }
    let rec = &ctx.accounts.record;
    require!(!rec.challenged, PredicantError::AlreadySettled);
    let lo = rec.sightings.iter().map(|s| s.sighting.fetched_at).min().unwrap_or(0) - CONTRADICTION_WINDOW_SECS;
    let hi = rec.sightings.iter().map(|s| s.sighting.fetched_at).max().unwrap_or(0) + CONTRADICTION_WINDOW_SECS;
    let (claim, bond) = (rec.claim, rec.claim_bond);
    let recorded = verify_sightings(
        ctx.remaining_accounts, ctx.program_id, &rule, &sightings, opposite(claim), lo, hi, clock.slot,
    )?;
    require!(
        recorded.len() >= challenge_threshold(rule.witnesses.len(), rule.threshold),
        PredicantError::NotEnoughWitnesses
    );
    util::transfer(
        &ctx.accounts.collateral_program.to_account_info(),
        &ctx.accounts.challenger_collateral.to_account_info(),
        &ctx.accounts.collateral_mint.to_account_info(),
        &ctx.accounts.escrow.to_account_info(),
        &ctx.accounts.challenger.to_account_info(),
        bond,
        ctx.accounts.collateral_mint.decimals,
        &[],
    )?;
    let now = clock.unix_timestamp;
    let r = &mut ctx.accounts.record;
    r.challenged = true;
    r.challenger = ctx.accounts.challenger.key();
    r.challenge_bond = bond;
    r.challenged_ts = now;
    r.recheck_end_ts = now + RECHECK_SECS;
    r.challenge_sightings = recorded.clone();
    let s = &mut ctx.accounts.source;
    s.disagreements = s.disagreements.saturating_add(1);
    s.last_seen_slot = clock.slot;
    let m = &mut ctx.accounts.market;
    m.escrow_reserved = m.escrow_reserved.checked_add(bond).ok_or(PredicantError::Overflow)?;
    emit!(SourceDisagreement {
        source: s.key(),
        host: s.host.clone(),
        witness_a: r.sightings.first().map(|x| x.address).unwrap_or_default(),
        witness_b: recorded[0].address,
    });
    emit!(WebChallenged { market: m.key(), challenger: r.challenger, bond, recheck_end_ts: r.recheck_end_ts });
    Ok(())
}

// ---------------------------------------------------------------- recheck_web

#[derive(Accounts)]
#[instruction(host_hash: [u8; 32])]
pub struct RecheckWeb<'info> {
    pub poster: Signer<'info>,
    pub market: Box<Account<'info, Market>>,
    #[account(mut, seeds = [WebProofRecord::SEED, market.key().as_ref()], bump = record.bump)]
    pub record: Box<Account<'info, WebProofRecord>>,
    #[account(mut, seeds = [WebSource::SEED, host_hash.as_ref()], bump = source.bump)]
    pub source: Box<Account<'info, WebSource>>,
    // remaining_accounts: the Witness account of each signer, in sighting order (writable)
}

/// During the re-check period, post fresh evidence (fetched after the
/// challenge) agreeing with the claim (`result` = the claim) or with the
/// challenge, from as many listed witnesses as that side needed the first
/// time. Either side can be shown once; settlement reads which were.
pub fn recheck_web<'info>(
    ctx: Context<'info, RecheckWeb<'info>>,
    _host_hash: [u8; 32],
    result: u8,
    sightings: Vec<Sighting>,
) -> Result<()> {
    let clock = Clock::get()?;
    let now = clock.unix_timestamp;
    let rule = web_rule(&ctx.accounts.market)?;
    require!(ctx.accounts.market.status == status::OBSERVED, PredicantError::WrongPhase);
    let rec = &ctx.accounts.record;
    require!(rec.challenged && now < rec.recheck_end_ts, PredicantError::WrongPhase);
    require!(result == web_result::HOLDS || result == web_result::DOES_NOT_HOLD, PredicantError::StatementMismatch);
    let agrees_with_claim = result == rec.claim;
    require!(
        if agrees_with_claim { !rec.recheck_claim } else { !rec.recheck_challenge },
        PredicantError::AlreadySettled
    );
    let needed = if agrees_with_claim {
        rule.threshold as usize
    } else {
        challenge_threshold(rule.witnesses.len(), rule.threshold)
    };
    let fresh_from = rec.challenged_ts + 1;
    let recorded = verify_sightings(
        ctx.remaining_accounts, ctx.program_id, &rule, &sightings, result, fresh_from, now + CLOCK_SKEW_SECS,
        clock.slot,
    )?;
    require!(recorded.len() >= needed, PredicantError::NotEnoughWitnesses);
    let r = &mut ctx.accounts.record;
    if agrees_with_claim {
        r.recheck_claim = true;
    } else {
        r.recheck_challenge = true;
    }
    let s = &mut ctx.accounts.source;
    s.sightings[result as usize] = s.sightings[result as usize].saturating_add(recorded.len() as u64);
    if !agrees_with_claim {
        // Later fetches no longer show what the claim showed.
        s.retractions = s.retractions.saturating_add(1);
    }
    s.last_seen_slot = clock.slot;
    emit!(WebRechecked {
        market: ctx.accounts.market.key(),
        result,
        agrees_with_claim,
        extracted: recorded[0].sighting.extracted.clone(),
        signers: recorded.iter().map(|x| x.address).collect(),
        by: ctx.accounts.poster.key(),
    });
    Ok(())
}

// ---------------------------------------------------------------- settlement

/// How a web-proof market settles from its record, and where the bonds go.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WebSettlement {
    pub outcome: u8,
    /// Who receives the keeper bounty (`Pubkey::default()`: whoever settles).
    pub bounty_owner: Pubkey,
    pub to_claimant: u64,
    pub to_challenger: u64,
}

pub fn web_settlement(r: &WebProofRecord, now: i64) -> Result<WebSettlement> {
    let claim_outcome = if r.claim == web_result::HOLDS { outcome::YES } else { outcome::NO };
    let s = |outcome, bounty_owner, to_claimant, to_challenger| WebSettlement {
        outcome,
        bounty_owner,
        to_claimant,
        to_challenger,
    };
    if !r.challenged {
        return Ok(s(claim_outcome, r.posted_by, r.claim_bond, 0));
    }
    require!(now >= r.recheck_end_ts, PredicantError::ChallengeWindowOpen);
    Ok(match (r.recheck_claim, r.recheck_challenge) {
        // The source settled back to the claim: the challenge was noise, and
        // the challenger's bond goes to the claimant.
        (true, false) => s(claim_outcome, r.posted_by, r.claim_bond + r.challenge_bond, 0),
        // The source now shows what the challenger saw: it changed its answer,
        // so it decides nothing. Nobody is shown to have lied: both bonds back.
        // Nothing readable, or both sides again: the same.
        _ => s(outcome::INVALID, Pubkey::default(), r.claim_bond, r.challenge_bond),
    })
}

// ---------------------------------------------------------------- collect_bond

#[derive(Accounts)]
pub struct CollectBond<'info> {
    pub owner: Signer<'info>,
    #[account(mut, has_one = collateral_mint)]
    pub market: Box<Account<'info, Market>>,
    #[account(mut, seeds = [WebProofRecord::SEED, market.key().as_ref()], bump = record.bump)]
    pub record: Box<Account<'info, WebProofRecord>>,
    pub collateral_mint: Box<InterfaceAccount<'info, Mint>>,
    #[account(mut, seeds = [b"escrow", market.key().as_ref()], bump)]
    pub escrow: Box<InterfaceAccount<'info, TokenAccount>>,
    #[account(mut, token::mint = collateral_mint, token::authority = owner)]
    pub owner_collateral: Box<InterfaceAccount<'info, TokenAccount>>,
    pub collateral_program: Interface<'info, TokenInterface>,
}

/// After settlement, the claimant and the challenger collect what they're owed.
pub fn collect_bond(ctx: Context<CollectBond>) -> Result<()> {
    require!(ctx.accounts.market.status == status::SETTLED, PredicantError::NotSettled);
    let owner = ctx.accounts.owner.key();
    let r = &mut ctx.accounts.record;
    let mut amount = 0u64;
    if owner == r.posted_by {
        amount += r.owed_claimant;
        r.owed_claimant = 0;
    }
    if r.challenged && owner == r.challenger {
        amount += r.owed_challenger;
        r.owed_challenger = 0;
    }
    require!(amount > 0, PredicantError::NothingToClaim);
    let m = &mut ctx.accounts.market;
    m.escrow_reserved = m.escrow_reserved.checked_sub(amount).ok_or(PredicantError::Overflow)?;
    let m = &ctx.accounts.market;
    let bump = [m.bump];
    let seeds = m.signer_seeds(&bump);
    let signer: &[&[&[u8]]] = &[&seeds];
    util::transfer(
        &ctx.accounts.collateral_program.to_account_info(),
        &ctx.accounts.escrow.to_account_info(),
        &ctx.accounts.collateral_mint.to_account_info(),
        &ctx.accounts.owner_collateral.to_account_info(),
        &ctx.accounts.market.to_account_info(),
        amount,
        ctx.accounts.collateral_mint.decimals,
        signer,
    )?;
    emit!(BondCollected { market: ctx.accounts.market.key(), owner, amount });
    Ok(())
}
