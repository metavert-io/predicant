//! Asking witnesses for signed readings, and assembling them into evidence a
//! market will accept. Everything a witness returns is checked locally (the
//! signature must recover to the witness's registered address over exactly
//! the market's URL and check) before it is used.

use std::collections::HashMap;
use std::time::Duration;

use anchor_lang::prelude::Pubkey;
use serde_json::{json, Value};

use crate::rpc::{Rpc, RpcError};
use crate::{pda, view, web_result, witness, Market, Rule, Sighting, WebMode, WebStatement};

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
    let statement = WebStatement {
        version: s["version"].as_u64().unwrap_or(0) as u8,
        url: url.to_string(),
        check: check.clone(),
        fetched_at: s["fetched_at"].as_i64().ok_or_else(|| AttestError::Bad(format!("{endpoint}: no fetched_at")))?,
        http_status: s["http_status"].as_u64().unwrap_or(0) as u16,
        content_sha256: hex32(&s["content_sha256"]).ok_or_else(|| AttestError::Bad(format!("{endpoint}: no content hash")))?,
        extracted: s["extracted"].as_str().unwrap_or_default().to_string(),
        result: s["result"].as_u64().unwrap_or(0) as u8,
    };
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

/// Readings gathered from a market's witnesses.
#[derive(Debug, Default)]
pub struct Gathered {
    pub attestations: Vec<Attestation>,
    /// Witnesses that couldn't be asked or didn't answer, with why.
    pub errors: Vec<(String, String)>,
}

impl Gathered {
    /// Readings that say `result`, as (sightings, signers) in matching order.
    pub fn saying(&self, result: u8) -> (Vec<Sighting>, Vec<[u8; 20]>) {
        let picked: Vec<&Attestation> = self.attestations.iter().filter(|a| a.result == result).collect();
        (picked.iter().map(|a| a.sighting.clone()).collect(), picked.iter().map(|a| a.address).collect())
    }
}

/// Ask every witness listed on `m` (at its registered endpoint, unless
/// `overrides` maps its 0x address to another base URL).
pub async fn gather(
    rpc: &Rpc,
    http: &reqwest::Client,
    m: &Market,
    overrides: &HashMap<String, String>,
) -> Result<Gathered, AttestError> {
    let Rule::WebProof { url, check, witnesses, .. } = &m.rule else {
        return Err(AttestError::Bad("not a web-proof market".into()));
    };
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
pub fn claimable(m: &Market, g: &Gathered, now: i64) -> Option<u8> {
    let Rule::WebProof { threshold, max_age_secs, grace_secs, mode, .. } = &m.rule else { return None };
    let enough = |r: u8| g.attestations.iter().filter(|a| a.result == r).count() >= *threshold as usize;
    let (yes, no) = (enough(web_result::HOLDS), enough(web_result::DOES_NOT_HOLD));
    if yes == no {
        return None; // nothing readable, or the witnesses disagree
    }
    let claim = if yes { web_result::HOLDS } else { web_result::DOES_NOT_HOLD };
    let close = m.close_ts;
    let ok = match (mode, claim) {
        (WebMode::FinalResult, _) => now <= close + *grace_secs as i64,
        (WebMode::BeforeDeadline, web_result::HOLDS) => {
            g.attestations.iter().filter(|a| a.result == claim && a.sighting.fetched_at < close).count() >= *threshold as usize
        }
        (WebMode::BeforeDeadline, _) => {
            now >= close + *max_age_secs as i64 && now <= close + *grace_secs as i64
        }
    };
    ok.then_some(claim)
}
