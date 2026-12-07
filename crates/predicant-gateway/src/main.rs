//! Predicant Gateway: an optional, replaceable server in front of Solana RPC.
//!
//! `serve` runs the indexer and the API on localhost. `reindex` rebuilds the
//! MongoDB cache from the chain. Without MongoDB it still works, from memory.
// The OpenAPI document is one large `json!` literal.
#![recursion_limit = "256"]

mod api;
mod context;
#[cfg(test)]
mod contract;
mod badges;
mod explainer;
mod faucet;
mod faucet_log;
mod feed;
mod health;
mod headers;
mod history;
mod txlog;
mod indexer;
mod ledger;
mod integrity;
mod limits;
mod local_rpc;
mod logs;
mod lookup;
mod mcp;
mod money;
mod monitor;
mod opsevents;
mod openapi;
mod payoff;
mod relay;
mod snapshots;
mod sol_drop;
mod state;
mod tags;
mod stats;
mod stream;
#[cfg(test)]
mod test_support;
mod telemetry;
mod testmarkets;
mod trades;
mod verify;
mod wallets;
mod watchdog;
mod x402;

use std::net::SocketAddr;
use std::path::PathBuf;
use std::str::FromStr;
use std::sync::Arc;

use anchor_lang::prelude::Pubkey;
use axum::routing::{get, post};
use axum::{Json, Router};
use clap::{Parser, Subcommand};
use predicant_sdk::rpc::Rpc;

use state::{AppState, Config, Shared};

#[derive(Parser)]
#[command(name = "predicant-gateway", version, about = "Optional, replaceable gateway for the Predicant protocol")]
struct Cli {
    #[arg(long, env = "PREDICANT_RPC", default_value = "https://api.devnet.solana.com", global = true)]
    rpc: String,
    #[arg(long, env = "PREDICANT_CLUSTER", default_value = "devnet", global = true)]
    cluster: String,
    /// MongoDB connection string (optional cache).
    #[arg(long, env = "MONGODB_URI", global = true)]
    mongodb_uri: Option<String>,
    #[arg(long, env = "MONGODB_DB", default_value = "predicant", global = true)]
    mongodb_db: String,
    /// Collateral mint (pUSDC, the devnet test dollar) used by the faucet, positions and x402.
    #[arg(long, env = "PREDICANT_COLLATERAL", global = true)]
    collateral: Option<String>,
    /// Demo, bot and operator keys (Solana keys or 0x witness addresses, comma-separated)
    /// whose activity /v1/stats reports as "ours" rather than organic.
    #[arg(long, env = "PREDICANT_KNOWN_KEYS", global = true)]
    known_keys: Option<String>,
    /// A file of such keys: a JSON array (strings or {key, label}) or one key per line (# comments).
    #[arg(long, env = "PREDICANT_KNOWN_KEYS_FILE", global = true)]
    known_keys_file: Option<PathBuf>,
    /// The live end-to-end tests' wallets (same formats): the deadline watchdog
    /// shows the markets they create as test markets (info, not warnings).
    #[arg(long, env = "PREDICANT_TEST_KEYS_FILE", global = true)]
    test_keys_file: Option<PathBuf>,
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Run the indexer and the API.
    Serve {
        /// Listen address. Keep it on localhost and publish it with a proxy.
        #[arg(long, env = "PREDICANT_BIND", default_value = "127.0.0.1:4881")]
        bind: String,
        /// Devnet faucet: keypair that is the pUSDC mint authority (and pays fees).
        #[arg(long, env = "PREDICANT_FAUCET_KEYPAIR")]
        faucet_keypair: Option<PathBuf>,
        /// x402: address that receives payments for premium data.
        #[arg(long, env = "PREDICANT_X402_PAY_TO")]
        x402_pay_to: Option<String>,
        /// x402: price of premium history in base units.
        #[arg(long, env = "PREDICANT_X402_PRICE", default_value_t = 10_000)]
        x402_price: u64,
        /// x402: keypair that co-signs payments as fee payer (optional).
        #[arg(long, env = "PREDICANT_X402_FEE_PAYER")]
        x402_fee_payer: Option<PathBuf>,
        /// Serve a built web app from this folder at /.
        #[arg(long, env = "PREDICANT_WEB_DIR")]
        web_dir: Option<PathBuf>,
        /// Header a trusted proxy puts the client's address in (rate limits are per client).
        /// Defaults to Fly-Client-IP on Fly.io; otherwise the socket address is used.
        #[arg(long, env = "PREDICANT_CLIENT_IP_HEADER")]
        client_ip_header: Option<String>,
    },
    /// Drop the MongoDB cache and rebuild it from the chain.
    Reindex,
    /// Copy stdin to stdout and keep its lines in `<PREDICANT_LOG_DIR>/<name>.log`
    /// for the gateway to store (the container's start script pipes each process through it).
    Logpipe {
        /// The process's name (lowercase letters, digits, - and _).
        name: String,
        #[arg(long, env = "PREDICANT_LOG_DIR")]
        dir: Option<String>,
    },
}

async fn openapi_doc() -> Json<serde_json::Value> {
    Json(openapi::document())
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let cli = Cli::parse();
    if let Cmd::Logpipe { name, dir } = &cli.cmd {
        return Ok(logs::logpipe(name, dir.as_deref())?);
    }
    // Log lines go to stdout as before, and a copy to the log store (logs.rs).
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()))
        .with_writer(logs::Tee)
        .init();
    let startup = std::time::Instant::now();
    let db = match &cli.mongodb_uri {
        Some(uri) => match mongodb::Client::with_uri_str(uri).await {
            Ok(c) => Some(c.database(&cli.mongodb_db)),
            Err(e) => {
                tracing::warn!("MongoDB unavailable, running from memory only: {e}");
                None
            }
        },
        None => None,
    };
    let collateral_mint = cli.collateral.as_deref().map(Pubkey::from_str).transpose()?;
    let known = stats::KnownKeys::from_parts(cli.known_keys.as_deref(), cli.known_keys_file.as_deref())?;
    if known.len() > 0 {
        tracing::info!("{} known demo/bot/operator keys: /v1/stats reports their activity as \"ours\"", known.len());
    }
    let test_keys = stats::KnownKeys::from_parts(None, cli.test_keys_file.as_deref())?;
    if test_keys.len() > 0 {
        tracing::info!("{} live-test wallets: their markets' deadlines are notes on the Health page", test_keys.len());
    }

    match cli.cmd {
        Cmd::Logpipe { .. } => unreachable!("handled above"),
        Cmd::Reindex => {
            let cfg = Config { cluster: cli.cluster, collateral_mint, x402_pay_to: None, x402_price: 0, known, test_keys };
            let st = Arc::new(AppState::new(cfg, Rpc::new(&cli.rpc), db.clone(), 16, None, None));
            if let Some(db) = &db {
                for c in ["markets", "history", "events"] {
                    db.collection::<mongodb::bson::Document>(c).drop().await?;
                }
                txlog::drop_all(db).await?;
            }
            indexer::refresh_accounts(&st).await?;
            let n = indexer::ingest_transactions(&st, true).await?;
            println!("Rebuilt from chain: {} markets, {n} events.", st.cache.read().await.markets.len());
        }
        Cmd::Serve { bind, faucet_keypair, x402_pay_to, x402_price, x402_fee_payer, web_dir, client_ip_header } => {
            let faucet = faucet_keypair.map(|p| predicant_sdk::tx::load_keypair(&p)).transpose().map_err(|e| anyhow::anyhow!(e))?;
            let fee_payer = x402_fee_payer.map(|p| predicant_sdk::tx::load_keypair(&p)).transpose().map_err(|e| anyhow::anyhow!(e))?;
            let pay_to = x402_pay_to.as_deref().map(Pubkey::from_str).transpose()?;
            let cfg = Config { cluster: cli.cluster, collateral_mint, x402_pay_to: pay_to, x402_price, known, test_keys };
            let x402 = pay_to.map(|_| x402::X402::new(fee_payer));
            let mut state = AppState::new(cfg, Rpc::new(&cli.rpc), db, 1024, faucet, x402);
            // On Fly.io the proxy sets Fly-Client-IP; elsewhere only a configured header is trusted.
            let ip_header = client_ip_header.or_else(|| std::env::var("FLY_APP_NAME").ok().map(|_| "fly-client-ip".to_string()));
            state.limits = limits::Limits::new(ip_header.map(|h| axum::http::HeaderName::try_from(h.trim().to_ascii_lowercase())).transpose()?);
            let st: Shared = Arc::new(state);
            match badges::init_attester_from_env()? {
                Some(pk) => tracing::info!("badge attester {pk}"),
                None => tracing::info!("no badge attester key: attested badges can't be claimed through this gateway"),
            }
            // The faucet's and relayer's sends: fewer status checks, reused blockhashes.
            predicant_sdk::tx::set_economy(800, 400, 15);
            monitor::ensure_indexes(&st).await;
            snapshots::load(&st).await;
            let loaded = indexer::load_from_mongo(&st).await.unwrap_or(0);
            if let Err(e) = indexer::refresh_registry(&st).await {
                tracing::warn!("initial registry refresh failed: {e:#}");
            }
            if let Err(e) = indexer::refresh_accounts(&st).await {
                tracing::warn!("initial refresh failed: {e:#}");
            }
            testmarkets::load(&st).await;
            if let Err(e) = tags::refresh(&st, true).await {
                tracing::warn!("initial tags refresh failed: {e:#}");
            }
            // History: replayed from the transactions kept in MongoDB, then only newer ones
            // read from the chain; with nothing kept (first start, or after `reindex`), the
            // whole chain. PREDICANT_SKIP_HISTORY=1 (local testing) starts without it: history begins now.
            let mut history = ("skipped", None);
            if std::env::var("PREDICANT_SKIP_HISTORY").is_ok_and(|v| v == "1") {
                tracing::warn!("PREDICANT_SKIP_HISTORY: not replaying the chain's history");
                // Start the history at the newest transaction, so later checks read only what follows.
                if let Ok(page) = st.rpc.signatures_for_address(&predicant_sdk::PROGRAM_ID, None, 1).await {
                    let mut c = st.cache.write().await;
                    for s in page {
                        c.last_signature = Some(s.signature.clone());
                        c.recent_signatures.insert(s.signature, s.slot);
                    }
                }
            } else {
                let restored = match indexer::restore(&st).await {
                    Ok(r) => r,
                    Err(e) => {
                        tracing::warn!("couldn't read the kept transactions, replaying the chain: {e:#}");
                        None
                    }
                };
                match indexer::ingest_transactions(&st, restored.is_none()).await {
                    Ok(n) => match restored {
                        Some(t) => {
                            tracing::info!("replayed {t} kept transactions, then {n} new events from chain ({loaded} history points from cache)");
                            history = ("mongodb", Some(t));
                        }
                        None => {
                            tracing::info!("indexed {n} events from chain ({loaded} history points from cache)");
                            history = ("chain", None);
                        }
                    },
                    Err(e) => {
                        tracing::warn!("initial ingest failed: {e:#}");
                        history = ("failed", restored);
                    }
                }
            }
            // The replay above is start-up work: the Health page's projection starts after it.
            predicant_sdk::health::mark_warm();
            monitor::set_deploy(&st, history.0, history.1, loaded, startup.elapsed());
            tokio::spawn(monitor::run(st.clone()));
            // The faucet's claims and refusals of the last 30 days, for /v1/faucet/log.
            tokio::spawn(faucet_log::load(st.clone()));
            // The program's transactions as they land; the indexer follows it when it's up.
            tokio::spawn(feed::run(st.clone()));
            tokio::spawn(indexer::run(st.clone()));
            // What each market is about (teams, stations, tokens), fetched in the background.
            tokio::spawn(context::run(st.clone()));
            // The bots' RPC endpoint on localhost (PREDICANT_LOCAL_RPC=off: none).
            let local = std::env::var("PREDICANT_LOCAL_RPC").unwrap_or_else(|_| "127.0.0.1:8898".into());
            if local != "off" && !local.is_empty() {
                tokio::spawn(local_rpc::serve(st.clone(), local));
            }

            let mut app = Router::new()
                .route("/v1/health", get(api::health))
                .route("/v1/health/detail", get(health::detail))
                .route("/v1/health/history", get(snapshots::history))
                .route("/v1/ops/events", get(opsevents::list))
                .route("/v1/ops/logs", get(logs::list))
                .route("/v1/ops/test-markets", post(testmarkets::update))
                .route("/v1/telemetry/client", post(telemetry::report).layer(axum::extract::DefaultBodyLimit::max(telemetry::MAX_BODY)))
                .route("/v1/markets", get(api::list_markets))
                .route("/v1/markets/{address}", get(api::get_market))
                .route("/v1/markets/{address}/history", get(api::history))
                .route("/v1/markets/{address}/integrity", get(integrity::integrity))
                .route("/v1/markets/{address}/explainer", get(explainer::get_note).post(explainer::request_note))
                .route("/v1/markets/{address}/verify", get(verify::verify))
                .route("/v1/events/{event_id}", get(api::event_markets))
                .route("/v1/quote", get(api::get_quote))
                .route("/v1/positions/{owner}", get(api::positions))
                .route("/v1/balances/{owner}", get(api::balances))
                .route("/v1/pnl/{owner}", get(api::pnl))
                .route("/v1/totals", get(ledger::totals))
                .route("/v1/history/{owner}", get(history::get))
                .route("/v1/feeds", get(api::feeds_live))
                .route("/v1/witnesses", get(api::witnesses))
                .route("/v1/witnesses/{address}", get(api::get_witness))
                .route("/v1/sources", get(api::sources))
                .route("/v1/sources/{host}", get(api::get_source))
                .route("/v1/lookup/metar", get(lookup::metar))
                .route("/v1/stats", get(stats::stats))
                .route("/v1/trades", get(trades::list))
                .route("/v1/badges/{owner}", get(badges::get))
                .route("/v1/tx/claim-badge", post(badges::tx_claim))
                .route("/v1/tx/send", post(relay::send))
                .route("/v1/tx/status", post(relay::status))
                .route("/v1/blockhash", get(relay::blockhash))
                .route("/v1/tx/create-market", post(api::tx_create))
                .route("/v1/tx/tag-market", post(tags::tx_tag_market))
                .route("/v1/tags", get(tags::list_tags))
                .route("/v1/tx/check-volume", post(api::tx_check_volume))
                .route("/v1/tx/open-price", post(api::tx_open_price))
                .route("/v1/tx/open", post(api::tx_open))
                .route("/v1/tx/order", post(api::tx_order))
                .route("/v1/tx/claim", post(api::tx_claim))
                .route("/v1/tx/sets", post(api::tx_sets))
                .route("/v1/tx/observe", post(api::tx_observe))
                .route("/v1/tx/settle", post(api::tx_settle))
                .route("/v1/tx/redeem", post(api::tx_redeem))
                .route("/v1/faucet", post(api::faucet))
                .route("/v1/faucet/log", get(faucet_log::list))
                .route("/v1/faucet/{owner}", get(api::faucet_status))
                .route("/v1/premium/history/{address}", get(x402::premium_history))
                .route("/v1/stream", get(stream::stream))
                .route("/mcp", post(mcp::handle))
                .route("/openapi.json", get(openapi_doc))
                .route("/witness/{index}/identity", get(witness_identity))
                .route("/witness/{index}/attest", post(witness_attest))
                .layer(axum::middleware::from_fn_with_state(st.clone(), limits::admit))
                .layer(headers::cors())
                .with_state(st.clone());
            if let Some(dir) = web_dir {
                let index = dir.join("index.html");
                app = app.fallback_service(tower_http::services::ServeDir::new(dir).fallback(tower_http::services::ServeFile::new(index)));
            }
            // Security headers on the web app and the API. A non-https RPC (a local
            // validator) and PREDICANT_CSP_CONNECT (space-separated) widen connect-src.
            let mut connect = headers::rpc_connect_sources(&cli.rpc);
            connect.extend(std::env::var("PREDICANT_CSP_CONNECT").unwrap_or_default().split_whitespace().map(String::from));
            let app = headers::secure(app, &headers::content_security_policy(&connect));
            let addr: SocketAddr = bind.parse()?;
            tracing::info!("Predicant gateway on http://{addr}");
            let listener = tokio::net::TcpListener::bind(addr).await?;
            axum::serve(listener, app.into_make_service_with_connect_info::<SocketAddr>()).with_graceful_shutdown(async { let _ = tokio::signal::ctrl_c().await; }).await?;
            // Keep the last minute's log lines and events.
            monitor::flush_all(&st).await;
        }
    }
    Ok(())
}

/// The client's address as the witness should count it: the connection's
/// own address, or, behind a proxy, the header that proxy sets (named by
/// `PREDICANT_CLIENT_IP_HEADER`, e.g. `fly-client-ip`; for a list such as
/// `x-forwarded-for`, its last entry). A configured header that is missing
/// or unreadable gives "unknown", which the witness counts as one caller.
fn client_ip(header: Option<&str>, peer: SocketAddr, headers: &axum::http::HeaderMap) -> String {
    match header.filter(|h| !h.is_empty()) {
        None => peer.ip().to_string(),
        Some(h) => headers
            .get(h)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.rsplit(',').next())
            .and_then(|v| v.trim().parse::<std::net::IpAddr>().ok())
            .map(|ip| ip.to_string())
            .unwrap_or_else(|| "unknown".into()),
    }
}

/// Forward a witness request to the witness service running beside the
/// gateway (devnet hosting: several witness keys in one process). Each
/// witness's registered endpoint is https://<host>/witness/<N>. `client` is
/// the caller's address, passed on so the witness can limit each caller.
async fn witness_forward(index: u32, path: &str, client: String, body: Option<axum::body::Bytes>) -> axum::response::Response {
    use axum::response::IntoResponse;
    let Ok(upstream) = std::env::var("PREDICANT_WITNESS_UPSTREAM") else {
        return (axum::http::StatusCode::NOT_FOUND, "no witnesses here").into_response();
    };
    let url = format!("{}/w/{index}/{path}", upstream.trim_end_matches('/'));
    let forwarded_for = client;
    let client = reqwest::Client::new();
    // The witness counts requests per client, and believes this header only
    // from this machine.
    let req = match body {
        Some(b) => client.post(url).header("content-type", "application/json").body(b),
        None => client.get(url),
    }
    .header("x-forwarded-for", forwarded_for);
    match req.timeout(std::time::Duration::from_secs(60)).send().await {
        Ok(r) => {
            let status = axum::http::StatusCode::from_u16(r.status().as_u16()).unwrap_or(axum::http::StatusCode::BAD_GATEWAY);
            let bytes = r.bytes().await.unwrap_or_default();
            (status, [("content-type", "application/json")], bytes).into_response()
        }
        Err(_) => (axum::http::StatusCode::BAD_GATEWAY, "witness unavailable").into_response(),
    }
}

fn forwarded_client(peer: SocketAddr, headers: &axum::http::HeaderMap) -> String {
    client_ip(std::env::var("PREDICANT_CLIENT_IP_HEADER").ok().as_deref(), peer, headers)
}

async fn witness_identity(
    axum::extract::ConnectInfo(peer): axum::extract::ConnectInfo<SocketAddr>,
    headers: axum::http::HeaderMap,
    axum::extract::Path(index): axum::extract::Path<u32>,
) -> axum::response::Response {
    witness_forward(index, "identity", forwarded_client(peer, &headers), None).await
}

async fn witness_attest(
    axum::extract::ConnectInfo(peer): axum::extract::ConnectInfo<SocketAddr>,
    headers: axum::http::HeaderMap,
    axum::extract::Path(index): axum::extract::Path<u32>,
    body: axum::body::Bytes,
) -> axum::response::Response {
    if body.len() > 16 * 1024 {
        use axum::response::IntoResponse;
        return (axum::http::StatusCode::PAYLOAD_TOO_LARGE, "request too large").into_response();
    }
    witness_forward(index, "attest", forwarded_client(peer, &headers), Some(body)).await
}

#[cfg(test)]
mod witness_forward_tests {
    use super::*;

    #[test]
    fn the_witness_is_told_the_client_address() {
        let peer: SocketAddr = "198.51.100.4:5000".parse().unwrap();
        let mut h = axum::http::HeaderMap::new();
        h.insert("fly-client-ip", "203.0.113.9".parse().unwrap());
        h.insert("x-forwarded-for", "1.1.1.1, 203.0.113.10".parse().unwrap());
        assert_eq!(client_ip(None, peer, &h), "198.51.100.4", "no proxy configured: the connection counts, headers don't");
        assert_eq!(client_ip(Some(""), peer, &h), "198.51.100.4");
        assert_eq!(client_ip(Some("fly-client-ip"), peer, &h), "203.0.113.9");
        assert_eq!(client_ip(Some("x-forwarded-for"), peer, &h), "203.0.113.10", "the nearest proxy's entry");
        assert_eq!(client_ip(Some("cf-connecting-ip"), peer, &h), "unknown", "missing header: one shared caller, never this machine");
        h.insert("fly-client-ip", "not an address".parse().unwrap());
        assert_eq!(client_ip(Some("fly-client-ip"), peer, &h), "unknown");
    }
}
