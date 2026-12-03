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
//!
//! **Never run the same key in two places at once.** The one-statement-per-
//! second rule is kept by this process; two processes (or two machines) with
//! one key can each sign a different statement about the same URL, check and
//! second, and that is equivocation the key's stake is slashed for. On one
//! machine the service takes an exclusive lock per key in
//! `$PREDICANT_WITNESS_STATE_DIR` (default `~/.local/state/predicant-witness`,
//! one `<address>.lock` file each) and refuses to start if another instance
//! holds it; nothing can enforce this across machines, so don't copy a key.

mod fetch;

use std::collections::HashMap;
use std::fs::{File, OpenOptions};
use std::net::SocketAddr;
use std::path::{Path as FsPath, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{bail, Context, Result};
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use clap::Parser;
use futures::future::{BoxFuture, FutureExt};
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
    /// A SOCKS5 proxy (e.g. a local WARP tunnel, socks5://127.0.0.1:40000) to
    /// retry through when a direct fetch is blocked or fails.
    #[arg(long, env = "PREDICANT_WITNESS_FALLBACK_PROXY")]
    fallback_proxy: Option<String>,
    /// Print this witness's address and exit.
    #[arg(long)]
    address: bool,
}

/// One witness key. Several can share a process (one devnet server); each
/// fetches for itself and keeps its own one-statement-per-second rule.
struct Signer {
    key: SigningKey,
    address: [u8; 20],
    /// The last second each (url, check) was fetched and signed at.
    last_second: Mutex<HashMap<[u8; 32], Arc<Mutex<i64>>>>,
}

struct App {
    signers: Vec<Signer>,
    name: String,
    fallback_proxy: Option<String>,
    /// The last fetch time per host (politeness: at most one per second).
    host_last: Mutex<HashMap<String, Arc<Mutex<tokio::time::Instant>>>>,
    global: Semaphore,
    /// How pages are fetched (the real fetcher, or a stand-in in tests).
    fetcher: Fetcher,
}

/// Fetch a URL, directly or through a proxy.
type Fetcher = Arc<dyn Fn(String, Option<String>) -> BoxFuture<'static, Result<fetch::Fetched, fetch::FetchError>> + Send + Sync>;

fn real_fetcher() -> Fetcher {
    Arc::new(|url, proxy| {
        async move { fetch::fetch(&url, MAX_BODY_BYTES, Duration::from_secs(15), proxy.as_deref()).await }.boxed()
    })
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

/// How long to wait for the wall clock to pass a second already signed in
/// before giving up (it only takes this long if the clock went backwards).
const MAX_CLOCK_WAIT: Duration = Duration::from_secs(5);

/// Wait until the wall clock reads a second later than `after`, and return
/// that second. Statements are never dated ahead of the real time, so the last
/// second signed in never runs ahead of the clock either.
async fn second_after(after: i64) -> Option<i64> {
    let start = tokio::time::Instant::now();
    loop {
        let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
        let secs = now.as_secs() as i64;
        if secs > after {
            return Some(secs);
        }
        if start.elapsed() > MAX_CLOCK_WAIT {
            return None;
        }
        // Sleep to just past the next second boundary.
        let to_next = Duration::from_nanos(1_000_000_000 - u64::from(now.subsec_nanos())) + Duration::from_millis(5);
        tokio::time::sleep(to_next).await;
    }
}

/// Entries older than this are dropped from the per-host and per-(url, check)
/// maps. Far longer than any wait or request, so a second that might still be
/// signed in is never forgotten.
const FORGET_AFTER_SECS: i64 = 600;

/// Drop per-(url, check) seconds and per-host times nobody is using and that
/// are older than FORGET_AFTER_SECS.
async fn prune(app: &App) {
    let cutoff = now_secs() - FORGET_AFTER_SECS;
    for s in &app.signers {
        // Holding the map lock, a count of 1 means no request holds the entry
        // or can pick it up until we are done.
        s.last_second.lock().await.retain(|_, v| {
            Arc::strong_count(v) > 1 || v.try_lock().map(|last| *last >= cutoff).unwrap_or(true)
        });
    }
    let old = Duration::from_secs(FORGET_AFTER_SECS as u64);
    app.host_last.lock().await.retain(|_, v| {
        Arc::strong_count(v) > 1 || v.try_lock().map(|last| last.elapsed() < old).unwrap_or(true)
    });
}

/// Take an exclusive lock on `<dir>/<address>.lock` for each key, so a second
/// instance with the same key on this machine refuses to start. The locks are
/// held for as long as the returned files are open (the whole process).
fn lock_keys(dir: &FsPath, addresses: &[String]) -> Result<Vec<File>> {
    std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    let mut held = Vec::new();
    for a in addresses {
        let path = dir.join(format!("{a}.lock"));
        let mut f = OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(&path)
            .with_context(|| format!("opening {}", path.display()))?;
        match f.try_lock() {
            Ok(()) => {}
            Err(std::fs::TryLockError::WouldBlock) => bail!(
                "witness {a} is already running here (lock {} is held): never run one key twice",
                path.display()
            ),
            Err(std::fs::TryLockError::Error(e)) => return Err(e).with_context(|| format!("locking {}", path.display())),
        }
        use std::io::Write;
        f.set_len(0)?;
        let _ = writeln!(f, "{}", std::process::id());
        held.push(f);
    }
    Ok(held)
}

fn state_dir() -> PathBuf {
    if let Some(d) = std::env::var_os("PREDICANT_WITNESS_STATE_DIR").filter(|d| !d.is_empty()) {
        return PathBuf::from(d);
    }
    match std::env::var_os("HOME").filter(|h| !h.is_empty()) {
        Some(h) => PathBuf::from(h).join(".local/state/predicant-witness"),
        None => std::env::temp_dir().join("predicant-witness"),
    }
}

fn err(status: StatusCode, msg: impl Into<String>) -> (StatusCode, Json<Value>) {
    (status, Json(json!({"error": msg.into()})))
}

async fn identity_all(State(app): State<Arc<App>>) -> Json<Value> {
    let list: Vec<Value> = app
        .signers
        .iter()
        .enumerate()
        .map(|(i, s)| json!({"index": i + 1, "address": witness::address_hex(&s.address), "path": format!("/w/{}", i + 1)}))
        .collect();
    Json(json!({"name": app.name, "version": env!("CARGO_PKG_VERSION"), "witnesses": list}))
}

async fn identity(State(app): State<Arc<App>>, Path(i): Path<usize>) -> (StatusCode, Json<Value>) {
    let Some(s) = i.checked_sub(1).and_then(|i| app.signers.get(i)) else {
        return err(StatusCode::NOT_FOUND, "no such witness");
    };
    (StatusCode::OK, Json(json!({
        "address": witness::address_hex(&s.address),
        "name": format!("{} #{i}", app.name),
        "version": env!("CARGO_PKG_VERSION"),
        "statement_domain": String::from_utf8_lossy(WebStatement::DOMAIN),
        "check_spec": 1,
    })))
}

async fn attest_first(State(app): State<Arc<App>>, Json(req): Json<AttestReq>) -> (StatusCode, Json<Value>) {
    let (status, v) = attest_with(app, 1, req).await;
    (status, Json(v))
}

async fn attest(State(app): State<Arc<App>>, Path(i): Path<usize>, Json(req): Json<AttestReq>) -> (StatusCode, Json<Value>) {
    let (status, v) = attest_with(app, i, req).await;
    (status, Json(v))
}

fn refuse(status: StatusCode, msg: impl Into<String>) -> (StatusCode, Value) {
    (status, json!({"error": msg.into()}))
}

async fn attest_with(app: Arc<App>, index: usize, req: AttestReq) -> (StatusCode, Value) {
    let Some(signer) = index.checked_sub(1).and_then(|i| app.signers.get(i)) else {
        return refuse(StatusCode::NOT_FOUND, "no such witness");
    };
    let check: WebCheck = match view::check_from_json(&req.check) {
        Ok(c) => c,
        Err(e) => return refuse(StatusCode::BAD_REQUEST, format!("check: {e}")),
    };
    if req.url.len() > 200 {
        return refuse(StatusCode::BAD_REQUEST, "url longer than 200 bytes");
    }
    let host = match fetch::check_url(&req.url) {
        Ok((_, h)) => h,
        Err(fetch::FetchError::Refused(m) | fetch::FetchError::Failed(m)) => return refuse(StatusCode::BAD_REQUEST, m),
    };
    let Ok(_permit) = app.global.acquire().await else {
        return refuse(StatusCode::SERVICE_UNAVAILABLE, "shutting down");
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
    let slot_lock = signer.last_second.lock().await.entry(digest).or_insert_with(|| Arc::new(Mutex::new(0))).clone();
    let mut last = slot_lock.lock().await;
    // Start in a later second than the last one signed for this URL and
    // check: the answer then finishes in a later second too.
    if second_after(*last).await.is_none() {
        return refuse(StatusCode::SERVICE_UNAVAILABLE, "the clock went backwards; try again shortly");
    }

    let attempt = |proxy: Option<String>| {
        let fut = (app.fetcher)(req.url.clone(), proxy);
        async move {
            match fut.await {
                Ok(f) => Ok((f.status, f.content_type, f.body, None)),
                Err(fetch::FetchError::Refused(m)) => Err(m),
                Err(fetch::FetchError::Failed(m)) => Ok((0u16, None, Vec::new(), Some(m))),
            }
        }
    };
    let mut via = "direct";
    let (mut status, mut content_type, mut body, mut failure) = match attempt(None).await {
        Ok(r) => r,
        Err(m) => return refuse(StatusCode::BAD_REQUEST, m),
    };
    // The statement is dated when the answer finished arriving, never when
    // the request started: a source that holds its answer back can't get
    // later content signed with an earlier time.
    let mut fetched_at = now_secs();
    // Blocked or unreachable from here: try once more by the fallback route.
    // Only the attempt that is signed counts, dated when it finished.
    if (failure.is_some() || fetch::looks_blocked(status)) && app.fallback_proxy.is_some() {
        if let Ok(r) = attempt(app.fallback_proxy.clone()).await {
            if r.3.is_none() {
                (status, content_type, body, failure) = r;
                fetched_at = now_secs();
                via = "fallback";
            }
        }
    }
    if fetched_at <= *last {
        // Only if the wall clock went backwards during the fetch.
        return refuse(StatusCode::SERVICE_UNAVAILABLE, "the clock went backwards; try again shortly");
    }
    *last = fetched_at;
    // Checking a 2 MB page is CPU work: keep it off the async workers.
    let eval_check = check.clone();
    let evaluated = tokio::task::spawn_blocking(move || {
        let outcome = match &failure {
            Some(m) => predicant_sdk::check::Outcome { result: web_result::FETCH_FAILED, extracted: String::new(), reason: m.clone() },
            None => evaluate(&eval_check, status, content_type.as_deref(), &body),
        };
        let content_sha256: [u8; 32] = Sha256::digest(&body).into();
        (outcome, content_sha256)
    })
    .await;
    let Ok((outcome, content_sha256)) = evaluated else {
        drop(last);
        tracing::error!(witness = index, host, "check engine failed");
        return refuse(StatusCode::INTERNAL_SERVER_ERROR, "the check could not be applied");
    };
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
    let signature = witness::sign_statement(&signer.key, &statement);
    drop(last);
    tracing::info!(witness = index, host, fetched_at, status, result = outcome.result, "attested");
    (
        StatusCode::OK,
        json!({
            "address": witness::address_hex(&signer.address),
            "via": via,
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
        }),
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
    // One key (PREDICANT_WITNESS_KEY) or several (PREDICANT_WITNESS_KEYS, comma-separated).
    let raw = std::env::var("PREDICANT_WITNESS_KEYS")
        .or_else(|_| std::env::var("PREDICANT_WITNESS_KEY"))
        .context("set PREDICANT_WITNESS_KEY or PREDICANT_WITNESS_KEYS (use `secret exec`)")?;
    let mut signers = Vec::new();
    for (i, part) in raw.split(',').map(str::trim).filter(|p| !p.is_empty()).enumerate() {
        let bytes = hex::decode(part.trim_start_matches("0x")).with_context(|| format!("witness key {} must be hex", i + 1))?;
        let key = SigningKey::from_slice(&bytes).with_context(|| format!("witness key {} is not a secp256k1 key", i + 1))?;
        let address = witness::address_of(key.verifying_key());
        signers.push(Signer { key, address, last_second: Mutex::new(HashMap::new()) });
    }
    std::env::remove_var("PREDICANT_WITNESS_KEYS");
    std::env::remove_var("PREDICANT_WITNESS_KEY");
    if signers.is_empty() {
        bail!("no witness keys given");
    }
    if cli.address {
        for (i, s) in signers.iter().enumerate() {
            println!("{}  /w/{}", witness::address_hex(&s.address), i + 1);
        }
        return Ok(());
    }
    if !cli.bind.ip().is_loopback() && !cli.public {
        bail!("refusing to listen on {} without --public", cli.bind);
    }
    let addresses: Vec<String> = signers.iter().map(|s| witness::address_hex(&s.address)).collect();
    let dir = state_dir();
    let _locks = lock_keys(&dir, &addresses)?;
    // Never sign within the second the previous process might have signed in.
    tokio::time::sleep(Duration::from_millis(1_100)).await;
    let app = Arc::new(App {
        signers,
        name: cli.name,
        fallback_proxy: cli.fallback_proxy.filter(|p| p.starts_with("socks5://")),
        host_last: Mutex::new(HashMap::new()),
        global: Semaphore::new(16),
        fetcher: real_fetcher(),
    });
    {
        let app = app.clone();
        tokio::spawn(async move {
            let mut tick = tokio::time::interval(Duration::from_secs(60));
            loop {
                tick.tick().await;
                prune(&app).await;
            }
        });
    }
    let router = Router::new()
        .route("/identity", get(identity_all))
        .route("/health", get(|| async { "ok" }))
        .route("/attest", post(attest_first))
        .route("/w/{index}/identity", get(identity))
        .route("/w/{index}/attest", post(attest))
        .with_state(app);
    let listener = tokio::net::TcpListener::bind(cli.bind).await?;
    tracing::info!(witnesses = ?addresses, bind = %cli.bind, locks = %dir.display(), "witness listening");
    axum::serve(listener, router).with_graceful_shutdown(async { let _ = tokio::signal::ctrl_c().await; }).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app_with_one_signer() -> App {
        app_with(slow_page(Duration::ZERO, Arc::default()))
    }

    fn app_with(fetcher: Fetcher) -> App {
        let key = SigningKey::from_slice(&[7u8; 32]).unwrap();
        let address = witness::address_of(key.verifying_key());
        App {
            signers: vec![Signer { key, address, last_second: Mutex::new(HashMap::new()) }],
            name: "t".into(),
            fallback_proxy: None,
            host_last: Mutex::new(HashMap::new()),
            global: Semaphore::new(1),
            fetcher,
        }
    }

    /// A stand-in fetcher: answers "hello" after `delay`, counting calls.
    fn slow_page(delay: Duration, calls: Arc<std::sync::atomic::AtomicUsize>) -> Fetcher {
        Arc::new(move |_url, _proxy| {
            calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            async move {
                tokio::time::sleep(delay).await;
                Ok(fetch::Fetched { status: 200, content_type: Some("text/plain".into()), body: b"hello".to_vec() })
            }
            .boxed()
        })
    }

    fn req(url: &str) -> AttestReq {
        let check = WebCheck::TextContains { text: "hello".into(), marker: "hello".into(), visible: false, case_insensitive: false };
        AttestReq { url: url.into(), check: view::check_json(&check) }
    }

    #[tokio::test]
    async fn fetched_at_is_when_the_answer_finished() {
        let app = Arc::new(app_with(slow_page(Duration::from_millis(2_100), Arc::default())));
        let started = now_secs();
        let (status, v) = attest_with(app.clone(), 1, req("https://slow.example.org/page")).await;
        assert_eq!(status, StatusCode::OK, "{v}");
        let t = v["statement"]["fetched_at"].as_i64().unwrap();
        assert!(t >= started + 2, "signed {t}, request started {started}: the time must be when the answer arrived");
        assert!(t <= now_secs(), "never ahead of the clock");
        // The signature covers that time.
        let statement = WebStatement {
            version: 2,
            url: "https://slow.example.org/page".into(),
            check: view::check_from_json(&req("x").check).unwrap(),
            fetched_at: t,
            http_status: 200,
            content_sha256: Sha256::digest(b"hello").into(),
            extracted: v["statement"]["extracted"].as_str().unwrap().into(),
            result: v["statement"]["result"].as_u64().unwrap() as u8,
        };
        let sig: [u8; 65] = hex::decode(v["signature"].as_str().unwrap().trim_start_matches("0x")).unwrap().try_into().unwrap();
        assert_eq!(witness::recover(&witness::statement_digest(&statement), &sig), Some(app.signers[0].address));
    }

    #[tokio::test]
    async fn one_url_and_check_never_share_a_signed_second() {
        let app = Arc::new(app_with_one_signer());
        let mut seen = Vec::new();
        for _ in 0..3 {
            let (status, v) = attest_with(app.clone(), 1, req("https://fast.example.org/page")).await;
            assert_eq!(status, StatusCode::OK, "{v}");
            seen.push(v["statement"]["fetched_at"].as_i64().unwrap());
        }
        assert!(seen.windows(2).all(|w| w[1] > w[0]), "{seen:?}");
    }

    #[tokio::test]
    async fn second_after_never_runs_ahead_of_the_clock() {
        let now = now_secs();
        let t = second_after(now).await.unwrap();
        assert!(t > now);
        assert!(t <= now_secs(), "the chosen second has been reached by the wall clock");
        let past = second_after(now - 10).await.unwrap();
        assert!(past >= now && past <= now_secs(), "a second already passed returns at once");
    }

    #[tokio::test]
    async fn prune_forgets_only_old_unused_entries() {
        let app = app_with_one_signer();
        let now = now_secs();
        let held = Arc::new(Mutex::new(0i64));
        {
            let mut m = app.signers[0].last_second.lock().await;
            m.insert([1; 32], Arc::new(Mutex::new(0))); // old: forgotten
            m.insert([2; 32], Arc::new(Mutex::new(now - 30))); // recent: kept
            m.insert([3; 32], held.clone()); // old but in use: kept
            m.insert([4; 32], Arc::new(Mutex::new(now - FORGET_AFTER_SECS - 1))); // just past: forgotten
        }
        {
            let mut h = app.host_last.lock().await;
            h.insert("new.example".into(), Arc::new(Mutex::new(tokio::time::Instant::now())));
            let old = tokio::time::Instant::now().checked_sub(Duration::from_secs(FORGET_AFTER_SECS as u64 + 5));
            if let Some(old) = old {
                h.insert("old.example".into(), Arc::new(Mutex::new(old)));
            }
        }
        prune(&app).await;
        let m = app.signers[0].last_second.lock().await;
        let mut keys: Vec<u8> = m.keys().map(|k| k[0]).collect();
        keys.sort();
        assert_eq!(keys, vec![2, 3]);
        let h = app.host_last.lock().await;
        assert!(h.contains_key("new.example") && !h.contains_key("old.example"));
        drop(held);
    }

    #[test]
    fn one_key_cannot_be_locked_twice() {
        let dir = std::env::temp_dir().join(format!("predicant-witness-lock-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let a = vec!["0xaa".to_string(), "0xbb".to_string()];
        let held = lock_keys(&dir, &a).unwrap();
        let e = lock_keys(&dir, &a[1..]).unwrap_err().to_string();
        assert!(e.contains("already running"), "{e}");
        assert!(lock_keys(&dir, &["0xcc".to_string()]).is_ok(), "other keys are free");
        assert_eq!(std::fs::read_to_string(dir.join("0xaa.lock")).unwrap().trim(), std::process::id().to_string());
        drop(held);
        assert!(lock_keys(&dir, &a).is_ok(), "released when the holder exits");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
