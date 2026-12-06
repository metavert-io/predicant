//! Fetching a URL the way a witness must: https only, public addresses only
//! (no SSRF into private networks), the checked address pinned for the
//! connection (no DNS rebinding), no redirects, no cookies, a size cap and a
//! timeout. The address and URL rules are the SDK's (`predicant_sdk::net`),
//! shared with the client that calls witness endpoints.

use std::time::Duration;

use futures::StreamExt;
use predicant_sdk::net::{resolve_public, NetError};

pub const USER_AGENT: &str = concat!("predicant-witness/", env!("CARGO_PKG_VERSION"), " (+https://github.com/metavert-io/predicant)");

pub struct Fetched {
    pub status: u16,
    pub content_type: Option<String>,
    pub body: Vec<u8>,
    /// The source's Retry-After, in seconds, when it gave one as a number.
    pub retry_after: Option<u64>,
}

#[derive(Debug)]
pub enum FetchError {
    /// The request itself is not allowed (not https, private address...). Never signed.
    Refused(String),
    /// The site could not be read (timeout, too large, connection failed). Signed as FETCH_FAILED.
    Failed(String),
}

impl From<NetError> for FetchError {
    fn from(e: NetError) -> Self {
        match e {
            NetError::Refused(m) => FetchError::Refused(m),
            NetError::Failed(m) => FetchError::Failed(m),
        }
    }
}

/// Check that `raw` is a URL a witness may fetch; returns (url, host).
pub fn check_url(raw: &str) -> Result<(reqwest::Url, String), FetchError> {
    Ok(predicant_sdk::net::check_public_url(raw)?)
}

/// Statuses that mean "this network is blocked", worth retrying by another route.
pub fn looks_blocked(status: u16) -> bool {
    matches!(status, 401 | 403 | 429 | 451 | 503)
}

/// The host that takes a CoinGecko API key (a free Demo key raises its rate
/// limit). The key travels in a header, so the URL the witness signs is unchanged.
pub const COINGECKO_HOST: &str = "api.coingecko.com";

/// CoinGecko's paid API: the same endpoints and answers as `COINGECKO_HOST`,
/// at a different host and with a different key header.
pub const COINGECKO_PRO_HOST: &str = "pro-api.coingecko.com";

/// The witness operator's CoinGecko key, if any.
#[derive(Clone, Debug, PartialEq)]
pub enum CoinGeckoKey {
    /// A free Demo key: sent to `COINGECKO_HOST` in a header.
    Demo(String),
    /// A paid key: requests for `COINGECKO_HOST` go to `COINGECKO_PRO_HOST` with it.
    Pro(String),
}

/// Extra request headers for `host`: CoinGecko's API key when one is set, and
/// nothing for any other host (the key never goes anywhere else).
pub fn source_headers(host: &str, coingecko_key: Option<&CoinGeckoKey>) -> Vec<(&'static str, String)> {
    if !host.eq_ignore_ascii_case(COINGECKO_HOST) {
        return vec![];
    }
    match coingecko_key {
        Some(CoinGeckoKey::Demo(k)) if !k.is_empty() => vec![("x-cg-demo-api-key", k.to_string())],
        Some(CoinGeckoKey::Pro(k)) if !k.is_empty() => vec![("x-cg-pro-api-key", k.to_string())],
        _ => vec![],
    }
}

/// The URL actually requested for a source URL. With a Pro key, a request for
/// `COINGECKO_HOST` goes to `COINGECKO_PRO_HOST` (same path and query): a route,
/// like the WARP fallback, so what the witness signs is still the rule's URL.
pub fn request_url(url: &reqwest::Url, coingecko_key: Option<&CoinGeckoKey>) -> String {
    match coingecko_key {
        Some(CoinGeckoKey::Pro(k)) if !k.is_empty() && url.host_str().is_some_and(|h| h.eq_ignore_ascii_case(COINGECKO_HOST)) => {
            let mut u = url.clone();
            match u.set_host(Some(COINGECKO_PRO_HOST)) {
                Ok(()) => u.to_string(),
                Err(_) => url.to_string(),
            }
        }
        _ => url.to_string(),
    }
}

/// Fetch `raw` (at most `max_bytes`), or say why not. With `proxy` (a
/// `socks5://` URL, e.g. a local WARP tunnel), the request leaves through it;
/// the address is still resolved, checked and pinned here first.
pub async fn fetch(raw: &str, max_bytes: usize, timeout: Duration, proxy: Option<&str>, headers: &[(&'static str, String)]) -> Result<Fetched, FetchError> {
    let (u, host) = check_url(raw)?;
    // Every address the name resolves to must be public, and we connect to the one we checked.
    let addrs = resolve_public(&host, Duration::from_secs(5)).await?;
    let mut builder = reqwest::Client::builder();
    if let Some(p) = proxy {
        // socks5:// (not socks5h://): the proxy gets the address we checked, not the name.
        builder = builder.proxy(reqwest::Proxy::all(p).map_err(|e| FetchError::Failed(format!("proxy: {e}")))?);
    } else {
        builder = builder.no_proxy();
    }
    let client = builder
        .https_only(true)
        .redirect(reqwest::redirect::Policy::none())
        .resolve(&host, addrs[0])
        .user_agent(USER_AGENT)
        .connect_timeout(Duration::from_secs(5))
        .timeout(timeout)
        .build()
        .map_err(|e| FetchError::Failed(format!("client: {e}")))?;
    let mut req = client.get(u);
    for (name, value) in headers {
        req = req.header(*name, value);
    }
    let resp = req.send().await.map_err(|e| FetchError::Failed(format!("request: {e}")))?;
    let status = resp.status().as_u16();
    let content_type = resp.headers().get("content-type").and_then(|v| v.to_str().ok()).map(str::to_string);
    let retry_after = resp.headers().get("retry-after").and_then(|v| v.to_str().ok()).and_then(|v| v.trim().parse::<u64>().ok());
    if resp.content_length().is_some_and(|n| n as usize > max_bytes) {
        return Ok(Fetched { status, content_type, body: vec![0; max_bytes + 1], retry_after });
    }
    let mut body = Vec::new();
    let mut stream = resp.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|e| FetchError::Failed(format!("body: {e}")))?;
        body.extend_from_slice(&chunk);
        if body.len() > max_bytes {
            // The check engine reports this as too large (FETCH_FAILED).
            body.truncate(max_bytes + 1);
            break;
        }
    }
    Ok(Fetched { status, content_type, body, retry_after })
}

#[cfg(test)]
mod tests {
    use super::*;
    // The address rule lives in the SDK, shared with the witness-endpoint client.
    use predicant_sdk::net::is_public;

    #[test]
    fn only_public_addresses() {
        for bad in ["127.0.0.1", "10.1.2.3", "172.16.0.1", "192.168.1.1", "169.254.169.254", "100.100.100.100", "0.0.0.0",
                    "255.255.255.255", "198.18.0.1", "224.0.0.1", "::1", "fd00::1", "fe80::1", "::ffff:10.0.0.1", "64:ff9b::a00:1"] {
            assert!(!is_public(bad.parse().unwrap()), "{bad}");
        }
        for good in ["8.8.8.8", "151.101.1.1", "2606:4700::1111"] {
            assert!(is_public(good.parse().unwrap()), "{good}");
        }
    }

    #[test]
    fn the_coingecko_key_goes_to_coingecko_only() {
        let demo = CoinGeckoKey::Demo("k".into());
        let pro = CoinGeckoKey::Pro("p".into());
        assert_eq!(source_headers("api.coingecko.com", Some(&demo)), vec![("x-cg-demo-api-key", "k".to_string())]);
        assert_eq!(source_headers("API.coingecko.com", Some(&pro)), vec![("x-cg-pro-api-key", "p".to_string())]);
        for key in [&demo, &pro] {
            assert!(source_headers("api.geckoterminal.com", Some(key)).is_empty());
            assert!(source_headers("api.coingecko.com.evil.example", Some(key)).is_empty());
            assert!(source_headers("pro-api.coingecko.com", Some(key)).is_empty(), "only for the rule's own host");
        }
        assert!(source_headers("api.coingecko.com", None).is_empty());
        assert!(source_headers("api.coingecko.com", Some(&CoinGeckoKey::Demo(String::new()))).is_empty());
        assert!(source_headers("api.coingecko.com", Some(&CoinGeckoKey::Pro(String::new()))).is_empty());
    }

    #[test]
    fn a_pro_key_routes_coingecko_to_its_paid_host_only() {
        let u = |s: &str| reqwest::Url::parse(s).unwrap();
        let src = "https://api.coingecko.com/api/v3/simple/token_price/solana?contract_addresses=So11111111111111111111111111111111111111112&vs_currencies=usd&include_24hr_vol=true";
        let pro = CoinGeckoKey::Pro("p".into());
        assert_eq!(
            request_url(&u(src), Some(&pro)),
            "https://pro-api.coingecko.com/api/v3/simple/token_price/solana?contract_addresses=So11111111111111111111111111111111111111112&vs_currencies=usd&include_24hr_vol=true"
        );
        assert_eq!(request_url(&u(src), Some(&CoinGeckoKey::Demo("k".into()))), src);
        assert_eq!(request_url(&u(src), None), src);
        let other = "https://api.geckoterminal.com/api/v2/networks/solana/tokens/So11111111111111111111111111111111111111112";
        assert_eq!(request_url(&u(other), Some(&pro)), other);
        assert_eq!(request_url(&u(src), Some(&CoinGeckoKey::Pro(String::new()))), src);
    }

    #[test]
    fn only_https_host_names() {
        assert!(check_url("https://statsapi.mlb.com/api/v1/schedule").is_ok());
        for bad in ["http://statsapi.mlb.com/", "https://127.0.0.1/", "https://[::1]/", "https://localhost/", "https://router/",
                    "https://user:pw@example.com/", "https://example.com:8443/", "https://metadata.google.internal/", "file:///etc/passwd"] {
            assert!(check_url(bad).is_err(), "{bad}");
        }
    }
}
