//! Plain-language rendering of a market's rule. The English is generated from
//! the rule, never typed by the creator, so it cannot say something the rule
//! does not do.

use chrono::{TimeZone, Utc};

use crate::feeds;
use crate::{Cmp, Market, Rule};

pub fn cmp_symbol(c: Cmp) -> &'static str {
    match c {
        Cmp::Gte => "≥",
        Cmp::Gt => ">",
        Cmp::Lte => "≤",
        Cmp::Lt => "<",
    }
}

pub fn cmp_words(c: Cmp) -> &'static str {
    match c {
        Cmp::Gte => "at or above",
        Cmp::Gt => "above",
        Cmp::Lte => "at or below",
        Cmp::Lt => "below",
    }
}

pub fn fmt_time(ts: i64) -> String {
    Utc.timestamp_opt(ts, 0)
        .single()
        .map(|t| t.format("%Y-%m-%d %H:%M:%S UTC").to_string())
        .unwrap_or_else(|| ts.to_string())
}

pub fn fmt_scaled(v: i128, expo: i32) -> String {
    if !(-30..=30).contains(&expo) {
        return format!("{v}e{expo}");
    }
    if expo >= 0 {
        return v.checked_mul(10i128.pow(expo as u32)).map(|x| x.to_string()).unwrap_or_else(|| format!("{v}e{expo}"));
    }
    let d = (-expo) as u32;
    let base = 10i128.pow(d);
    let sign = if v < 0 { "-" } else { "" };
    let a = v.unsigned_abs();
    let whole = a / base as u128;
    let frac = a % base as u128;
    let mut s = format!("{sign}{whole}.{frac:0width$}", width = d as usize);
    // Trim trailing zeros, keeping at least two decimals.
    while s.ends_with('0') && s.len() - s.find('.').unwrap() - 1 > 2 {
        s.pop();
    }
    s
}

fn feed_name(feed_id: &[u8; 32]) -> String {
    feeds::by_id(feed_id)
        .map(|f| f.symbol.to_string())
        .unwrap_or_else(|| format!("Pyth feed {}…", &hex::encode(feed_id)[..12]))
}

/// One-line title, e.g. "SOL/USD ≥ 80.00 at 2026-12-05 21:00:00 UTC".
pub fn title(rule: &Rule, close_ts: i64, collateral_decimals: u8) -> String {
    let when = fmt_time(close_ts);
    match rule {
        Rule::PythPrice { feed_id, cmp, threshold, expo, .. } => format!(
            "{} {} {} at {}",
            feed_name(feed_id),
            cmp_symbol(*cmp),
            fmt_scaled(*threshold as i128, *expo),
            when
        ),
        Rule::TokenSupply { mint, cmp, threshold } => format!(
            "Supply of {}… {} {} at {}",
            &mint.to_string()[..8],
            cmp_symbol(*cmp),
            threshold,
            when
        ),
        Rule::TokenBalance { account, cmp, threshold } => format!(
            "Balance of {}… {} {} at {}",
            &account.to_string()[..8],
            cmp_symbol(*cmp),
            threshold,
            when
        ),
        Rule::Question { text, .. } => {
            let _ = collateral_decimals;
            text.clone()
        }
    }
}

/// The full rule in words: what decides YES, where the data comes from, and
/// what happens if it never arrives.
pub fn rule_text(rule: &Rule, close_ts: i64) -> String {
    let when = fmt_time(close_ts);
    match rule {
        Rule::PythPrice { feed_id, cmp, threshold, expo, max_conf_bps, max_delay_secs } => format!(
            "YES if the {feed} price is {words} {price} in the first Pyth reading published at or after {when}. \
             The reading must be verified on-chain by the Pyth receiver program, published no later than {delay} seconds \
             after close, and have a confidence interval no wider than {conf:.2}% of the price. If several readings are \
             posted, the one published earliest wins. Anyone may post a reading; if none acceptable has been posted 10 \
             minutes after that window, the market settles INVALID and every YES and NO token redeems for half.",
            feed = feed_name(feed_id),
            words = cmp_words(*cmp),
            price = fmt_scaled(*threshold as i128, *expo),
            delay = max_delay_secs,
            conf = *max_conf_bps as f64 / 100.0,
        ),
        Rule::TokenSupply { mint, cmp, threshold } => format!(
            "YES if the total supply of SPL mint {mint} is {} {threshold} (base units) when it is first read on-chain \
             at or after {when}. Anyone can post the reading; the first one is final.",
            cmp_words(*cmp)
        ),
        Rule::TokenBalance { account, cmp, threshold } => format!(
            "YES if SPL token account {account} holds {} {threshold} (base units) when it is first read on-chain \
             at or after {when}. Anyone can post the reading; the first one is final.",
            cmp_words(*cmp)
        ),
        Rule::Question { text, source, proposal_bond } => format!(
            "\"{text}\" Source named by the creator: {source}. After {when}, anyone may propose an outcome with a bond of \
             {proposal_bond} base units. Anyone may dispute by doubling the bond; after two disputes the outcome goes to a \
             staked commit–reveal vote in which INVALID is also a choice."
        ),
    }
}

pub fn market_title(m: &Market) -> String {
    title(&m.rule, m.close_ts, m.collateral_decimals)
}

pub fn rule_kind(rule: &Rule) -> &'static str {
    match rule {
        Rule::PythPrice { .. } => "pyth_price",
        Rule::TokenSupply { .. } => "token_supply",
        Rule::TokenBalance { .. } => "token_balance",
        Rule::Question { .. } => "question",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_prices() {
        assert_eq!(fmt_scaled(8_000_000_000, -8), "80.00");
        assert_eq!(fmt_scaled(7_236_595_163, -8), "72.36595163");
        assert_eq!(fmt_scaled(-150, -2), "-1.50");
    }
}
