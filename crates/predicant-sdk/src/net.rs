//! Rules for talking to hosts that strangers choose: a witness's source page,
//! or a witness endpoint registered on chain. Only https on port 443, only
//! host names (no IP literals, no local names), and every address the name
//! resolves to must be public. Callers connect to the address that was checked
//! (`reqwest::ClientBuilder::resolve`), so the name can't be re-pointed at a
//! private address between the check and the connection.

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::time::Duration;

/// Why a host can't be used.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NetError {
    /// Not allowed at all (not https, a private address...).
    Refused(String),
    /// Allowed, but it couldn't be resolved (timeout, no addresses).
    Failed(String),
}

impl std::fmt::Display for NetError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            NetError::Refused(m) | NetError::Failed(m) => f.write_str(m),
        }
    }
}

/// Addresses we may connect to: globally routable unicast only.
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

/// Check that `raw` is an https URL on port 443 with a public-looking host
/// name and no credentials; returns (url, lower-case host).
pub fn check_public_url(raw: &str) -> Result<(reqwest::Url, String), NetError> {
    let u = reqwest::Url::parse(raw).map_err(|e| NetError::Refused(format!("bad URL: {e}")))?;
    if u.scheme() != "https" {
        return Err(NetError::Refused("only https URLs".into()));
    }
    if !u.username().is_empty() || u.password().is_some() {
        return Err(NetError::Refused("no credentials in URLs".into()));
    }
    if u.port().is_some_and(|p| p != 443) {
        return Err(NetError::Refused("only port 443".into()));
    }
    if u.host_str().is_none() {
        return Err(NetError::Refused("no host".into()));
    }
    // `domain()` is None for IPv4 and IPv6 literals.
    let Some(host) = u.domain().map(str::to_ascii_lowercase) else {
        return Err(NetError::Refused("use a host name, not an IP address".into()));
    };
    if host == "localhost" || host.ends_with(".localhost") || host.ends_with(".local") || host.ends_with(".internal")
        || !host.contains('.')
    {
        return Err(NetError::Refused("not a public host".into()));
    }
    Ok((u, host))
}

/// Resolve `host` on port 443 and refuse it unless every address is public.
/// Connect to the first returned address (pin it with `resolve`).
pub async fn resolve_public(host: &str, timeout: Duration) -> Result<Vec<SocketAddr>, NetError> {
    let addrs: Vec<SocketAddr> = tokio::time::timeout(timeout, tokio::net::lookup_host((host, 443)))
        .await
        .map_err(|_| NetError::Failed("DNS timeout".into()))?
        .map_err(|e| NetError::Failed(format!("DNS: {e}")))?
        .collect();
    if addrs.is_empty() {
        return Err(NetError::Failed("DNS: no addresses".into()));
    }
    if let Some(bad) = addrs.iter().find(|a| !is_public(a.ip())) {
        return Err(NetError::Refused(format!("{host} resolves to a non-public address {}", bad.ip())));
    }
    Ok(addrs)
}

/// At most `max_chars` of `s`, with control characters replaced, for text
/// from a stranger that goes into a log line or an answer.
pub fn clip(s: &str, max_chars: usize) -> String {
    let mut out: String = s.chars().take(max_chars).map(|c| if c.is_control() { ' ' } else { c }).collect();
    if s.chars().count() > max_chars {
        out.push('…');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registered_endpoints_must_be_public_https_host_names() {
        assert!(check_public_url("https://witness.example.org/witness/1").is_ok());
        assert!(check_public_url("https://witness.example.org:443/w").is_ok());
        for bad in ["http://witness.example.org/", "https://127.0.0.1/", "https://[::1]/", "https://169.254.169.254/",
                    "https://localhost/", "https://a.localhost/", "https://box.local/", "https://metadata.google.internal/",
                    "https://router/", "https://user:pw@witness.example.org/", "https://witness.example.org:8790/",
                    "file:///etc/passwd", "not a url"] {
            assert!(matches!(check_public_url(bad), Err(NetError::Refused(_))), "{bad}");
        }
    }

    #[tokio::test]
    async fn names_that_resolve_to_private_addresses_are_refused() {
        // "localhost" resolves locally (no network): loopback is never public.
        let e = resolve_public("localhost", Duration::from_secs(5)).await.unwrap_err();
        assert!(matches!(e, NetError::Refused(ref m) if m.contains("non-public")), "{e:?}");
    }

    #[test]
    fn stranger_text_is_clipped_and_flattened() {
        assert_eq!(clip("short", 10), "short");
        let long = "x".repeat(5000);
        assert_eq!(clip(&long, 200).chars().count(), 201);
        assert_eq!(clip("a\nb\u{1b}[31m", 50), "a b [31m");
    }
}
