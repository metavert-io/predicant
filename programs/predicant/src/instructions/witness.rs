//! The witness registry. Anyone can register a witness key with a SOL stake.
//! A witness that signs two different statements about the same fetch (same
//! URL and check, same second, but a different result or page) can be
//! reported by anyone and loses its stake (half to the reporter, half
//! burned): no judge decides, the signatures prove it. The witness service
//! never signs twice for one URL, check and second, and waits out the second
//! after a restart, so an honest operator running it can't be caught by this.

use anchor_lang::prelude::*;
use anchor_lang::system_program;

use crate::crypto;
use crate::errors::PredicantError;
use crate::events::*;
use crate::state::*;

/// Stake unlocks this many slots after the operator asks to withdraw (~7 days at 200 ms slots).
pub const UNBOND_SLOTS: u64 = 3_024_000;
pub const MIN_STAKE_LAMPORTS: u64 = 100_000_000; // 0.1 SOL
pub const INCINERATOR: Pubkey = pubkey!("1nc1nerator11111111111111111111111111111111");

#[derive(Accounts)]
#[instruction(address: [u8; 20])]
pub struct RegisterWitness<'info> {
    #[account(mut)]
    pub operator: Signer<'info>,
    #[account(
        init, payer = operator, space = 8 + Witness::INIT_SPACE,
        seeds = [Witness::SEED, address.as_ref()], bump,
    )]
    pub witness: Box<Account<'info, Witness>>,
    pub system_program: Program<'info, System>,
}

/// `proof` is the witness key's signature over keccak(REGISTER_DOMAIN ‖ operator),
/// so nobody can register (and later be slashed for) a key they don't hold.
pub fn register_witness(
    ctx: Context<RegisterWitness>,
    address: [u8; 20],
    proof: [u8; 65],
    name: String,
    endpoint: String,
    stake: u64,
    max_obligation_secs: u32,
) -> Result<()> {
    require!(!name.trim().is_empty() && name.len() <= 48, PredicantError::BadRule);
    require!(endpoint.starts_with("https://") && endpoint.len() <= 120, PredicantError::BadRule);
    require!(stake >= MIN_STAKE_LAMPORTS, PredicantError::BadRule);
    let operator = ctx.accounts.operator.key();
    let digest = crypto::keccak(&[Witness::REGISTER_DOMAIN, operator.as_ref()]);
    require!(crypto::recover_address(&digest, &proof)? == address, PredicantError::BadSignature);

    system_program::transfer(
        CpiContext::new(
            ctx.accounts.system_program.key(),
            system_program::Transfer {
                from: ctx.accounts.operator.to_account_info(),
                to: ctx.accounts.witness.to_account_info(),
            },
        ),
        stake,
    )?;
    let clock = Clock::get()?;
    let w = &mut ctx.accounts.witness;
    w.address = address;
    w.operator = operator;
    w.bump = ctx.bumps.witness;
    w.name = name;
    w.endpoint = endpoint;
    w.stake = stake;
    w.registered_slot = clock.slot;
    w.unbond_at_slot = 0;
    w.slashed = false;
    w.max_obligation_secs = if max_obligation_secs == 0 { Witness::DEFAULT_MAX_OBLIGATION_SECS } else { max_obligation_secs };
    emit!(WitnessRegistered { witness: w.key(), address, operator, stake });
    Ok(())
}

#[derive(Accounts)]
pub struct ManageWitness<'info> {
    #[account(mut)]
    pub operator: Signer<'info>,
    #[account(mut, has_one = operator)]
    pub witness: Box<Account<'info, Witness>>,
    pub system_program: Program<'info, System>,
}

pub fn add_stake(ctx: Context<ManageWitness>, amount: u64) -> Result<()> {
    require!(ctx.accounts.witness.active(), PredicantError::WitnessInactive);
    system_program::transfer(
        CpiContext::new(
            ctx.accounts.system_program.key(),
            system_program::Transfer {
                from: ctx.accounts.operator.to_account_info(),
                to: ctx.accounts.witness.to_account_info(),
            },
        ),
        amount,
    )?;
    let w = &mut ctx.accounts.witness;
    w.stake = w.stake.checked_add(amount).ok_or(PredicantError::Overflow)?;
    Ok(())
}

/// Change the name, endpoint or horizon. A shorter horizon applies to new
/// markets only; obligations already taken on stay.
pub fn update_witness(ctx: Context<ManageWitness>, name: String, endpoint: String, max_obligation_secs: u32) -> Result<()> {
    require!(!name.trim().is_empty() && name.len() <= 48, PredicantError::BadRule);
    require!(endpoint.starts_with("https://") && endpoint.len() <= 120, PredicantError::BadRule);
    let w = &mut ctx.accounts.witness;
    w.name = name;
    w.endpoint = endpoint;
    w.max_obligation_secs = if max_obligation_secs == 0 { Witness::DEFAULT_MAX_OBLIGATION_SECS } else { max_obligation_secs };
    Ok(())
}

/// Stop attesting and start the unbonding clock.
pub fn request_unbond(ctx: Context<ManageWitness>) -> Result<()> {
    let w = &mut ctx.accounts.witness;
    require!(w.active(), PredicantError::WitnessInactive);
    w.unbond_at_slot = Clock::get()?.slot + UNBOND_SLOTS;
    Ok(())
}

pub fn withdraw_stake(ctx: Context<ManageWitness>) -> Result<()> {
    let slot = Clock::get()?.slot;
    let stake = {
        let w = &ctx.accounts.witness;
        require!(!w.slashed, PredicantError::WitnessInactive);
        require!(w.unbond_at_slot != 0 && slot >= w.unbond_at_slot, PredicantError::StakeLocked);
        // Not while a market that listed it may still need its evidence.
        require!(Clock::get()?.unix_timestamp > w.obligations_until, PredicantError::StakeLocked);
        w.stake
    };
    **ctx.accounts.witness.to_account_info().try_borrow_mut_lamports()? -= stake;
    **ctx.accounts.operator.to_account_info().try_borrow_mut_lamports()? += stake;
    ctx.accounts.witness.stake = 0;
    Ok(())
}

#[derive(Accounts)]
pub struct SlashWitness<'info> {
    #[account(mut)]
    pub reporter: Signer<'info>,
    #[account(mut)]
    pub witness: Box<Account<'info, Witness>>,
    /// CHECK: the incinerator; half the stake is destroyed so a witness gains
    /// nothing by reporting itself (and nobody profits from a slashing they arranged).
    #[account(mut, address = INCINERATOR)]
    pub incinerator: UncheckedAccount<'info>,
}

pub fn statement_digest(s: &WebStatement) -> Result<[u8; 32]> {
    let bytes = anchor_lang::prelude::borsh::to_vec(s).map_err(|_| error!(PredicantError::Overflow))?;
    Ok(crypto::keccak(&[WebStatement::DOMAIN, &bytes]))
}

/// Two statements signed by the same witness about the same fetch (same URL,
/// same check, same second) that disagree prove it lied at least once.
pub fn slash_witness(
    ctx: Context<SlashWitness>,
    a: WebStatement,
    sig_a: [u8; 65],
    b: WebStatement,
    sig_b: [u8; 65],
) -> Result<()> {
    let address = ctx.accounts.witness.address;
    require!(!ctx.accounts.witness.slashed, PredicantError::WitnessInactive);
    require!(
        a.url == b.url && a.check == b.check && a.fetched_at == b.fetched_at,
        PredicantError::NoEquivocation
    );
    require!(
        a.result != b.result || a.content_sha256 != b.content_sha256 || a.extracted != b.extracted
            || a.http_status != b.http_status,
        PredicantError::NoEquivocation
    );
    require!(crypto::recover_address(&statement_digest(&a)?, &sig_a)? == address, PredicantError::BadSignature);
    require!(crypto::recover_address(&statement_digest(&b)?, &sig_b)? == address, PredicantError::BadSignature);

    let stake = ctx.accounts.witness.stake;
    let reward = stake / 2;
    let burned = stake - reward;
    let w_ai = ctx.accounts.witness.to_account_info();
    **w_ai.try_borrow_mut_lamports()? -= stake;
    **ctx.accounts.reporter.to_account_info().try_borrow_mut_lamports()? += reward;
    **ctx.accounts.incinerator.to_account_info().try_borrow_mut_lamports()? += burned;
    let w = &mut ctx.accounts.witness;
    w.stake = 0;
    w.slashed = true;
    emit!(WitnessSlashed { witness: w.key(), address, reporter: ctx.accounts.reporter.key(), reward, burned });
    Ok(())
}
