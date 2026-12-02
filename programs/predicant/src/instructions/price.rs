//! Price markets on tokens that trade on Solana. Before one opens, its listed
//! witnesses (n ≥ 3f + 1, n − f readings) show two things, read from a source
//! and a check the program fixes, not the creator:
//!
//! 1. the token (its Solana mint) traded at least `MIN_DAILY_VOLUME_USD` in
//!    the last day (`check_volume`), read from any one of the fixed public
//!    sources (CoinGecko or GeckoTerminal), and
//! 2. its price agrees with the market's Pyth feed to within
//!    `MAX_PRICE_GAP_BPS`, at a verified Pyth reading recorded as the market's
//!    opening price (`record_open_price`). That ties the feed to the mint: a
//!    liquid token can't stand in for a thin feed.
//!
//! The minimum is a protocol constant, so nobody can change it for one market.

use anchor_lang::prelude::*;

use crate::errors::PredicantError;
use crate::events::*;
use crate::instructions::web::{verify_sightings, WebRule, CLOCK_SKEW_SECS};
use crate::pyth;
use crate::state::*;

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
/// least the minimum over the last day. Anyone may submit; before opening.
pub fn check_volume<'info>(ctx: Context<'info, CheckVolume<'info>>, source: u8, sightings: Vec<Sighting>) -> Result<()> {
    let clock = Clock::get()?;
    require!(!ctx.accounts.market.opened, PredicantError::WrongPhase);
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
/// minutes, each within `MAX_PRICE_GAP_BPS` of it. Before opening.
pub fn record_open_price<'info>(ctx: Context<'info, RecordOpenPrice<'info>>, source: u8, sightings: Vec<Sighting>) -> Result<()> {
    let clock = Clock::get()?;
    let now = clock.unix_timestamp;
    require!(!ctx.accounts.market.opened, PredicantError::WrongPhase);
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
        require!((seen - pyth_price).abs() * 10_000 <= MAX_PRICE_GAP_BPS * pyth_price, PredicantError::PriceMismatch);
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
    fn the_source_is_fixed_by_the_mint() {
        let mint = Pubkey::new_unique();
        let url = market_data_url(&mint, 0);
        assert!(url.starts_with("https://api.coingecko.com/") && url.contains(&mint.to_string()));
        assert!(url.len() <= 200);
    }
}
