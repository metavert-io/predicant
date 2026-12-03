//! Price markets on tokens that trade on Solana. Before one opens, its listed
//! witnesses (n ≥ 3f + 1, n − f readings) show two things, read from a source
//! and a check the program fixes, not the creator:
//!
//! 1. the token (its Solana mint) traded at least `MIN_DAILY_VOLUME_USD` in
//!    the last day (`check_volume`), read from any one of the fixed public
//!    sources (CoinGecko or GeckoTerminal), and
//! 2. its price agrees with the market's Pyth feed to within
//!    `MAX_PRICE_GAP_BPS`, at a verified Pyth reading recorded as the market's
//!    opening price (`record_open_price`). That is a plausibility check on the
//!    opening price, not what ties the feed to the token.
//!
//! The feed and the token are tied by `PRICE_FEEDS`, a table in the program:
//! a market can only pair a feed with the token listed next to it, so a liquid
//! token can't vouch for a thin or unrelated feed. The volume minimum is an
//! eligibility screen, not an estimate of what moving the price would cost.
//! Both are protocol constants, so nobody can change them for one market.

use anchor_lang::prelude::*;

use crate::errors::PredicantError;
use crate::events::*;
use crate::instructions::web::{verify_sightings, WebRule, CLOCK_SKEW_SECS};
use crate::pyth;
use crate::state::*;

/// The Pyth feeds price markets may use, each with the one Solana token
/// (mainnet mint) it prices and the feed's exponent. Adding a feed means
/// upgrading the program, which is the point: the pairing isn't up to a creator.
pub const PRICE_FEEDS: &[([u8; 32], Pubkey, i32)] = &[
    // SOL/USD: wrapped SOL
    (
        [0xef, 0x0d, 0x8b, 0x6f, 0xda, 0x2c, 0xeb, 0xa4, 0x1d, 0xa1, 0x5d, 0x40, 0x95, 0xd1, 0xda, 0x39, 0x2a, 0x0d, 0x2f, 0x8e, 0xd0, 0xc6, 0xc7, 0xbc, 0x0f, 0x4c, 0xfa, 0xc8, 0xc2, 0x80, 0xb5, 0x6d],
        pubkey!("So11111111111111111111111111111111111111112"),
        -8,
    ),
    // BTC/USD: Coinbase Wrapped BTC (cbBTC)
    (
        [0xe6, 0x2d, 0xf6, 0xc8, 0xb4, 0xa8, 0x5f, 0xe1, 0xa6, 0x7d, 0xb4, 0x4d, 0xc1, 0x2d, 0xe5, 0xdb, 0x33, 0x0f, 0x7a, 0xc6, 0x6b, 0x72, 0xdc, 0x65, 0x8a, 0xfe, 0xdf, 0x0f, 0x4a, 0x41, 0x5b, 0x43],
        pubkey!("cbbtcf3aa214zXHbiAZQwf4122FBYbraNdFqgw4iMij"),
        -8,
    ),
    // ETH/USD: Wormhole-bridged ETH
    (
        [0xff, 0x61, 0x49, 0x1a, 0x93, 0x11, 0x12, 0xdd, 0xf1, 0xbd, 0x81, 0x47, 0xcd, 0x1b, 0x64, 0x13, 0x75, 0xf7, 0x9f, 0x58, 0x25, 0x12, 0x6d, 0x66, 0x54, 0x80, 0x87, 0x46, 0x34, 0xfd, 0x0a, 0xce],
        pubkey!("7vfCXTUXx5WJV5JADk17DUJ4ksgau7utNKj4b963voxs"),
        -8,
    ),
];

/// The feed is in `PRICE_FEEDS`, paired with this mint and exponent.
pub fn feed_matches_mint(feed_id: &[u8; 32], mint: &Pubkey, expo: i32) -> bool {
    PRICE_FEEDS.iter().any(|(f, m, e)| f == feed_id && m == mint && *e == expo)
}

/// A token qualifies for price markets if it trades at least this much a day (USD).
pub const MIN_DAILY_VOLUME_USD: i64 = 50_000_000;
/// The volume readings must be this fresh, and the market must open within
/// this long of them.
pub const VOLUME_MAX_AGE_SECS: i64 = 600;
/// Witnessed prices and the Pyth reading must be at most this far apart in time.
pub const PRICE_WITNESS_WINDOW_SECS: i64 = 120;
/// Witnessed prices must be within this of the Pyth price (basis points).
pub const MAX_PRICE_GAP_BPS: i128 = 200;
/// The opening Pyth reading must be at most this old when recorded.
pub const OPEN_PRICE_MAX_AGE_SECS: i64 = 60;

/// How many public sources the checks may read (any one of them is enough,
/// so one being down or rate-limited doesn't stop a market opening).
pub const PRICE_SOURCES: u8 = 2;

/// Public sources of a Solana token's US-dollar price and 24-hour volume:
/// 0 = CoinGecko (volume across every venue that trades it), 1 =
/// GeckoTerminal (volume in Solana's on-chain pools).
pub fn market_data_url(mint: &Pubkey, source: u8) -> String {
    match source {
        0 => format!(
            "https://api.coingecko.com/api/v3/simple/token_price/solana?contract_addresses={mint}&vs_currencies=usd&include_24hr_vol=true"
        ),
        _ => format!("https://api.geckoterminal.com/api/v2/networks/solana/tokens/{mint}"),
    }
}

/// The volume check: the day's volume (whole dollars) ≥ the minimum.
pub fn volume_check(mint: &Pubkey, source: u8) -> WebCheck {
    let pointer = match source {
        0 => format!("/{mint}/usd_24h_vol"),
        _ => "/data/attributes/volume_usd/h24".to_string(),
    };
    WebCheck::Json { guard: None, select: JsonSelect::Pointer { pointer }, test: JsonTest::Floor { cmp: Cmp::Gte, value: MIN_DAILY_VOLUME_USD } }
}

/// The price check: any non-negative price (its value is read from the
/// signed reading itself and compared with Pyth).
pub fn price_check(mint: &Pubkey, source: u8) -> WebCheck {
    let pointer = match source {
        0 => format!("/{mint}/usd"),
        _ => "/data/attributes/price_usd".to_string(),
    };
    WebCheck::Json { guard: None, select: JsonSelect::Pointer { pointer }, test: JsonTest::Floor { cmp: Cmp::Gte, value: 0 } }
}

pub struct PriceRule {
    pub feed_id: [u8; 32],
    pub expo: i32,
    pub mint: Pubkey,
    pub max_conf_bps: u16,
    pub witnesses: Vec<[u8; 20]>,
    pub threshold: u8,
}

pub fn price_rule(m: &Market) -> Result<PriceRule> {
    match &m.rule {
        Rule::PythPrice { feed_id, expo, mint, max_conf_bps, witnesses, threshold, .. } => Ok(PriceRule {
            feed_id: *feed_id,
            expo: *expo,
            mint: *mint,
            max_conf_bps: *max_conf_bps,
            witnesses: witnesses.clone(),
            threshold: *threshold,
        }),
        _ => err!(PredicantError::WrongRule),
    }
}

/// The statements' rule: the market's witnesses reading a fixed source.
fn witness_rule(r: &PriceRule, source: u8, check: WebCheck) -> WebRule {
    WebRule {
        url: market_data_url(&r.mint, source),
        check,
        sources: vec![],
        sources_needed: 1,
        witnesses: r.witnesses.clone(),
        threshold: r.threshold,
        max_age: VOLUME_MAX_AGE_SECS,
        grace: 0,
        mode: WebMode::FinalResult,
        observe_after: 0,
    }
}

/// A plain decimal ("59555", "72.12", "0.000123") as an integer in units of
/// 10^expo (truncated). None for anything else (exponents, signs, too long).
pub fn decimal_in_expo(text: &str, expo: i32) -> Option<i128> {
    if text.is_empty() || text.len() > 40 {
        return None;
    }
    let (int, frac) = text.split_once('.').unwrap_or((text, ""));
    if int.is_empty() || !int.bytes().all(|b| b.is_ascii_digit()) || !frac.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let scale = (-expo) as i64; // digits after the point the feed keeps
    if !(0..=18).contains(&scale) {
        return None;
    }
    let mut v: i128 = 0;
    for b in int.bytes() {
        v = v.checked_mul(10)?.checked_add((b - b'0') as i128)?;
    }
    for i in 0..scale as usize {
        let d = frac.as_bytes().get(i).map(|b| (b - b'0') as i128).unwrap_or(0);
        v = v.checked_mul(10)?.checked_add(d)?;
    }
    Some(v)
}

#[derive(Accounts)]
pub struct CheckVolume<'info> {
    pub submitter: Signer<'info>,
    #[account(mut)]
    pub market: Box<Account<'info, Market>>,
    // remaining_accounts: the Witness account of each signer, in sighting order (writable)
}

/// Show, with n − f of the market's witnesses, that its token traded at
/// least the minimum over the last day. The creator submits; before opening
/// (so nobody else can roll the check back to an older one).
pub fn check_volume<'info>(ctx: Context<'info, CheckVolume<'info>>, source: u8, sightings: Vec<Sighting>) -> Result<()> {
    let clock = Clock::get()?;
    require!(!ctx.accounts.market.opened, PredicantError::WrongPhase);
    require_keys_eq!(ctx.accounts.submitter.key(), ctx.accounts.market.creator, PredicantError::WrongOwner);
    require!(source < PRICE_SOURCES, PredicantError::BadRule);
    let r = price_rule(&ctx.accounts.market)?;
    let rule = witness_rule(&r, source, volume_check(&r.mint, source));
    let now = clock.unix_timestamp;
    let recorded = verify_sightings(
        ctx.remaining_accounts,
        ctx.program_id,
        &rule,
        &sightings,
        web_result::HOLDS,
        now - VOLUME_MAX_AGE_SECS,
        now + CLOCK_SKEW_SECS,
        clock.slot,
    )?;
    require!(recorded.len() >= r.threshold as usize, PredicantError::NotEnoughWitnesses);
    let checked = recorded.iter().map(|w| w.sighting.fetched_at).min().unwrap_or(now);
    let m = &mut ctx.accounts.market;
    m.volume_checked_ts = checked;
    emit!(VolumeChecked { market: m.key(), mint: r.mint, checked_ts: checked });
    Ok(())
}

#[derive(Accounts)]
pub struct RecordOpenPrice<'info> {
    pub submitter: Signer<'info>,
    #[account(mut)]
    pub market: Box<Account<'info, Market>>,
    /// CHECK: owner and layout are verified by `pyth::read_price_update`.
    pub price_update: UncheckedAccount<'info>,
    // remaining_accounts: the Witness account of each signer, in sighting order (writable)
}

/// Record a fresh verified Pyth reading as the market's opening price, with
/// n − f of its witnesses' readings of the token's price from the same few
/// minutes, each within `MAX_PRICE_GAP_BPS` of it. The creator submits (so
/// nobody else can swap in another reading before the market opens); before
/// opening.
pub fn record_open_price<'info>(ctx: Context<'info, RecordOpenPrice<'info>>, source: u8, sightings: Vec<Sighting>) -> Result<()> {
    let clock = Clock::get()?;
    let now = clock.unix_timestamp;
    require!(!ctx.accounts.market.opened, PredicantError::WrongPhase);
    require_keys_eq!(ctx.accounts.submitter.key(), ctx.accounts.market.creator, PredicantError::WrongOwner);
    require!(source < PRICE_SOURCES, PredicantError::BadRule);
    let r = price_rule(&ctx.accounts.market)?;
    let reading = pyth::read_price_update(&ctx.accounts.price_update.to_account_info())?;
    require!(reading.feed_id == r.feed_id, PredicantError::WrongFeed);
    require!(reading.expo == r.expo, PredicantError::WrongExponent);
    require!(reading.price > 0, PredicantError::ConfidenceTooWide);
    require!(
        (reading.conf as u128) * 10_000 <= (r.max_conf_bps as u128) * (reading.price as u128),
        PredicantError::ConfidenceTooWide
    );
    require!(
        reading.publish_time >= now - OPEN_PRICE_MAX_AGE_SECS && reading.publish_time <= now + CLOCK_SKEW_SECS,
        PredicantError::OpenPriceMissing
    );
    let rule = witness_rule(&r, source, price_check(&r.mint, source));
    let recorded = verify_sightings(
        ctx.remaining_accounts,
        ctx.program_id,
        &rule,
        &sightings,
        web_result::HOLDS,
        reading.publish_time - PRICE_WITNESS_WINDOW_SECS,
        (reading.publish_time + PRICE_WITNESS_WINDOW_SECS).min(now + CLOCK_SKEW_SECS),
        clock.slot,
    )?;
    require!(recorded.len() >= r.threshold as usize, PredicantError::NotEnoughWitnesses);
    let pyth_price = reading.price as i128;
    for w in &recorded {
        let seen = decimal_in_expo(&w.sighting.extracted, r.expo).ok_or(PredicantError::StatementMismatch)?;
        let gap = (seen - pyth_price).checked_abs().and_then(|g| g.checked_mul(10_000)).ok_or(PredicantError::PriceMismatch)?;
        require!(gap <= MAX_PRICE_GAP_BPS * pyth_price, PredicantError::PriceMismatch);
    }
    let m = &mut ctx.accounts.market;
    m.open_price = reading.price;
    m.open_publish_time = reading.publish_time;
    emit!(OpenPriceRecorded { market: m.key(), price: reading.price, publish_time: reading.publish_time });
    Ok(())
}

/// A price market may open only with a recent volume check and a fresh
/// opening price.
pub fn require_qualified(m: &Market, now: i64) -> Result<()> {
    if matches!(m.rule, Rule::PythPrice { .. }) {
        require!(m.volume_checked_ts > 0 && now - m.volume_checked_ts <= VOLUME_MAX_AGE_SECS, PredicantError::VolumeNotChecked);
        require!(m.open_publish_time > 0 && now - m.open_publish_time <= VOLUME_MAX_AGE_SECS, PredicantError::OpenPriceMissing);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decimals_scale_to_the_feed_exponent() {
        assert_eq!(decimal_in_expo("59555", -8), Some(5_955_500_000_000));
        assert_eq!(decimal_in_expo("72.12", -8), Some(7_212_000_000));
        assert_eq!(decimal_in_expo("0.241145", -8), Some(24_114_500));
        assert_eq!(decimal_in_expo("1.123456789123", -8), Some(112_345_678));
        for bad in ["", "-1", "1e5", "1.2.3", ".5", "abc", "1,000"] {
            assert_eq!(decimal_in_expo(bad, -8), None, "{bad}");
        }
    }

    #[test]
    fn feeds_pair_only_with_their_own_token() {
        let (sol, wsol, e) = PRICE_FEEDS[0];
        let (_, cbbtc, _) = PRICE_FEEDS[1];
        assert!(feed_matches_mint(&sol, &wsol, e));
        assert!(!feed_matches_mint(&sol, &cbbtc, e));
        assert!(!feed_matches_mint(&sol, &wsol, -6));
        assert!(!feed_matches_mint(&[7u8; 32], &wsol, e));
    }

    #[test]
    fn the_source_is_fixed_by_the_mint() {
        let mint = Pubkey::new_unique();
        let url = market_data_url(&mint, 0);
        assert!(url.starts_with("https://api.coingecko.com/") && url.contains(&mint.to_string()));
        assert!(url.len() <= 200);
    }
}
