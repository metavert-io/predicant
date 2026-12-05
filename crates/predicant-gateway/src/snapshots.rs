//! Hourly health snapshots, kept 90 days in MongoDB (`health_snapshots`, TTL),
//! so trends survive restarts (the processes' own counters start over each
//! time): RPC calls and credits per process and method, issue counts, wallet
//! balances, feed stats and process status. The last 30 days are also kept in
//! memory and served by `GET /v1/health/history?range=24h|7d|30d`.
//!
//! Wallet runway: the watched wallets' balances are sampled every minute (one
//! point per five minutes kept for two days, seeded from the snapshots at
//! start), and the last 24 hours' spending (every drop in balance, leaving out
//! top-ups) gives a burn rate and the days of SOL left.

use std::collections::{BTreeMap, HashMap, VecDeque};

use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use mongodb::bson::{doc, Document};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::state::Shared;

pub const COLLECTION: &str = "health_snapshots";
pub const KEEP_DAYS: u64 = 90;
const MEMORY_SECS: i64 = 30 * 86_400;
/// One balance point per wallet per this many seconds.
const POINT_EVERY: i64 = 300;
const POINTS_FOR: i64 = 2 * 86_400;
/// Burn rates need at least this much history.
const MIN_MEASURED_SECS: i64 = 3_600;

// ---------------------------------------------------------------- runway

#[derive(Default)]
pub struct WalletHistory {
    points: HashMap<String, VecDeque<(i64, u64)>>,
}

impl WalletHistory {
    /// A balance seen now.
    pub fn add(&mut self, address: &str, ts: i64, lamports: u64) {
        let q = self.points.entry(address.to_string()).or_default();
        let only = q.len() == 1;
        match q.back().copied() {
            // Within the same five minutes: keep the newest reading, unless it's
            // a top-up (then the drop before it stays measured).
            Some(last) if ts - last.0 < POINT_EVERY && ts >= last.0 && (lamports <= last.1 || only) => {
                *q.back_mut().unwrap() = (last.0, lamports);
            }
            Some(last) if ts < last.0 => {}
            _ => q.push_back((ts, lamports)),
        }
        while q.front().is_some_and(|p| p.0 < ts - POINTS_FOR) {
            q.pop_front();
        }
    }

    /// A balance from a stored snapshot (older than anything sampled since start).
    pub fn seed(&mut self, address: &str, ts: i64, lamports: u64) {
        let q = self.points.entry(address.to_string()).or_default();
        if q.front().is_none_or(|p| p.0 > ts) {
            q.push_front((ts, lamports));
        }
    }

    pub fn runway(&self, address: &str, now: i64) -> Runway {
        let pts: Vec<(i64, u64)> = self.points.get(address).map(|q| q.iter().copied().collect()).unwrap_or_default();
        runway(&pts, now)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Runway {
    pub burn_lamports_per_day: Option<f64>,
    pub days_left: Option<f64>,
    pub measured_secs: i64,
    pub topped_up_lamports: u64,
}

/// Spending over the last day from balance points (oldest first): every drop
/// counts, top-ups don't. None until an hour is measured; no days left when
/// nothing was spent.
pub fn runway(points: &[(i64, u64)], now: i64) -> Runway {
    let window: Vec<&(i64, u64)> = points.iter().filter(|p| p.0 >= now - 86_400).collect();
    let none = Runway { burn_lamports_per_day: None, days_left: None, measured_secs: 0, topped_up_lamports: 0 };
    let (Some(first), Some(last)) = (window.first(), window.last()) else { return none };
    let span = last.0 - first.0;
    let (mut spent, mut topped) = (0u64, 0u64);
    for w in window.windows(2) {
        let (a, b) = (w[0].1, w[1].1);
        if b < a {
            spent += a - b;
        } else {
            topped += b - a;
        }
    }
    if span < MIN_MEASURED_SECS {
        return Runway { measured_secs: span, topped_up_lamports: topped, ..none };
    }
    let burn = spent as f64 * 86_400.0 / span as f64;
    Runway {
        burn_lamports_per_day: Some(burn),
        days_left: (burn > 0.0).then(|| last.1 as f64 / burn),
        measured_secs: span,
        topped_up_lamports: topped,
    }
}

/// Sample the watched wallets' balances (read with the registry, every 75 s).
pub async fn sample_wallets(st: &Shared) {
    let now = predicant_sdk::health::unix_now();
    let wallets: Vec<(String, u64)> = st.cache.read().await.wallets.iter().filter_map(|w| w.lamports.map(|l| (w.address.clone(), l))).collect();
    let mut h = st.monitor.wallets.lock().unwrap();
    for (a, l) in wallets {
        h.add(&a, now, l);
    }
}

// ---------------------------------------------------------------- snapshots

fn hour_of(ts: i64) -> i64 {
    ts - ts.rem_euclid(3600)
}

/// RPC calls per process and method in [from, to), from the processes' reports.
pub fn rpc_between(reports: &[predicant_sdk::health::Report], from: i64, to: i64) -> Value {
    let mut by_process = serde_json::Map::new();
    let (mut calls, mut credits) = (0u64, 0u64);
    for r in reports {
        let mut methods: BTreeMap<String, u64> = BTreeMap::new();
        let (mut pc, mut pcr) = (0u64, 0u64);
        for m in r.rpc.iter().filter(|m| m.ts >= from && m.ts < to) {
            for (method, n) in &m.calls {
                *methods.entry(method.clone()).or_insert(0) += n;
                pc += n;
                pcr += n * predicant_sdk::health::credits(method);
            }
        }
        if pc > 0 {
            calls += pc;
            credits += pcr;
            by_process.insert(r.name.clone(), json!({"calls": pc, "credits": pcr, "by_method": methods}));
        }
    }
    json!({"calls": calls, "credits": credits, "by_process": by_process})
}

/// The snapshot of the hour starting at `hour`, from a `/v1/health/detail` answer.
pub fn build(hour: i64, detail: &Value, reports: &[predicant_sdk::health::Report]) -> Value {
    let mut kinds: BTreeMap<String, u64> = BTreeMap::new();
    let (mut critical, mut warning, mut info) = (0, 0, 0);
    for i in detail["issues"].as_array().into_iter().flatten() {
        match i["level"].as_str() {
            Some("critical") => critical += 1,
            Some("info") => info += 1,
            _ => warning += 1,
        }
        *kinds.entry(i["kind"].as_str().unwrap_or("other").to_string()).or_insert(0) += 1;
    }
    let wallets: Vec<Value> = detail["wallets"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|w| json!({"label": w["label"], "address": w["address"], "lamports": w["lamports"]}))
        .collect();
    let processes: serde_json::Map<String, Value> = detail["processes"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|p| Some((p["name"].as_str()?.to_string(), json!({"reporting": p["reporting"], "last_ok_ts": p["last_ok_ts"], "last_error_ts": p["last_error_ts"]}))))
        .collect();
    let f = &detail["feed"];
    let logs = detail["logs"]["processes"].as_array().cloned().unwrap_or_default();
    let sum = |k: &str| logs.iter().map(|p| p[k].as_u64().unwrap_or(0)).sum::<u64>();
    json!({
        "hour": hour,
        "rpc": rpc_between(reports, hour, hour + 3600),
        "issues": {"critical": critical, "warning": warning, "info": info, "kinds": kinds},
        "wallets": wallets,
        "feed": {"live": f["live"], "reconnects": f["reconnects"], "drops_last_hour": f["drops_last_hour"], "polling_secs": f["polling_secs"], "missed_last_hour": f["missed_last_hour"]},
        "processes": processes,
        "money": {"failures": detail["money_checks"]["failures"].as_array().map(|a| a.len()).unwrap_or(0), "markets_checked": detail["money_checks"]["markets_checked"]},
        "client_errors": {"last_hour": detail["client_errors"]["last_hour"]},
        "logs": {"lines_last_hour": sum("lines_last_hour"), "warn_last_hour": sum("warn_last_hour"), "error_last_hour": sum("error_last_hour")},
        "commit": detail["deploy"]["commit"],
    })
}

/// At start: the last 30 days of snapshots into memory, and the wallets' balances from the last two days.
pub async fn load(st: &Shared) {
    let Some(db) = &st.db else { return };
    let now = predicant_sdk::health::unix_now();
    let since = mongodb::bson::DateTime::from_millis((now - MEMORY_SECS) * 1000);
    let found = db.collection::<Document>(COLLECTION).find(doc! {"ts": {"$gte": since}}).sort(doc! {"_id": 1}).limit(800).await;
    let docs: Vec<Document> = match found {
        Ok(cur) => {
            use futures::TryStreamExt;
            cur.try_collect().await.unwrap_or_default()
        }
        Err(e) => {
            tracing::warn!("health snapshots not read: {}", crate::logs::mask(&e.to_string()));
            return;
        }
    };
    let mut list = st.monitor.snapshots.lock().unwrap();
    let mut wallets = st.monitor.wallets.lock().unwrap();
    for mut d in docs {
        d.remove("_id");
        d.remove("ts");
        let v = mongodb::bson::Bson::Document(d).into_relaxed_extjson();
        let hour = v["hour"].as_i64().unwrap_or(0);
        if hour >= now - POINTS_FOR {
            for w in v["wallets"].as_array().into_iter().flatten() {
                if let (Some(a), Some(l)) = (w["address"].as_str(), w["lamports"].as_u64()) {
                    // A snapshot's balances are from the end of its hour.
                    wallets.seed(a, hour + 3600, l);
                }
            }
        }
        list.push_back(v);
    }
    tracing::info!("{} health snapshots loaded", list.len());
}

/// Once an hour has ended: its snapshot (and the one before, if this gateway
/// wasn't running when it ended), in memory and MongoDB.
pub async fn maybe_take(st: &Shared, detail: &Value) {
    let now = predicant_sdk::health::unix_now();
    let last_full = hour_of(now) - 3600;
    let have = st.monitor.snapshots.lock().unwrap().back().and_then(|v| v["hour"].as_i64());
    if have.is_some_and(|h| h >= last_full) {
        return;
    }
    // Wait a minute into the hour, so every process's report covers the hour's last minute.
    if now - hour_of(now) < 60 {
        return;
    }
    let mut reports = crate::health::reports();
    reports.retain(|r| r.name != "gateway");
    reports.push(predicant_sdk::health::report("gateway", None));
    let mut hours = vec![last_full];
    if have.is_some_and(|h| h < last_full - 3600) || have.is_none() {
        // The hour before too, from the 24 hours the reports keep (balances and
        // issues are as of now: the best there is).
        hours.insert(0, last_full - 3600);
    }
    for hour in hours {
        let snap = build(hour, detail, &reports);
        if let Some(db) = &st.db {
            if let Ok(mongodb::bson::Bson::Document(mut d)) = mongodb::bson::to_bson(&snap) {
                d.insert("_id", hour);
                d.insert("ts", mongodb::bson::DateTime::from_millis(hour * 1000));
                if let Err(e) = db.collection::<Document>(COLLECTION).replace_one(doc! {"_id": hour}, d).upsert(true).await {
                    tracing::warn!("health snapshot not kept: {}", crate::logs::mask(&e.to_string()));
                }
            }
        }
        let mut list = st.monitor.snapshots.lock().unwrap();
        list.retain(|v| v["hour"].as_i64() != Some(hour));
        list.push_back(snap);
        list.make_contiguous().sort_by_key(|v| v["hour"].as_i64().unwrap_or(0));
        while list.front().is_some_and(|v| v["hour"].as_i64().unwrap_or(0) < now - MEMORY_SECS) {
            list.pop_front();
        }
    }
}

// ---------------------------------------------------------------- GET /v1/health/history

#[derive(Deserialize)]
pub struct HistoryQ {
    range: Option<String>,
}

/// `GET /v1/health/history?range=24h|7d|30d`: one row per hour, oldest first.
/// RPC use by method only for 24h; by process for the longer ranges.
pub async fn history(State(st): State<Shared>, Query(q): Query<HistoryQ>) -> Response {
    let (range, secs) = match q.range.as_deref().unwrap_or("24h") {
        "24h" => ("24h", 86_400),
        "7d" => ("7d", 7 * 86_400),
        "30d" => ("30d", 30 * 86_400),
        _ => return (StatusCode::BAD_REQUEST, Json(json!({"error": "range is 24h, 7d or 30d"}))).into_response(),
    };
    let now = predicant_sdk::health::unix_now();
    let rows: Vec<Value> = st
        .monitor
        .snapshots
        .lock()
        .unwrap()
        .iter()
        .filter(|v| v["hour"].as_i64().unwrap_or(0) >= now - secs)
        .map(|v| {
            let mut v = v.clone();
            if range != "24h" {
                if let Some(bp) = v["rpc"]["by_process"].as_object_mut() {
                    for p in bp.values_mut() {
                        if let Some(o) = p.as_object_mut() {
                            o.remove("by_method");
                        }
                    }
                }
                if let Some(o) = v["issues"].as_object_mut() {
                    o.remove("kinds");
                }
            }
            v
        })
        .collect();
    Json(json!({"range": range, "now": now, "stored": st.db.is_some(), "snapshots": rows})).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    const SOL: u64 = 1_000_000_000;

    #[test]
    fn runway_counts_spending_and_leaves_out_top_ups() {
        let now = 1_800_000_000;
        // 0.1 SOL an hour for 12 hours, a 2 SOL top-up in the middle.
        let mut pts = vec![];
        let mut bal = 3 * SOL;
        for h in 0..=12 {
            if h == 6 {
                bal += 2 * SOL;
            }
            pts.push((now - (12 - h) * 3600, bal));
            bal -= SOL / 10;
        }
        let r = runway(&pts, now);
        assert_eq!(r.measured_secs, 12 * 3600);
        // The hour of the top-up nets +1.9; the other eleven hours spent 1.1 SOL.
        assert_eq!(r.topped_up_lamports, 19 * SOL / 10);
        let burn = r.burn_lamports_per_day.unwrap();
        assert!((burn - 2.2 * SOL as f64).abs() < 1.0, "{burn}");
        // 3.8 SOL left at 2.2 a day.
        let days = r.days_left.unwrap();
        assert!((days - 3.8 / 2.2).abs() < 1e-6, "{days}");
        // Less than an hour measured: no rate yet.
        assert_eq!(runway(&[(now - 1_800, 2 * SOL), (now, SOL)], now).burn_lamports_per_day, None);
        // Nothing spent: no days-left figure.
        assert_eq!(runway(&[(now - 7200, SOL), (now, SOL)], now).days_left, None);
        // Points older than a day don't count.
        assert_eq!(runway(&[(now - 90_000, 9 * SOL), (now - 3_000, SOL), (now, SOL)], now).burn_lamports_per_day, None);
    }

    #[test]
    fn wallet_history_keeps_one_point_per_five_minutes() {
        let mut h = WalletHistory::default();
        let t = 1_800_000_000;
        h.add("w", t, 100);
        h.add("w", t + 60, 90);
        h.add("w", t + 120, 80);
        h.add("w", t + 400, 70);
        assert_eq!(h.points["w"].iter().copied().collect::<Vec<_>>(), vec![(t, 80), (t + 400, 70)]);
        h.seed("w", t - 3600, 200);
        assert_eq!(h.points["w"].front(), Some(&(t - 3600, 200)));
        // Two days on, the old points are gone.
        h.add("w", t + 3 * 86_400, 10);
        assert_eq!(h.points["w"].len(), 1);
    }

    #[test]
    fn a_snapshot_has_the_hours_rpc_and_counts() {
        let hour: i64 = 1_800_003_600 - 1_800_003_600_i64.rem_euclid(3600);
        let m = |ts, method: &str, n| predicant_sdk::health::Minute { ts, calls: [(method.to_string(), n)].into(), ..Default::default() };
        let r = predicant_sdk::health::Report {
            name: "keeper".into(),
            rpc: vec![m(hour - 60, "getAccountInfo", 9), m(hour, "getProgramAccounts", 2), m(hour + 3540, "getAccountInfo", 3), m(hour + 3600, "getAccountInfo", 7)],
            ..Default::default()
        };
        let detail = json!({
            "issues": [{"level": "critical", "kind": "batch_overdue"}, {"level": "warning", "kind": "wallet_low"}, {"level": "warning", "kind": "wallet_low"}],
            "wallets": [{"label": "keeper", "address": "K", "lamports": 5}],
            "processes": [{"name": "keeper", "reporting": true, "last_ok_ts": 1}],
            "feed": {"live": true, "reconnects": 2},
            "money_checks": {"failures": [], "markets_checked": 4},
            "client_errors": {"last_hour": 1},
            "logs": {"processes": [{"lines_last_hour": 10, "warn_last_hour": 2}, {"lines_last_hour": 5}]},
            "deploy": {"commit": "abc"},
        });
        let s = build(hour, &detail, &[r]);
        assert_eq!(s["rpc"]["calls"], 5);
        assert_eq!(s["rpc"]["credits"], 23);
        assert_eq!(s["rpc"]["by_process"]["keeper"]["by_method"]["getProgramAccounts"], 2);
        assert_eq!(s["issues"], json!({"critical": 1, "warning": 2, "info": 0, "kinds": {"batch_overdue": 1, "wallet_low": 2}}));
        assert_eq!(s["logs"]["lines_last_hour"], 15);
        assert_eq!(s["wallets"][0]["lamports"], 5);
        assert_eq!(s["commit"], "abc");
    }
}
