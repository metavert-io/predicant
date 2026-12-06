//! Lookups the create page's pickers can't make from a browser.
//!
//! `GET /v1/lookup/metar?ids=EGLL,RJTT`: the latest METAR report of up to ten
//! airports from the Aviation Weather Center (US National Weather Service),
//! for the world-weather picker's "latest reading". aviationweather.gov sends
//! no Access-Control-Allow-Origin header, so a browser can't read it directly.
//! Witnesses fetch the same reports themselves, so this only fills in a
//! preview: nothing here decides a market.
//!
//! Locked to that one host: the URL is built here from a constant base and
//! codes checked against `^[A-Z0-9]{4}$`, over https only, without redirects
//! or proxies, with a timeout and a size cap. Each airport's answer (or its
//! absence) is kept for five minutes, one outside request runs at a time, and
//! at most `UPSTREAM_PER_MIN` go out a minute in all; each client's requests
//! are rate limited with the other outside-facing reads (limits::classify).

use std::collections::{HashMap, VecDeque};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::state::Shared;

/// The only place this module reads from.
pub const METAR_BASE: &str = "https://aviationweather.gov/api/data/metar";
#[cfg(test)]
pub const METAR_HOST: &str = "aviationweather.gov";
/// Codes per request at most.
pub const MAX_IDS: usize = 10;
/// How long an airport's answer is kept.
pub const CACHE_FOR: Duration = Duration::from_secs(300);
/// Outside requests a minute, from every client together.
pub const UPSTREAM_PER_MIN: usize = 30;
const TIMEOUT: Duration = Duration::from_secs(10);
const MAX_BYTES: usize = 1024 * 1024;
const MAX_NAME: usize = 80;
const MAX_RAW: usize = 300;
/// Airports remembered at most (the cache is cleared of old answers past this).
const MAX_CACHED: usize = 5_000;
const USER_AGENT: &str = concat!("predicant-gateway/", env!("CARGO_PKG_VERSION"), " (+https://github.com/metavert-io/predicant)");

/// One airport's latest report, as the picker shows it.
#[derive(Clone, Debug, PartialEq)]
pub struct Report {
    pub icao: String,
    /// The Aviation Weather Center's name ("London/Heathrow Intl, EN, GB").
    pub name: Option<String>,
    /// Degrees Celsius as reported (the template reads this field, `/0/temp`).
    pub temp: Option<f64>,
    /// When it was observed, unix seconds.
    pub observed_ts: Option<i64>,
    /// The raw METAR text.
    pub raw: Option<String>,
}

impl Report {
    fn json(&self) -> Value {
        json!({"icao": self.icao, "name": self.name, "temp_c": self.temp, "observed_ts": self.observed_ts, "raw": self.raw})
    }
}

pub struct Lookup {
    base: String,
    client: reqwest::Client,
    cache: Mutex<HashMap<String, (Instant, Option<Report>)>>,
    /// When the outside requests of the last minute went out.
    sent: Mutex<VecDeque<Instant>>,
    /// One outside request at a time; a caller that waited finds the answer cached.
    fetching: tokio::sync::Mutex<()>,
}

impl Default for Lookup {
    fn default() -> Self {
        let client = reqwest::Client::builder()
            .https_only(true)
            .redirect(reqwest::redirect::Policy::none())
            .no_proxy()
            .user_agent(USER_AGENT)
            .connect_timeout(Duration::from_secs(5))
            .timeout(TIMEOUT)
            .build()
            .expect("an HTTPS client");
        Lookup::new(METAR_BASE.to_string(), client)
    }
}

/// Printable third-party text: no control characters, trimmed, bounded.
fn clean(s: &str, max: usize) -> Option<String> {
    let t: String = s.chars().filter(|c| !c.is_control()).collect::<String>().trim().chars().take(max).collect();
    (!t.is_empty()).then_some(t)
}

/// A four-character ICAO code (upper case A–Z, 0–9).
pub fn icao_ok(s: &str) -> bool {
    predicant_sdk::airports::icao_ok(s)
}

/// The `ids` parameter as distinct upper-case codes, or why it is refused.
pub fn parse_ids(ids: &str) -> Result<Vec<String>, String> {
    let mut out: Vec<String> = vec![];
    for part in ids.split(',') {
        let code = part.trim().to_ascii_uppercase();
        if code.is_empty() {
            continue;
        }
        if !icao_ok(&code) {
            return Err("ids are ICAO airport codes: four letters or digits each, like EGLL".into());
        }
        if !out.contains(&code) {
            out.push(code);
        }
    }
    if out.is_empty() {
        return Err("give ids, like ids=EGLL,RJTT".into());
    }
    if out.len() > MAX_IDS {
        return Err(format!("at most {MAX_IDS} airports per request"));
    }
    Ok(out)
}

/// The Aviation Weather Center's METAR URL for checked codes.
pub fn metar_url(base: &str, codes: &[String]) -> String {
    debug_assert!(codes.iter().all(|c| icao_ok(c)));
    format!("{base}?ids={}&format=json", codes.join(","))
}

/// Reports in the API's answer (a JSON array), by code.
pub fn parse_reports(v: &Value) -> HashMap<String, Report> {
    let mut out = HashMap::new();
    for r in v.as_array().into_iter().flatten() {
        let Some(icao) = r.get("icaoId").and_then(Value::as_str).filter(|c| icao_ok(c)) else { continue };
        let report = Report {
            icao: icao.to_string(),
            name: r.get("name").and_then(Value::as_str).and_then(|s| clean(s, MAX_NAME)),
            temp: r.get("temp").and_then(Value::as_f64),
            observed_ts: r.get("obsTime").and_then(Value::as_i64),
            raw: r.get("rawOb").and_then(Value::as_str).and_then(|s| clean(s, MAX_RAW)),
        };
        // The API lists the newest report first.
        out.entry(icao.to_string()).or_insert(report);
    }
    out
}

pub enum LookupError {
    /// Too many outside requests this minute: try again after this long.
    Busy(Duration),
    Upstream(String),
}

impl Lookup {
    pub fn new(base: String, client: reqwest::Client) -> Lookup {
        Lookup { base, client, cache: Mutex::new(HashMap::new()), sent: Mutex::new(VecDeque::new()), fetching: tokio::sync::Mutex::new(()) }
    }

    /// A lookup reading from a test server (plain http allowed).
    #[cfg(test)]
    pub fn with_base(base: &str) -> Lookup {
        let client = reqwest::Client::builder().redirect(reqwest::redirect::Policy::none()).no_proxy().timeout(TIMEOUT).build().unwrap();
        Lookup::new(base.to_string(), client)
    }

    #[cfg(test)]
    pub fn base(&self) -> &str {
        &self.base
    }

    /// Fresh cached answers, and the codes that need fetching.
    fn cached(&self, codes: &[String], now: Instant) -> (HashMap<String, Option<Report>>, Vec<String>) {
        let cache = self.cache.lock().unwrap_or_else(|e| e.into_inner());
        let mut hit = HashMap::new();
        let mut miss = vec![];
        for c in codes {
            match cache.get(c) {
                Some((at, r)) if now.duration_since(*at) < CACHE_FOR => {
                    hit.insert(c.clone(), r.clone());
                }
                _ => miss.push(c.clone()),
            }
        }
        (hit, miss)
    }

    /// Take one outside request from this minute's allowance.
    fn spend(&self, now: Instant) -> Result<(), Duration> {
        let mut sent = self.sent.lock().unwrap_or_else(|e| e.into_inner());
        while sent.front().is_some_and(|t| now.duration_since(*t) >= Duration::from_secs(60)) {
            sent.pop_front();
        }
        if sent.len() >= UPSTREAM_PER_MIN {
            let oldest = *sent.front().expect("full");
            return Err(Duration::from_secs(60).saturating_sub(now.duration_since(oldest)));
        }
        sent.push_back(now);
        Ok(())
    }

    async fn fetch(&self, codes: &[String]) -> Result<Value, String> {
        let url = metar_url(&self.base, codes);
        let mut resp = self.client.get(&url).header("accept", "application/json").send().await.map_err(|e| format!("request: {}", e.without_url()))?;
        let status = resp.status().as_u16();
        if resp.content_length().is_some_and(|n| n as usize > MAX_BYTES) {
            return Err("answer too large".into());
        }
        let mut body = Vec::new();
        while let Some(chunk) = resp.chunk().await.map_err(|e| format!("body: {}", e.without_url()))? {
            body.extend_from_slice(&chunk);
            if body.len() > MAX_BYTES {
                return Err("answer too large".into());
            }
        }
        // No reports at all: 204, or an empty body.
        if status == 204 || body.iter().all(u8::is_ascii_whitespace) {
            return Ok(json!([]));
        }
        if !(200..300).contains(&status) {
            return Err(format!("HTTP {status}"));
        }
        serde_json::from_slice(&body).map_err(|e| format!("not JSON: {e}"))
    }

    /// Each code's latest report (None: the Aviation Weather Center has none), in the order asked.
    pub async fn metar(&self, codes: &[String]) -> Result<Vec<(String, Option<Report>)>, LookupError> {
        let (mut found, miss) = self.cached(codes, Instant::now());
        if !miss.is_empty() {
            let _one = self.fetching.lock().await;
            // Another request may have fetched them meanwhile.
            let (more, miss) = self.cached(&miss, Instant::now());
            found.extend(more);
            if !miss.is_empty() {
                self.spend(Instant::now()).map_err(LookupError::Busy)?;
                let v = self.fetch(&miss).await.map_err(LookupError::Upstream)?;
                let mut reports = parse_reports(&v);
                let now = Instant::now();
                let mut cache = self.cache.lock().unwrap_or_else(|e| e.into_inner());
                if cache.len() > MAX_CACHED {
                    cache.retain(|_, (at, _)| now.duration_since(*at) < CACHE_FOR);
                }
                for c in miss {
                    let r = reports.remove(&c);
                    cache.insert(c.clone(), (now, r.clone()));
                    found.insert(c, r);
                }
            }
        }
        Ok(codes.iter().map(|c| (c.clone(), found.remove(c).flatten())).collect())
    }
}

#[derive(Deserialize)]
pub struct MetarQuery {
    ids: Option<String>,
}

fn error(status: StatusCode, msg: &str) -> Response {
    (status, Json(json!({"error": msg}))).into_response()
}

/// GET /v1/lookup/metar?ids=EGLL,RJTT
pub async fn metar(State(st): State<Shared>, Query(q): Query<MetarQuery>) -> Response {
    let codes = match parse_ids(q.ids.as_deref().unwrap_or("")) {
        Ok(c) => c,
        Err(e) => return error(StatusCode::BAD_REQUEST, &e),
    };
    match st.lookup.metar(&codes).await {
        Ok(rows) => {
            let reports: Vec<Value> = rows.iter().filter_map(|(_, r)| r.as_ref().map(Report::json)).collect();
            let missing: Vec<&String> = rows.iter().filter(|(_, r)| r.is_none()).map(|(c, _)| c).collect();
            let mut resp = Json(json!({"reports": reports, "missing": missing, "source": METAR_BASE})).into_response();
            resp.headers_mut().insert(axum::http::header::CACHE_CONTROL, axum::http::HeaderValue::from_static("public, max-age=60"));
            resp
        }
        Err(LookupError::Busy(wait)) => crate::limits::refuse(StatusCode::SERVICE_UNAVAILABLE, wait, "the weather lookup is busy; try again shortly"),
        Err(LookupError::Upstream(e)) => {
            tracing::warn!("lookup: metar {}: {e}", codes.join(","));
            error(StatusCode::BAD_GATEWAY, "the Aviation Weather Center didn't answer; try again shortly")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    const EGLL_RJTT: &str = include_str!("../fixtures/lookup/metar-EGLL-RJTT.json");

    /// A stand-in for aviationweather.gov: answers from the fixture and counts requests and the ids asked for.
    async fn fake_awc() -> (String, Arc<AtomicUsize>, Arc<Mutex<Vec<String>>>) {
        use axum::extract::RawQuery;
        let hits = Arc::new(AtomicUsize::new(0));
        let asked = Arc::new(Mutex::new(vec![]));
        let (h, a) = (hits.clone(), asked.clone());
        let app = axum::Router::new().route(
            "/api/data/metar",
            axum::routing::get(move |RawQuery(q): RawQuery| {
                let (h, a) = (h.clone(), a.clone());
                async move {
                    h.fetch_add(1, Ordering::SeqCst);
                    a.lock().unwrap().push(q.unwrap_or_default());
                    ([("content-type", "application/json")], EGLL_RJTT)
                }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/api/data/metar", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        (url, hits, asked)
    }

    #[test]
    fn only_aviationweather_gov_is_read() {
        let l = Lookup::default();
        assert_eq!(l.base(), METAR_BASE);
        let url = metar_url(l.base(), &["EGLL".into(), "RJTT".into()]);
        assert_eq!(url, "https://aviationweather.gov/api/data/metar?ids=EGLL,RJTT&format=json");
        let u = reqwest::Url::parse(&url).unwrap();
        assert_eq!((u.scheme(), u.host_str(), u.port()), ("https", Some(METAR_HOST), None));
        // Every code that gets this far is four letters or digits, so nothing can change the host, path or query.
        for bad in ["EGLL@evil.example", "EG/L", "EGLL&ids=X", "../..", "EGL", "EGLLL", "EG L", "ÉGLL", "EG%2F", "EGLL#"] {
            assert!(parse_ids(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn ids_are_checked_and_limited() {
        assert_eq!(parse_ids("egll, RJTT,EGLL,").unwrap(), vec!["EGLL".to_string(), "RJTT".to_string()]);
        assert!(parse_ids("").is_err());
        assert!(parse_ids(" , ").is_err());
        let ten: Vec<String> = (0..10).map(|i| format!("AAA{i}")).collect();
        assert_eq!(parse_ids(&ten.join(",")).unwrap().len(), 10);
        let eleven: Vec<String> = (0..11).map(|i| format!("AA{i:02}")).collect();
        assert!(parse_ids(&eleven.join(",")).unwrap_err().contains("at most 10"));
    }

    #[test]
    fn reports_are_read_from_the_apis_array() {
        let v: Value = serde_json::from_str(EGLL_RJTT).unwrap();
        let r = parse_reports(&v);
        let egll = &r["EGLL"];
        assert_eq!((egll.temp, egll.observed_ts, egll.name.as_deref()), (Some(9.0), Some(1_796_568_600), Some("London/Heathrow Intl, EN, GB")));
        assert!(egll.raw.as_deref().unwrap().starts_with("METAR EGLL"));
        assert_eq!(r["RJTT"].temp, Some(15.0));
        // Anything that isn't a report with a code is skipped.
        assert!(parse_reports(&json!([{"icaoId": "bad code"}, 3, {"temp": 4}])).is_empty());
        assert!(parse_reports(&json!({"error": "x"})).is_empty());
    }

    #[tokio::test]
    async fn answers_are_kept_five_minutes_and_missing_airports_too() {
        let (base, hits, asked) = fake_awc().await;
        let l = Lookup::with_base(&base);
        let codes = parse_ids("EGLL,RJTT,ZZZZ").unwrap();
        let rows = l.metar(&codes).await.ok().unwrap();
        assert_eq!(rows.iter().map(|(c, r)| (c.as_str(), r.as_ref().and_then(|r| r.temp))).collect::<Vec<_>>(), vec![("EGLL", Some(9.0)), ("RJTT", Some(15.0)), ("ZZZZ", None)]);
        assert_eq!(hits.load(Ordering::SeqCst), 1);
        assert_eq!(asked.lock().unwrap()[0], "ids=EGLL,RJTT,ZZZZ&format=json");
        // Again, in another order and with an airport not in the fixture: only the new one goes out.
        let rows = l.metar(&parse_ids("RJTT,ZZZZ,EGLL").unwrap()).await.ok().unwrap();
        assert_eq!(rows[0].1.as_ref().unwrap().icao, "RJTT");
        assert_eq!(hits.load(Ordering::SeqCst), 1, "all three were cached, ZZZZ as missing");
        l.metar(&parse_ids("EGLL,LFPG").unwrap()).await.ok().unwrap();
        assert_eq!((hits.load(Ordering::SeqCst), asked.lock().unwrap()[1].as_str()), (2, "ids=LFPG&format=json"));
        // Five minutes later the answers are old and fetched again.
        {
            let mut c = l.cache.lock().unwrap();
            for (at, _) in c.values_mut() {
                *at -= CACHE_FOR;
            }
        }
        l.metar(&parse_ids("EGLL").unwrap()).await.ok().unwrap();
        assert_eq!(hits.load(Ordering::SeqCst), 3);
    }

    #[tokio::test]
    async fn outside_requests_are_capped_per_minute_and_failures_not_kept() {
        let (base, hits, _) = fake_awc().await;
        let l = Lookup::with_base(&base);
        for i in 0..UPSTREAM_PER_MIN {
            l.metar(&[format!("A{i:03}")]).await.ok().unwrap();
        }
        assert!(matches!(l.metar(&["B000".to_string()]).await, Err(LookupError::Busy(w)) if w > Duration::ZERO && w <= Duration::from_secs(60)));
        assert_eq!(hits.load(Ordering::SeqCst), UPSTREAM_PER_MIN);
        // Cached answers are still served meanwhile.
        assert!(l.metar(&["A000".to_string()]).await.is_ok());

        // Nothing listening: an error, and nothing cached.
        let down = Lookup::with_base("http://127.0.0.1:9/api/data/metar");
        assert!(matches!(down.metar(&["EGLL".to_string()]).await, Err(LookupError::Upstream(_))));
        assert!(down.cache.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn the_endpoint_validates_and_answers_in_its_shape() {
        use axum::body::Body;
        use axum::http::Request;
        use tower::ServiceExt;
        let (base, hits, _) = fake_awc().await;
        let st = crate::state::AppState::for_tests_with(|s| s.lookup = Lookup::with_base(&base));
        let app = axum::Router::new().route("/v1/lookup/metar", axum::routing::get(metar)).with_state(st);
        let get = |uri: &str| Request::get(uri).body(Body::empty()).unwrap();
        let r = app.clone().oneshot(get("/v1/lookup/metar?ids=EGLL,../x")).await.unwrap();
        assert_eq!(r.status(), StatusCode::BAD_REQUEST);
        let r = app.clone().oneshot(get("/v1/lookup/metar")).await.unwrap();
        assert_eq!(r.status(), StatusCode::BAD_REQUEST);
        assert_eq!(hits.load(Ordering::SeqCst), 0, "refused before any outside request");
        let r = app.clone().oneshot(get("/v1/lookup/metar?ids=egll,ZZZZ")).await.unwrap();
        assert_eq!(r.status(), StatusCode::OK);
        let body: Value = serde_json::from_slice(&axum::body::to_bytes(r.into_body(), 1 << 20).await.unwrap()).unwrap();
        assert_eq!(body["reports"][0]["icao"], "EGLL");
        assert_eq!(body["reports"][0]["temp_c"], 9.0);
        assert_eq!(body["reports"][0]["observed_ts"], 1_796_568_600);
        assert_eq!(body["missing"], json!(["ZZZZ"]));
        assert_eq!(body["source"], METAR_BASE);
    }
}
