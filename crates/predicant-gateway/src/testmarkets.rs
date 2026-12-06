//! Test markets: the operator's own mark, kept by the gateway, on markets its
//! tests created. The post-deploy live end-to-end run (scripts/canary.sh,
//! web/e2e-live) creates a real devnet market every time; it marks each one
//! here right after creating it, so interfaces can leave them out of their
//! lists. Nothing is guessed from a title or a creator: a market is a test
//! market only when the operator said so (`POST /v1/ops/test-markets`).
//!
//! The mark is off-chain and changes nothing on chain: the market still trades,
//! settles and redeems, and opens by its address. Market views carry
//! `test: true`; `/v1/trades` without a market leaves test markets' orders out
//! (the market's own page still gets them), `/v1/totals` doesn't count them,
//! and `/v1/stats` counts them as "ours" (the operator's own activity).
//!
//! Stored in MongoDB (`test_markets`, one document per market), which
//! `reindex` doesn't drop: unlike the rest of the cache, the chain can't
//! rebuild it. Without MongoDB, in the JSON file `PREDICANT_TEST_MARKETS_FILE`
//! names (a list of addresses), or else in memory only, until the next start.

use std::collections::HashSet;
use std::str::FromStr;

use anchor_lang::prelude::Pubkey;
use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use mongodb::bson::{doc, Document};
use serde::Deserialize;
use serde_json::json;

use crate::state::Shared;

pub const COLLECTION: &str = "test_markets";
/// Addresses one request may mark or clear.
pub const MAX_PER_REQUEST: usize = 500;
/// The file kept without MongoDB.
const FILE_ENV: &str = "PREDICANT_TEST_MARKETS_FILE";

/// Where the marks are kept.
enum Store {
    Mongo(mongodb::Database),
    File(std::path::PathBuf),
    Memory,
}

impl Store {
    fn of(st: &Shared) -> Store {
        if let Some(db) = &st.db {
            return Store::Mongo(db.clone());
        }
        match std::env::var(FILE_ENV).ok().map(|p| p.trim().to_string()).filter(|p| !p.is_empty()) {
            Some(p) => Store::File(p.into()),
            None => Store::Memory,
        }
    }

    fn name(&self) -> &'static str {
        match self {
            Store::Mongo(_) => "mongodb",
            Store::File(_) => "file",
            Store::Memory => "memory",
        }
    }
}

/// The addresses in a kept file (a JSON array of base58 strings); unreadable entries are skipped.
fn parse_file(text: &str) -> HashSet<Pubkey> {
    serde_json::from_str::<Vec<String>>(text).unwrap_or_default().iter().filter_map(|s| Pubkey::from_str(s).ok()).collect()
}

/// The whole set as the file keeps it: sorted, so the file only changes when the set does.
fn file_text(set: &HashSet<Pubkey>) -> String {
    let mut v: Vec<String> = set.iter().map(|k| k.to_string()).collect();
    v.sort();
    serde_json::to_string_pretty(&v).unwrap_or_else(|_| "[]".into())
}

/// Write the file next to itself, then move it into place (a crash never leaves half a file).
fn write_file(path: &std::path::Path, set: &HashSet<Pubkey>) -> std::io::Result<()> {
    if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, file_text(set))?;
    std::fs::rename(&tmp, path)
}

/// At start: the kept marks into the cache.
pub async fn load(st: &Shared) {
    let set: HashSet<Pubkey> = match Store::of(st) {
        Store::Mongo(db) => {
            use futures::TryStreamExt;
            match db.collection::<Document>(COLLECTION).find(doc! {}).await {
                Ok(cur) => {
                    let docs: Vec<Document> = cur.try_collect().await.unwrap_or_default();
                    docs.iter().filter_map(|d| d.get_str("_id").ok()).filter_map(|s| Pubkey::from_str(s).ok()).collect()
                }
                Err(e) => {
                    tracing::warn!("test markets not read: {}", crate::logs::mask(&e.to_string()));
                    return;
                }
            }
        }
        Store::File(p) => match std::fs::read_to_string(&p) {
            Ok(t) => parse_file(&t),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => HashSet::new(),
            Err(e) => {
                tracing::warn!("test markets not read from {}: {e}", p.display());
                return;
            }
        },
        Store::Memory => return,
    };
    if !set.is_empty() {
        tracing::info!("{} markets marked as test markets", set.len());
    }
    st.cache.write().await.test_markets = set;
}

/// Mark (`test`) or clear `keys`, kept first, then in the cache. Returns how many changed.
pub async fn set(st: &Shared, keys: &[Pubkey], test: bool) -> Result<usize, String> {
    let store = Store::of(st);
    // One change at a time, so the file always holds the whole set.
    let _g = WRITES.lock().await;
    let now_set = st.cache.read().await.test_markets.clone();
    let changing: Vec<Pubkey> = {
        let mut seen = HashSet::new();
        keys.iter().filter(|k| seen.insert(**k) && now_set.contains(k) != test).copied().collect()
    };
    if changing.is_empty() {
        return Ok(0);
    }
    match &store {
        Store::Mongo(db) => {
            let coll = db.collection::<Document>(COLLECTION);
            let ids: Vec<String> = changing.iter().map(|k| k.to_string()).collect();
            if test {
                let at = mongodb::bson::DateTime::now();
                for id in &ids {
                    coll.replace_one(doc! {"_id": id}, doc! {"_id": id, "at": at}).upsert(true).await.map_err(|e| crate::logs::mask(&e.to_string()))?;
                }
            } else {
                coll.delete_many(doc! {"_id": {"$in": ids}}).await.map_err(|e| crate::logs::mask(&e.to_string()))?;
            }
        }
        Store::File(p) => {
            let mut next = now_set.clone();
            for k in &changing {
                if test {
                    next.insert(*k);
                } else {
                    next.remove(k);
                }
            }
            write_file(p, &next).map_err(|e| format!("{}: {e}", p.display()))?;
        }
        Store::Memory => {}
    }
    {
        let mut c = st.cache.write().await;
        for k in &changing {
            if test {
                c.test_markets.insert(*k);
            } else {
                c.test_markets.remove(k);
            }
        }
    }
    // /v1/stats counts test markets apart: the next answer is computed afresh.
    *st.stats_memo.lock().await = None;
    Ok(changing.len())
}

static WRITES: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Req {
    markets: Vec<String>,
    /// true marks them, false clears the mark. Default true.
    #[serde(default = "yes")]
    test: bool,
}

fn yes() -> bool {
    true
}

/// `POST /v1/ops/test-markets` `{markets: [address…], test?: bool}`: mark the
/// markets as test markets (or clear the mark with `test: false`). Operator's
/// token only; off (404) when `PREDICANT_OPS_TOKEN` isn't set.
pub async fn update(State(st): State<Shared>, headers: HeaderMap, body: Bytes) -> Response {
    apply(&st, &headers, &body, crate::opsevents::ops_token().as_deref()).await
}

/// `update` with the token given, so tests needn't touch the environment.
pub async fn apply(st: &Shared, headers: &HeaderMap, body: &[u8], token: Option<&str>) -> Response {
    let err = |code: StatusCode, m: String| (code, Json(json!({"error": m}))).into_response();
    let Some(token) = token else {
        return err(StatusCode::NOT_FOUND, "the test-markets route is off: the operator hasn't set PREDICANT_OPS_TOKEN".into());
    };
    if !crate::opsevents::authorized(headers, Some(token)) {
        return err(StatusCode::UNAUTHORIZED, "marking test markets needs the operator's token (Authorization: Bearer <token>)".into());
    }
    let req: Req = match serde_json::from_slice(body) {
        Ok(r) => r,
        Err(e) => return err(StatusCode::BAD_REQUEST, format!("the body is {{\"markets\": [\"<address>\", …], \"test\": true|false}}: {e}")),
    };
    if req.markets.is_empty() {
        return err(StatusCode::BAD_REQUEST, "markets is empty: name at least one market address".into());
    }
    if req.markets.len() > MAX_PER_REQUEST {
        return err(StatusCode::BAD_REQUEST, format!("at most {MAX_PER_REQUEST} markets a request"));
    }
    let mut keys = Vec::with_capacity(req.markets.len());
    for a in &req.markets {
        match Pubkey::from_str(a.trim()) {
            Ok(k) => keys.push(k),
            Err(_) => return err(StatusCode::BAD_REQUEST, format!("not an address: {a}")),
        }
    }
    let changed = match set(st, &keys, req.test).await {
        Ok(n) => n,
        Err(e) => return err(StatusCode::SERVICE_UNAVAILABLE, format!("couldn't keep the change (nothing changed): {e}")),
    };
    let c = st.cache.read().await;
    // A market just created may not be indexed yet: it's marked all the same.
    let mut unknown: Vec<String> = keys.iter().filter(|k| !c.markets.contains_key(k)).map(|k| k.to_string()).collect();
    unknown.dedup();
    let markets: Vec<String> = keys.iter().map(|k| k.to_string()).collect();
    tracing::info!("{} {} market(s) as test markets ({changed} changed)", if req.test { "marked" } else { "cleared" }, markets.len());
    Json(json!({
        "test": req.test,
        "markets": markets,
        "changed": changed,
        "not_indexed": unknown,
        "total": c.test_markets.len(),
        "stored": Store::of(st).name(),
    }))
    .into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::AppState;

    const TOKEN: &str = "an-ops-token-of-some-length";

    fn auth(t: &str) -> HeaderMap {
        let mut h = HeaderMap::new();
        h.insert("authorization", format!("Bearer {t}").parse().unwrap());
        h
    }

    async fn call(st: &Shared, h: &HeaderMap, body: serde_json::Value, token: Option<&str>) -> (StatusCode, serde_json::Value) {
        let r = apply(st, h, body.to_string().as_bytes(), token).await;
        let code = r.status();
        let bytes = axum::body::to_bytes(r.into_body(), 1 << 20).await.unwrap();
        (code, serde_json::from_slice(&bytes).unwrap())
    }

    #[tokio::test]
    async fn the_route_needs_the_operators_token() {
        let st = AppState::for_tests();
        let k = Pubkey::new_unique().to_string();
        let body = json!({"markets": [k]});
        assert_eq!(call(&st, &HeaderMap::new(), body.clone(), None).await.0, StatusCode::NOT_FOUND, "off without a token configured");
        assert_eq!(call(&st, &HeaderMap::new(), body.clone(), Some(TOKEN)).await.0, StatusCode::UNAUTHORIZED, "no token");
        assert_eq!(call(&st, &auth("a-wrong-token-of-some-length"), body.clone(), Some(TOKEN)).await.0, StatusCode::UNAUTHORIZED, "wrong token");
        assert!(st.cache.read().await.test_markets.is_empty(), "nothing marked by a refused request");
        let mut h = HeaderMap::new();
        h.insert("x-ops-token", TOKEN.parse().unwrap());
        assert_eq!(call(&st, &h, body, Some(TOKEN)).await.0, StatusCode::OK, "X-Ops-Token works too");
    }

    #[tokio::test]
    async fn bad_requests_are_refused_and_change_nothing() {
        let st = AppState::for_tests();
        let h = auth(TOKEN);
        let k = Pubkey::new_unique().to_string();
        for (body, why) in [
            (json!({"markets": [k, "not-an-address"]}), "a bad address"),
            (json!({"markets": []}), "no markets"),
            (json!({"market": k}), "the wrong field"),
            (json!({"markets": [k], "test": "yes"}), "test isn't a boolean"),
            (json!({"markets": vec![k.clone(); MAX_PER_REQUEST + 1]}), "too many"),
        ] {
            let (code, v) = call(&st, &h, body, Some(TOKEN)).await;
            assert_eq!(code, StatusCode::BAD_REQUEST, "{why}");
            assert!(v["error"].is_string(), "{why}");
        }
        let r = apply(&st, &h, b"not json", Some(TOKEN)).await;
        assert_eq!(r.status(), StatusCode::BAD_REQUEST);
        assert!(st.cache.read().await.test_markets.is_empty());
    }

    #[tokio::test]
    async fn marks_and_clears_and_market_views_carry_it() {
        use anchor_lang::{AnchorDeserialize, Space};
        let st = AppState::for_tests();
        let h = auth(TOKEN);
        let (a, b) = (Pubkey::new_unique(), Pubkey::new_unique());
        {
            let zeros = vec![0u8; predicant_sdk::Market::INIT_SPACE + 64];
            let m = predicant_sdk::Market::deserialize(&mut &zeros[..]).unwrap();
            let mut c = st.cache.write().await;
            c.markets.insert(a, m.clone());
            c.markets.insert(b, m);
        }
        let (code, v) = call(&st, &h, json!({"markets": [a.to_string(), a.to_string()]}), Some(TOKEN)).await;
        assert_eq!(code, StatusCode::OK);
        assert_eq!(v["changed"], 1, "the same address twice is one change");
        assert_eq!(v["test"], true);
        assert_eq!(v["stored"], "memory");
        assert_eq!(v["not_indexed"], json!([]));
        {
            let c = st.cache.read().await;
            assert_eq!(c.market_view(&a, &c.markets[&a], 0)["test"], true);
            assert!(c.market_view(&b, &c.markets[&b], 0).get("test").is_none(), "left out on other markets");
        }
        // Marking again changes nothing; a market not indexed yet is marked all the same.
        let fresh = Pubkey::new_unique();
        let (_, v) = call(&st, &h, json!({"markets": [a.to_string(), fresh.to_string()]}), Some(TOKEN)).await;
        assert_eq!(v["changed"], 1);
        assert_eq!(v["not_indexed"], json!([fresh.to_string()]));
        assert_eq!(v["total"], 2);
        // Clearing.
        let (code, v) = call(&st, &h, json!({"markets": [a.to_string()], "test": false}), Some(TOKEN)).await;
        assert_eq!(code, StatusCode::OK);
        assert_eq!(v["changed"], 1);
        let c = st.cache.read().await;
        assert!(c.market_view(&a, &c.markets[&a], 0).get("test").is_none());
        assert!(c.is_test(&fresh));
    }

    #[test]
    fn the_file_keeps_the_whole_set() {
        let dir = std::env::temp_dir().join(format!("predicant-testmarkets-{}", std::process::id()));
        let path = dir.join("test-markets.json");
        let set: HashSet<Pubkey> = [Pubkey::new_unique(), Pubkey::new_unique()].into_iter().collect();
        write_file(&path, &set).unwrap();
        assert_eq!(parse_file(&std::fs::read_to_string(&path).unwrap()), set);
        assert!(parse_file("not json").is_empty());
        assert_eq!(parse_file(r#"["nope", "11111111111111111111111111111111"]"#).len(), 1, "unreadable entries are skipped");
        let _ = std::fs::remove_dir_all(dir);
    }
}
