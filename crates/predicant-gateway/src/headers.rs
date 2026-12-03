//! Response headers: browser security headers on everything the gateway
//! serves (the web app and the API), and CORS for the public API.
//!
//! The API is meant to be called from any site, with no cookies or other
//! credentials, so CORS allows any origin but never credentials.

use axum::http::{HeaderName, HeaderValue, Method};
use axum::Router;
use tower_http::cors::{Any, CorsLayer};
use tower_http::set_header::SetResponseHeaderLayer;

/// The web app's Content-Security-Policy. Scripts come from the gateway
/// itself, styles and fonts from it and Google Fonts (the wallet modal's
/// font); the app talks to Solana RPC and to witnesses,
/// whose endpoints are any https host registered on chain, so connections
/// may go to any https/wss origin plus `extra_connect` (e.g. a local RPC).
pub fn content_security_policy(extra_connect: &[String]) -> String {
    let mut connect = vec!["'self'".to_string(), "https:".into(), "wss:".into()];
    connect.extend(extra_connect.iter().cloned());
    format!(
        "default-src 'self'; script-src 'self' 'wasm-unsafe-eval'; style-src 'self' https://fonts.googleapis.com; img-src 'self' data: blob: https:; \
         font-src 'self' data: https://fonts.gstatic.com; connect-src {}; worker-src 'self' blob:; frame-src 'none'; frame-ancestors 'none'; \
         object-src 'none'; base-uri 'self'; form-action 'self'",
        connect.join(" ")
    )
}

/// Origins to allow besides https/wss for an RPC URL that isn't https (a
/// local validator): the URL's origin and its WebSocket twin.
pub fn rpc_connect_sources(rpc: &str) -> Vec<String> {
    let Ok(u) = reqwest::Url::parse(rpc) else { return vec![] };
    if u.scheme() != "http" {
        return vec![];
    }
    let origin = u.origin().ascii_serialization();
    let ws_port = u.port().map(|p| p + 1);
    let ws = match ws_port {
        Some(p) => format!("ws://{}:{p}", u.host_str().unwrap_or("")),
        None => format!("ws://{}", u.host_str().unwrap_or("")),
    };
    vec![origin, ws]
}

/// CORS for the public API: any origin, no credentials.
pub fn cors() -> CorsLayer {
    CorsLayer::new()
        .allow_origin(Any)
        .allow_methods([Method::GET, Method::POST, Method::OPTIONS])
        .allow_headers(Any)
        .allow_credentials(false)
        .expose_headers([
            HeaderName::from_static("payment-required"),
            HeaderName::from_static("payment-response"),
            HeaderName::from_static("retry-after"),
        ])
}

/// Add the security headers to every response of `app`.
pub fn secure<S: Clone + Send + Sync + 'static>(app: Router<S>, csp: &str) -> Router<S> {
    let set = |name: &'static str, value: HeaderValue| SetResponseHeaderLayer::if_not_present(HeaderName::from_static(name), value);
    app.layer(set("content-security-policy", HeaderValue::from_str(csp).expect("CSP is header-safe")))
        .layer(set("x-frame-options", HeaderValue::from_static("DENY")))
        .layer(set("x-content-type-options", HeaderValue::from_static("nosniff")))
        .layer(set("referrer-policy", HeaderValue::from_static("strict-origin-when-cross-origin")))
        .layer(set("strict-transport-security", HeaderValue::from_static("max-age=31536000")))
        .layer(set("permissions-policy", HeaderValue::from_static("camera=(), microphone=(), geolocation=(), payment=()")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::http::{Request, StatusCode};
    use axum::routing::get;
    use tower::ServiceExt;

    fn app() -> Router {
        let api = Router::new().route("/v1/health", get(|| async { "ok" })).layer(cors());
        let dir = std::env::temp_dir().join(format!("predicant-headers-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("index.html"), "<!doctype html><title>t</title>").unwrap();
        let app = api.fallback_service(tower_http::services::ServeDir::new(&dir).fallback(tower_http::services::ServeFile::new(dir.join("index.html"))));
        secure(app, &content_security_policy(&rpc_connect_sources("http://127.0.0.1:8899")))
    }

    #[tokio::test]
    async fn the_web_app_and_api_send_security_headers() {
        for path in ["/", "/markets/abc", "/v1/health"] {
            let r = app().oneshot(Request::get(path).body(Body::empty()).unwrap()).await.unwrap();
            assert_eq!(r.status(), StatusCode::OK, "{path}");
            let h = r.headers();
            let csp = h["content-security-policy"].to_str().unwrap();
            assert!(csp.contains("frame-ancestors 'none'") && csp.contains("script-src 'self'") && csp.contains("object-src 'none'"), "{csp}");
            assert!(csp.contains("http://127.0.0.1:8899") && csp.contains("ws://127.0.0.1:8900"));
            assert!(!csp.contains("unsafe-inline") && !csp.contains("'unsafe-eval'"));
            assert_eq!(h["x-frame-options"], "DENY");
            assert_eq!(h["x-content-type-options"], "nosniff");
            assert_eq!(h["referrer-policy"], "strict-origin-when-cross-origin");
            assert!(h["strict-transport-security"].to_str().unwrap().starts_with("max-age="));
        }
    }

    #[tokio::test]
    async fn cors_is_open_to_any_origin_without_credentials() {
        let pre = Request::builder()
            .method(Method::OPTIONS)
            .uri("/v1/health")
            .header("origin", "https://elsewhere.example")
            .header("access-control-request-method", "POST")
            .header("access-control-request-headers", "content-type,payment-signature")
            .body(Body::empty())
            .unwrap();
        let r = app().oneshot(pre).await.unwrap();
        assert_eq!(r.headers()["access-control-allow-origin"], "*");
        assert!(!r.headers().contains_key("access-control-allow-credentials"));
        let get = Request::get("/v1/health").header("origin", "https://elsewhere.example").body(Body::empty()).unwrap();
        let r = app().oneshot(get).await.unwrap();
        assert_eq!(r.headers()["access-control-allow-origin"], "*");
        assert!(!r.headers().contains_key("access-control-allow-credentials"));
        // A 429's Retry-After is readable from other origins.
        assert!(r.headers()["access-control-expose-headers"].to_str().unwrap().contains("retry-after"));
        assert!(rpc_connect_sources("https://api.devnet.solana.com").is_empty());
    }
}
