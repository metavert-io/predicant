//! Fetching a URL the way a witness must: https only, public addresses only
//! (no SSRF into private networks), the checked address pinned for the
//! connection (no DNS rebinding), no redirects, no cookies, a size cap and a
//! timeout.

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::time::Duration;

use futures::StreamExt;

pub const USER_AGENT: &str = concat!("predicant-witness/", env!("CARGO_PKG_VERSION"), " (+https://github.com/metavert-io/predicant)");

pub struct Fetched {
    pub status: u16,
    pub content_type: Option<String>,
    pub body: Vec<u8>,
}

#[derive(Debug)]
pub enum FetchError {
    /// The request itself is not allowed (not https, private address...). Never signed.
    Refused(String),
    /// The site could not be read (timeout, too large, connection failed). Signed as FETCH_FAILED.
    Failed(String),
}

/// Addresses a witness may connect to: globally routable unicast only.
pub fn is_public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => is_public_v4(v4),
        IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                return is_public_v4(v4);
            }
            let s = v6.segments();
            !(v6.is_unspecified()
                || v6.is_loopback()
                || v6.is_multicast()
                || (s[0] & 0xfe00) == 0xfc00 // unique local
                || (s[0] & 0xffc0) == 0xfe80 // link local
                || (s[0] == 0x2001 && s[1] == 0x0db8) // documentation
                || (s[0] == 0x0064 && s[1] == 0xff9b) // NAT64
                || (s[0] == 0x2002) // 6to4 (embeds an IPv4 address)
                || (s[0] == 0x2001 && s[1] == 0)) // Teredo
        }
    }
}

fn is_public_v4(ip: Ipv4Addr) -> bool {
    let o = ip.octets();
    !(ip.is_unspecified()
        || ip.is_loopback()
        || ip.is_private()
        || ip.is_link_local()
        || ip.is_broadcast()
        || ip.is_documentation()
        || ip.is_multicast()
        || o[0] == 0
        || (o[0] == 100 && (o[1] & 0xc0) == 64) // CGNAT 100.64/10 (Tailscale lives here)
        || (o[0] == 192 && o[1] == 0 && o[2] == 0) // IETF protocol assignments
        || (o[0] == 198 && (o[1] & 0xfe) == 18) // benchmarking
        || o[0] >= 240) // reserved
}

/// Check that `raw` is a URL a witness may fetch; returns (url, host).
pub fn check_url(raw: &str) -> Result<(url::Url, String), FetchError> {
    let u = url::Url::parse(raw).map_err(|e| FetchError::Refused(format!("bad URL: {e}")))?;
    if u.scheme() != "https" {
        return Err(FetchError::Refused("only https URLs".into()));
    }
    if !u.username().is_empty() || u.password().is_some() {
        return Err(FetchError::Refused("no credentials in URLs".into()));
    }
    if u.port().is_some_and(|p| p != 443) {
        return Err(FetchError::Refused("only port 443".into()));
    }
    let host = match u.host() {
        Some(url::Host::Domain(d)) => d.to_ascii_lowercase(),
        Some(_) => return Err(FetchError::Refused("use a host name, not an IP address".into())),
        None => return Err(FetchError::Refused("no host".into())),
    };
    if host == "localhost" || host.ends_with(".localhost") || host.ends_with(".local") || host.ends_with(".internal")
        || !host.contains('.')
    {
        return Err(FetchError::Refused("not a public host".into()));
    }
    Ok((u, host))
}

/// Statuses that mean "this network is blocked", worth retrying by another route.
pub fn looks_blocked(status: u16) -> bool {
    matches!(status, 401 | 403 | 429 | 451 | 503)
}

/// Fetch `raw` (at most `max_bytes`), or say why not. With `proxy` (a
/// `socks5://` URL, e.g. a local WARP tunnel), the request leaves through it;
/// the address is still resolved, checked and pinned here first.
pub async fn fetch(raw: &str, max_bytes: usize, timeout: Duration, proxy: Option<&str>) -> Result<Fetched, FetchError> {
    let (u, host) = check_url(raw)?;
    let addrs: Vec<SocketAddr> = tokio::time::timeout(Duration::from_secs(5), tokio::net::lookup_host((host.as_str(), 443)))
        .await
        .map_err(|_| FetchError::Failed("DNS timeout".into()))?
        .map_err(|e| FetchError::Failed(format!("DNS: {e}")))?
        .collect();
    if addrs.is_empty() {
        return Err(FetchError::Failed("DNS: no addresses".into()));
    }
    // Every address the name resolves to must be public, and we connect to the one we checked.
    if let Some(bad) = addrs.iter().find(|a| !is_public(a.ip())) {
        return Err(FetchError::Refused(format!("{host} resolves to a non-public address {}", bad.ip())));
    }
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
    let resp = client.get(u).send().await.map_err(|e| FetchError::Failed(format!("request: {e}")))?;
    let status = resp.status().as_u16();
    let content_type = resp.headers().get("content-type").and_then(|v| v.to_str().ok()).map(str::to_string);
    if resp.content_length().is_some_and(|n| n as usize > max_bytes) {
        return Ok(Fetched { status, content_type, body: vec![0; max_bytes + 1] });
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
    Ok(Fetched { status, content_type, body })
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn only_https_host_names() {
        assert!(check_url("https://statsapi.mlb.com/api/v1/schedule").is_ok());
        for bad in ["http://statsapi.mlb.com/", "https://127.0.0.1/", "https://[::1]/", "https://localhost/", "https://router/",
                    "https://user:pw@example.com/", "https://example.com:8443/", "https://metadata.google.internal/", "file:///etc/passwd"] {
            assert!(check_url(bad).is_err(), "{bad}");
        }
    }
}
