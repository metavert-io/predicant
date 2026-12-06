//! Asking witnesses for signed readings, and assembling them into evidence a
//! market will accept. Everything a witness returns is checked locally (the
//! signature must recover to the witness's registered address over exactly
//! the market's URL and check) before it is used.

use std::collections::HashMap;
use std::time::Duration;

use anchor_lang::prelude::Pubkey;
use serde_json::{json, Value};

use crate::rpc::{Rpc, RpcError};
use crate::{pda, view, web_result, witness, Market, Rule, Sighting, WebStatement};

/// One witness's signed reading.
#[derive(Clone, Debug)]
pub struct Attestation {
    pub address: [u8; 20],
    pub result: u8,
    pub reason: String,
    pub sighting: Sighting,
}

#[derive(Debug)]
pub enum AttestError {
    Http(String),
    Bad(String),
    Rpc(RpcError),
}

impl std::fmt::Display for AttestError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            AttestError::Http(m) | AttestError::Bad(m) => f.write_str(m),
            AttestError::Rpc(e) => write!(f, "{e}"),
        }
    }
}

impl From<RpcError> for AttestError {
    fn from(e: RpcError) -> Self {
        AttestError::Rpc(e)
    }
}

/// The most a witness's answer may be. A signed statement is well under 2 KB.
pub const MAX_ANSWER_BYTES: usize = 64 * 1024;
/// The most of a witness's error text kept in an error message or log line.
pub const MAX_ERROR_CHARS: usize = 200;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
/// Long enough for a witness's own fetch (15 s) and its retry by another route.
const ASK_TIMEOUT: Duration = Duration::from_secs(45);

/// How a witness is reached.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Route {
    /// The endpoint registered on chain, which anyone can choose: https on
    /// port 443 to a host name whose addresses are all public, connecting to
    /// the address that was checked.
    Registered,
    /// An address the operator gave (`--witness-url`, say a witness on the
    /// same machine): http is allowed and the address isn't checked.
    Operator,
}

/// Parse operator overrides (`0xADDRESS=URL` each; blanks skipped) into the
/// map [`gather`] takes: witness address (lower-case hex) to base URL.
pub fn parse_overrides<'a>(items: impl IntoIterator<Item = &'a str>) -> Result<HashMap<String, String>, String> {
    let mut out = HashMap::new();
    for item in items.into_iter().map(str::trim).filter(|s| !s.is_empty()) {
        let (addr, url) = item.split_once('=').ok_or_else(|| format!("{item}: expected 0xADDRESS=URL"))?;
        let addr = witness::parse_address(addr.trim())?;
        out.insert(witness::address_hex(&addr), url.trim().to_string());
    }
    Ok(out)
}

/// Ask the witness at `endpoint` (its registered base URL) to fetch `url` and apply `check`.
pub async fn ask(endpoint: &str, url: &str, check: &crate::WebCheck) -> Result<Attestation, AttestError> {
    ask_via(Route::Registered, endpoint, url, check).await
}

/// Ask a witness by the given route. Either way: no redirects, no proxies,
/// at most [`MAX_ANSWER_BYTES`] read, and connect and total timeouts.
pub async fn ask_via(route: Route, endpoint: &str, url: &str, check: &crate::WebCheck) -> Result<Attestation, AttestError> {
    let name = crate::net::clip(endpoint, 120);
    let target = format!("{}/attest", endpoint.trim_end_matches('/'));
    let (status, body) = post_capped(route, &target, &json!({"url": url, "check": view::check_json(check)}))
        .await
        .map_err(|e| AttestError::Http(format!("{name}: {e}")))?;
    if !(200..300).contains(&status) {
        // Whatever a stranger's server says goes into logs and API answers: keep it short.
        let text = serde_json::from_slice::<Value>(&body)
            .ok()
            .and_then(|v| v["error"].as_str().map(str::to_string))
            .unwrap_or_else(|| String::from_utf8_lossy(&body).into_owned());
        let text = if text.trim().is_empty() { "refused".to_string() } else { crate::net::clip(text.trim(), MAX_ERROR_CHARS) };
        return Err(AttestError::Bad(format!("{name}: HTTP {status}: {text}")));
    }
    let v: Value = serde_json::from_slice(&body).map_err(|e| AttestError::Http(format!("{name}: not JSON: {e}")))?;
    let endpoint = name.as_str();
    let s = &v["statement"];
    let hex32 = |x: &Value| -> Option<[u8; 32]> { hex::decode(x.as_str()?).ok()?.try_into().ok() };
    let sig: [u8; 65] = v["signature"]
        .as_str()
        .and_then(|x| hex::decode(x.trim_start_matches("0x")).ok())
        .and_then(|b| b.try_into().ok())
        .ok_or_else(|| AttestError::Bad(format!("{endpoint}: bad signature")))?;
    let bad = |m: &str| AttestError::Bad(format!("{endpoint}: {m}"));
    let statement = WebStatement {
        version: s["version"].as_u64().and_then(|v| u8::try_from(v).ok()).ok_or_else(|| bad("no statement version"))?,
        url: url.to_string(),
        check: check.clone(),
        fetched_at: s["fetched_at"].as_i64().ok_or_else(|| bad("no fetched_at"))?,
        http_status: s["http_status"].as_u64().and_then(|v| u16::try_from(v).ok()).ok_or_else(|| bad("no http_status"))?,
        content_sha256: hex32(&s["content_sha256"]).ok_or_else(|| bad("no content hash"))?,
        extracted: s["extracted"].as_str().ok_or_else(|| bad("no extracted value"))?.to_string(),
        result: s["result"].as_u64().and_then(|v| u8::try_from(v).ok()).ok_or_else(|| bad("no result"))?,
    };
    sane(&statement).map_err(|m| bad(&m))?;
    // Trust nothing the witness says about itself: recover who signed it.
    let address = witness::recover(&witness::statement_digest(&statement), &sig)
        .ok_or_else(|| AttestError::Bad(format!("{endpoint}: signature doesn't verify")))?;
    Ok(Attestation {
        address,
        result: statement.result,
        reason: crate::net::clip(v["reason"].as_str().unwrap_or_default(), MAX_ERROR_CHARS),
        sighting: Sighting {
            fetched_at: statement.fetched_at,
            http_status: statement.http_status,
            content_sha256: statement.content_sha256,
            extracted: statement.extracted,
            signature: sig,
        },
    })
}

/// POST `body` to `target` and read at most [`MAX_ANSWER_BYTES`] of the answer.
async fn post_capped(route: Route, target: &str, body: &Value) -> Result<(u16, Vec<u8>), String> {
    let mut builder = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .no_proxy()
        .connect_timeout(CONNECT_TIMEOUT)
        .timeout(ASK_TIMEOUT)
        .user_agent(concat!("predicant-sdk/", env!("CARGO_PKG_VERSION")));
    let url = match route {
        Route::Registered => {
            let (u, host) = crate::net::check_public_url(target).map_err(|e| e.to_string())?;
            let addrs = crate::net::resolve_public(&host, CONNECT_TIMEOUT).await.map_err(|e| e.to_string())?;
            builder = builder.https_only(true).resolve(&host, addrs[0]);
            u
        }
        Route::Operator => {
            let u = reqwest::Url::parse(target).map_err(|e| format!("bad URL: {e}"))?;
            if !matches!(u.scheme(), "http" | "https") {
                return Err("only http and https".into());
            }
            u
        }
    };
    let client = builder.build().map_err(|e| format!("client: {e}"))?;
    let mut resp = client.post(url).json(body).send().await.map_err(|e| format!("request: {e}"))?;
    let status = resp.status();
    if status.is_redirection() {
        return Err(format!("answered with a redirect (HTTP {}); a witness must answer itself", status.as_u16()));
    }
    if resp.content_length().is_some_and(|n| n > MAX_ANSWER_BYTES as u64) {
        return Err(format!("answer larger than {MAX_ANSWER_BYTES} bytes"));
    }
    let mut buf = Vec::new();
    while let Some(chunk) = resp.chunk().await.map_err(|e| format!("answer: {e}"))? {
        if buf.len() + chunk.len() > MAX_ANSWER_BYTES {
            return Err(format!("answer larger than {MAX_ANSWER_BYTES} bytes"));
        }
        buf.extend_from_slice(&chunk);
    }
    Ok((status.as_u16(), buf))
}

/// The statement version this client understands.
pub const STATEMENT_VERSION: u8 = 2;

/// Refuse a statement the program would reject anyway, before it is used:
/// the wrong version, an extracted value over the on-chain limit, an unknown
/// result, or a readable result (HOLDS / DOES_NOT_HOLD) without a 2xx status.
pub fn sane(s: &WebStatement) -> Result<(), String> {
    if s.version != STATEMENT_VERSION {
        return Err(format!("statement version {} (expected {STATEMENT_VERSION})", s.version));
    }
    if s.extracted.len() > crate::check::MAX_EXTRACTED_BYTES {
        return Err(format!("extracted value is {} bytes (at most {})", s.extracted.len(), crate::check::MAX_EXTRACTED_BYTES));
    }
    match s.result {
        web_result::HOLDS | web_result::DOES_NOT_HOLD if !(200..300).contains(&s.http_status) => {
            Err(format!("a readable result with HTTP status {}", s.http_status))
        }
        web_result::HOLDS | web_result::DOES_NOT_HOLD | web_result::MALFORMED | web_result::FETCH_FAILED => Ok(()),
        r => Err(format!("unknown result {r}")),
    }
}

/// Readings gathered from a market's witnesses.
#[derive(Debug, Default)]
pub struct Gathered {
    pub attestations: Vec<Attestation>,
    /// Witnesses that couldn't be asked or didn't answer, with why.
    pub errors: Vec<(String, String)>,
}

impl Gathered {
    /// Every reading that says `result`, as (sightings, signers) in matching
    /// order. For a transaction use [`Gathered::saying_within`], which keeps
    /// it under Solana's size limit.
    pub fn saying(&self, result: u8) -> (Vec<Sighting>, Vec<[u8; 20]>) {
        split(self.distinct().filter(|a| a.result == result))
    }

    /// At most `max` readings that say `result` and were fetched within
    /// `window` (inclusive unix seconds), one per witness, in the order they
    /// were gathered, as (sightings, signers). Pass the quorum the market
    /// needs as `max` so the transaction stays under 1,232 bytes.
    pub fn saying_within(&self, result: u8, window: (i64, i64), max: usize) -> (Vec<Sighting>, Vec<[u8; 20]>) {
        let (lo, hi) = window;
        split(
            self.distinct()
                .filter(|a| a.result == result && (lo..=hi).contains(&a.sighting.fetched_at))
                .take(max),
        )
    }

    /// Every verified reading, whatever its result, one per witness (each was
    /// checked to recover to the witness asked).
    pub fn all_signed(&self) -> Vec<&Attestation> {
        self.distinct().collect()
    }

    /// The attestations with each witness's first one only.
    fn distinct(&self) -> impl Iterator<Item = &Attestation> {
        let mut seen = std::collections::HashSet::new();
        self.attestations.iter().filter(move |a| seen.insert(a.address))
    }
}

fn split<'a>(picked: impl Iterator<Item = &'a Attestation>) -> (Vec<Sighting>, Vec<[u8; 20]>) {
    picked.map(|a| (a.sighting.clone(), a.address)).unzip()
}

/// Ask every witness listed on `m` (at its registered endpoint, unless
/// `overrides` maps its 0x address to another base URL) to read listed source
/// `source`.
pub async fn gather(
    rpc: &Rpc,
    m: &Market,
    source: u8,
    overrides: &HashMap<String, String>,
) -> Result<Gathered, AttestError> {
    let Rule::WebProof { sources, witnesses, .. } = &m.rule else {
        return Err(AttestError::Bad("not a web-proof market".into()));
    };
    let src = sources.get(source as usize).ok_or_else(|| AttestError::Bad(format!("the market has no source {source}")))?;
    gather_from(rpc, witnesses, &src.url, &src.check, overrides, None).await
}

/// Every listed source's readings, indexed like the rule's `sources`.
pub async fn gather_all(
    rpc: &Rpc,
    m: &Market,
    overrides: &HashMap<String, String>,
) -> Result<Vec<Gathered>, AttestError> {
    gather_all_known(rpc, m, overrides, None).await
}

/// [`gather_all`], with the witnesses' registry accounts taken from `known`
/// (a scan of every program account) instead of read from the chain.
pub async fn gather_all_known(
    rpc: &Rpc,
    m: &Market,
    overrides: &HashMap<String, String>,
    known: Option<&HashMap<Pubkey, crate::rpc::AccountData>>,
) -> Result<Vec<Gathered>, AttestError> {
    let Rule::WebProof { sources, witnesses, .. } = &m.rule else {
        return Err(AttestError::Bad("not a web-proof market".into()));
    };
    let mut out = Vec::with_capacity(sources.len());
    for src in sources {
        out.push(gather_from(rpc, witnesses, &src.url, &src.check, overrides, known).await?);
    }
    Ok(out)
}

/// Which reading a price market needs before it opens.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PriceCheck {
    /// The token's 24-hour volume meets the protocol minimum.
    Volume,
    /// The token's price (compared with Pyth by the program).
    Price,
}

/// Ask a price market's witnesses for the reading the program fixes for it.
pub async fn gather_price(
    rpc: &Rpc,
    m: &Market,
    which: PriceCheck,
    source: u8,
    overrides: &HashMap<String, String>,
) -> Result<Gathered, AttestError> {
    use predicant::instructions::price as p;
    let Rule::PythPrice { mint, witnesses, .. } = &m.rule else {
        return Err(AttestError::Bad("not a price market".into()));
    };
    let check = match which {
        PriceCheck::Volume => p::volume_check(mint, source),
        PriceCheck::Price => p::price_check(mint, source),
    };
    gather_from(rpc, witnesses, &p::market_data_url(mint, source), &check, overrides, None).await
}

async fn gather_from(
    rpc: &Rpc,
    witnesses: &[[u8; 20]],
    url: &str,
    check: &crate::WebCheck,
    overrides: &HashMap<String, String>,
    known: Option<&HashMap<Pubkey, crate::rpc::AccountData>>,
) -> Result<Gathered, AttestError> {
    let keys: Vec<Pubkey> = witnesses.iter().map(pda::witness).collect();
    let accounts = match known {
        Some(k) => keys.iter().map(|key| k.get(key).cloned()).collect(),
        None => rpc.multiple_accounts(&keys).await?,
    };
    let mut asks = Vec::new();
    let mut out = Gathered::default();
    for (addr, acct) in witnesses.iter().zip(accounts) {
        let hex = witness::address_hex(addr);
        // An operator's override is trusted config; a registered endpoint is a stranger's.
        let (route, endpoint) = match overrides.get(&hex) {
            Some(e) => (Route::Operator, e.clone()),
            None => match acct.and_then(|a| crate::decode_witness(&a.data)) {
                Some(w) if w.can_attest() => (Route::Registered, w.endpoint),
                Some(_) => {
                    out.errors.push((hex, "slashed or withdrawn".into()));
                    continue;
                }
                None => {
                    out.errors.push((hex, "not registered".into()));
                    continue;
                }
            },
        };
        asks.push(async move { (hex, *addr, ask_via(route, &endpoint, url, check).await) });
    }
    for (hex, addr, r) in futures::future::join_all(asks).await {
        match r {
            Ok(a) if a.address == addr => out.attestations.push(a),
            Ok(a) => out.errors.push((hex, format!("answered as a different witness {}", witness::address_hex(&a.address)))),
            Err(e) => out.errors.push((hex, e.to_string())),
        }
    }
    Ok(out)
}

/// Which claim `g` supports right now, if any: enough witnesses agree on a
/// readable result, and the market's mode accepts that claim at `now`.
/// Evidence the program will accept right now: the claim (HOLDS for YES,
/// DOES_NOT_HOLD for NO) and exactly the n − f readings to post (fetched in
/// the window the program allows, one per witness). Fewer readings keep the
/// transaction under Solana's size limit. None if neither side qualifies, or
/// if both do (the witnesses disagree).
///
/// In a before-deadline market, readings fetched while orders could still be
/// placed must reach the chain within `LIVE_POST_SECS` of their fetch
/// (`observe_web`): only those at most `LIVE_POST_SECS - LIVE_POST_MARGIN_SECS`
/// old are picked, leaving the margin for the transaction to land. (A later
/// source's readings are judged against `trading_end`, which is stricter than
/// the program when the first post stopped trading early: fresh readings
/// always pass.)
pub fn evidence(m: &Market, source: u8, g: &Gathered, now: i64) -> Option<(u8, Vec<Sighting>, Vec<[u8; 20]>)> {
    use predicant::instructions::web as w;
    let rule = w::web_rule(m).ok()?.with_source(source).ok()?;
    let k = rule.threshold as usize;
    let pick = |claim: u8| {
        let (mut lo, hi) = w::evidence_window(&rule, claim, m.created_ts, m.close_ts, now).ok()?;
        if rule.mode == crate::WebMode::BeforeDeadline {
            lo = lo.max(m.trading_end().min(now - w::LIVE_POST_SECS + LIVE_POST_MARGIN_SECS));
        }
        let (s, w) = g.saying_within(claim, (lo, hi), k);
        (w.len() >= k).then_some((claim, s, w))
    };
    match (pick(web_result::HOLDS), pick(web_result::DOES_NOT_HOLD)) {
        (Some(e), None) | (None, Some(e)) => Some(e),
        _ => None,
    }
}

/// Seconds of `LIVE_POST_SECS` kept for a live post to land (see `evidence`).
pub const LIVE_POST_MARGIN_SECS: i64 = 10;

/// Which claim the readings support right now, if any.
pub fn claimable(m: &Market, source: u8, g: &Gathered, now: i64) -> Option<u8> {
    evidence(m, source, g, now).map(|(c, _, _)| c)
}

/// A challenge the program will accept against `rec` from listed source
/// `source`: f + 1 readings of the opposite result inside the window the
/// market's question allows (`challenge_window`). None if there is none, or
/// the claim can't be challenged (a before-deadline YES). A before-deadline NO
/// is challenged with readings fetched before close, so pass readings kept
/// from then.
pub fn challenge(m: &Market, rec: &crate::WebProofRecord, source: u8, g: &Gathered) -> Option<(Vec<Sighting>, Vec<[u8; 20]>)> {
    use predicant::instructions::web as w;
    let rule = w::web_rule(m).ok()?.with_source(source).ok()?;
    let need = w::challenge_threshold(rule.witnesses.len(), rule.threshold);
    let (first, last) = rec.fetched_span()?;
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0);
    let window = w::challenge_window(&rule, rec.claim, first, last, rec.completed_ts, m.created_ts, m.close_ts, now)?;
    let opposite = if rec.claim == web_result::HOLDS { web_result::DOES_NOT_HOLD } else { web_result::HOLDS };
    let (s, a) = g.saying_within(opposite, window, need);
    (a.len() >= need).then_some((s, a))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn att(addr: u8, result: u8, fetched_at: i64) -> Attestation {
        Attestation {
            address: [addr; 20],
            result,
            reason: String::new(),
            sighting: Sighting { fetched_at, http_status: 200, content_sha256: [0; 32], extracted: String::new(), signature: [addr; 65] },
        }
    }

    #[test]
    fn saying_within_keeps_timely_readings_up_to_max() {
        let g = Gathered {
            attestations: vec![
                att(1, web_result::HOLDS, 100),
                att(2, web_result::HOLDS, 50), // too early
                att(3, web_result::DOES_NOT_HOLD, 120),
                att(4, web_result::HOLDS, 200),
                att(1, web_result::HOLDS, 150), // same witness again
                att(5, web_result::HOLDS, 201), // too late
                att(6, web_result::HOLDS, 150),
            ],
            errors: vec![],
        };
        let (s, w) = g.saying_within(web_result::HOLDS, (100, 200), 10);
        assert_eq!(w, vec![[1; 20], [4; 20], [6; 20]]);
        assert_eq!(s.iter().map(|x| x.fetched_at).collect::<Vec<_>>(), vec![100, 200, 150]);
        let (s, w) = g.saying_within(web_result::HOLDS, (100, 200), 2);
        assert_eq!((s.len(), w), (2, vec![[1; 20], [4; 20]]));
        assert_eq!(g.saying_within(web_result::DOES_NOT_HOLD, (0, 119), 5).1.len(), 0);
        assert_eq!(g.saying(web_result::HOLDS).1.len(), 5, "one per witness");
        let all = g.all_signed();
        assert_eq!(all.len(), 6);
        assert!(all.iter().any(|a| a.result == web_result::DOES_NOT_HOLD));
    }

    fn statement(version: u8, http_status: u16, extracted: &str, result: u8) -> WebStatement {
        WebStatement {
            version,
            url: "https://example.org/x".into(),
            check: crate::WebCheck::TextContains { text: "a".into(), marker: "a".into(), visible: false, case_insensitive: false },
            fetched_at: 1,
            http_status,
            content_sha256: [0; 32],
            extracted: extracted.into(),
            result,
        }
    }

    // A plain HTTP server on 127.0.0.1 that records each request's path and
    // answers it with `answer(path)`; `written` counts the bytes it sent.
    struct Local {
        base: String,
        paths: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
        written: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    }

    enum Answer {
        /// Send these bytes and close.
        Whole(Vec<u8>),
        /// Send these headers, then up to 10 MB of body until the client hangs up.
        Endless(String),
    }

    const TEN_MB: usize = 10 * 1024 * 1024;

    async fn local(answer: fn(&str) -> Answer) -> Local {
        use std::sync::atomic::Ordering;
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let paths = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let written = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let (p, w) = (paths.clone(), written.clone());
        tokio::spawn(async move {
            loop {
                let Ok((mut sock, _)) = listener.accept().await else { return };
                let (p, w) = (p.clone(), w.clone());
                tokio::spawn(async move {
                    // Read the request head and its body.
                    let mut req = Vec::new();
                    let mut buf = [0u8; 4096];
                    let head_end = loop {
                        let n = sock.read(&mut buf).await.unwrap_or(0);
                        if n == 0 {
                            return;
                        }
                        req.extend_from_slice(&buf[..n]);
                        if let Some(i) = req.windows(4).position(|x| x == b"\r\n\r\n") {
                            break i + 4;
                        }
                    };
                    let head = String::from_utf8_lossy(&req[..head_end]).to_string();
                    let len = head
                        .lines()
                        .find_map(|l| l.to_ascii_lowercase().strip_prefix("content-length:").map(|v| v.trim().parse::<usize>().unwrap_or(0)))
                        .unwrap_or(0);
                    while req.len() < head_end + len {
                        let n = sock.read(&mut buf).await.unwrap_or(0);
                        if n == 0 {
                            break;
                        }
                        req.extend_from_slice(&buf[..n]);
                    }
                    let path = head.split_whitespace().nth(1).unwrap_or("").to_string();
                    p.lock().unwrap().push(path.clone());
                    match answer(&path) {
                        Answer::Whole(bytes) => {
                            if sock.write_all(&bytes).await.is_ok() {
                                w.fetch_add(bytes.len(), Ordering::SeqCst);
                            }
                        }
                        Answer::Endless(headers) => {
                            if sock.write_all(headers.as_bytes()).await.is_err() {
                                return;
                            }
                            let chunk = vec![b' '; 16 * 1024];
                            while w.load(Ordering::SeqCst) < TEN_MB {
                                if sock.write_all(&chunk).await.is_err() {
                                    return;
                                }
                                w.fetch_add(chunk.len(), Ordering::SeqCst);
                            }
                        }
                    }
                    let _ = sock.shutdown().await;
                });
            }
        });
        Local { base, paths, written }
    }

    fn http(status: &str, extra: &str, body: &str) -> Vec<u8> {
        format!("HTTP/1.1 {status}\r\n{extra}content-length: {}\r\nconnection: close\r\n\r\n{body}", body.len()).into_bytes()
    }

    fn a_check() -> crate::WebCheck {
        crate::WebCheck::TextContains { text: "a".into(), marker: "a".into(), visible: false, case_insensitive: false }
    }

    #[tokio::test]
    async fn witness_redirects_are_not_followed() {
        let srv = local(|path| {
            if path.starts_with("/elsewhere") {
                Answer::Whole(http("200 OK", "content-type: application/json\r\n", "{}"))
            } else {
                Answer::Whole(http("307 Temporary Redirect", "location: /elsewhere/attest\r\n", ""))
            }
        })
        .await;
        let e = ask_via(Route::Operator, &srv.base, "https://example.org/x", &a_check()).await.unwrap_err().to_string();
        assert!(e.contains("redirect"), "{e}");
        assert_eq!(*srv.paths.lock().unwrap(), vec!["/attest".to_string()], "the redirect target is never requested");
    }

    #[tokio::test]
    async fn witness_answers_over_the_cap_are_refused_without_reading_them() {
        // A declared length over the cap is refused before the body is read.
        let declared = local(|_| Answer::Endless(format!("HTTP/1.1 200 OK\r\ncontent-length: {TEN_MB}\r\n\r\n"))).await;
        let e = ask_via(Route::Operator, &declared.base, "https://example.org/x", &a_check()).await.unwrap_err().to_string();
        assert!(e.contains("larger than"), "{e}");
        // No declared length: reading stops at the cap and the connection is dropped.
        let streamed = local(|_| Answer::Endless("HTTP/1.1 200 OK\r\nconnection: close\r\n\r\n".into())).await;
        let e = ask_via(Route::Operator, &streamed.base, "https://example.org/x", &a_check()).await.unwrap_err().to_string();
        assert!(e.contains("larger than"), "{e}");
        tokio::time::sleep(Duration::from_millis(300)).await;
        for srv in [&declared, &streamed] {
            let sent = srv.written.load(std::sync::atomic::Ordering::SeqCst);
            assert!(sent < TEN_MB, "the server could only send {sent} bytes before the client hung up");
        }
    }

    #[tokio::test]
    async fn witness_error_text_is_clipped() {
        let srv = local(|_| {
            let body = json!({"error": format!("line one\nline two {}", "x".repeat(50_000))}).to_string();
            Answer::Whole(http("500 Internal Server Error", "content-type: application/json\r\n", &body))
        })
        .await;
        let e = ask_via(Route::Operator, &srv.base, "https://example.org/x", &a_check()).await.unwrap_err().to_string();
        assert!(e.contains("HTTP 500: line one line two"), "{e}");
        assert!(e.chars().count() < 400, "{} characters", e.chars().count());
        let plain = local(|_| Answer::Whole(http("502 Bad Gateway", "", &"<html>".repeat(5_000)))).await;
        let e = ask_via(Route::Operator, &plain.base, "https://example.org/x", &a_check()).await.unwrap_err().to_string();
        assert!(e.chars().count() < 400, "{} characters", e.chars().count());
    }

    #[tokio::test]
    async fn registered_endpoints_never_reach_private_addresses() {
        // A server that would answer, on loopback: the registered route never connects to it.
        let srv = local(|_| Answer::Whole(http("200 OK", "", "{}"))).await;
        let port = srv.base.rsplit(':').next().unwrap().to_string();
        for endpoint in [srv.base.clone(), format!("https://127.0.0.1:{port}"), "https://localhost".into(), format!("https://localhost:{port}")] {
            let e = ask(&endpoint, "https://example.org/x", &a_check()).await.unwrap_err().to_string();
            assert!(e.contains("only https") || e.contains("host name") || e.contains("public") || e.contains("port 443"), "{endpoint}: {e}");
        }
        assert!(srv.paths.lock().unwrap().is_empty(), "nothing was sent to the private address");
    }

    #[test]
    fn operator_overrides_parse_from_a_list() {
        let a = "0x".to_string() + &"ab".repeat(20);
        let m = parse_overrides([format!("{a}=http://127.0.0.1:8790/w/1").as_str(), " ", ""]).unwrap();
        assert_eq!(m.get(&a).map(String::as_str), Some("http://127.0.0.1:8790/w/1"));
        assert!(parse_overrides(["http://127.0.0.1:8790/w/1"]).is_err(), "no address");
        assert!(parse_overrides(["0x12=http://x"]).is_err(), "short address");
    }

    #[test]
    fn sane_refuses_what_the_program_would() {
        assert!(sane(&statement(2, 200, "a", web_result::HOLDS)).is_ok());
        assert!(sane(&statement(2, 204, "", web_result::DOES_NOT_HOLD)).is_ok());
        assert!(sane(&statement(2, 503, "", web_result::FETCH_FAILED)).is_ok());
        assert!(sane(&statement(2, 0, "", web_result::FETCH_FAILED)).is_ok());
        assert!(sane(&statement(2, 200, "", web_result::MALFORMED)).is_ok());
        assert!(sane(&statement(1, 200, "a", web_result::HOLDS)).is_err(), "old version");
        assert!(sane(&statement(3, 200, "a", web_result::HOLDS)).is_err(), "unknown version");
        assert!(sane(&statement(2, 404, "a", web_result::HOLDS)).is_err(), "HOLDS needs 2xx");
        assert!(sane(&statement(2, 301, "", web_result::DOES_NOT_HOLD)).is_err(), "DOES_NOT_HOLD needs 2xx");
        assert!(sane(&statement(2, 200, &"x".repeat(64), web_result::HOLDS)).is_ok());
        assert!(sane(&statement(2, 200, &"x".repeat(65), web_result::HOLDS)).is_err(), "over 64 bytes");
        assert!(sane(&statement(2, 200, "", 9)).is_err(), "unknown result");
    }
}
