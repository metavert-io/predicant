//! What a market is about, in facts a person reads at a glance: the teams,
//! their records, the venue and start time of a game; the weather station's
//! name and place; the token and test of a price market. Every value comes
//! from the market's own rule and fields, or from the sources its rule reads
//! (ESPN's game summary, MLB's schedule, the National Weather Service's
//! station record, the Aviation Weather Center's METAR report for an airport
//! the SDK's list doesn't name). An ECB exchange-rate market needs no fetch. Nothing is written by a model and nothing decides
//! anything: the program never reads it.
//!
//! The web app turns `context` into one plain sentence under the question.
//! The same facts give a template market's title its display names (`labels`).
//!
//! Outside fetches run in the background, never on a request: at most one
//! request every few seconds, with timeouts and a size cap, and each answer is
//! kept in MongoDB (`market_context`). A station's name is fetched once. A
//! game is fetched once, then again every few hours until it starts (start
//! times and match-ups can move), and its teams' records are taken at most
//! once a day. No Solana RPC calls.

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use anchor_lang::prelude::Pubkey;
use predicant_sdk::{feeds, render, status, view, JsonSelect, JsonTest, Market, Rule, SourceSpec, WebCheck, WebMode};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::state::Shared;

/// Between two outside requests.
const SPACING: Duration = Duration::from_secs(3);
/// Outside requests per pass at most.
const MAX_PER_PASS: usize = 15;
/// Between passes.
const PASS_EVERY: Duration = Duration::from_secs(60);
/// A game not started yet is fetched again after this long (start time, teams).
pub const REFRESH_BEFORE_START: i64 = 6 * 3600;
/// Teams' records are replaced at most this often.
pub const RECORDS_EVERY: i64 = 86_400;
/// After a failed fetch, wait this long before trying again (a day for "not found").
const RETRY_AFTER: i64 = 3600;
const RETRY_AFTER_MISSING: i64 = 86_400;
/// A host that refused a direct request is reached through the proxy this long.
const BLOCKED_FOR: Duration = Duration::from_secs(6 * 3600);
const TIMEOUT: Duration = Duration::from_secs(10);
const MAX_BYTES: usize = 4 * 1024 * 1024;
/// The version of the parsers below. A kept game parsed by an older version is
/// fetched again once (whether or not it has started), so markets that already
/// exist get the facts a newer parser reads (a cricket match's class, say).
pub const PARSER_VERSION: u32 = 2;
/// Longest third-party name kept (characters).
const MAX_NAME: usize = 80;
const COLLECTION: &str = "market_context";
const USER_AGENT: &str = concat!("predicant-gateway/", env!("CARGO_PKG_VERSION"), " (+https://github.com/metavert-io/predicant)");

// ---------------------------------------------------------------- facts from sources

/// One team in a game, as the source names it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Team {
    /// "Boston Bruins".
    pub name: String,
    /// "Bruins" (ESPN only).
    pub short_name: Option<String>,
    /// "BOS" (ESPN only).
    pub abbreviation: Option<String>,
    /// Season record as the source prints it: "16-10-1".
    pub record: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Venue {
    pub name: String,
    pub city: Option<String>,
    pub state: Option<String>,
}

/// A game as its source describes it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Game {
    /// "espn" or "mlb".
    pub source: String,
    pub sport: Option<String>,
    /// "NHL".
    pub league: Option<String>,
    /// "National Hockey League".
    pub league_name: Option<String>,
    pub event_id: String,
    /// "regular season", "preseason" or "postseason".
    pub season_type: Option<String>,
    /// Scheduled start, unix seconds.
    pub start_ts: Option<i64>,
    /// The game's own date where the source gives one (MLB's `officialDate`, YYYY-MM-DD).
    #[serde(default)]
    pub local_date: Option<String>,
    /// The source's state when fetched: "pre", "in" or "post".
    pub state: Option<String>,
    /// A cricket match's class as ESPN prints it: "Test", "ODI", "T20I", "Twenty20", "First-class".
    #[serde(default)]
    pub match_class: Option<String>,
    pub neutral_site: bool,
    pub venue: Option<Venue>,
    pub home: Team,
    pub away: Team,
    /// When it was fetched, and when the records were last taken.
    pub fetched_ts: i64,
    pub records_ts: i64,
    /// PARSER_VERSION when it was parsed (0: before versions were kept).
    #[serde(default)]
    pub parser: u32,
}

/// A weather station's own record.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Station {
    pub id: String,
    /// As NWS names it: "Miami, Miami International Airport".
    pub name: String,
    pub fetched_ts: i64,
}

/// Everything fetched so far, by key (see `Need::key`).
#[derive(Default)]
pub struct Facts {
    pub games: HashMap<String, Game>,
    pub stations: HashMap<String, Station>,
}

/// Printable third-party text: no control characters, trimmed, bounded.
fn clean(s: &str) -> Option<String> {
    let t: String = s.chars().filter(|c| !c.is_control()).collect::<String>().trim().chars().take(MAX_NAME).collect();
    (!t.is_empty()).then_some(t)
}

fn text(v: &Value, pointer: &str) -> Option<String> {
    v.pointer(pointer).and_then(Value::as_str).and_then(clean)
}

/// "2026-12-05T18:00Z" or "2025-09-28T19:07:00Z" as unix seconds.
fn iso_ts(s: &str) -> Option<i64> {
    use chrono::NaiveDateTime;
    ["%Y-%m-%dT%H:%MZ", "%Y-%m-%dT%H:%M:%SZ", "%Y-%m-%dT%H:%M:%S%.fZ"]
        .iter()
        .find_map(|f| NaiveDateTime::parse_from_str(s, f).ok())
        .map(|t| t.and_utc().timestamp())
}

fn espn_season_type(n: i64) -> Option<&'static str> {
    match n {
        1 => Some("preseason"),
        2 => Some("regular season"),
        3 => Some("postseason"),
        _ => None,
    }
}

/// ESPN's game summary (header.competitions[0] and gameInfo.venue). The same
/// shape serves soccer and cricket: a cricket summary has no records and no
/// `completed`, and adds the match's class (competitions[0].class).
pub fn parse_espn(v: &Value, sport: &str, league: &str, event: &str, now: i64) -> Option<Game> {
    let comp = v.pointer("/header/competitions/0")?;
    if comp.get("id").and_then(Value::as_str).is_some_and(|id| id != event) {
        return None;
    }
    let competitors = comp.get("competitors")?.as_array()?;
    let side = |which: &str| -> Option<Team> {
        let c = competitors.iter().find(|c| c.get("homeAway").and_then(Value::as_str) == Some(which))?;
        let record = c
            .get("record")
            .and_then(Value::as_array)
            .and_then(|rs| rs.iter().find(|r| r.get("type").and_then(Value::as_str) == Some("total")))
            .and_then(|r| text(r, "/summary"));
        Some(Team { name: text(c, "/team/displayName")?, short_name: text(c, "/team/name"), abbreviation: text(c, "/team/abbreviation"), record })
    };
    let venue = text(v, "/gameInfo/venue/fullName").map(|name| Venue { name, city: text(v, "/gameInfo/venue/address/city"), state: text(v, "/gameInfo/venue/address/state") });
    Some(Game {
        source: "espn".into(),
        sport: clean(sport),
        league: text(v, "/header/league/abbreviation").or_else(|| clean(&league.to_uppercase())),
        league_name: text(v, "/header/league/name"),
        event_id: event.to_string(),
        season_type: v.pointer("/header/season/type").and_then(Value::as_i64).and_then(espn_season_type).map(String::from),
        start_ts: comp.get("date").and_then(Value::as_str).and_then(iso_ts),
        local_date: None,
        state: text(comp, "/status/type/state"),
        match_class: if sport == "cricket" { text(comp, "/class/generalClassCard") } else { None },
        neutral_site: comp.get("neutralSite").and_then(Value::as_bool).unwrap_or(false),
        venue,
        home: side("home")?,
        away: side("away")?,
        fetched_ts: now,
        records_ts: now,
        parser: PARSER_VERSION,
    })
}

fn mlb_season_type(code: &str) -> Option<&'static str> {
    match code {
        "R" => Some("regular season"),
        "S" | "E" => Some("preseason"),
        "F" | "D" | "L" | "W" => Some("postseason"),
        _ => None,
    }
}

/// MLB's schedule for one game (with `hydrate=venue(location)`).
pub fn parse_mlb(v: &Value, pk: &str, now: i64) -> Option<Game> {
    let g = v.pointer("/dates/0/games")?.as_array()?.iter().find(|g| g.get("gamePk").map(|p| p.to_string()) == Some(pk.to_string()))?;
    let team = |side: &str| -> Option<Team> {
        let t = g.pointer(&format!("/teams/{side}"))?;
        let rec = t.get("leagueRecord");
        let record = rec.and_then(|r| Some(format!("{}-{}", r.get("wins")?.as_u64()?, r.get("losses")?.as_u64()?)));
        Some(Team { name: text(t, "/team/name")?, short_name: None, abbreviation: None, record })
    };
    let venue = text(g, "/venue/name").map(|name| Venue { name, city: text(g, "/venue/location/city"), state: text(g, "/venue/location/stateAbbrev") });
    let state = match g.pointer("/status/abstractGameState").and_then(Value::as_str) {
        Some("Preview") => Some("pre".to_string()),
        Some("Live") => Some("in".to_string()),
        Some("Final") => Some("post".to_string()),
        _ => None,
    };
    Some(Game {
        source: "mlb".into(),
        sport: Some("baseball".into()),
        league: Some("MLB".into()),
        league_name: Some("Major League Baseball".into()),
        event_id: pk.to_string(),
        season_type: g.get("gameType").and_then(Value::as_str).and_then(mlb_season_type).map(String::from),
        start_ts: g.get("gameDate").and_then(Value::as_str).and_then(iso_ts),
        local_date: g.get("officialDate").and_then(Value::as_str).filter(|d| chrono::NaiveDate::parse_from_str(d, "%Y-%m-%d").is_ok()).map(String::from),
        state,
        match_class: None,
        neutral_site: false,
        venue,
        home: team("home")?,
        away: team("away")?,
        fetched_ts: now,
        records_ts: now,
        parser: PARSER_VERSION,
    })
}

/// An airport's name from its METAR report (`[0].name`, "London/Heathrow Intl, EN, GB").
pub fn parse_metar_station(v: &Value, icao: &str, now: i64) -> Option<Station> {
    let r = v.as_array()?.iter().find(|r| r.get("icaoId").and_then(Value::as_str) == Some(icao))?;
    Some(Station { id: icao.to_string(), name: text(r, "/name")?, fetched_ts: now })
}

/// An airport's display name: the SDK's list first (the title's own name), else the fetched report's.
fn airport_name(icao: &str, facts: &Facts) -> Option<String> {
    predicant_sdk::airports::name(icao).map(String::from).or_else(|| facts.stations.get(&Need::Metar { icao: icao.to_string() }.key()).map(|s| s.name.clone()))
}

/// NWS's station record (`properties.name`).
pub fn parse_station(v: &Value, id: &str, now: i64) -> Option<Station> {
    let p = v.get("properties")?;
    if p.get("stationIdentifier").and_then(Value::as_str).is_some_and(|s| !s.eq_ignore_ascii_case(id)) {
        return None;
    }
    Some(Station { id: id.to_string(), name: text(p, "/name")?, fetched_ts: now })
}

/// A newly fetched game, keeping the last records while they are less than a day old.
pub fn merge_game(old: Option<&Game>, mut new: Game, now: i64) -> Game {
    if let Some(o) = old {
        let same_teams = o.home.name == new.home.name && o.away.name == new.away.name;
        if same_teams && now - o.records_ts < RECORDS_EVERY {
            new.home.record = o.home.record.clone();
            new.away.record = o.away.record.clone();
            new.records_ts = o.records_ts;
        }
    }
    new
}

/// Whether a kept game should be fetched again: every few hours before it starts,
/// and once whenever it was parsed by an older version of the parsers.
pub fn game_due(g: &Game, now: i64) -> bool {
    g.parser < PARSER_VERSION || (g.start_ts.is_some_and(|s| now < s) && now - g.fetched_ts >= REFRESH_BEFORE_START)
}

// ---------------------------------------------------------------- what a market needs

/// An outside record a market's context needs. Every URL is built here from
/// checked parts of the rule's URL, never taken from the rule as it is.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Need {
    Espn { sport: String, league: String, event: String },
    Mlb { pk: String },
    Station { id: String },
    /// An airport's METAR report, for its name (only airports the SDK's list doesn't have).
    Metar { icao: String },
}

impl Need {
    pub fn key(&self) -> String {
        match self {
            Need::Espn { sport, league, event } => format!("espn:{sport}/{league}/{event}"),
            Need::Mlb { pk } => format!("mlb:{pk}"),
            Need::Station { id } => format!("nws:{id}"),
            Need::Metar { icao } => format!("metar:{icao}"),
        }
    }

    pub fn url(&self) -> String {
        match self {
            Need::Espn { sport, league, event } => format!("https://site.api.espn.com/apis/site/v2/sports/{sport}/{league}/summary?event={event}"),
            Need::Mlb { pk } => format!("https://statsapi.mlb.com/api/v1/schedule?sportId=1&gamePk={pk}&hydrate=venue(location)"),
            Need::Station { id } => format!("https://api.weather.gov/stations/{id}"),
            Need::Metar { icao } => format!("https://aviationweather.gov/api/data/metar?ids={icao}&format=json"),
        }
    }
}

/// ESPN's sport and league codes: "soccer", "eng.1", "esp.copa_del_rey", "8044".
fn slug_ok(s: &str) -> bool {
    !s.is_empty() && s.len() <= 32 && s.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'.' || b == b'-' || b == b'_')
}

fn digits_ok(s: &str) -> bool {
    !s.is_empty() && s.len() <= 20 && s.bytes().all(|b| b.is_ascii_digit())
}

/// The outside record one listed source points at, if it is one this module knows.
pub fn need_of(url: &str) -> Option<Need> {
    let u = reqwest::Url::parse(url).ok()?;
    if u.scheme() != "https" {
        return None;
    }
    let host = u.host_str()?;
    let path: Vec<&str> = u.path().split('/').collect();
    let param = |k: &str| u.query_pairs().find(|(n, _)| n == k).map(|(_, v)| v.into_owned());
    match host {
        "site.api.espn.com" => match path.as_slice() {
            ["", "apis", "site", "v2", "sports", sport, league, "summary"] if slug_ok(sport) && slug_ok(league) => {
                let event = param("event").filter(|e| digits_ok(e))?;
                Some(Need::Espn { sport: sport.to_string(), league: league.to_string(), event })
            }
            _ => None,
        },
        "statsapi.mlb.com" if u.path() == "/api/v1/schedule" => param("gamePk").filter(|p| digits_ok(p)).map(|pk| Need::Mlb { pk }),
        "api.weather.gov" => match path.as_slice() {
            ["", "stations", id, "observations", "latest"] if (3..=6).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_alphanumeric()) => {
                Some(Need::Station { id: id.to_ascii_uppercase() })
            }
            _ => None,
        },
        "aviationweather.gov" if u.path() == "/api/data/metar" && param("format").as_deref() == Some("json") => {
            param("ids").filter(|c| predicant_sdk::airports::icao_ok(c)).map(|icao| Need::Metar { icao })
        }
        _ => None,
    }
}

fn web_sources(m: &Market) -> Option<(&[SourceSpec], u8, WebMode)> {
    match &m.rule {
        Rule::WebProof { sources, sources_needed, mode, .. } => Some((sources.as_slice(), *sources_needed, *mode)),
        _ => None,
    }
}

/// The outside records a market's context needs.
pub fn needs(m: &Market) -> Vec<Need> {
    let Some((sources, _, _)) = web_sources(m) else { return vec![] };
    let mut out = vec![];
    for s in sources {
        if let Some(n) = need_of(&s.url) {
            if !out.contains(&n) {
                out.push(n);
            }
        }
    }
    out
}

// ---------------------------------------------------------------- building the context

/// Names for the hosts markets commonly read; others go by their host name.
pub fn host_name(host: &str) -> Option<&'static str> {
    match host {
        "api.weather.gov" => Some("National Weather Service"),
        "api.open-meteo.com" => Some("Open-Meteo"),
        "site.api.espn.com" => Some("ESPN"),
        "statsapi.mlb.com" => Some("MLB Stats API"),
        "api.fiscaldata.treasury.gov" => Some("US Treasury Fiscal Data"),
        "aviationweather.gov" => Some("Aviation Weather Center"),
        "data-api.ecb.europa.eu" => Some("European Central Bank"),
        _ => None,
    }
}

/// A token's everyday name from its symbol (the feeds markets settle on).
pub fn token_name(symbol: &str) -> Option<&'static str> {
    match symbol {
        "SOL" => Some("Solana"),
        "BTC" => Some("Bitcoin"),
        "ETH" => Some("Ethereum"),
        _ => None,
    }
}

fn host_of(url: &str) -> String {
    reqwest::Url::parse(url).ok().and_then(|u| u.host_str().map(str::to_string)).unwrap_or_default()
}

fn sources_json(sources: &[SourceSpec]) -> Value {
    json!(sources
        .iter()
        .map(|s| {
            let host = host_of(&s.url);
            json!({"host": host, "name": host_name(&host)})
        })
        .collect::<Vec<_>>())
}

fn decimal(v: i64, decimals: u8) -> String {
    render::trim_decimal(v, decimals)
}

fn fahrenheit(v: i64, decimals: u8) -> String {
    render::fahrenheit(v, decimals)
}

fn cmp_name(c: predicant_sdk::Cmp) -> &'static str {
    use predicant_sdk::Cmp::*;
    match c {
        Gte => "gte",
        Gt => "gt",
        Lte => "lte",
        Lt => "lt",
        Eq => "eq",
        Ne => "ne",
    }
}

fn price_context(m: &Market) -> Value {
    let Rule::PythPrice { feed_id, expo, test, .. } = &m.rule else { return Value::Null };
    let feed = feeds::by_id(feed_id).map(|f| f.symbol);
    let (symbol, quote) = match feed.and_then(|f| f.split_once('/')) {
        Some((b, q)) => (Some(b), Some(q)),
        None => (None, None),
    };
    json!({
        "kind": "price",
        "feed": feed,
        "symbol": symbol,
        "name": symbol.and_then(token_name),
        "quote": quote,
        "test": view::price_test_json(test, *expo),
        "open_price": (m.open_publish_time > 0).then(|| render::fmt_scaled(m.open_price as i128, *expo)),
        "close_ts": m.close_ts,
    })
}

/// Which side YES backs, from a winner check on a game source: "home", "away" or None.
fn yes_side(check: &WebCheck, game: &Game) -> Option<&'static str> {
    let WebCheck::Json { select: JsonSelect::Find { key, key_value, field, .. }, test: JsonTest::Equals { value }, .. } = check else { return None };
    // ESPN marks a cricket winner with the string "true", every other sport with true.
    let want = if game.sport.as_deref() == Some("cricket") { "\"true\"" } else { "true" };
    if value.trim() != want {
        return None;
    }
    // ESPN's checks pick a team by a JSON string; MLB's pick the game by its number.
    let lit = || serde_json::from_str::<String>(key_value).ok();
    match (game.source.as_str(), key.as_str(), field.as_str()) {
        ("espn", "/team/abbreviation", "/winner") => {
            let lit = lit()?;
            let is = |t: &Team| t.abbreviation.as_deref().is_some_and(|a| a.eq_ignore_ascii_case(&lit));
            match (is(&game.home), is(&game.away)) {
                (true, false) => Some("home"),
                (false, true) => Some("away"),
                _ => None,
            }
        }
        ("espn", "/homeAway", "/winner") => match lit()?.as_str() {
            "home" => Some("home"),
            "away" => Some("away"),
            _ => None,
        },
        ("mlb", "/gamePk", "/teams/home/isWinner") => Some("home"),
        ("mlb", "/gamePk", "/teams/away/isWinner") => Some("away"),
        _ => None,
    }
}

fn team_json(t: &Team) -> Value {
    json!({"name": t.name, "short_name": t.short_name, "abbreviation": t.abbreviation, "record": t.record})
}

fn sports_context(g: &Game, check: &WebCheck) -> Value {
    json!({
        "kind": "sports",
        "source": g.source,
        "sport": g.sport,
        "league": g.league,
        "league_name": g.league_name,
        "event_id": g.event_id,
        "season_type": g.season_type,
        "match_class": g.match_class,
        "start_ts": g.start_ts,
        "neutral_site": g.neutral_site,
        "venue": g.venue.as_ref().map(|v| json!({"name": v.name, "city": v.city, "state": v.state})),
        "home": team_json(&g.home),
        "away": team_json(&g.away),
        "yes": yes_side(check, g),
        "fetched_ts": g.fetched_ts,
        "records_ts": g.records_ts,
    })
}

/// A station's name split as NWS writes it, "City, Place": (place, city).
fn station_place(name: &str) -> (String, Option<String>) {
    match name.split_once(", ") {
        Some((city, place)) if !place.is_empty() => (place.to_string(), Some(city.to_string())),
        _ => (name.to_string(), None),
    }
}

/// A before-deadline temperature market on an airport's METAR report (the create page's world-weather template, with any second source).
fn metar_context(m: &Market, facts: &Facts) -> Option<Value> {
    let (sources, needed, mode) = web_sources(m)?;
    if mode != WebMode::BeforeDeadline {
        return None;
    }
    let (icao, cmp, value) = sources.iter().find_map(|s| {
        let Some(Need::Metar { icao }) = need_of(&s.url) else { return None };
        match &s.check {
            WebCheck::Json { select: JsonSelect::Pointer { pointer }, test: JsonTest::Number { cmp, value, decimals: 0, .. }, .. } if pointer == "/0/temp" => Some((icao, *cmp, *value)),
            _ => None,
        }
    })?;
    let listed = predicant_sdk::airports::by_code(&icao);
    Some(json!({
        "kind": "weather",
        "network": "metar",
        "station": icao,
        "station_name": airport_name(&icao, facts),
        "place": listed.map(|a| a.0),
        "city": listed.map(|a| a.1),
        "country": listed.map(|a| a.2),
        "measure": "temperature",
        "unit": "celsius",
        "cmp": cmp_name(cmp),
        "threshold": value.to_string(),
        "threshold_f": render::fahrenheit_whole(value),
        "mode": view::mode_name(mode),
        "deadline_ts": m.close_ts,
        "sources": sources_json(sources),
        "sources_needed": needed,
    }))
}

/// A final-result market on the ECB's euro reference rate (the create page's exchange-rate template, with any second source).
fn fx_context(m: &Market) -> Option<Value> {
    let (sources, needed, mode) = web_sources(m)?;
    let (currency, date, cmp, value) = sources.iter().find_map(|s| match render::template_of(s, mode)? {
        render::Template::Ecb { currency, date, cmp, value } => Some((currency, date, cmp, value)),
        _ => None,
    })?;
    let name = render::ECB_CURRENCIES.iter().find(|c| c.0 == currency).map(|c| c.3);
    Some(json!({
        "kind": "fx",
        "source": "ecb",
        "base": "EUR",
        "currency": currency,
        "currency_name": name,
        "date": date,
        "cmp": cmp_name(cmp),
        "rate": decimal(value, 4),
        "rate_display": render::fx_amount(&currency, value),
        "mode": view::mode_name(mode),
        "deadline_ts": m.close_ts,
        "sources": sources_json(sources),
        "sources_needed": needed,
    }))
}

/// A before-deadline temperature market on an NWS station (the create page's template, with any second source).
fn weather_context(m: &Market, facts: &Facts) -> Option<Value> {
    let (sources, needed, mode) = web_sources(m)?;
    if mode != WebMode::BeforeDeadline {
        return None;
    }
    let (id, cmp, value, decimals) = sources.iter().find_map(|s| {
        let Some(Need::Station { id }) = need_of(&s.url) else { return None };
        match &s.check {
            WebCheck::Json { select: JsonSelect::Pointer { pointer }, test: JsonTest::Number { cmp, value, decimals, .. }, .. } if pointer == "/properties/temperature/value" => {
                Some((id, *cmp, *value, *decimals))
            }
            _ => None,
        }
    })?;
    let station = facts.stations.get(&Need::Station { id: id.clone() }.key());
    let (place, city) = match station {
        Some(s) => {
            let (p, c) = station_place(&s.name);
            (Some(p), c)
        }
        None => (None, None),
    };
    Some(json!({
        "kind": "weather",
        "station": id,
        "station_name": station.map(|s| s.name.clone()),
        "place": place,
        "city": city,
        "measure": "temperature",
        "unit": "celsius",
        "cmp": cmp_name(cmp),
        "threshold": decimal(value, decimals),
        "threshold_f": fahrenheit(value, decimals),
        "mode": view::mode_name(mode),
        "deadline_ts": m.close_ts,
        "sources": sources_json(sources),
        "sources_needed": needed,
    }))
}

/// A market's context from its rule and what has been fetched: null when there's nothing reliable to say.
pub fn build(m: &Market, facts: &Facts) -> Value {
    match &m.rule {
        Rule::PythPrice { .. } => price_context(m),
        Rule::WebProof { .. } => {
            let (sources, needed, mode) = web_sources(m).expect("web rule");
            // A game: from the first game source that has been fetched.
            let mut game_source = false;
            for s in sources {
                if let Some(n @ (Need::Espn { .. } | Need::Mlb { .. })) = need_of(&s.url) {
                    game_source = true;
                    if let Some(g) = facts.games.get(&n.key()) {
                        return sports_context(g, &s.check);
                    }
                }
            }
            if game_source {
                // Not fetched yet (or the source didn't answer): nothing rather than something vaguer.
                return Value::Null;
            }
            if let Some(w) = weather_context(m, facts).or_else(|| metar_context(m, facts)).or_else(|| fx_context(m)) {
                return w;
            }
            json!({
                "kind": "web",
                "mode": view::mode_name(mode),
                "deadline_ts": m.close_ts,
                "sources": sources_json(sources),
                "sources_needed": needed,
            })
        }
        _ => Value::Null,
    }
}

// ---------------------------------------------------------------- display names for titles

/// The calendar date of a moment in US Eastern time (YYYY-MM-DD): ESPN gives
/// only a UTC start, and a 7:30 pm game in New York starts after midnight UTC.
/// US rules since 2007: daylight time from 2 am on the second Sunday of March
/// to 2 am on the first Sunday of November.
pub fn eastern_date(ts: i64) -> Option<String> {
    use chrono::{Datelike, NaiveDate, TimeZone, Utc};
    let year = Utc.timestamp_opt(ts, 0).single()?.year();
    let nth_sunday = |month: u32, n: u32| -> Option<NaiveDate> {
        let first = NaiveDate::from_ymd_opt(year, month, 1)?;
        let to_sunday = (7 - first.weekday().num_days_from_sunday()) % 7;
        first.checked_add_days(chrono::Days::new((to_sunday + 7 * (n - 1)) as u64))
    };
    // 2 am EST = 07:00 UTC; 2 am EDT = 06:00 UTC.
    let starts = nth_sunday(3, 2)?.and_hms_opt(7, 0, 0)?.and_utc().timestamp();
    let ends = nth_sunday(11, 1)?.and_hms_opt(6, 0, 0)?.and_utc().timestamp();
    let offset = if (starts..ends).contains(&ts) { -4 * 3600 } else { -5 * 3600 };
    Some(Utc.timestamp_opt(ts + offset, 0).single()?.format("%Y-%m-%d").to_string())
}

/// The calendar date of a game for its title: in US Eastern time for North
/// American leagues (a 7:30 pm game in New York starts after midnight UTC),
/// in UTC for soccer and cricket elsewhere (a Premier League or Big Bash
/// match's UTC date is the date where it is played; Eastern time would put an
/// afternoon match in Sydney on the day before).
pub fn game_date(sport: &str, league: &str, ts: i64) -> Option<String> {
    const AMERICAS: [&str; 6] = ["usa.", "mex.", "conmebol.", "concacaf.", "bra.", "arg."];
    let world = sport == "cricket" || (sport == "soccer" && !AMERICAS.iter().any(|p| league.starts_with(p)));
    if world {
        use chrono::{TimeZone, Utc};
        return Some(Utc.timestamp_opt(ts, 0).single()?.format("%Y-%m-%d").to_string());
    }
    eastern_date(ts)
}

/// Display names for a market's title (render::Labels), from the facts kept for
/// its first source, when that source is exactly one of the templates. None when
/// the facts aren't in yet or don't match the rule: an ESPN check whose team
/// abbreviation isn't exactly one of the two competitors' gets no names, so the
/// title can't name a team the check doesn't pick.
pub fn labels(rule: &Rule, facts: &Facts) -> Option<render::Labels> {
    let Rule::WebProof { sources, mode, .. } = rule else { return None };
    let first = sources.first()?;
    let template = render::template_of(first, *mode)?;
    let need = need_of(&first.url)?;
    let l = match (&template, &need) {
        (render::Template::Espn { sport, league, event, team }, Need::Espn { sport: s, league: lg, event: e }) if sport == s && league == lg && event == e => {
            let g = facts.games.get(&need.key()).filter(|g| g.source == "espn" && g.event_id == *event)?;
            // The check compares the abbreviation as an exact string.
            let is = |t: &Team| t.abbreviation.as_deref() == Some(team.as_str());
            let (yes, other) = match (is(&g.home), is(&g.away)) {
                (true, false) => (&g.home, &g.away),
                (false, true) => (&g.away, &g.home),
                _ => return None,
            };
            render::Labels {
                yes_team: Some(yes.name.clone()),
                other_team: Some(other.name.clone()),
                event_date: g.local_date.clone().or_else(|| g.start_ts.and_then(|t| game_date(sport, league, t))),
                ..Default::default()
            }
        }
        (render::Template::Cricket { league, event, team }, Need::Espn { sport: s, league: lg, event: e }) if s == "cricket" && league == lg && event == e => {
            let g = facts.games.get(&need.key()).filter(|g| g.source == "espn" && g.event_id == *event)?;
            let is = |t: &Team| t.abbreviation.as_deref() == Some(team.as_str());
            let (yes, other) = match (is(&g.home), is(&g.away)) {
                (true, false) => (&g.home, &g.away),
                (false, true) => (&g.away, &g.home),
                _ => return None,
            };
            render::Labels {
                yes_team: Some(yes.name.clone()),
                other_team: Some(other.name.clone()),
                event_date: g.start_ts.and_then(|t| game_date("cricket", league, t)),
                match_class: g.match_class.clone(),
                station_name: None,
            }
        }
        (render::Template::Mlb { pk, side }, Need::Mlb { pk: p }) if pk == p => {
            let g = facts.games.get(&need.key()).filter(|g| g.source == "mlb" && g.event_id == *pk)?;
            let (yes, other) = if *side == "home" { (&g.home, &g.away) } else { (&g.away, &g.home) };
            render::Labels {
                yes_team: Some(yes.name.clone()),
                other_team: Some(other.name.clone()),
                event_date: g.local_date.clone().or_else(|| g.start_ts.and_then(eastern_date)),
                ..Default::default()
            }
        }
        (render::Template::Noaa { station, .. }, Need::Station { id }) if station == id => {
            let s = facts.stations.get(&need.key()).filter(|s| s.id == *station)?;
            render::Labels { station_name: Some(s.name.clone()), ..Default::default() }
        }
        // The SDK's list names its airports itself; others take the name in their report.
        (render::Template::Metar { icao, .. }, Need::Metar { icao: i }) if icao == i => render::Labels { station_name: Some(airport_name(icao, facts)?), ..Default::default() },
        _ => return None,
    };
    // Two names for one team would read as a game against itself.
    if l.yes_team.is_some() && l.yes_team == l.other_team {
        return None;
    }
    (!l.is_empty()).then_some(l)
}

// ---------------------------------------------------------------- fetching

/// Outside HTTP: direct, or through the fallback proxy (PREDICANT_CONTEXT_PROXY,
/// a socks5:// URL such as the witnesses' WARP tunnel) for hosts that refuse
/// this server's address.
struct Fetcher {
    direct: reqwest::Client,
    proxied: Option<reqwest::Client>,
    blocked: HashMap<String, Instant>,
}

/// Why a fetch failed: a missing record is retried much later.
enum FetchError {
    Missing,
    Failed(String),
}

fn client(proxy: Option<&str>) -> anyhow::Result<reqwest::Client> {
    let mut b = reqwest::Client::builder()
        .https_only(true)
        .redirect(reqwest::redirect::Policy::none())
        .user_agent(USER_AGENT)
        .connect_timeout(Duration::from_secs(5))
        .timeout(TIMEOUT);
    b = match proxy {
        Some(p) => b.proxy(reqwest::Proxy::all(p)?),
        None => b.no_proxy(),
    };
    Ok(b.build()?)
}

fn looks_blocked(status: u16) -> bool {
    matches!(status, 401 | 403 | 429 | 451 | 503)
}

impl Fetcher {
    fn from_env() -> anyhow::Result<Fetcher> {
        let proxy = std::env::var("PREDICANT_CONTEXT_PROXY").ok().filter(|p| p.starts_with("socks5://"));
        Ok(Fetcher { direct: client(None)?, proxied: proxy.as_deref().map(|p| client(Some(p))).transpose()?, blocked: HashMap::new() })
    }

    async fn once(c: &reqwest::Client, url: &str) -> Result<(u16, Vec<u8>), String> {
        let mut resp = c.get(url).header("accept", "application/json").send().await.map_err(|e| format!("request: {e}"))?;
        let status = resp.status().as_u16();
        if resp.content_length().is_some_and(|n| n as usize > MAX_BYTES) {
            return Err("answer too large".into());
        }
        let mut body = Vec::new();
        while let Some(chunk) = resp.chunk().await.map_err(|e| format!("body: {e}"))? {
            body.extend_from_slice(&chunk);
            if body.len() > MAX_BYTES {
                return Err("answer too large".into());
            }
        }
        Ok((status, body))
    }

    async fn get_json(&mut self, url: &str) -> Result<Value, FetchError> {
        let host = host_of(url);
        let blocked = self.blocked.get(&host).is_some_and(|t| t.elapsed() < BLOCKED_FOR);
        let mut answer = match (&self.proxied, blocked) {
            (Some(p), true) => Self::once(p, url).await,
            _ => Self::once(&self.direct, url).await,
        };
        let refused = match &answer {
            Ok((s, _)) => looks_blocked(*s),
            Err(_) => true,
        };
        if refused && !blocked {
            if let Some(p) = &self.proxied {
                let again = Self::once(p, url).await;
                if again.as_ref().is_ok_and(|(s, _)| !looks_blocked(*s)) {
                    self.blocked.insert(host, Instant::now());
                    answer = again;
                }
            }
        }
        let (status, body) = answer.map_err(FetchError::Failed)?;
        if status == 404 {
            return Err(FetchError::Missing);
        }
        if !(200..300).contains(&status) {
            return Err(FetchError::Failed(format!("HTTP {status}")));
        }
        serde_json::from_slice(&body).map_err(|e| FetchError::Failed(format!("not JSON: {e}")))
    }
}

fn now_secs() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

/// What to fetch now, unsettled markets first, without repeats.
pub fn due(markets: &HashMap<Pubkey, Market>, facts: &Facts, retry_at: &HashMap<String, i64>, now: i64) -> Vec<Need> {
    let mut rows: Vec<&Market> = markets.values().filter(|m| matches!(m.rule, Rule::WebProof { .. })).collect();
    rows.sort_by_key(|m| (m.status == status::SETTLED, std::cmp::Reverse(m.created_slot)));
    let mut seen = HashSet::new();
    let mut out = vec![];
    for m in rows {
        for n in needs(m) {
            let k = n.key();
            if !seen.insert(k.clone()) || retry_at.get(&k).is_some_and(|t| now < *t) {
                continue;
            }
            let wanted = match &n {
                Need::Station { .. } => !facts.stations.contains_key(&k),
                Need::Metar { icao } => predicant_sdk::airports::name(icao).is_none() && !facts.stations.contains_key(&k),
                Need::Espn { .. } | Need::Mlb { .. } => facts.games.get(&k).is_none_or(|g| game_due(g, now)),
            };
            if wanted {
                out.push(n);
            }
        }
    }
    out
}

#[derive(Serialize, Deserialize)]
struct Stored {
    #[serde(rename = "_id")]
    id: String,
    game: Option<Game>,
    station: Option<Station>,
}

async fn load(st: &Shared) -> anyhow::Result<usize> {
    use futures::TryStreamExt;
    let Some(db) = &st.db else { return Ok(0) };
    let rows: Vec<Stored> = db.collection::<Stored>(COLLECTION).find(mongodb::bson::doc! {}).await?.try_collect().await?;
    let mut c = st.cache.write().await;
    let n = rows.len();
    for r in rows {
        if let Some(g) = r.game {
            c.context.games.insert(r.id.clone(), g);
        }
        if let Some(s) = r.station {
            c.context.stations.insert(r.id, s);
        }
    }
    Ok(n)
}

async fn store(st: &Shared, row: Stored) {
    let Some(db) = &st.db else { return };
    let id = row.id.clone();
    if let Err(e) = db.collection::<Stored>(COLLECTION).replace_one(mongodb::bson::doc! {"_id": &id}, &row).upsert(true).await {
        tracing::warn!("context: couldn't keep {id}: {e}");
    }
}

/// Fetch, parse and keep one record. Err: when to try again.
async fn fetch_one(st: &Shared, f: &mut Fetcher, n: &Need, now: i64) -> Result<(), i64> {
    let k = n.key();
    let v = match f.get_json(&n.url()).await {
        Ok(v) => v,
        Err(FetchError::Missing) => {
            tracing::info!("context: {k}: not found; trying again in a day");
            return Err(now + RETRY_AFTER_MISSING);
        }
        Err(FetchError::Failed(e)) => {
            tracing::warn!("context: {k}: {e}");
            return Err(now + RETRY_AFTER);
        }
    };
    let unreadable = || {
        tracing::warn!("context: {k}: the answer isn't the record expected; trying again in a day");
        now + RETRY_AFTER_MISSING
    };
    let row = match n {
        Need::Station { id } => {
            let s = parse_station(&v, id, now).ok_or_else(unreadable)?;
            st.cache.write().await.context.stations.insert(k.clone(), s.clone());
            Stored { id: k, game: None, station: Some(s) }
        }
        Need::Metar { icao } => {
            let s = parse_metar_station(&v, icao, now).ok_or(now + RETRY_AFTER_MISSING)?;
            st.cache.write().await.context.stations.insert(k.clone(), s.clone());
            Stored { id: k, game: None, station: Some(s) }
        }
        Need::Espn { sport, league, event } => {
            let g = parse_espn(&v, sport, league, event, now).ok_or_else(unreadable)?;
            keep_game(st, &k, g, now).await
        }
        Need::Mlb { pk } => {
            let g = parse_mlb(&v, pk, now).ok_or_else(unreadable)?;
            keep_game(st, &k, g, now).await
        }
    };
    store(st, row).await;
    Ok(())
}

async fn keep_game(st: &Shared, k: &str, g: Game, now: i64) -> Stored {
    let mut c = st.cache.write().await;
    let g = merge_game(c.context.games.get(k), g, now);
    c.context.games.insert(k.to_string(), g.clone());
    Stored { id: k.to_string(), game: Some(g), station: None }
}

/// The background task: load what was kept, then fetch what's missing or due, a few at a time.
/// PREDICANT_CONTEXT_FETCH=off serves only what is kept (and the rule-only contexts).
pub async fn run(st: Shared) {
    match load(&st).await {
        Ok(n) if n > 0 => tracing::info!("context: {n} records from MongoDB"),
        Ok(_) => {}
        Err(e) => tracing::warn!("context: couldn't read kept records: {e:#}"),
    }
    if std::env::var("PREDICANT_CONTEXT_FETCH").is_ok_and(|v| v == "off" || v == "0") {
        return;
    }
    let mut fetcher = match Fetcher::from_env() {
        Ok(f) => f,
        Err(e) => {
            tracing::warn!("context: no HTTP client ({e:#}); not fetching");
            return;
        }
    };
    let mut retry_at: HashMap<String, i64> = HashMap::new();
    loop {
        let now = now_secs();
        let todo = {
            let c = st.cache.read().await;
            due(&c.markets, &c.context, &retry_at, now)
        };
        for (i, n) in todo.into_iter().take(MAX_PER_PASS).enumerate() {
            if i > 0 {
                tokio::time::sleep(SPACING).await;
            }
            match fetch_one(&st, &mut fetcher, &n, now_secs()).await {
                Ok(()) => {
                    retry_at.remove(&n.key());
                }
                Err(at) => {
                    retry_at.insert(n.key(), at);
                }
            }
        }
        tokio::time::sleep(PASS_EVERY).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use predicant_sdk::{Cmp, JsonGuard, PriceTest};

    const NHL: &str = include_str!("../fixtures/context/espn-nhl-401892859.json");
    const NBA: &str = include_str!("../fixtures/context/espn-nba-401909452.json");
    const NFL: &str = include_str!("../fixtures/context/espn-nfl-401873096.json");
    const MLB: &str = include_str!("../fixtures/context/mlb-schedule-776135.json");
    const KMIA: &str = include_str!("../fixtures/context/nws-station-KMIA.json");
    // Trimmed real ESPN summaries: a Champions League game before kick-off, a Ligue 1 draw,
    // an ODI before it starts, a finished T20, an abandoned and a postponed match.
    const UCL: &str = include_str!("../fixtures/context/espn-soccer-ucl-401915285.json");
    const FRA_DRAW: &str = include_str!("../fixtures/context/espn-soccer-fra1-401876399.json");
    const ODI: &str = include_str!("../fixtures/context/espn-cricket-24286-1529235.json");
    const T20_DONE: &str = include_str!("../fixtures/context/espn-cricket-20921-1557462.json");
    const ABANDONED: &str = include_str!("../fixtures/context/espn-cricket-1560145-1560155.json");
    const POSTPONED: &str = include_str!("../fixtures/context/espn-cricket-24580-1545363.json");
    const NOW: i64 = 1_796_440_000;

    fn blank_market() -> Market {
        use anchor_lang::{AnchorDeserialize, Space};
        let zeros = vec![0u8; Market::INIT_SPACE + 64];
        Market::deserialize(&mut &zeros[..]).unwrap()
    }

    fn web_market(sources: Vec<SourceSpec>, needed: u8, mode: WebMode, close_ts: i64) -> Market {
        let mut m = blank_market();
        m.rule = Rule::WebProof { sources, sources_needed: needed, witnesses: vec![[1; 20]; 4], threshold: 3, max_age_secs: 300, grace_secs: 172_800, mode, observe_after: close_ts };
        m.close_ts = close_ts;
        m
    }

    /// The create page's ESPN template: YES if `team` is the winner once the game is completed.
    fn espn_source(path: &str, event: &str, team: &str) -> SourceSpec {
        let comps = "/header/competitions/0";
        SourceSpec {
            url: format!("https://site.api.espn.com/apis/site/v2/sports/{path}/summary?event={event}"),
            check: WebCheck::Json {
                guard: Some(JsonGuard { select: JsonSelect::Pointer { pointer: format!("{comps}/status/type/completed") }, value: "true".into() }),
                select: JsonSelect::Find { array: format!("{comps}/competitors"), key: "/team/abbreviation".into(), key_value: format!("\"{team}\""), field: "/winner".into() },
                test: JsonTest::Equals { value: "true".into() },
            },
        }
    }

    /// The create page's cricket template: YES if `team` is marked the winner (the string "true") once the state is "post".
    fn cricket_source(league: &str, event: &str, team: &str) -> SourceSpec {
        let comps = "/header/competitions/0";
        SourceSpec {
            url: format!("https://site.api.espn.com/apis/site/v2/sports/cricket/{league}/summary?event={event}"),
            check: WebCheck::Json {
                guard: Some(JsonGuard { select: JsonSelect::Pointer { pointer: format!("{comps}/status/type/state") }, value: "\"post\"".into() }),
                select: JsonSelect::Find { array: format!("{comps}/competitors"), key: "/team/abbreviation".into(), key_value: format!("\"{team}\""), field: "/winner".into() },
                test: JsonTest::Equals { value: "\"true\"".into() },
            },
        }
    }

    fn temperature_source(url: &str, pointer: &str) -> SourceSpec {
        SourceSpec {
            url: url.into(),
            check: WebCheck::Json { guard: None, select: JsonSelect::Pointer { pointer: pointer.into() }, test: JsonTest::Number { cmp: Cmp::Gte, value: 300, decimals: 1, allow_string: false } },
        }
    }

    fn facts_with(n: &Need, body: &str) -> Facts {
        let v: Value = serde_json::from_str(body).unwrap();
        let mut f = Facts::default();
        match n {
            Need::Espn { sport, league, event } => {
                f.games.insert(n.key(), parse_espn(&v, sport, league, event, NOW).unwrap());
            }
            Need::Mlb { pk } => {
                f.games.insert(n.key(), parse_mlb(&v, pk, NOW).unwrap());
            }
            Need::Station { id } => {
                f.stations.insert(n.key(), parse_station(&v, id, NOW).unwrap());
            }
            Need::Metar { icao } => {
                f.stations.insert(n.key(), parse_metar_station(&v, icao, NOW).unwrap());
            }
        }
        f
    }

    #[test]
    fn an_nhl_game_from_espns_summary() {
        let m = web_market(vec![espn_source("hockey/nhl", "401892859", "BOS")], 1, WebMode::FinalResult, 1_796_493_600);
        let n = needs(&m);
        assert_eq!(n, vec![Need::Espn { sport: "hockey".into(), league: "nhl".into(), event: "401892859".into() }]);
        let c = build(&m, &facts_with(&n[0], NHL));
        assert_eq!(
            c,
            json!({
                "kind": "sports", "source": "espn", "sport": "hockey", "league": "NHL", "league_name": "National Hockey League",
                "event_id": "401892859", "season_type": "regular season", "match_class": null, "start_ts": 1_796_493_600, "neutral_site": false,
                "venue": {"name": "TD Garden", "city": "Boston", "state": "MA"},
                "home": {"name": "Boston Bruins", "short_name": "Bruins", "abbreviation": "BOS", "record": "16-10-1"},
                "away": {"name": "Detroit Red Wings", "short_name": "Red Wings", "abbreviation": "DET", "record": "10-15-3"},
                "yes": "home", "fetched_ts": NOW, "records_ts": NOW,
            })
        );
        // Not fetched yet: nothing, rather than a vaguer web context.
        assert_eq!(build(&m, &Facts::default()), Value::Null);
    }

    #[test]
    fn yes_backs_the_away_team_and_a_finished_game_keeps_its_facts() {
        let m = web_market(vec![espn_source("basketball/nba", "401909452", "BOS")], 1, WebMode::FinalResult, 1_796_517_000);
        let c = build(&m, &facts_with(&needs(&m)[0], NBA));
        assert_eq!(c["home"]["name"], "Detroit Pistons");
        assert_eq!(c["away"]["record"], "14-8");
        assert_eq!(c["yes"], "away");
        assert_eq!(c["venue"], json!({"name": "Little Caesars Arena", "city": "Detroit", "state": "MI"}));

        let m = web_market(vec![espn_source("football/nfl", "401873096", "LAR")], 1, WebMode::FinalResult, 1_796_346_900);
        let f = facts_with(&needs(&m)[0], NFL);
        let g = f.games.values().next().unwrap();
        assert_eq!(g.state.as_deref(), Some("post"));
        assert!(!game_due(g, NOW + 30 * 86_400), "a game that has started is never fetched again");
        let c = build(&m, &f);
        assert_eq!((c["league"].as_str(), c["yes"].as_str(), c["venue"]["city"].as_str()), (Some("NFL"), Some("home"), Some("Inglewood")));
        // A team the summary doesn't list: the teams are still shown, without a side.
        let m = web_market(vec![espn_source("football/nfl", "401873096", "XYZ")], 1, WebMode::FinalResult, 1_796_346_900);
        assert_eq!(build(&m, &f)["yes"], Value::Null);
    }

    #[test]
    fn an_mlb_game_from_mlbs_schedule() {
        let pk = "776135";
        let find = |field: &str| JsonSelect::Find { array: "/dates/0/games".into(), key: "/gamePk".into(), key_value: pk.into(), field: field.into() };
        let src = SourceSpec {
            url: format!("https://statsapi.mlb.com/api/v1/schedule?sportId=1&gamePk={pk}"),
            check: WebCheck::Json {
                guard: Some(JsonGuard { select: find("/status/abstractGameState"), value: "\"Final\"".into() }),
                select: find("/teams/away/isWinner"),
                test: JsonTest::Equals { value: "true".into() },
            },
        };
        let m = web_market(vec![src], 1, WebMode::FinalResult, 1_759_086_420);
        let n = needs(&m);
        assert_eq!(n[0].url(), "https://statsapi.mlb.com/api/v1/schedule?sportId=1&gamePk=776135&hydrate=venue(location)");
        let c = build(&m, &facts_with(&n[0], MLB));
        assert_eq!(c["home"], json!({"name": "Los Angeles Angels", "short_name": null, "abbreviation": null, "record": "72-90"}));
        assert_eq!(c["away"]["record"], "87-75");
        assert_eq!((c["yes"].as_str(), c["season_type"].as_str(), c["start_ts"].as_i64()), (Some("away"), Some("regular season"), Some(1_759_086_420)));
        assert_eq!(c["venue"], json!({"name": "Angel Stadium", "city": "Anaheim", "state": "CA"}));
    }

    #[test]
    fn a_temperature_market_names_its_station() {
        let m = web_market(
            vec![
                temperature_source("https://api.weather.gov/stations/KMIA/observations/latest", "/properties/temperature/value"),
                temperature_source("https://api.open-meteo.com/v1/forecast?latitude=25.7959&longitude=-80.2870&current=temperature_2m", "/current/temperature_2m"),
            ],
            2,
            WebMode::BeforeDeadline,
            1_796_446_800,
        );
        let n = needs(&m);
        assert_eq!(n, vec![Need::Station { id: "KMIA".into() }]);
        assert_eq!(n[0].url(), "https://api.weather.gov/stations/KMIA");
        let sources = json!([{"host": "api.weather.gov", "name": "National Weather Service"}, {"host": "api.open-meteo.com", "name": "Open-Meteo"}]);
        assert_eq!(
            build(&m, &facts_with(&n[0], KMIA)),
            json!({
                "kind": "weather", "station": "KMIA", "station_name": "Miami, Miami International Airport", "place": "Miami International Airport", "city": "Miami",
                "measure": "temperature", "unit": "celsius", "cmp": "gte", "threshold": "30", "threshold_f": "86",
                "mode": "before_deadline", "deadline_ts": 1_796_446_800, "sources": sources, "sources_needed": 2,
            })
        );
        // Before the station is fetched: the code stands in for its name.
        let c = build(&m, &Facts::default());
        assert_eq!((c["kind"].as_str(), c["station"].as_str(), &c["station_name"]), (Some("weather"), Some("KMIA"), &Value::Null));
        assert_eq!((fahrenheit(-45, 1), decimal(-45, 1), fahrenheit(155, 1)), ("23.9".to_string(), "-4.5".to_string(), "59.9".to_string()));
    }

    #[test]
    fn price_markets_need_no_fetch() {
        let sol = feeds::by_symbol("SOL/USD").unwrap();
        let mut m = blank_market();
        m.rule = Rule::PythPrice { feed_id: sol.id(), expo: -8, mint: sol.mint(), test: PriceTest::Move { bps: 200 }, max_conf_bps: 100, max_delay_secs: 120, witnesses: vec![], threshold: 3 };
        m.close_ts = 1_796_504_400;
        assert!(needs(&m).is_empty());
        let c = build(&m, &Facts::default());
        assert_eq!(c, json!({"kind": "price", "feed": "SOL/USD", "symbol": "SOL", "name": "Solana", "quote": "USD", "test": {"type": "move", "bps": 200}, "open_price": null, "close_ts": 1_796_504_400}));
        m.open_price = 7_082_000_000;
        m.open_publish_time = 1_796_400_000;
        assert_eq!(build(&m, &Facts::default())["open_price"], "70.82");
        m.rule = Rule::PythPrice { feed_id: sol.id(), expo: -8, mint: sol.mint(), test: PriceTest::Range { low: 7_000_000_000, high: 7_500_000_000 }, max_conf_bps: 100, max_delay_secs: 120, witnesses: vec![], threshold: 3 };
        assert_eq!(build(&m, &Facts::default())["test"]["high_display"], "75.00");
    }

    #[test]
    fn move_market_titles_name_the_level_once_trading_opens() {
        // Devnet's GG12fDDhrNgFjXNUscgR276WjPSue1hYciDsmoedCogj: BTC/USD at least 3% down from its opening price.
        let btc = feeds::by_symbol("BTC/USD").unwrap();
        let mut m = blank_market();
        m.rule = Rule::PythPrice { feed_id: btc.id(), expo: -8, mint: btc.mint(), test: PriceTest::Move { bps: -300 }, max_conf_bps: 100, max_delay_secs: 120, witnesses: vec![], threshold: 3 };
        m.close_ts = 1_796_590_800;
        assert_eq!(render::market_title_with(&m, None), "BTC/USD ≤ open − 3.00% at 2026-12-06 21:00:00 UTC");
        m.open_price = 5_937_936_538_639;
        m.open_publish_time = 1_796_224_123;
        assert_eq!(render::market_title_with(&m, None), "BTC/USD ≤ 57597.98 (open − 3.00%) at 2026-12-06 21:00:00 UTC");
        assert_eq!(build(&m, &Facts::default())["open_price"], "59379.36538639");
        // 78KmYsnnMNy6TNERoWpBNa1JBtr7h2Q4W6dKwvBqsoKa: at least 2% up, rounded up.
        m.rule = Rule::PythPrice { feed_id: btc.id(), expo: -8, mint: btc.mint(), test: PriceTest::Move { bps: 200 }, max_conf_bps: 100, max_delay_secs: 120, witnesses: vec![], threshold: 3 };
        m.open_price = 5_861_990_259_999;
        m.close_ts = 1_796_562_000;
        assert_eq!(render::market_title_with(&m, None), "BTC/USD ≥ 59792.31 (open + 2.00%) at 2026-12-06 13:00:00 UTC");
    }

    #[test]
    fn two_source_weather_markets_take_the_first_sources_title() {
        // Devnet's B5k4ANQH…: NWS at KMIA, then Open-Meteo at the same spot; both must agree.
        let nws = SourceSpec {
            url: "https://api.weather.gov/stations/KMIA/observations/latest".into(),
            check: WebCheck::Json { guard: None, select: JsonSelect::Pointer { pointer: "/properties/temperature/value".into() }, test: JsonTest::Number { cmp: Cmp::Gte, value: 300, decimals: 1, allow_string: false } },
        };
        let meteo = SourceSpec {
            url: "https://api.open-meteo.com/v1/forecast?latitude=25.7959&longitude=-80.287&current=temperature_2m".into(),
            check: WebCheck::Json { guard: None, select: JsonSelect::Pointer { pointer: "/current/temperature_2m".into() }, test: JsonTest::Number { cmp: Cmp::Gte, value: 300, decimals: 1, allow_string: false } },
        };
        let m = web_market(vec![nws, meteo], 2, WebMode::BeforeDeadline, 1_796_446_800);
        let l = labels(&m.rule, &facts_with(&needs(&m)[0], KMIA)).unwrap();
        assert_eq!(l.station_name.as_deref(), Some("Miami, Miami International Airport"));
        assert_eq!(render::market_title_with(&m, Some(&l)), "Will Miami, Miami International Airport (KMIA) report 30 °C (86 °F) or more before 2026-12-05 05:00:00 UTC?");
        assert_eq!(render::market_title_with(&m, None), "Will weather station KMIA report a temperature at or above 30.0 °C before 2026-12-05 05:00:00 UTC?");
    }

    #[test]
    fn other_web_markets_say_only_where_they_read() {
        let src = SourceSpec {
            url: "https://api.fiscaldata.treasury.gov/services/api/fiscal_service/v2/accounting/od/debt_to_penny?filter=record_date:eq:2026-12-01".into(),
            check: WebCheck::Json { guard: None, select: JsonSelect::Pointer { pointer: "/data/0/tot_pub_debt_out_amt".into() }, test: JsonTest::Number { cmp: Cmp::Gte, value: 1, decimals: 2, allow_string: true } },
        };
        let m = web_market(vec![src], 1, WebMode::FinalResult, 1_796_500_000);
        assert!(needs(&m).is_empty());
        assert_eq!(
            build(&m, &Facts::default()),
            json!({"kind": "web", "mode": "final_result", "deadline_ts": 1_796_500_000, "sources": [{"host": "api.fiscaldata.treasury.gov", "name": "US Treasury Fiscal Data"}], "sources_needed": 1})
        );
        // A temperature check read as a final record isn't the weather template.
        let m = web_market(vec![temperature_source("https://api.weather.gov/stations/KMIA/observations/latest", "/properties/temperature/value")], 1, WebMode::FinalResult, 5);
        assert_eq!(build(&m, &Facts::default())["kind"], "web");
    }

    #[test]
    fn only_urls_built_from_checked_parts_are_fetched() {
        for bad in [
            "https://site.api.espn.com/apis/site/v2/sports/hockey/nhl/summary?event=4018x",
            "https://site.api.espn.com/apis/site/v2/sports/hockey/NHL%2F../summary?event=1",
            "http://site.api.espn.com/apis/site/v2/sports/hockey/nhl/summary?event=1",
            "https://site.api.espn.com.evil.example/apis/site/v2/sports/hockey/nhl/summary?event=1",
            "https://api.weather.gov/stations/K/observations/latest",
            "https://api.weather.gov/stations/KMIA/observations",
            "https://statsapi.mlb.com/api/v1/schedule?gamePk=1;2",
            "https://example.com/stations/KMIA/observations/latest",
        ] {
            assert_eq!(need_of(bad), None, "{bad}");
        }
        assert_eq!(need_of("https://api.weather.gov/stations/kbos/observations/latest"), Some(Need::Station { id: "KBOS".into() }));
    }

    #[test]
    fn games_are_refreshed_until_they_start_and_records_at_most_daily() {
        let v: Value = serde_json::from_str(NHL).unwrap();
        let g = parse_espn(&v, "hockey", "nhl", "401892859", NOW).unwrap();
        let start = g.start_ts.unwrap();
        assert!(!game_due(&g, NOW + 3600));
        assert!(game_due(&g, NOW + REFRESH_BEFORE_START));
        assert!(!game_due(&g, start + 1));
        // Six hours later the start time moved and ESPN shows a new record: the start is taken, the record kept.
        let mut later = g.clone();
        later.start_ts = Some(start + 1800);
        later.home.record = Some("17-10-1".into());
        let merged = merge_game(Some(&g), parse_moved(later.clone(), NOW + REFRESH_BEFORE_START), NOW + REFRESH_BEFORE_START);
        assert_eq!((merged.start_ts, merged.home.record.as_deref(), merged.records_ts), (Some(start + 1800), Some("16-10-1"), NOW));
        // A day after the records were taken, new ones are.
        let merged = merge_game(Some(&g), parse_moved(later, NOW + RECORDS_EVERY), NOW + RECORDS_EVERY);
        assert_eq!((merged.home.record.as_deref(), merged.records_ts), (Some("17-10-1"), NOW + RECORDS_EVERY));

        // What's due: missing records once each, a kept station never again.
        let mut markets = HashMap::new();
        let espn = web_market(vec![espn_source("hockey/nhl", "401892859", "BOS")], 1, WebMode::FinalResult, start);
        markets.insert(Pubkey::new_unique(), espn.clone());
        markets.insert(Pubkey::new_unique(), espn);
        markets.insert(
            Pubkey::new_unique(),
            web_market(vec![temperature_source("https://api.weather.gov/stations/KMIA/observations/latest", "/properties/temperature/value")], 1, WebMode::BeforeDeadline, 9),
        );
        let mut facts = Facts::default();
        assert_eq!(due(&markets, &facts, &HashMap::new(), NOW).len(), 2);
        let retry: HashMap<String, i64> = [("nws:KMIA".to_string(), NOW + 60)].into_iter().collect();
        assert_eq!(due(&markets, &facts, &retry, NOW).len(), 1, "a failed fetch waits");
        facts.games.insert("espn:hockey/nhl/401892859".into(), g);
        facts.stations.insert("nws:KMIA".into(), parse_station(&serde_json::from_str(KMIA).unwrap(), "KMIA", NOW).unwrap());
        assert!(due(&markets, &facts, &HashMap::new(), NOW + 3600).is_empty());
        assert_eq!(due(&markets, &facts, &HashMap::new(), NOW + REFRESH_BEFORE_START).len(), 1);
    }

    fn parse_moved(mut g: Game, now: i64) -> Game {
        g.fetched_ts = now;
        g.records_ts = now;
        g
    }

    fn mlb_source(pk: &str, side: &str) -> SourceSpec {
        let find = |field: &str| JsonSelect::Find { array: "/dates/0/games".into(), key: "/gamePk".into(), key_value: pk.into(), field: field.into() };
        SourceSpec {
            url: format!("https://statsapi.mlb.com/api/v1/schedule?sportId=1&gamePk={pk}"),
            check: WebCheck::Json {
                guard: Some(JsonGuard { select: find("/status/abstractGameState"), value: "\"Final\"".into() }),
                select: find(&format!("/teams/{side}/isWinner")),
                test: JsonTest::Equals { value: "true".into() },
            },
        }
    }

    #[test]
    fn template_markets_get_display_names_for_their_titles() {
        // ESPN: BOS is the away team in Detroit; the 00:30 UTC start is the evening before in New York.
        let m = web_market(vec![espn_source("basketball/nba", "401909452", "BOS")], 1, WebMode::FinalResult, 1_796_517_000);
        let f = facts_with(&needs(&m)[0], NBA);
        let l = labels(&m.rule, &f).unwrap();
        assert_eq!(
            l,
            render::Labels { yes_team: Some("Boston Celtics".into()), other_team: Some("Detroit Pistons".into()), event_date: Some("2026-12-05".into()), ..Default::default() }
        );
        assert_eq!(render::title_with(&m.rule, m.close_ts, 6, Some(&l)), "Will the Boston Celtics beat the Detroit Pistons (Dec 5)?");
        // The home side's team, from the NHL summary.
        let m = web_market(vec![espn_source("hockey/nhl", "401892859", "BOS")], 1, WebMode::FinalResult, 1_796_493_600);
        let l = labels(&m.rule, &facts_with(&needs(&m)[0], NHL)).unwrap();
        assert_eq!((l.yes_team.as_deref(), l.other_team.as_deref(), l.event_date.as_deref()), (Some("Boston Bruins"), Some("Detroit Red Wings"), Some("2026-12-05")));

        // A team the summary doesn't list, or lists in another case than the check compares: no names.
        let m = web_market(vec![espn_source("basketball/nba", "401909452", "XYZ")], 1, WebMode::FinalResult, 1_796_517_000);
        assert_eq!(labels(&m.rule, &f), None);
        let m = web_market(vec![espn_source("basketball/nba", "401909452", "BOS")], 1, WebMode::FinalResult, 1_796_517_000);
        let mut odd = Facts::default();
        let mut g = f.games.values().next().unwrap().clone();
        g.away.abbreviation = Some("Bos".into());
        odd.games.insert(needs(&m)[0].key(), g);
        assert_eq!(labels(&m.rule, &odd), None);
        // Not fetched yet: no names.
        assert_eq!(labels(&m.rule, &Facts::default()), None);
        // Not exactly the template (wrong mode): no names, even with the game fetched.
        let near = web_market(vec![espn_source("basketball/nba", "401909452", "BOS")], 1, WebMode::BeforeDeadline, 1_796_517_000);
        assert_eq!(labels(&near.rule, &f), None);

        // MLB: the rule's side against the other side, on MLB's own date.
        let m = web_market(vec![mlb_source("776135", "away")], 1, WebMode::FinalResult, 1_759_086_420);
        let f = facts_with(&needs(&m)[0], MLB);
        let l = labels(&m.rule, &f).unwrap();
        assert_eq!((l.yes_team.as_deref(), l.other_team.as_deref(), l.event_date.as_deref()), (Some("Houston Astros"), Some("Los Angeles Angels"), Some("2025-09-28")));
        assert_eq!(render::title_with(&m.rule, m.close_ts, 6, Some(&l)), "Will the Houston Astros beat the Los Angeles Angels (Sep 28)?");
        let home = web_market(vec![mlb_source("776135", "home")], 1, WebMode::FinalResult, 1_759_086_420);
        assert_eq!(labels(&home.rule, &f).and_then(|l| l.yes_team).as_deref(), Some("Los Angeles Angels"));

        // NWS: the station's own name.
        let m = web_market(vec![temperature_source("https://api.weather.gov/stations/KMIA/observations/latest", "/properties/temperature/value")], 1, WebMode::BeforeDeadline, 1_796_446_800);
        let l = labels(&m.rule, &facts_with(&needs(&m)[0], KMIA)).unwrap();
        assert_eq!(l, render::Labels { station_name: Some("Miami, Miami International Airport".into()), ..Default::default() });
        assert_eq!(render::title_with(&m.rule, m.close_ts, 6, Some(&l)), "Will Miami, Miami International Airport (KMIA) report 30 °C (86 °F) or more before 2026-12-05 05:00:00 UTC?");

        // Treasury and other web markets need none.
        let src = SourceSpec {
            url: "https://api.fiscaldata.treasury.gov/services/api/fiscal_service/v2/accounting/od/debt_to_penny?filter=record_date:eq:2026-12-01".into(),
            check: WebCheck::Json { guard: None, select: JsonSelect::Pointer { pointer: "/data/0/tot_pub_debt_out_amt".into() }, test: JsonTest::Number { cmp: Cmp::Gte, value: 1, decimals: 2, allow_string: true } },
        };
        assert_eq!(labels(&web_market(vec![src], 1, WebMode::FinalResult, 5).rule, &f), None);
    }

    fn metar_source(icao: &str, cmp: Cmp, celsius: i64) -> SourceSpec {
        SourceSpec {
            url: format!("https://aviationweather.gov/api/data/metar?ids={icao}&format=json"),
            check: WebCheck::Json { guard: None, select: JsonSelect::Pointer { pointer: "/0/temp".into() }, test: JsonTest::Number { cmp, value: celsius, decimals: 0, allow_string: false } },
        }
    }

    fn ecb_source(cur: &str, date: &str, cmp: Cmp, rate: i64) -> SourceSpec {
        SourceSpec {
            url: format!("https://data-api.ecb.europa.eu/service/data/EXR/D.{cur}.EUR.SP00.A?startPeriod={date}&endPeriod={date}&format=jsondata"),
            check: WebCheck::Json {
                guard: Some(JsonGuard { select: JsonSelect::Pointer { pointer: "/structure/dimensions/observation/0/values/0/id".into() }, value: format!("\"{date}\"") }),
                select: JsonSelect::Pointer { pointer: "/dataSets/0/series/0:0:0:0:0/observations/0/0".into() },
                test: JsonTest::Number { cmp, value: rate, decimals: 4, allow_string: false },
            },
        }
    }

    #[test]
    fn world_weather_markets_name_their_airport() {
        // A listed airport: named from the SDK's list, nothing to fetch.
        let m = web_market(vec![metar_source("EGLL", Cmp::Gte, 12)], 1, WebMode::BeforeDeadline, 1_796_752_800);
        assert_eq!(needs(&m), vec![Need::Metar { icao: "EGLL".into() }]);
        let mut markets = HashMap::new();
        markets.insert(Pubkey::new_unique(), m.clone());
        assert!(due(&markets, &Facts::default(), &HashMap::new(), NOW).is_empty(), "a listed airport is never fetched");
        assert_eq!(
            build(&m, &Facts::default()),
            json!({
                "kind": "weather", "network": "metar", "station": "EGLL", "station_name": "London Heathrow", "place": "London Heathrow", "city": "London", "country": "United Kingdom",
                "measure": "temperature", "unit": "celsius", "cmp": "gte", "threshold": "12", "threshold_f": "54",
                "mode": "before_deadline", "deadline_ts": 1_796_752_800, "sources": [{"host": "aviationweather.gov", "name": "Aviation Weather Center"}], "sources_needed": 1,
            })
        );
        let l = labels(&m.rule, &Facts::default()).unwrap();
        assert_eq!(l, render::Labels { station_name: Some("London Heathrow".into()), ..Default::default() });
        assert_eq!(render::title_with(&m.rule, m.close_ts, 6, Some(&l)), "Will it reach 12 °C (54 °F) at London Heathrow by 2026-12-08 18:00:00 UTC?");

        // An airport the list doesn't have: its report's name, once fetched.
        let m = web_market(vec![metar_source("EGLL", Cmp::Lt, -2)], 1, WebMode::BeforeDeadline, 1_796_752_800);
        let mut lfll = m.clone();
        lfll.rule = web_market(vec![metar_source("LFLL", Cmp::Lt, -2)], 1, WebMode::BeforeDeadline, 1_796_752_800).rule;
        let n = needs(&lfll);
        assert_eq!(n[0].url(), "https://aviationweather.gov/api/data/metar?ids=LFLL&format=json");
        markets.insert(Pubkey::new_unique(), lfll.clone());
        assert_eq!(due(&markets, &Facts::default(), &HashMap::new(), NOW), n);
        assert_eq!(labels(&lfll.rule, &Facts::default()), None);
        assert_eq!(build(&lfll, &Facts::default())["station_name"], Value::Null);
        let report = json!([{"icaoId": "LFLL", "temp": 3, "name": "Lyon/Saint-Exupery Arpt, AR, FR"}]);
        let mut f = Facts::default();
        f.stations.insert(n[0].key(), parse_metar_station(&report, "LFLL", NOW).unwrap());
        assert!(due(&markets, &f, &HashMap::new(), NOW).is_empty());
        assert_eq!(render::title_with(&lfll.rule, lfll.close_ts, 6, labels(&lfll.rule, &f).as_ref()), "Will it drop below -2 °C (28 °F) at Lyon/Saint-Exupery Arpt, AR, FR by 2026-12-08 18:00:00 UTC?");
        assert_eq!(build(&lfll, &f)["station_name"], "Lyon/Saint-Exupery Arpt, AR, FR");
        assert_eq!(parse_metar_station(&json!([]), "LFLL", NOW), None);
        let _ = m;

        // Not the METAR shape: no airport context.
        for bad in ["https://aviationweather.gov/api/data/metar?ids=EGLL,LFPG&format=json", "https://aviationweather.gov/api/data/metar?ids=EGLL&format=xml", "http://aviationweather.gov/api/data/metar?ids=EGLL&format=json"] {
            assert_eq!(need_of(bad), None, "{bad}");
        }
    }

    #[test]
    fn euro_rate_markets_say_which_rate_and_day() {
        let m = web_market(vec![ecb_source("USD", "2026-12-15", Cmp::Gte, 10_900)], 1, WebMode::FinalResult, 1_797_346_800);
        assert!(needs(&m).is_empty());
        assert_eq!(
            build(&m, &Facts::default()),
            json!({
                "kind": "fx", "source": "ecb", "base": "EUR", "currency": "USD", "currency_name": "US dollar", "date": "2026-12-15",
                "cmp": "gte", "rate": "1.09", "rate_display": "$1.0900", "mode": "final_result", "deadline_ts": 1_797_346_800,
                "sources": [{"host": "data-api.ecb.europa.eu", "name": "European Central Bank"}], "sources_needed": 1,
            })
        );
        assert_eq!(labels(&m.rule, &Facts::default()), None, "the title needs no names");
        assert_eq!(render::title_with(&m.rule, m.close_ts, 6, None), "Will the euro be worth at least $1.0900 on Tue 15 Dec? (ECB reference rate)");
        // Read before the deadline, it isn't the template: just where it reads.
        let m = web_market(vec![ecb_source("USD", "2026-12-15", Cmp::Gte, 10_900)], 1, WebMode::BeforeDeadline, 1_797_346_800);
        assert_eq!(build(&m, &Facts::default())["kind"], "web");
    }

    #[test]
    fn soccer_games_get_titles_and_dates_where_they_are_played() {
        // The shape of a live market (Gte5Jas…): Barcelona host Manchester City, 20:00 UTC on 8 December.
        let m = web_market(vec![espn_source("soccer/uefa.champions", "401915285", "BAR")], 1, WebMode::FinalResult, 1_796_760_000);
        assert_eq!(needs(&m), vec![Need::Espn { sport: "soccer".into(), league: "uefa.champions".into(), event: "401915285".into() }]);
        let f = facts_with(&needs(&m)[0], UCL);
        let l = labels(&m.rule, &f).unwrap();
        assert_eq!((l.yes_team.as_deref(), l.other_team.as_deref(), l.event_date.as_deref()), (Some("Barcelona"), Some("Manchester City"), Some("2026-12-08")));
        assert_eq!(render::title_with(&m.rule, m.close_ts, 6, Some(&l)), "Will Barcelona beat Manchester City (Dec 8)?");
        let c = build(&m, &f);
        assert_eq!((c["sport"].as_str(), c["yes"].as_str(), c["home"]["name"].as_str()), (Some("soccer"), Some("home"), Some("Barcelona")));
        assert!(render::market_rule_text(&m).contains("A draw counts as NO"));

        // Codes with an underscore (the Copa del Rey) are fetched like any other.
        assert_eq!(
            need_of("https://site.api.espn.com/apis/site/v2/sports/soccer/esp.copa_del_rey/summary?event=401900001"),
            Some(Need::Espn { sport: "soccer".into(), league: "esp.copa_del_rey".into(), event: "401900001".into() })
        );
        // A late kick-off in Sydney is the next day there, and in UTC; Eastern time would say the day before.
        let ts = |s: &str| chrono::DateTime::parse_from_rfc3339(s).unwrap().timestamp();
        assert_eq!(game_date("soccer", "aus.1", ts("2026-12-12T04:00:00Z")).as_deref(), Some("2026-12-12"));
        assert_eq!(game_date("cricket", "8044", ts("2026-12-12T04:00:00Z")).as_deref(), Some("2026-12-12"));
        // The Americas keep Eastern dates (a 9 pm kick-off in Monterrey is after midnight UTC).
        assert_eq!(game_date("soccer", "mex.1", ts("2026-12-12T03:00:00Z")).as_deref(), Some("2026-12-11"));
        assert_eq!(game_date("basketball", "nba", ts("2026-12-12T03:00:00Z")).as_deref(), Some("2026-12-11"));
    }

    #[test]
    fn cricket_matches_get_titles_with_their_class() {
        let m = web_market(vec![cricket_source("24286", "1529235", "IND")], 1, WebMode::FinalResult, 1_797_150_600);
        assert_eq!(needs(&m), vec![Need::Espn { sport: "cricket".into(), league: "24286".into(), event: "1529235".into() }]);
        let f = facts_with(&needs(&m)[0], ODI);
        let g = f.games.values().next().unwrap();
        assert_eq!((g.home.name.as_str(), g.home.abbreviation.as_deref(), g.away.name.as_str()), ("India", Some("IND"), "Sri Lanka"));
        assert_eq!((g.match_class.as_deref(), g.start_ts, g.state.as_deref()), (Some("ODI"), Some(1_797_150_600), Some("pre")));
        assert_eq!(g.league_name.as_deref(), Some("Sri Lanka tour of India 2026/27"));
        let l = labels(&m.rule, &f).unwrap();
        assert_eq!(
            l,
            render::Labels { yes_team: Some("India".into()), other_team: Some("Sri Lanka".into()), event_date: Some("2026-12-13".into()), match_class: Some("ODI".into()), station_name: None }
        );
        assert_eq!(render::title_with(&m.rule, m.close_ts, 6, Some(&l)), "Will India beat Sri Lanka? (ODI, 13 Dec)");
        let away = web_market(vec![cricket_source("24286", "1529235", "SL")], 1, WebMode::FinalResult, 1_797_150_600);
        assert_eq!(render::title_with(&away.rule, away.close_ts, 6, labels(&away.rule, &f).as_ref()), "Will Sri Lanka beat India? (ODI, 13 Dec)");
        let c = build(&m, &f);
        assert_eq!((c["sport"].as_str(), c["match_class"].as_str(), c["yes"].as_str()), (Some("cricket"), Some("ODI"), Some("home")));
        let text = render::market_rule_text(&m);
        assert!(text.contains("A tie, draw or no result counts as NO, and so does a postponed or abandoned match"), "{text}");

        // A side the summary doesn't list gets no names; nor does the boolean `true` (never what ESPN writes for cricket).
        assert_eq!(labels(&web_market(vec![cricket_source("24286", "1529235", "AUS")], 1, WebMode::FinalResult, 1).rule, &f), None);
        let mut boolean = cricket_source("24286", "1529235", "IND");
        if let WebCheck::Json { test, .. } = &mut boolean.check {
            *test = JsonTest::Equals { value: "true".into() };
        }
        assert_eq!(labels(&web_market(vec![boolean], 1, WebMode::FinalResult, 1).rule, &f), None);
    }

    #[test]
    fn the_templates_checks_settle_real_espn_answers_as_their_titles_say() {
        use predicant_sdk::{check::evaluate, web_result};
        let run = |src: &SourceSpec, body: &str| evaluate(&src.check, 200, Some("application/json;charset=UTF-8"), body.as_bytes()).result;
        // Cricket: the winner is marked with the string "true".
        assert_eq!(run(&cricket_source("20921", "1557462", "MIE"), T20_DONE), web_result::HOLDS);
        assert_eq!(run(&cricket_source("20921", "1557462", "SW"), T20_DONE), web_result::DOES_NOT_HOLD);
        // An abandoned or postponed match is "post" with no winner: NO for both sides.
        for team in ["SSC", "ACCC"] {
            assert_eq!(run(&cricket_source("1560145", "1560155", team), ABANDONED), web_result::DOES_NOT_HOLD);
        }
        for team in ["NEP", "IND-A"] {
            assert_eq!(run(&cricket_source("24580", "1545363", team), POSTPONED), web_result::DOES_NOT_HOLD);
        }
        // Before the match the guard holds it back: never evidence either way.
        assert_eq!(run(&cricket_source("24286", "1529235", "IND"), ODI), web_result::MALFORMED);
        // The boolean `true` would read the real winner as NO, which is why the template compares the string.
        let mut boolean = cricket_source("20921", "1557462", "MIE");
        if let WebCheck::Json { test, .. } = &mut boolean.check {
            *test = JsonTest::Equals { value: "true".into() };
        }
        assert_eq!(run(&boolean, T20_DONE), web_result::DOES_NOT_HOLD);

        // Soccer: a 1-1 draw (Monaco v Auxerre) is NO for both clubs; a game not played yet is not final.
        for team in ["MON", "AUX"] {
            assert_eq!(run(&espn_source("soccer/fra.1", "401876399", team), FRA_DRAW), web_result::DOES_NOT_HOLD);
        }
        assert_eq!(run(&espn_source("soccer/uefa.champions", "401915285", "BAR"), UCL), web_result::MALFORMED);
    }

    #[test]
    fn games_kept_by_an_older_parser_are_fetched_again_once() {
        // A game kept before this version (no `parser` or `match_class` in MongoDB) and long started.
        let v: Value = serde_json::from_str(ODI).unwrap();
        let fresh = parse_espn(&v, "cricket", "24286", "1529235", NOW).unwrap();
        let mut old = serde_json::to_value(&fresh).unwrap();
        old.as_object_mut().unwrap().remove("parser");
        old.as_object_mut().unwrap().remove("match_class");
        let old: Game = serde_json::from_value(old).unwrap();
        assert_eq!((old.parser, old.match_class.as_deref()), (0, None));
        let after_start = fresh.start_ts.unwrap() + 86_400;
        assert!(game_due(&old, after_start), "an old record is fetched again, started or not");
        assert!(!game_due(&fresh, after_start), "a current one only before the start");

        let mut markets = HashMap::new();
        markets.insert(Pubkey::new_unique(), web_market(vec![cricket_source("24286", "1529235", "IND")], 1, WebMode::FinalResult, 1_797_150_600));
        let mut facts = Facts::default();
        facts.games.insert("espn:cricket/24286/1529235".into(), old);
        assert_eq!(due(&markets, &facts, &HashMap::new(), after_start).len(), 1);
        // Until it is fetched again, the title has names but no class; after, both.
        assert_eq!(labels(&markets.values().next().unwrap().rule, &facts).and_then(|l| l.match_class), None);
        facts.games.insert("espn:cricket/24286/1529235".into(), merge_game(facts.games.get("espn:cricket/24286/1529235"), fresh, after_start));
        assert!(due(&markets, &facts, &HashMap::new(), after_start).is_empty());
        assert_eq!(labels(&markets.values().next().unwrap().rule, &facts).and_then(|l| l.match_class).as_deref(), Some("ODI"));

        // Markets that exist with no context at all (never fetched) are due on the first pass.
        let mut soccer = HashMap::new();
        soccer.insert(Pubkey::new_unique(), web_market(vec![espn_source("soccer/uefa.champions", "401915285", "BAR")], 1, WebMode::FinalResult, 1_796_760_000));
        assert_eq!(due(&soccer, &Facts::default(), &HashMap::new(), after_start).len(), 1);
    }

    #[test]
    fn dates_are_taken_in_us_eastern_time() {
        let ts = |s: &str| chrono::DateTime::parse_from_rfc3339(s).unwrap().timestamp();
        assert_eq!(eastern_date(ts("2026-12-06T00:30:00Z")).as_deref(), Some("2026-12-05"));
        assert_eq!(eastern_date(ts("2026-12-06T05:00:00Z")).as_deref(), Some("2026-12-06"));
        assert_eq!(eastern_date(ts("2026-07-04T03:59:00Z")).as_deref(), Some("2026-07-03"));
        assert_eq!(eastern_date(ts("2026-07-04T04:00:00Z")).as_deref(), Some("2026-07-04"));
        // Daylight time starts 8 March 2026 at 07:00 UTC and ends 1 November 2026 at 06:00 UTC.
        assert_eq!(eastern_date(ts("2026-03-09T04:30:00Z")).as_deref(), Some("2026-03-09"));
        assert_eq!(eastern_date(ts("2026-03-08T04:30:00Z")).as_deref(), Some("2026-03-07"));
        assert_eq!(eastern_date(ts("2026-11-02T04:30:00Z")).as_deref(), Some("2026-11-01"));
        assert_eq!(eastern_date(ts("2026-11-01T04:30:00Z")).as_deref(), Some("2026-11-01"));
    }

    #[test]
    fn third_party_names_are_cleaned() {
        assert_eq!(clean("  Boston\u{0}\u{7} Bruins\n"), Some("Boston Bruins".into()));
        assert_eq!(clean(&"x".repeat(500)).map(|s| s.len()), Some(MAX_NAME));
        assert_eq!(clean(" \n"), None);
        assert_eq!(station_place("New York City, Central Park"), ("Central Park".into(), Some("New York City".into())));
        assert_eq!(station_place("Somewhere"), ("Somewhere".into(), None));
    }
}
