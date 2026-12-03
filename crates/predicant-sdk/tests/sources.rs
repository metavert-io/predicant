//! The check engine against the public JSON sources demo markets use: MLB,
//! NHL, ESPN, Formula 1 (Jolpica), the US Treasury and NOAA. The fixtures are
//! trimmed real responses (see tests/fixtures/sources/README.md); the ignored
//! test runs the same checks against the live endpoints.

use predicant_sdk::check::{evaluate, Outcome};
use predicant_sdk::{web_result, Cmp, JsonSelect, JsonTest, WebCheck};

const HOLDS: u8 = web_result::HOLDS;
const NOT: u8 = web_result::DOES_NOT_HOLD;
const MALFORMED: u8 = web_result::MALFORMED;

fn pointer(p: &str) -> JsonSelect {
    JsonSelect::Pointer { pointer: p.into() }
}
fn find(array: &str, key: &str, key_value: &str, field: &str) -> JsonSelect {
    JsonSelect::Find { array: array.into(), key: key.into(), key_value: key_value.into(), field: field.into() }
}
fn equals(select: JsonSelect, v: &str) -> WebCheck {
    WebCheck::Json { guard: None, select, test: JsonTest::Equals { value: v.into() } }
}
fn number(select: JsonSelect, cmp: Cmp, value: i64, decimals: u8, allow_string: bool) -> WebCheck {
    WebCheck::Json { guard: None, select, test: JsonTest::Number { cmp, value, decimals, allow_string } }
}

fn run(c: &WebCheck, content_type: &str, body: &str) -> Outcome {
    evaluate(c, 200, Some(content_type), body.as_bytes())
}

/// One demo check: the URL a witness fetches, the check, and what the fixture gives.
struct Case {
    name: &'static str,
    url: &'static str,
    content_type: &'static str,
    fixture: &'static str,
    check: WebCheck,
    result: u8,
    extracted: &'static str,
}

fn cases() -> Vec<Case> {
    let mlb_sched = include_str!("fixtures/sources/mlb_schedule.json");
    let mlb_game = include_str!("fixtures/sources/mlb_game.json");
    let nhl = include_str!("fixtures/sources/nhl_score.json");
    let espn = include_str!("fixtures/sources/espn_nfl_summary.json");
    let f1 = include_str!("fixtures/sources/f1_results.json");
    let treasury = include_str!("fixtures/sources/treasury_debt.json");
    let noaa = include_str!("fixtures/sources/noaa_observation.json");
    vec![
        Case {
            name: "MLB: the Nationals won game 822679 (found in the day's schedule by gamePk)",
            url: "https://statsapi.mlb.com/api/v1/schedule?sportId=1&date=2026-09-27",
            content_type: "application/json;charset=UTF-8",
            fixture: mlb_sched,
            check: equals(find("/dates/0/games", "/gamePk", "822679", "/teams/home/isWinner"), "true"),
            result: HOLDS,
            extracted: "true",
        },
        Case {
            name: "MLB: game 822679 is final",
            url: "https://statsapi.mlb.com/api/v1.1/game/822679/feed/live",
            content_type: "application/json;charset=UTF-8",
            fixture: mlb_game,
            check: equals(pointer("/gameData/status/abstractGameState"), "\"Final\""),
            result: HOLDS,
            extracted: "\"Final\"",
        },
        Case {
            name: "MLB: the home side scored at least 7 runs",
            url: "https://statsapi.mlb.com/api/v1.1/game/822679/feed/live",
            content_type: "application/json;charset=UTF-8",
            fixture: mlb_game,
            check: number(pointer("/liveData/linescore/teams/home/runs"), Cmp::Gte, 7, 0, false),
            result: NOT,
            extracted: "6",
        },
        Case {
            name: "NHL: game 2026020428 is over",
            url: "https://api-web.nhle.com/v1/score/2026-11-29",
            content_type: "application/json",
            fixture: nhl,
            check: equals(find("/games", "/id", "2026020428", "/gameState"), "\"OFF\""),
            result: HOLDS,
            extracted: "\"OFF\"",
        },
        Case {
            name: "NHL: Chicago scored at least 3",
            url: "https://api-web.nhle.com/v1/score/2026-11-29",
            content_type: "application/json",
            fixture: nhl,
            check: number(find("/games", "/homeTeam/abbrev", "\"CHI\"", "/homeTeam/score"), Cmp::Gte, 3, 0, false),
            result: HOLDS,
            extracted: "3",
        },
        Case {
            name: "ESPN: Cincinnati won (competitor found by abbreviation)",
            url: "https://site.api.espn.com/apis/site/v2/sports/football/nfl/summary?event=401873087",
            content_type: "application/json;charset=UTF-8",
            fixture: espn,
            check: equals(find("/header/competitions/0/competitors", "/team/abbreviation", "\"CIN\"", "/winner"), "true"),
            result: HOLDS,
            extracted: "true",
        },
        Case {
            name: "ESPN: New Orleans scored more than 10 (ESPN sends scores as strings)",
            url: "https://site.api.espn.com/apis/site/v2/sports/football/nfl/summary?event=401873087",
            content_type: "application/json;charset=UTF-8",
            fixture: espn,
            check: number(find("/header/competitions/0/competitors", "/team/abbreviation", "\"NO\"", "/score"), Cmp::Gt, 10, 0, true),
            result: NOT,
            extracted: "9",
        },
        Case {
            name: "F1: Antonelli won the Qatar Grand Prix (driver found by id)",
            url: "https://api.jolpi.ca/ergast/f1/2026/22/results.json",
            content_type: "application/json",
            fixture: f1,
            check: equals(find("/MRData/RaceTable/Races/0/Results", "/Driver/driverId", "\"antonelli\"", "/position"), "\"1\""),
            result: HOLDS,
            extracted: "\"1\"",
        },
        Case {
            name: "Treasury: total public debt at least $40.5 trillion on 2026-11-30",
            url: "https://api.fiscaldata.treasury.gov/services/api/fiscal_service/v2/accounting/od/debt_to_penny?filter=record_date:eq:2026-11-30",
            content_type: "application/json",
            fixture: treasury,
            check: number(pointer("/data/0/tot_pub_debt_out_amt"), Cmp::Gte, 4_050_000_000_000_000, 2, true),
            result: HOLDS,
            extracted: "40906043927527.08",
        },
        Case {
            name: "NOAA: Central Park below freezing",
            url: "https://api.weather.gov/stations/KNYC/observations/latest",
            content_type: "application/geo+json",
            fixture: noaa,
            check: number(pointer("/properties/temperature/value"), Cmp::Lt, 0, 1, false),
            result: NOT,
            extracted: "6.1",
        },
    ]
}

#[test]
fn demo_checks_read_the_real_shapes() {
    for c in cases() {
        let out = run(&c.check, c.content_type, c.fixture);
        assert_eq!((out.result, out.extracted.as_str()), (c.result, c.extracted), "{}: {}", c.name, out.reason);
    }
}

/// The ways each source could trip a careless check, and what the engine does instead.
#[test]
fn source_quirks_are_unreadable_not_wrong() {
    let nhl = include_str!("fixtures/sources/nhl_score.json");
    let espn = include_str!("fixtures/sources/espn_nfl_summary.json");
    let noaa = include_str!("fixtures/sources/noaa_observation.json");
    let treasury = include_str!("fixtures/sources/treasury_debt.json");
    let mlb = include_str!("fixtures/sources/mlb_schedule.json");

    // NHL game still being played: a readable "not yet", not an error.
    let live = nhl.replacen("\"gameState\": \"OFF\"", "\"gameState\": \"LIVE\"", 1);
    assert_ne!(live, nhl, "fixture has the field");
    let over = equals(find("/games", "/id", "2026020428", "/gameState"), "\"OFF\"");
    assert_eq!(run(&over, "application/json", &live).result, NOT);
    // A game id that isn't on that day's page: unreadable, never NO.
    let missing = equals(find("/games", "/id", "2026029999", "/gameState"), "\"OFF\"");
    assert_eq!(run(&missing, "application/json", nhl).result, MALFORMED);
    // Ids compare as JSON values: the string "2026020428" is not the number.
    let stringly = equals(find("/games", "/id", "\"2026020428\"", "/gameState"), "\"OFF\"");
    assert_eq!(run(&stringly, "application/json", nhl).result, MALFORMED);

    // ESPN scores are strings: a number check that doesn't allow strings can't read them.
    let strict = number(find("/header/competitions/0/competitors", "/team/abbreviation", "\"CIN\"", "/score"), Cmp::Gt, 10, 0, false);
    assert_eq!(run(&strict, "application/json", espn).result, MALFORMED);

    // NOAA reports null when a sensor has no reading: unreadable, not "below freezing".
    let null = noaa.replacen("\"value\": 6.1", "\"value\": null", 1);
    assert_ne!(null, noaa, "fixture has the field");
    let freezing = number(pointer("/properties/temperature/value"), Cmp::Lt, 0, 1, false);
    assert_eq!(run(&freezing, "application/geo+json", &null).result, MALFORMED);
    // A reading with more precision than the rule allows is refused, not rounded.
    let precise = noaa.replacen("\"value\": 6.1", "\"value\": -0.05", 1);
    assert_eq!(run(&freezing, "application/geo+json", &precise).result, MALFORMED);

    // Treasury amounts are decimal strings; four decimals don't fit a 2-decimal rule.
    let debt = number(pointer("/data/0/tot_pub_debt_out_amt"), Cmp::Gte, 4_050_000_000_000_000, 2, true);
    let odd = treasury.replacen("40906043927527.08", "40906043927527.0812", 1);
    assert_eq!(run(&debt, "application/json", &odd).result, MALFORMED);
    // An empty result set (wrong date): unreadable.
    let empty = r#"{"data":[],"meta":{"count":0}}"#;
    assert_eq!(run(&debt, "application/json", empty).result, MALFORMED);

    // An HTML error page in place of JSON (a CDN block page, say): unreadable.
    let page = "<html><body>Access denied</body></html>";
    let winner = equals(find("/dates/0/games", "/gamePk", "822679", "/teams/home/isWinner"), "true");
    assert_eq!(run(&winner, "text/html", page).result, MALFORMED);
    // A truncated response: unreadable.
    assert_eq!(run(&winner, "application/json", &mlb[..mlb.len() / 2]).result, MALFORMED);
    // The same game listed twice (a doubleheader feed bug, say): ambiguous, unreadable.
    let doubled = mlb.replacen("\"gamePk\": 823408", "\"gamePk\": 822679", 1);
    assert_ne!(doubled, mlb, "fixture has a second game");
    assert_eq!(run(&winner, "application/json", &doubled).result, MALFORMED);
    // An error status is a failed fetch whatever the body says.
    assert_eq!(evaluate(&winner, 503, Some("application/json"), mlb.as_bytes()).result, web_result::FETCH_FAILED);
}

/// The same checks against the live endpoints, fetched the way a witness does
/// (plain GET, no cookies, no redirects). Past events must give the same
/// answer as the fixtures; NOAA's latest reading only has to be readable.
#[tokio::test]
#[ignore = "network: run with --ignored"]
async fn live_sources_still_read_the_same() {
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .user_agent("predicant-witness/0.1 (+https://github.com/metavert-io/predicant)")
        .timeout(std::time::Duration::from_secs(20))
        .build()
        .unwrap();
    for c in cases() {
        let resp = client.get(c.url).send().await.unwrap_or_else(|e| panic!("{}: {e}", c.name));
        let status = resp.status().as_u16();
        let ct = resp.headers().get("content-type").and_then(|v| v.to_str().ok()).map(str::to_string);
        let body = resp.bytes().await.unwrap();
        let out = evaluate(&c.check, status, ct.as_deref(), &body);
        if c.url.contains("observations/latest") {
            assert!(out.result == HOLDS || out.result == NOT, "{}: {:?}", c.name, out);
        } else {
            assert_eq!((out.result, out.extracted.as_str()), (c.result, c.extracted), "{}: {}", c.name, out.reason);
        }
    }
}
