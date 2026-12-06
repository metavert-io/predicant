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
mod stats;

use std::collections::HashMap;
use std::fs::{File, OpenOptions};
use std::net::SocketAddr;
use std::path::{Path as FsPath, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{bail, Context, Result};
use axum::extract::{ConnectInfo, Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::routing::{get, post};
use axum::{Json, Router};
use clap::Parser;
use futures::future::{BoxFuture, FutureExt, Shared};
use k256::ecdsa::SigningKey;
use predicant_sdk::check::{evaluate, MAX_BODY_BYTES};
use predicant_sdk::{view, web_result, witness, WebCheck, WebStatement};
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use tokio::sync::{Mutex, Semaphore, SemaphorePermit};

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
    /// A CoinGecko API key (a free Demo key) sent to api.coingecko.com only,
    /// in a header: it raises the rate limit without changing the signed URL.
    #[arg(long, env = "PREDICANT_WITNESS_COINGECKO_KEY", hide_env_values = true)]
    coingecko_key: Option<String>,
    /// A paid CoinGecko API key. When set (it wins over the Demo key), requests
    /// for api.coingecko.com go to pro-api.coingecko.com with it: same answers,
    /// a higher rate limit, and the signed URL is still the rule's.
    #[arg(long, env = "PREDICANT_WITNESS_COINGECKO_PRO_KEY", hide_env_values = true)]
    coingecko_pro_key: Option<String>,
    /// Hosts that need more than a second between fetches, as host=milliseconds
    /// pairs separated by commas.
    #[arg(long, env = "PREDICANT_WITNESS_HOST_GAPS", default_value = "api.coingecko.com=2000")]
    host_gaps: String,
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
    /// The last fetch time per host (politeness: at most one per second, or
    /// the host's own gap from `host_gaps`).
    host_last: Mutex<HashMap<String, Arc<Mutex<tokio::time::Instant>>>>,
    host_gaps: HashMap<String, Duration>,
    limits: Limits,
    /// Fetches running at once (`limits.active`).
    slots: Semaphore,
    /// Of those, the ones callers from elsewhere may hold (`limits.public_active`).
    public_slots: Semaphore,
    admission: std::sync::Mutex<Admission>,
    /// How pages are fetched (the real fetcher, or a stand-in in tests).
    fetcher: Fetcher,
    /// What the health report says about attesting and the source hosts.
    stats: Arc<std::sync::Mutex<stats::Stats>>,
}

impl App {
    /// The least time between two fetches from `host`.
    fn host_gap(&self, host: &str) -> Duration {
        self.host_gaps.get(&host.to_ascii_lowercase()).copied().unwrap_or(Duration::from_secs(1))
    }

    fn stats(&self) -> std::sync::MutexGuard<'_, stats::Stats> {
        self.stats.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Witness `index` refused or failed a request: counted for the health report.
    fn refused(&self, index: usize, reason: &str, answer: &(StatusCode, Value), local: bool) {
        let detail = answer.1["error"].as_str().unwrap_or_default();
        self.stats().refused(index, reason, detail, now_secs());
        predicant_sdk::health::count("refused", reason);
        // Strangers are told "busy" routinely; this machine's own keeper being refused is worth a record.
        if local {
            predicant_sdk::health::event("witness_refused", predicant_sdk::health::Level::Warn,
                &format!("Witness {index} refused this machine's own request ({reason}): {detail}"), None, Some(json!({"witness": index, "reason": reason})));
        }
    }
}

/// How much the service takes on. Anyone can ask a witness, so it answers
/// "busy" at once rather than queueing without end.
#[derive(Clone, Copy, Debug)]
struct Limits {
    /// Fetches running at once.
    active: usize,
    /// Of those, the most that callers from elsewhere may hold; the rest are
    /// kept for this machine (the keeper).
    public_active: usize,
    /// Callers from elsewhere waiting for a slot; past this the answer is 503.
    queue: usize,
    /// Requests in flight per caller (an IPv4 address or an IPv6 /64); past this 429.
    per_caller: usize,
    /// Different requests (witness and check) in flight for one URL from
    /// elsewhere; past this 429. The same request is shared, not counted.
    per_url: usize,
    /// The longest a caller from elsewhere waits for its turn at a source host
    /// (one fetch a second per host); past this 503.
    host_wait: Duration,
    /// The same for this machine's own requests.
    local_host_wait: Duration,
}

impl Limits {
    fn for_signers(n: usize) -> Self {
        Limits {
            active: 16,
            public_active: 12,
            queue: 32,
            per_caller: 8,
            per_url: (2 * n).max(8),
            host_wait: Duration::from_secs(10),
            local_host_wait: Duration::from_secs(40),
        }
    }
}

/// Who is asking. Requests from this machine without a forwarded address are
/// the operator's own (the keeper); everything the gateway forwards carries
/// the client's address and counts against it.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum Caller {
    Local,
    Remote(String),
}

/// The caller of a request that arrived from `peer`. `X-Forwarded-For` is
/// believed only from this machine (the gateway beside the witness sets it);
/// from anywhere else the connection's own address counts.
fn caller_of(peer: SocketAddr, headers: &HeaderMap) -> Caller {
    if !peer.ip().is_loopback() {
        return Caller::Remote(caller_key(peer.ip()));
    }
    match headers.get("x-forwarded-for") {
        None => Caller::Local,
        Some(v) => {
            // The nearest proxy's entry is the last one.
            let last = v.to_str().ok().and_then(|s| s.rsplit(',').next()).map(str::trim).unwrap_or("");
            Caller::Remote(last.parse::<std::net::IpAddr>().map(caller_key).unwrap_or_else(|_| "unknown".into()))
        }
    }
}

/// One key per IPv4 address, and per IPv6 /64 (one customer's usual share).
fn caller_key(ip: std::net::IpAddr) -> String {
    match ip {
        std::net::IpAddr::V4(v4) => v4.to_string(),
        std::net::IpAddr::V6(v6) => match v6.to_ipv4_mapped() {
            Some(v4) => v4.to_string(),
            None => {
                let s = v6.segments();
                format!("{:x}:{:x}:{:x}:{:x}::/64", s[0], s[1], s[2], s[3])
            }
        },
    }
}

/// A request's answer, shared by everyone who asked the same thing meanwhile.
type Answer = Shared<BoxFuture<'static, (StatusCode, Value)>>;

/// Requests in flight, counted per caller and per URL.
#[derive(Default)]
struct Admission {
    per_caller: HashMap<String, usize>,
    per_url: HashMap<String, usize>,
    /// (witness index, digest of URL and check) to the answer being worked on.
    in_flight: HashMap<(usize, [u8; 32]), Answer>,
    /// Callers from elsewhere waiting for a slot.
    waiting: usize,
}

fn count_down(map: &mut HashMap<String, usize>, key: &str) {
    if let Some(n) = map.get_mut(key) {
        *n -= 1;
        if *n == 0 {
            map.remove(key);
        }
    }
}

/// Holds a caller's place while its request is in flight.
struct CallerTicket {
    app: Arc<App>,
    who: String,
}

impl Drop for CallerTicket {
    fn drop(&mut self) {
        let mut a = self.app.admission.lock().unwrap_or_else(|e| e.into_inner());
        count_down(&mut a.per_caller, &self.who);
    }
}

/// Clears a request's in-flight entry when its work ends, however it ends.
struct InFlight {
    app: Arc<App>,
    key: (usize, [u8; 32]),
    url: String,
}

impl Drop for InFlight {
    fn drop(&mut self) {
        let mut a = self.app.admission.lock().unwrap_or_else(|e| e.into_inner());
        a.in_flight.remove(&self.key);
        count_down(&mut a.per_url, &self.url);
    }
}

/// Counts a caller from elsewhere in the queue while it waits.
struct Waiting<'a>(&'a App);

impl Drop for Waiting<'_> {
    fn drop(&mut self) {
        let mut a = self.0.admission.lock().unwrap_or_else(|e| e.into_inner());
        a.waiting = a.waiting.saturating_sub(1);
    }
}

/// Fetch a URL, directly or through a proxy.
type Fetcher = Arc<dyn Fn(String, Option<String>) -> BoxFuture<'static, Result<fetch::Fetched, fetch::FetchError>> + Send + Sync>;

fn real_fetcher(coingecko_key: Option<fetch::CoinGeckoKey>) -> Fetcher {
    Arc::new(move |url, proxy| {
        let (target, headers) = match fetch::check_url(&url) {
            Ok((u, host)) => (fetch::request_url(&u, coingecko_key.as_ref()), fetch::source_headers(&host, coingecko_key.as_ref())),
            Err(_) => (url.clone(), vec![]), // fetch refuses it with the reason
        };
        async move { fetch::fetch(&target, MAX_BODY_BYTES, Duration::from_secs(15), proxy.as_deref(), &headers).await }.boxed()
    })
}

/// The CoinGecko key to use: a paid one if set, else a Demo one, else none.
fn coingecko_key_of(pro: Option<String>, demo: Option<String>) -> Option<fetch::CoinGeckoKey> {
    let set = |k: Option<String>| k.map(|k| k.trim().to_string()).filter(|k| !k.is_empty());
    set(pro).map(fetch::CoinGeckoKey::Pro).or_else(|| set(demo).map(fetch::CoinGeckoKey::Demo))
}

/// `host=milliseconds,...` (bad entries are skipped with a warning).
fn parse_host_gaps(raw: &str) -> HashMap<String, Duration> {
    let mut out = HashMap::new();
    for part in raw.split(',').map(str::trim).filter(|p| !p.is_empty()) {
        match part.split_once('=').and_then(|(h, ms)| Some((h.trim().to_ascii_lowercase(), ms.trim().parse::<u64>().ok()?))) {
            Some((h, ms)) if !h.is_empty() && (1..=60_000).contains(&ms) => {
                out.insert(h, Duration::from_millis(ms));
            }
            _ => tracing::warn!(entry = part, "ignoring a host gap that isn't host=milliseconds"),
        }
    }
    out
}

/// A source said 429: give it this long before anyone here asks it again.
const RETRY_WAIT_DEFAULT_SECS: u64 = 3;
const RETRY_WAIT_MOST_SECS: u64 = 6;
/// Retry only while the caller's answer can still be on time (the SDK waits 45 s).
const RETRY_BUDGET: Duration = Duration::from_secs(12);
const FALLBACK_RETRY_BUDGET: Duration = Duration::from_secs(26);

/// Push `host`'s next turn to at least `until`, so the other keys wait too.
async fn hold_host(app: &App, host: &str, until: tokio::time::Instant) {
    let entry = app.host_last.lock().await.get(host).cloned();
    if let Some(e) = entry {
        let mut next = e.lock().await;
        if *next < until {
            *next = until;
        }
    }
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

async fn attest_first(
    State(app): State<Arc<App>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(req): Json<AttestReq>,
) -> (StatusCode, Json<Value>) {
    let (status, v) = admit(app, caller_of(peer, &headers), 1, req).await;
    (status, Json(v))
}

async fn attest(
    State(app): State<Arc<App>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Path(i): Path<usize>,
    Json(req): Json<AttestReq>,
) -> (StatusCode, Json<Value>) {
    let (status, v) = admit(app, caller_of(peer, &headers), i, req).await;
    (status, Json(v))
}

fn refuse(status: StatusCode, msg: impl Into<String>) -> (StatusCode, Value) {
    (status, json!({"error": msg.into()}))
}

/// A request that passed its checks.
struct Job {
    index: usize,
    url: String,
    check: WebCheck,
    host: String,
    /// sha256(url, check): one statement per (url, check, second).
    digest: [u8; 32],
}

fn validate(app: &App, index: usize, req: AttestReq) -> Result<Job, (StatusCode, Value)> {
    if index.checked_sub(1).and_then(|i| app.signers.get(i)).is_none() {
        return Err(refuse(StatusCode::NOT_FOUND, "no such witness"));
    }
    let check: WebCheck = view::check_from_json(&req.check).map_err(|e| refuse(StatusCode::BAD_REQUEST, format!("check: {e}")))?;
    if req.url.len() > 200 {
        return Err(refuse(StatusCode::BAD_REQUEST, "url longer than 200 bytes"));
    }
    let host = match fetch::check_url(&req.url) {
        Ok((_, h)) => h,
        Err(fetch::FetchError::Refused(m) | fetch::FetchError::Failed(m)) => return Err(refuse(StatusCode::BAD_REQUEST, m)),
    };
    let digest = {
        let check_bytes = anchor_lang::prelude::borsh::to_vec(&check).unwrap_or_default();
        let mut h = Sha256::new();
        h.update(req.url.as_bytes());
        h.update(check_bytes);
        <[u8; 32]>::from(h.finalize())
    };
    Ok(Job { index, url: req.url, check, host, digest })
}

/// Admit a request or refuse it at once: per-caller and per-URL limits, and
/// one shared answer for identical requests in flight.
async fn admit(app: Arc<App>, caller: Caller, index: usize, req: AttestReq) -> (StatusCode, Value) {
    let job = match validate(&app, index, req) {
        Ok(j) => j,
        Err(e) => return e,
    };
    let local = caller == Caller::Local;
    let _ticket = match caller {
        Caller::Local => None,
        Caller::Remote(who) => {
            let mut a = app.admission.lock().unwrap_or_else(|e| e.into_inner());
            let n = a.per_caller.entry(who.clone()).or_default();
            if *n >= app.limits.per_caller {
                predicant_sdk::health::count("refused", "too_many_from_caller");
                return refuse(StatusCode::TOO_MANY_REQUESTS, "too many requests from your address at once; try again shortly");
            }
            *n += 1;
            Some(CallerTicket { app: app.clone(), who })
        }
    };
    let answer = {
        let mut a = app.admission.lock().unwrap_or_else(|e| e.into_inner());
        let key = (job.index, job.digest);
        match a.in_flight.get(&key) {
            // The same witness is already reading the same URL and check: share it.
            Some(w) => w.clone(),
            None => {
                if !local && a.per_url.get(&job.url).copied().unwrap_or(0) >= app.limits.per_url {
                    predicant_sdk::health::count("refused", "too_many_for_url");
                    return refuse(StatusCode::TOO_MANY_REQUESTS, "too many different requests for this URL at once; try again shortly");
                }
                *a.per_url.entry(job.url.clone()).or_default() += 1;
                let done = InFlight { app: app.clone(), key, url: job.url.clone() };
                // Its own task, so it finishes for everyone sharing it even if
                // the first caller hangs up.
                let task = tokio::spawn(run(app.clone(), job, local, done));
                let w: Answer = async move {
                    task.await.unwrap_or_else(|_| refuse(StatusCode::INTERNAL_SERVER_ERROR, "the request failed"))
                }
                .boxed()
                .shared();
                a.in_flight.insert(key, w.clone());
                w
            }
        }
    };
    answer.await
}

/// This machine's own request (tests and tools).
#[cfg(test)]
async fn attest_with(app: Arc<App>, index: usize, req: AttestReq) -> (StatusCode, Value) {
    admit(app, Caller::Local, index, req).await
}

/// Take a fetch slot: callers from elsewhere also need one of theirs, and
/// wait only while the queue has room.
async fn take_slot(app: &App, local: bool) -> Result<(Option<SemaphorePermit<'_>>, SemaphorePermit<'_>), (StatusCode, Value)> {
    let public = if local { None } else { Some(wait_for(app, &app.public_slots, false).await?) };
    let all = wait_for(app, &app.slots, local).await?;
    Ok((public, all))
}

async fn wait_for<'a>(app: &App, sem: &'a Semaphore, local: bool) -> Result<SemaphorePermit<'a>, (StatusCode, Value)> {
    if let Ok(p) = sem.try_acquire() {
        return Ok(p);
    }
    let _waiting = if local {
        None
    } else {
        let mut a = app.admission.lock().unwrap_or_else(|e| e.into_inner());
        if a.waiting >= app.limits.queue {
            return Err(refuse(StatusCode::SERVICE_UNAVAILABLE, "the witness is busy; try again shortly"));
        }
        a.waiting += 1;
        Some(Waiting(app))
    };
    sem.acquire().await.map_err(|_| refuse(StatusCode::SERVICE_UNAVAILABLE, "shutting down"))
}

async fn run(app: Arc<App>, job: Job, local: bool, _done: InFlight) -> (StatusCode, Value) {
    let Job { index, url, check, host, digest } = job;
    let signer = &app.signers[index - 1];
    let started = tokio::time::Instant::now();
    let _slots = match take_slot(&app, local).await {
        Ok(s) => s,
        Err(e) => {
            app.refused(index, "busy", &e, local);
            return e;
        }
    };

    // Politeness: at most one fetch per second per host. Take the next turn,
    // or say busy if it is too far off.
    let turn = {
        // A host not fetched lately starts one gap in the past, so its first turn is now.
        let entry = app.host_last.lock().await.entry(host.clone()).or_insert_with(|| {
            let now = tokio::time::Instant::now();
            Arc::new(Mutex::new(now.checked_sub(app.host_gap(&host)).unwrap_or(now)))
        }).clone();
        let mut next = entry.lock().await;
        let now = tokio::time::Instant::now();
        let turn = (*next + app.host_gap(&host)).max(now);
        let most = if local { app.limits.local_host_wait } else { app.limits.host_wait };
        if turn - now > most {
            let e = refuse(StatusCode::SERVICE_UNAVAILABLE, "the source's host is busy; try again shortly");
            app.refused(index, "host_busy", &e, local);
            return e;
        }
        *next = turn;
        turn
    };
    tokio::time::sleep_until(turn).await;

    // One statement per (url, check, second): serialise per (url, check) and
    // never reuse a second.
    let slot_lock = signer.last_second.lock().await.entry(digest).or_insert_with(|| Arc::new(Mutex::new(0))).clone();
    let mut last = slot_lock.lock().await;
    // Start in a later second than the last one signed for this URL and
    // check: the answer then finishes in a later second too.
    if second_after(*last).await.is_none() {
        let e = refuse(StatusCode::SERVICE_UNAVAILABLE, "the clock went backwards; try again shortly");
        app.refused(index, "clock", &e, local);
        return e;
    }

    let attempt = |proxy: Option<String>| {
        let fut = (app.fetcher)(url.clone(), proxy);
        async move {
            match fut.await {
                Ok(f) => Ok((f.status, f.content_type, f.body, None, f.retry_after)),
                Err(fetch::FetchError::Refused(m)) => Err(m),
                Err(fetch::FetchError::Failed(m)) => Ok((0u16, None, Vec::new(), Some(m), None)),
            }
        }
    };
    let mut via = "direct";
    let (mut status, mut content_type, mut body, mut failure, mut retry_after) = match attempt(None).await {
        Ok(r) => r,
        Err(m) => {
            let e = refuse(StatusCode::BAD_REQUEST, m);
            app.refused(index, "refused_url", &e, local);
            return e;
        }
    };
    note_fetch(&app, &host, status, failure.as_deref(), false);
    // The statement is dated when the answer finished arriving, never when
    // the request started: a source that holds its answer back can't get
    // later content signed with an earlier time.
    let mut fetched_at = now_secs();
    // Blocked or unreachable from here: try once more by the fallback route.
    // Only the attempt that is signed counts, dated when it finished.
    if (failure.is_some() || fetch::looks_blocked(status)) && app.fallback_proxy.is_some() {
        if let Ok(r) = attempt(app.fallback_proxy.clone()).await {
            note_fetch(&app, &host, r.0, r.3.as_deref(), true);
            if r.3.is_none() {
                (status, content_type, body, failure, retry_after) = r;
                fetched_at = now_secs();
                via = "fallback";
            }
        }
    }
    // Rate-limited (429) by every route: wait as the source asks (a few
    // seconds at most, and only while the caller's answer can still be on
    // time), holding the host for the other keys too, then try once more
    // directly and, if still blocked, by the fallback route. A reading taken
    // a few seconds later is still well inside Pyth's ±120 s window.
    if failure.is_none() && status == 429 && started.elapsed() < RETRY_BUDGET {
        let wait = Duration::from_secs(retry_after.unwrap_or(RETRY_WAIT_DEFAULT_SECS).clamp(1, RETRY_WAIT_MOST_SECS));
        let until = tokio::time::Instant::now() + wait;
        hold_host(&app, &host, until).await;
        tokio::time::sleep_until(until).await;
        let mut routes = vec![None];
        if app.fallback_proxy.is_some() {
            routes.push(app.fallback_proxy.clone());
        }
        for (i, proxy) in routes.into_iter().enumerate() {
            if i > 0 && started.elapsed() >= FALLBACK_RETRY_BUDGET {
                break;
            }
            let fallback = proxy.is_some();
            let Ok(r) = attempt(proxy).await else { break };
            note_fetch(&app, &host, r.0, r.3.as_deref(), fallback);
            if r.3.is_none() {
                (status, content_type, body, failure, retry_after) = r;
                fetched_at = now_secs();
                via = if fallback { "fallback" } else { "direct" };
                if !fetch::looks_blocked(status) {
                    break;
                }
            }
        }
    }
    let _ = retry_after;
    if fetched_at <= *last {
        // Only if the wall clock went backwards during the fetch.
        let e = refuse(StatusCode::SERVICE_UNAVAILABLE, "the clock went backwards; try again shortly");
        app.refused(index, "clock", &e, local);
        return e;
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
        let e = refuse(StatusCode::INTERNAL_SERVER_ERROR, "the check could not be applied");
        app.refused(index, "check_failed", &e, local);
        predicant_sdk::health::event("check_failed", predicant_sdk::health::Level::Error, &format!("The check engine failed on a page from {host}."), None, Some(json!({"witness": index, "host": host})));
        return e;
    };
    let statement = WebStatement {
        version: 2,
        url: url.clone(),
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
    note_attested(&app, index, started.elapsed(), digest, &host, outcome.result, &outcome.extracted);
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

/// One fetch of a source host, for the health report (an event when the host starts failing).
fn note_fetch(app: &App, host: &str, status: u16, failure: Option<&str>, fallback: bool) {
    let error = match failure {
        Some(m) => Some(m.to_string()),
        None if status >= 400 => Some(format!("HTTP {status}")),
        None => None,
    };
    predicant_sdk::health::count("fetched", if fallback { "fallback" } else { "direct" });
    let first = app.stats().fetched(host, error.as_deref(), fallback, now_secs());
    if let (true, Some(e)) = (first, error) {
        stats::source_failed_event(host, &e);
    }
}

/// A signed reading, for the health report: its latency, and whether another
/// key of this process just read the same URL and check the opposite way.
fn note_attested(app: &App, index: usize, took: Duration, digest: [u8; 32], host: &str, result: u8, extracted: &str) {
    let now = now_secs();
    predicant_sdk::health::count("attested", result_name(result));
    let against = {
        let mut s = app.stats();
        s.attested(index, took.as_millis() as u64, now);
        s.compare(digest, index, result, extracted, now)
    };
    if !against.is_empty() {
        let mine = json!({"witness": index, "result": result_name(result), "extracted": extracted.chars().take(64).collect::<String>()});
        let others: Vec<Value> = against.iter().map(|(i, r, x)| json!({"witness": i, "result": result_name(*r), "extracted": x})).collect();
        let data = json!({"host": host, "reading": mine, "against": others, "ts": now});
        app.stats().note_disagreement(data.clone());
        predicant_sdk::health::event("source_disagreement", predicant_sdk::health::Level::Warn,
            &format!("Witnesses on this machine read the same page from {host} differently within {} s.", stats::COMPARE_SECS), None, Some(data));
    }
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
    // The CoinGecko key is in `cli` now; nothing this process starts needs it.
    std::env::remove_var("PREDICANT_WITNESS_COINGECKO_KEY");
    std::env::remove_var("PREDICANT_WITNESS_COINGECKO_PRO_KEY");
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
    let limits = Limits::for_signers(signers.len());
    // The health report (`$PREDICANT_HEALTH_DIR/witness.json`) and events, like the bots'.
    let stats = Arc::new(std::sync::Mutex::new(stats::Stats::new(&addresses)));
    stats::register(stats.clone());
    predicant_sdk::health::spawn_writer("witness", None);
    let app = Arc::new(App {
        signers,
        name: cli.name,
        fallback_proxy: cli.fallback_proxy.filter(|p| p.starts_with("socks5://")),
        host_last: Mutex::new(HashMap::new()),
        host_gaps: parse_host_gaps(&cli.host_gaps),
        limits,
        slots: Semaphore::new(limits.active),
        public_slots: Semaphore::new(limits.public_active),
        admission: Default::default(),
        fetcher: real_fetcher(coingecko_key_of(cli.coingecko_pro_key, cli.coingecko_key)),
        stats,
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
    axum::serve(listener, router.into_make_service_with_connect_info::<SocketAddr>()).with_graceful_shutdown(async { let _ = tokio::signal::ctrl_c().await; }).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app_with_one_signer() -> App {
        app_with(slow_page(Duration::ZERO, Arc::default()))
    }

    fn app_with(fetcher: Fetcher) -> App {
        app_limited(fetcher, Limits::for_signers(1))
    }

    fn app_limited(fetcher: Fetcher, limits: Limits) -> App {
        let key = SigningKey::from_slice(&[7u8; 32]).unwrap();
        let address = witness::address_of(key.verifying_key());
        App {
            signers: vec![Signer { key, address, last_second: Mutex::new(HashMap::new()) }],
            name: "t".into(),
            fallback_proxy: None,
            host_last: Mutex::new(HashMap::new()),
            host_gaps: HashMap::new(),
            limits,
            slots: Semaphore::new(limits.active),
            public_slots: Semaphore::new(limits.public_active),
            admission: Default::default(),
            fetcher,
            stats: Default::default(),
        }
    }

    /// A stand-in fetcher: answers "hello" after `delay`, counting calls.
    fn slow_page(delay: Duration, calls: Arc<std::sync::atomic::AtomicUsize>) -> Fetcher {
        Arc::new(move |_url, _proxy| {
            calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            async move {
                tokio::time::sleep(delay).await;
                Ok(fetch::Fetched { status: 200, content_type: Some("text/plain".into()), body: b"hello".to_vec(), retry_after: None })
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

    /// A stand-in page that answers only once `gate` gets permits, counting calls.
    fn gated_page(gate: Arc<Semaphore>, calls: Arc<std::sync::atomic::AtomicUsize>) -> Fetcher {
        Arc::new(move |_url, _proxy| {
            calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let gate = gate.clone();
            async move {
                gate.acquire().await.unwrap().forget();
                Ok(fetch::Fetched { status: 200, content_type: Some("text/plain".into()), body: b"hello".to_vec(), retry_after: None })
            }
            .boxed()
        })
    }

    fn remote(ip: &str) -> Caller {
        Caller::Remote(ip.into())
    }

    fn check_req(url: &str, text: &str) -> AttestReq {
        let check = WebCheck::TextContains { text: text.into(), marker: text.into(), visible: false, case_insensitive: false };
        AttestReq { url: url.into(), check: view::check_json(&check) }
    }

    /// Wait (briefly) until `calls` reaches `n`.
    async fn until_calls(calls: &std::sync::atomic::AtomicUsize, n: usize) {
        for _ in 0..200 {
            if calls.load(std::sync::atomic::Ordering::SeqCst) >= n {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("only {} fetches started, expected {n}", calls.load(std::sync::atomic::Ordering::SeqCst));
    }

    /// An answer that comes back at once (within 300 ms): refused, not queued.
    async fn answered_at_once(f: impl std::future::Future<Output = (StatusCode, Value)>) -> StatusCode {
        tokio::time::timeout(Duration::from_millis(300), f).await.expect("answered at once, not queued").0
    }

    #[tokio::test]
    async fn one_caller_cannot_take_every_slot() {
        let (gate, calls) = (Arc::new(Semaphore::new(0)), Arc::<std::sync::atomic::AtomicUsize>::default());
        let limits = Limits { per_caller: 2, ..Limits::for_signers(1) };
        let app = Arc::new(app_limited(gated_page(gate.clone(), calls.clone()), limits));
        let a1 = tokio::spawn(admit(app.clone(), remote("203.0.113.7"), 1, req("https://one.example.org/a")));
        let a2 = tokio::spawn(admit(app.clone(), remote("203.0.113.7"), 1, req("https://two.example.org/a")));
        until_calls(&calls, 2).await;
        let third = answered_at_once(admit(app.clone(), remote("203.0.113.7"), 1, req("https://three.example.org/a"))).await;
        assert_eq!(third, StatusCode::TOO_MANY_REQUESTS);
        // Someone else still gets in.
        let b = tokio::spawn(admit(app.clone(), remote("198.51.100.9"), 1, req("https://four.example.org/a")));
        until_calls(&calls, 3).await;
        gate.add_permits(100);
        for h in [a1, a2, b] {
            assert_eq!(h.await.unwrap().0, StatusCode::OK);
        }
        // Finished requests give their places back.
        assert_eq!(admit(app.clone(), remote("203.0.113.7"), 1, req("https://three.example.org/a")).await.0, StatusCode::OK);
        assert!(app.admission.lock().unwrap().per_caller.is_empty());
    }

    #[test]
    fn host_gaps_parse() {
        let g = parse_host_gaps(" API.coingecko.com=2000, bad, x.example=0, y.example=abc,z.example=500 ");
        assert_eq!(g.get("api.coingecko.com"), Some(&Duration::from_millis(2000)));
        assert_eq!(g.get("z.example"), Some(&Duration::from_millis(500)));
        assert_eq!(g.len(), 2);
    }

    #[tokio::test]
    async fn a_rate_limited_source_is_asked_once_more_after_a_wait() {
        let calls = Arc::<std::sync::atomic::AtomicUsize>::default();
        let c = calls.clone();
        let fetcher: Fetcher = Arc::new(move |_url, _proxy| {
            let n = c.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            async move {
                Ok(if n == 0 {
                    fetch::Fetched { status: 429, content_type: Some("text/plain".into()), body: b"slow down".to_vec(), retry_after: Some(1) }
                } else {
                    fetch::Fetched { status: 200, content_type: Some("text/plain".into()), body: b"hello".to_vec(), retry_after: None }
                })
            }
            .boxed()
        });
        let app = Arc::new(app_with(fetcher));
        let t0 = tokio::time::Instant::now();
        let (code, body) = admit(app.clone(), Caller::Local, 1, req("https://api.example.org/p")).await;
        assert_eq!(code, StatusCode::OK, "{body}");
        assert_eq!(body["statement"]["http_status"], 200);
        assert_eq!(body["result"], "holds");
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 2);
        assert!(t0.elapsed() >= Duration::from_millis(900), "waited as the source asked");
    }

    #[tokio::test]
    async fn identical_requests_share_one_fetch() {
        let (gate, calls) = (Arc::new(Semaphore::new(0)), Arc::<std::sync::atomic::AtomicUsize>::default());
        let app = Arc::new(app_with(gated_page(gate.clone(), calls.clone())));
        let mut hs = vec![];
        for i in 0..5 {
            hs.push(tokio::spawn(admit(app.clone(), remote(&format!("203.0.113.{i}")), 1, req("https://same.example.org/a"))));
        }
        until_calls(&calls, 1).await;
        tokio::time::sleep(Duration::from_millis(100)).await;
        gate.add_permits(100);
        let mut sigs = std::collections::HashSet::new();
        for h in hs {
            let (status, v) = h.await.unwrap();
            assert_eq!(status, StatusCode::OK, "{v}");
            sigs.insert(v["signature"].as_str().unwrap().to_string());
        }
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 1, "one fetch for all five");
        assert_eq!(sigs.len(), 1, "one statement, shared");
        let a = app.admission.lock().unwrap();
        assert!(a.in_flight.is_empty() && a.per_url.is_empty());
    }

    #[tokio::test]
    async fn one_url_has_a_limit_on_different_requests() {
        let (gate, calls) = (Arc::new(Semaphore::new(0)), Arc::<std::sync::atomic::AtomicUsize>::default());
        let limits = Limits { per_url: 2, ..Limits::for_signers(1) };
        let app = Arc::new(app_limited(gated_page(gate.clone(), calls.clone()), limits));
        let url = "https://busy.example.org/a";
        let h1 = tokio::spawn(admit(app.clone(), remote("203.0.113.1"), 1, check_req(url, "one")));
        let h2 = tokio::spawn(admit(app.clone(), remote("203.0.113.2"), 1, check_req(url, "two")));
        // Requests for one URL and check wait their turn, so only one fetch runs.
        until_calls(&calls, 1).await;
        tokio::time::sleep(Duration::from_millis(50)).await;
        let third = answered_at_once(admit(app.clone(), remote("203.0.113.3"), 1, check_req(url, "three"))).await;
        assert_eq!(third, StatusCode::TOO_MANY_REQUESTS);
        // This machine's own requests aren't held to it.
        let local = tokio::spawn(admit(app.clone(), Caller::Local, 1, check_req(url, "four")));
        tokio::time::sleep(Duration::from_millis(50)).await;
        gate.add_permits(100);
        for h in [h1, h2, local] {
            assert_eq!(h.await.unwrap().0, StatusCode::OK);
        }
    }

    #[tokio::test]
    async fn a_full_witness_answers_busy_at_once() {
        let (gate, calls) = (Arc::new(Semaphore::new(0)), Arc::<std::sync::atomic::AtomicUsize>::default());
        let limits = Limits { active: 2, public_active: 1, queue: 1, ..Limits::for_signers(1) };
        let app = Arc::new(app_limited(gated_page(gate.clone(), calls.clone()), limits));
        let running = tokio::spawn(admit(app.clone(), remote("203.0.113.1"), 1, req("https://a.example.org/a")));
        until_calls(&calls, 1).await;
        let queued = tokio::spawn(admit(app.clone(), remote("203.0.113.2"), 1, req("https://b.example.org/a")));
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert_eq!(app.admission.lock().unwrap().waiting, 1);
        let refused = answered_at_once(admit(app.clone(), remote("203.0.113.3"), 1, req("https://c.example.org/a"))).await;
        assert_eq!(refused, StatusCode::SERVICE_UNAVAILABLE);
        // The slot kept for this machine is still free: the keeper gets in.
        let keeper = tokio::spawn(admit(app.clone(), Caller::Local, 1, req("https://d.example.org/a")));
        until_calls(&calls, 2).await;
        gate.add_permits(100);
        for h in [running, queued, keeper] {
            assert_eq!(h.await.unwrap().0, StatusCode::OK);
        }
        assert_eq!(app.admission.lock().unwrap().waiting, 0);
    }

    #[tokio::test]
    async fn a_busy_source_host_answers_busy_instead_of_queueing() {
        let limits = Limits { host_wait: Duration::from_millis(1_500), ..Limits::for_signers(1) };
        let app = Arc::new(app_limited(slow_page(Duration::ZERO, Arc::default()), limits));
        let mut hs = vec![];
        for i in 0..5 {
            let url = format!("https://same-host.example.org/page{i}");
            hs.push(tokio::spawn(admit(app.clone(), remote(&format!("203.0.113.{i}")), 1, req(&url))));
        }
        let mut codes = vec![];
        for h in hs {
            codes.push(h.await.unwrap().0);
        }
        // One a second per host: turns at 0 and 1 s fit in 1.5 s, the rest are told to come back.
        assert_eq!(codes.iter().filter(|c| **c == StatusCode::OK).count(), 2, "{codes:?}");
        assert_eq!(codes.iter().filter(|c| **c == StatusCode::SERVICE_UNAVAILABLE).count(), 3, "{codes:?}");
    }

    #[tokio::test]
    async fn a_slow_hosts_first_fetch_goes_at_once() {
        // A host allowed one fetch per 15 s (more than the 10 s a caller may wait) is
        // still fetched at once the first time; only the next request has to wait.
        let mut app = app_limited(slow_page(Duration::ZERO, Arc::default()), Limits::for_signers(1));
        app.host_gaps = parse_host_gaps("slow.example.org=15000");
        let app = Arc::new(app);
        let started = tokio::time::Instant::now();
        let first = admit(app.clone(), remote("203.0.113.1"), 1, req("https://slow.example.org/a")).await.0;
        assert_eq!(first, StatusCode::OK);
        assert!(started.elapsed() < Duration::from_millis(500), "waited {:?}", started.elapsed());
        let second = admit(app.clone(), remote("203.0.113.2"), 1, req("https://slow.example.org/b")).await.0;
        assert_eq!(second, StatusCode::SERVICE_UNAVAILABLE, "15 s off is past the 10 s wait");
    }

    #[test]
    fn forwarded_for_is_believed_only_from_this_machine() {
        let mut h = HeaderMap::new();
        let loopback: SocketAddr = "127.0.0.1:5000".parse().unwrap();
        let outside: SocketAddr = "198.51.100.4:5000".parse().unwrap();
        assert_eq!(caller_of(loopback, &h), Caller::Local, "this machine's own request");
        assert_eq!(caller_of(outside, &h), remote("198.51.100.4"));
        h.insert("x-forwarded-for", "203.0.113.9".parse().unwrap());
        assert_eq!(caller_of(loopback, &h), remote("203.0.113.9"), "the gateway names its client");
        assert_eq!(caller_of(outside, &h), remote("198.51.100.4"), "a stranger can't name another address");
        h.insert("x-forwarded-for", "1.1.1.1, 203.0.113.9".parse().unwrap());
        assert_eq!(caller_of(loopback, &h), remote("203.0.113.9"), "the nearest proxy's entry counts");
        h.insert("x-forwarded-for", "unknown".parse().unwrap());
        assert_eq!(caller_of(loopback, &h), remote("unknown"), "forwarded but unnamed is never local");
        h.insert("x-forwarded-for", "2001:db8:1:2:aaaa::1".parse().unwrap());
        assert_eq!(caller_of(loopback, &h), remote("2001:db8:1:2::/64"), "IPv6 counted per /64");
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
