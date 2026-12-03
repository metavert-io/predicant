//! Settlement by code: Pyth readings verified on-chain, or witness evidence
//! for web markets (web.rs). Anyone can post an observation and anyone can
//! settle; nobody holds a key that decides an outcome. (Markets on SPL token
//! state are retired; `observe_account` remains for ones created before.)

use anchor_lang::prelude::*;
use anchor_spl::token_2022::Token2022;
use anchor_spl::token_interface::{Mint, TokenAccount, TokenInterface};

use crate::errors::PredicantError;
use crate::events::*;
use crate::pyth;
use crate::state::*;
use crate::util;

/// After a price market's reading window closes, readings published inside it
/// can still be posted for this long before the market may settle INVALID.
/// A day, so an outage (an RPC provider, a keeper host) doesn't decide the
/// market: a late poster has no choice of price, because each reading is the
/// feed's first update after its anchor (a later update opens a challenge
/// window in which the earlier one replaces it). The cost is that a market
/// whose readings can never arrive waits a day to settle INVALID.
pub const INVALID_GRACE_SECS: i64 = 86_400;

// ---------------------------------------------------------------- observe_pyth

#[derive(Accounts)]
#[instruction(slot_index: u8)]
pub struct ObservePyth<'info> {
    #[account(mut)]
    pub observer: Signer<'info>,
    #[account(mut)]
    pub market: Box<Account<'info, Market>>,
    /// The market's readings; created by whoever posts the first one.
    #[account(
        init_if_needed,
        payer = observer,
        space = 8 + PriceReadings::INIT_SPACE,
        seeds = [PriceReadings::SEED, market.key().as_ref()],
        bump,
    )]
    pub readings: Box<Account<'info, PriceReadings>>,
    /// CHECK: owner and layout are verified by `pyth::read_price_update`.
    pub price_update: UncheckedAccount<'info>,
    pub system_program: Program<'info, System>,
}

/// Record a Pyth reading for one of the market's reading times (close, +30 s,
/// +60 s): the feed's first update at or after that time. During that
/// reading's challenge window anyone may replace it with an update published
/// earlier (still at or after the reading time), or with the canonical first
/// update, which can't be beaten and closes the window at once. Each window
/// opens when its first reading is posted and never restarts. The market
/// settles on the median of the three.
pub fn observe_pyth(ctx: Context<ObservePyth>, slot_index: u8) -> Result<()> {
    let clock = Clock::get()?;
    let observer = ctx.accounts.observer.key();
    let m = &mut ctx.accounts.market;
    require!(m.opened, PredicantError::WrongPhase);
    require!(m.status == status::TRADING || m.status == status::OBSERVED, PredicantError::AlreadySettled);
    require!((slot_index as usize) < PRICE_READINGS, PredicantError::BadReadingSlot);
    let (feed_id, expo, max_conf_bps, max_delay_secs) = match &m.rule {
        Rule::PythPrice { feed_id, expo, max_conf_bps, max_delay_secs, .. } => {
            (*feed_id, *expo, *max_conf_bps, *max_delay_secs)
        }
        _ => return err!(PredicantError::WrongRule),
    };
    let at = m.close_ts + slot_index as i64 * PRICE_SPACING_SECS;
    require!(clock.unix_timestamp >= at, PredicantError::NotClosed);
    let r = pyth::read_price_update(&ctx.accounts.price_update.to_account_info())?;
    require!(r.feed_id == feed_id, PredicantError::WrongFeed);
    require!(r.expo == expo, PredicantError::WrongExponent);
    require!(r.publish_time >= at, PredicantError::PublishedBeforeClose);
    require!(
        r.publish_time <= m.close_ts + max_delay_secs as i64,
        PredicantError::PublishedTooLate
    );
    require!(r.price != 0, PredicantError::ConfidenceTooWide);
    require!(
        (r.conf as u128) * 10_000 <= (max_conf_bps as u128) * (r.price.unsigned_abs() as u128),
        PredicantError::ConfidenceTooWide
    );

    let rd = &mut ctx.accounts.readings;
    if rd.market == Pubkey::default() {
        rd.market = m.key();
        rd.bump = ctx.bumps.readings;
    }
    let canonical = r.prev_publish_time < at;
    let a = &mut rd.anchors[slot_index as usize];
    let replaced = a.posted;
    if replaced {
        // An earlier update may replace a later one during the window, but
        // the window itself never restarts (no endless delay by stepping back).
        require!(clock.slot < a.end_slot, PredicantError::AlreadySettled);
        // The canonical update also replaces a non-canonical one published in
        // the same second (several updates share a second).
        require!(
            r.publish_time < a.publish_time || (canonical && r.publish_time == a.publish_time),
            PredicantError::NotEarlier
        );
    }
    a.posted = true;
    a.canonical = canonical;
    a.price = r.price;
    a.publish_time = r.publish_time;
    a.by = observer;
    if canonical {
        a.end_slot = clock.slot;
    } else if !replaced {
        // At least the minimum window, also for markets created with less.
        let window = m.challenge_slots.max(crate::instructions::create_market::MIN_PRICE_CHALLENGE_SLOTS);
        a.end_slot = clock.slot + window as u64;
    }
    let end_slot = a.end_slot;

    if !m.has_observation {
        // Batches still collecting when the first reading arrived are
        // refunded; later readings don't move that line.
        m.has_observation = true;
        m.obs_slot = clock.slot;
    }
    // The market shows the median once all three are in, else the latest.
    let shown = if rd.all_posted() { rd.anchors[rd.median_index()] } else { rd.anchors[slot_index as usize] };
    m.obs_value = shown.price as i128;
    m.obs_publish_time = shown.publish_time;
    m.obs_by = shown.by;
    m.challenge_end_slot = rd.anchors.iter().filter(|a| a.posted).map(|a| a.end_slot).max().unwrap_or(end_slot);
    m.status = status::OBSERVED;
    emit!(PriceReadingPosted {
        market: m.key(),
        slot_index,
        price: r.price,
        publish_time: r.publish_time,
        canonical,
        by: observer,
        end_slot,
        replaced,
    });
    emit!(Observed {
        market: m.key(),
        value: m.obs_value,
        publish_time: m.obs_publish_time,
        by: m.obs_by,
        challenge_end_slot: m.challenge_end_slot,
        replaced,
    });
    Ok(())
}

// ---------------------------------------------------------------- observe_account

#[derive(Accounts)]
pub struct ObserveAccount<'info> {
    pub observer: Signer<'info>,
    #[account(mut)]
    pub market: Box<Account<'info, Market>>,
    /// CHECK: must be the mint or token account named in the rule; owner and layout checked in handler.
    pub target: UncheckedAccount<'info>,
    /// CHECK: the instructions sysvar, used to require that this observation is alone in its transaction.
    #[account(address = solana_instructions_sysvar::ID)]
    pub instructions: UncheckedAccount<'info>,
}

/// Read the rule's mint supply or token balance at the first moment anyone
/// observes it after close. That reading is final. The observation must be
/// alone in its transaction, so the observer cannot move the value in the same
/// transaction. A closed token account (or mint) reads as zero.
pub fn observe_account(ctx: Context<ObserveAccount>) -> Result<()> {
    let clock = Clock::get()?;
    util::require_alone_in_transaction(&ctx.accounts.instructions.to_account_info(), ctx.program_id)?;
    let m = &mut ctx.accounts.market;
    require!(m.status == status::TRADING, PredicantError::AlreadySettled);
    require!(!m.has_observation, PredicantError::NotEarlier);
    require!(clock.unix_timestamp >= m.close_ts, PredicantError::NotClosed);
    let target = ctx.accounts.target.to_account_info();
    let value = match &m.rule {
        Rule::TokenSupply { mint, .. } => {
            require_keys_eq!(target.key(), *mint, PredicantError::WrongObservedAccount);
            if util::is_closed(&target) { 0 } else { util::read_token_u64(&target, util::TokenKind::Mint)? }
        }
        Rule::TokenBalance { account, .. } => {
            require_keys_eq!(target.key(), *account, PredicantError::WrongObservedAccount);
            if util::is_closed(&target) { 0 } else { util::read_token_u64(&target, util::TokenKind::Account)? }
        }
        _ => return err!(PredicantError::WrongRule),
    };
    m.has_observation = true;
    m.obs_value = value as i128;
    m.obs_publish_time = clock.unix_timestamp;
    m.obs_slot = clock.slot;
    m.obs_by = ctx.accounts.observer.key();
    m.challenge_end_slot = clock.slot;
    m.status = status::OBSERVED;
    emit!(Observed {
        market: m.key(),
        value: value as i128,
        publish_time: clock.unix_timestamp,
        by: m.obs_by,
        challenge_end_slot: clock.slot,
        replaced: false,
    });
    Ok(())
}

// ---------------------------------------------------------------- settle

#[derive(Accounts)]
pub struct Settle<'info> {
    pub settler: Signer<'info>,
    #[account(mut, has_one = collateral_mint)]
    pub market: Box<Account<'info, Market>>,
    pub collateral_mint: Box<InterfaceAccount<'info, Mint>>,
    #[account(mut, seeds = [b"escrow", market.key().as_ref()], bump)]
    pub escrow: Box<InterfaceAccount<'info, TokenAccount>>,
    /// Receives the keeper bounty: owned by the observer whose reading decided
    /// the market, or by the settler when the market settles INVALID for lack of one.
    #[account(mut, token::mint = collateral_mint)]
    pub bounty_to: Box<InterfaceAccount<'info, TokenAccount>>,
    pub collateral_program: Interface<'info, TokenInterface>,
    /// Web-proof markets with a posted claim: the claim's record.
    #[account(seeds = [WebProofRecord::SEED, market.key().as_ref()], bump = web_record.bump)]
    pub web_record: Option<Box<Account<'info, WebProofRecord>>>,
    /// Price markets with a posted reading: their readings.
    #[account(seeds = [PriceReadings::SEED, market.key().as_ref()], bump = price_readings.bump)]
    pub price_readings: Option<Box<Account<'info, PriceReadings>>>,
}

pub fn settle(ctx: Context<Settle>) -> Result<()> {
    let clock = Clock::get()?;
    let settler = ctx.accounts.settler.key();
    let m = &mut ctx.accounts.market;
    require!(m.status != status::SETTLED, PredicantError::AlreadySettled);
    require!(m.next_to_clear == m.next_batch_id, PredicantError::BatchesOutstanding);

    let (result, bounty_owner) = if m.has_observation && m.status == status::OBSERVED
        && matches!(m.rule, Rule::WebProof { .. })
    {
        let r = ctx.accounts.web_record.as_ref().ok_or(PredicantError::WrongPhase)?;
        if !r.complete && !r.challenged {
            // Too few sources showed the claim before the evidence deadline.
            let grace = crate::instructions::web::web_rule(m)?.grace;
            require!(clock.unix_timestamp > m.close_ts + grace, PredicantError::NothingToSettle);
        } else {
            require!(clock.slot >= m.challenge_end_slot, PredicantError::ChallengeWindowOpen);
        }
        let w = crate::instructions::web::web_settlement(r);
        (w.outcome, if w.bounty_owner == Pubkey::default() { settler } else { w.bounty_owner })
    } else if let Some((test, max_delay_secs)) = match &m.rule {
        Rule::PythPrice { test, max_delay_secs, .. } => Some((*test, *max_delay_secs)),
        _ => None,
    } {
        // The median of the three readings decides. If one is missing once
        // the window and its grace period are over, nobody decides: INVALID.
        // Readings published in the window may still be posted during the
        // grace period, so nobody can rush INVALID through.
        let deadline = m.close_ts + max_delay_secs as i64 + INVALID_GRACE_SECS;
        match ctx.accounts.price_readings.as_ref() {
            Some(rd) if rd.all_posted() => {
                require!(rd.final_at(clock.slot), PredicantError::ChallengeWindowOpen);
                let med = rd.anchors[rd.median_index()];
                m.obs_value = med.price as i128;
                m.obs_publish_time = med.publish_time;
                m.obs_by = med.by;
                let result = if test.holds(med.price as i128, m.open_price as i128) { outcome::YES } else { outcome::NO };
                (result, med.by)
            }
            None if m.has_observation => return err!(PredicantError::WrongPhase),
            _ => {
                require!(clock.unix_timestamp > deadline, PredicantError::NothingToSettle);
                (outcome::INVALID, settler)
            }
        }
    } else if m.has_observation && m.status == status::OBSERVED {
        require!(clock.slot >= m.challenge_end_slot, PredicantError::ChallengeWindowOpen);
        let result = match &m.rule {
            Rule::PythPrice { .. } => return err!(PredicantError::WrongRule),
            Rule::TokenSupply { cmp, threshold, .. } | Rule::TokenBalance { cmp, threshold, .. } => {
                if cmp.holds(m.obs_value, *threshold as i128) { outcome::YES } else { outcome::NO }
            }
            Rule::WebProof { .. } | Rule::Question { .. } => return err!(PredicantError::WrongRule),
        };
        (result, m.obs_by)
    } else {
        match &m.rule {
            // No readable evidence either way by the end of the grace period
            // (e.g. the source was down): nobody decides; INVALID.
            Rule::WebProof { grace_secs, .. } => {
                require!(clock.unix_timestamp > m.close_ts + *grace_secs as i64, PredicantError::NothingToSettle);
                (outcome::INVALID, settler)
            }
            // Retired question markets: nobody decides; every token pays half.
            Rule::Question { .. } => {
                require!(clock.unix_timestamp >= m.close_ts, PredicantError::NothingToSettle);
                (outcome::INVALID, settler)
            }
            _ => return err!(PredicantError::NothingToSettle),
        }
    };
    require_keys_eq!(ctx.accounts.bounty_to.owner, bounty_owner, PredicantError::WrongOwner);

    let bounty = m.keeper_bounty.min(m.escrow_reserved);
    m.escrow_reserved -= bounty;
    m.status = status::SETTLED;
    m.outcome = result;
    m.settled_slot = clock.slot;
    if result == outcome::INVALID {
        // Each YES token pays the market's time-averaged price up to the end
        // of trading, each NO token the rest (see `invalid`); retired question
        // markets and markets that predate the average pay half.
        m.update_price_avg(clock.unix_timestamp);
        m.invalid_yes_ppm = if matches!(m.rule, Rule::Question { .. }) || m.price_avg_ts == 0 {
            crate::invalid::HALF_PPM
        } else {
            m.price_avg_ppm
        };
    }
    let value = m.obs_value;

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
        value,
        settled_by: settler,
        bounty_to: bounty_owner,
        bounty,
    });
    Ok(())
}

// ---------------------------------------------------------------- redeem

#[derive(Accounts)]
pub struct Redeem<'info> {
    pub owner: Signer<'info>,
    #[account(mut, has_one = collateral_mint, has_one = yes_mint, has_one = no_mint)]
    pub market: Box<Account<'info, Market>>,
    pub collateral_mint: Box<InterfaceAccount<'info, Mint>>,
    #[account(mut)]
    pub yes_mint: Box<InterfaceAccount<'info, Mint>>,
    #[account(mut)]
    pub no_mint: Box<InterfaceAccount<'info, Mint>>,
    #[account(mut, seeds = [b"vault", market.key().as_ref()], bump)]
    pub vault: Box<InterfaceAccount<'info, TokenAccount>>,
    #[account(mut, token::mint = collateral_mint)]
    pub owner_collateral: Box<InterfaceAccount<'info, TokenAccount>>,
    /// Only needed when redeeming YES.
    #[account(mut, token::mint = yes_mint, token::authority = owner)]
    pub owner_yes: Option<Box<InterfaceAccount<'info, TokenAccount>>>,
    /// Only needed when redeeming NO.
    #[account(mut, token::mint = no_mint, token::authority = owner)]
    pub owner_no: Option<Box<InterfaceAccount<'info, TokenAccount>>>,
    pub collateral_program: Interface<'info, TokenInterface>,
    pub outcome_program: Program<'info, Token2022>,
}

/// Burn outcome tokens after settlement: a winning token pays 1 unit of
/// collateral, a losing one nothing. After INVALID a YES token pays the
/// market's averaged closing price and a NO token the rest (see `invalid`),
/// rounded down.
pub fn redeem(ctx: Context<Redeem>, yes: u64, no: u64) -> Result<()> {
    let m = &ctx.accounts.market;
    require!(m.status == status::SETTLED, PredicantError::NotSettled);
    require!(yes > 0 || no > 0, PredicantError::ZeroAmount);
    let paid = match m.outcome {
        outcome::YES => yes,
        outcome::NO => no,
        outcome::INVALID => crate::invalid::payout(yes, no, m.invalid_yes_ppm()),
        _ => return err!(PredicantError::NotSettled),
    };
    let bump = [m.bump];
    let seeds = m.signer_seeds(&bump);
    let signer: &[&[&[u8]]] = &[&seeds];
    let op = ctx.accounts.outcome_program.to_account_info();
    let owner = ctx.accounts.owner.to_account_info();
    if yes > 0 {
        let acct = ctx.accounts.owner_yes.as_ref().ok_or(PredicantError::InsufficientTokens)?;
        util::burn(&op, &ctx.accounts.yes_mint.to_account_info(), &acct.to_account_info(), &owner, yes, &[])?;
    }
    if no > 0 {
        let acct = ctx.accounts.owner_no.as_ref().ok_or(PredicantError::InsufficientTokens)?;
        util::burn(&op, &ctx.accounts.no_mint.to_account_info(), &acct.to_account_info(), &owner, no, &[])?;
    }
    util::transfer(
        &ctx.accounts.collateral_program.to_account_info(),
        &ctx.accounts.vault.to_account_info(),
        &ctx.accounts.collateral_mint.to_account_info(),
        &ctx.accounts.owner_collateral.to_account_info(),
        &ctx.accounts.market.to_account_info(),
        paid,
        ctx.accounts.collateral_mint.decimals,
        signer,
    )?;
    emit!(Redeemed { market: m.key(), owner: owner.key(), yes, no, paid });
    Ok(())
}

// ---------------------------------------------------------------- creator withdrawals

#[derive(Accounts)]
pub struct CreatorWithdraw<'info> {
    pub creator: Signer<'info>,
    #[account(mut, has_one = creator, has_one = collateral_mint, has_one = yes_mint, has_one = no_mint)]
    pub market: Box<Account<'info, Market>>,
    pub collateral_mint: Box<InterfaceAccount<'info, Mint>>,
    pub yes_mint: Box<InterfaceAccount<'info, Mint>>,
    pub no_mint: Box<InterfaceAccount<'info, Mint>>,
    #[account(mut, seeds = [b"vault", market.key().as_ref()], bump)]
    pub vault: Box<InterfaceAccount<'info, TokenAccount>>,
    #[account(mut, seeds = [b"fees", market.key().as_ref()], bump)]
    pub fee_vault: Box<InterfaceAccount<'info, TokenAccount>>,
    /// Holds the unspent witness budget and clearing reserve.
    #[account(mut, seeds = [b"escrow", market.key().as_ref()], bump)]
    pub escrow: Box<InterfaceAccount<'info, TokenAccount>>,
    #[account(mut, token::mint = collateral_mint)]
    pub creator_collateral: Box<InterfaceAccount<'info, TokenAccount>>,
    pub collateral_program: Interface<'info, TokenInterface>,
}

/// Fees can be withdrawn at any time. After settlement the creator also takes
/// back whatever the vault holds beyond what winning tokens can still claim,
/// the unspent clearing reserve, and (once witnesses' pay window has passed)
/// the unspent witness budget.
pub fn creator_withdraw(ctx: Context<CreatorWithdraw>) -> Result<()> {
    let now = Clock::get()?.unix_timestamp;
    let mut leftovers = 0u64;
    {
        let m = &mut ctx.accounts.market;
        if m.status == status::SETTLED && m.next_to_clear == m.next_batch_id {
            leftovers += m.clear_budget;
            m.clear_budget = 0;
            let grace = match &m.rule {
                Rule::WebProof { grace_secs, .. } => *grace_secs as i64,
                _ => 0,
            };
            if now > m.close_ts + grace + crate::instructions::web::WITNESS_PAY_WINDOW_SECS {
                leftovers += m.witness_budget;
                m.witness_budget = 0;
            }
            m.escrow_reserved = m.escrow_reserved.checked_sub(leftovers).ok_or(PredicantError::Overflow)?;
        }
    }
    let m = &ctx.accounts.market;
    let fees = ctx.accounts.fee_vault.amount;
    let mut residual = 0u64;
    if m.status == status::SETTLED {
        let yes = ctx.accounts.yes_mint.supply as u128 + m.pending_yes as u128;
        let no = ctx.accounts.no_mint.supply as u128 + m.pending_no as u128;
        let liability = match m.outcome {
            outcome::YES => yes,
            outcome::NO => no,
            // Rounded up, so redemptions (rounded down) can't leave the vault short.
            _ => crate::invalid::liability(yes, no, m.invalid_yes_ppm()),
        };
        residual = (ctx.accounts.vault.amount as u128).saturating_sub(liability) as u64;
    }
    require!(fees > 0 || residual > 0 || leftovers > 0, PredicantError::NothingToClaim);
    let bump = [m.bump];
    let seeds = m.signer_seeds(&bump);
    let signer: &[&[&[u8]]] = &[&seeds];
    let cp = ctx.accounts.collateral_program.to_account_info();
    let cmint = ctx.accounts.collateral_mint.to_account_info();
    let to = ctx.accounts.creator_collateral.to_account_info();
    let market_ai = ctx.accounts.market.to_account_info();
    let d = ctx.accounts.collateral_mint.decimals;
    util::transfer(&cp, &ctx.accounts.fee_vault.to_account_info(), &cmint, &to, &market_ai, fees, d, signer)?;
    util::transfer(&cp, &ctx.accounts.vault.to_account_info(), &cmint, &to, &market_ai, residual, d, signer)?;
    util::transfer(&cp, &ctx.accounts.escrow.to_account_info(), &cmint, &to, &market_ai, leftovers, d, signer)?;
    Ok(())
}
