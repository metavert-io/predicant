//! What a long-running process (keeper, market maker, gateway) knows about its
//! own health: its RPC calls by method, minute by minute for a day, how many
//! the endpoint refused, and when its last pass succeeded or failed.
//!
//! `Rpc` records every call here. A process started with `PREDICANT_HEALTH_DIR`
//! set writes its report to `<dir>/<name>.json` every minute (`spawn_writer`);
//! the gateway reads them all for `GET /v1/health/detail`. Paid RPC plans bill
//! per call, so these counts are what to check against the provider's bill.

use std::collections::{BTreeMap, VecDeque};
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

/// Minutes of call counts kept (one day).
pub const KEEP_MINUTES: usize = 24 * 60;
const LOG_EVERY: Duration = Duration::from_secs(600);

/// One minute's calls, by JSON-RPC method.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Minute {
    /// Unix time of the minute's start.
    pub ts: i64,
    pub calls: BTreeMap<String, u64>,
    /// Calls the endpoint refused for rate or quota (HTTP 429).
    #[serde(default)]
    pub limited: u64,
}

/// A process's report.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Report {
    pub name: String,
    /// The process's own wallet, when it has one (keeper, market maker, swarm treasury).
    pub pubkey: Option<String>,
    pub started_ts: i64,
    /// When start-up work (a gateway's replay of the chain's history) ended:
    /// calls before it say nothing about the steady rate. None: five minutes
    /// after start is assumed.
    #[serde(default)]
    pub warm_ts: Option<i64>,
    pub updated_ts: i64,
    pub last_ok_ts: Option<i64>,
    pub last_error_ts: Option<i64>,
    pub last_error: Option<String>,
    /// Oldest first; minutes without calls are left out.
    pub rpc: Vec<Minute>,
}

struct State {
    started: i64,
    warm: Option<i64>,
    minutes: VecDeque<Minute>,
    last_ok: Option<i64>,
    last_err: Option<(i64, String)>,
    log_since: Instant,
    log_counts: BTreeMap<String, u64>,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);

pub fn unix_now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

fn with<R>(f: impl FnOnce(&mut State) -> R) -> Option<R> {
    let mut g = STATE.lock().ok()?;
    let s = g.get_or_insert_with(|| State {
        started: unix_now(),
        warm: None,
        minutes: VecDeque::new(),
        last_ok: None,
        last_err: None,
        log_since: Instant::now(),
        log_counts: BTreeMap::new(),
    });
    Some(f(s))
}

fn bucket(s: &mut State, now: i64) -> &mut Minute {
    let ts = now - now.rem_euclid(60);
    if s.minutes.back().map(|m| m.ts) != Some(ts) {
        s.minutes.push_back(Minute { ts, ..Default::default() });
        while s.minutes.len() > KEEP_MINUTES || s.minutes.front().is_some_and(|m| m.ts <= ts - KEEP_MINUTES as i64 * 60) {
            s.minutes.pop_front();
        }
    }
    s.minutes.back_mut().unwrap()
}

/// One JSON-RPC call (each attempt, retries included: each is billed).
pub fn record_call(method: &str) {
    with(|s| {
        *bucket(s, unix_now()).calls.entry(method.to_string()).or_insert(0) += 1;
        *s.log_counts.entry(method.to_string()).or_insert(0) += 1;
        if s.log_since.elapsed() >= LOG_EVERY {
            let total: u64 = s.log_counts.values().sum();
            let list: Vec<String> = s.log_counts.iter().map(|(m, n)| format!("{m} {n}")).collect();
            eprintln!("rpc calls in the last {} s: {total} ({})", s.log_since.elapsed().as_secs(), list.join(", "));
            s.log_since = Instant::now();
            s.log_counts.clear();
        }
    });
}

/// A call the endpoint refused for rate or quota.
pub fn record_limited() {
    with(|s| bucket(s, unix_now()).limited += 1);
}

/// Start-up work is done; from now on the calls show the steady rate.
pub fn mark_warm() {
    with(|s| s.warm = Some(unix_now()));
}

/// The process finished a pass of its work.
pub fn pass_ok() {
    with(|s| s.last_ok = Some(unix_now()));
}

/// A pass failed; `why` is shown on the health page (no secrets: RPC errors
/// never carry the endpoint's URL).
pub fn pass_failed(why: &str) {
    let why: String = why.chars().take(300).collect();
    with(|s| s.last_err = Some((unix_now(), why)));
}

/// This process's report now.
pub fn report(name: &str, pubkey: Option<String>) -> Report {
    with(|s| Report {
        name: name.to_string(),
        pubkey: pubkey.clone(),
        started_ts: s.started,
        warm_ts: s.warm,
        updated_ts: unix_now(),
        last_ok_ts: s.last_ok,
        last_error_ts: s.last_err.as_ref().map(|e| e.0),
        last_error: s.last_err.as_ref().map(|e| e.1.clone()),
        rpc: s.minutes.iter().cloned().collect(),
    })
    .unwrap_or_default()
}

/// Credits a provider bills for one call of `method`, on Helius's schedule:
/// classic `getProgramAccounts` costs 10, everything else this code uses 1.
/// Calls made to the fallback endpoint are counted as `fallback:<method>`.
pub const FALLBACK_PREFIX: &str = "fallback:";

/// Calls to the gateway's own localhost endpoint (answered from its memory, or
/// passed on and counted by the gateway): `local:<method>`, free here.
pub const LOCAL_PREFIX: &str = "local:";

/// Calls the gateway passed on for another process: `<process>><method>`.
pub const FORWARD_SEP: char = '>';

/// WebSocket traffic, recorded as one unit per 50 KB received: Helius bills
/// streamed data at 2 credits per 0.1 MB, so one credit a unit.
pub const WS_UNIT: &str = "websocket (50 KB)";
pub const WS_UNIT_BYTES: u64 = 50_000;

pub fn credits(method: &str) -> u64 {
    if method.starts_with(FALLBACK_PREFIX) || method.starts_with(LOCAL_PREFIX) {
        return 0; // not the billed plan, or not a call to it
    }
    let method = method.rsplit(FORWARD_SEP).next().unwrap_or(method);
    if method == "getProgramAccounts" {
        10
    } else {
        1
    }
}

/// Writes this process's report to `$PREDICANT_HEALTH_DIR/<name>.json` now and
/// then every minute. Does nothing without the variable.
pub fn spawn_writer(name: &str, pubkey: Option<String>) {
    let Ok(dir) = std::env::var("PREDICANT_HEALTH_DIR") else { return };
    if dir.is_empty() || name.contains('/') || name.contains("..") {
        return;
    }
    let name = name.to_string();
    tokio::spawn(async move {
        loop {
            if let Err(e) = write_report(&dir, &report(&name, pubkey.clone())) {
                eprintln!("health report not written: {e}");
            }
            tokio::time::sleep(Duration::from_secs(60)).await;
        }
    });
}

fn write_report(dir: &str, r: &Report) -> std::io::Result<()> {
    let path = std::path::Path::new(dir).join(format!("{}.json", r.name));
    let tmp = std::path::Path::new(dir).join(format!(".{}.json.tmp", r.name));
    std::fs::write(&tmp, serde_json::to_vec(r)?)?;
    std::fs::rename(&tmp, &path)
}

/// Every report in `dir` (unreadable or malformed files are skipped).
pub fn read_reports(dir: &str) -> Vec<Report> {
    let Ok(rd) = std::fs::read_dir(dir) else { return vec![] };
    let mut out: Vec<Report> = rd
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().ends_with(".json") && !e.file_name().to_string_lossy().starts_with('.'))
        .filter_map(|e| std::fs::read(e.path()).ok())
        .filter(|b| b.len() < 4 << 20)
        .filter_map(|b| serde_json::from_slice::<Report>(&b).ok())
        .collect();
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

/// Calls, credits and refusals in `rpc` at or after `since`.
pub fn totals(rpc: &[Minute], since: i64) -> (u64, u64, u64) {
    let (mut calls, mut credits_used, mut limited) = (0, 0, 0);
    for m in rpc.iter().filter(|m| m.ts >= since) {
        for (method, n) in &m.calls {
            calls += n;
            credits_used += n * credits(method);
        }
        limited += m.limited;
    }
    (calls, credits_used, limited)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn totals_weigh_program_scans() {
        let m = |ts, gpa, other, limited| Minute {
            ts,
            calls: BTreeMap::from([("getProgramAccounts".to_string(), gpa), ("getMultipleAccounts".to_string(), other)]),
            limited,
        };
        let rpc = vec![m(0, 1, 5, 0), m(60, 2, 3, 4)];
        assert_eq!(totals(&rpc, 0), (11, 15 + 23, 4));
        assert_eq!(totals(&rpc, 60), (5, 23, 4));
    }

    #[test]
    fn reports_round_trip_through_a_folder() {
        let dir = std::env::temp_dir().join(format!("predicant-health-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let r = Report { name: "keeper".into(), pubkey: Some("K".into()), started_ts: 1, updated_ts: 2, ..Default::default() };
        write_report(dir.to_str().unwrap(), &r).unwrap();
        std::fs::write(dir.join("broken.json"), b"{").unwrap();
        assert_eq!(read_reports(dir.to_str().unwrap()), vec![r]);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
