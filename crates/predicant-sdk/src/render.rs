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
        Cmp::Eq => "=",
        Cmp::Ne => "≠",
    }
}

pub fn cmp_words(c: Cmp) -> &'static str {
    match c {
        Cmp::Gte => "at or above",
        Cmp::Gt => "above",
        Cmp::Lte => "at or below",
        Cmp::Lt => "below",
        Cmp::Eq => "exactly",
        Cmp::Ne => "anything but",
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

/// A price market's test in words: "at or above 80.00", "at least 5.00% above
/// its opening price", "at least 70.00 and below 80.00".
pub fn price_test_words(test: &crate::PriceTest, expo: i32) -> String {
    match *test {
        crate::PriceTest::Level { cmp, level } => format!("{} {}", cmp_words(cmp), fmt_scaled(level as i128, expo)),
        crate::PriceTest::Move { bps } => format!(
            "at least {:.2}% {} its opening price",
            (bps.unsigned_abs() as f64) / 100.0,
            if bps > 0 { "above" } else { "below" }
        ),
        crate::PriceTest::Range { low, high } => {
            format!("at least {} and below {}", fmt_scaled(low as i128, expo), fmt_scaled(high as i128, expo))
        }
    }
}

/// A price market's test as a symbol: "≥ 80.00", "≥ +5.00% from open", "in [70.00, 80.00)".
pub fn price_test_symbol(test: &crate::PriceTest, expo: i32) -> String {
    match *test {
        crate::PriceTest::Level { cmp, level } => format!("{} {}", cmp_symbol(cmp), fmt_scaled(level as i128, expo)),
        crate::PriceTest::Move { bps } => format!(
            "{} open {} {:.2}%",
            if bps > 0 { "≥" } else { "≤" },
            if bps > 0 { "+" } else { "−" },
            (bps.unsigned_abs() as f64) / 100.0
        ),
        crate::PriceTest::Range { low, high } => format!("in [{}, {})", fmt_scaled(low as i128, expo), fmt_scaled(high as i128, expo)),
    }
}

/// One-line title, e.g. "SOL/USD ≥ 80.00 at 2026-12-05 21:00:00 UTC".
pub fn title(rule: &Rule, close_ts: i64, collateral_decimals: u8) -> String {
    let when = fmt_time(close_ts);
    match rule {
        Rule::PythPrice { feed_id, test, expo, .. } => format!("{} {} at {}", feed_name(feed_id), price_test_symbol(test, *expo), when),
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
        Rule::WebProof { sources, .. } => match sources.first() {
            Some(s) if sources.len() > 1 => {
                format!("{} — {} by {} (and {} more source{})", host_of(&s.url), check_short(&s.check), when, sources.len() - 1, if sources.len() > 2 { "s" } else { "" })
            }
            Some(s) => format!("{} — {} by {}", host_of(&s.url), check_short(&s.check), when),
            None => format!("Web market by {when}"),
        },
    }
}

pub fn host_of(url: &str) -> String {
    url.trim_start_matches("https://").split(['/', '?', '#']).next().unwrap_or(url).to_string()
}

/// Where a JSON check looks, in short form: `/a/b` or `/games[/id=42]/score`.
pub fn select_short(sel: &crate::JsonSelect) -> String {
    match sel {
        crate::JsonSelect::Pointer { pointer } => if pointer.is_empty() { "(top level)".into() } else { pointer.clone() },
        crate::JsonSelect::Find { array, key, key_value, field } => format!("{array}[{key}={key_value}]{field}"),
    }
}

pub fn check_short(c: &crate::WebCheck) -> String {
    match c {
        crate::WebCheck::TextContains { text, .. } => format!("page shows \"{text}\""),
        crate::WebCheck::Json { select, test, .. } => match test {
            crate::JsonTest::Equals { value } => format!("{} = {value}", select_short(select)),
            crate::JsonTest::Number { cmp, value, decimals, .. } => format!(
                "{} {} {}",
                select_short(select),
                cmp_symbol(*cmp),
                fmt_scaled(*value as i128, -(*decimals as i32))
            ),
            crate::JsonTest::Floor { cmp, value } => format!("⌊{}⌋ {} {value}", select_short(select), cmp_symbol(*cmp)),
        },
    }
}

fn select_words(sel: &crate::JsonSelect) -> String {
    match sel {
        crate::JsonSelect::Pointer { pointer } if pointer.is_empty() => "the whole document".into(),
        crate::JsonSelect::Pointer { pointer } => format!("the value at {pointer}"),
        crate::JsonSelect::Find { array, key, key_value, field } => format!(
            "in the list at {}, the one item whose {key} is {key_value} (no match or several matches make the page unreadable), {}",
            if array.is_empty() { "the top level" } else { array },
            if field.is_empty() { "that item".to_string() } else { format!("its value at {field}") }
        ),
    }
}

/// The check in words.
pub fn check_text(c: &crate::WebCheck) -> String {
    match c {
        crate::WebCheck::TextContains { text, marker, visible, case_insensitive } => format!(
            "the page {} contains the text \"{text}\" ({}); a page without \"{marker}\" on it doesn't count",
            if *visible { "as a reader sees it (scripts, styles and tags removed)" } else { "source" },
            if *case_insensitive { "ignoring case" } else { "case-sensitive" }
        ),
        crate::WebCheck::Json { guard, select, test } => {
            let what = select_words(select);
            let guard_words = match guard {
                Some(g) => format!(" (the page only counts once {} is {})", select_words(&g.select), g.value),
                None => String::new(),
            };
            let body = match test {
                crate::JsonTest::Equals { value } => {
                    format!("the response is strict JSON and {what} is exactly {value}")
                }
                crate::JsonTest::Number { cmp, value, decimals, allow_string } => format!(
                    "the response is strict JSON and {what} is a number{} {} {}",
                    if *allow_string { " (or a string holding a plain decimal)" } else { "" },
                    cmp_words(*cmp),
                    fmt_scaled(*value as i128, -(*decimals as i32))
                ),
                crate::JsonTest::Floor { cmp, value } => format!(
                    "the response is strict JSON and {what} is a number whose whole part is {} {value}",
                    cmp_words(*cmp)
                ),
            };
            format!("{body}{guard_words}")
        }
    }
}

/// The full rule in words: what decides YES, where the data comes from, and
/// what happens if it never arrives.
pub fn rule_text(rule: &Rule, close_ts: i64) -> String {
    let when = fmt_time(close_ts);
    match rule {
        Rule::PythPrice { feed_id, test, expo, mint, max_conf_bps, max_delay_secs, witnesses, threshold } => format!(
            "YES if the {feed} price is {words} at {when}, judged by the median of three Pyth readings: the feed's \
             first update published at or after close, {gap1} seconds after and {gap2} seconds after. Each must be \
             verified on-chain by the Pyth receiver program, published no later than {delay} seconds after close, and \
             have a confidence interval no wider than {conf:.2}% of the price. Anyone may post a reading; if all three \
             haven't been posted {grace} minutes after that window, the market settles INVALID and every YES and NO \
             token redeems for half. Before it opened, {k} of its {n} listed witnesses \
             showed that the token (Solana mint {mint}) traded at least ${min} in the previous day and that its price \
             agreed with the feed to within {gap}%; the opening price is the verified Pyth reading recorded then.",
            feed = feed_name(feed_id),
            words = price_test_words(test, *expo),
            delay = max_delay_secs,
            gap1 = crate::PRICE_SPACING_SECS,
            gap2 = 2 * crate::PRICE_SPACING_SECS,
            grace = predicant::instructions::resolve::INVALID_GRACE_SECS / 60,
            conf = *max_conf_bps as f64 / 100.0,
            k = threshold,
            n = witnesses.len(),
            min = predicant::instructions::price::MIN_DAILY_VOLUME_USD / 1_000_000 * 1_000_000,
            gap = predicant::instructions::price::MAX_PRICE_GAP_BPS as f64 / 100.0,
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
        Rule::Question { text, .. } => format!(
            "\"{text}\" This kind of market (decided by votes) is retired. Nobody decides it: after {when} it settles \
             INVALID and every YES and NO token redeems for half."
        ),
        Rule::WebProof { sources, sources_needed, witnesses, threshold, max_age_secs, grace_secs, mode, observe_after } => {
            let n = witnesses.len();
            let f = crate::fault_tolerance(n, *threshold);
            let challenge = crate::challenge_threshold(n, *threshold);
            let grace = fmt_duration(*grace_secs as i64);
            let s_count = sources.len();
            // What the witnesses sign: one source, or each of several.
            let (fetching, did_not) = if s_count == 1 {
                let s = &sources[0];
                (
                    format!("fetching {} (plain GET, no login) returned a successful response where {}", s.url, check_text(&s.check)),
                    "that it did not".to_string(),
                )
            } else {
                let list = sources
                    .iter()
                    .enumerate()
                    .map(|(i, s)| format!("({}) {}, where {}", i + 1, s.url, check_text(&s.check)))
                    .collect::<Vec<_>>()
                    .join("; ");
                let how_many = if *sources_needed as usize == s_count {
                    format!("each of these {s_count} sources")
                } else if *sources_needed == 1 {
                    format!("any one of these {s_count} sources")
                } else {
                    format!("at least {sources_needed} of these {s_count} sources")
                };
                (
                    format!("fetching {how_many} (plain GET, no login; each source with its own readings) returned a successful response where its check holds: {list}"),
                    format!("that it did not, on {how_many}"),
                )
            };
            let list = witnesses.iter().map(crate::witness::address_hex).collect::<Vec<_>>().join(", ");
            let from = if *observe_after > 0 {
                format!(" Readings fetched before {} don't count, a challenge's included.", fmt_time(*observe_after))
            } else {
                String::new()
            };
            let when_evidence = match mode {
                crate::WebMode::FinalResult => format!(
                    "This market reads a final record. YES if {threshold} of these {n} registered witnesses sign that \
                     {fetching}; NO if {threshold} sign {did_not}. Either can be posted until {grace} after {when}; the first \
                     reading posted stops trading.{from}"
                ),
                crate::WebMode::BeforeDeadline => format!(
                    "YES if {threshold} of these {n} registered witnesses sign that, before {when}, {fetching}. NO if \
                     {threshold} sign {did_not}, fetched after {when} and posted within {grace} of it.{from}"
                ),
            };
            let tolerance = if f == 0 {
                format!("Every listed witness must sign, so the market trusts all {n} of them; any one dissenting reading voids it.")
            } else {
                format!("It stays correct if at most {f} of the {n} witnesses are faulty or dishonest.")
            };
            // web::challenge_window: a final result is challenged by readings from
            // around the claim; a before-deadline NO by readings that it held
            // before close; a before-deadline YES can't be challenged.
            let challenge_rule = match mode {
                crate::WebMode::FinalResult => format!(
                    "During the challenge window, {challenge} listed witnesses who saw the opposite on any listed source, from 60 \
                     seconds before the claim's readings until 60 seconds after it was posted, settle the market INVALID; nothing \
                     is forfeited."
                ),
                crate::WebMode::BeforeDeadline => format!(
                    "A YES claim can't be challenged: its readings already show the check held at that moment, and a later or \
                     different reading can't undo that. Against a NO claim, {challenge} listed witnesses who saw the check hold on \
                     any listed source before {when} settle the market INVALID during the challenge window; nothing is forfeited."
                ),
            };
            format!(
                "{when_evidence} Readings must be posted within {max_age_secs} seconds of being fetched. {tolerance} \
                 {challenge_rule} If no readable evidence arrives in time (for example the site was down), the market settles \
                 INVALID too, and every token redeems for half. No one adjudicates: the outcome follows from the listed \
                 witnesses' signatures. Witnesses: {list}."
            )
        }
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
        Rule::WebProof { .. } => "web_proof",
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

    #[test]
    fn price_rule_text_names_the_median_of_three_readings() {
        let feed = crate::feeds::by_symbol("SOL/USD").unwrap();
        let rule = Rule::PythPrice {
            feed_id: feed.id(),
            expo: -8,
            mint: feed.mint(),
            test: crate::PriceTest::Level { cmp: Cmp::Gte, level: 8_000_000_000 },
            max_conf_bps: 100,
            max_delay_secs: 120,
            witnesses: vec![[1; 20], [2; 20], [3; 20], [4; 20]],
            threshold: 3,
        };
        let text = rule_text(&rule, 1_800_000_000);
        assert!(text.contains("judged by the median of three Pyth readings"), "{text}");
        assert!(text.contains("30 seconds after and 60 seconds after"), "{text}");
        assert!(text.contains("10 minutes after that window"), "{text}");
        assert!(!text.contains("earliest wins"), "{text}");
    }
}

/// 3600 → "1 hour", 90 → "90 seconds", 172800 → "2 days".
pub fn fmt_duration(secs: i64) -> String {
    let plural = |n: i64, unit: &str| format!("{n} {unit}{}", if n == 1 { "" } else { "s" });
    if secs % 86_400 == 0 && secs >= 86_400 {
        plural(secs / 86_400, "day")
    } else if secs % 3_600 == 0 && secs >= 3_600 {
        plural(secs / 3_600, "hour")
    } else if secs % 60 == 0 && secs >= 60 {
        plural(secs / 60, "minute")
    } else {
        plural(secs, "second")
    }
}
