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

/// How many decimals a price shows: cents from 1 up; below 1, four significant
/// digits. Never more than `max` (the feed's own precision, where every price is
/// exact). `v` is the price in units of 10^-scale. Same as the web app's
/// price.ts displayDecimals.
pub fn display_decimals(v: i128, scale: u32, max: u32) -> u32 {
    let a = v.unsigned_abs();
    let one = 10u128.pow(scale);
    let mut d = 2;
    if a > 0 && a < one {
        let mut zeros = 0;
        let mut x = a * 10;
        while x < one {
            x *= 10;
            zeros += 1;
        }
        d = (zeros + 4).max(2);
    }
    d.min(max)
}

/// The closing price a move market compares with, as the program does (YES iff
/// price·10⁴ ≥ open·(10⁴ + bps) for a rise, ≤ for a fall; state.rs
/// PriceTest::Move), shown to cents (four significant digits below 1) and
/// rounded the safe way: up for a rise ("or higher"), down for a fall ("or
/// lower"), so any price at the precision shown is on the side the figure says.
/// `open` is in the feed's units (10^expo): (5937936538639, -8, -300) →
/// "57597.98". The web app's price.ts moveLevel is the same.
pub fn move_level(open: i64, expo: i32, bps: i32) -> String {
    let v = open as i128 * (10_000 + bps as i128);
    let feed = (-expo).clamp(0, 30) as u32;
    let scale = feed + 4;
    let d = display_decimals(v, scale, feed);
    let div = 10i128.pow(scale - d);
    let (q, r) = (v.div_euclid(div), v.rem_euclid(div));
    let units = if bps > 0 && r != 0 { q + 1 } else { q };
    let sign = if units < 0 { "-" } else { "" };
    let a = units.unsigned_abs();
    if d == 0 {
        return format!("{sign}{a}");
    }
    let base = 10u128.pow(d);
    format!("{sign}{}.{:0width$}", a / base, a % base, width = d as usize)
}

/// One-line title, e.g. "SOL/USD ≥ 80.00 at 2026-12-05 21:00:00 UTC".
pub fn title(rule: &Rule, close_ts: i64, collateral_decimals: u8) -> String {
    title_with(rule, close_ts, collateral_decimals, None)
}

/// `title` with display names for a template market (see `Labels`). Without
/// labels, or with labels that don't fit the template, the title is `title`'s.
pub fn title_with(rule: &Rule, close_ts: i64, collateral_decimals: u8, labels: Option<&Labels>) -> String {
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
            // A first source built exactly from a template names the question, however many
            // sources back it up (rule_text lists every one).
            Some(s) if template_of(s, *mode).is_some() => template_of(s, *mode).map(|t| template_headline(&t, &when, labels)).unwrap_or_default(),
            Some(s) if sources.len() > 1 => {
                format!("{} — {} by {} (and {} more source{})", host_of(&s.url), check_short(&s.check), when, sources.len() - 1, if sources.len() > 2 { "s" } else { "" })
            }
            Some(s) => format!("{} — {} by {}", host_of(&s.url), check_short(&s.check), when),
            None => format!("Web market by {when}"),
        },
    }
}

/// A market built from one of the app's templates, with the parts its URL and check name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Template {
    /// ESPN game summary: YES if the competitor whose team abbreviation is `team` is the winner.
    Espn { sport: String, league: String, event: String, team: String },
    /// ESPN cricket match summary: YES if the competitor whose team abbreviation is
    /// `team` is marked the winner (the JSON string "true") once the match's state is
    /// "post". `league` is ESPN's numeric competition id.
    Cricket { league: String, event: String, team: String },
    /// MLB Stats API schedule: YES if the `side` ("home" or "away") team is the winner.
    Mlb { pk: String, side: &'static str },
    /// NWS station's latest observation: YES if the temperature (tenths of a °C) passes `cmp value` before close.
    Noaa { station: String, cmp: Cmp, value: i64 },
    /// US Treasury debt to the penny on `date` (cents).
    Treasury { date: String, cmp: Cmp, value: i64 },
    /// An airport's latest METAR report (Aviation Weather Center): YES if the temperature (whole °C) passes `cmp value` before close.
    Metar { icao: String, cmp: Cmp, value: i64 },
    /// The ECB's euro reference rate for `currency` on `date`: units of the currency per euro, 4 decimals.
    Ecb { currency: String, date: String, cmp: Cmp, value: i64 },
}

impl Template {
    pub fn id(&self) -> &'static str {
        match self {
            Template::Espn { .. } => "espn",
            Template::Cricket { .. } => "cricket",
            Template::Mlb { .. } => "mlb",
            Template::Noaa { .. } => "noaa",
            Template::Treasury { .. } => "treasury",
            Template::Metar { .. } => "metar",
            Template::Ecb { .. } => "ecb",
        }
    }

    /// What NO covers that a reader might not expect, in one sentence (rule text, market page).
    pub fn no_note(&self) -> Option<&'static str> {
        match self {
            Template::Espn { sport, .. } if sport == "soccer" => Some(SOCCER_NO_NOTE),
            Template::Cricket { .. } => Some(CRICKET_NO_NOTE),
            _ => None,
        }
    }
}

/// A soccer market's NO, in words (the web app says the same: webproof.ts).
pub const SOCCER_NO_NOTE: &str = "A draw counts as NO: ESPN marks neither side the winner.";
/// A cricket market's NO, in words (the web app says the same: webproof.ts).
pub const CRICKET_NO_NOTE: &str =
    "A tie, draw or no result counts as NO, and so does a postponed or abandoned match: ESPN marks neither side the winner.";

/// Display names for a template market's title, looked up by the gateway from
/// the host the rule reads (ESPN's summary, MLB's schedule, NWS's station
/// record). They only ever name what the rule's check already picks out: the
/// YES team is the one the check names, the other team is its opponent in the
/// same game, the station is the one whose readings the check reads. They are
/// never part of the rule and the program never reads them.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Labels {
    /// The team YES backs ("Boston Celtics").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub yes_team: Option<String>,
    /// Its opponent ("New York Knicks").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub other_team: Option<String>,
    /// The scheduled date, YYYY-MM-DD (MLB's official date; ESPN's start in US
    /// Eastern time for North American leagues, in UTC for the rest of the world).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub event_date: Option<String>,
    /// A cricket match's class as ESPN prints it ("ODI", "Test", "T20I", "Twenty20").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub match_class: Option<String>,
    /// NWS's name for the station ("New York City, Central Park"), or the
    /// airport a METAR market reads ("London Heathrow").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub station_name: Option<String>,
}

impl Labels {
    pub fn is_empty(&self) -> bool {
        self == &Labels::default()
    }
}

/// A plain-language headline for a source built from one of the app's templates
/// (ESPN, MLB, NOAA weather, US Treasury debt, METAR airport weather, ECB
/// exchange rates), or `None`. Only an exact match
/// counts: the URL, mode and every part of the check must be what the template
/// makes, so the headline can't describe a check the market doesn't run. The web
/// app's `recognize` (web/src/lib/webproof.ts) does the same.
pub fn recognized_headline(src: &crate::SourceSpec, mode: crate::WebMode, when: &str) -> Option<String> {
    recognized_headline_with(src, mode, when, None)
}

/// `recognized_headline` with display names (see `Labels`).
pub fn recognized_headline_with(src: &crate::SourceSpec, mode: crate::WebMode, when: &str, labels: Option<&Labels>) -> Option<String> {
    template_of(src, mode).map(|t| template_headline(&t, when, labels))
}

/// "2026-12-07" → "Dec 7".
pub fn short_date(date: &str) -> Option<String> {
    chrono::NaiveDate::parse_from_str(date, "%Y-%m-%d").ok().map(|d| d.format("%b %-d").to_string())
}

/// "2026-12-13" → "13 Dec" (cricket titles, written the way most cricket countries write dates).
pub fn day_month(date: &str) -> Option<String> {
    chrono::NaiveDate::parse_from_str(date, "%Y-%m-%d").ok().map(|d| d.format("%-d %b").to_string())
}

/// Fixed point as a decimal without trailing zeros: (300, 1) → "30", (-45, 1) → "-4.5".
pub fn trim_decimal(v: i64, decimals: u8) -> String {
    let mut s = fmt_scaled(v as i128, -(decimals.min(18) as i32));
    if s.contains('.') {
        while s.ends_with('0') {
            s.pop();
        }
        if s.ends_with('.') {
            s.pop();
        }
    }
    s
}

/// °C in fixed point as °F, to a tenth, without trailing zeros: (300, 1) → "86".
pub fn fahrenheit(v: i64, decimals: u8) -> String {
    let c = v as f64 / 10f64.powi(decimals.min(18) as i32);
    let tenths = ((c * 1.8 + 32.0) * 10.0).round() as i64;
    trim_decimal(tenths, 1)
}

/// A temperature test in words with both units: "30 °C (86 °F) or more".
pub fn temperature_words(cmp: Cmp, tenths: i64) -> String {
    let t = format!("{} °C ({} °F)", trim_decimal(tenths, 1), fahrenheit(tenths, 1));
    match cmp {
        Cmp::Gte => format!("{t} or more"),
        Cmp::Gt => format!("more than {t}"),
        Cmp::Lte => format!("{t} or less"),
        Cmp::Lt => format!("less than {t}"),
        Cmp::Eq => format!("exactly {t}"),
        Cmp::Ne => format!("anything but {t}"),
    }
}

/// Whole °C as whole °F: 12 → "54" (a METAR reports whole degrees Celsius).
pub fn fahrenheit_whole(celsius: i64) -> String {
    ((celsius as f64 * 1.8 + 32.0).round() as i64).to_string()
}

/// A METAR temperature test as a verb phrase: "reach 12 °C (54 °F)".
pub fn metar_words(cmp: Cmp, celsius: i64) -> String {
    let t = format!("{celsius} °C ({} °F)", fahrenheit_whole(celsius));
    match cmp {
        Cmp::Gte => format!("reach {t}"),
        Cmp::Gt => format!("go above {t}"),
        Cmp::Lte => format!("drop to {t}"),
        Cmp::Lt => format!("drop below {t}"),
        Cmp::Eq => format!("read exactly {t}"),
        Cmp::Ne => format!("read anything but {t}"),
    }
}

/// Currencies the ECB publishes euro reference rates for that the create page
/// offers: (code, symbol written before the amount or "", plural name, singular name).
pub const ECB_CURRENCIES: &[(&str, &str, &str, &str)] = &[
    ("USD", "$", "US dollars", "US dollar"),
    ("GBP", "£", "British pounds", "British pound"),
    ("JPY", "¥", "Japanese yen", "Japanese yen"),
    ("CHF", "", "Swiss francs", "Swiss franc"),
    ("CNY", "", "Chinese yuan", "Chinese yuan"),
    ("INR", "", "Indian rupees", "Indian rupee"),
    ("AUD", "", "Australian dollars", "Australian dollar"),
    ("CAD", "", "Canadian dollars", "Canadian dollar"),
    ("BRL", "", "Brazilian reais", "Brazilian real"),
    ("KRW", "", "South Korean won", "South Korean won"),
    ("MXN", "", "Mexican pesos", "Mexican peso"),
    ("ZAR", "", "South African rand", "South African rand"),
    ("SGD", "", "Singapore dollars", "Singapore dollar"),
    ("TRY", "", "Turkish lira", "Turkish lira"),
];

/// A rate in fixed point with 4 decimals as the headline writes it: four decimals
/// below 10 ("1.0900"), at least two above ("175.00", "1,523.4567"), with thousands separators.
pub fn fx_number(value: i64) -> String {
    let neg = value < 0;
    let a = value.unsigned_abs();
    let (whole, frac) = (a / 10_000, a % 10_000);
    let mut f = format!("{frac:04}");
    if whole >= 10 {
        while f.len() > 2 && f.ends_with('0') {
            f.pop();
        }
    }
    format!("{}{}.{f}", if neg { "-" } else { "" }, thousands(whole as i64))
}

/// An amount of `currency` for the headline: "$1.0900", "¥175.00", "101.00 Indian rupees", "1.2345 XYZ".
pub fn fx_amount(currency: &str, value: i64) -> String {
    let n = fx_number(value);
    match ECB_CURRENCIES.iter().find(|c| c.0 == currency) {
        Some((_, sym, _, _)) if !sym.is_empty() => format!("{sym}{n}"),
        Some((_, _, plural, _)) => format!("{n} {plural}"),
        None => format!("{n} {currency}"),
    }
}

/// "2026-12-15" → "Tue 15 Dec" (ECB titles).
pub fn weekday_day_month(date: &str) -> Option<String> {
    chrono::NaiveDate::parse_from_str(date, "%Y-%m-%d").ok().map(|d| d.format("%a %-d %b").to_string())
}

/// A rate test in words: "at least".
pub fn fx_cmp_words(c: Cmp) -> &'static str {
    match c {
        Cmp::Gte => "at least",
        Cmp::Gt => "more than",
        Cmp::Lte => "at most",
        Cmp::Lt => "less than",
        Cmp::Eq => "exactly",
        Cmp::Ne => "anything but",
    }
}

/// A METAR market's place: the label, else the airport list's name, else the code.
fn airport_label(icao: &str, labels: &Labels) -> String {
    labels.station_name.clone().or_else(|| crate::airports::name(icao).map(String::from)).unwrap_or_else(|| format!("airport {icao}"))
}

/// A template market's headline; with labels that fit it, in display names.
pub fn template_headline(t: &Template, when: &str, labels: Option<&Labels>) -> String {
    let l = labels.cloned().unwrap_or_default();
    let date = l.event_date.as_deref().and_then(short_date).map(|d| format!(" ({d})")).unwrap_or_default();
    match t {
        Template::Espn { sport, league, event, team } => match (&l.yes_team, &l.other_team) {
            (Some(yes), Some(other)) => {
                // "the Boston Celtics", but "Arsenal": soccer clubs go without the article.
                let the = if sport == "soccer" { "" } else { "the " };
                format!("Will {the}{yes} beat {the}{other}{date}?")
            }
            _ => format!("Will {team} win ESPN {} game {event}?", league.to_uppercase()),
        },
        Template::Cricket { event, team, .. } => match (&l.yes_team, &l.other_team) {
            // "Will India beat Sri Lanka? (ODI, 13 Dec)"
            (Some(yes), Some(other)) => {
                let parts: Vec<String> = [l.match_class.clone(), l.event_date.as_deref().and_then(day_month)].into_iter().flatten().collect();
                let tail = if parts.is_empty() { String::new() } else { format!(" ({})", parts.join(", ")) };
                format!("Will {yes} beat {other}?{tail}")
            }
            _ => format!("Will {team} win ESPN cricket match {event}?"),
        },
        Template::Mlb { pk, side } => match (&l.yes_team, &l.other_team) {
            (Some(yes), Some(other)) => format!("Will the {yes} beat the {other}{date}?"),
            _ => format!("Will the {side} team win MLB game {pk}?"),
        },
        Template::Noaa { station, cmp, value } => match &l.station_name {
            Some(name) => format!("Will {name} ({station}) report {} before {when}?", temperature_words(*cmp, *value)),
            None => format!("Will weather station {station} report a temperature {} {} °C before {when}?", cmp_words(*cmp), fmt_scaled(*value as i128, -1)),
        },
        Template::Treasury { date, cmp, value } => format!("Will US total public debt on {date} be {} ${}?", cmp_words(*cmp), thousands(value / 100)),
        Template::Metar { icao, cmp, value } => format!("Will it {} at {} by {when}?", metar_words(*cmp, *value), airport_label(icao, &l)),
        Template::Ecb { currency, date, cmp, value } => format!(
            "Will the euro be worth {} {} on {}? (ECB reference rate)",
            fx_cmp_words(*cmp),
            fx_amount(currency, *value),
            weekday_day_month(date).unwrap_or_else(|| date.clone())
        ),
    }
}

/// Which template a source was built from, or `None`: only an exact match of
/// URL, mode and every part of the check counts.
pub fn template_of(src: &crate::SourceSpec, mode: crate::WebMode) -> Option<Template> {
    use crate::{JsonGuard, JsonSelect, JsonTest, WebCheck, WebMode};
    let WebCheck::Json { guard, select, test } = &src.check else { return None };
    let (path, query) = src.url.strip_prefix("https://")?.split_once('/').map(|(host, rest)| {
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
        // Cricket: ESPN's summary has no `completed`; a finished match's state is "post",
        // and its winner is marked with the string "true".
        if parts.first() == Some(&"cricket") {
            let guard_ok = guard.as_ref() == Some(&JsonGuard { select: JsonSelect::Pointer { pointer: format!("{comps}/status/type/state") }, value: "\"post\"".into() });
            let string_true = matches!(test, JsonTest::Equals { value } if value == "\"true\"");
            let league_ok = parts.len() == 3 && parts[2] == "summary" && !parts[1].is_empty() && parts[1].bytes().all(|b| b.is_ascii_digit());
            let event_ok = !event.is_empty() && event.bytes().all(|b| b.is_ascii_digit());
            let team_ok = !team.is_empty() && team.len() <= 16 && !team.contains(char::is_whitespace);
            if league_ok && event_ok && guard_ok && string_true && mode == WebMode::FinalResult && team_ok {
                return Some(Template::Cricket { league: parts[1].to_string(), event: event.to_string(), team });
            }
            return None;
        }
        let guard_ok = guard.as_ref() == Some(&JsonGuard { select: JsonSelect::Pointer { pointer: format!("{comps}/status/type/completed") }, value: "true".into() });
        let shape_ok = parts.len() == 3 && parts[2] == "summary" && !event.is_empty() && !event.contains('&');
        if shape_ok && guard_ok && equals_true && mode == WebMode::FinalResult && !team.is_empty() && team == team.to_uppercase() {
            return Some(Template::Espn { sport: parts[0].to_string(), league: parts[1].to_string(), event: event.to_string(), team });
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
                return Some(Template::Mlb { pk: pk.to_string(), side });
            }
        }
        return None;
    }
    // NOAA: https://api.weather.gov/stations/{STATION}/observations/latest
    if let Some(station) = path.strip_prefix("api.weather.gov/stations/").and_then(|r| r.strip_suffix("/observations/latest")) {
        let JsonTest::Number { cmp, value, decimals: 1, allow_string: false } = test else { return None };
        let select_ok = *select == JsonSelect::Pointer { pointer: "/properties/temperature/value".into() };
        if query.is_empty() && guard.is_none() && select_ok && mode == WebMode::BeforeDeadline && !station.is_empty() && !station.contains('/') && station == station.to_uppercase() {
            return Some(Template::Noaa { station: station.to_string(), cmp: *cmp, value: *value });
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
            return Some(Template::Treasury { date: date.to_string(), cmp: *cmp, value: *value });
        }
        return None;
    }
    // METAR: https://aviationweather.gov/api/data/metar?ids={ICAO}&format=json
    if path == "aviationweather.gov/api/data/metar" {
        let icao = query.strip_prefix("ids=")?.strip_suffix("&format=json")?;
        let JsonTest::Number { cmp, value, decimals: 0, allow_string: false } = test else { return None };
        let select_ok = *select == JsonSelect::Pointer { pointer: "/0/temp".into() };
        if crate::airports::icao_ok(icao) && guard.is_none() && select_ok && mode == WebMode::BeforeDeadline {
            return Some(Template::Metar { icao: icao.to_string(), cmp: *cmp, value: *value });
        }
        return None;
    }
    // ECB: https://data-api.ecb.europa.eu/service/data/EXR/D.{CUR}.EUR.SP00.A?startPeriod={D}&endPeriod={D}&format=jsondata
    if let Some(cur) = path.strip_prefix("data-api.ecb.europa.eu/service/data/EXR/D.").and_then(|r| r.strip_suffix(".EUR.SP00.A")) {
        let date = query.strip_prefix("startPeriod=")?.get(..10)?;
        let JsonTest::Number { cmp, value, decimals: 4, allow_string: false } = test else { return None };
        let date_ok = chrono::NaiveDate::parse_from_str(date, "%Y-%m-%d").is_ok_and(|d| d.format("%Y-%m-%d").to_string() == date);
        let query_ok = query == format!("startPeriod={date}&endPeriod={date}&format=jsondata");
        let cur_ok = cur.len() == 3 && cur.bytes().all(|b| b.is_ascii_uppercase());
        let guard_ok = guard.as_ref() == Some(&JsonGuard { select: JsonSelect::Pointer { pointer: "/structure/dimensions/observation/0/values/0/id".into() }, value: format!("\"{date}\"") });
        let select_ok = *select == JsonSelect::Pointer { pointer: "/dataSets/0/series/0:0:0:0:0/observations/0/0".into() };
        if date_ok && query_ok && cur_ok && guard_ok && select_ok && mode == WebMode::FinalResult {
            return Some(Template::Ecb { currency: cur.to_string(), date: date.to_string(), cmp: *cmp, value: *value });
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
            // What a game template's NO covers that a reader might not expect (a draw, a tie, no result).
            let no_note = sources.first().and_then(|s| template_of(s, *mode)).and_then(|t| t.no_note()).map(|t| format!(" {t}")).unwrap_or_default();
            format!(
                "{when_evidence}{no_note} Readings must be posted within {max_age_secs} seconds of being fetched. {tolerance} \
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
    market_title_with(m, None)
}

/// `market_title` with display names for a template market (see `Labels`). A
/// price market that moves from its opening price also names the level once
/// trading has opened: "BTC/USD ≤ 57597.98 (open − 3.00%) at 2026-12-06 21:00:00 UTC".
pub fn market_title_with(m: &Market, labels: Option<&Labels>) -> String {
    if let Rule::PythPrice { feed_id, test: crate::PriceTest::Move { bps }, expo, .. } = &m.rule {
        if m.open_publish_time > 0 && m.open_price > 0 {
            return format!(
                "{} {} {} ({}) at {}",
                feed_name(feed_id),
                if *bps > 0 { "≥" } else { "≤" },
                move_level(m.open_price, *expo, *bps),
                price_test_symbol(&crate::PriceTest::Move { bps: *bps }, *expo).trim_start_matches(['≥', '≤', ' ']),
                fmt_time(m.close_ts)
            );
        }
    }
    title_with(&m.rule, m.close_ts, m.collateral_decimals, labels)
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

    /// The create page's METAR template (aviationweather.gov, whole °C).
    pub(crate) fn metar(icao: &str, cmp: Cmp, celsius: i64) -> crate::SourceSpec {
        use crate::{JsonSelect, JsonTest, WebCheck};
        crate::SourceSpec {
            url: format!("https://aviationweather.gov/api/data/metar?ids={icao}&format=json"),
            check: WebCheck::Json { guard: None, select: JsonSelect::Pointer { pointer: "/0/temp".into() }, test: JsonTest::Number { cmp, value: celsius, decimals: 0, allow_string: false } },
        }
    }

    /// The create page's ECB template (euro reference rate, 4 decimals).
    pub(crate) fn ecb(cur: &str, date: &str, cmp: Cmp, rate: i64) -> crate::SourceSpec {
        use crate::{JsonGuard, JsonSelect, JsonTest, WebCheck};
        crate::SourceSpec {
            url: format!("https://data-api.ecb.europa.eu/service/data/EXR/D.{cur}.EUR.SP00.A?startPeriod={date}&endPeriod={date}&format=jsondata"),
            check: WebCheck::Json {
                guard: Some(JsonGuard { select: JsonSelect::Pointer { pointer: "/structure/dimensions/observation/0/values/0/id".into() }, value: format!("\"{date}\"") }),
                select: JsonSelect::Pointer { pointer: "/dataSets/0/series/0:0:0:0:0/observations/0/0".into() },
                test: JsonTest::Number { cmp, value: rate, decimals: 4, allow_string: false },
            },
        }
    }

    #[test]
    fn world_weather_and_euro_rate_templates_get_plain_headlines() {
        use crate::{JsonSelect, JsonTest, WebCheck, WebMode};
        let when = "2026-12-08 18:00:00 UTC";
        let h = |s: &crate::SourceSpec, mode| recognized_headline(s, mode, when);
        assert_eq!(h(&metar("EGLL", Cmp::Gte, 12), WebMode::BeforeDeadline).as_deref(), Some("Will it reach 12 °C (54 °F) at London Heathrow by 2026-12-08 18:00:00 UTC?"));
        assert_eq!(h(&metar("ZBAA", Cmp::Lt, -5), WebMode::BeforeDeadline).as_deref(), Some("Will it drop below -5 °C (23 °F) at Beijing Capital by 2026-12-08 18:00:00 UTC?"));
        // A code the list doesn't have goes by its code; a label names it.
        assert_eq!(h(&metar("LFLL", Cmp::Gt, 0), WebMode::BeforeDeadline).as_deref(), Some("Will it go above 0 °C (32 °F) at airport LFLL by 2026-12-08 18:00:00 UTC?"));
        let l = Labels { station_name: Some("Lyon/Saint-Exupéry".into()), ..Default::default() };
        assert_eq!(
            recognized_headline_with(&metar("LFLL", Cmp::Lte, 3), WebMode::BeforeDeadline, when, Some(&l)).as_deref(),
            Some("Will it drop to 3 °C (37 °F) at Lyon/Saint-Exupéry by 2026-12-08 18:00:00 UTC?")
        );
        assert_eq!(template_of(&metar("EGLL", Cmp::Gte, 12), WebMode::BeforeDeadline).map(|t| t.id()), Some("metar"));

        // Near misses are not the template.
        assert_eq!(h(&metar("EGLL", Cmp::Gte, 12), WebMode::FinalResult), None);
        assert_eq!(h(&metar("egll", Cmp::Gte, 12), WebMode::BeforeDeadline), None);
        assert_eq!(h(&metar("EGL", Cmp::Gte, 12), WebMode::BeforeDeadline), None);
        let mut other = metar("EGLL", Cmp::Gte, 12);
        other.url = "https://aviationweather.gov/api/data/metar?ids=EGLL,LFPG&format=json".into();
        assert_eq!(h(&other, WebMode::BeforeDeadline), None);
        other.url = "https://aviationweather.gov/api/data/metar?format=json&ids=EGLL".into();
        assert_eq!(h(&other, WebMode::BeforeDeadline), None);
        let mut tenths = metar("EGLL", Cmp::Gte, 120);
        tenths.check = WebCheck::Json { guard: None, select: JsonSelect::Pointer { pointer: "/0/temp".into() }, test: JsonTest::Number { cmp: Cmp::Gte, value: 120, decimals: 1, allow_string: false } };
        assert_eq!(h(&tenths, WebMode::BeforeDeadline), None);

        let d = "2026-12-15";
        assert_eq!(h(&ecb("USD", d, Cmp::Gte, 10_900), WebMode::FinalResult).as_deref(), Some("Will the euro be worth at least $1.0900 on Tue 15 Dec? (ECB reference rate)"));
        assert_eq!(h(&ecb("JPY", d, Cmp::Gte, 1_750_000), WebMode::FinalResult).as_deref(), Some("Will the euro be worth at least ¥175.00 on Tue 15 Dec? (ECB reference rate)"));
        assert_eq!(h(&ecb("INR", d, Cmp::Gte, 1_010_000), WebMode::FinalResult).as_deref(), Some("Will the euro be worth at least 101.00 Indian rupees on Tue 15 Dec? (ECB reference rate)"));
        assert_eq!(h(&ecb("GBP", d, Cmp::Lt, 8_341), WebMode::FinalResult).as_deref(), Some("Will the euro be worth less than £0.8341 on Tue 15 Dec? (ECB reference rate)"));
        assert_eq!(h(&ecb("KRW", d, Cmp::Gt, 15_234_567), WebMode::FinalResult).as_deref(), Some("Will the euro be worth more than 1,523.4567 South Korean won on Tue 15 Dec? (ECB reference rate)"));
        assert_eq!(h(&ecb("XAU", d, Cmp::Lte, 12_345), WebMode::FinalResult).as_deref(), Some("Will the euro be worth at most 1.2345 XAU on Tue 15 Dec? (ECB reference rate)"));
        assert_eq!(template_of(&ecb("USD", d, Cmp::Gte, 10_900), WebMode::FinalResult).map(|t| t.id()), Some("ecb"));
        // Near misses: another mode, a guard for another day, dates that don't parse, a different period, lower case.
        assert_eq!(h(&ecb("USD", d, Cmp::Gte, 10_900), WebMode::BeforeDeadline), None);
        let mut g = ecb("USD", d, Cmp::Gte, 10_900);
        g.url = ecb("USD", "2026-12-16", Cmp::Gte, 10_900).url;
        assert_eq!(h(&g, WebMode::FinalResult), None);
        assert_eq!(h(&ecb("USD", "2026-02-30", Cmp::Gte, 10_900), WebMode::FinalResult), None);
        assert_eq!(h(&ecb("usd", d, Cmp::Gte, 10_900), WebMode::FinalResult), None);
        let mut p = ecb("USD", d, Cmp::Gte, 10_900);
        p.url = format!("https://data-api.ecb.europa.eu/service/data/EXR/D.USD.EUR.SP00.A?startPeriod={d}&endPeriod=2026-12-16&format=jsondata");
        assert_eq!(h(&p, WebMode::FinalResult), None);

        assert_eq!((fx_number(10_801), fx_number(1_739_500), fx_number(1_004_270), fx_number(-5)), ("1.0801".into(), "173.95".into(), "100.427".into(), "-0.0005".into()));
        assert_eq!((fahrenheit_whole(12), fahrenheit_whole(-1), fahrenheit_whole(-40), fahrenheit_whole(37)), ("54".into(), "30".into(), "-40".into(), "99".into()));
        assert_eq!(weekday_day_month("2027-01-04").as_deref(), Some("Mon 4 Jan"));
    }

    #[test]
    fn labels_turn_template_titles_into_plain_questions() {
        use crate::{JsonGuard, JsonSelect, JsonTest, WebCheck, WebMode};
        let when = "2026-12-06 05:00:00 UTC";
        let teams = |yes: &str, other: &str, date: Option<&str>| Labels {
            yes_team: Some(yes.into()),
            other_team: Some(other.into()),
            event_date: date.map(String::from),
            station_name: None,
            match_class: None,
        };

        // ESPN: the YES team is the one the check names; the date is the scheduled one.
        let espn_nba = crate::SourceSpec { url: "https://site.api.espn.com/apis/site/v2/sports/basketball/nba/summary?event=401705123".into(), ..espn("BOS", "/header/competitions/0/status/type/completed") };
        let l = teams("Boston Celtics", "New York Knicks", Some("2026-12-07"));
        assert_eq!(recognized_headline_with(&espn_nba, WebMode::FinalResult, when, Some(&l)).as_deref(), Some("Will the Boston Celtics beat the New York Knicks (Dec 7)?"));
        assert_eq!(recognized_headline_with(&espn_nba, WebMode::FinalResult, when, Some(&teams("Boston Celtics", "New York Knicks", None))).as_deref(), Some("Will the Boston Celtics beat the New York Knicks?"));
        // Without labels, or with labels missing a team, the title is today's.
        assert_eq!(recognized_headline_with(&espn_nba, WebMode::FinalResult, when, None).as_deref(), Some("Will BOS win ESPN NBA game 401705123?"));
        let half = Labels { yes_team: Some("Boston Celtics".into()), ..Default::default() };
        assert_eq!(recognized_headline_with(&espn_nba, WebMode::FinalResult, when, Some(&half)).as_deref(), Some("Will BOS win ESPN NBA game 401705123?"));
        // Soccer clubs go without "the".
        let epl = crate::SourceSpec { url: "https://site.api.espn.com/apis/site/v2/sports/soccer/eng.1/summary?event=740001".into(), ..espn("ARS", "/header/competitions/0/status/type/completed") };
        assert_eq!(recognized_headline_with(&epl, WebMode::FinalResult, when, Some(&teams("Arsenal", "Chelsea", Some("2026-04-03")))).as_deref(), Some("Will Arsenal beat Chelsea (Apr 3)?"));
        // A near miss is still not a template, labels or not.
        let near = espn("BOS", "/header/competitions/0/status/type/state");
        assert_eq!(recognized_headline_with(&near, WebMode::FinalResult, when, Some(&l)), None);

        // MLB: the side's team against the other side's.
        let at = |field: &str| JsonSelect::Find { array: "/dates/0/games".into(), key: "/gamePk".into(), key_value: "778412".into(), field: field.into() };
        let mlb = crate::SourceSpec {
            url: "https://statsapi.mlb.com/api/v1/schedule?sportId=1&gamePk=778412".into(),
            check: WebCheck::Json {
                guard: Some(JsonGuard { select: at("/status/abstractGameState"), value: "\"Final\"".into() }),
                select: at("/teams/home/isWinner"),
                test: JsonTest::Equals { value: "true".into() },
            },
        };
        assert_eq!(template_of(&mlb, WebMode::FinalResult), Some(Template::Mlb { pk: "778412".into(), side: "home" }));
        assert_eq!(recognized_headline_with(&mlb, WebMode::FinalResult, when, Some(&teams("New York Yankees", "Boston Red Sox", Some("2027-04-03")))).as_deref(), Some("Will the New York Yankees beat the Boston Red Sox (Apr 3)?"));
        assert_eq!(recognized_headline_with(&mlb, WebMode::FinalResult, when, None).as_deref(), Some("Will the home team win MLB game 778412?"));

        // NOAA: the station's name and both units.
        let noaa = |cmp: Cmp, value: i64| crate::SourceSpec {
            url: "https://api.weather.gov/stations/KNYC/observations/latest".into(),
            check: WebCheck::Json { guard: None, select: JsonSelect::Pointer { pointer: "/properties/temperature/value".into() }, test: JsonTest::Number { cmp, value, decimals: 1, allow_string: false } },
        };
        let station = Labels { station_name: Some("New York City, Central Park".into()), ..Default::default() };
        assert_eq!(
            recognized_headline_with(&noaa(Cmp::Gte, 300), WebMode::BeforeDeadline, when, Some(&station)).as_deref(),
            Some("Will New York City, Central Park (KNYC) report 30 °C (86 °F) or more before 2026-12-06 05:00:00 UTC?")
        );
        assert_eq!(
            recognized_headline_with(&noaa(Cmp::Lt, -45), WebMode::BeforeDeadline, when, Some(&station)).as_deref(),
            Some("Will New York City, Central Park (KNYC) report less than -4.5 °C (23.9 °F) before 2026-12-06 05:00:00 UTC?")
        );
        // Team labels on a weather market change nothing.
        assert_eq!(
            recognized_headline_with(&noaa(Cmp::Gte, 300), WebMode::BeforeDeadline, when, Some(&l)).as_deref(),
            Some("Will weather station KNYC report a temperature at or above 30.0 °C before 2026-12-06 05:00:00 UTC?")
        );

        // A market title is the template headline when its first source is a template, whatever follows it.
        let rule = |sources: Vec<crate::SourceSpec>| Rule::WebProof { sources, sources_needed: 1, witnesses: vec![[1; 20]; 4], threshold: 3, max_age_secs: 300, grace_secs: 172_800, mode: WebMode::FinalResult, observe_after: 0 };
        let one = rule(vec![espn_nba.clone()]);
        assert_eq!(title_with(&one, 1_796_533_200, 6, Some(&l)), "Will the Boston Celtics beat the New York Knicks (Dec 7)?");
        assert_eq!(title_with(&one, 1_796_533_200, 6, None), title(&one, 1_796_533_200, 6));
        let two = rule(vec![espn_nba.clone(), mlb.clone()]);
        assert_eq!(title_with(&two, 1_796_533_200, 6, Some(&l)), "Will the Boston Celtics beat the New York Knicks (Dec 7)?");
        assert_eq!(title(&two, 1_796_533_200, 6), "Will BOS win ESPN NBA game 401705123?");
        // A template second behind a source that isn't one keeps the generic title.
        let behind = rule(vec![near.clone(), espn_nba]);
        assert!(title_with(&behind, 1_796_533_200, 6, Some(&l)).starts_with("site.api.espn.com — "), "{}", title_with(&behind, 1_796_533_200, 6, Some(&l)));

        // Two weather sources as the create page makes them (NWS, then Open-Meteo), as on devnet:
        // the station's name, not the JSON pointer.
        let meteo = crate::SourceSpec {
            url: "https://api.open-meteo.com/v1/forecast?latitude=25.7959&longitude=-80.287&current=temperature_2m".into(),
            check: WebCheck::Json { guard: None, select: JsonSelect::Pointer { pointer: "/current/temperature_2m".into() }, test: JsonTest::Number { cmp: Cmp::Gte, value: 300, decimals: 1, allow_string: false } },
        };
        let kmia = crate::SourceSpec { url: "https://api.weather.gov/stations/KMIA/observations/latest".into(), ..noaa(Cmp::Gte, 300) };
        let weather = Rule::WebProof { sources: vec![kmia, meteo], sources_needed: 2, witnesses: vec![[1; 20]; 4], threshold: 3, max_age_secs: 300, grace_secs: 21_600, mode: WebMode::BeforeDeadline, observe_after: 0 };
        let miami = Labels { station_name: Some("Miami, Miami International Airport".into()), ..Default::default() };
        assert_eq!(title_with(&weather, 1_796_446_800, 6, Some(&miami)), "Will Miami, Miami International Airport (KMIA) report 30 °C (86 °F) or more before 2026-12-05 05:00:00 UTC?");
        assert_eq!(title(&weather, 1_796_446_800, 6), "Will weather station KMIA report a temperature at or above 30.0 °C before 2026-12-05 05:00:00 UTC?");
        // Labels serialize without the fields they lack.
        assert_eq!(serde_json::to_value(&station).unwrap(), serde_json::json!({"station_name": "New York City, Central Park"}));
        assert!(Labels::default().is_empty() && !station.is_empty());
    }

    fn cricket(league: &str, event: &str, team: &str, guard_value: &str, test_value: &str) -> crate::SourceSpec {
        use crate::{JsonGuard, JsonSelect, JsonTest, WebCheck};
        crate::SourceSpec {
            url: format!("https://site.api.espn.com/apis/site/v2/sports/cricket/{league}/summary?event={event}"),
            check: WebCheck::Json {
                guard: Some(JsonGuard { select: JsonSelect::Pointer { pointer: "/header/competitions/0/status/type/state".into() }, value: guard_value.into() }),
                select: JsonSelect::Find {
                    array: "/header/competitions/0/competitors".into(),
                    key: "/team/abbreviation".into(),
                    key_value: format!("\"{team}\""),
                    field: "/winner".into(),
                },
                test: JsonTest::Equals { value: test_value.into() },
            },
        }
    }

    #[test]
    fn cricket_matches_get_plain_titles_and_say_what_counts_as_no() {
        use crate::WebMode;
        let when = "2026-12-13 08:30:00 UTC";
        let ok = cricket("24286", "1529235", "IND", "\"post\"", "\"true\"");
        assert_eq!(template_of(&ok, WebMode::FinalResult), Some(Template::Cricket { league: "24286".into(), event: "1529235".into(), team: "IND".into() }));
        assert_eq!(recognized_headline(&ok, WebMode::FinalResult, when).as_deref(), Some("Will IND win ESPN cricket match 1529235?"));
        let l = Labels {
            yes_team: Some("India".into()),
            other_team: Some("Sri Lanka".into()),
            event_date: Some("2026-12-13".into()),
            match_class: Some("ODI".into()),
            station_name: None,
        };
        assert_eq!(recognized_headline_with(&ok, WebMode::FinalResult, when, Some(&l)).as_deref(), Some("Will India beat Sri Lanka? (ODI, 13 Dec)"));
        let no_class = Labels { match_class: None, ..l.clone() };
        assert_eq!(recognized_headline_with(&ok, WebMode::FinalResult, when, Some(&no_class)).as_deref(), Some("Will India beat Sri Lanka? (13 Dec)"));
        let bare = Labels { match_class: None, event_date: None, ..l.clone() };
        assert_eq!(recognized_headline_with(&ok, WebMode::FinalResult, when, Some(&bare)).as_deref(), Some("Will India beat Sri Lanka?"));
        // Mixed-case abbreviations are ESPN's own and are matched exactly.
        assert!(template_of(&cricket("8044", "1", "Mali", "\"post\"", "\"true\""), WebMode::FinalResult).is_some());
        // Near misses: the boolean true (ESPN writes the string "true" for cricket, so it would never hold),
        // a completed guard (cricket summaries have none), a non-numeric league, the wrong mode.
        assert_eq!(template_of(&cricket("24286", "1529235", "IND", "\"post\"", "true"), WebMode::FinalResult), None);
        assert_eq!(template_of(&cricket("24286", "1529235", "IND", "true", "\"true\""), WebMode::FinalResult), None);
        assert_eq!(template_of(&cricket("bbl", "1529235", "IND", "\"post\"", "\"true\""), WebMode::FinalResult), None);
        assert_eq!(template_of(&ok, WebMode::BeforeDeadline), None);

        // The rule text says what NO covers, for cricket and soccer only.
        let rule = |s: crate::SourceSpec| Rule::WebProof { sources: vec![s], sources_needed: 1, witnesses: vec![[1; 20]; 4], threshold: 3, max_age_secs: 300, grace_secs: 172_800, mode: WebMode::FinalResult, observe_after: 1_797_150_600 };
        assert!(rule_text(&rule(ok.clone()), 1_797_150_600).contains(CRICKET_NO_NOTE));
        assert!(rule_text(&rule(ok), 1_797_150_600).contains("postponed or abandoned match"));
        let epl = crate::SourceSpec { url: "https://site.api.espn.com/apis/site/v2/sports/soccer/fra.1/summary?event=401860001".into(), ..espn("PSG", "/header/competitions/0/status/type/completed") };
        assert!(rule_text(&rule(epl), 1_797_150_600).contains("A draw counts as NO"));
        let nba = espn("LAR", "/header/competitions/0/status/type/completed");
        let text = rule_text(&rule(nba), 1_797_150_600);
        assert!(!text.contains("counts as NO"), "{text}");
    }

    #[test]
    fn move_levels_round_the_safe_way() {
        // Devnet's BTC move markets (GG12fDDh…, 78KmYsnn…): open 59,379.36538639 and 58,619.90259999.
        assert_eq!(move_level(5_937_936_538_639, -8, -300), "57597.98"); // 57,597.98442…: down for "or lower"
        assert_eq!(move_level(5_861_990_259_999, -8, 200), "59792.31"); // 59,792.30065…: up for "or higher"
        // Exactly on a cent: no rounding either way.
        assert_eq!(move_level(10_000_000_000, -8, 500), "105.00");
        assert_eq!(move_level(10_000_000_000, -8, -500), "95.00");
        // Below $1: four significant digits, never more than the feed keeps.
        assert_eq!(move_level(12_345_678, -8, 100), "0.1247"); // 0.12469134…
        assert_eq!(move_level(12_345, -8, -100), "0.0001222"); // 0.000122215…
        assert_eq!(move_level(3, -8, 100), "0.00000004"); // 0.0000000303 → the feed's last digit, up
        // The program's test agrees with the level at the precision shown.
        for (open, bps) in [(5_937_936_538_639i64, -300i32), (5_861_990_259_999, 200), (7_239_434_039, 500), (7_047_281_457, 200), (12_345_678, -9_999)] {
            let level = move_level(open, -8, bps);
            let cents = |s: &str| -> i128 {
                let (w, f) = s.split_once('.').unwrap();
                format!("{w}{f:0<8}").parse().unwrap()
            };
            let at = cents(&level);
            let yes = |price: i128| if bps > 0 { price * 10_000 >= open as i128 * (10_000 + bps as i128) } else { price * 10_000 <= open as i128 * (10_000 + bps as i128) };
            let step = 10i128.pow(8 - level.split_once('.').unwrap().1.len() as u32);
            assert!(yes(at), "{open} {bps} {level}");
            assert!(!yes(if bps > 0 { at - step } else { at + step }), "{open} {bps} {level}");
        }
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
