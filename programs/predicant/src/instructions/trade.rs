//! Fair batches: orders collect for `batch_slots`, then anyone clears the batch.
//! Every buyer and seller of YES in a batch gets the same price, and likewise for
//! NO (see `clearing`), so no one gains by being first, last or faster inside a
//! batch. Order of submission inside a batch does not matter at all.

use anchor_lang::prelude::*;
use anchor_spl::associated_token::AssociatedToken;
use anchor_spl::token_2022::Token2022;
use anchor_spl::token_interface::{Mint, TokenAccount, TokenInterface};

use crate::errors::PredicantError;
use crate::events::*;
use crate::clearing;
use crate::lmsr::{self, Fx};
use crate::state::*;
use crate::util::{self, to_u64};

pub const KEEPER_SHARE_BPS: u64 = 2_000;
/// After a batch's close, how long a keeper has to clear it normally (~5 minutes at 200 ms slots).
pub const STALE_BATCH_SLOTS: u64 = 1_500;
pub use crate::state::PRE_CLOSE_HALT_SECS;
use crate::clearing::E12;
use crate::instructions::web::LIVE_POST_SECS;

// ---------------------------------------------------------------- place_order

#[derive(Accounts)]
#[instruction(batch_id: u64)]
pub struct PlaceOrder<'info> {
    #[account(mut)]
    pub owner: Signer<'info>,

    #[account(mut, has_one = collateral_mint)]
    pub market: Box<Account<'info, Market>>,

    #[account(
        init_if_needed,
        payer = owner,
        space = 8 + Batch::INIT_SPACE,
        seeds = [Batch::SEED, market.key().as_ref(), &batch_id.to_le_bytes()],
        bump,
    )]
    pub batch: Box<Account<'info, Batch>>,

    pub collateral_mint: Box<InterfaceAccount<'info, Mint>>,

    #[account(seeds = [b"vault", market.key().as_ref()], bump)]
    pub vault: Box<InterfaceAccount<'info, TokenAccount>>,

    #[account(mut, seeds = [b"escrow", market.key().as_ref()], bump)]
    pub escrow: Box<InterfaceAccount<'info, TokenAccount>>,

    /// Buys: the collateral account the limit is escrowed from.
    #[account(mut)]
    pub owner_collateral: Option<Box<InterfaceAccount<'info, TokenAccount>>>,

    /// Sells: the outcome mint, the owner's outcome account and the market's escrow for it.
    pub outcome_mint: Option<Box<InterfaceAccount<'info, Mint>>>,
    #[account(mut)]
    pub owner_outcome: Option<Box<InterfaceAccount<'info, TokenAccount>>>,
    #[account(mut)]
    pub escrow_outcome: Option<Box<InterfaceAccount<'info, TokenAccount>>>,

    pub collateral_program: Interface<'info, TokenInterface>,
    pub outcome_program: Program<'info, Token2022>,
    pub system_program: Program<'info, System>,
}

pub fn place_order(
    ctx: Context<PlaceOrder>,
    batch_id: u64,
    side: u8,
    is_buy: bool,
    shares: u64,
    limit: u64,
) -> Result<()> {
    let clock = Clock::get()?;
    let market_key = ctx.accounts.market.key();
    {
        let m = &ctx.accounts.market;
        require!(m.opened && m.status == status::TRADING, PredicantError::TradingClosed);
        // Orders stop early enough that the last batch finishes collecting
        // before trading ends (see state::trading_end): no batch straddles the
        // moment a result can exist.
        require!(clock.unix_timestamp < m.trading_end(), PredicantError::TradingClosed);
        require!(side == side::YES || side == side::NO, PredicantError::BadOutcome);
        // At least one whole share, so a batch can't be filled with dust.
        require!(shares >= 10u64.saturating_pow(m.collateral_decimals as u32), PredicantError::ZeroAmount);
        require!(shares <= clearing::MAX_ORDER_SHARES, PredicantError::OrderTooLarge);
        require!(!is_buy || limit > 0, PredicantError::ZeroAmount);
        // No share costs more than 1 plus the highest fee (0.07 × 0.25): a buy
        // can't escrow more, so one order can't fill the vault cap alone.
        require!(!is_buy || limit <= shares.saturating_add(shares / 50).saturating_add(1), PredicantError::BadLimit);
        require_keys_eq!(ctx.accounts.collateral_program.key(), m.collateral_program);
    }

    // Join the open batch, or open the next one.
    let joining_open = {
        let m = &ctx.accounts.market;
        m.open_batch_live && clock.slot < m.open_batch_close_slot
    };
    if joining_open {
        require!(
            batch_id + 1 == ctx.accounts.market.next_batch_id,
            PredicantError::WrongBatch
        );
    } else {
        require!(batch_id == ctx.accounts.market.next_batch_id, PredicantError::WrongBatch);
        let close_slot = clock.slot + ctx.accounts.market.batch_slots as u64;
        let b = &mut ctx.accounts.batch;
        b.market = market_key;
        b.id = batch_id;
        b.bump = ctx.bumps.batch;
        b.opened_by = ctx.accounts.owner.key();
        b.open_slot = clock.slot;
        b.close_slot = close_slot;
        b.status = batch_status::OPEN;
        b.orders = Vec::new();
        let m = &mut ctx.accounts.market;
        m.next_batch_id += 1;
        m.open_batch_live = true;
        m.open_batch_close_slot = close_slot;
    }
    require!(ctx.accounts.batch.market == market_key, PredicantError::WrongBatch);
    require!(ctx.accounts.batch.status == batch_status::OPEN, PredicantError::WrongBatch);
    require!(ctx.accounts.batch.orders.len() < MAX_ORDERS, PredicantError::BatchFull);

    let decimals = ctx.accounts.collateral_mint.decimals;
    if is_buy {
        // Vault cap: what the vault holds through the market's own
        // instructions, plus every buy limit escrowed in any batch not yet
        // cleared, plus this order.
        let projected = (ctx.accounts.market.vault_counted(ctx.accounts.vault.amount) as u128)
            + ctx.accounts.market.escrowed_buys as u128
            + limit as u128;
        require!(
            projected <= ctx.accounts.market.max_vault as u128,
            PredicantError::SecurityBudgetFull
        );
        let from = ctx.accounts.owner_collateral.as_ref().ok_or(PredicantError::WrongOwner)?;
        require_keys_eq!(from.owner, ctx.accounts.owner.key(), PredicantError::WrongOwner);
        util::transfer(
            &ctx.accounts.collateral_program.to_account_info(),
            &from.to_account_info(),
            &ctx.accounts.collateral_mint.to_account_info(),
            &ctx.accounts.escrow.to_account_info(),
            &ctx.accounts.owner.to_account_info(),
            limit,
            decimals,
            &[],
        )?;
    } else {
        let m = &ctx.accounts.market;
        let mint = ctx.accounts.outcome_mint.as_ref().ok_or(PredicantError::WrongOwner)?;
        let from = ctx.accounts.owner_outcome.as_ref().ok_or(PredicantError::WrongOwner)?;
        let to = ctx.accounts.escrow_outcome.as_ref().ok_or(PredicantError::WrongOwner)?;
        let (want_mint, seed): (Pubkey, &[u8]) =
            if side == side::YES { (m.yes_mint, b"escrow_yes") } else { (m.no_mint, b"escrow_no") };
        require_keys_eq!(mint.key(), want_mint, PredicantError::WrongOwner);
        let (want_escrow, _) =
            Pubkey::find_program_address(&[seed, market_key.as_ref()], ctx.program_id);
        require_keys_eq!(to.key(), want_escrow, PredicantError::WrongOwner);
        require_keys_eq!(from.owner, ctx.accounts.owner.key(), PredicantError::WrongOwner);
        util::transfer(
            &ctx.accounts.outcome_program.to_account_info(),
            &from.to_account_info(),
            &mint.to_account_info(),
            &to.to_account_info(),
            &ctx.accounts.owner.to_account_info(),
            shares,
            decimals,
            &[],
        )?;
    }

    // The placement fee: non-refundable, so a batch's 32 places can't be
    // filled for free with orders that can never fill.
    let order_fee = ctx.accounts.market.order_fee;
    if order_fee > 0 {
        let from = ctx.accounts.owner_collateral.as_ref().ok_or(PredicantError::WrongOwner)?;
        require_keys_eq!(from.owner, ctx.accounts.owner.key(), PredicantError::WrongOwner);
        util::transfer(
            &ctx.accounts.collateral_program.to_account_info(),
            &from.to_account_info(),
            &ctx.accounts.collateral_mint.to_account_info(),
            &ctx.accounts.escrow.to_account_info(),
            &ctx.accounts.owner.to_account_info(),
            order_fee,
            decimals,
            &[],
        )?;
        let b = &mut ctx.accounts.batch;
        b.order_fees = b.order_fees.checked_add(order_fee).ok_or(PredicantError::Overflow)?;
    }
    ctx.accounts.batch.last_order_ts = clock.unix_timestamp;
    if is_buy {
        let m = &mut ctx.accounts.market;
        m.escrowed_buys = m.escrowed_buys.checked_add(limit).ok_or(PredicantError::Overflow)?;
    }
    let owner = ctx.accounts.owner.key();
    let batch = &mut ctx.accounts.batch;
    batch.orders.push(Order {
        owner,
        side,
        is_buy,
        shares,
        limit,
        state: order_state::PENDING,
        amount: 0,
        fee: 0,
    });
    emit!(OrderPlaced {
        market: market_key,
        batch: batch.key(),
        batch_id: batch.id,
        index: (batch.orders.len() - 1) as u8,
        owner,
        side,
        is_buy,
        shares,
        limit,
        close_slot: batch.close_slot,
    });
    Ok(())
}

// ---------------------------------------------------------------- clear_batch

#[derive(Accounts)]
pub struct ClearBatch<'info> {
    #[account(mut)]
    pub keeper: Signer<'info>,

    #[account(mut, has_one = collateral_mint, has_one = yes_mint, has_one = no_mint)]
    pub market: Box<Account<'info, Market>>,

    #[account(mut, has_one = market)]
    pub batch: Box<Account<'info, Batch>>,

    #[account(mut)]
    pub collateral_mint: Box<InterfaceAccount<'info, Mint>>,
    #[account(mut)]
    pub yes_mint: Box<InterfaceAccount<'info, Mint>>,
    #[account(mut)]
    pub no_mint: Box<InterfaceAccount<'info, Mint>>,

    #[account(mut, seeds = [b"vault", market.key().as_ref()], bump)]
    pub vault: Box<InterfaceAccount<'info, TokenAccount>>,
    #[account(mut, seeds = [b"fees", market.key().as_ref()], bump)]
    pub fee_vault: Box<InterfaceAccount<'info, TokenAccount>>,
    #[account(mut, seeds = [b"escrow", market.key().as_ref()], bump)]
    pub escrow: Box<InterfaceAccount<'info, TokenAccount>>,
    #[account(mut, seeds = [b"escrow_yes", market.key().as_ref()], bump)]
    pub escrow_yes: Box<InterfaceAccount<'info, TokenAccount>>,
    #[account(mut, seeds = [b"escrow_no", market.key().as_ref()], bump)]
    pub escrow_no: Box<InterfaceAccount<'info, TokenAccount>>,

    /// Where the keeper's share of the batch fees goes.
    #[account(mut, token::mint = collateral_mint)]
    pub keeper_collateral: Box<InterfaceAccount<'info, TokenAccount>>,

    pub collateral_program: Interface<'info, TokenInterface>,
    pub outcome_program: Program<'info, Token2022>,
}

pub fn clear_batch(ctx: Context<ClearBatch>) -> Result<()> {
    let clock = Clock::get()?;
    let market_key = ctx.accounts.market.key();
    {
        let b = &ctx.accounts.batch;
        let m = &ctx.accounts.market;
        require!(b.status == batch_status::OPEN, PredicantError::AlreadyCleared);
        require!(clock.slot >= b.close_slot, PredicantError::BatchStillOpen);
        require!(b.id == m.next_to_clear, PredicantError::ClearOutOfOrder);
    }
    // The program itself decides which orders cannot fill: starting from every
    // order, it repeatedly leaves out the order with the strictest limit in a
    // group whose limit fails, until the rest clear. No keeper chooses.
    let state = ctx.accounts.market.lmsr();
    let fee_rate = ctx.accounts.market.fee_rate_bps();
    let orders = &ctx.accounts.batch.orders;
    // A batch still collecting when the deciding evidence or reading arrived
    // is refunded whole: nobody can trade in the same transaction (or slot) as
    // the result.
    let caught_by_result = {
        let m = &ctx.accounts.market;
        let b = &ctx.accounts.batch;
        // Still collecting when the result was posted, or (web markets) took an
        // order after the evidence's first reading was fetched.
        m.has_observation
            && (b.close_slot > m.obs_slot || (m.obs_first_fetched > 0 && b.last_order_ts >= m.obs_first_fetched))
    };
    let stale = caught_by_result || clock.slot > ctx.accounts.batch.close_slot + STALE_BATCH_SLOTS;
    if !stale {
        // Before-deadline web markets: a batch that fills waits until
        // LIVE_POST_SECS have passed since its last order. A reading fetched
        // while orders could be placed must be posted within LIVE_POST_SECS
        // of its fetch (observe_web), so evidence posted after this batch
        // clears was fetched after its last order (or after trading ended),
        // and evidence posted before is judged here by `caught_by_result`.
        // Either way an order placed at or after a reading's fetch is
        // refunded. STALE_BATCH_SLOTS (≥ 300 s) is far longer than the wait.
        let m = &ctx.accounts.market;
        let b = &ctx.accounts.batch;
        let before_deadline = matches!(m.rule, Rule::WebProof { mode: WebMode::BeforeDeadline, .. });
        require!(
            !before_deadline || b.orders.is_empty() || clock.unix_timestamp > b.last_order_ts + LIVE_POST_SECS,
            PredicantError::BatchWaitingForEvidenceWindow
        );
    }
    let c = if stale {
        // A batch nobody could clear in time (say its search ran out of
        // compute) is cleared with every order left out and refunded, so a
        // market can never be stuck behind it.
        let all = if orders.len() >= 32 { u32::MAX } else { (1u32 << orders.len()) - 1 };
        clearing::clear(&state, orders, all, fee_rate).map_err(|_| error!(PredicantError::Overflow))?
    } else {
        clearing::find_mask(&state, orders, fee_rate).1
    };
    for (o, f) in ctx.accounts.batch.orders.iter_mut().zip(c.fills.iter()) {
        o.state = f.state;
        o.amount = f.amount;
        o.fee = f.fee;
    }
    let (d_yes, d_no) = (c.d_yes, c.d_no);
    let (buys_total, sells_total, fees_total) = (c.buys_total, c.sells_total, c.fees_total);
    let (minted_yes, minted_no, burned_yes, burned_no) = (c.minted_yes, c.minted_no, c.burned_yes, c.burned_no);
    let (filled, excluded) = (c.filled, c.excluded);

    // Money and tokens.
    let decimals = ctx.accounts.collateral_mint.decimals;
    let m = &ctx.accounts.market;
    let bump = [m.bump];
    let seeds = m.signer_seeds(&bump);
    let signer: &[&[&[u8]]] = &[&seeds];
    let cp = ctx.accounts.collateral_program.to_account_info();
    let op = ctx.accounts.outcome_program.to_account_info();
    let cmint = ctx.accounts.collateral_mint.to_account_info();
    let market_ai = ctx.accounts.market.to_account_info();

    if buys_total > sells_total {
        util::transfer(&cp, &ctx.accounts.escrow.to_account_info(), &cmint,
            &ctx.accounts.vault.to_account_info(), &market_ai, to_u64(buys_total - sells_total)?, decimals, signer)?;
    } else if sells_total > buys_total {
        util::transfer(&cp, &ctx.accounts.vault.to_account_info(), &cmint,
            &ctx.accounts.escrow.to_account_info(), &market_ai, to_u64(sells_total - buys_total)?, decimals, signer)?;
    }
    // Fees go to the market's liquidity provider, less the keeper's share;
    // placement fees are burned. A batch with at least one fill also earns
    // the clearer the market's clearing reward while the reserve lasts.
    let keeper_reward = to_u64(fees_total * KEEPER_SHARE_BPS as u128 / 10_000)?;
    let to_fee_vault = to_u64(fees_total)? - keeper_reward;
    util::burn(&cp, &cmint, &ctx.accounts.escrow.to_account_info(), &market_ai, ctx.accounts.batch.order_fees, signer)?;
    let clear_reward = if filled > 0 && !stale { m.clear_reward.min(m.clear_budget) } else { 0 };
    let keeper_reward = keeper_reward.checked_add(clear_reward).ok_or(PredicantError::Overflow)?;
    util::transfer(&cp, &ctx.accounts.escrow.to_account_info(), &cmint,
        &ctx.accounts.keeper_collateral.to_account_info(), &market_ai, keeper_reward, decimals, signer)?;
    util::transfer(&cp, &ctx.accounts.escrow.to_account_info(), &cmint,
        &ctx.accounts.fee_vault.to_account_info(), &market_ai, to_fee_vault, decimals, signer)?;
    util::burn(&op, &ctx.accounts.yes_mint.to_account_info(), &ctx.accounts.escrow_yes.to_account_info(),
        &market_ai, burned_yes, signer)?;
    util::burn(&op, &ctx.accounts.no_mint.to_account_info(), &ctx.accounts.escrow_no.to_account_info(),
        &market_ai, burned_no, signer)?;

    // State.
    let batch_buy_limits: u64 = ctx.accounts.batch.orders.iter().filter(|o| o.is_buy).map(|o| o.limit).sum();
    let m = &mut ctx.accounts.market;
    // The price that held until this batch counts toward the INVALID price
    // before the batch moves it.
    m.update_price_avg(clock.unix_timestamp);
    m.clear_budget -= clear_reward;
    m.escrow_reserved = m.escrow_reserved.checked_sub(clear_reward).ok_or(PredicantError::Overflow)?;
    m.escrowed_buys = m.escrowed_buys.saturating_sub(batch_buy_limits);
    m.q_yes += d_yes;
    m.q_no += d_no;
    if buys_total >= sells_total {
        m.vault_tracked = m.vault_tracked.saturating_add(to_u64(buys_total - sells_total)?);
    } else {
        m.vault_tracked = m.vault_tracked.saturating_sub(to_u64(sells_total - buys_total)?);
    }
    m.pending_yes = m.pending_yes.checked_add(minted_yes).ok_or(PredicantError::Overflow)?;
    m.pending_no = m.pending_no.checked_add(minted_no).ok_or(PredicantError::Overflow)?;
    m.next_to_clear += 1;
    if m.next_to_clear == m.next_batch_id {
        m.open_batch_live = false;
    }
    m.volume = m.volume.saturating_add(to_u64(buys_total + sells_total)?);
    m.trades = m.trades.saturating_add(filled as u64);

    // Solvency: the vault must cover every YES (or every NO) share that exists or is owed.
    ctx.accounts.vault.reload()?;
    ctx.accounts.yes_mint.reload()?;
    ctx.accounts.no_mint.reload()?;
    let liability_yes = ctx.accounts.yes_mint.supply as u128 + m.pending_yes as u128;
    let liability_no = ctx.accounts.no_mint.supply as u128 + m.pending_no as u128;
    require!(
        ctx.accounts.vault.amount as u128 >= liability_yes.max(liability_no),
        PredicantError::Insolvent
    );

    let marginal = lmsr::price_yes(&m.lmsr());
    let b = &mut ctx.accounts.batch;
    b.status = batch_status::CLEARED;
    b.cleared_slot = clock.slot;
    b.cleared_by = ctx.accounts.keeper.key();
    b.price_yes_e12 = if c.yes_traded { c.price_yes.e12() } else { 0 };
    b.price_no_e12 = if c.no_traded { c.price_no.e12() } else { 0 };

    emit!(BatchCleared {
        market: market_key,
        batch: b.key(),
        batch_id: b.id,
        filled,
        excluded,
        net_yes: d_yes,
        net_no: d_no,
        price_yes_e12: b.price_yes_e12,
        price_no_e12: b.price_no_e12,
        marginal_yes_e12: (marginal * Fx::from_num(E12 as u64)).to_num::<u64>(),
        volume: to_u64(buys_total + sells_total)?,
        fees: to_u64(fees_total)?,
        keeper: ctx.accounts.keeper.key(),
        keeper_reward,
    });
    Ok(())
}

// ---------------------------------------------------------------- claim_order

#[derive(Accounts)]
#[instruction(index: u8)]
pub struct ClaimOrder<'info> {
    /// Anyone may push a claim; they pay rent for any token account it creates.
    #[account(mut)]
    pub payer: Signer<'info>,

    #[account(mut, has_one = collateral_mint)]
    pub market: Box<Account<'info, Market>>,

    #[account(mut, has_one = market)]
    pub batch: Box<Account<'info, Batch>>,

    /// CHECK: must equal the order's owner (checked in the handler).
    pub owner: UncheckedAccount<'info>,

    pub collateral_mint: Box<InterfaceAccount<'info, Mint>>,

    /// The outcome mint of the order's side.
    #[account(mut)]
    pub outcome_mint: Box<InterfaceAccount<'info, Mint>>,

    #[account(
        init_if_needed, payer = payer,
        associated_token::mint = collateral_mint,
        associated_token::authority = owner,
        associated_token::token_program = collateral_program,
    )]
    pub owner_collateral: Box<InterfaceAccount<'info, TokenAccount>>,

    #[account(
        init_if_needed, payer = payer,
        associated_token::mint = outcome_mint,
        associated_token::authority = owner,
        associated_token::token_program = outcome_program,
    )]
    pub owner_outcome: Box<InterfaceAccount<'info, TokenAccount>>,

    #[account(mut, seeds = [b"escrow", market.key().as_ref()], bump)]
    pub escrow: Box<InterfaceAccount<'info, TokenAccount>>,

    /// The market's escrow for the order's outcome token (returns excluded sells).
    #[account(mut)]
    pub escrow_outcome: Box<InterfaceAccount<'info, TokenAccount>>,

    pub collateral_program: Interface<'info, TokenInterface>,
    pub outcome_program: Program<'info, Token2022>,
    pub associated_token_program: Program<'info, AssociatedToken>,
    pub system_program: Program<'info, System>,
}

pub fn claim_order(ctx: Context<ClaimOrder>, index: u8) -> Result<()> {
    let market_key = ctx.accounts.market.key();
    let i = index as usize;
    let o = *ctx.accounts.batch.orders.get(i).ok_or(PredicantError::NothingToClaim)?;
    require!(ctx.accounts.batch.status == batch_status::CLEARED, PredicantError::NotCleared);
    require!(o.state == order_state::FILLED || o.state == order_state::EXCLUDED, PredicantError::AlreadyClaimed);
    require_keys_eq!(ctx.accounts.owner.key(), o.owner, PredicantError::WrongOwner);
    {
        let m = &ctx.accounts.market;
        let (want_mint, seed): (Pubkey, &[u8]) =
            if o.side == side::YES { (m.yes_mint, b"escrow_yes") } else { (m.no_mint, b"escrow_no") };
        require_keys_eq!(ctx.accounts.outcome_mint.key(), want_mint, PredicantError::WrongOwner);
        let (want_escrow, _) = Pubkey::find_program_address(&[seed, market_key.as_ref()], ctx.program_id);
        require_keys_eq!(ctx.accounts.escrow_outcome.key(), want_escrow, PredicantError::WrongOwner);
    }

    let decimals = ctx.accounts.collateral_mint.decimals;
    let m = &ctx.accounts.market;
    let bump = [m.bump];
    let seeds = m.signer_seeds(&bump);
    let signer: &[&[&[u8]]] = &[&seeds];
    let cp = ctx.accounts.collateral_program.to_account_info();
    let op = ctx.accounts.outcome_program.to_account_info();
    let cmint = ctx.accounts.collateral_mint.to_account_info();
    let market_ai = ctx.accounts.market.to_account_info();
    let escrow = ctx.accounts.escrow.to_account_info();
    let to_coll = ctx.accounts.owner_collateral.to_account_info();

    let mut paid_out: u64 = 0;
    match (o.state, o.is_buy) {
        (order_state::FILLED, true) => {
            util::mint_to(&op, &ctx.accounts.outcome_mint.to_account_info(),
                &ctx.accounts.owner_outcome.to_account_info(), &market_ai, o.shares, signer)?;
            let refund = o.limit - o.amount - o.fee;
            util::transfer(&cp, &escrow, &cmint, &to_coll, &market_ai, refund, decimals, signer)?;
            paid_out = refund;
            let m = &mut ctx.accounts.market;
            if o.side == side::YES {
                m.pending_yes -= o.shares;
            } else {
                m.pending_no -= o.shares;
            }
        }
        (order_state::FILLED, false) => {
            let net = o.amount - o.fee;
            util::transfer(&cp, &escrow, &cmint, &to_coll, &market_ai, net, decimals, signer)?;
            paid_out = net;
        }
        (order_state::EXCLUDED, true) => {
            util::transfer(&cp, &escrow, &cmint, &to_coll, &market_ai, o.limit, decimals, signer)?;
            paid_out = o.limit;
        }
        (order_state::EXCLUDED, false) => {
            // Burn the escrowed shares and mint the same number to the owner,
            // rather than transferring them: a transfer into an account that
            // requires memos would fail, and one owner could then keep the
            // batch from ever closing. Supply is unchanged.
            let mint = ctx.accounts.outcome_mint.to_account_info();
            util::burn(&op, &mint, &ctx.accounts.escrow_outcome.to_account_info(), &market_ai, o.shares, signer)?;
            util::mint_to(&op, &mint, &ctx.accounts.owner_outcome.to_account_info(), &market_ai, o.shares, signer)?;
        }
        _ => return err!(PredicantError::AlreadyClaimed),
    }

    let b = &mut ctx.accounts.batch;
    b.orders[i].state = order_state::CLAIMED;
    b.claimed += 1;
    emit!(OrderClaimed {
        market: market_key,
        batch_id: b.id,
        index,
        owner: o.owner,
        state: o.state,
        side: o.side,
        is_buy: o.is_buy,
        shares: o.shares,
        filled_amount: o.amount,
        paid_out,
        fee: o.fee,
    });
    Ok(())
}

// ---------------------------------------------------------------- close_batch

#[derive(Accounts)]
pub struct CloseBatch<'info> {
    /// CHECK: receives the batch's rent; must be the account that opened it.
    #[account(mut)]
    pub opened_by: UncheckedAccount<'info>,
    #[account(
        mut,
        close = opened_by,
        constraint = batch.opened_by == opened_by.key() @ PredicantError::WrongOwner,
        constraint = batch.status == batch_status::CLEARED @ PredicantError::NotCleared,
        constraint = batch.claimed as usize == batch.orders.len() @ PredicantError::ClaimsOutstanding,
    )]
    pub batch: Box<Account<'info, Batch>>,
}

pub fn close_batch(_ctx: Context<CloseBatch>) -> Result<()> {
    Ok(())
}

// ---------------------------------------------------------------- complete sets

#[derive(Accounts)]
pub struct Sets<'info> {
    #[account(mut)]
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
    #[account(mut, token::mint = collateral_mint, token::authority = owner)]
    pub owner_collateral: Box<InterfaceAccount<'info, TokenAccount>>,
    #[account(
        init_if_needed, payer = owner,
        associated_token::mint = yes_mint, associated_token::authority = owner,
        associated_token::token_program = outcome_program,
    )]
    pub owner_yes: Box<InterfaceAccount<'info, TokenAccount>>,
    #[account(
        init_if_needed, payer = owner,
        associated_token::mint = no_mint, associated_token::authority = owner,
        associated_token::token_program = outcome_program,
    )]
    pub owner_no: Box<InterfaceAccount<'info, TokenAccount>>,
    pub collateral_program: Interface<'info, TokenInterface>,
    pub outcome_program: Program<'info, Token2022>,
    pub associated_token_program: Program<'info, AssociatedToken>,
    pub system_program: Program<'info, System>,
}

/// Deposit `amount` collateral for `amount` YES and `amount` NO (mint = true),
/// or burn a pair back into collateral (mint = false). Never moves the price.
pub fn sets(ctx: Context<Sets>, amount: u64, mint: bool) -> Result<()> {
    require!(amount > 0, PredicantError::ZeroAmount);
    require!(ctx.accounts.market.opened, PredicantError::WrongPhase);
    require!(ctx.accounts.market.status != status::SETTLED, PredicantError::AlreadySettled);
    if mint {
        require!(
            Clock::get()?.unix_timestamp < ctx.accounts.market.close_ts,
            PredicantError::TradingClosed
        );
        let projected = ctx.accounts.market.vault_counted(ctx.accounts.vault.amount) as u128
            + ctx.accounts.market.escrowed_buys as u128
            + amount as u128;
        require!(projected <= ctx.accounts.market.max_vault as u128, PredicantError::SecurityBudgetFull);
    }
    let decimals = ctx.accounts.collateral_mint.decimals;
    let m = &ctx.accounts.market;
    let bump = [m.bump];
    let seeds = m.signer_seeds(&bump);
    let signer: &[&[&[u8]]] = &[&seeds];
    let cp = ctx.accounts.collateral_program.to_account_info();
    let op = ctx.accounts.outcome_program.to_account_info();
    let market_ai = ctx.accounts.market.to_account_info();
    let owner = ctx.accounts.owner.to_account_info();
    if mint {
        util::transfer(&cp, &ctx.accounts.owner_collateral.to_account_info(),
            &ctx.accounts.collateral_mint.to_account_info(), &ctx.accounts.vault.to_account_info(),
            &owner, amount, decimals, &[])?;
        util::mint_to(&op, &ctx.accounts.yes_mint.to_account_info(), &ctx.accounts.owner_yes.to_account_info(), &market_ai, amount, signer)?;
        util::mint_to(&op, &ctx.accounts.no_mint.to_account_info(), &ctx.accounts.owner_no.to_account_info(), &market_ai, amount, signer)?;
    } else {
        util::burn(&op, &ctx.accounts.yes_mint.to_account_info(), &ctx.accounts.owner_yes.to_account_info(), &owner, amount, &[])?;
        util::burn(&op, &ctx.accounts.no_mint.to_account_info(), &ctx.accounts.owner_no.to_account_info(), &owner, amount, &[])?;
        util::transfer(&cp, &ctx.accounts.vault.to_account_info(),
            &ctx.accounts.collateral_mint.to_account_info(), &ctx.accounts.owner_collateral.to_account_info(),
            &market_ai, amount, decimals, signer)?;
    }
    let m = &mut ctx.accounts.market;
    m.vault_tracked = if mint { m.vault_tracked.saturating_add(amount) } else { m.vault_tracked.saturating_sub(amount) };
    emit!(SetsMinted { market: m.key(), owner: owner.key(), amount, minted: mint });
    Ok(())
}
