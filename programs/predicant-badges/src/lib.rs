//! Predicant badges: non-transferable Token-2022 badges for things people did
//! on Predicant.
//!
//! A separate program from Predicant. It only reads Predicant's accounts (it
//! never invokes Predicant), so it has no access to Predicant's funds or state.
//!
//! Two kinds of proof:
//! - **On-chain** (`claim_onchain`): the claim passes Predicant accounts. The
//!   program checks Predicant owns them, decodes them and checks what they say.
//! - **Attested** (`claim_attested`): the claim carries a voucher signed by
//!   the attester key in `Config`, which a gateway computes from Predicant's
//!   events (history that no longer exists as accounts). Trusted for minting
//!   badges only.
//!
//! Each badge is its own Token-2022 mint (one per wallet, badge and tier):
//! 0 decimals, supply 1, `NonTransferable`, with its metadata in the mint
//! (metadata pointer + token metadata). The owner can burn it and close the
//! account with the token program directly. A receipt per (badge, tier,
//! wallet) means it is minted once; burning is final.

#![allow(unexpected_cfgs)]
#![allow(clippy::result_large_err)]

use anchor_lang::prelude::*;
use anchor_lang::solana_program::program::invoke_signed;
use anchor_lang::system_program;
use anchor_spl::associated_token::{self, AssociatedToken};
use anchor_spl::token_2022::spl_token_2022;
use anchor_spl::token_2022::spl_token_2022::extension::{ExtensionType, StateWithExtensions};
use anchor_spl::token_2022::Token2022;
use anchor_spl::token_2022_extensions::spl_token_metadata_interface::state::TokenMetadata;
use anchor_spl::token_interface;

pub mod catalog;
#[cfg(not(target_os = "solana"))]
pub mod txcheck;
pub mod voucher;

declare_id!("Cq5reR36nhGtJf1NX2DiUQhszozDLDNsmeoMerP9mdAq");

#[cfg(not(feature = "no-entrypoint"))]
solana_security_txt::security_txt! {
    name: "Predicant Badges",
    project_url: "https://github.com/metavert-io/predicant",
    contacts: "link:https://github.com/metavert-io/predicant/security/advisories/new",
    policy: "https://github.com/metavert-io/predicant/blob/main/SECURITY.md",
    source_code: "https://github.com/metavert-io/predicant"
}

/// The Predicant program, whose accounts on-chain badges read.
pub const PREDICANT: Pubkey = predicant::ID;

pub const CONFIG_SEED: &[u8] = b"config";
pub const RECEIPT_SEED: &[u8] = b"receipt";
pub const MINT_SEED: &[u8] = b"mint";

const COMPUTE_BUDGET: Pubkey = pubkey!("ComputeBudget111111111111111111111111111111");

/// The attester whose vouchers mint attested badges. Set once by the
/// program's upgrade authority, who alone can replace it (no other powers).
#[account]
#[derive(InitSpace)]
pub struct Config {
    pub attester: Pubkey,
    pub bump: u8,
}

/// One per (badge, tier, wallet): this badge was minted, so it never is again.
#[account]
#[derive(InitSpace)]
pub struct Receipt {
    pub wallet: Pubkey,
    pub badge: u8,
    pub tier: u8,
    pub mint: Pubkey,
    /// 0 on-chain proof, 1 attested.
    pub proof: u8,
    /// Attested: the voucher's evidence hash. On-chain: the first proof account.
    pub evidence: [u8; 32],
    pub slot: u64,
    pub ts: i64,
    pub bump: u8,
}

pub mod proof_kind {
    pub const ON_CHAIN: u8 = 0;
    pub const ATTESTED: u8 = 1;
}

#[event]
pub struct BadgeClaimed {
    pub wallet: Pubkey,
    pub badge: u8,
    pub tier: u8,
    pub mint: Pubkey,
    pub proof: u8,
    pub evidence: [u8; 32],
}

#[error_code]
pub enum BadgeError {
    #[msg("No such badge, or the wrong tier for it")]
    UnknownBadge,
    #[msg("This badge is proven the other way (on-chain or attested)")]
    WrongProofKind,
    #[msg("A proof account isn't owned by the Predicant program")]
    NotPredicant,
    #[msg("A proof account isn't the Predicant account the badge needs")]
    BadProofAccount,
    #[msg("Proof accounts are missing")]
    MissingProof,
    #[msg("The market hasn't settled YES or NO")]
    NotSettled,
    #[msg("This wallet doesn't hold at least one winning token of that market")]
    NoWinningTokens,
    #[msg("This wallet didn't create that market")]
    NotCreator,
    #[msg("This wallet doesn't operate that witness, or the witness is slashed, unbonding or unstaked")]
    NotActiveWitness,
    #[msg("The instruction before the claim must be the ed25519 check of the voucher")]
    MissingVoucherSignature,
    #[msg("The voucher wasn't signed by the attester")]
    WrongAttester,
    #[msg("The voucher doesn't match this claim (badge, tier, wallet, evidence or expiry)")]
    VoucherMismatch,
    #[msg("The voucher has expired, or is valid for too long")]
    VoucherExpired,
    #[msg("Attested badges are off: no attester is set")]
    NoAttester,
    #[msg("A claim may share its transaction only with compute-budget and ed25519 instructions")]
    NotAlone,
    #[msg("The token account must be the wallet's associated token account for the badge")]
    WrongTokenAccount,
}

#[program]
pub mod predicant_badges {
    use super::*;

    /// Set the attester key. Only the program's upgrade authority, and only once
    /// (the config account can't be created twice).
    pub fn init_config(ctx: Context<InitConfig>, attester: Pubkey) -> Result<()> {
        let c = &mut ctx.accounts.config;
        c.attester = attester;
        c.bump = ctx.bumps.config;
        Ok(())
    }

    /// Replace the attester key (e.g. after a compromise). Only the program's
    /// upgrade authority, which could replace the program anyway; once the
    /// program is made immutable nobody can. `Pubkey::default()` turns attested
    /// badges off.
    pub fn set_attester(ctx: Context<SetAttester>, attester: Pubkey) -> Result<()> {
        ctx.accounts.config.attester = attester;
        Ok(())
    }

    /// Claim a badge proven by Predicant's own accounts (`remaining_accounts`):
    /// - Called It: [market, token account holding the winning side];
    /// - Market Maker: [market];
    /// - Witness: [witness].
    pub fn claim_onchain<'info>(ctx: Context<'info, Claim<'info>>, badge: u8, tier: u8) -> Result<()> {
        let b = catalog::badge(badge).filter(|b| catalog::tier_ok(b, tier)).ok_or(BadgeError::UnknownBadge)?;
        require!(b.proof == catalog::Proof::OnChain, BadgeError::WrongProofKind);
        require_alone(&ctx.accounts.instructions, false)?;
        let owner = ctx.accounts.owner.key();
        let proof = ctx.remaining_accounts;
        require!(!proof.is_empty(), BadgeError::MissingProof);
        match badge {
            catalog::CALLED_IT => {
                require!(proof.len() >= 2, BadgeError::MissingProof);
                let m: predicant::state::Market = predicant_account(&proof[0])?;
                require!(m.status == predicant::state::status::SETTLED, BadgeError::NotSettled);
                let winning = match m.outcome {
                    predicant::state::outcome::YES => m.yes_mint,
                    predicant::state::outcome::NO => m.no_mint,
                    _ => return err!(BadgeError::NotSettled),
                };
                // Outcome tokens are Token-2022; an account any other program
                // owns could say anything.
                let t = &proof[1];
                require_keys_eq!(*t.owner, spl_token_2022::ID, BadgeError::BadProofAccount);
                let data = t.try_borrow_data()?;
                let acc = StateWithExtensions::<spl_token_2022::state::Account>::unpack(&data)
                    .map_err(|_| error!(BadgeError::BadProofAccount))?;
                require_keys_eq!(acc.base.mint, winning, BadgeError::NoWinningTokens);
                require_keys_eq!(acc.base.owner, owner, BadgeError::NoWinningTokens);
                // At least one whole share, so dust gifts don't count.
                let one = 10u64.pow(m.collateral_decimals as u32);
                require!(acc.base.amount >= one, BadgeError::NoWinningTokens);
            }
            catalog::MARKET_MAKER => {
                let m: predicant::state::Market = predicant_account(&proof[0])?;
                require_keys_eq!(m.creator, owner, BadgeError::NotCreator);
                require!(m.status == predicant::state::status::SETTLED, BadgeError::NotSettled);
                require!(
                    m.outcome == predicant::state::outcome::YES || m.outcome == predicant::state::outcome::NO,
                    BadgeError::NotSettled
                );
            }
            catalog::WITNESS => {
                let w: predicant::state::Witness = predicant_account(&proof[0])?;
                require_keys_eq!(w.operator, owner, BadgeError::NotActiveWitness);
                require!(w.active() && w.stake > 0, BadgeError::NotActiveWitness);
            }
            _ => return err!(BadgeError::UnknownBadge),
        }
        let evidence = proof[0].key().to_bytes();
        let bumps = (ctx.bumps.receipt, ctx.bumps.mint);
        mint_badge(ctx.accounts, bumps, b, tier, proof_kind::ON_CHAIN, evidence)
    }

    /// Claim a badge with a voucher from the attester. The instruction just
    /// before this one must be the ed25519 precompile verifying the attester's
    /// signature over `voucher::message(..)` for exactly these arguments.
    /// `remaining_accounts[0]` is the config account (`client::config()`).
    pub fn claim_attested<'info>(ctx: Context<'info, Claim<'info>>, badge: u8, tier: u8, evidence: [u8; 32], expiry: i64) -> Result<()> {
        let b = catalog::badge(badge).filter(|b| catalog::tier_ok(b, tier)).ok_or(BadgeError::UnknownBadge)?;
        require!(b.proof == catalog::Proof::Attested, BadgeError::WrongProofKind);
        let bumps = (ctx.bumps.receipt, ctx.bumps.mint);
        let config_ai = ctx.remaining_accounts.first().ok_or(BadgeError::NoAttester)?;
        // Owner and discriminator (Account::try_from), then the address: the
        // one config PDA, which only init_config can create.
        let config = Account::<Config>::try_from(config_ai).map_err(|_| error!(BadgeError::NoAttester))?;
        let expected_config = Pubkey::create_program_address(&[CONFIG_SEED, &[config.bump]], &crate::ID)
            .map_err(|_| error!(BadgeError::NoAttester))?;
        require_keys_eq!(config_ai.key(), expected_config, BadgeError::NoAttester);
        let attester = config.attester;
        let c = &mut *ctx.accounts;
        require_alone(&c.instructions, true)?;
        require!(attester != Pubkey::default(), BadgeError::NoAttester);

        let now = Clock::get()?.unix_timestamp;
        require!(expiry >= now && expiry <= now + voucher::MAX_VOUCHER_SECS, BadgeError::VoucherExpired);

        let current = solana_instructions_sysvar::load_current_index_checked(&c.instructions)? as usize;
        require!(current > 0, BadgeError::MissingVoucherSignature);
        let ed = solana_instructions_sysvar::load_instruction_at_checked(current - 1, &c.instructions)
            .map_err(|_| error!(BadgeError::MissingVoucherSignature))?;
        require_keys_eq!(ed.program_id, voucher::ED25519_PROGRAM, BadgeError::MissingVoucherSignature);
        let (pk, msg) = voucher::parse_ed25519(&ed.data).ok_or(BadgeError::MissingVoucherSignature)?;
        require!(pk == attester.to_bytes(), BadgeError::WrongAttester);
        let expected = voucher::message(&crate::ID, badge, tier, &c.owner.key(), &evidence, expiry);
        require!(msg == expected.as_slice(), BadgeError::VoucherMismatch);

        mint_badge(c, bumps, b, tier, proof_kind::ATTESTED, evidence)
    }
}

/// Decode a Predicant account after checking Predicant owns it (the
/// discriminator check in `try_deserialize` then fixes its type).
fn predicant_account<T: AccountDeserialize>(ai: &AccountInfo) -> Result<T> {
    require_keys_eq!(*ai.owner, PREDICANT, BadgeError::NotPredicant);
    let data = ai.try_borrow_data()?;
    T::try_deserialize(&mut &data[..]).map_err(|_| error!(BadgeError::BadProofAccount))
}

/// The claim must be a top-level instruction, in a transaction holding only
/// compute-budget instructions, this program's instructions and (attested
/// claims) the ed25519 check. Nothing can lend the wallet tokens, or change a
/// proof account, around the claim inside the same transaction.
fn require_alone(ix_sysvar: &AccountInfo, allow_ed25519: bool) -> Result<()> {
    use anchor_lang::solana_program::instruction::get_stack_height;
    require!(get_stack_height() == 1, BadgeError::NotAlone);
    let mut i = 0usize;
    while let Ok(ix) = solana_instructions_sysvar::load_instruction_at_checked(i, ix_sysvar) {
        let ok = ix.program_id == COMPUTE_BUDGET
            || ix.program_id == crate::ID
            || (allow_ed25519 && ix.program_id == voucher::ED25519_PROGRAM);
        require!(ok, BadgeError::NotAlone);
        i += 1;
    }
    Ok(())
}

/// Create the badge's mint (NonTransferable, metadata in the mint), the
/// wallet's token account, mint one, remove the mint and metadata authorities,
/// and write the receipt.
fn mint_badge<'info>(ctx: &mut Claim<'info>, (receipt_bump, mint_bump): (u8, u8), b: &catalog::Badge, tier: u8, proof: u8, evidence: [u8; 32]) -> Result<()> {
    let owner = ctx.owner.to_account_info();
    let mint = ctx.mint.to_account_info();
    let token_program = ctx.token_program.to_account_info();
    let owner_key = owner.key();
    require_keys_eq!(
        ctx.token_account.key(),
        associated_token::get_associated_token_address_with_program_id(&owner_key, &mint.key(), &spl_token_2022::ID),
        BadgeError::WrongTokenAccount
    );

    let badge_seed = [b.id];
    let tier_seed = [tier];
    let bump = [mint_bump];
    let seeds: [&[u8]; 5] = [MINT_SEED, &badge_seed, &tier_seed, owner_key.as_ref(), &bump];
    let signer: &[&[&[u8]]] = &[&seeds];

    let name = catalog::display_name(b, tier);
    let uri = catalog::metadata_uri(b, tier);
    let fields: Vec<(String, String)> = vec![
        ("badge".into(), b.slug.into()),
        ("tier".into(), catalog::tier_name(tier).unwrap_or("none").into()),
        ("proof".into(), if proof == proof_kind::ON_CHAIN { "on-chain" } else { "attested" }.into()),
    ];
    let meta = TokenMetadata {
        update_authority: Some(mint.key()).try_into().map_err(|_| error!(BadgeError::UnknownBadge))?,
        mint: mint.key(),
        name: name.clone(),
        symbol: catalog::SYMBOL.into(),
        uri: uri.clone(),
        additional_metadata: fields.clone(),
    };
    let base_len = ExtensionType::try_calculate_account_len::<spl_token_2022::state::Mint>(&[
        ExtensionType::NonTransferable,
        ExtensionType::MetadataPointer,
    ])
    .map_err(|_| error!(BadgeError::UnknownBadge))?;
    let meta_len = meta.tlv_size_of().map_err(|_| error!(BadgeError::UnknownBadge))?;
    // Fund the metadata's space now: Token-2022 reallocs the mint as it writes it.
    let lamports = Rent::get()?.minimum_balance(base_len + meta_len);
    let prefunded = mint.lamports();
    if prefunded > 0 && *mint.owner == system_program::ID && mint.data_is_empty() {
        // Anyone can send lamports to this (published) address before the
        // claim, which would make `create_account` fail for good. Take the
        // account over instead, as Anchor's `init` does: pay only what's
        // missing for rent, then size it and hand it to Token-2022.
        let top_up = lamports.saturating_sub(prefunded);
        if top_up > 0 {
            system_program::transfer(
                CpiContext::new(ctx.system_program.key(), system_program::Transfer { from: owner.clone(), to: mint.clone() }),
                top_up,
            )?;
        }
        system_program::allocate(
            CpiContext::new_with_signer(ctx.system_program.key(), system_program::Allocate { account_to_allocate: mint.clone() }, signer),
            base_len as u64,
        )?;
        system_program::assign(
            CpiContext::new_with_signer(ctx.system_program.key(), system_program::Assign { account_to_assign: mint.clone() }, signer),
            &spl_token_2022::ID,
        )?;
    } else {
        // Empty address; or one owned by a program or holding data, which
        // this fails on ("already in use").
        system_program::create_account(
            CpiContext::new_with_signer(
                ctx.system_program.key(),
                system_program::CreateAccount { from: owner.clone(), to: mint.clone() },
                signer,
            ),
            lamports,
            base_len as u64,
            &spl_token_2022::ID,
        )?;
    }

    token_interface::non_transferable_mint_initialize(CpiContext::new(
        spl_token_2022::ID,
        token_interface::NonTransferableMintInitialize { token_program_id: token_program.clone(), mint: mint.clone() },
    ))?;
    token_interface::metadata_pointer_initialize(
        CpiContext::new(
            spl_token_2022::ID,
            token_interface::MetadataPointerInitialize { token_program_id: token_program.clone(), mint: mint.clone() },
        ),
        None,
        Some(mint.key()),
    )?;
    token_interface::initialize_mint2(
        CpiContext::new(spl_token_2022::ID, token_interface::InitializeMint2 { mint: mint.clone() }),
        0,
        &mint.key(),
        None,
    )?;
    token_interface::token_metadata_initialize(
        CpiContext::new_with_signer(
            spl_token_2022::ID,
            token_interface::TokenMetadataInitialize {
                program_id: token_program.clone(),
                mint: mint.clone(),
                metadata: mint.clone(),
                mint_authority: mint.clone(),
                update_authority: mint.clone(),
            },
            signer,
        ),
        name,
        catalog::SYMBOL.into(),
        uri,
    )?;
    for (k, v) in fields {
        token_interface::token_metadata_update_field(
            CpiContext::new_with_signer(
                spl_token_2022::ID,
                token_interface::TokenMetadataUpdateField {
                    program_id: token_program.clone(),
                    metadata: mint.clone(),
                    update_authority: mint.clone(),
                },
                signer,
            ),
            anchor_spl::token_2022_extensions::spl_token_metadata_interface::state::Field::Key(k),
            v,
        )?;
    }

    associated_token::create(CpiContext::new(
        ctx.associated_token_program.key(),
        associated_token::Create {
            payer: owner.clone(),
            associated_token: ctx.token_account.to_account_info(),
            authority: owner.clone(),
            mint: mint.clone(),
            system_program: ctx.system_program.to_account_info(),
            token_program: token_program.clone(),
        },
    ))?;
    token_interface::mint_to(
        CpiContext::new_with_signer(
            spl_token_2022::ID,
            token_interface::MintTo { mint: mint.clone(), to: ctx.token_account.to_account_info(), authority: mint.clone() },
            signer,
        ),
        1,
    )?;
    // Supply is fixed at one, and nobody can change the metadata.
    token_interface::set_authority(
        CpiContext::new_with_signer(
            spl_token_2022::ID,
            token_interface::SetAuthority { current_authority: mint.clone(), account_or_mint: mint.clone() },
            signer,
        ),
        spl_token_2022::instruction::AuthorityType::MintTokens,
        None,
    )?;
    let ix = anchor_spl::token_2022_extensions::spl_token_metadata_interface::instruction::update_authority(
        &spl_token_2022::ID,
        &mint.key(),
        &mint.key(),
        None.try_into().map_err(|_| error!(BadgeError::UnknownBadge))?,
    );
    invoke_signed(&ix, &[token_program.clone(), mint.clone(), mint.clone()], signer)?;

    let clock = Clock::get()?;
    let r = &mut ctx.receipt;
    r.wallet = owner_key;
    r.badge = b.id;
    r.tier = tier;
    r.mint = mint.key();
    r.proof = proof;
    r.evidence = evidence;
    r.slot = clock.slot;
    r.ts = clock.unix_timestamp;
    r.bump = receipt_bump;
    emit!(BadgeClaimed { wallet: owner_key, badge: b.id, tier, mint: mint.key(), proof, evidence });
    Ok(())
}

#[derive(Accounts)]
pub struct InitConfig<'info> {
    #[account(mut)]
    pub authority: Signer<'info>,
    #[account(init, payer = authority, space = 8 + Config::INIT_SPACE, seeds = [CONFIG_SEED], bump)]
    pub config: Account<'info, Config>,
    #[account(constraint = program.programdata_address()? == Some(program_data.key()) @ ErrorCode::ConstraintRaw)]
    pub program: Program<'info, crate::program::PredicantBadges>,
    #[account(constraint = program_data.upgrade_authority_address == Some(authority.key()) @ ErrorCode::ConstraintRaw)]
    pub program_data: Account<'info, ProgramData>,
    pub system_program: Program<'info, System>,
}

#[derive(Accounts)]
pub struct SetAttester<'info> {
    pub authority: Signer<'info>,
    #[account(mut, seeds = [CONFIG_SEED], bump = config.bump)]
    pub config: Account<'info, Config>,
    #[account(constraint = program.programdata_address()? == Some(program_data.key()) @ ErrorCode::ConstraintRaw)]
    pub program: Program<'info, crate::program::PredicantBadges>,
    #[account(constraint = program_data.upgrade_authority_address == Some(authority.key()) @ ErrorCode::ConstraintRaw)]
    pub program_data: Account<'info, ProgramData>,
}

/// Accounts every claim uses. The receipt's `init` is what stops a second mint.
#[derive(Accounts)]
#[instruction(badge: u8, tier: u8)]
pub struct Claim<'info> {
    /// The wallet the badge is for. Signs and pays (fee and rent).
    #[account(mut)]
    pub owner: Signer<'info>,
    #[account(
        init,
        payer = owner,
        space = 8 + Receipt::INIT_SPACE,
        seeds = [RECEIPT_SEED, &[badge], &[tier], owner.key().as_ref()],
        bump,
    )]
    pub receipt: Account<'info, Receipt>,
    /// CHECK: the badge's mint, created here (PDA, so only this program can
    /// give it data or an owner; lamports sent to it beforehand are taken
    /// over, and an address already in use fails the claim).
    #[account(mut, seeds = [MINT_SEED, &[badge], &[tier], owner.key().as_ref()], bump)]
    pub mint: UncheckedAccount<'info>,
    /// CHECK: the owner's associated token account for the mint (checked
    /// against the derived address, created here).
    #[account(mut)]
    pub token_account: UncheckedAccount<'info>,
    /// CHECK: the instructions sysvar.
    #[account(address = solana_instructions_sysvar::ID)]
    pub instructions: UncheckedAccount<'info>,
    pub token_program: Program<'info, Token2022>,
    pub associated_token_program: Program<'info, AssociatedToken>,
    pub system_program: Program<'info, System>,
}

/// Addresses and instruction builders for clients (gateway, CLI, tests).
#[cfg(not(target_os = "solana"))]
pub mod client {
    use super::*;
    use anchor_lang::solana_program::instruction::{AccountMeta, Instruction};
    use anchor_lang::{InstructionData, ToAccountMetas};

    pub fn config() -> Pubkey {
        Pubkey::find_program_address(&[CONFIG_SEED], &crate::ID).0
    }

    pub fn receipt(badge: u8, tier: u8, wallet: &Pubkey) -> Pubkey {
        Pubkey::find_program_address(&[RECEIPT_SEED, &[badge], &[tier], wallet.as_ref()], &crate::ID).0
    }

    pub fn mint(badge: u8, tier: u8, wallet: &Pubkey) -> Pubkey {
        Pubkey::find_program_address(&[MINT_SEED, &[badge], &[tier], wallet.as_ref()], &crate::ID).0
    }

    pub fn token_account(badge: u8, tier: u8, wallet: &Pubkey) -> Pubkey {
        associated_token::get_associated_token_address_with_program_id(wallet, &mint(badge, tier, wallet), &spl_token_2022::ID)
    }

    pub fn program_data() -> Pubkey {
        Pubkey::find_program_address(&[crate::ID.as_ref()], &anchor_lang::solana_program::bpf_loader_upgradeable::ID).0
    }

    fn claim_accounts(badge: u8, tier: u8, owner: &Pubkey) -> crate::accounts::Claim {
        crate::accounts::Claim {
            owner: *owner,
            receipt: receipt(badge, tier, owner),
            mint: mint(badge, tier, owner),
            token_account: token_account(badge, tier, owner),
            instructions: solana_instructions_sysvar::ID,
            token_program: spl_token_2022::ID,
            associated_token_program: anchor_spl::associated_token::ID,
            system_program: anchor_lang::system_program::ID,
        }
    }

    pub fn init_config(authority: &Pubkey, attester: &Pubkey) -> Instruction {
        Instruction {
            program_id: crate::ID,
            accounts: crate::accounts::InitConfig {
                authority: *authority,
                config: config(),
                program: crate::ID,
                program_data: program_data(),
                system_program: anchor_lang::system_program::ID,
            }
            .to_account_metas(None),
            data: crate::instruction::InitConfig { attester: *attester }.data(),
        }
    }

    pub fn set_attester(authority: &Pubkey, attester: &Pubkey) -> Instruction {
        Instruction {
            program_id: crate::ID,
            accounts: crate::accounts::SetAttester { authority: *authority, config: config(), program: crate::ID, program_data: program_data() }
                .to_account_metas(None),
            data: crate::instruction::SetAttester { attester: *attester }.data(),
        }
    }

    /// `proof`: the Predicant accounts the badge reads (see `claim_onchain`).
    pub fn claim_onchain(owner: &Pubkey, badge: u8, proof: &[Pubkey]) -> Instruction {
        let mut accounts = claim_accounts(badge, catalog::NONE, owner).to_account_metas(None);
        accounts.extend(proof.iter().map(|k| AccountMeta::new_readonly(*k, false)));
        Instruction { program_id: crate::ID, accounts, data: crate::instruction::ClaimOnchain { badge, tier: catalog::NONE }.data() }
    }

    pub fn claim_attested(owner: &Pubkey, badge: u8, tier: u8, evidence: [u8; 32], expiry: i64) -> Instruction {
        let mut accounts = claim_accounts(badge, tier, owner).to_account_metas(None);
        accounts.push(AccountMeta::new_readonly(config(), false));
        Instruction { program_id: crate::ID, accounts, data: crate::instruction::ClaimAttested { badge, tier, evidence, expiry }.data() }
    }

    /// The ed25519 precompile instruction carrying the attester's signature.
    pub fn ed25519_instruction(attester: &Pubkey, signature: &[u8; 64], message: &[u8]) -> Instruction {
        Instruction { program_id: voucher::ED25519_PROGRAM, accounts: vec![], data: voucher::ed25519_data(&attester.to_bytes(), signature, message) }
    }

    /// Token-2022 `Burn` (amount 1) then `CloseAccount` (rent back to the owner),
    /// signed by the owner: how a badge is given up. Nothing in this program is involved.
    pub fn burn_and_close(owner: &Pubkey, badge: u8, tier: u8) -> Vec<Instruction> {
        let m = mint(badge, tier, owner);
        let t = token_account(badge, tier, owner);
        let mut burn = vec![8u8];
        burn.extend_from_slice(&1u64.to_le_bytes());
        vec![
            Instruction {
                program_id: spl_token_2022::ID,
                accounts: vec![AccountMeta::new(t, false), AccountMeta::new(m, false), AccountMeta::new_readonly(*owner, true)],
                data: burn,
            },
            Instruction {
                program_id: spl_token_2022::ID,
                accounts: vec![AccountMeta::new(t, false), AccountMeta::new(*owner, false), AccountMeta::new_readonly(*owner, true)],
                data: vec![9u8],
            },
        ]
    }

    pub fn decode_receipt(data: &[u8]) -> Option<Receipt> {
        Receipt::try_deserialize(&mut &data[..]).ok()
    }
}
