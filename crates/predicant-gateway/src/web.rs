//! The web app's files (`--web-dir`): real files as they are, every other
//! path to index.html (the app routes in the browser). Text files say they are
//! UTF-8, so the agent files (`/llms.txt`, `/llms-full.txt`, `/skill.md`, from
//! `web/public`) read the same in a browser as in a program.

use std::path::Path;

use axum::http::{header, HeaderValue};
use axum::response::Response;
use axum::Router;
use tower_http::services::{ServeDir, ServeFile};

/// Add `charset=utf-8` to a text response that names no charset.
async fn utf8_text(mut r: Response) -> Response {
    let ct = r.headers().get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).unwrap_or("").to_string();
    if ct.starts_with("text/") && !ct.contains("charset") {
        if let Ok(v) = HeaderValue::from_str(&format!("{ct}; charset=utf-8")) {
            r.headers_mut().insert(header::CONTENT_TYPE, v);
        }
    }
    r
}

/// The web app at `dir`, for the gateway router's fallback.
pub fn service(dir: &Path) -> Router {
    let index = dir.join("index.html");
    Router::new()
        .fallback_service(ServeDir::new(dir).fallback(ServeFile::new(index)))
        .layer(axum::middleware::map_response(utf8_text))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::http::{Request, StatusCode};
    use tower::ServiceExt;

    /// A web dir like the built app's: index.html plus the agent files from web/public.
    fn dir() -> std::path::PathBuf {
        let public = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../web/public");
        let d = std::env::temp_dir().join(format!("predicant-web-{}-{}", std::process::id(), rand_suffix()));
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("index.html"), "<!doctype html><title>app</title>").unwrap();
        for f in ["llms.txt", "skill.md"] {
            std::fs::copy(public.join(f), d.join(f)).unwrap_or_else(|e| panic!("web/public/{f}: {e}"));
        }
        d
    }

    fn rand_suffix() -> u64 {
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos() as u64
    }

    async fn get(app: &Router, path: &str) -> (StatusCode, String, String) {
        let r = app.clone().oneshot(Request::get(path).body(Body::empty()).unwrap()).await.unwrap();
        let status = r.status();
        let ct = r.headers().get(header::CONTENT_TYPE).map(|v| v.to_str().unwrap().to_string()).unwrap_or_default();
        let body = axum::body::to_bytes(r.into_body(), 1 << 20).await.unwrap();
        (status, ct, String::from_utf8_lossy(&body).into_owned())
    }

    #[tokio::test]
    async fn agent_files_are_served_as_text_not_the_app() {
        let app = service(&dir());
        let (s, ct, body) = get(&app, "/llms.txt").await;
        assert_eq!(s, StatusCode::OK);
        assert_eq!(ct, "text/plain; charset=utf-8");
        assert!(body.starts_with("# Predicant") && !body.contains("<!doctype html>"), "{}", &body[..80.min(body.len())]);
        assert!(body.contains("/mcp") && body.contains("/skill.md"));

        let (s, ct, body) = get(&app, "/skill.md").await;
        assert_eq!(s, StatusCode::OK);
        assert_eq!(ct, "text/markdown; charset=utf-8");
        assert!(body.starts_with("---\nname: predicant") && !body.contains("<!doctype html>"));
        assert!(body.contains("verify_market") && body.contains("untrusted"));

        // Everything else is still the app.
        let (s, ct, body) = get(&app, "/markets/abc").await;
        assert_eq!(s, StatusCode::OK);
        assert!(ct.starts_with("text/html") && ct.contains("charset=utf-8") && body.contains("<title>app</title>"));
    }

    #[tokio::test]
    async fn every_mcp_tool_the_agent_files_name_exists() {
        // Every `build_*` name in backticks must be a served tool, and the core tools
        // must be named. verify_market may be named before the gateway has it: the
        // files say to check tools/list and fall back to describe_market.
        let names: Vec<String> = crate::mcp::discovery(axum::http::HeaderMap::new()).await.0["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].as_str().unwrap().to_string())
            .collect();
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let mut files = vec![root.join("web/public/skill.md"), root.join("web/public/llms.txt")];
        for e in std::fs::read_dir(root.join("skills")).unwrap() {
            let dir = e.unwrap().path();
            if dir.is_dir() {
                files.push(dir.join("SKILL.md"));
            }
        }
        assert!(files.len() >= 6, "expected the four skills in skills/");
        for f in files {
            let text = std::fs::read_to_string(&f).unwrap_or_else(|e| panic!("{}: {e}", f.display()));
            let ticked: Vec<&str> = text.split('`').skip(1).step_by(2).collect();
            for t in ticked.iter().filter(|t| t.starts_with("build_") && t.chars().all(|c| c.is_ascii_lowercase() || c == '_')) {
                assert!(names.iter().any(|n| n == t), "{}: no MCP tool `{t}`", f.display());
            }
            if f.ends_with("skill.md") {
                for core in ["find_markets", "describe_market", "quote", "build_order", "positions", "verify_market"] {
                    assert!(ticked.contains(&core), "{}: doesn't name `{core}`", f.display());
                }
            }
        }
    }
}
