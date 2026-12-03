//! Predicant Gateway: an optional, replaceable server in front of Solana RPC.
//!
//! `serve` runs the indexer and the API on localhost. `reindex` rebuilds the
//! MongoDB cache from the chain. Without MongoDB it still works, from memory.

mod api;
mod explainer;
mod indexer;
mod integrity;
mod mcp;
mod openapi;
mod state;
mod stats;
mod trades;
mod x402;

use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::str::FromStr;
use std::sync::Arc;
use std::time::Instant;

use anchor_lang::prelude::Pubkey;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::State;
use axum::response::IntoResponse;
use axum::routing::{get, post};
use axum::{Json, Router};
use clap::{Parser, Subcommand};
use predicant_sdk::rpc::Rpc;
use tokio::sync::{broadcast, Mutex, RwLock};
use tower_http::cors::CorsLayer;

use state::{AppState, Cache, Config, Shared};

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
    },
    /// Drop the MongoDB cache and rebuild it from the chain.
    Reindex,
}

async fn stream(ws: WebSocketUpgrade, State(st): State<Shared>) -> impl IntoResponse {
    ws.on_upgrade(move |socket| relay(socket, st.stream.subscribe()))
}

async fn relay(mut socket: WebSocket, mut rx: broadcast::Receiver<String>) {
    let hello = serde_json::json!({"type": "hello", "program_id": predicant_sdk::PROGRAM_ID.to_string()}).to_string();
    if socket.send(Message::Text(hello.into())).await.is_err() {
        return;
    }
    loop {
        match rx.recv().await {
            Ok(msg) => {
                if socket.send(Message::Text(msg.into())).await.is_err() {
                    return;
                }
            }
            Err(broadcast::error::RecvError::Lagged(_)) => continue,
            Err(_) => return,
        }
    }
}

async fn openapi_doc() -> Json<serde_json::Value> {
    Json(openapi::document())
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()))
        .init();
    let cli = Cli::parse();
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

    match cli.cmd {
        Cmd::Reindex => {
            let st = Arc::new(AppState {
                cfg: Config { cluster: cli.cluster, collateral_mint, x402_pay_to: None, x402_price: 0, known },
                rpc: Rpc::new(&cli.rpc),
                db: db.clone(),
                cache: RwLock::new(Cache::default()),
                stream: broadcast::channel(16).0,
                faucet: None,
                faucet_last: Mutex::new(HashMap::new()),
                started: Instant::now(),
                x402: None,
                explainer: Default::default(),
            });
            if let Some(db) = &db {
                for c in ["markets", "history", "events"] {
                    db.collection::<mongodb::bson::Document>(c).drop().await?;
                }
            }
            indexer::refresh_accounts(&st).await?;
            let n = indexer::ingest_transactions(&st, true).await?;
            println!("Rebuilt from chain: {} markets, {n} events.", st.cache.read().await.markets.len());
        }
        Cmd::Serve { bind, faucet_keypair, x402_pay_to, x402_price, x402_fee_payer, web_dir } => {
            let faucet = faucet_keypair.map(|p| predicant_sdk::tx::load_keypair(&p)).transpose().map_err(|e| anyhow::anyhow!(e))?;
            let fee_payer = x402_fee_payer.map(|p| predicant_sdk::tx::load_keypair(&p)).transpose().map_err(|e| anyhow::anyhow!(e))?;
            let pay_to = x402_pay_to.as_deref().map(Pubkey::from_str).transpose()?;
            let st: Shared = Arc::new(AppState {
                cfg: Config { cluster: cli.cluster, collateral_mint, x402_pay_to: pay_to, x402_price, known },
                rpc: Rpc::new(&cli.rpc),
                db,
                cache: RwLock::new(Cache::default()),
                stream: broadcast::channel(1024).0,
                faucet,
                faucet_last: Mutex::new(HashMap::new()),
                started: Instant::now(),
                x402: pay_to.map(|_| x402::X402 { fee_payer, used: Mutex::new(Default::default()) }),
                explainer: Default::default(),
            });
            let loaded = indexer::load_from_mongo(&st).await.unwrap_or(0);
            if let Err(e) = indexer::refresh_registry(&st).await {
                tracing::warn!("initial registry refresh failed: {e:#}");
            }
            if let Err(e) = indexer::refresh_accounts(&st).await {
                tracing::warn!("initial refresh failed: {e:#}");
            }
            // History: replay the chain at start (cheap for a young program); Mongo only speeds it up.
            match indexer::ingest_transactions(&st, true).await {
                Ok(n) => tracing::info!("indexed {n} events from chain ({loaded} history points from cache)"),
                Err(e) => tracing::warn!("initial ingest failed: {e:#}"),
            }
            tokio::spawn(indexer::run(st.clone()));

            let mut app = Router::new()
                .route("/v1/health", get(api::health))
                .route("/v1/markets", get(api::list_markets))
                .route("/v1/markets/{address}", get(api::get_market))
                .route("/v1/markets/{address}/history", get(api::history))
                .route("/v1/markets/{address}/integrity", get(integrity::integrity))
                .route("/v1/markets/{address}/explainer", get(explainer::get_note).post(explainer::request_note))
                .route("/v1/events/{event_id}", get(api::event_markets))
                .route("/v1/quote", get(api::get_quote))
                .route("/v1/positions/{owner}", get(api::positions))
                .route("/v1/pnl/{owner}", get(api::pnl))
                .route("/v1/feeds", get(api::feeds_live))
                .route("/v1/witnesses", get(api::witnesses))
                .route("/v1/witnesses/{address}", get(api::get_witness))
                .route("/v1/sources", get(api::sources))
                .route("/v1/sources/{host}", get(api::get_source))
                .route("/v1/stats", get(stats::stats))
                .route("/v1/trades", get(trades::list))
                .route("/v1/tx/create-market", post(api::tx_create))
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
                .route("/v1/faucet/{owner}", get(api::faucet_status))
                .route("/v1/premium/history/{address}", get(x402::premium_history))
                .route("/v1/stream", get(stream))
                .route("/mcp", post(mcp::handle))
                .route("/openapi.json", get(openapi_doc))
                .route("/witness/{index}/identity", get(witness_identity))
                .route("/witness/{index}/attest", post(witness_attest))
                .layer(CorsLayer::permissive().expose_headers([
                    axum::http::HeaderName::from_static("payment-required"),
                    axum::http::HeaderName::from_static("payment-response"),
                ]))
                .with_state(st);
            if let Some(dir) = web_dir {
                let index = dir.join("index.html");
                app = app.fallback_service(tower_http::services::ServeDir::new(dir).fallback(tower_http::services::ServeFile::new(index)));
            }
            let addr: SocketAddr = bind.parse()?;
            tracing::info!("Predicant gateway on http://{addr}");
            let listener = tokio::net::TcpListener::bind(addr).await?;
            axum::serve(listener, app).with_graceful_shutdown(async { let _ = tokio::signal::ctrl_c().await; }).await?;
        }
    }
    Ok(())
}

/// Forward a witness request to the witness service running beside the
/// gateway (devnet hosting: several witness keys in one process). Each
/// witness's registered endpoint is https://<host>/witness/<N>.
async fn witness_forward(index: u32, path: &str, body: Option<axum::body::Bytes>) -> axum::response::Response {
    use axum::response::IntoResponse;
    let Ok(upstream) = std::env::var("PREDICANT_WITNESS_UPSTREAM") else {
        return (axum::http::StatusCode::NOT_FOUND, "no witnesses here").into_response();
    };
    let url = format!("{}/w/{index}/{path}", upstream.trim_end_matches('/'));
    let client = reqwest::Client::new();
    let req = match body {
        Some(b) => client.post(url).header("content-type", "application/json").body(b),
        None => client.get(url),
    };
    match req.timeout(std::time::Duration::from_secs(60)).send().await {
        Ok(r) => {
            let status = axum::http::StatusCode::from_u16(r.status().as_u16()).unwrap_or(axum::http::StatusCode::BAD_GATEWAY);
            let bytes = r.bytes().await.unwrap_or_default();
            (status, [("content-type", "application/json")], bytes).into_response()
        }
        Err(_) => (axum::http::StatusCode::BAD_GATEWAY, "witness unavailable").into_response(),
    }
}

async fn witness_identity(axum::extract::Path(index): axum::extract::Path<u32>) -> axum::response::Response {
    witness_forward(index, "identity", None).await
}

async fn witness_attest(axum::extract::Path(index): axum::extract::Path<u32>, body: axum::body::Bytes) -> axum::response::Response {
    if body.len() > 16 * 1024 {
        use axum::response::IntoResponse;
        return (axum::http::StatusCode::PAYLOAD_TOO_LARGE, "request too large").into_response();
    }
    witness_forward(index, "attest", Some(body)).await
}
