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

pub const MINT_SUPPLY_OFFSET: usize = 36;
pub const TOKEN_AMOUNT_OFFSET: usize = 64;
const MINT_LEN: usize = 82;
const ACCOUNT_LEN: usize = 165;
/// Token-2022 accounts with extensions carry an AccountType byte here.
const ACCOUNT_TYPE_OFFSET: usize = 165;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum TokenKind {
    Mint,
    Account,
}

/// True when the account no longer exists (closed: no lamports, no data, system-owned).
pub fn is_closed(info: &AccountInfo) -> bool {
    info.lamports() == 0 && info.data_len() == 0 && *info.owner == anchor_lang::solana_program::system_program::ID
}

/// Read a mint's `supply` or a token account's `amount`, after checking the
/// account really is an initialized mint or token account of a token program.
pub fn read_token_u64(info: &AccountInfo, kind: TokenKind) -> Result<u64> {
    let owner = *info.owner;
    let token_2022 = owner == anchor_spl::token_2022::ID;
    require!(owner == anchor_spl::token::ID || token_2022, PredicantError::NotTokenAccount);
    let data = info.try_borrow_data()?;
    let (base_len, type_byte, offset) = match kind {
        TokenKind::Mint => (MINT_LEN, 1u8, MINT_SUPPLY_OFFSET),
        TokenKind::Account => (ACCOUNT_LEN, 2u8, TOKEN_AMOUNT_OFFSET),
    };
    let shape_ok = data.len() == base_len
        || (token_2022 && data.len() > ACCOUNT_TYPE_OFFSET && data[ACCOUNT_TYPE_OFFSET] == type_byte);
    require!(shape_ok, PredicantError::NotTokenAccount);
    let initialized = match kind {
        TokenKind::Mint => data[45] == 1,          // is_initialized
        TokenKind::Account => data[108] != 0,      // state: 1 initialized, 2 frozen
    };
    require!(initialized, PredicantError::NotTokenAccount);
    Ok(u64::from_le_bytes(data[offset..offset + 8].try_into().unwrap()))
}

/// The observation must be its own top-level instruction, in a transaction
/// that contains nothing but compute-budget instructions and this one, so the
/// observer cannot change the observed state in the same transaction.
pub fn require_alone_in_transaction(instructions_sysvar: &AccountInfo, program_id: &Pubkey) -> Result<()> {
    use anchor_lang::solana_program::instruction::get_stack_height;
    require!(get_stack_height() == 1, PredicantError::ObservationNotAlone);
    let compute_budget = pubkey!("ComputeBudget111111111111111111111111111111");
    let mut i = 0usize;
    loop {
        match solana_instructions_sysvar::load_instruction_at_checked(i, instructions_sysvar) {
            Ok(ix) => {
                let ok = ix.program_id == compute_budget || ix.program_id == *program_id;
                require!(ok, PredicantError::ObservationNotAlone);
                if ix.program_id == *program_id {
                    // Only one Predicant instruction: this observation.
                    require!(
                        solana_instructions_sysvar::load_current_index_checked(instructions_sysvar)? as usize == i,
                        PredicantError::ObservationNotAlone
                    );
                }
                i += 1;
            }
            Err(_) => break,
        }
    }
    Ok(())
}
