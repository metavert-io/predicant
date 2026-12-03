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

/// Ask the witness at `endpoint` (its base URL) to fetch `url` and apply `check`.
pub async fn ask(
    http: &reqwest::Client,
    endpoint: &str,
    url: &str,
    check: &crate::WebCheck,
) -> Result<Attestation, AttestError> {
    let resp = http
        .post(format!("{}/attest", endpoint.trim_end_matches('/')))
        .json(&json!({"url": url, "check": view::check_json(check)}))
        .timeout(Duration::from_secs(45))
        .send()
        .await
        .map_err(|e| AttestError::Http(format!("{endpoint}: {e}")))?;
    let status = resp.status();
    let v: Value = resp.json().await.map_err(|e| AttestError::Http(format!("{endpoint}: {e}")))?;
    if !status.is_success() {
        return Err(AttestError::Bad(format!("{endpoint}: {}", v["error"].as_str().unwrap_or("refused"))));
    }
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
        reason: v["reason"].as_str().unwrap_or_default().to_string(),
        sighting: Sighting {
            fetched_at: statement.fetched_at,
            http_status: statement.http_status,
            content_sha256: statement.content_sha256,
            extracted: statement.extracted,
            signature: sig,
        },
    })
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
    http: &reqwest::Client,
    m: &Market,
    source: u8,
    overrides: &HashMap<String, String>,
) -> Result<Gathered, AttestError> {
    let Rule::WebProof { sources, witnesses, .. } = &m.rule else {
        return Err(AttestError::Bad("not a web-proof market".into()));
    };
    let src = sources.get(source as usize).ok_or_else(|| AttestError::Bad(format!("the market has no source {source}")))?;
    gather_from(rpc, http, witnesses, &src.url, &src.check, overrides).await
}

/// Every listed source's readings, indexed like the rule's `sources`.
pub async fn gather_all(
    rpc: &Rpc,
    http: &reqwest::Client,
    m: &Market,
    overrides: &HashMap<String, String>,
) -> Result<Vec<Gathered>, AttestError> {
    let n = match &m.rule {
        Rule::WebProof { sources, .. } => sources.len(),
        _ => return Err(AttestError::Bad("not a web-proof market".into())),
    };
    let mut out = Vec::with_capacity(n);
    for i in 0..n {
        out.push(gather(rpc, http, m, i as u8, overrides).await?);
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
    http: &reqwest::Client,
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
    gather_from(rpc, http, witnesses, &p::market_data_url(mint, source), &check, overrides).await
}

async fn gather_from(
    rpc: &Rpc,
    http: &reqwest::Client,
    witnesses: &[[u8; 20]],
    url: &str,
    check: &crate::WebCheck,
    overrides: &HashMap<String, String>,
) -> Result<Gathered, AttestError> {
    let keys: Vec<Pubkey> = witnesses.iter().map(pda::witness).collect();
    let accounts = rpc.multiple_accounts(&keys).await?;
    let mut asks = Vec::new();
    let mut out = Gathered::default();
    for (addr, acct) in witnesses.iter().zip(accounts) {
        let hex = witness::address_hex(addr);
        let endpoint = match overrides.get(&hex) {
            Some(e) => e.clone(),
            None => match acct.and_then(|a| crate::decode_witness(&a.data)) {
                Some(w) if w.can_attest() => w.endpoint,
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
        asks.push(async move { (hex, *addr, ask(http, &endpoint, url, check).await) });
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
pub fn evidence(m: &Market, source: u8, g: &Gathered, now: i64) -> Option<(u8, Vec<Sighting>, Vec<[u8; 20]>)> {
    let rule = predicant::instructions::web::web_rule(m).ok()?.with_source(source).ok()?;
    let k = rule.threshold as usize;
    let pick = |claim: u8| {
        let window = predicant::instructions::web::evidence_window(&rule, claim, m.created_ts, m.close_ts, now).ok()?;
        let (s, w) = g.saying_within(claim, window, k);
        (w.len() >= k).then_some((claim, s, w))
    };
    match (pick(web_result::HOLDS), pick(web_result::DOES_NOT_HOLD)) {
        (Some(e), None) | (None, Some(e)) => Some(e),
        _ => None,
    }
}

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
