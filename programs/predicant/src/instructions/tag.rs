//! Market tags: the creator attaches 1–3 short words once (see `crate::tags`).

use anchor_lang::prelude::*;
use anchor_lang::Discriminator;

use crate::errors::PredicantError;
use crate::events::MarketTagged;
use crate::state::{Market, MarketTags};
use crate::tags::{normalize_tags, TagError};

#[derive(Accounts)]
pub struct TagMarket<'info> {
    /// Pays the tags account's rent; may be the creator.
    #[account(mut)]
    pub payer: Signer<'info>,
    pub creator: Signer<'info>,
    /// CHECK: a Market account of this program whose creator is `creator`.
    /// Checked in place by `market_creator` (owner, discriminator, creator)
    /// instead of deserializing the whole market, which would cost most of
    /// the instruction's compute.
    #[account(owner = crate::ID)]
    pub market: UncheckedAccount<'info>,
    /// `init`: a market is tagged once, and its tags never change.
    #[account(
        init, payer = payer, space = MarketTags::LEN,
        seeds = [MarketTags::SEED, market.key().as_ref()], bump,
    )]
    pub tags: Box<Account<'info, MarketTags>>,
    pub system_program: Program<'info, System>,
}

impl From<TagError> for PredicantError {
    fn from(e: TagError) -> Self {
        match e {
            TagError::Count => PredicantError::BadTagCount,
            TagError::Length => PredicantError::BadTagLength,
            TagError::Character => PredicantError::BadTagCharacter,
            TagError::Hyphen => PredicantError::BadTagHyphen,
            TagError::Duplicate => PredicantError::DuplicateTag,
        }
    }
}

/// Where a Market account keeps its creator: after the discriminator (8),
/// `version` (1), `bump` (1) and `event_id` (32). That prefix of the layout
/// never changes (new fields are only ever appended).
pub const MARKET_CREATOR_OFFSET: usize = 8 + 1 + 1 + 32;

/// The creator of a Market account's data, if it is one.
pub fn market_creator(data: &[u8]) -> Option<Pubkey> {
    if data.len() < MARKET_CREATOR_OFFSET + 32 || &data[..8] != Market::DISCRIMINATOR {
        return None;
    }
    Some(Pubkey::new_from_array(data[MARKET_CREATOR_OFFSET..MARKET_CREATOR_OFFSET + 32].try_into().ok()?))
}

/// Allowed in any status, so markets created before tags existed can be tagged
/// by their creators.
pub fn tag_market(ctx: Context<TagMarket>, tags: Vec<String>) -> Result<()> {
    let creator = market_creator(&ctx.accounts.market.try_borrow_data()?)
        .ok_or(error!(ErrorCode::AccountDiscriminatorMismatch))?;
    require_keys_eq!(creator, ctx.accounts.creator.key(), PredicantError::NotCreator);
    let tags = normalize_tags(&tags).map_err(PredicantError::from)?;
    let market = ctx.accounts.market.key();
    let t = &mut ctx.accounts.tags;
    t.market = market;
    t.tags = MarketTags::slots_from(&tags);
    t.bump = ctx.bumps.tags;
    emit!(MarketTagged { market, tags });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    // The LiteSVM suite (crates/predicant-sdk/tests/tags.rs) checks the offset
    // against a real market account.
    #[test]
    fn reads_the_creator_only_from_market_data() {
        let creator = Pubkey::new_from_array([3; 32]);
        let mut data = Market::DISCRIMINATOR.to_vec();
        data.extend_from_slice(&[2, 254]);
        data.extend_from_slice(&[9; 32]);
        data.extend_from_slice(creator.as_ref());
        data.extend_from_slice(&[0; 16]);
        assert_eq!(market_creator(&data), Some(creator));
        assert_eq!(market_creator(&data[..MARKET_CREATOR_OFFSET + 31]), None);
        let mut wrong = data.clone();
        wrong[0] ^= 1;
        assert_eq!(market_creator(&wrong), None);
    }
}
