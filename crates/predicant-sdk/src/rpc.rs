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
}

const V2_UNKNOWN: u8 = 0;
const V2_YES: u8 = 1;
const V2_NO: u8 = 2;

/// Calls made by this process, by method, since the last report. Paid RPC plans
/// bill per call (and some methods cost more), so each process logs its own
/// counts every ten minutes: the numbers to check against the provider's bill.
static USAGE: std::sync::Mutex<Option<(std::time::Instant, std::collections::BTreeMap<String, u64>)>> = std::sync::Mutex::new(None);
const USAGE_REPORT_EVERY: Duration = Duration::from_secs(600);

fn count_call(method: &str) {
    let Ok(mut g) = USAGE.lock() else { return };
    let (since, counts) = g.get_or_insert_with(|| (std::time::Instant::now(), Default::default()));
    *counts.entry(method.to_string()).or_insert(0) += 1;
    if since.elapsed() >= USAGE_REPORT_EVERY {
        let total: u64 = counts.values().sum();
        let list: Vec<String> = counts.iter().map(|(m, n)| format!("{m} {n}")).collect();
        eprintln!("rpc calls in the last {} s: {total} ({})", since.elapsed().as_secs(), list.join(", "));
        *since = std::time::Instant::now();
        counts.clear();
    }
}

impl Rpc {
    pub fn new(url: &str) -> Self {
        Rpc {
            http: reqwest::Client::builder()
                .timeout(std::time::Duration::from_secs(30))
                .build()
                .expect("http client"),
            url: url.to_string(),
            gpa_v2: Default::default(),
        }
    }

    /// One JSON-RPC call. Rate limits are retried here with backoff, so a
    /// busy public endpoint slows an operation down instead of failing it.
    pub async fn call(&self, method: &str, params: Value) -> Result<Value, RpcError> {
        let body = json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params});
        let mut attempt = 0;
        loop {
            match self.call_once(&body).await {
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
        count_call("relayed");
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

    async fn call_once(&self, body: &Value) -> Result<Value, RpcError> {
        count_call(body.get("method").and_then(|m| m.as_str()).unwrap_or("?"));
        let resp = self
            .http
            .post(&self.url)
            .json(body)
            .send()
            .await
            .map_err(|e| RpcError::Transport(e.without_url().to_string()))?;
        let status = resp.status();
        if status == reqwest::StatusCode::TOO_MANY_REQUESTS {
            return Err(RpcError::RateLimited { retry_after: retry_after(resp.headers()) });
        }
        if status.is_server_error() {
            return Err(RpcError::Transport(format!("HTTP {status}")));
        }
        let v: Value = resp.json().await.map_err(|e| RpcError::Transport(format!("{status}: {}", e.without_url())))?;
        if let Some(err) = v.get("error") {
            if err.get("code").and_then(|c| c.as_i64()) == Some(429) {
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
                Err(RpcError::Rpc { code: -32601, .. }) if self.gpa_v2.load(Ordering::Relaxed) == V2_UNKNOWN => {
                    self.gpa_v2.store(V2_NO, Ordering::Relaxed);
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

