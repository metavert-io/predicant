//! `POST /v1/telemetry/client`: the web app reports a send or a simulation that
//! failed, so failures people hit show up on the Health page instead of only in
//! their browser.
//!
//! Request (JSON, at most 2 KB):
//! `{"action": "order", "phase": "simulate", "error": "...", "error_name": "SlippageExceeded", "app_version": "1.4.0", "browser": "firefox"}`
//! - `action`: what the person was doing, one of `ACTIONS` (anything else counts as `other`);
//! - `phase`: `simulate`, `sign`, `send` or `confirm` (default `send`);
//! - `error`: the message (cut to 200 characters; addresses, signatures, long
//!   numbers, URLs and e-mail addresses are replaced);
//! - `error_name` (optional): the program's error name; read from the message
//!   when missing (`Error Code: X`, or a custom program error number looked up
//!   in the program's IDL);
//! - `app_version` (optional) and `browser` (optional, one of `BROWSERS`).
//!
//! Nothing else is kept: no wallet address, no IP address (the rate limit
//! counts per address in memory only), no user agent. The counts appear in
//! `/v1/health/detail` (`client_errors`); each report is an event (token only),
//! at most `MAX_STORED_PER_HOUR` an hour.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::sync::{Mutex, OnceLock};

use axum::body::Bytes;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::state::Shared;

pub const MAX_BODY: usize = 2 * 1024;
pub const MAX_STORED_PER_HOUR: u32 = 300;
const MAX_ERROR: usize = 200;
pub const ACTIONS: &[&str] = &[
    "order", "claim", "redeem", "sets", "create_market", "open_market", "tag_market", "faucet", "badge", "settle", "observe", "evidence", "mandate", "withdraw", "other",
];
pub const PHASES: &[&str] = &["simulate", "sign", "send", "confirm"];
pub const BROWSERS: &[&str] = &["chrome", "firefox", "safari", "edge", "brave", "opera", "samsung", "mobile-safari", "mobile-chrome", "other"];

/// The program's error names by code, from its IDL.
fn idl_errors() -> &'static HashMap<u32, String> {
    static ERRORS: OnceLock<HashMap<u32, String>> = OnceLock::new();
    ERRORS.get_or_init(|| {
        let idl: Value = serde_json::from_str(include_str!("../../../web/src/idl/predicant.json")).unwrap_or_default();
        idl["errors"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|e| Some((e["code"].as_u64()? as u32, e["name"].as_str()?.to_string())))
            .collect()
    })
}

fn identifier(s: &str) -> bool {
    !s.is_empty() && s.len() <= 48 && s.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
}

/// The program's error name in an error message or transaction logs, if any:
/// Anchor's `Error Code: Name`, or `custom program error: 0x1771` (6001) looked up in the IDL.
pub fn program_error_name(text: &str) -> Option<String> {
    if let Some(i) = text.find("Error Code: ") {
        let rest = &text[i + 12..];
        let name: String = rest.chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '_').collect();
        if identifier(&name) {
            return Some(name);
        }
    }
    let lower = text.to_ascii_lowercase();
    let i = lower.find("custom program error: 0x")?;
    let hex: String = lower[i + 24..].chars().take_while(|c| c.is_ascii_hexdigit()).collect();
    let code = u32::from_str_radix(&hex, 16).ok()?;
    idl_errors().get(&code).cloned()
}

/// The program error name of a failed send, from its logs or message.
pub fn send_error_name(e: &predicant_sdk::tx::SendError) -> Option<String> {
    e.program_error().filter(|n| identifier(n)).or_else(|| program_error_name(&e.to_string()))
}

fn is_base58ish(w: &str) -> bool {
    w.len() >= 32 && w.bytes().all(|c| c.is_ascii_alphanumeric())
}

/// An error message with anything identifying taken out, cut to 200 characters.
pub fn sanitize(s: &str) -> String {
    let s = crate::logs::mask(s);
    let mut out: Vec<String> = vec![];
    for w in s.split_whitespace() {
        let core = w.trim_matches(|c: char| !c.is_ascii_alphanumeric());
        let lower = core.to_ascii_lowercase();
        let replaced = if w.contains("://") || lower.starts_with("www.") {
            Some("<url>")
        } else if w.contains('@') && w.contains('.') {
            Some("<email>")
        } else if lower.starts_with("0x") && core.len() > 12 && core[2..].bytes().all(|c| c.is_ascii_hexdigit()) {
            Some("<hex>")
        } else if is_base58ish(core) {
            Some("<key>")
        } else if core.len() >= 7 && core.bytes().all(|c| c.is_ascii_digit()) {
            Some("<n>")
        } else {
            None
        };
        out.push(match replaced {
            Some(r) if core.is_empty() => r.to_string(),
            Some(r) => w.replace(core, r),
            None => w.chars().filter(|c| !c.is_control()).collect(),
        });
    }
    let joined = out.join(" ");
    joined.chars().take(MAX_ERROR).collect()
}

#[derive(Deserialize)]
struct Report {
    action: String,
    #[serde(default)]
    phase: Option<String>,
    error: String,
    #[serde(default)]
    error_name: Option<String>,
    #[serde(default)]
    app_version: Option<String>,
    #[serde(default)]
    browser: Option<String>,
}

/// A report as kept.
#[derive(Clone, Debug, PartialEq)]
pub struct Kept {
    pub ts: i64,
    pub action: &'static str,
    pub phase: &'static str,
    pub error_name: Option<String>,
    pub error: String,
    pub app_version: Option<String>,
    pub browser: &'static str,
}

fn pick(list: &'static [&'static str], v: Option<&str>, default: &'static str) -> &'static str {
    v.and_then(|v| list.iter().find(|x| x.eq_ignore_ascii_case(v.trim()))).copied().unwrap_or(default)
}

fn clean(r: Report, now: i64) -> Option<Kept> {
    if r.error.trim().is_empty() {
        return None;
    }
    let error = sanitize(&r.error);
    let error_name = r.error_name.filter(|n| identifier(n)).or_else(|| program_error_name(&r.error));
    let app_version = r.app_version.filter(|v| !v.is_empty() && v.len() <= 32 && v.bytes().all(|c| c.is_ascii_alphanumeric() || b".+-_".contains(&c)));
    Some(Kept {
        ts: now,
        action: pick(ACTIONS, Some(&r.action), "other"),
        phase: pick(PHASES, r.phase.as_deref(), "send"),
        error_name,
        error,
        app_version,
        browser: pick(BROWSERS, r.browser.as_deref(), "other"),
    })
}

/// The last day's reports, for counts.
#[derive(Default)]
pub struct ClientErrors {
    recent: Mutex<VecDeque<Kept>>,
}

impl ClientErrors {
    fn add(&self, k: Kept) {
        let mut q = self.recent.lock().unwrap();
        let now = k.ts;
        q.push_back(k);
        while q.front().is_some_and(|k| k.ts < now - 86_400) || q.len() > 20_000 {
            q.pop_front();
        }
    }

    /// The `client_errors` section of `/v1/health/detail`: counts only, and
    /// error names only when they're program-style identifiers.
    pub fn section(&self, now: i64) -> Value {
        let q = self.recent.lock().unwrap();
        let day: Vec<&Kept> = q.iter().filter(|k| k.ts >= now - 86_400).collect();
        let mut by_action: BTreeMap<(&str, &str), u64> = BTreeMap::new();
        let mut by_error: BTreeMap<&str, u64> = BTreeMap::new();
        for k in &day {
            *by_action.entry((k.action, k.phase)).or_insert(0) += 1;
            if let Some(n) = &k.error_name {
                *by_error.entry(n).or_insert(0) += 1;
            }
        }
        let mut errors: Vec<Value> = by_error.into_iter().map(|(e, n)| json!({"error": e, "count": n})).collect();
        errors.sort_by_key(|v| std::cmp::Reverse(v["count"].as_u64().unwrap_or(0)));
        errors.truncate(20);
        json!({
            "last_hour": day.iter().filter(|k| k.ts >= now - 3600).count(),
            "last_24h": day.len(),
            "by_action": by_action.into_iter().map(|((a, p), n)| json!({"action": a, "phase": p, "count": n})).collect::<Vec<_>>(),
            "by_error": errors,
        })
    }
}

/// `POST /v1/telemetry/client`.
pub async fn report(State(st): State<Shared>, body: Bytes) -> Response {
    if body.len() > MAX_BODY {
        return (StatusCode::PAYLOAD_TOO_LARGE, Json(json!({"error": format!("at most {MAX_BODY} bytes")}))).into_response();
    }
    let Ok(r) = serde_json::from_slice::<Report>(&body) else {
        return (StatusCode::BAD_REQUEST, Json(json!({"error": "expected {action, error, phase?, error_name?, app_version?, browser?}"}))).into_response();
    };
    let Some(k) = clean(r, predicant_sdk::health::unix_now()) else {
        return (StatusCode::BAD_REQUEST, Json(json!({"error": "error is empty"}))).into_response();
    };
    let what = k.error_name.clone().unwrap_or_else(|| k.error.clone());
    let msg = format!("A browser's {} failed at {}: {what}", k.action.replace('_', " "), k.phase);
    let data = json!({"action": k.action, "phase": k.phase, "error_name": k.error_name, "error": k.error, "app_version": k.app_version, "browser": k.browser});
    let mut e = crate::opsevents::Event::gateway("client_error", "warn", &msg, Some(data)).private();
    e.source = "web".into();
    crate::opsevents::record(&st, e);
    st.monitor.clients.add(k);
    (StatusCode::ACCEPTED, Json(json!({"ok": true}))).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_lose_anything_identifying() {
        let s = sanitize("Wallet 9eStGuv98oXBk3oLQv3SAJ5JacNh5ET5NVLAWtWUBhjy can't pay 12345678 lamports, see https://x.io/a?b=c or mail me@x.io (0xdeadbeefdeadbeef)");
        assert_eq!(s, "Wallet <key> can't pay <n> lamports, see <url> or mail <email> (<hex>)");
        assert_eq!(sanitize(&"word ".repeat(100)).chars().count(), MAX_ERROR);
        assert_eq!(sanitize("ok\u{7}done"), "okdone");
    }

    #[test]
    fn program_errors_are_named() {
        assert_eq!(program_error_name("Program log: AnchorError occurred. Error Code: BadCloseTime. Error Number: 6001."), Some("BadCloseTime".into()));
        assert_eq!(program_error_name("failed to send: custom program error: 0x1771"), Some("BadCloseTime".into()));
        assert_eq!(program_error_name("custom program error: 0xffff"), None);
        assert_eq!(program_error_name("insufficient funds"), None);
    }

    #[test]
    fn reports_are_cleaned_and_counted() {
        let r: Report = serde_json::from_str(r#"{"action": "order", "phase": "SIMULATE", "error": "custom program error: 0x1771", "app_version": "1.2.3", "browser": "Firefox", "wallet": "9eStGuv98oXBk3oLQv3SAJ5JacNh5ET5NVLAWtWUBhjy"}"#).unwrap();
        let k = clean(r, 100).unwrap();
        assert_eq!((k.action, k.phase, k.browser, k.error_name.as_deref(), k.app_version.as_deref()), ("order", "simulate", "firefox", Some("BadCloseTime"), Some("1.2.3")));
        let r: Report = serde_json::from_str(r#"{"action": "hack", "error": "x", "error_name": "<script>", "browser": "lynx", "app_version": "1 2"}"#).unwrap();
        let k2 = clean(r, 100).unwrap();
        assert_eq!((k2.action, k2.phase, k2.browser, k2.error_name.clone(), k2.app_version.clone()), ("other", "send", "other", None, None));
        let c = ClientErrors::default();
        c.add(k);
        c.add(k2);
        let s = c.section(100);
        assert_eq!(s["last_24h"], 2);
        assert_eq!(s["by_error"], json!([{"error": "BadCloseTime", "count": 1}]));
        assert_eq!(s["by_action"].as_array().unwrap().len(), 2);
    }
}
