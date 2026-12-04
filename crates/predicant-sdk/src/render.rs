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
        Rule::WebProof { sources, mode, .. } => match sources.first() {
            Some(s) if sources.len() == 1 && recognized_headline(s, *mode, &when).is_some() => recognized_headline(s, *mode, &when).unwrap_or_default(),
            Some(s) if sources.len() > 1 => {
                format!("{} — {} by {} (and {} more source{})", host_of(&s.url), check_short(&s.check), when, sources.len() - 1, if sources.len() > 2 { "s" } else { "" })
            }
            Some(s) => format!("{} — {} by {}", host_of(&s.url), check_short(&s.check), when),
            None => format!("Web market by {when}"),
        },
    }
}

/// A plain-language headline for a source built from one of the app's templates
/// (ESPN, MLB, NOAA weather, US Treasury debt), or `None`. Only an exact match
/// counts: the URL, mode and every part of the check must be what the template
/// makes, so the headline can't describe a check the market doesn't run. The web
/// app's `recognize` (web/src/lib/webproof.ts) does the same.
pub fn recognized_headline(src: &crate::SourceSpec, mode: crate::WebMode, when: &str) -> Option<String> {
    use crate::{JsonGuard, JsonSelect, JsonTest, WebCheck, WebMode};
    let WebCheck::Json { guard, select, test } = &src.check else { return None };
    let (path, query) = src.url.strip_prefix("https://")?.split_once('/').map(|(host, rest)| (host, rest)).map(|(host, rest)| {
        let (p, q) = rest.split_once('?').unwrap_or((rest, ""));
        (format!("{host}/{p}"), q.to_string())
    })?;
    let equals_true = matches!(test, JsonTest::Equals { value } if value == "true");
    let find = |array: &str, key: &str, field: &str| match select {
        JsonSelect::Find { array: a, key: k, key_value, field: f } if a == array && k == key && f == field => Some(key_value.clone()),
        _ => None,
    };

    // ESPN: https://site.api.espn.com/apis/site/v2/sports/{sport}/{league}/summary?event={id}
    if let Some(rest) = path.strip_prefix("site.api.espn.com/apis/site/v2/sports/") {
        let parts: Vec<&str> = rest.split('/').collect();
        let event = query.strip_prefix("event=")?;
        let comps = "/header/competitions/0";
        let team: String = serde_json::from_str(&find(&format!("{comps}/competitors"), "/team/abbreviation", "/winner")?).ok()?;
        let guard_ok = guard.as_ref() == Some(&JsonGuard { select: JsonSelect::Pointer { pointer: format!("{comps}/status/type/completed") }, value: "true".into() });
        let shape_ok = parts.len() == 3 && parts[2] == "summary" && !event.is_empty() && !event.contains('&');
        if shape_ok && guard_ok && equals_true && mode == WebMode::FinalResult && !team.is_empty() && team == team.to_uppercase() {
            return Some(format!("Will {team} win ESPN {} game {event}?", parts[1].to_uppercase()));
        }
        return None;
    }
    // MLB: https://statsapi.mlb.com/api/v1/schedule?sportId=1&gamePk={pk}
    if path == "statsapi.mlb.com/api/v1/schedule" {
        let pk = query.strip_prefix("sportId=1&gamePk=")?;
        let games = "/dates/0/games";
        let at = |field: &str| JsonSelect::Find { array: games.into(), key: "/gamePk".into(), key_value: pk.into(), field: field.into() };
        let guard_ok = guard.as_ref() == Some(&JsonGuard { select: at("/status/abstractGameState"), value: "\"Final\"".into() });
        for side in ["home", "away"] {
            if *select == at(&format!("/teams/{side}/isWinner")) && guard_ok && equals_true && mode == WebMode::FinalResult && !pk.is_empty() {
                return Some(format!("Will the {side} team win MLB game {pk}?"));
            }
        }
        return None;
    }
    // NOAA: https://api.weather.gov/stations/{STATION}/observations/latest
    if let Some(station) = path.strip_prefix("api.weather.gov/stations/").and_then(|r| r.strip_suffix("/observations/latest")) {
        let JsonTest::Number { cmp, value, decimals: 1, allow_string: false } = test else { return None };
        let select_ok = *select == JsonSelect::Pointer { pointer: "/properties/temperature/value".into() };
        if query.is_empty() && guard.is_none() && select_ok && mode == WebMode::BeforeDeadline && !station.is_empty() && !station.contains('/') && station == station.to_uppercase() {
            return Some(format!("Will weather station {station} report a temperature {} {} °C before {when}?", cmp_words(*cmp), fmt_scaled(*value as i128, -1)));
        }
        return None;
    }
    // US Treasury: .../debt_to_penny?filter=record_date:eq:{YYYY-MM-DD}
    if path == "api.fiscaldata.treasury.gov/services/api/fiscal_service/v2/accounting/od/debt_to_penny" {
        let date = query.strip_prefix("filter=record_date:eq:")?;
        let JsonTest::Number { cmp, value, decimals: 2, allow_string: true } = test else { return None };
        let date_ok = date.len() == 10 && date.chars().enumerate().all(|(i, c)| if i == 4 || i == 7 { c == '-' } else { c.is_ascii_digit() });
        let guard_ok = guard.as_ref() == Some(&JsonGuard { select: JsonSelect::Pointer { pointer: "/data/0/record_date".into() }, value: format!("\"{date}\"") });
        let select_ok = *select == JsonSelect::Pointer { pointer: "/data/0/tot_pub_debt_out_amt".into() };
        if date_ok && guard_ok && select_ok && mode == WebMode::FinalResult {
            return Some(format!("Will US total public debt on {date} be {} ${}?", cmp_words(*cmp), thousands(value / 100)));
        }
        return None;
    }
    None
}

/// 1234567 → "1,234,567".
fn thousands(n: i64) -> String {
    let digits = n.unsigned_abs().to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    if n < 0 { format!("-{out}") } else { out }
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

/// What every token redeems for if a market settles INVALID: half each for a
/// market opened before the program kept a price average (and retired question
/// markets), else the market's averaged closing price.
fn invalid_payout(half: bool) -> &'static str {
    if half {
        "nobody wins, and every YES and NO token redeems for half"
    } else {
        "nobody wins, each YES token redeems for the market's own YES price averaged over the hours before trading \
         ended, and each NO token for the rest"
    }
}

/// The full rule in words: what decides YES, where the data comes from, and
/// what happens if it never arrives. For a new market (as created today); a live
/// market's own text is `market_rule_text`, whose INVALID terms match the market.
pub fn rule_text(rule: &Rule, close_ts: i64) -> String {
    rule_text_with(rule, close_ts, false)
}

/// A market's rule in words, with the INVALID terms it actually has.
pub fn market_rule_text(m: &Market) -> String {
    rule_text_with(&m.rule, m.close_ts, m.price_avg_ts == 0 || matches!(m.rule, Rule::Question { .. }))
}

pub fn rule_text_with(rule: &Rule, close_ts: i64, invalid_half: bool) -> String {
    let payout = invalid_payout(invalid_half);
    let when = fmt_time(close_ts);
    match rule {
        Rule::PythPrice { feed_id, test, expo, mint, max_conf_bps, max_delay_secs, witnesses, threshold } => format!(
            "YES if the {feed} price is {words} at {when}, judged by the median of three Pyth readings: the feed's \
             first update published at or after close, {gap1} seconds after and {gap2} seconds after. Each must be \
             verified on-chain by the Pyth receiver program, published no later than {delay} seconds after close, and \
             have a confidence interval no wider than {conf:.2}% of the price. Anyone may post a reading; if all three \
             haven't been posted {grace} after that window, the market settles INVALID: {payout}. Before it opened, {k} of its {n} listed witnesses \
             showed that the token (Solana mint {mint}) traded at least ${min} in the previous day and that its price \
             agreed with the feed to within {gap}%; the opening price is the verified Pyth reading recorded then.",
            feed = feed_name(feed_id),
            words = price_test_words(test, *expo),
            delay = max_delay_secs,
            gap1 = crate::PRICE_SPACING_SECS,
            gap2 = 2 * crate::PRICE_SPACING_SECS,
            grace = crate::render::duration_words(predicant::instructions::resolve::INVALID_GRACE_SECS),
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
                 INVALID too: {payout}. No one adjudicates: the outcome follows from the listed \
                 witnesses' signatures. Witnesses: {list}."
            )
        }
    }
}

/// When a market whose creator stops trading early stops, and when its result
/// is read; None when trading runs to close.
pub fn schedule_text(m: &Market) -> Option<String> {
    (m.trading_end_ts > 0 && m.trading_end_ts < m.close_ts).then(|| {
        format!(
            "Trading stops at {}, before the result is read at {} (orders close a few seconds earlier).",
            fmt_time(m.trading_end_ts),
            fmt_time(m.close_ts)
        )
    })
}

/// Collateral base units as dollars, rounded down to the cent ("$5,097.45"),
/// taking a unit of collateral as $1.
pub fn fmt_dollars(units: u64, decimals: u8) -> String {
    let scale = 10u128.pow(decimals as u32);
    let cents = (units as u128 * 100 / scale) as u64;
    let whole = (cents / 100).to_string();
    let mut grouped = String::new();
    for (i, ch) in whole.chars().enumerate() {
        if i > 0 && (whole.len() - i) % 3 == 0 {
            grouped.push(',');
        }
        grouped.push(ch);
    }
    format!("${grouped}.{:02}", cents % 100)
}

/// The most a web-proof market can hold because of its witnesses' stake
/// (`predicant::stake_cap`), in one sentence; None for other markets and web
/// markets opened before the cap.
pub fn stake_cap_text(m: &Market) -> Option<String> {
    let Rule::WebProof { threshold, .. } = &m.rule else { return None };
    (m.stake_cap > 0).then(|| {
        format!(
            "This market can hold at most {}: {}× its witnesses' stake (the {} least-staked who can settle it put up {} SOL, valued when it opened). \
             The stake makes a false result costly for them; it isn't insurance and doesn't repay traders.",
            fmt_dollars(m.stake_cap, m.collateral_decimals),
            predicant::stake_cap::STAKE_CAP_MULTIPLE,
            threshold,
            fmt_sol(m.quorum_stake),
        )
    })
}

fn fmt_sol(lamports: u64) -> String {
    let s = format!("{:.4}", lamports as f64 / 1e9);
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

/// What INVALID pays in this market, in one sentence. Markets opened before
/// the closing-price rule (and retired question markets) pay half.
pub fn invalid_text(m: &Market) -> String {
    use predicant::state::{outcome, status};
    let ppm = predicant::invalid::PPM as f64;
    if m.status == status::SETTLED && m.outcome == outcome::INVALID {
        let y = m.invalid_yes_ppm() as f64 / ppm;
        return format!("It settled INVALID: each YES token redeems for {y:.4} and each NO token for {:.4}.", 1.0 - y);
    }
    if m.price_avg_ts == 0 || matches!(m.rule, Rule::Question { .. }) {
        return "If it settles INVALID, every YES and NO token redeems for half.".into();
    }
    format!(
        "If it settles INVALID, nobody wins: each YES token redeems for the market's own YES price averaged over the \
         hours before trading ended (a price has to hold for about an hour to count fully), and each NO token for the \
         rest. The average so far is {:.4}.",
        m.price_avg_ppm as f64 / ppm
    )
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

    fn espn(team: &str, completed_pointer: &str) -> crate::SourceSpec {
        use crate::{JsonGuard, JsonSelect, JsonTest, WebCheck};
        crate::SourceSpec {
            url: "https://site.api.espn.com/apis/site/v2/sports/football/nfl/summary?event=401873096".into(),
            check: WebCheck::Json {
                guard: Some(JsonGuard { select: JsonSelect::Pointer { pointer: completed_pointer.into() }, value: "true".into() }),
                select: JsonSelect::Find {
                    array: "/header/competitions/0/competitors".into(),
                    key: "/team/abbreviation".into(),
                    key_value: format!("\"{team}\""),
                    field: "/winner".into(),
                },
                test: JsonTest::Equals { value: "true".into() },
            },
        }
    }

    #[test]
    fn template_markets_get_plain_headlines_and_near_misses_do_not() {
        use crate::{JsonGuard, JsonSelect, JsonTest, WebCheck, WebMode};
        let when = "2026-12-04 01:15:00 UTC";
        let ok = espn("LAR", "/header/competitions/0/status/type/completed");
        assert_eq!(recognized_headline(&ok, WebMode::FinalResult, when).as_deref(), Some("Will LAR win ESPN NFL game 401873096?"));
        // A different guard, or the wrong mode, is not the template: no headline that might misdescribe it.
        assert_eq!(recognized_headline(&espn("LAR", "/header/competitions/0/status/type/state"), WebMode::FinalResult, when), None);
        assert_eq!(recognized_headline(&ok, WebMode::BeforeDeadline, when), None);

        let noaa = crate::SourceSpec {
            url: "https://api.weather.gov/stations/KBOS/observations/latest".into(),
            check: WebCheck::Json {
                guard: None,
                select: JsonSelect::Pointer { pointer: "/properties/temperature/value".into() },
                test: JsonTest::Number { cmp: Cmp::Gte, value: 150, decimals: 1, allow_string: false },
            },
        };
        assert_eq!(
            recognized_headline(&noaa, WebMode::BeforeDeadline, when).as_deref(),
            Some("Will weather station KBOS report a temperature at or above 15.0 °C before 2026-12-04 01:15:00 UTC?")
        );

        let at = |field: &str| JsonSelect::Find { array: "/dates/0/games".into(), key: "/gamePk".into(), key_value: "776001".into(), field: field.into() };
        let mlb = crate::SourceSpec {
            url: "https://statsapi.mlb.com/api/v1/schedule?sportId=1&gamePk=776001".into(),
            check: WebCheck::Json {
                guard: Some(JsonGuard { select: at("/status/abstractGameState"), value: "\"Final\"".into() }),
                select: at("/teams/away/isWinner"),
                test: JsonTest::Equals { value: "true".into() },
            },
        };
        assert_eq!(recognized_headline(&mlb, WebMode::FinalResult, when).as_deref(), Some("Will the away team win MLB game 776001?"));

        let debt = crate::SourceSpec {
            url: "https://api.fiscaldata.treasury.gov/services/api/fiscal_service/v2/accounting/od/debt_to_penny?filter=record_date:eq:2026-12-01".into(),
            check: WebCheck::Json {
                guard: Some(JsonGuard { select: JsonSelect::Pointer { pointer: "/data/0/record_date".into() }, value: "\"2026-12-01\"".into() }),
                select: JsonSelect::Pointer { pointer: "/data/0/tot_pub_debt_out_amt".into() },
                test: JsonTest::Number { cmp: Cmp::Gt, value: 3_800_000_000_000_000, decimals: 2, allow_string: true },
            },
        };
        assert_eq!(recognized_headline(&debt, WebMode::FinalResult, when).as_deref(), Some("Will US total public debt on 2026-12-01 be above $38,000,000,000,000?"));
    }

    #[test]
    fn formats_prices() {
        assert_eq!(fmt_scaled(8_000_000_000, -8), "80.00");
        assert_eq!(fmt_scaled(7_236_595_163, -8), "72.36595163");
        assert_eq!(fmt_scaled(-150, -2), "-1.50");
    }

    #[test]
    fn formats_dollars_and_sol() {
        assert_eq!(fmt_dollars(5_097_450_000, 6), "$5,097.45");
        assert_eq!(fmt_dollars(299_859_999, 6), "$299.85");
        assert_eq!(fmt_dollars(1_000_000_000_000, 6), "$1,000,000.00");
        assert_eq!(fmt_dollars(5, 0), "$5.00");
        assert_eq!(fmt_sol(1_700_000_000), "1.7");
        assert_eq!(fmt_sol(100_000_000), "0.1");
        assert_eq!(fmt_sol(3_000_000_000), "3");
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
        assert!(text.contains("24 hours after that window"), "{text}");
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

/// "24 hours", "90 minutes", "45 seconds": a whole number of the largest unit
/// that fits (the rule text's wording; `web/src/lib/render.ts` matches it).
pub fn duration_words(secs: i64) -> String {
    let (n, unit) = if secs % 3600 == 0 { (secs / 3600, "hour") } else if secs % 60 == 0 { (secs / 60, "minute") } else { (secs, "second") };
    format!("{n} {unit}{}", if n == 1 { "" } else { "s" })
}
