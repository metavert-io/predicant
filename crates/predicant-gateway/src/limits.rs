//! Admission limits for the public API: who a client is, a token bucket per
//! client for each class of route, and caps on WebSocket connections.
//!
//! A client is its IP address (an IPv6 address counts as its /64). Behind a
//! proxy the address comes from a header the proxy sets (Fly's
//! `Fly-Client-IP`); the header is trusted only when the gateway is told to
//! trust it, so a client can't pick its own address by sending one.
//!
//! Requests from this machine (loopback, with no proxy header) are not rate
//! limited: they are the operator's own tools, such as the devnet agent swarm.

use std::collections::HashMap;
use std::net::{IpAddr, Ipv6Addr, SocketAddr};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::extract::{ConnectInfo, FromRequestParts, Request, State};
use axum::http::request::Parts;
use axum::http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde_json::json;

use crate::state::Shared;

/// A token bucket's size and refill rate.
#[derive(Clone, Copy, Debug)]
pub struct Rate {
    pub burst: f64,
    pub per_sec: f64,
}

/// Cheap reads served from memory: page loads, lists, the stream, MCP.
pub const GENERAL: Rate = Rate { burst: 240.0, per_sec: 8.0 };
/// Reads and builds that go to Solana RPC on every request.
pub const HEAVY: Rate = Rate { burst: 60.0, per_sec: 1.0 };
/// Requests that spend something: the faucet, witness requests, AI descriptions.
pub const COSTLY: Rate = Rate { burst: 20.0, per_sec: 0.2 };
/// x402 payment attempts (the gateway may pay their fees).
pub const PAYMENT: Rate = Rate { burst: 5.0, per_sec: 0.1 };

/// Clients remembered per class before idle ones are dropped; past this,
/// new clients share one bucket.
pub const MAX_CLIENTS: usize = 50_000;
/// Open `/v1/stream` connections, in all and per client.
pub const WS_TOTAL: usize = 1024;
pub const WS_PER_CLIENT: usize = 16;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Class {
    General,
    Heavy,
    Costly,
    Payment,
}

/// Which bucket a request draws from.
pub fn classify(method: &Method, path: &str) -> Class {
    let seg: Vec<&str> = path.trim_start_matches('/').split('/').collect();
    let post = method == Method::POST;
    match seg.as_slice() {
        ["v1", "premium", ..] => Class::Payment,
        ["v1", "faucet"] if post => Class::Costly,
        // The faucet's log is served from memory.
        ["v1", "faucet", "log"] => Class::General,
        // Reads the wallet's and the faucet's balances for the SOL drop.
        ["v1", "faucet", _] => Class::Heavy,
        ["v1", "tx", "check-volume" | "open-price"] => Class::Costly,
        // Status polls follow every send (processed, confirmed, finalized): cheap reads.
        ["v1", "tx", "status"] => Class::General,
        ["v1", "markets", _, "explainer"] if post => Class::Costly,
        // Reads the chain; with ?preview=1 the handler also charges the costly bucket (witness fetches).
        ["v1", "markets", _, "verify"] => Class::Heavy,
        ["witness", _, "attest"] => Class::Costly,
        // Browser error reports: each may become a stored event.
        ["v1", "telemetry", ..] => Class::Costly,
        // The event log and the logs read MongoDB.
        ["v1", "ops", ..] => Class::Heavy,
        ["witness", _, "identity"] => Class::Heavy,
        ["v1", "tx", _] => Class::Heavy,
        ["v1", "positions" | "pnl" | "badges" | "balances", _] => Class::Heavy,
        ["v1", "quote" | "feeds" | "stats"] => Class::Heavy,
        ["v1", "markets", _] => Class::Heavy,
        ["v1", "witnesses" | "sources", _] => Class::Heavy,
        // Lookups may go to an outside site (cached; lookup.rs caps those requests too).
        ["v1", "lookup", ..] => Class::Heavy,
        _ => Class::General,
    }
}

/// The unit limits are kept per: an IPv4 address or an IPv6 /64.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ClientKey(IpAddr);

impl ClientKey {
    pub fn of(ip: IpAddr) -> ClientKey {
        match ip.to_canonical() {
            IpAddr::V6(v6) => {
                let s = v6.segments();
                ClientKey(IpAddr::V6(Ipv6Addr::new(s[0], s[1], s[2], s[3], 0, 0, 0, 0)))
            }
            v4 => ClientKey(v4),
        }
    }

    /// The address (IPv6: the /64's first address), as text.
    pub fn label(&self) -> String {
        self.0.to_string()
    }

    /// Shared by clients that arrive while every slot is taken, and by
    /// requests whose address is unknown.
    const OVERFLOW: ClientKey = ClientKey(IpAddr::V6(Ipv6Addr::UNSPECIFIED));
}

/// Who sent a request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Client {
    pub key: ClientKey,
    /// A process on this machine (loopback, no proxy header): not rate limited.
    pub local: bool,
}

impl Client {
    pub fn unknown() -> Client {
        Client { key: ClientKey::OVERFLOW, local: false }
    }

    #[cfg(test)]
    pub fn at(ip: &str) -> Client {
        let ip: IpAddr = ip.parse().unwrap();
        Client { key: ClientKey::of(ip), local: ip.to_canonical().is_loopback() }
    }
}

/// Handlers read the client the admission layer worked out (unknown if none ran).
impl<S: Send + Sync> FromRequestParts<S> for Client {
    type Rejection = std::convert::Infallible;

    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<Self, Self::Rejection> {
        Ok(parts.extensions.get::<Client>().copied().unwrap_or_else(Client::unknown))
    }
}

/// Work out the client from the trusted proxy header, else the socket address.
pub fn client_of(headers: &HeaderMap, peer: Option<SocketAddr>, trusted: Option<&HeaderName>) -> Client {
    if let Some(h) = trusted {
        if let Some(ip) = headers.get(h).and_then(|v| v.to_str().ok()).and_then(|s| s.trim().parse::<IpAddr>().ok()) {
            // Whatever address the header names, a request that came through the proxy is never local.
            return Client { key: ClientKey::of(ip), local: false };
        }
    }
    match peer {
        Some(p) => Client { key: ClientKey::of(p.ip()), local: p.ip().to_canonical().is_loopback() },
        None => Client::unknown(),
    }
}

struct Bucket {
    tokens: f64,
    at: Instant,
}

/// One token bucket per client.
pub struct Buckets {
    rate: Rate,
    cap: usize,
    map: Mutex<HashMap<ClientKey, Bucket>>,
}

impl Buckets {
    pub fn new(rate: Rate, cap: usize) -> Buckets {
        Buckets { rate, cap, map: Mutex::new(HashMap::new()) }
    }

    /// Take one token, or say how long until one is available.
    pub fn take(&self, key: ClientKey, now: Instant) -> Result<(), Duration> {
        let rate = self.rate;
        let mut map = self.map.lock().unwrap_or_else(|e| e.into_inner());
        let mut key = key;
        if !map.contains_key(&key) && map.len() >= self.cap {
            // Forget clients whose bucket has refilled: they are as good as new.
            map.retain(|_, b| b.tokens + now.saturating_duration_since(b.at).as_secs_f64() * rate.per_sec < rate.burst);
            if map.len() >= self.cap {
                key = ClientKey::OVERFLOW;
            }
        }
        let b = map.entry(key).or_insert(Bucket { tokens: rate.burst, at: now });
        b.tokens = (b.tokens + now.saturating_duration_since(b.at).as_secs_f64() * rate.per_sec).min(rate.burst);
        b.at = now;
        if b.tokens >= 1.0 {
            b.tokens -= 1.0;
            Ok(())
        } else {
            Err(Duration::from_secs_f64((1.0 - b.tokens) / rate.per_sec))
        }
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.map.lock().unwrap().len()
    }
}

/// Open WebSocket connections, in all and per client.
pub struct WsSlots {
    total: usize,
    per_client: usize,
    open: Mutex<(usize, HashMap<ClientKey, usize>)>,
}

/// One open connection; frees its slot when dropped.
pub struct WsSlot {
    slots: Arc<WsSlots>,
    key: Option<ClientKey>,
}

impl Drop for WsSlot {
    fn drop(&mut self) {
        let mut g = self.slots.open.lock().unwrap_or_else(|e| e.into_inner());
        g.0 = g.0.saturating_sub(1);
        if let Some(k) = self.key {
            if let Some(n) = g.1.get_mut(&k) {
                *n -= 1;
                if *n == 0 {
                    g.1.remove(&k);
                }
            }
        }
    }
}

impl WsSlots {
    pub fn new(total: usize, per_client: usize) -> Arc<WsSlots> {
        Arc::new(WsSlots { total, per_client, open: Mutex::new((0, HashMap::new())) })
    }

    /// A slot for `client`, or the response that refuses it.
    pub fn acquire(self: &Arc<Self>, client: Client) -> Result<WsSlot, Response> {
        let mut g = self.open.lock().unwrap_or_else(|e| e.into_inner());
        if g.0 >= self.total {
            return Err(refuse(StatusCode::SERVICE_UNAVAILABLE, Duration::from_secs(30), "the live stream is full; try again shortly"));
        }
        let key = (!client.local).then_some(client.key);
        if let Some(k) = key {
            let n = g.1.entry(k).or_insert(0);
            if *n >= self.per_client {
                return Err(refuse(
                    StatusCode::TOO_MANY_REQUESTS,
                    Duration::from_secs(30),
                    &format!("at most {} live-stream connections per client; close one first", self.per_client),
                ));
            }
            *n += 1;
        }
        g.0 += 1;
        Ok(WsSlot { slots: self.clone(), key })
    }

    #[cfg(test)]
    pub fn open(&self) -> usize {
        self.open.lock().unwrap().0
    }
}

pub struct Limits {
    /// The proxy header that carries the client's address, when trusted.
    pub client_ip_header: Option<HeaderName>,
    general: Buckets,
    heavy: Buckets,
    costly: Buckets,
    payment: Buckets,
    pub ws: Arc<WsSlots>,
}

impl Default for Limits {
    fn default() -> Self {
        Limits::new(None)
    }
}

impl Limits {
    pub fn new(client_ip_header: Option<HeaderName>) -> Limits {
        Limits {
            client_ip_header,
            general: Buckets::new(GENERAL, MAX_CLIENTS),
            heavy: Buckets::new(HEAVY, MAX_CLIENTS),
            costly: Buckets::new(COSTLY, MAX_CLIENTS),
            payment: Buckets::new(PAYMENT, MAX_CLIENTS),
            ws: WsSlots::new(WS_TOTAL, WS_PER_CLIENT),
        }
    }

    pub fn client(&self, headers: &HeaderMap, peer: Option<SocketAddr>) -> Client {
        client_of(headers, peer, self.client_ip_header.as_ref())
    }

    /// Charge one request of `class` to `client` (free for local clients).
    pub fn charge(&self, client: Client, class: Class) -> Result<(), Response> {
        if client.local {
            return Ok(());
        }
        let b = match class {
            Class::General => &self.general,
            Class::Heavy => &self.heavy,
            Class::Costly => &self.costly,
            Class::Payment => &self.payment,
        };
        b.take(client.key, Instant::now()).map_err(|wait| refuse(StatusCode::TOO_MANY_REQUESTS, wait, "too many requests from this address; slow down"))
    }
}

/// A refusal with `Retry-After` (whole seconds, at least 1).
pub fn refuse(status: StatusCode, wait: Duration, msg: &str) -> Response {
    let secs = wait.as_secs_f64().ceil().max(1.0) as u64;
    let mut r = (status, Json(json!({"error": msg, "retry_after": secs}))).into_response();
    r.headers_mut().insert(axum::http::header::RETRY_AFTER, HeaderValue::from(secs));
    r
}

/// Middleware: identify the client, charge its bucket for this route, and
/// hand the client to the handler.
pub async fn admit(State(st): State<Shared>, mut req: Request, next: Next) -> Response {
    let peer = req.extensions().get::<ConnectInfo<SocketAddr>>().map(|c| c.0);
    let client = st.limits.client(req.headers(), peer);
    req.extensions_mut().insert(client);
    // The operator's own traffic (the post-deploy canary and the nightly live tests carry
    // the ops token) isn't rate-limited: everything on the operator's machine shares one
    // address, and test runs there used up the per-address allowance. Only the rate
    // limits are skipped; the faucet's per-address guard and every other check still apply.
    let operator = crate::opsevents::authorized(req.headers(), crate::opsevents::ops_token().as_deref());
    if !operator {
        if let Err(r) = st.limits.charge(client, classify(req.method(), req.uri().path())) {
            return r;
        }
    }
    next.run(req).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::AppState;
    use axum::body::Body;
    use axum::routing::get;
    use axum::Router;
    use tower::ServiceExt;

    fn req(path: &str, peer: &str, headers: &[(&str, &str)]) -> Request {
        let mut r = Request::builder().uri(path);
        for (k, v) in headers {
            r = r.header(*k, *v);
        }
        let mut r = r.body(Body::empty()).unwrap();
        r.extensions_mut().insert(ConnectInfo(peer.parse::<SocketAddr>().unwrap()));
        r
    }

    fn app(st: Shared) -> Router {
        Router::new()
            .route("/v1/health", get(crate::api::health))
            .route("/v1/positions/{owner}", get(|| async { "ok" }))
            .layer(axum::middleware::from_fn_with_state(st.clone(), admit))
            .with_state(st)
    }

    async fn status(app: &Router, r: Request) -> (StatusCode, Option<String>) {
        let resp = app.clone().oneshot(r).await.unwrap();
        (resp.status(), resp.headers().get("retry-after").map(|v| v.to_str().unwrap().to_string()))
    }

    #[tokio::test]
    async fn rate_limits_each_client_and_answers_429_with_retry_after() {
        let app = app(AppState::for_tests());
        for _ in 0..GENERAL.burst as usize {
            assert_eq!(status(&app, req("/v1/health", "203.0.113.7:5000", &[])).await.0, StatusCode::OK);
        }
        let (code, retry) = status(&app, req("/v1/health", "203.0.113.7:5001", &[])).await;
        assert_eq!(code, StatusCode::TOO_MANY_REQUESTS);
        assert_eq!(retry.as_deref(), Some("1"));
        // Another client is unaffected.
        assert_eq!(status(&app, req("/v1/health", "198.51.100.1:5000", &[])).await.0, StatusCode::OK);
    }

    #[tokio::test]
    async fn rpc_backed_routes_have_a_stricter_bucket() {
        let app = app(AppState::for_tests());
        let path = "/v1/positions/11111111111111111111111111111111";
        for _ in 0..HEAVY.burst as usize {
            assert_eq!(status(&app, req(path, "203.0.113.8:1", &[])).await.0, StatusCode::OK);
        }
        assert_eq!(status(&app, req(path, "203.0.113.8:1", &[])).await.0, StatusCode::TOO_MANY_REQUESTS);
        // The cheap bucket is separate.
        assert_eq!(status(&app, req("/v1/health", "203.0.113.8:1", &[])).await.0, StatusCode::OK);
    }

    #[tokio::test]
    async fn loopback_callers_like_the_swarm_are_never_rate_limited() {
        let app = app(AppState::for_tests());
        for _ in 0..(HEAVY.burst as usize * 3) {
            assert_eq!(status(&app, req("/v1/positions/x", "127.0.0.1:40000", &[])).await.0, StatusCode::OK);
        }
    }

    #[tokio::test]
    async fn takes_the_client_from_fly_client_ip_only_when_told_to_trust_it() {
        let h = HeaderName::from_static("fly-client-ip");
        // Trusted: two clients behind the same proxy address get separate buckets.
        let c = client_of(&[(h.clone(), HeaderValue::from_static("203.0.113.9"))].into_iter().collect(), Some("172.16.0.2:1".parse().unwrap()), Some(&h));
        assert_eq!(c, Client { key: ClientKey::of("203.0.113.9".parse().unwrap()), local: false });
        // A request through the proxy is never local, even if the header says 127.0.0.1.
        let c = client_of(&[(h.clone(), HeaderValue::from_static("127.0.0.1"))].into_iter().collect(), Some("172.16.0.2:1".parse().unwrap()), Some(&h));
        assert!(!c.local);
        // Not trusted: the header is ignored.
        let c = client_of(&[(h.clone(), HeaderValue::from_static("203.0.113.9"))].into_iter().collect(), Some("198.51.100.4:1".parse().unwrap()), None);
        assert_eq!(c.key, ClientKey::of("198.51.100.4".parse().unwrap()));
        // IPv6 clients are kept per /64.
        assert_eq!(ClientKey::of("2001:db8:1:2::1".parse().unwrap()), ClientKey::of("2001:db8:1:2:ffff::9".parse().unwrap()));
        assert_ne!(ClientKey::of("2001:db8:1:2::1".parse().unwrap()), ClientKey::of("2001:db8:1:3::1".parse().unwrap()));
        assert!(client_of(&HeaderMap::new(), Some("[::ffff:127.0.0.1]:9".parse().unwrap()), None).local);

        // End to end: rotating the header doesn't escape the limit when it isn't trusted.
        let app = app(AppState::for_tests());
        for i in 0..GENERAL.burst as usize {
            let ip = format!("10.0.{}.{}", i / 250, i % 250);
            assert_eq!(status(&app, req("/v1/health", "203.0.113.10:1", &[("fly-client-ip", &ip)])).await.0, StatusCode::OK);
        }
        assert_eq!(status(&app, req("/v1/health", "203.0.113.10:1", &[("fly-client-ip", "10.9.9.9")])).await.0, StatusCode::TOO_MANY_REQUESTS);
    }

    #[test]
    fn remembers_a_bounded_number_of_clients() {
        let b = Buckets::new(Rate { burst: 2.0, per_sec: 1.0 }, 3);
        let t0 = Instant::now();
        for i in 1..=3u8 {
            b.take(ClientKey::of(IpAddr::from([10, 0, 0, i])), t0).unwrap();
        }
        // Full and nobody idle: newcomers share one bucket.
        b.take(ClientKey::of(IpAddr::from([10, 0, 1, 1])), t0).unwrap();
        b.take(ClientKey::of(IpAddr::from([10, 0, 1, 2])), t0).unwrap();
        assert!(b.take(ClientKey::of(IpAddr::from([10, 0, 1, 3])), t0).is_err());
        assert!(b.len() <= 4);
        // Once the old buckets have refilled they are forgotten.
        let later = t0 + Duration::from_secs(5);
        b.take(ClientKey::of(IpAddr::from([10, 0, 2, 1])), later).unwrap();
        assert!(b.len() <= 2, "{}", b.len());
    }

    #[test]
    fn caps_websocket_connections_in_all_and_per_client() {
        let slots = WsSlots::new(3, 2);
        let a = Client::at("203.0.113.1");
        let s1 = slots.acquire(a).unwrap();
        let _s2 = slots.acquire(a).unwrap();
        assert_eq!(slots.acquire(a).err().unwrap().status(), StatusCode::TOO_MANY_REQUESTS);
        drop(s1);
        let _s3 = slots.acquire(a).unwrap();
        // Local clients skip the per-client cap but count toward the total.
        let _l = slots.acquire(Client::at("127.0.0.1")).unwrap();
        let full = slots.acquire(Client::at("198.51.100.1")).err().unwrap();
        assert_eq!(full.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert!(full.headers().contains_key("retry-after"));
        assert_eq!(slots.open(), 3);
    }

    #[test]
    fn classifies_routes_by_cost() {
        assert_eq!(classify(&Method::GET, "/v1/markets"), Class::General);
        assert_eq!(classify(&Method::GET, "/v1/markets/abc"), Class::Heavy);
        assert_eq!(classify(&Method::GET, "/v1/markets/abc/history"), Class::General);
        assert_eq!(classify(&Method::GET, "/v1/markets/abc/explainer"), Class::General);
        assert_eq!(classify(&Method::GET, "/v1/markets/abc/verify"), Class::Heavy);
        assert_eq!(classify(&Method::POST, "/v1/markets/abc/explainer"), Class::Costly);
        assert_eq!(classify(&Method::GET, "/v1/witnesses"), Class::General);
        assert_eq!(classify(&Method::GET, "/v1/witnesses/0xab"), Class::Heavy);
        assert_eq!(classify(&Method::POST, "/v1/tx/order"), Class::Heavy);
        assert_eq!(classify(&Method::GET, "/v1/badges/abc"), Class::Heavy);
        assert_eq!(classify(&Method::GET, "/v1/balances/abc"), Class::Heavy);
        assert_eq!(classify(&Method::POST, "/v1/tx/claim-badge"), Class::Heavy);
        assert_eq!(classify(&Method::POST, "/v1/tx/tag-market"), Class::Heavy);
        assert_eq!(classify(&Method::GET, "/v1/tags"), Class::General);
        assert_eq!(classify(&Method::POST, "/v1/tx/check-volume"), Class::Costly);
        assert_eq!(classify(&Method::POST, "/v1/faucet"), Class::Costly);
        assert_eq!(classify(&Method::GET, "/v1/faucet/abc"), Class::Heavy);
        assert_eq!(classify(&Method::GET, "/v1/faucet/log"), Class::General);
        assert_eq!(classify(&Method::POST, "/witness/1/attest"), Class::Costly);
        assert_eq!(classify(&Method::GET, "/v1/premium/history/abc"), Class::Payment);
        assert_eq!(classify(&Method::POST, "/mcp"), Class::General);
    }
}
