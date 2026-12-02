use anchor_lang::prelude::*;
use anchor_spl::token_interface::{self, Burn, MintTo, TransferChecked};

use crate::errors::PredicantError;

/// Move tokens with `transfer_checked`, signed by `authority` (a PDA when
/// `signer_seeds` is non-empty).
#[allow(clippy::too_many_arguments)]
pub fn transfer<'info>(
    program: &AccountInfo<'info>,
    from: &AccountInfo<'info>,
    mint: &AccountInfo<'info>,
    to: &AccountInfo<'info>,
    authority: &AccountInfo<'info>,
    amount: u64,
    decimals: u8,
    signer_seeds: &[&[&[u8]]],
) -> Result<()> {
    if amount == 0 {
        return Ok(());
    }
    token_interface::transfer_checked(
        CpiContext::new_with_signer(
            *program.key,
            TransferChecked {
                from: from.clone(),
                mint: mint.clone(),
                to: to.clone(),
                authority: authority.clone(),
            },
            signer_seeds,
        ),
        amount,
        decimals,
    )
}

pub fn mint_to<'info>(
    program: &AccountInfo<'info>,
    mint: &AccountInfo<'info>,
    to: &AccountInfo<'info>,
    authority: &AccountInfo<'info>,
    amount: u64,
    signer_seeds: &[&[&[u8]]],
) -> Result<()> {
    if amount == 0 {
        return Ok(());
    }
    token_interface::mint_to(
        CpiContext::new_with_signer(
            *program.key,
            MintTo { mint: mint.clone(), to: to.clone(), authority: authority.clone() },
            signer_seeds,
        ),
        amount,
    )
}

pub fn burn<'info>(
    program: &AccountInfo<'info>,
    mint: &AccountInfo<'info>,
    from: &AccountInfo<'info>,
    authority: &AccountInfo<'info>,
    amount: u64,
    signer_seeds: &[&[&[u8]]],
) -> Result<()> {
    if amount == 0 {
        return Ok(());
    }
    token_interface::burn(
        CpiContext::new_with_signer(
            *program.key,
            Burn { mint: mint.clone(), from: from.clone(), authority: authority.clone() },
            signer_seeds,
        ),
        amount,
    )
}

/// ceil(a * b / c) in u128.
pub fn mul_div_ceil(a: u128, b: u128, c: u128) -> Result<u128> {
    require!(c > 0, PredicantError::Overflow);
    let p = a.checked_mul(b).ok_or(PredicantError::Overflow)?;
    Ok(p.div_ceil(c))
}

/// floor(a * b / c) in u128.
pub fn mul_div_floor(a: u128, b: u128, c: u128) -> Result<u128> {
    require!(c > 0, PredicantError::Overflow);
    let p = a.checked_mul(b).ok_or(PredicantError::Overflow)?;
    Ok(p / c)
}

pub fn to_u64(x: u128) -> Result<u64> {
    u64::try_from(x).map_err(|_| error!(PredicantError::Overflow))
}

/// Read the `amount` of an SPL token account (classic or Token-2022) or the
/// `supply` of a mint, after checking the owner is a token program.
pub fn read_token_u64(info: &AccountInfo, offset: usize) -> Result<u64> {
    let owner = *info.owner;
    require!(
        owner == anchor_spl::token::ID || owner == anchor_spl::token_2022::ID,
        PredicantError::NotTokenAccount
    );
    let data = info.try_borrow_data()?;
    require!(data.len() >= offset + 8, PredicantError::NotTokenAccount);
    Ok(u64::from_le_bytes(data[offset..offset + 8].try_into().unwrap()))
}

pub const MINT_SUPPLY_OFFSET: usize = 36;
pub const TOKEN_AMOUNT_OFFSET: usize = 64;
