//! Web-proof markets: witness evidence for an outcome, challenges and
//! witness pay. No discretionary adjudication: outcomes follow from signatures
//! by the witnesses listed when the market was created, under a declared
//! fault tolerance.
//!
//! Thresholds (BFT-style): a market lists n witnesses and tolerates f faulty
//! ones, with n ≥ 3f + 1. A claim needs n − f signatures of one result; a
//! challenge needs f + 1 signatures of the opposite result and settles the
//! market INVALID. With at most f faulty witnesses, a false claim can't gather
//! n − f signatures, faulty witnesses alone can't veto (f + 1 dissenters
//! include an honest one), and they can't block a claim by staying silent
//! (n − f honest witnesses remain).
//!
//! Which readings can challenge a claim depends on the question:
//! - Final result: the page's final answer doesn't change, so f + 1 opposite
//!   readings of any listed source from around the claim (a minute either
//!   side of its readings, through a minute after it was posted) put it in
//!   doubt.
//! - Before the deadline, NO: f + 1 readings that the condition held on any
//!   listed source before close mean an honest witness saw it hold.
//! - Before the deadline, YES: nothing. n − f readings already show the
//!   condition held at that moment; a reading from another moment or another
//!   source can't undo it (a condition can stop holding, and sources update at
//!   different times). Requiring several sources is how a creator guards
//!   against one source being wrong.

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
/// After close + grace, how long witnesses may still be paid before the
/// creator can take back the unspent witness budget.
pub const WITNESS_PAY_WINDOW_SECS: i64 = 86_400;
/// Before-deadline markets: a reading fetched while orders could still be
/// placed must be posted within this many seconds of its fetch, and a batch
/// that fills may clear only once this long has passed since its last order
/// (`clear_batch`). Together they make the refund rule hold for every
/// batch: evidence posted after a batch cleared was fetched after that
/// batch's last order, so nobody can fetch a YES reading, buy, let the batch
/// clear and only then post it.
pub const LIVE_POST_SECS: i64 = 30;

/// Faults a market with `n` witnesses and claim threshold `k` tolerates (f = n − k).
pub fn fault_tolerance(n: usize, k: u8) -> usize {
    n.saturating_sub(k as usize)
}

/// Opposite readings a challenge needs: f + 1.
pub fn challenge_threshold(n: usize, k: u8) -> usize {
    fault_tolerance(n, k) + 1
}

pub struct WebRule {
    /// The source in use (see `with_source`); the first listed by default.
    pub url: String,
    pub check: WebCheck,
    pub sources: Vec<SourceSpec>,
    pub sources_needed: u8,
    pub witnesses: Vec<[u8; 20]>,
    pub threshold: u8,
    pub max_age: i64,
    pub grace: i64,
    pub mode: WebMode,
    pub observe_after: i64,
}

pub fn web_rule(m: &Market) -> Result<WebRule> {
    match &m.rule {
        Rule::WebProof { sources, sources_needed, witnesses, threshold, max_age_secs, grace_secs, mode, observe_after } => {
            let first = sources.first().ok_or(PredicantError::BadRule)?;
            Ok(WebRule {
                url: first.url.clone(),
                check: first.check.clone(),
                sources: sources.clone(),
                sources_needed: *sources_needed,
                witnesses: witnesses.clone(),
                threshold: *threshold,
                max_age: (*max_age_secs).min(MAX_STATEMENT_AGE_SECS) as i64,
                grace: *grace_secs as i64,
                mode: *mode,
                observe_after: *observe_after,
            })
        }
        _ => err!(PredicantError::WrongRule),
    }
}

impl WebRule {
    /// The same rule, reading listed source `i`.
    pub fn with_source(&self, i: u8) -> Result<WebRule> {
        let src = self.sources.get(i as usize).ok_or(PredicantError::BadRule)?;
        Ok(WebRule {
            url: src.url.clone(),
            check: src.check.clone(),
            sources: self.sources.clone(),
            sources_needed: self.sources_needed,
            witnesses: self.witnesses.clone(),
            threshold: self.threshold,
            max_age: self.max_age,
            grace: self.grace,
            mode: self.mode,
            observe_after: self.observe_after,
        })
    }
}

/// When `claim` evidence may be fetched, given the time it is posted.
/// Returns the inclusive window for `fetched_at`.
pub fn evidence_window(r: &WebRule, claim: u8, created_ts: i64, close_ts: i64, now: i64) -> Result<(i64, i64)> {
    let fresh = now - r.max_age;
    let earliest = created_ts.max(r.observe_after).max(fresh);
    match (r.mode, claim) {
        (WebMode::FinalResult, web_result::HOLDS | web_result::DOES_NOT_HOLD) => {
            require!(now <= close_ts + r.grace, PredicantError::StatementTooOld);
            Ok((earliest, now + CLOCK_SKEW_SECS))
        }
        (WebMode::BeforeDeadline, web_result::HOLDS) => {
            // Fetched before close, posted within max_age of fetching.
            Ok((earliest, (close_ts - 1).min(now + CLOCK_SKEW_SECS)))
        }
        (WebMode::BeforeDeadline, web_result::DOES_NOT_HOLD) => {
            // After every YES reading has had its chance to be posted.
            require!(now >= close_ts + r.max_age, PredicantError::NotClosed);
            require!(now <= close_ts + r.grace, PredicantError::StatementTooOld);
            Ok((close_ts.max(fresh).max(r.observe_after), now + CLOCK_SKEW_SECS))
        }
        _ => err!(PredicantError::StatementMismatch),
    }
}

/// Before-deadline markets: the moment from which no order can have been
/// placed, as seen by an evidence post. Orders need `now < trading_end`; the
/// first post stops trading, so for a later post no order came after the
/// second of the first post (`first_posted_ts`, None for the first post).
pub fn orders_end(trading_end: i64, first_posted_ts: Option<i64>) -> i64 {
    match first_posted_ts {
        Some(t) => trading_end.min(t.saturating_add(1)),
        None => trading_end,
    }
}

/// Before-deadline markets: whether a reading fetched at `fetched_at` may be
/// posted at `now`. One fetched while orders could still be placed (before
/// `orders_end`) must be at most `LIVE_POST_SECS` old; one fetched after
/// keeps the rule's usual `max_age` (checked by `evidence_window`).
pub fn live_post_ok(fetched_at: i64, orders_end: i64, now: i64) -> bool {
    fetched_at >= orders_end || fetched_at >= now - LIVE_POST_SECS
}

/// When readings that contradict a posted claim may have been fetched (see
/// the module notes), or None when the claim can't be challenged: never
/// before the market was created or before `observe_after`, and never in the
/// future. `completed_ts` is when the claim was completed (0 = unknown).
#[allow(clippy::too_many_arguments)]
pub fn challenge_window(
    r: &WebRule,
    claim: u8,
    claim_first: i64,
    claim_last: i64,
    completed_ts: i64,
    created_ts: i64,
    close_ts: i64,
    now: i64,
) -> Option<(i64, i64)> {
    let (lo, hi) = match (r.mode, claim) {
        (WebMode::BeforeDeadline, web_result::HOLDS) => return None,
        // The condition held at some moment before close.
        (WebMode::BeforeDeadline, _) => (i64::MIN, close_ts - 1),
        // The same final answer, read around the claim; through a minute after
        // it was posted, so posting old readings late can't shut out fresh ones.
        _ => (claim_first - CONTRADICTION_WINDOW_SECS, claim_last.max(completed_ts) + CONTRADICTION_WINDOW_SECS),
    };
    Some((lo.max(created_ts).max(r.observe_after), hi.min(now + CLOCK_SKEW_SECS)))
}

/// Whether evidence from this market moves its sources' public records. Only
/// panels that tolerate a faulty witness count, so nobody can build (or
/// damage) a source's record with markets whose only witnesses they run.
pub fn counts_for_record(r: &WebRule) -> bool {
    fault_tolerance(r.witnesses.len(), r.threshold) >= 1
}

/// The fetch time a claim's readings support despite f faulty witnesses: the
/// (f + 1)-th earliest. One faulty witness can't backdate it.
pub fn supported_fetch_time(r: &WebRule, recorded: &[WitnessSighting]) -> i64 {
    let mut t: Vec<i64> = recorded.iter().map(|w| w.sighting.fetched_at).collect();
    t.sort_unstable();
    let f = fault_tolerance(r.witnesses.len(), r.threshold);
    t.get(f).or(t.last()).copied().unwrap_or(0)
}

fn statement_of(rule: &WebRule, s: &Sighting, result: u8) -> WebStatement {
    WebStatement {
        version: 2,
        url: rule.url.clone(),
        check: rule.check.clone(),
        fetched_at: s.fetched_at,
        http_status: s.http_status,
        content_sha256: s.content_sha256,
        extracted: s.extracted.clone(),
        result,
    }
}

/// Verify `sightings` as `expected` (HOLDS or DOES_NOT_HOLD) readings of the
/// market's URL and check, each fetched in [`fetched_min`, `fetched_max`] by a
/// distinct listed witness that can attest. Returns each signer with its
/// sighting and bumps the signers' attestation counters.
#[allow(clippy::too_many_arguments)]
pub(crate) fn verify_sightings<'info>(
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
        require!(s.extracted.len() <= 64, PredicantError::StatementMismatch);
        require!(s.fetched_at >= fetched_min && s.fetched_at <= fetched_max, PredicantError::StatementTooOld);
        let address = crypto::recover_address(&statement_digest(&statement_of(rule, s, expected))?, &s.signature)?;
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

fn check_host(rule: &WebRule, host_hash_arg: &[u8; 32]) -> Result<String> {
    let host = url_host(&rule.url).ok_or(PredicantError::BadRule)?;
    require!(host_hash(&host) == *host_hash_arg, PredicantError::StatementMismatch);
    Ok(host)
}

// ---------------------------------------------------------------- observe_web

#[derive(Accounts)]
#[instruction(host_hash: [u8; 32])]
pub struct ObserveWeb<'info> {
    #[account(mut)]
    pub observer: Signer<'info>,
    #[account(mut)]
    pub market: Box<Account<'info, Market>>,
    #[account(
        init_if_needed, payer = observer, space = 8 + WebProofRecord::INIT_SPACE,
        seeds = [WebProofRecord::SEED, market.key().as_ref()], bump,
    )]
    pub record: Box<Account<'info, WebProofRecord>>,
    /// The source's integrity record (host of the posted source's URL).
    #[account(
        init_if_needed, payer = observer, space = 8 + WebSource::INIT_SPACE,
        seeds = [WebSource::SEED, host_hash.as_ref()], bump,
    )]
    pub source: Box<Account<'info, WebSource>>,
    pub system_program: Program<'info, System>,
    // remaining_accounts: the Witness account of each signer, in sighting order (writable)
}

/// Claim the outcome with n − f witnesses' readings of listed source `source`
/// (`claim` HOLDS for YES, DOES_NOT_HOLD for NO) within the window the
/// market's mode allows. The first post stops trading. Once `sources_needed`
/// different sources have each shown the same claim, the challenge window
/// starts; until then more sources may be posted.
pub fn observe_web<'info>(
    ctx: Context<'info, ObserveWeb<'info>>,
    host_hash_arg: [u8; 32],
    source: u8,
    claim: u8,
    sightings: Vec<Sighting>,
) -> Result<()> {
    let clock = Clock::get()?;
    let now = clock.unix_timestamp;
    let market_key = ctx.accounts.market.key();
    let rule = web_rule(&ctx.accounts.market)?.with_source(source)?;
    let first_post = !ctx.accounts.market.has_observation;
    let (created_ts, close_ts, challenge_slots, trading_end) = {
        let m = &ctx.accounts.market;
        if first_post {
            require!(m.opened && m.status == status::TRADING, PredicantError::AlreadySettled);
        } else {
            require!(m.status == status::OBSERVED, PredicantError::AlreadySettled);
        }
        (m.created_ts, m.close_ts, m.challenge_slots, m.trading_end())
    };
    if !first_post {
        let r = &ctx.accounts.record;
        require!(!r.complete && !r.challenged, PredicantError::AlreadySettled);
        require!(r.claim == claim, PredicantError::StatementMismatch);
        require!(r.evidence.iter().all(|e| e.source != source), PredicantError::StatementMismatch);
    }
    let host = check_host(&rule, &host_hash_arg)?;
    let (fetched_min, fetched_max) = evidence_window(&rule, claim, created_ts, close_ts, now)?;
    // Exactly n − f readings: enough to decide, and what the record has room for.
    require!(sightings.len() == rule.threshold as usize, PredicantError::NotEnoughWitnesses);
    let recorded = verify_sightings(
        ctx.remaining_accounts, ctx.program_id, &rule, &sightings, claim, fetched_min, fetched_max, clock.slot,
    )?;
    if rule.mode == WebMode::BeforeDeadline {
        // Readings from while orders could still be placed are posted live,
        // so no batch can clear between their fetch and their post (see
        // LIVE_POST_SECS and clear_batch).
        let first_posted = if first_post { None } else { Some(ctx.accounts.record.posted_ts) };
        let end = orders_end(trading_end, first_posted);
        require!(
            sightings.iter().all(|s| live_post_ok(s.fetched_at, end, now)),
            PredicantError::EvidenceTooOldWhileTrading
        );
    }

    let src = &mut ctx.accounts.source;
    if src.first_seen_slot == 0 {
        src.host = host;
        src.bump = ctx.bumps.source;
        src.first_seen_slot = clock.slot;
    }
    src.last_seen_slot = clock.slot;
    if counts_for_record(&rule) {
        src.sightings[claim as usize] = src.sightings[claim as usize].saturating_add(recorded.len() as u64);
        if claim == web_result::HOLDS {
            src.proofs = src.proofs.saturating_add(1);
        }
    }

    let latest = recorded.iter().map(|r| r.sighting.fetched_at).max().unwrap_or(now);
    // Orders placed at or after this are refunded (see clear_batch): a batch
    // still uncleared now is judged against it when it clears, and in a
    // before-deadline market no batch with an order at or after it has
    // cleared yet (LIVE_POST_SECS). In a final-result market with
    // observe_after (required since it was added) trading has ended before
    // any reading can count (state::trading_end).
    let cutoff = supported_fetch_time(&rule, &recorded).max(1);
    let r = &mut ctx.accounts.record;
    if first_post {
        r.market = market_key;
        r.bump = ctx.bumps.record;
        r.claim = claim;
        r.posted_by = ctx.accounts.observer.key();
        r.posted_slot = clock.slot;
        r.posted_ts = now;
    }
    r.evidence.push(SourceEvidence { source, sightings: recorded.clone() });
    let became_complete = r.evidence.len() >= rule.sources_needed as usize;
    r.complete = became_complete;
    if became_complete {
        r.completed_ts = now;
    }

    let m = &mut ctx.accounts.market;
    if first_post {
        m.has_observation = true;
        m.obs_first_fetched = cutoff;
        m.obs_value = if claim == web_result::HOLDS { 1 } else { 2 };
        m.obs_slot = clock.slot;
        m.obs_by = ctx.accounts.observer.key();
        m.status = status::OBSERVED;
        m.challenge_end_slot = u64::MAX;
    } else {
        m.obs_first_fetched = m.obs_first_fetched.min(cutoff);
    }
    m.obs_publish_time = m.obs_publish_time.max(latest);
    if became_complete {
        // A before-deadline YES can't be challenged (see the module notes).
        let unchallengeable = rule.mode == WebMode::BeforeDeadline && claim == web_result::HOLDS;
        m.challenge_end_slot = if unchallengeable { clock.slot } else { clock.slot + challenge_slots as u64 };
    }
    emit!(WebProven {
        market: market_key,
        source,
        url: rule.url,
        fetched_at: latest,
        content_sha256: recorded[0].sighting.content_sha256,
        extracted: recorded[0].sighting.extracted.clone(),
        signers: recorded.iter().map(|r| r.address).collect(),
        by: ctx.accounts.observer.key(),
        complete: became_complete,
    });
    Ok(())
}

// ---------------------------------------------------------------- contradict_web

#[derive(Accounts)]
#[instruction(host_hash: [u8; 32])]
pub struct ContradictWeb<'info> {
    #[account(mut)]
    pub challenger: Signer<'info>,
    #[account(mut)]
    pub market: Box<Account<'info, Market>>,
    #[account(mut, seeds = [WebProofRecord::SEED, market.key().as_ref()], bump = record.bump)]
    pub record: Box<Account<'info, WebProofRecord>>,
    /// The challenged source's integrity record; created here if no market has
    /// used this host yet.
    #[account(
        init_if_needed, payer = challenger, space = 8 + WebSource::INIT_SPACE,
        seeds = [WebSource::SEED, host_hash.as_ref()], bump,
    )]
    pub source: Box<Account<'info, WebSource>>,
    pub system_program: Program<'info, System>,
    // remaining_accounts: the Witness account of each signer, in sighting order (writable)
}

/// Before the challenge window ends, show that f + 1 listed witnesses saw
/// the opposite on listed source `source` when the market's question says it
/// matters (see `challenge_window`). At least one of them is honest, so the
/// sources (or the claim) are in doubt: the market will settle INVALID.
/// Nothing is forfeited.
pub fn contradict_web<'info>(
    ctx: Context<'info, ContradictWeb<'info>>,
    host_hash_arg: [u8; 32],
    source: u8,
    sightings: Vec<Sighting>,
) -> Result<()> {
    let clock = Clock::get()?;
    let rule = web_rule(&ctx.accounts.market)?.with_source(source)?;
    let host = check_host(&rule, &host_hash_arg)?;
    {
        let m = &ctx.accounts.market;
        require!(m.status == status::OBSERVED && m.has_observation, PredicantError::WrongPhase);
    }
    let rec = &ctx.accounts.record;
    require!(!rec.challenged, PredicantError::AlreadySettled);
    let claim = rec.claim;
    let (first, last) = rec.fetched_span().unwrap_or((0, 0));
    let claimed_here = rec.evidence.iter().any(|e| e.source == source);
    // Whether this claim can be challenged at all comes first, so a
    // before-deadline YES says so rather than "window closed".
    let (lo, hi) = {
        let m = &ctx.accounts.market;
        challenge_window(&rule, claim, first, last, rec.completed_ts, m.created_ts, m.close_ts, clock.unix_timestamp)
            .ok_or(PredicantError::NotChallengeable)?
    };
    require!(clock.slot < ctx.accounts.market.challenge_end_slot, PredicantError::WrongPhase);
    let recorded = verify_sightings(
        ctx.remaining_accounts, ctx.program_id, &rule, &sightings, opposite(claim), lo, hi, clock.slot,
    )?;
    require!(
        recorded.len() >= challenge_threshold(rule.witnesses.len(), rule.threshold),
        PredicantError::NotEnoughWitnesses
    );
    let now = clock.unix_timestamp;
    let r = &mut ctx.accounts.record;
    r.challenged = true;
    r.challenger = ctx.accounts.challenger.key();
    r.challenged_ts = now;
    r.challenge_source = source;
    r.challenge_sightings = recorded.clone();
    let s = &mut ctx.accounts.source;
    if s.first_seen_slot == 0 {
        s.host = host;
        s.bump = ctx.bumps.source;
        s.first_seen_slot = clock.slot;
    }
    if counts_for_record(&rule) {
        s.disagreements = s.disagreements.saturating_add(1);
        if claim == web_result::HOLDS && claimed_here {
            s.proofs = s.proofs.saturating_sub(1);
        }
    }
    s.last_seen_slot = clock.slot;
    let m = &mut ctx.accounts.market;
    m.obs_value = 3; // contradicted: INVALID at settlement
    if m.challenge_end_slot == u64::MAX {
        // Contradicted before enough sources agreed: settled INVALID now.
        m.challenge_end_slot = clock.slot;
    }
    emit!(SourceDisagreement {
        source: s.key(),
        host: s.host.clone(),
        witness_a: r.evidence.first().and_then(|e| e.sightings.first()).map(|x| x.address).unwrap_or_default(),
        witness_b: recorded[0].address,
    });
    emit!(WebChallenged { market: m.key(), challenger: r.challenger });
    Ok(())
}

// ---------------------------------------------------------------- settlement

/// How a web-proof market settles from its record.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WebSettlement {
    pub outcome: u8,
    /// Who receives the keeper bounty: the claimant, or the challenger who
    /// showed the claim in doubt.
    pub bounty_owner: Pubkey,
}

pub fn web_settlement(r: &WebProofRecord) -> WebSettlement {
    if r.challenged {
        return WebSettlement { outcome: outcome::INVALID, bounty_owner: r.challenger };
    }
    if !r.complete {
        // Not enough sources agreed in time: nobody showed the outcome. The
        // bounty goes to whoever settles (Pubkey::default() = the settler).
        return WebSettlement { outcome: outcome::INVALID, bounty_owner: Pubkey::default() };
    }
    let outcome = if r.claim == web_result::HOLDS { outcome::YES } else { outcome::NO };
    WebSettlement { outcome, bounty_owner: r.posted_by }
}

// ---------------------------------------------------------------- pay_witness

#[derive(Accounts)]
#[instruction(address: [u8; 20])]
pub struct PayWitness<'info> {
    /// Anyone may submit a witness's reading on its behalf.
    #[account(mut)]
    pub submitter: Signer<'info>,
    #[account(mut, has_one = collateral_mint)]
    pub market: Box<Account<'info, Market>>,
    #[account(seeds = [Witness::SEED, address.as_ref()], bump = witness.bump)]
    pub witness: Box<Account<'info, Witness>>,
    /// One payment per witness per market.
    #[account(
        init, payer = submitter, space = 8 + Receipt::INIT_SPACE,
        seeds = [Receipt::SEED, b"witness-pay", market.key().as_ref(), address.as_ref()], bump,
    )]
    pub receipt: Box<Account<'info, Receipt>>,
    pub collateral_mint: Box<InterfaceAccount<'info, Mint>>,
    #[account(mut, seeds = [b"escrow", market.key().as_ref()], bump)]
    pub escrow: Box<InterfaceAccount<'info, TokenAccount>>,
    /// Paid to the witness's operator, never to the submitter.
    #[account(mut, token::mint = collateral_mint, token::authority = witness.operator)]
    pub operator_collateral: Box<InterfaceAccount<'info, TokenAccount>>,
    pub collateral_program: Interface<'info, TokenInterface>,
    pub system_program: Program<'info, System>,
}

/// Pay a listed witness its fixed fee for one signed reading of one of this
/// market's sources (`source`), of any result (a failed fetch included), fetched between
/// the start of the observation period and close + grace. This pays for the
/// service of reporting; it is not evidence and doesn't touch the outcome.
pub fn pay_witness(ctx: Context<PayWitness>, address: [u8; 20], result: u8, sighting: Sighting, source: u8) -> Result<()> {
    let clock = Clock::get()?;
    let rule = web_rule(&ctx.accounts.market)?.with_source(source)?;
    require!(rule.witnesses.contains(&address), PredicantError::NotEnoughWitnesses);
    require!((1..=4).contains(&result), PredicantError::StatementMismatch);
    require!(sighting.extracted.len() <= 64, PredicantError::StatementMismatch);
    let (created_ts, close_ts) = (ctx.accounts.market.created_ts, ctx.accounts.market.close_ts);
    let start = created_ts.max(rule.observe_after);
    require!(
        sighting.fetched_at >= start && sighting.fetched_at <= close_ts + rule.grace
            && sighting.fetched_at <= clock.unix_timestamp + CLOCK_SKEW_SECS,
        PredicantError::StatementTooOld
    );
    let signer = crypto::recover_address(&statement_digest(&statement_of(&rule, &sighting, result))?, &sighting.signature)?;
    require!(signer == address, PredicantError::BadSignature);
    require!(!ctx.accounts.witness.slashed, PredicantError::WitnessInactive);

    let amount = ctx.accounts.market.witness_fee.min(ctx.accounts.market.witness_budget);
    require!(amount > 0, PredicantError::NothingToClaim);
    ctx.accounts.receipt.bump = ctx.bumps.receipt;
    {
        let m = &mut ctx.accounts.market;
        m.witness_budget -= amount;
        m.escrow_reserved = m.escrow_reserved.checked_sub(amount).ok_or(PredicantError::Overflow)?;
    }
    let m = &ctx.accounts.market;
    let bump = [m.bump];
    let seeds = m.signer_seeds(&bump);
    let signer_seeds: &[&[&[u8]]] = &[&seeds];
    util::transfer(
        &ctx.accounts.collateral_program.to_account_info(),
        &ctx.accounts.escrow.to_account_info(),
        &ctx.accounts.collateral_mint.to_account_info(),
        &ctx.accounts.operator_collateral.to_account_info(),
        &ctx.accounts.market.to_account_info(),
        amount,
        ctx.accounts.collateral_mint.decimals,
        signer_seeds,
    )?;
    emit!(WitnessPaid { market: ctx.accounts.market.key(), address, result, amount });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rule(mode: WebMode, n: usize, k: u8, observe_after: i64) -> WebRule {
        WebRule {
            url: "https://example.com".into(),
            check: WebCheck::TextContains { text: "W".into(), marker: "Final".into(), visible: true, case_insensitive: false },
            sources: vec![],
            sources_needed: 1,
            witnesses: vec![[0u8; 20]; n],
            threshold: k,
            max_age: 300,
            grace: 3_600,
            mode,
            observe_after,
        }
    }

    fn at(t: i64) -> WitnessSighting {
        WitnessSighting { address: [0; 20], sighting: Sighting { fetched_at: t, http_status: 200, content_sha256: [0; 32], extracted: String::new(), signature: [0; 65] } }
    }

    const CREATED: i64 = 1_000;
    const CLOSE: i64 = 10_000;

    #[test]
    fn a_before_deadline_yes_is_never_challengeable() {
        let r = rule(WebMode::BeforeDeadline, 4, 3, 0);
        assert_eq!(challenge_window(&r, web_result::HOLDS, 5_000, 5_002, 5_010, CREATED, CLOSE, 20_000), None);
    }

    #[test]
    fn a_before_deadline_no_is_challenged_by_readings_from_creation_to_close() {
        let r = rule(WebMode::BeforeDeadline, 4, 3, 2_000);
        let w = challenge_window(&r, web_result::DOES_NOT_HOLD, 12_000, 12_002, 12_010, CREATED, CLOSE, 12_020).unwrap();
        assert_eq!(w, (2_000, CLOSE - 1), "from observe_after (later than creation) to just before close");
        let r = rule(WebMode::BeforeDeadline, 4, 3, 0);
        assert_eq!(challenge_window(&r, web_result::DOES_NOT_HOLD, 12_000, 12_002, 12_010, CREATED, CLOSE, 12_020).unwrap().0, CREATED);
    }

    #[test]
    fn a_final_result_window_runs_through_a_minute_after_posting() {
        let r = rule(WebMode::FinalResult, 4, 3, 9_000);
        let now = 11_000;
        // Readings fetched at 10_000..10_002, posted at 10_500.
        let w = challenge_window(&r, web_result::HOLDS, 10_000, 10_002, 10_500, CREATED, CLOSE, now).unwrap();
        assert_eq!(w, (10_000 - CONTRADICTION_WINDOW_SECS, 10_500 + CONTRADICTION_WINDOW_SECS));
        // Never before observe_after, never in the future.
        let w = challenge_window(&r, web_result::HOLDS, 9_010, 9_012, 9_015, CREATED, CLOSE, 9_020).unwrap();
        assert_eq!(w, (9_000, 9_020 + CLOCK_SKEW_SECS));
    }

    #[test]
    fn the_supported_fetch_time_is_the_f_plus_first_earliest() {
        // n = 4, k = 3: f = 1, so one witness backdating its reading moves nothing.
        let r = rule(WebMode::FinalResult, 4, 3, 0);
        assert_eq!(supported_fetch_time(&r, &[at(500), at(100), at(502)]), 500);
        // n = 1: no tolerance, the only reading counts.
        let r = rule(WebMode::FinalResult, 1, 1, 0);
        assert_eq!(supported_fetch_time(&r, &[at(100)]), 100);
        // n = 7, k = 5: f = 2, the third earliest.
        let r = rule(WebMode::FinalResult, 7, 5, 0);
        assert_eq!(supported_fetch_time(&r, &[at(1), at(2), at(300), at(301), at(302)]), 300);
    }

    #[test]
    fn readings_from_while_trading_must_be_posted_live() {
        let trading_end = 9_980;
        // First post while trading: at most LIVE_POST_SECS old.
        let end = orders_end(trading_end, None);
        assert!(live_post_ok(5_000 - LIVE_POST_SECS, end, 5_000));
        assert!(!live_post_ok(5_000 - LIVE_POST_SECS - 1, end, 5_000));
        // After trading ended: a reading fetched while it was open is still
        // held to LIVE_POST_SECS; one fetched after keeps max_age.
        assert!(!live_post_ok(trading_end - 1, end, trading_end + 100));
        assert!(live_post_ok(trading_end, end, trading_end + 250));
        // A later source: the first post (at 5_000) stopped trading.
        let end = orders_end(trading_end, Some(5_000));
        assert_eq!(end, 5_001);
        assert!(!live_post_ok(5_000, end, 5_200));
        assert!(live_post_ok(5_001, end, 5_200));
        // A first post after trading_end can't move it later.
        assert_eq!(orders_end(trading_end, Some(9_999)), trading_end);
    }

    #[test]
    fn only_fault_tolerant_panels_move_source_records() {
        assert!(!counts_for_record(&rule(WebMode::FinalResult, 1, 1, 0)));
        assert!(!counts_for_record(&rule(WebMode::FinalResult, 3, 3, 0)));
        assert!(counts_for_record(&rule(WebMode::FinalResult, 4, 3, 0)));
    }
}
