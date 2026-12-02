//! Question markets: questions in words that no data feed can answer.
//!
//! After close, anyone proposes an outcome with a bond. Anyone may dispute by
//! posting twice the current bond on a different outcome, which restarts the
//! challenge window. An undisputed proposal stands. After two disputes the
//! question goes to a staked commit–reveal vote (Schelling point) in which
//! INVALID is also a choice. Bonds and stakes on the losing side pay the
//! winning side. Each Question market's vault is capped at a multiple of its
//! proposal bond, so the value at stake stays within what disputes can defend.

use anchor_lang::prelude::*;
use anchor_spl::token_interface::{Mint, TokenAccount, TokenInterface};

use crate::errors::PredicantError;
use crate::events::*;
use crate::state::*;
use crate::util;

pub const MAX_DISPUTES: u8 = 2;

fn question_bond(m: &Market) -> Result<u64> {
    match &m.rule {
        Rule::Question { proposal_bond, .. } => Ok(*proposal_bond),
        _ => err!(PredicantError::WrongRule),
    }
}

fn valid_outcome(o: u8) -> bool {
    o == outcome::YES || o == outcome::NO || o == outcome::INVALID
}

// ---------------------------------------------------------------- propose / dispute

#[derive(Accounts)]
#[instruction(round: u8)]
pub struct PostBond<'info> {
    #[account(mut)]
    pub poster: Signer<'info>,
    #[account(mut, has_one = collateral_mint)]
    pub market: Box<Account<'info, Market>>,
    #[account(
        init, payer = poster, space = 8 + Bond::INIT_SPACE,
        seeds = [Bond::SEED, market.key().as_ref(), &[round]],
        bump,
    )]
    pub bond: Box<Account<'info, Bond>>,
    pub collateral_mint: Box<InterfaceAccount<'info, Mint>>,
    #[account(mut, token::mint = collateral_mint, token::authority = poster)]
    pub poster_collateral: Box<InterfaceAccount<'info, TokenAccount>>,
    #[account(mut, seeds = [b"escrow", market.key().as_ref()], bump)]
    pub escrow: Box<InterfaceAccount<'info, TokenAccount>>,
    pub collateral_program: Interface<'info, TokenInterface>,
    pub system_program: Program<'info, System>,
}

/// Propose an outcome (first call) or dispute the current one (later calls).
pub fn post_bond(
    ctx: Context<PostBond>,
    round_arg: u8,
    choice: u8,
    evidence_uri: String,
    evidence_hash: [u8; 32],
) -> Result<()> {
    let clock = Clock::get()?;
    require!(valid_outcome(choice), PredicantError::BadOutcome);
    require!(
        !evidence_uri.trim().is_empty() && evidence_uri.len() <= 200,
        PredicantError::BadEvidence
    );
    let base = question_bond(&ctx.accounts.market)?;
    let (amount, round) = {
        let m = &ctx.accounts.market;
        require!(clock.unix_timestamp >= m.close_ts, PredicantError::NotClosed);
        require!(m.next_to_clear == m.next_batch_id, PredicantError::BatchesOutstanding);
        match m.status {
            status::TRADING => (base, 0u8),
            status::PROPOSED => {
                require!(clock.slot < m.challenge_end_slot, PredicantError::WrongPhase);
                require!(choice != m.proposed_outcome, PredicantError::BadOutcome);
                (m.current_bond.checked_mul(2).ok_or(PredicantError::Overflow)?, m.dispute_round + 1)
            }
            _ => return err!(PredicantError::WrongPhase),
        }
    };
    require!(round == round_arg, PredicantError::WrongPhase);
    util::transfer(
        &ctx.accounts.collateral_program.to_account_info(),
        &ctx.accounts.poster_collateral.to_account_info(),
        &ctx.accounts.collateral_mint.to_account_info(),
        &ctx.accounts.escrow.to_account_info(),
        &ctx.accounts.poster.to_account_info(),
        amount,
        ctx.accounts.collateral_mint.decimals,
        &[],
    )?;

    let b = &mut ctx.accounts.bond;
    b.market = ctx.accounts.market.key();
    b.poster = ctx.accounts.poster.key();
    b.bump = ctx.bumps.bond;
    b.round = round;
    b.outcome = choice;
    b.amount = amount;
    b.claimed = false;
    b.evidence_uri = evidence_uri.clone();
    b.evidence_hash = evidence_hash;

    let m = &mut ctx.accounts.market;
    m.escrow_reserved = m.escrow_reserved.checked_add(amount).ok_or(PredicantError::Overflow)?;
    m.bond_totals[choice as usize] = m.bond_totals[choice as usize].checked_add(amount).ok_or(PredicantError::Overflow)?;
    m.dispute_round = round;
    m.proposed_outcome = choice;
    m.current_bond = amount;
    if round >= MAX_DISPUTES {
        m.status = status::VOTING;
        m.vote_commit_end_slot = clock.slot + m.challenge_slots as u64;
        m.vote_reveal_end_slot = m.vote_commit_end_slot + m.challenge_slots as u64;
        emit!(VotingStarted {
            market: m.key(),
            commit_end_slot: m.vote_commit_end_slot,
            reveal_end_slot: m.vote_reveal_end_slot,
        });
    } else {
        m.status = status::PROPOSED;
        m.challenge_end_slot = clock.slot + m.challenge_slots as u64;
    }
    emit!(Proposed {
        market: m.key(),
        by: ctx.accounts.poster.key(),
        outcome: choice,
        bond: amount,
        round,
        challenge_end_slot: m.challenge_end_slot,
        evidence_uri,
        evidence_hash,
    });
    Ok(())
}

// ---------------------------------------------------------------- voting

#[derive(Accounts)]
pub struct CommitVote<'info> {
    #[account(mut)]
    pub voter: Signer<'info>,
    #[account(mut, has_one = collateral_mint)]
    pub market: Box<Account<'info, Market>>,
    #[account(
        init, payer = voter, space = 8 + Vote::INIT_SPACE,
        seeds = [Vote::SEED, market.key().as_ref(), voter.key().as_ref()], bump,
    )]
    pub vote: Box<Account<'info, Vote>>,
    pub collateral_mint: Box<InterfaceAccount<'info, Mint>>,
    #[account(mut, token::mint = collateral_mint, token::authority = voter)]
    pub voter_collateral: Box<InterfaceAccount<'info, TokenAccount>>,
    #[account(mut, seeds = [b"escrow", market.key().as_ref()], bump)]
    pub escrow: Box<InterfaceAccount<'info, TokenAccount>>,
    /// CHECK: the voter's YES token account (associated address; may not exist).
    pub voter_yes: UncheckedAccount<'info>,
    /// CHECK: the voter's NO token account (associated address; may not exist).
    pub voter_no: UncheckedAccount<'info>,
    pub collateral_program: Interface<'info, TokenInterface>,
    pub system_program: Program<'info, System>,
}

/// Balance of the voter's associated outcome-token account, or 0 if it doesn't exist.
fn holding(info: &AccountInfo, voter: &Pubkey, mint: &Pubkey) -> Result<u64> {
    let (want, _) = Pubkey::find_program_address(
        &[voter.as_ref(), anchor_spl::token_2022::ID.as_ref(), mint.as_ref()],
        &anchor_spl::associated_token::ID,
    );
    require_keys_eq!(info.key(), want, PredicantError::WrongOwner);
    if util::is_closed(info) || info.data_len() == 0 {
        return Ok(0);
    }
    util::read_token_u64(info, util::TokenKind::Account)
}

/// The commitment is sha256(choice || salt || voter).
pub fn vote_commitment(choice: u8, salt: &[u8; 32], voter: &Pubkey) -> [u8; 32] {
    let mut buf = Vec::with_capacity(65);
    buf.push(choice);
    buf.extend_from_slice(salt);
    buf.extend_from_slice(voter.as_ref());
    solana_sha256_hasher::hash(&buf).to_bytes()
}

pub fn commit_vote(ctx: Context<CommitVote>, commitment: [u8; 32], stake: u64) -> Result<()> {
    let clock = Clock::get()?;
    require!(stake > 0, PredicantError::ZeroAmount);
    {
        let m = &ctx.accounts.market;
        require!(m.status == status::VOTING, PredicantError::WrongPhase);
        require!(clock.slot < m.vote_commit_end_slot, PredicantError::WrongPhase);
    }
    util::transfer(
        &ctx.accounts.collateral_program.to_account_info(),
        &ctx.accounts.voter_collateral.to_account_info(),
        &ctx.accounts.collateral_mint.to_account_info(),
        &ctx.accounts.escrow.to_account_info(),
        &ctx.accounts.voter.to_account_info(),
        stake,
        ctx.accounts.collateral_mint.decimals,
        &[],
    )?;
    let voter = ctx.accounts.voter.key();
    let yes_held = holding(&ctx.accounts.voter_yes.to_account_info(), &voter, &ctx.accounts.market.yes_mint)?;
    let no_held = holding(&ctx.accounts.voter_no.to_account_info(), &voter, &ctx.accounts.market.no_mint)?;
    let v = &mut ctx.accounts.vote;
    v.market = ctx.accounts.market.key();
    v.voter = voter;
    v.bump = ctx.bumps.vote;
    v.stake = stake;
    v.commitment = commitment;
    v.yes_held = yes_held;
    v.no_held = no_held;
    emit!(VoteCommitted { market: v.market, voter, stake, yes_held, no_held });
    let m = &mut ctx.accounts.market;
    m.total_stake = m.total_stake.checked_add(stake).ok_or(PredicantError::Overflow)?;
    m.escrow_reserved = m.escrow_reserved.checked_add(stake).ok_or(PredicantError::Overflow)?;
    Ok(())
}

#[derive(Accounts)]
pub struct RevealVote<'info> {
    pub voter: Signer<'info>,
    #[account(mut)]
    pub market: Box<Account<'info, Market>>,
    #[account(mut, has_one = market, has_one = voter)]
    pub vote: Box<Account<'info, Vote>>,
}

pub fn reveal_vote(ctx: Context<RevealVote>, choice: u8, salt: [u8; 32]) -> Result<()> {
    let clock = Clock::get()?;
    require!(valid_outcome(choice), PredicantError::BadOutcome);
    let m = &mut ctx.accounts.market;
    require!(m.status == status::VOTING, PredicantError::WrongPhase);
    require!(
        clock.slot >= m.vote_commit_end_slot && clock.slot < m.vote_reveal_end_slot,
        PredicantError::WrongPhase
    );
    let v = &mut ctx.accounts.vote;
    require!(!v.revealed, PredicantError::WrongPhase);
    require!(vote_commitment(choice, &salt, &v.voter) == v.commitment, PredicantError::BadReveal);
    v.revealed = true;
    v.choice = choice;
    m.votes[choice as usize] = m.votes[choice as usize].checked_add(v.stake).ok_or(PredicantError::Overflow)?;
    Ok(())
}

// ---------------------------------------------------------------- settle a question

#[derive(Accounts)]
pub struct SettleQuestion<'info> {
    pub settler: Signer<'info>,
    #[account(mut, has_one = collateral_mint)]
    pub market: Box<Account<'info, Market>>,
    pub collateral_mint: Box<InterfaceAccount<'info, Mint>>,
    #[account(mut, seeds = [b"escrow", market.key().as_ref()], bump)]
    pub escrow: Box<InterfaceAccount<'info, TokenAccount>>,
    #[account(mut, token::mint = collateral_mint, token::authority = settler)]
    pub bounty_to: Box<InterfaceAccount<'info, TokenAccount>>,
    pub collateral_program: Interface<'info, TokenInterface>,
}

/// Settle an undisputed proposal after its challenge window, or a vote after
/// its reveal window (most stake wins; a tie or no votes is INVALID).
pub fn settle_question(ctx: Context<SettleQuestion>) -> Result<()> {
    let clock = Clock::get()?;
    let m = &mut ctx.accounts.market;
    question_bond(m)?;
    let result = match m.status {
        status::PROPOSED => {
            require!(clock.slot >= m.challenge_end_slot, PredicantError::ChallengeWindowOpen);
            m.proposed_outcome
        }
        status::VOTING => {
            require!(clock.slot >= m.vote_reveal_end_slot, PredicantError::WrongPhase);
            let (y, n, i) = (m.votes[outcome::YES as usize], m.votes[outcome::NO as usize], m.votes[outcome::INVALID as usize]);
            if y > n && y > i {
                outcome::YES
            } else if n > y && n > i {
                outcome::NO
            } else if i > y && i > n {
                outcome::INVALID
            } else {
                // A tie for first place (or no votes): INVALID, and every
                // stake and bond is returned to whoever posted it.
                m.tied = true;
                outcome::INVALID
            }
        }
        _ => return err!(PredicantError::WrongPhase),
    };
    let bounty = m.keeper_bounty.min(m.escrow_reserved);
    m.escrow_reserved -= bounty;
    m.status = status::SETTLED;
    m.outcome = result;
    m.settled_slot = clock.slot;
    let m = &ctx.accounts.market;
    let bump = [m.bump];
    let seeds = m.signer_seeds(&bump);
    let signer: &[&[&[u8]]] = &[&seeds];
    util::transfer(
        &ctx.accounts.collateral_program.to_account_info(),
        &ctx.accounts.escrow.to_account_info(),
        &ctx.accounts.collateral_mint.to_account_info(),
        &ctx.accounts.bounty_to.to_account_info(),
        &ctx.accounts.market.to_account_info(),
        bounty,
        ctx.accounts.collateral_mint.decimals,
        signer,
    )?;
    emit!(Settled {
        market: m.key(),
        outcome: result,
        value: 0,
        settled_by: ctx.accounts.settler.key(),
        bounty_to: ctx.accounts.settler.key(),
        bounty,
    });
    Ok(())
}

// ---------------------------------------------------------------- claims

#[derive(Accounts)]
pub struct ClaimStake<'info> {
    #[account(mut, has_one = collateral_mint)]
    pub market: Box<Account<'info, Market>>,
    pub collateral_mint: Box<InterfaceAccount<'info, Mint>>,
    #[account(mut, seeds = [b"escrow", market.key().as_ref()], bump)]
    pub escrow: Box<InterfaceAccount<'info, TokenAccount>>,
    /// Owned by the bond poster or voter.
    #[account(mut, token::mint = collateral_mint)]
    pub to: Box<InterfaceAccount<'info, TokenAccount>>,
    pub collateral_program: Interface<'info, TokenInterface>,
}

fn pay<'info>(ctx: &Context<'info, ClaimStake<'info>>, amount: u64) -> Result<()> {
    let m = &ctx.accounts.market;
    let bump = [m.bump];
    let seeds = m.signer_seeds(&bump);
    let signer: &[&[&[u8]]] = &[&seeds];
    util::transfer(
        &ctx.accounts.collateral_program.to_account_info(),
        &ctx.accounts.escrow.to_account_info(),
        &ctx.accounts.collateral_mint.to_account_info(),
        &ctx.accounts.to.to_account_info(),
        &ctx.accounts.market.to_account_info(),
        amount,
        ctx.accounts.collateral_mint.decimals,
        signer,
    )
}

/// A bond on the final outcome gets its amount back plus a pro-rata share of
/// the bonds on other outcomes. If the question ends INVALID, every bond is
/// returned. Anyone may push this claim to the poster.
pub fn claim_bond<'info>(ctx: Context<'info, ClaimStake<'info>>, round: u8) -> Result<()> {
    let market_key = ctx.accounts.market.key();
    let (bond_key, _) = Pubkey::find_program_address(&[Bond::SEED, market_key.as_ref(), &[round]], ctx.program_id);
    let bond_info = ctx.remaining_accounts.first().ok_or(PredicantError::NothingToClaim)?;
    require_keys_eq!(bond_info.key(), bond_key, PredicantError::NothingToClaim);
    let mut bond: Account<Bond> = Account::try_from(bond_info)?;
    let m = &ctx.accounts.market;
    require!(m.status == status::SETTLED, PredicantError::NotSettled);
    require!(!bond.claimed, PredicantError::AlreadyClaimed);
    require_keys_eq!(ctx.accounts.to.owner, bond.poster, PredicantError::WrongOwner);
    let total: u128 = m.bond_totals.iter().map(|x| *x as u128).sum();
    let payout = if m.tied || m.bond_totals[m.outcome as usize] == 0 {
        // Nobody bonded the result (or the vote tied): every bond is returned.
        bond.amount
    } else if bond.outcome == m.outcome {
        let winners = m.bond_totals[m.outcome as usize] as u128;
        let losers = total - winners;
        (bond.amount as u128 + util::mul_div_floor(bond.amount as u128, losers, winners)?) as u64
    } else {
        0
    };
    bond.claimed = true;
    bond.exit(ctx.program_id)?;
    pay(&ctx, payout)?;
    let m = &mut ctx.accounts.market;
    m.escrow_reserved = m.escrow_reserved.saturating_sub(payout);
    Ok(())
}

/// A revealed vote for the final outcome gets its stake back plus a pro-rata
/// share of every other stake (wrong or unrevealed). If nobody voted for the
/// winning choice, every stake is returned.
pub fn claim_vote<'info>(ctx: Context<'info, ClaimStake<'info>>, voter: Pubkey) -> Result<()> {
    let market_key = ctx.accounts.market.key();
    let (vote_key, _) =
        Pubkey::find_program_address(&[Vote::SEED, market_key.as_ref(), voter.as_ref()], ctx.program_id);
    let vote_info = ctx.remaining_accounts.first().ok_or(PredicantError::NothingToClaim)?;
    require_keys_eq!(vote_info.key(), vote_key, PredicantError::NothingToClaim);
    let mut vote: Account<Vote> = Account::try_from(vote_info)?;
    let m = &ctx.accounts.market;
    require!(m.status == status::SETTLED, PredicantError::NotSettled);
    require!(!vote.claimed, PredicantError::AlreadyClaimed);
    require_keys_eq!(ctx.accounts.to.owner, vote.voter, PredicantError::WrongOwner);
    let winners = m.votes[m.outcome as usize] as u128;
    let payout = if winners == 0 || m.tied {
        vote.stake
    } else if vote.revealed && vote.choice == m.outcome {
        let losers = m.total_stake as u128 - winners;
        (vote.stake as u128 + util::mul_div_floor(vote.stake as u128, losers, winners)?) as u64
    } else {
        0
    };
    vote.claimed = true;
    vote.exit(ctx.program_id)?;
    pay(&ctx, payout)?;
    let m = &mut ctx.accounts.market;
    m.escrow_reserved = m.escrow_reserved.saturating_sub(payout);
    Ok(())
}
