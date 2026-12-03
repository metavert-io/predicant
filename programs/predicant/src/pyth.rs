//! Minimal reader for Pyth `PriceUpdateV2` accounts written by the Pyth Solana
//! receiver program. The receiver verifies Wormhole guardian signatures before
//! writing; we only accept accounts it owns that are fully verified.

use anchor_lang::prelude::*;

use crate::errors::PredicantError;

pub const RECEIVER_PROGRAM: Pubkey = pubkey!("rec5EKMGg6MxZYaMdyBfgwp4d5rB9T1VQH5pJv5LtFJ");
/// sha256("account:PriceUpdateV2")[..8]
pub const PRICE_UPDATE_V2_DISCRIMINATOR: [u8; 8] = [34, 241, 35, 99, 157, 126, 244, 205];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PriceReading {
    pub feed_id: [u8; 32],
    pub price: i64,
    pub conf: u64,
    pub expo: i32,
    pub publish_time: i64,
    /// Publish time of the feed's previous update.
    pub prev_publish_time: i64,
}

pub fn read_price_update(info: &AccountInfo) -> Result<PriceReading> {
    require_keys_eq!(*info.owner, RECEIVER_PROGRAM, PredicantError::BadPriceUpdate);
    let data = info.try_borrow_data()?;
    parse_price_update(&data)
}

pub fn parse_price_update(data: &[u8]) -> Result<PriceReading> {
    require!(data.len() >= 8 + 32 + 1, PredicantError::BadPriceUpdate);
    require!(data[..8] == PRICE_UPDATE_V2_DISCRIMINATOR, PredicantError::BadPriceUpdate);
    let mut o = 8 + 32;
    // VerificationLevel: 0 = Partial { num_signatures: u8 }, 1 = Full
    match data[o] {
        1 => o += 1,
        _ => return err!(PredicantError::BadPriceUpdate),
    }
    require!(data.len() >= o + 32 + 8 + 8 + 4 + 8 + 8, PredicantError::BadPriceUpdate);
    let mut feed_id = [0u8; 32];
    feed_id.copy_from_slice(&data[o..o + 32]);
    o += 32;
    let price = i64::from_le_bytes(data[o..o + 8].try_into().unwrap());
    o += 8;
    let conf = u64::from_le_bytes(data[o..o + 8].try_into().unwrap());
    o += 8;
    let expo = i32::from_le_bytes(data[o..o + 4].try_into().unwrap());
    o += 4;
    let publish_time = i64::from_le_bytes(data[o..o + 8].try_into().unwrap());
    o += 8;
    let prev_publish_time = i64::from_le_bytes(data[o..o + 8].try_into().unwrap());
    Ok(PriceReading { feed_id, price, conf, expo, publish_time, prev_publish_time })
}

/// Build a PriceUpdateV2 account body (for tests and local simulation).
pub fn encode_price_update(write_authority: &Pubkey, r: &PriceReading, posted_slot: u64) -> Vec<u8> {
    let mut v = Vec::with_capacity(134);
    v.extend_from_slice(&PRICE_UPDATE_V2_DISCRIMINATOR);
    v.extend_from_slice(write_authority.as_ref());
    v.push(1); // Full
    v.extend_from_slice(&r.feed_id);
    v.extend_from_slice(&r.price.to_le_bytes());
    v.extend_from_slice(&r.conf.to_le_bytes());
    v.extend_from_slice(&r.expo.to_le_bytes());
    v.extend_from_slice(&r.publish_time.to_le_bytes());
    v.extend_from_slice(&r.prev_publish_time.to_le_bytes());
    v.extend_from_slice(&r.price.to_le_bytes()); // ema_price
    v.extend_from_slice(&r.conf.to_le_bytes()); // ema_conf
    v.extend_from_slice(&posted_slot.to_le_bytes());
    v
}
