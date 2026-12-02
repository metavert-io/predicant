//! `predicant-witness`: a Predicant witness service.
//!
//! On request it fetches a public URL itself, applies a market's check with
//! the shared deterministic check engine and signs a statement of what it saw.
//! It never signs two different statements about the same URL, check and
//! second, so honest operation can't be slashed for equivocation.
//!
//! The signing key comes from `PREDICANT_WITNESS_KEY` (64 hex characters);
//! pass it with `secret exec`, never on the command line. Listens on
//! 127.0.0.1 unless told otherwise; publish it through a reverse proxy.

mod fetch;

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{bail, Context, Result};
use axum::extract::State;
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use clap::Parser;
use k256::ecdsa::SigningKey;
use predicant_sdk::check::{evaluate, MAX_BODY_BYTES};
use predicant_sdk::{view, web_result, witness, WebCheck, WebStatement};
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use tokio::sync::{Mutex, Semaphore};

#[derive(Parser)]
#[command(name = "predicant-witness", version, about = "Fetch, check and sign: a Predicant witness")]
struct Cli {
    /// Address to listen on. Non-loopback addresses need --public.
    #[arg(long, env = "PREDICANT_WITNESS_BIND", default_value = "127.0.0.1:8790")]
    bind: SocketAddr,
    /// Allow listening on a non-loopback address (e.g. inside a container).
    #[arg(long)]
    public: bool,
    /// Name shown in /identity.
    #[arg(long, env = "PREDICANT_WITNESS_NAME", default_value = "Predicant witness")]
    name: String,
    /// Print this witness's address and exit.
    #[arg(long)]
    address: bool,
}

struct App {
    key: SigningKey,
    address: [u8; 20],
    name: String,
    /// The last second each (url, check) was fetched and signed at.
    last_second: Mutex<HashMap<[u8; 32], Arc<Mutex<i64>>>>,
    /// The last fetch time per host (politeness: at most one per second).
    host_last: Mutex<HashMap<String, Arc<Mutex<tokio::time::Instant>>>>,
    global: Semaphore,
}

#[derive(Deserialize)]
struct AttestReq {
    url: String,
    /// The check in the JSON shape the gateway and SDK use (`view::check_json`).
    check: Value,
}

fn now_secs() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

fn err(status: StatusCode, msg: impl Into<String>) -> (StatusCode, Json<Value>) {
    (status, Json(json!({"error": msg.into()})))
}

async fn identity(State(app): State<Arc<App>>) -> Json<Value> {
    Json(json!({
        "address": witness::address_hex(&app.address),
        "name": app.name,
        "version": env!("CARGO_PKG_VERSION"),
        "statement_domain": String::from_utf8_lossy(WebStatement::DOMAIN),
        "check_spec": 1,
    }))
}

async fn attest(State(app): State<Arc<App>>, Json(req): Json<AttestReq>) -> (StatusCode, Json<Value>) {
    let check: WebCheck = match view::check_from_json(&req.check) {
        Ok(c) => c,
        Err(e) => return err(StatusCode::BAD_REQUEST, format!("check: {e}")),
    };
    if req.url.len() > 200 {
        return err(StatusCode::BAD_REQUEST, "url longer than 200 bytes");
    }
    let host = match fetch::check_url(&req.url) {
        Ok((_, h)) => h,
        Err(fetch::FetchError::Refused(m) | fetch::FetchError::Failed(m)) => return err(StatusCode::BAD_REQUEST, m),
    };
    let Ok(_permit) = app.global.acquire().await else {
        return err(StatusCode::SERVICE_UNAVAILABLE, "shutting down");
    };

    // Politeness: at most one fetch per second per host.
    let host_lock = app.host_last.lock().await.entry(host.clone()).or_insert_with(|| {
        Arc::new(Mutex::new(tokio::time::Instant::now() - Duration::from_secs(1)))
    }).clone();
    {
        let mut last = host_lock.lock().await;
        let next = *last + Duration::from_secs(1);
        tokio::time::sleep_until(next).await;
        *last = tokio::time::Instant::now();
    }

    // One statement per (url, check, second): serialise per (url, check) and
    // never reuse a second.
    let digest = {
        let check_bytes = anchor_lang::prelude::borsh::to_vec(&check).unwrap_or_default();
        let mut h = Sha256::new();
        h.update(req.url.as_bytes());
        h.update(check_bytes);
        <[u8; 32]>::from(h.finalize())
    };
    let slot_lock = app.last_second.lock().await.entry(digest).or_insert_with(|| Arc::new(Mutex::new(0))).clone();
    let mut last = slot_lock.lock().await;
    let mut fetched_at = now_secs();
    if fetched_at <= *last {
        tokio::time::sleep(Duration::from_millis(1_050)).await;
        fetched_at = now_secs().max(*last + 1);
    }
    *last = fetched_at;

    let (status, content_type, body, failure) =
        match fetch::fetch(&req.url, MAX_BODY_BYTES, Duration::from_secs(15)).await {
            Ok(f) => (f.status, f.content_type, f.body, None),
            Err(fetch::FetchError::Refused(m)) => return err(StatusCode::BAD_REQUEST, m),
            Err(fetch::FetchError::Failed(m)) => (0u16, None, Vec::new(), Some(m)),
        };
    let outcome = match &failure {
        Some(m) => predicant_sdk::check::Outcome { result: web_result::FETCH_FAILED, extracted: String::new(), reason: m.clone() },
        None => evaluate(&check, status, content_type.as_deref(), &body),
    };
    let content_sha256: [u8; 32] = Sha256::digest(&body).into();
    let statement = WebStatement {
        version: 2,
        url: req.url.clone(),
        check: check.clone(),
        fetched_at,
        http_status: status,
        content_sha256,
        extracted: outcome.extracted.clone(),
        result: outcome.result,
    };
    let signature = witness::sign_statement(&app.key, &statement);
    drop(last);
    tracing::info!(host, fetched_at, status, result = outcome.result, "attested");
    (
        StatusCode::OK,
        Json(json!({
            "address": witness::address_hex(&app.address),
            "result": result_name(outcome.result),
            "reason": outcome.reason,
            "statement": {
                "version": statement.version,
                "url": statement.url,
                "check": view::check_json(&check),
                "fetched_at": fetched_at,
                "http_status": status,
                "content_sha256": hex::encode(content_sha256),
                "extracted": statement.extracted,
                "result": outcome.result,
            },
            "signature": format!("0x{}", hex::encode(signature)),
        })),
    )
}

fn result_name(r: u8) -> &'static str {
    match r {
        web_result::HOLDS => "holds",
        web_result::DOES_NOT_HOLD => "does_not_hold",
        web_result::MALFORMED => "malformed",
        _ => "fetch_failed",
    }
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt().with_env_filter(tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into())).init();
    let cli = Cli::parse();
    let raw = std::env::var("PREDICANT_WITNESS_KEY").context("set PREDICANT_WITNESS_KEY (use `secret exec`)")?;
    let bytes = hex::decode(raw.trim().trim_start_matches("0x")).context("PREDICANT_WITNESS_KEY must be hex")?;
    let key = SigningKey::from_slice(&bytes).context("PREDICANT_WITNESS_KEY is not a valid secp256k1 key")?;
    let address = witness::address_of(key.verifying_key());
    if cli.address {
        println!("{}", witness::address_hex(&address));
        return Ok(());
    }
    if !cli.bind.ip().is_loopback() && !cli.public {
        bail!("refusing to listen on {} without --public", cli.bind);
    }
    // Never sign within the second the previous process might have signed in.
    tokio::time::sleep(Duration::from_millis(1_100)).await;
    let app = Arc::new(App {
        key,
        address,
        name: cli.name,
        last_second: Mutex::new(HashMap::new()),
        host_last: Mutex::new(HashMap::new()),
        global: Semaphore::new(16),
    });
    let router = Router::new()
        .route("/identity", get(identity))
        .route("/health", get(|| async { "ok" }))
        .route("/attest", post(attest))
        .with_state(app);
    let listener = tokio::net::TcpListener::bind(cli.bind).await?;
    tracing::info!(address = %witness::address_hex(&address), bind = %cli.bind, "witness listening");
    axum::serve(listener, router).with_graceful_shutdown(async { let _ = tokio::signal::ctrl_c().await; }).await?;
    Ok(())
}
