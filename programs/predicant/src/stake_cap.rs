//! How much money a web-proof market may hold, given its witnesses' stake.
//!
//! A web-proof market is settled by `threshold` signatures from its listed
//! witnesses. The cheapest way to buy a false outcome is to corrupt the
//! `threshold` listed witnesses with the least stake, so the market's money
//! is capped at `STAKE_CAP_MULTIPLE` times that quorum's combined stake in
//! dollars, fixed when the market opens.
//!
//! This is an honesty device, not insurance. Stake only makes lying cost
//! something: until a lie about a web page can be proved on chain, slashing
//! catches only equivocation (a witness signing both answers), and slashed
//! stake goes half to the reporter and half to the incinerator, never to
//! traders. The cap keeps the money a quorum could steal within sight of what
//! its members put up; it doesn't repay anyone.
//!
//! Known limitation: collateral is taken at $1 a unit (pUSDC on devnet, USDC
//! on mainnet). A market whose collateral isn't a dollar is capped as if it
//! were.

use anchor_lang::prelude::*;

use crate::errors::PredicantError;
use crate::instructions::price::PRICE_FEEDS;
use crate::pyth::PriceReading;

/// A web market holds at most this many times its cheapest quorum's stake.
pub const STAKE_CAP_MULTIPLE: u64 = 20;
/// The SOL/USD price that values the stake may be this old.
pub const STAKE_PRICE_MAX_AGE_SECS: i64 = 600;
/// …and its confidence interval at most this wide (basis points of the price).
pub const STAKE_PRICE_MAX_CONF_BPS: u64 = 500;
/// SOL/USD prices come with this exponent (`PRICE_FEEDS`).
const SOL_USD_EXPO: i32 = -8;
const LAMPORTS_PER_SOL: u128 = 1_000_000_000;

/// The combined stake (lamports) of the `threshold` lowest-staked witnesses
/// among those that can attest. `None` if fewer than `threshold` can: no
/// quorum could ever settle the market.
pub fn quorum_stake(attesting_stakes: &[u64], threshold: u8) -> Option<u64> {
    let k = threshold as usize;
    if k == 0 || attesting_stakes.len() < k {
        return None;
    }
    // At most five witnesses: an insertion sort keeps the program small.
    let mut s = attesting_stakes.to_vec();
    for i in 1..s.len() {
        let mut j = i;
        while j > 0 && s[j - 1] > s[j] {
            s.swap(j - 1, j);
            j -= 1;
        }
    }
    Some(s[..k].iter().fold(0u64, |a, x| a.saturating_add(*x)))
}

/// A conservative SOL/USD price (price − confidence, 10⁻⁸ USD) from a
/// verified Pyth update: the SOL/USD feed, published within
/// `STAKE_PRICE_MAX_AGE_SECS` of `now`, with a confidence interval no wider
/// than `STAKE_PRICE_MAX_CONF_BPS` of the price.
pub fn sol_usd_floor_e8(r: &PriceReading, now: i64) -> Result<u64> {
    require!(r.feed_id == PRICE_FEEDS[0].0, PredicantError::WrongFeed);
    require!(r.expo == SOL_USD_EXPO, PredicantError::WrongExponent);
    require!(r.price > 0, PredicantError::BadPriceUpdate);
    require!(now - r.publish_time <= STAKE_PRICE_MAX_AGE_SECS, PredicantError::StakePriceStale);
    let price = r.price as u64;
    require!(
        (r.conf as u128) * 10_000 <= (price as u128) * STAKE_PRICE_MAX_CONF_BPS as u128,
        PredicantError::ConfidenceTooWide
    );
    Ok(price - r.conf)
}

/// The most collateral (base units, at $1 a unit) a market may hold:
/// `STAKE_CAP_MULTIPLE` × the quorum's stake in dollars. Rounded down;
/// saturates at u64::MAX.
pub fn cap(quorum_lamports: u64, sol_usd_e8: u64, decimals: u8) -> u64 {
    let num = (STAKE_CAP_MULTIPLE as u128)
        .saturating_mul(quorum_lamports as u128)
        .saturating_mul(sol_usd_e8 as u128)
        .saturating_mul(10u128.pow(decimals as u32));
    let v = num / (LAMPORTS_PER_SOL * 100_000_000);
    v.min(u64::MAX as u128) as u64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_quorum_is_the_threshold_lowest_stakes() {
        assert_eq!(quorum_stake(&[5, 1, 9, 3], 3), Some(1 + 3 + 5));
        assert_eq!(quorum_stake(&[5, 1, 9, 3], 1), Some(1));
        assert_eq!(quorum_stake(&[5, 1, 9, 3], 4), Some(18));
        // Fewer witnesses that can attest than the threshold: no quorum.
        assert_eq!(quorum_stake(&[5, 1], 3), None);
        assert_eq!(quorum_stake(&[], 1), None);
        assert_eq!(quorum_stake(&[u64::MAX, u64::MAX], 2), Some(u64::MAX));
    }

    #[test]
    fn the_cap_is_twenty_times_the_stake_in_dollars() {
        // 3 × 0.5 SOL at $70 = $105; × 20 = $2,100, in 6-decimal units.
        assert_eq!(cap(1_500_000_000, 70 * 100_000_000, 6), 2_100 * 1_000_000);
        // Rounded down.
        assert_eq!(cap(1, 1, 6), 0);
        assert_eq!(cap(u64::MAX, u64::MAX, 6), u64::MAX);
    }

    #[test]
    fn the_price_is_conservative_and_fresh() {
        let r = PriceReading {
            feed_id: PRICE_FEEDS[0].0,
            price: 70 * 100_000_000,
            conf: 7_000_000,
            expo: -8,
            publish_time: 1_000,
            prev_publish_time: 999,
        };
        assert_eq!(sol_usd_floor_e8(&r, 1_000).unwrap(), 70 * 100_000_000 - 7_000_000);
        assert!(sol_usd_floor_e8(&r, 1_000 + STAKE_PRICE_MAX_AGE_SECS).is_ok());
        assert!(sol_usd_floor_e8(&r, 1_001 + STAKE_PRICE_MAX_AGE_SECS).is_err());
        // 5% of the price is the widest confidence accepted.
        assert!(sol_usd_floor_e8(&PriceReading { conf: 350_000_000, ..r }, 1_000).is_ok());
        assert!(sol_usd_floor_e8(&PriceReading { conf: 350_000_001, ..r }, 1_000).is_err());
        assert!(sol_usd_floor_e8(&PriceReading { feed_id: PRICE_FEEDS[1].0, ..r }, 1_000).is_err());
        assert!(sol_usd_floor_e8(&PriceReading { expo: -6, ..r }, 1_000).is_err());
        assert!(sol_usd_floor_e8(&PriceReading { price: 0, conf: 0, ..r }, 1_000).is_err());
    }
}
