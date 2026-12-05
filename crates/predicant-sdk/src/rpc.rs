//! Minimal Solana JSON-RPC client (the documented public RPC interface).
//! Adapted from Sunlit Market's gateway (MIT).

use std::{str::FromStr, time::Duration};

use anchor_lang::prelude::Pubkey;
use base64::{engine::general_purpose::STANDARD as B64, Engine};
use serde::Deserialize;
use serde_json::{json, Value};
use solana_hash::Hash;

#[derive(Debug, thiserror::Error)]
pub enum RpcError {
    #[error("RPC transport error: {0}")]
    Transport(String),
    #[error("RPC error {code}: {message}")]
    Rpc { code: i64, message: String, logs: Vec<String> },
    #[error("unexpected RPC response: {0}")]
    Decode(String),
    /// HTTP 429 (or JSON-RPC code 429) after the client's own retries.
    #[error("RPC rate limited")]
    RateLimited { retry_after: Option<Duration> },
}

/// Attempts after the first when the RPC server rate-limits a request
/// (backoff 0.25 s, 0.5 s, 1 s, 2 s, 4 s, 8 s plus jitter, or the server's
/// Retry-After, capped at 8 s each).
const RATE_LIMIT_RETRIES: u32 = 6;
const MAX_BACKOFF: Duration = Duration::from_secs(8);

fn backoff(attempt: u32, retry_after: Option<Duration>) -> Duration {
    let base = retry_after.unwrap_or_else(|| Duration::from_millis(250u64 << attempt.min(5)));
    let jitter = Duration::from_millis(rand::Rng::gen_range(&mut rand::thread_rng(), 0..250));
    base.min(MAX_BACKOFF) + jitter
}

fn retry_after(headers: &reqwest::header::HeaderMap) -> Option<Duration> {
    headers
        .get(reqwest::header::RETRY_AFTER)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.trim().parse::<u64>().ok())
        .map(Duration::from_secs)
}

impl RpcError {
    /// True for errors where retrying the same request may succeed.
    pub fn is_transient(&self) -> bool {
        match self {
            RpcError::Transport(_) | RpcError::RateLimited { .. } => true,
            RpcError::Rpc { code, message, .. } => {
                *code == 429
                    || *code == -32005 // node unhealthy
                    || *code == -32004 // block not available
                    || message.contains("Blockhash not found")
                    || message.contains("Node is behind")
            }
            RpcError::Decode(_) => false,
        }
    }
}

#[derive(Debug, Clone)]
pub struct AccountData {
    pub lamports: u64,
    pub owner: Pubkey,
    pub data: Vec<u8>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SigStatus {
    pub confirmation_status: Option<String>,
    pub err: Option<Value>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SigInfo {
    pub signature: String,
    pub slot: u64,
    pub err: Option<Value>,
    pub block_time: Option<i64>,
}

#[derive(Debug, Clone)]
pub struct TxLogs {
    pub slot: u64,
    pub block_time: Option<i64>,
    pub failed: bool,
    pub logs: Vec<String>,
}

#[derive(Clone)]
pub struct Rpc {
    http: reqwest::Client,
    url: String,
    /// Whether the endpoint has `getProgramAccountsV2` (Helius): unknown until
    /// first tried. Shared by clones.
    gpa_v2: std::sync::Arc<std::sync::atomic::AtomicU8>,
    /// A second endpoint (`PREDICANT_RPC_FALLBACK`) for when the first can't be
    /// reached or refuses calls (a rate limit, a used-up plan).
    fallback: Option<String>,
    /// Until when (unix ms) calls go to the fallback first. Shared by clones.
    primary_rest_until: std::sync::Arc<std::sync::atomic::AtomicI64>,
}

/// How long the primary endpoint is left alone after it fails.
const PRIMARY_REST_MS: i64 = 60_000;
/// ...or when the primary is the gateway's localhost endpoint: refused there
/// means the gateway is (re)starting, which takes a few seconds, and a minute
/// on the public fallback meanwhile is hundreds of calls it mostly refuses.
const LOCAL_PRIMARY_REST_MS: i64 = 5_000;

fn unix_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

/// Whether `url` is on this machine (the gateway's localhost endpoint).
pub fn is_local(url: &str) -> bool {
    let rest = url.split_once("://").map(|(_, r)| r).unwrap_or(url);
    rest.starts_with("127.0.0.1") || rest.starts_with("localhost") || rest.starts_with("[::1]")
}

/// An RPC URL's WebSocket address: https → wss, http → ws, the rest unchanged.
pub fn ws_url_of(url: &str) -> String {
    if let Some(r) = url.strip_prefix("https://") {
        format!("wss://{r}")
    } else if let Some(r) = url.strip_prefix("http://") {
        format!("ws://{r}")
    } else {
        url.to_string()
    }
}

/// Errors that mean "this endpoint can't serve us now", not "this request is wrong".
fn endpoint_failed(e: &RpcError) -> bool {
    matches!(e, RpcError::Transport(_) | RpcError::RateLimited { .. })
}

/// Who refused a call.
#[derive(Debug, PartialEq, Eq)]
enum Refuser {
    /// The billed provider.
    Primary,
    /// The free fallback endpoint.
    Fallback,
    /// The gateway's localhost endpoint, passing on the provider's refusal
    /// (the gateway counts it).
    Local,
}

fn refused_by(url: &str, primary: &str) -> Refuser {
    if is_local(url) {
        Refuser::Local
    } else if url == primary {
        Refuser::Primary
    } else {
        Refuser::Fallback
    }
}

/// How many calls of a relayed reply the provider refused for rate or quota:
/// all of them on HTTP 429, else each JSON-RPC error 429 or -32429 (Helius)
/// in the reply (one object, or a batch's array).
fn refusals(status: u16, body: &[u8]) -> usize {
    if status == 429 {
        return 1;
    }
    if !body.windows(7).any(|w| w == b"\"error\"") {
        return 0;
    }
    let refused = |v: &Value| matches!(v.pointer("/error/code").and_then(|c| c.as_i64()), Some(429 | -32429));
    match serde_json::from_slice::<Value>(body) {
        Ok(Value::Array(a)) => a.iter().filter(|v| refused(v)).count(),
        Ok(v) => refused(&v) as usize,
        Err(_) => 0,
    }
}

const V2_UNKNOWN: u8 = 0;
const V2_YES: u8 = 1;
const V2_NO: u8 = 2;

impl Rpc {
    pub fn new(url: &str) -> Self {
        Rpc {
            http: reqwest::Client::builder()
                .timeout(std::time::Duration::from_secs(30))
                .build()
                .expect("http client"),
            url: url.to_string(),
            gpa_v2: Default::default(),
            fallback: std::env::var("PREDICANT_RPC_FALLBACK").ok().map(|v| v.trim().to_string()).filter(|v| !v.is_empty() && v != url),
            primary_rest_until: Default::default(),
        }
    }

    /// The same client with `fallback` as its second endpoint (None: no fallback).
    pub fn with_fallback(mut self, fallback: Option<&str>) -> Self {
        self.fallback = fallback.map(String::from).filter(|f| !f.is_empty() && *f != self.url);
        self
    }

    /// One JSON-RPC call. With a fallback endpoint, a call the primary can't
    /// serve (unreachable, rate limited, plan used up) goes to the fallback, and
    /// the primary is left alone for a minute. Otherwise, and when both fail,
    /// rate limits are retried with backoff, so a busy endpoint slows an
    /// operation down instead of failing it.
    pub async fn call(&self, method: &str, params: Value) -> Result<Value, RpcError> {
        use std::sync::atomic::Ordering;
        let body = json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params});
        let Some(fallback) = self.fallback.as_deref() else {
            return self.call_retrying(&self.url, &body).await;
        };
        if unix_ms() < self.primary_rest_until.load(Ordering::Relaxed) {
            match self.call_once(fallback, &body).await {
                Err(e) if endpoint_failed(&e) => {}
                done => return done,
            }
            return self.call_retrying(&self.url, &body).await;
        }
        match self.call_once(&self.url, &body).await {
            Err(e) if endpoint_failed(&e) => {
                let rest = if is_local(&self.url) { LOCAL_PRIMARY_REST_MS } else { PRIMARY_REST_MS };
                self.primary_rest_until.store(unix_ms() + rest, Ordering::Relaxed);
                tracing::warn!(method, "primary RPC failed ({e}); using the fallback for {} s", rest / 1000);
                match self.call_once(fallback, &body).await {
                    Err(e) if endpoint_failed(&e) => self.call_retrying(&self.url, &body).await,
                    done => done,
                }
            }
            done => done,
        }
    }

    /// Whether calls are going to the fallback endpoint right now.
    pub fn on_fallback(&self) -> bool {
        self.fallback.is_some() && unix_ms() < self.primary_rest_until.load(std::sync::atomic::Ordering::Relaxed)
    }

    async fn call_retrying(&self, url: &str, body: &Value) -> Result<Value, RpcError> {
        let method = body.get("method").and_then(|m| m.as_str()).unwrap_or("?");
        let mut attempt = 0;
        loop {
            match self.call_once(url, body).await {
                Err(RpcError::RateLimited { retry_after }) if attempt < RATE_LIMIT_RETRIES => {
                    let wait = backoff(attempt, retry_after);
                    tracing::debug!(method, wait_ms = wait.as_millis() as u64, "RPC rate limited; backing off");
                    tokio::time::sleep(wait).await;
                    attempt += 1;
                }
                other => return other,
            }
        }
    }

    /// Relays a raw JSON-RPC body (for `/api/rpc`) and returns the upstream
    /// status and body unchanged.
    pub async fn forward(&self, body: Vec<u8>) -> Result<(u16, Vec<u8>), RpcError> {
        crate::health::record_call("relayed");
        let resp = self
            .http
            .post(&self.url)
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .body(body)
            .send()
            .await
            .map_err(|e| RpcError::Transport(e.without_url().to_string()))?;
        let status = resp.status().as_u16();
        let bytes = resp.bytes().await.map_err(|e| RpcError::Transport(e.without_url().to_string()))?;
        Ok((status, bytes.to_vec()))
    }

    /// Passes a raw JSON-RPC body on to the primary endpoint for another process
    /// (the gateway's localhost endpoint), counting each call as `<label>><method>`.
    /// Returns the upstream status and body unchanged.
    pub async fn forward_as(&self, label: &str, body: &[u8]) -> Result<(u16, Vec<u8>), RpcError> {
        let methods: Vec<String> = match serde_json::from_slice::<Value>(body) {
            Ok(Value::Array(a)) => a.iter().map(|c| c.get("method").and_then(|m| m.as_str()).unwrap_or("?").to_string()).collect(),
            Ok(v) => vec![v.get("method").and_then(|m| m.as_str()).unwrap_or("?").to_string()],
            Err(_) => vec!["?".into()],
        };
        for m in &methods {
            crate::health::record_call(&format!("{label}{}{m}", crate::health::FORWARD_SEP));
        }
        let resp = self
            .http
            .post(&self.url)
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .body(body.to_vec())
            .send()
            .await
            .map_err(|e| RpcError::Transport(e.without_url().to_string()))?;
        let status = resp.status().as_u16();
        let bytes = resp.bytes().await.map_err(|e| RpcError::Transport(e.without_url().to_string()))?;
        // The provider refused this process's call: counted here, where it was
        // refused (the process that asked doesn't count a refusal from localhost).
        for _ in 0..refusals(status, &bytes) {
            crate::health::record_limited();
        }
        Ok((status, bytes.to_vec()))
    }

    /// The primary endpoint's WebSocket address (https → wss, http → ws).
    pub fn ws_url(&self) -> String {
        ws_url_of(&self.url)
    }

    /// Counts a refusal (rate or quota) by who refused: the primary provider is
    /// what `rpc_limited` on the Health page is about; the free fallback's
    /// refusals are counted apart; a refusal passed on by the gateway's localhost
    /// endpoint was counted by the gateway, which made the call.
    fn record_refused(&self, url: &str) {
        match refused_by(url, &self.url) {
            Refuser::Primary => crate::health::record_limited(),
            Refuser::Fallback => crate::health::record_fallback_limited(),
            Refuser::Local => {}
        }
    }

    async fn call_once(&self, url: &str, body: &Value) -> Result<Value, RpcError> {
        let method = body.get("method").and_then(|m| m.as_str()).unwrap_or("?");
        if is_local(url) {
            // The gateway's localhost endpoint: it counts what it passes on.
            crate::health::record_call(&format!("{}{method}", crate::health::LOCAL_PREFIX));
        } else if url == self.url {
            crate::health::record_call(method);
        } else {
            // Counted apart: the fallback isn't the plan being billed.
            crate::health::record_call(&format!("{}{method}", crate::health::FALLBACK_PREFIX));
        }
        let resp = self
            .http
            .post(url)
            .json(body)
            .send()
            .await
            .map_err(|e| RpcError::Transport(e.without_url().to_string()))?;
        let status = resp.status();
        if status == reqwest::StatusCode::TOO_MANY_REQUESTS {
            self.record_refused(url);
            return Err(RpcError::RateLimited { retry_after: retry_after(resp.headers()) });
        }
        if status.is_server_error() {
            return Err(RpcError::Transport(format!("HTTP {status}")));
        }
        let v: Value = resp.json().await.map_err(|e| RpcError::Transport(format!("{status}: {}", e.without_url())))?;
        if let Some(err) = v.get("error") {
            // 429, or Helius's -32429 (rate limit or used-up credits).
            if matches!(err.get("code").and_then(|c| c.as_i64()), Some(429 | -32429)) {
                self.record_refused(url);
                return Err(RpcError::RateLimited { retry_after: None });
            }
            let logs = err
                .pointer("/data/logs")
                .and_then(|l| l.as_array())
                .map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect())
                .unwrap_or_default();
            return Err(RpcError::Rpc {
                code: err.get("code").and_then(|c| c.as_i64()).unwrap_or(0),
                message: err.get("message").and_then(|m| m.as_str()).unwrap_or("").to_string(),
                logs,
            });
        }
        v.get("result").cloned().ok_or_else(|| RpcError::Decode(v.to_string()))
    }

    pub async fn latest_blockhash(&self) -> Result<(Hash, u64), RpcError> {
        let r = self.call("getLatestBlockhash", json!([{"commitment": "confirmed"}])).await?;
        let hash = r.pointer("/value/blockhash").and_then(|h| h.as_str()).ok_or(RpcError::Decode(r.to_string()))?;
        let lvbh = r
            .pointer("/value/lastValidBlockHeight")
            .and_then(|h| h.as_u64())
            .ok_or(RpcError::Decode(r.to_string()))?;
        Ok((Hash::from_str(hash).map_err(|e| RpcError::Decode(e.to_string()))?, lvbh))
    }

    pub async fn block_height(&self) -> Result<u64, RpcError> {
        let r = self.call("getBlockHeight", json!([{"commitment": "confirmed"}])).await?;
        r.as_u64().ok_or(RpcError::Decode(r.to_string()))
    }

    /// Submits a signed wire transaction with preflight simulation.
    pub async fn send_transaction(&self, wire: &[u8]) -> Result<String, RpcError> {
        let r = self
            .call(
                "sendTransaction",
                json!([B64.encode(wire), {"encoding": "base64", "preflightCommitment": "confirmed", "maxRetries": 0}]),
            )
            .await?;
        r.as_str().map(String::from).ok_or(RpcError::Decode(r.to_string()))
    }

    pub async fn signature_statuses(&self, sigs: &[String]) -> Result<Vec<Option<SigStatus>>, RpcError> {
        let r = self.call("getSignatureStatuses", json!([sigs, {"searchTransactionHistory": true}])).await?;
        serde_json::from_value(r.get("value").cloned().unwrap_or(Value::Null)).map_err(|e| RpcError::Decode(e.to_string()))
    }

    fn parse_account(v: &Value) -> Result<Option<AccountData>, RpcError> {
        if v.is_null() {
            return Ok(None);
        }
        let data = v.pointer("/data/0").and_then(|d| d.as_str()).ok_or(RpcError::Decode(v.to_string()))?;
        let owner = v.get("owner").and_then(|o| o.as_str()).ok_or(RpcError::Decode(v.to_string()))?;
        Ok(Some(AccountData {
            lamports: v.get("lamports").and_then(|l| l.as_u64()).unwrap_or(0),
            owner: Pubkey::from_str(owner).map_err(|e| RpcError::Decode(e.to_string()))?,
            data: B64.decode(data).map_err(|e| RpcError::Decode(e.to_string()))?,
        }))
    }

    pub async fn account(&self, key: &Pubkey) -> Result<Option<AccountData>, RpcError> {
        let r = self
            .call("getAccountInfo", json!([key.to_string(), {"encoding": "base64", "commitment": "confirmed"}]))
            .await?;
        Self::parse_account(r.get("value").unwrap_or(&Value::Null))
    }

    pub async fn multiple_accounts(&self, keys: &[Pubkey]) -> Result<Vec<Option<AccountData>>, RpcError> {
        let ks: Vec<String> = keys.iter().map(|k| k.to_string()).collect();
        let r = self
            .call("getMultipleAccounts", json!([ks, {"encoding": "base64", "commitment": "confirmed"}]))
            .await?;
        r.get("value")
            .and_then(|v| v.as_array())
            .ok_or(RpcError::Decode(r.to_string()))?
            .iter()
            .map(Self::parse_account)
            .collect()
    }

    /// `getProgramAccounts` with memcmp filters given as (offset, bytes).
    /// Uses the paginated `getProgramAccountsV2` where the endpoint has it
    /// (Helius bills it at a tenth of the classic call), else the classic call.
    pub async fn program_accounts(
        &self,
        program: &Pubkey,
        memcmp: &[(usize, Vec<u8>)],
    ) -> Result<Vec<(Pubkey, AccountData)>, RpcError> {
        use std::sync::atomic::Ordering;
        let filters: Vec<Value> = memcmp
            .iter()
            .map(|(offset, bytes)| json!({"memcmp": {"offset": offset, "bytes": bs58::encode(bytes).into_string()}}))
            .collect();
        if self.gpa_v2.load(Ordering::Relaxed) != V2_NO {
            match self.program_accounts_v2(program, &filters).await {
                Ok(out) => {
                    self.gpa_v2.store(V2_YES, Ordering::Relaxed);
                    return Ok(out);
                }
                // Only a missing method means "no V2 here"; any other error is real.
                // (A fallback endpoint may lack it while the primary has it: then
                // this call uses the classic scan and the primary keeps V2.)
                Err(RpcError::Rpc { code: -32601, .. }) => {
                    if self.gpa_v2.load(Ordering::Relaxed) == V2_UNKNOWN && !self.on_fallback() {
                        self.gpa_v2.store(V2_NO, Ordering::Relaxed);
                    }
                }
                Err(e) => return Err(e),
            }
        }
        let r = self
            .call(
                "getProgramAccounts",
                json!([program.to_string(), {"encoding": "base64", "commitment": "confirmed", "filters": filters}]),
            )
            .await?;
        let arr = r.as_array().ok_or(RpcError::Decode(r.to_string()))?;
        Self::program_account_items(arr)
    }

    async fn program_accounts_v2(&self, program: &Pubkey, filters: &[Value]) -> Result<Vec<(Pubkey, AccountData)>, RpcError> {
        let mut out = vec![];
        let mut page: Option<String> = None;
        loop {
            let mut opts = json!({"encoding": "base64", "commitment": "confirmed", "filters": filters, "limit": 10_000});
            if let Some(k) = &page {
                opts["paginationKey"] = json!(k);
            }
            let r = self.call("getProgramAccountsV2", json!([program.to_string(), opts])).await?;
            let arr = r.get("accounts").and_then(|a| a.as_array()).ok_or(RpcError::Decode(r.to_string()))?;
            out.extend(Self::program_account_items(arr)?);
            match r.get("paginationKey").and_then(|k| k.as_str()) {
                Some(k) if !arr.is_empty() && page.as_deref() != Some(k) => page = Some(k.to_string()),
                _ => return Ok(out),
            }
        }
    }

    fn program_account_items(arr: &[Value]) -> Result<Vec<(Pubkey, AccountData)>, RpcError> {
        let mut out = vec![];
        for item in arr {
            let key = item.get("pubkey").and_then(|p| p.as_str()).ok_or(RpcError::Decode(item.to_string()))?;
            if let Some(acc) = Self::parse_account(item.get("account").unwrap_or(&Value::Null))? {
                out.push((Pubkey::from_str(key).map_err(|e| RpcError::Decode(e.to_string()))?, acc));
            }
        }
        Ok(out)
    }

    pub async fn rent_exempt_minimum(&self, len: usize) -> Result<u64, RpcError> {
        let r = self.call("getMinimumBalanceForRentExemption", json!([len, {"commitment": "confirmed"}])).await?;
        r.as_u64().ok_or(RpcError::Decode(r.to_string()))
    }

    pub async fn balance(&self, key: &Pubkey) -> Result<u64, RpcError> {
        let r = self.call("getBalance", json!([key.to_string(), {"commitment": "confirmed"}])).await?;
        r.get("value").and_then(|v| v.as_u64()).ok_or(RpcError::Decode(r.to_string()))
    }

    pub async fn slot(&self, commitment: &str) -> Result<u64, RpcError> {
        let r = self.call("getSlot", json!([{"commitment": commitment}])).await?;
        r.as_u64().ok_or(RpcError::Decode(r.to_string()))
    }

    /// Signatures touching `address`, newest first (`before` pages backwards).
    pub async fn signatures_for_address(
        &self,
        address: &Pubkey,
        before: Option<&str>,
        limit: usize,
    ) -> Result<Vec<SigInfo>, RpcError> {
        let mut cfg = json!({"limit": limit, "commitment": "confirmed"});
        if let Some(b) = before {
            cfg["before"] = json!(b);
        }
        let r = self.call("getSignaturesForAddress", json!([address.to_string(), cfg])).await?;
        serde_json::from_value(r).map_err(|e| RpcError::Decode(e.to_string()))
    }

    /// Log messages and block time of a confirmed transaction.
    pub async fn transaction_logs(&self, signature: &str) -> Result<Option<TxLogs>, RpcError> {
        let r = self
            .call(
                "getTransaction",
                json!([signature, {"encoding": "json", "commitment": "confirmed", "maxSupportedTransactionVersion": 1}]),
            )
            .await?;
        if r.is_null() {
            return Ok(None);
        }
        let logs = r
            .pointer("/meta/logMessages")
            .and_then(|l| l.as_array())
            .map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect())
            .unwrap_or_default();
        Ok(Some(TxLogs {
            slot: r.get("slot").and_then(|s| s.as_u64()).unwrap_or(0),
            block_time: r.get("blockTime").and_then(|s| s.as_i64()),
            failed: !r.pointer("/meta/err").map(|e| e.is_null()).unwrap_or(true),
            logs,
        }))
    }

    pub async fn health(&self) -> bool {
        matches!(self.call("getHealth", json!([])).await, Ok(v) if v == "ok")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refusals_are_told_apart_by_who_refused() {
        let paid = "https://devnet.helius-rpc.com/?api-key=x";
        assert_eq!(refused_by(paid, paid), Refuser::Primary);
        assert_eq!(refused_by("https://api.devnet.solana.com", paid), Refuser::Fallback);
        // A bot whose primary is the gateway's localhost endpoint: the gateway
        // counted the provider's refusal it passed on; the public fallback's are the fallback's.
        let local = "http://127.0.0.1:8898/rpc/keeper";
        assert_eq!(refused_by(local, local), Refuser::Local);
        assert_eq!(refused_by("https://api.devnet.solana.com", local), Refuser::Fallback);
    }

    #[test]
    fn a_relayed_reply_counts_each_refused_call() {
        assert_eq!(refusals(429, b"Too Many Requests"), 1);
        assert_eq!(refusals(200, br#"{"jsonrpc":"2.0","id":1,"result":{"value":[]}}"#), 0);
        assert_eq!(refusals(200, br#"{"jsonrpc":"2.0","id":1,"error":{"code":-32429,"message":"credits used up"}}"#), 1);
        assert_eq!(refusals(200, br#"{"jsonrpc":"2.0","id":1,"error":{"code":-32002,"message":"simulation failed"}}"#), 0);
        let batch = br#"[{"id":1,"error":{"code":429,"message":"slow down"}},{"id":2,"result":1},{"id":3,"error":{"code":-32429,"message":"x"}}]"#;
        assert_eq!(refusals(200, batch), 2);
    }

    #[tokio::test]
    async fn a_restarting_local_gateway_is_tried_again_within_seconds() {
        // Nothing listens on port 9: the localhost primary is refused, the
        // fallback (also unreachable here) gets the call, and the primary rests
        // only a few seconds rather than a minute.
        let rpc = Rpc::new("http://127.0.0.1:9/rpc/keeper").with_fallback(Some("http://127.0.0.1:10"));
        assert!(rpc.call("getSlot", json!([])).await.is_err());
        let rest = rpc.primary_rest_until.load(std::sync::atomic::Ordering::Relaxed) - unix_ms();
        assert!(rest > 0 && rest <= LOCAL_PRIMARY_REST_MS, "rested {rest} ms");
    }
}

