use anchor_lang::prelude::*;
use anchor_lang::system_program;
use anchor_spl::token_2022::Token2022;
use anchor_spl::token_2022_extensions::spl_token_metadata_interface::state::TokenMetadata;
use anchor_spl::token_interface::{
    token_metadata_initialize, Mint, TokenAccount, TokenInterface, TokenMetadataInitialize,
};

use crate::errors::PredicantError;
use crate::events::MarketCreated;
use crate::lmsr;
use crate::state::*;
use crate::util;

/// The highest trading fee rate: 0.07 (see `clearing::fee`).
pub const MAX_FEE_RATE_BPS: u16 = 700;
/// After close + grace, how long a market may still need its witnesses
/// (a challenge window and a re-check).
pub const OBLIGATION_MARGIN_SECS: i64 = 3_600;
/// Batches collect for at least this many slots (~1 s at 200 ms slots), so
/// one order can't race another into the same slot boundary.
pub const MIN_BATCH_SLOTS: u16 = 5;
/// Long enough to gather and post a contradiction: ~2 minutes at 200 ms slots.
pub const MIN_WEB_CHALLENGE_SLOTS: u32 = 600;
pub const MAX_CHALLENGE_SLOTS: u32 = 864_000; // ~48 hours at 200 ms slots

/// Price markets need a real window for an earlier reading to replace a later
/// one (~2 minutes at 200 ms slots). Also applied when a reading is posted,
/// so markets created with less get it too.
pub const MIN_PRICE_CHALLENGE_SLOTS: u32 = 600;
/// Before-deadline markets: how long, at least, NO evidence can be posted
/// (from close + max_age to close + grace).
pub const MIN_NO_WINDOW_SECS: u32 = 300;
/// A market must leave at least this long for trading when it's created.
pub const MIN_TRADING_SECS: i64 = 60;

/// The smallest placement fee: a hundredth of one unit of collateral (at
/// least one base unit), so filling a batch with junk orders costs something.
pub fn min_order_fee(decimals: u8) -> u64 {
    (10u64.pow(decimals as u32) / 100).max(1)
}
/// A price market's readings are taken at close, +30 s and +60 s; the last
/// one needs at least 30 s to find an update.
pub const MIN_PRICE_DELAY_SECS: u32 = (PRICE_SPACING_SECS as u32) * (PRICE_READINGS as u32);

#[derive(Accounts)]
#[instruction(event_id: [u8; 32])]
pub struct CreateMarket<'info> {
    #[account(mut)]
    pub creator: Signer<'info>,

    #[account(
        init,
        payer = creator,
        space = 8 + Market::INIT_SPACE,
        seeds = [Market::SEED, event_id.as_ref(), creator.key().as_ref()],
        bump,
    )]
    pub market: Box<Account<'info, Market>>,

    #[account(mint::token_program = collateral_program)]
    pub collateral_mint: Box<InterfaceAccount<'info, Mint>>,

    #[account(
        init,
        payer = creator,
        seeds = [b"yes", market.key().as_ref()],
        bump,
        mint::decimals = collateral_mint.decimals,
        mint::authority = market,
        mint::token_program = outcome_program,
        extensions::metadata_pointer::authority = market,
        extensions::metadata_pointer::metadata_address = yes_mint,
    )]
    pub yes_mint: Box<InterfaceAccount<'info, Mint>>,

    #[account(
        init,
        payer = creator,
        seeds = [b"no", market.key().as_ref()],
        bump,
        mint::decimals = collateral_mint.decimals,
        mint::authority = market,
        mint::token_program = outcome_program,
        extensions::metadata_pointer::authority = market,
        extensions::metadata_pointer::metadata_address = no_mint,
    )]
    pub no_mint: Box<InterfaceAccount<'info, Mint>>,

    pub collateral_program: Interface<'info, TokenInterface>,
    pub outcome_program: Program<'info, Token2022>,
    pub system_program: Program<'info, System>,
}

fn validate(spec: &EventSpec, params: &MarketParams, now: i64) -> Result<()> {
    require!(spec.version == 1, PredicantError::BadRule);
    require!(
        spec.close_ts >= now + 60 && spec.close_ts <= now + 5 * 365 * 86_400,
        PredicantError::BadCloseTime
    );
    require!(params.b >= 1_000, PredicantError::LiquidityTooSmall);
    require!(params.b <= crate::lmsr::MAX_B, PredicantError::BadRule);
    require!(
        (100..=9900).contains(&params.initial_price_bps),
        PredicantError::BadOpeningPrice
    );
    require!(params.fee_bps <= MAX_FEE_RATE_BPS, PredicantError::FeeTooHigh);
    require!(
        (MIN_BATCH_SLOTS..=150).contains(&params.batch_slots),
        PredicantError::BadBatchLength
    );
    require!(params.challenge_slots <= MAX_CHALLENGE_SLOTS, PredicantError::BadRule);
    require!(trading_end(spec.close_ts, 0, &spec.rule, params.batch_slots) >= now + MIN_TRADING_SECS, PredicantError::BadCloseTime);
    require!(params.clear_reward <= params.clear_reserve, PredicantError::BadRule);
    // Otherwise a keeper could place one tiny order per batch, clear it and
    // drain the reserve.
    require!(params.clear_reward <= params.order_fee, PredicantError::BadRule);
    if !matches!(spec.rule, Rule::WebProof { .. }) {
        require!(params.witness_fee == 0, PredicantError::BadRule);
    }
    match &spec.rule {
        Rule::PythPrice { feed_id, max_conf_bps, max_delay_secs, expo, mint, test, witnesses, threshold } => {
            require!(*max_conf_bps > 0 && *max_conf_bps <= 10_000, PredicantError::BadRule);
            // Room for the last reading time (close + 60 s) plus 30 s to find an update.
            require!(*max_delay_secs >= MIN_PRICE_DELAY_SECS && *max_delay_secs <= 86_400, PredicantError::BadRule);
            require!((-18..=0).contains(expo), PredicantError::BadRule);
            require!(params.challenge_slots >= MIN_PRICE_CHALLENGE_SLOTS, PredicantError::BadRule);
            require!(*mint != Pubkey::default(), PredicantError::BadRule);
            require!(crate::instructions::price::feed_matches_mint(feed_id, mint, *expo), PredicantError::FeedNotForMint);
            match *test {
                PriceTest::Level { .. } => {}
                PriceTest::Move { bps } => require!(bps != 0 && bps >= -9_999 && bps <= 100_000, PredicantError::BadRule),
                PriceTest::Range { low, high } => require!(low >= 0 && low < high, PredicantError::BadRule),
            }
            // The same panel rules as web markets: n ≥ 3f + 1, n − f readings.
            require!(!witnesses.is_empty() && witnesses.len() <= 5, PredicantError::BadRule);
            for (i, w) in witnesses.iter().enumerate() {
                require!(!witnesses[..i].contains(w), PredicantError::BadRule);
            }
            let n = witnesses.len();
            require!(*threshold >= 1 && (*threshold as usize) <= n && *threshold <= 4, PredicantError::BadRule);
            let f = n - *threshold as usize;
            require!(n >= 3 * f + 1, PredicantError::BadRule);
        }
        // A balance can be staged around the observation inside one bundle
        // (anyone can move tokens in, observe, move them out): retired for
        // good. A supply can be staged the same way by whoever controls the
        // mint: retired until a manipulation-resistant reading exists.
        // Existing markets of both kinds still observe and settle.
        Rule::TokenSupply { .. } | Rule::TokenBalance { .. } => return err!(PredicantError::TokenStateRetired),
        Rule::Question { .. } => return err!(PredicantError::QuestionsRetired),
        Rule::WebProof { sources, sources_needed, witnesses, threshold, max_age_secs, grace_secs, mode, observe_after } => {
            require!(!sources.is_empty() && sources.len() <= 3, PredicantError::BadRule);
            require!(*sources_needed >= 1 && (*sources_needed as usize) <= sources.len(), PredicantError::BadRule);
            for (i, src) in sources.iter().enumerate() {
                require!(!sources[..i].contains(src), PredicantError::BadRule);
                validate_source(&src.url, &src.check, *mode)?;
            }
            // Evidence may arrive up to a week after close; after that, INVALID.
            require!((60..=604_800).contains(grace_secs), PredicantError::BadRule);
            require!(*grace_secs >= *max_age_secs, PredicantError::BadRule);
            require!(*observe_after >= 0 && *observe_after <= spec.close_ts + *grace_secs as i64, PredicantError::BadRule);
            match mode {
                // A before-deadline YES needs readings from before close, and a
                // NO a real window to be posted in.
                WebMode::BeforeDeadline => {
                    require!(*observe_after < spec.close_ts, PredicantError::BadRule);
                    require!(*grace_secs >= *max_age_secs + MIN_NO_WINDOW_SECS, PredicantError::BadRule);
                }
                // Trading ends by observe_after (see state::trading_end), so it
                // must be set, after the market opens.
                WebMode::FinalResult => require!(*observe_after > now, PredicantError::BadRule),
            }
            // Long enough for a contradiction to be posted.
            require!(params.challenge_slots >= MIN_WEB_CHALLENGE_SLOTS, PredicantError::BadRule);
            require!(!witnesses.is_empty() && witnesses.len() <= 5, PredicantError::BadRule);
            for (i, w) in witnesses.iter().enumerate() {
                require!(!witnesses[..i].contains(w), PredicantError::BadRule);
            }
            // Fault tolerance f = n − k with n ≥ 3f + 1: a claim needs n − f
            // signatures and a challenge f + 1. (1–3 witnesses: all must sign;
            // 4 or 5: one may be faulty.) At most 4 sightings per claim, so the
            // evidence fits in one transaction.
            let n = witnesses.len();
            require!(*threshold >= 1 && (*threshold as usize) <= n && *threshold <= 4, PredicantError::BadRule);
            let f = n - *threshold as usize;
            require!(n >= 3 * f + 1, PredicantError::BadRule);
            require!((30..=600).contains(max_age_secs), PredicantError::BadRule);
        }
    }
    Ok(())
}

pub fn handler<'info>(
    ctx: Context<'info, CreateMarket<'info>>,
    event_id: [u8; 32],
    spec: EventSpec,
    params: MarketParams,
) -> Result<()> {
    let clock = Clock::get()?;
    require!(spec.event_id() == event_id, PredicantError::EventIdMismatch);
    // Classic SPL Token collateral only: Token-2022 extensions (transfer fees,
    // hooks, permanent delegates) would break the market's accounting.
    require_keys_eq!(
        ctx.accounts.collateral_program.key(),
        anchor_spl::token::ID,
        PredicantError::UnsupportedCollateral
    );
    validate(&spec, &params, clock.unix_timestamp)?;
    // Every listed witness must be registered and active when the market opens
    // (their Witness accounts are passed as remaining accounts, in order,
    // writable), and each takes on this market: its stake stays locked until
    // the market can no longer need its evidence.
    if let Rule::WebProof { witnesses, grace_secs, .. } = &spec.rule {
        require!(ctx.remaining_accounts.len() == witnesses.len(), PredicantError::WitnessInactive);
        // Through close, grace, the challenge window (at a conservative 1 s
        // per slot) and a margin.
        let until = spec.close_ts + *grace_secs as i64 + params.challenge_slots as i64 + OBLIGATION_MARGIN_SECS;
        for (address, info) in witnesses.iter().zip(ctx.remaining_accounts.iter()) {
            let (want, _) = Pubkey::find_program_address(&[Witness::SEED, address.as_ref()], ctx.program_id);
            require_keys_eq!(info.key(), want, PredicantError::WitnessInactive);
            let mut w: Account<Witness> = Account::try_from(info)?;
            require!(w.active(), PredicantError::WitnessInactive);
            // Only as far ahead as the witness's operator agreed to.
            let horizon = if w.max_obligation_secs == 0 { Witness::DEFAULT_MAX_OBLIGATION_SECS } else { w.max_obligation_secs };
            require!(until - clock.unix_timestamp <= horizon as i64, PredicantError::WitnessHorizon);
            w.obligations_until = w.obligations_until.max(until);
            w.exit(ctx.program_id)?;
        }
    }

    let (q_yes, q_no, subsidy) = lmsr::opening(params.b, params.initial_price_bps);

    let m = &mut ctx.accounts.market;
    m.version = 2;
    m.bump = ctx.bumps.market;
    m.event_id = event_id;
    m.creator = ctx.accounts.creator.key();
    m.rule = spec.rule;
    m.close_ts = spec.close_ts;
    m.created_ts = clock.unix_timestamp;
    m.created_slot = clock.slot;
    m.opened = false;
    m.collateral_mint = ctx.accounts.collateral_mint.key();
    // Whole shares must fit the per-order cap (see clearing::MAX_ORDER_SHARES).
    require!(ctx.accounts.collateral_mint.decimals <= 6, PredicantError::TooManyDecimals);
    require!(params.order_fee >= min_order_fee(ctx.accounts.collateral_mint.decimals), PredicantError::OrderFeeTooLow);
    m.collateral_decimals = ctx.accounts.collateral_mint.decimals;
    m.collateral_program = ctx.accounts.collateral_program.key();
    m.yes_mint = ctx.accounts.yes_mint.key();
    m.no_mint = ctx.accounts.no_mint.key();
    m.b = params.b;
    m.q_yes = q_yes;
    m.q_no = q_no;
    m.subsidy = subsidy;
    m.initial_price_bps = params.initial_price_bps;
    m.fee_bps = params.fee_bps;
    m.witness_fee = params.witness_fee;
    m.witness_budget = match &m.rule {
        Rule::WebProof { witnesses, .. } => params.witness_fee.checked_mul(witnesses.len() as u64).ok_or(PredicantError::Overflow)?,
        _ => 0,
    };
    m.clear_reward = params.clear_reward;
    m.clear_budget = params.clear_reserve;
    m.order_fee = params.order_fee;
    m.batch_slots = params.batch_slots;
    m.challenge_slots = params.challenge_slots;
    m.keeper_bounty = params.keeper_bounty;
    m.max_vault = if params.max_vault == 0 { u64::MAX } else { params.max_vault };
    m.status = status::TRADING;
    m.outcome = outcome::NONE;

    // Token-2022 metadata on each outcome mint, held in the mint itself.
    // The name carries the event id so wallets can't be shown a misleading label.
    let short: String = event_id[..4].iter().map(|b| format!("{b:02x}")).collect();
    let bump = [m.bump];
    let creator_key = m.creator;
    let seeds: [&[u8]; 4] = [Market::SEED, event_id.as_ref(), creator_key.as_ref(), &bump];
    let signer: &[&[&[u8]]] = &[&seeds];

    for (mint, name, symbol) in [
        (ctx.accounts.yes_mint.to_account_info(), format!("Predicant YES {short}"), "pYES"),
        (ctx.accounts.no_mint.to_account_info(), format!("Predicant NO {short}"), "pNO"),
    ] {
        let meta = TokenMetadata {
            name: name.clone(),
            symbol: symbol.to_string(),
            uri: String::new(),
            ..Default::default()
        };
        let extra = meta.tlv_size_of().map_err(|_| PredicantError::Overflow)?;
        let new_len = mint.data_len() + extra;
        let need = Rent::get()?.minimum_balance(new_len).saturating_sub(mint.lamports());
        if need > 0 {
            system_program::transfer(
                CpiContext::new(
                    ctx.accounts.system_program.key(),
                    system_program::Transfer {
                        from: ctx.accounts.creator.to_account_info(),
                        to: mint.clone(),
                    },
                ),
                need,
            )?;
        }
        token_metadata_initialize(
            CpiContext::new_with_signer(
                ctx.accounts.outcome_program.key(),
                TokenMetadataInitialize {
                    program_id: ctx.accounts.outcome_program.to_account_info(),
                    mint: mint.clone(),
                    metadata: mint.clone(),
                    mint_authority: ctx.accounts.market.to_account_info(),
                    update_authority: ctx.accounts.market.to_account_info(),
                },
                signer,
            ),
            name,
            symbol.to_string(),
            String::new(),
        )?;
    }

    let m = &ctx.accounts.market;
    emit!(MarketCreated {
        market: m.key(),
        event_id,
        creator: m.creator,
        close_ts: m.close_ts,
        b: m.b,
        subsidy: m.subsidy,
        initial_price_bps: m.initial_price_bps,
    });
    let _ = util::MINT_SUPPLY_OFFSET;
    Ok(())
}

/// Second step: create the market's token accounts and fund the subsidy and
/// keeper bounty. Trading is possible once this has run.
#[derive(Accounts)]
pub struct OpenMarket<'info> {
    #[account(mut)]
    pub creator: Signer<'info>,

    #[account(mut, has_one = creator, has_one = collateral_mint, has_one = yes_mint, has_one = no_mint)]
    pub market: Box<Account<'info, Market>>,

    #[account(mint::token_program = collateral_program)]
    pub collateral_mint: Box<InterfaceAccount<'info, Mint>>,
    pub yes_mint: Box<InterfaceAccount<'info, Mint>>,
    pub no_mint: Box<InterfaceAccount<'info, Mint>>,

    #[account(
        init, payer = creator, seeds = [b"vault", market.key().as_ref()], bump,
        token::mint = collateral_mint, token::authority = market, token::token_program = collateral_program,
    )]
    pub vault: Box<InterfaceAccount<'info, TokenAccount>>,

    #[account(
        init, payer = creator, seeds = [b"fees", market.key().as_ref()], bump,
        token::mint = collateral_mint, token::authority = market, token::token_program = collateral_program,
    )]
    pub fee_vault: Box<InterfaceAccount<'info, TokenAccount>>,

    #[account(
        init, payer = creator, seeds = [b"escrow", market.key().as_ref()], bump,
        token::mint = collateral_mint, token::authority = market, token::token_program = collateral_program,
    )]
    pub escrow: Box<InterfaceAccount<'info, TokenAccount>>,

    #[account(
        init, payer = creator, seeds = [b"escrow_yes", market.key().as_ref()], bump,
        token::mint = yes_mint, token::authority = market, token::token_program = outcome_program,
    )]
    pub escrow_yes: Box<InterfaceAccount<'info, TokenAccount>>,

    #[account(
        init, payer = creator, seeds = [b"escrow_no", market.key().as_ref()], bump,
        token::mint = no_mint, token::authority = market, token::token_program = outcome_program,
    )]
    pub escrow_no: Box<InterfaceAccount<'info, TokenAccount>>,

    #[account(mut, token::mint = collateral_mint, token::authority = creator, token::token_program = collateral_program)]
    pub creator_collateral: Box<InterfaceAccount<'info, TokenAccount>>,

    pub collateral_program: Interface<'info, TokenInterface>,
    pub outcome_program: Program<'info, Token2022>,
    pub system_program: Program<'info, System>,
}

pub fn open_handler(ctx: Context<OpenMarket>) -> Result<()> {
    let now = Clock::get()?.unix_timestamp;
    require!(!ctx.accounts.market.opened, PredicantError::WrongPhase);
    // A market that can no longer trade can't be opened (nor observed and
    // then opened to hand its bounty to an early observer).
    require!(ctx.accounts.market.status == status::TRADING && now < ctx.accounts.market.trading_end(), PredicantError::TradingClosed);
    crate::instructions::price::require_qualified(&ctx.accounts.market, now)?;
    let decimals = ctx.accounts.collateral_mint.decimals;
    // A web-proof market's money is capped at 20× the stake of its cheapest
    // quorum (stake_cap): an honesty device, not insurance. Remaining
    // accounts: the SOL/USD PriceUpdateV2, then each listed witness in order.
    // Their stake can't leave before the market's obligations end: create
    // set each witness's obligations_until past close, grace and the
    // challenge window, and withdraw_stake waits for it.
    if let Rule::WebProof { witnesses, threshold, .. } = &ctx.accounts.market.rule {
        let ra = ctx.remaining_accounts;
        require!(ra.len() == 1 + witnesses.len(), PredicantError::StakeAccountsMissing);
        let price = crate::stake_cap::sol_usd_floor_e8(&crate::pyth::read_price_update(&ra[0])?, now)?;
        let mut stakes = Vec::with_capacity(witnesses.len());
        for (address, info) in witnesses.iter().zip(ra[1..].iter()) {
            let (want, _) = Pubkey::find_program_address(&[Witness::SEED, address.as_ref()], ctx.program_id);
            require_keys_eq!(info.key(), want, PredicantError::StakeAccountsMissing);
            require_keys_eq!(*info.owner, *ctx.program_id, PredicantError::StakeAccountsMissing);
            let w = Witness::try_deserialize(&mut &info.try_borrow_data()?[..])?;
            if w.can_attest() {
                stakes.push(w.stake);
            }
        }
        let quorum = crate::stake_cap::quorum_stake(&stakes, *threshold).ok_or(PredicantError::StakeQuorumMissing)?;
        let cap = crate::stake_cap::cap(quorum, price, decimals);
        // The vault starts with the subsidy: a cap at or below it leaves no
        // room for a single order, so such a market doesn't open.
        require!(cap > ctx.accounts.market.subsidy, PredicantError::StakeTooSmall);
        let m = &mut ctx.accounts.market;
        m.quorum_stake = quorum;
        m.stake_cap = cap;
        // Clamped, not refused: unlimited (u64::MAX) or above the cap becomes the cap.
        m.max_vault = m.max_vault.min(cap);
    }
    let subsidy = ctx.accounts.market.subsidy;
    let m0 = &ctx.accounts.market;
    let bounty = m0
        .keeper_bounty
        .checked_add(m0.witness_budget)
        .and_then(|x| x.checked_add(m0.clear_budget))
        .ok_or(PredicantError::Overflow)?;
    util::transfer(
        &ctx.accounts.collateral_program.to_account_info(),
        &ctx.accounts.creator_collateral.to_account_info(),
        &ctx.accounts.collateral_mint.to_account_info(),
        &ctx.accounts.vault.to_account_info(),
        &ctx.accounts.creator.to_account_info(),
        subsidy,
        decimals,
        &[],
    )?;
    util::transfer(
        &ctx.accounts.collateral_program.to_account_info(),
        &ctx.accounts.creator_collateral.to_account_info(),
        &ctx.accounts.collateral_mint.to_account_info(),
        &ctx.accounts.escrow.to_account_info(),
        &ctx.accounts.creator.to_account_info(),
        bounty,
        decimals,
        &[],
    )?;
    // Bounty, witness budget and clearing reserve wait in escrow.
    let m = &mut ctx.accounts.market;
    m.escrow_reserved = bounty;
    m.vault_tracked = subsidy;
    m.opened = true;
    // The INVALID price starts at the opening price (see `invalid`).
    m.price_avg_ppm = crate::invalid::spot_ppm(&m.lmsr());
    m.price_avg_ts = now;
    Ok(())
}

/// One listed source: a public https URL and a check that says when its
/// answer is final (a guard or a marker, for final-result markets).
fn validate_source(url: &str, check: &WebCheck, mode: WebMode) -> Result<()> {
    require!(
        url.len() <= 200 && !url.chars().any(|c| c.is_whitespace()) && url_host(url).is_some(),
        PredicantError::BadRule
    );
        let pointer_ok = |p: &str| p.is_empty() || p.starts_with('/');
        let select_ok = |sel: &JsonSelect| match sel {
            JsonSelect::Pointer { pointer } => pointer_ok(pointer) && pointer.len() <= 96,
            JsonSelect::Find { array, key, key_value, field } => {
                pointer_ok(array) && array.len() <= 96 && pointer_ok(field) && field.len() <= 96
                    && key.starts_with('/') && key.len() <= 64 && !key_value.is_empty() && key_value.len() <= 64
            }
        };
        match check {
            WebCheck::TextContains { text, marker, .. } => {
                require!(!text.trim().is_empty() && text.len() <= 96, PredicantError::BadRule);
                // An error or bot-check page must never read as "the text isn't there".
                require!(!marker.trim().is_empty() && marker.len() <= 64, PredicantError::BadRule);
            }
            WebCheck::Json { guard, select, test } => {
                require!(select_ok(select), PredicantError::BadRule);
                match test {
                    JsonTest::Equals { value } => require!(!value.is_empty() && value.len() <= 96, PredicantError::BadRule),
                    JsonTest::Number { decimals, .. } => require!(*decimals <= 18, PredicantError::BadRule),
                    JsonTest::Floor { .. } => {}
                }
                match guard {
                    Some(g) => require!(select_ok(&g.select) && !g.value.is_empty() && g.value.len() <= 64, PredicantError::BadRule),
                    // A final-result market reads evidence at any time, so the page
                    // must say when it is final.
                    None => require!(mode != WebMode::FinalResult, PredicantError::BadRule),
                }
            }
        }
    Ok(())
}

// ---------------------------------------------------------------- set_trading_end

#[derive(Accounts)]
pub struct SetTradingEnd<'info> {
    pub creator: Signer<'info>,
    #[account(mut, has_one = creator)]
    pub market: Box<Account<'info, Market>>,
}

/// Before the market opens, its creator may stop trading before close (a
/// game's start, a while before a price reading): `trading_end_ts` with
/// created < trading_end_ts <= close, or 0 for "at close". Fixed once the
/// market opens, so it can never change after anyone has traded. Only trading
/// moves; readings, evidence, grace and settlement stay keyed on close.
pub fn set_trading_end_handler(ctx: Context<SetTradingEnd>, trading_end_ts: i64) -> Result<()> {
    let now = Clock::get()?.unix_timestamp;
    let m = &mut ctx.accounts.market;
    require!(!m.opened && m.status == status::TRADING, PredicantError::WrongPhase);
    require!(
        trading_end_ts == 0 || (trading_end_ts > m.created_ts && trading_end_ts <= m.close_ts),
        PredicantError::BadCloseTime
    );
    require!(
        trading_end(m.close_ts, trading_end_ts, &m.rule, m.batch_slots) >= now + MIN_TRADING_SECS,
        PredicantError::BadCloseTime
    );
    m.trading_end_ts = trading_end_ts;
    Ok(())
}
