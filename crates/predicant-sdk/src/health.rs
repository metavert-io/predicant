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
    /// Calls the primary endpoint (the billed provider) refused for rate or
    /// quota (HTTP 429, or Helius's -32429).
    #[serde(default)]
    pub limited: u64,
    /// Calls the fallback endpoint (`PREDICANT_RPC_FALLBACK`, free public RPC)
    /// refused the same way: not the provider refusing, so counted apart.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub fallback_limited: u64,
}

fn is_zero(n: &u64) -> bool {
    *n == 0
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
    /// What the process did and what went wrong (docs/OPS.md): counts per
    /// hour, send failures by cause, stuck work, and the process's own
    /// sections (witnesses, sources, agents...). Absent for processes that
    /// record none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ops: Option<serde_json::Value>,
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

/// A call the primary endpoint (the billed provider) refused for rate or quota.
pub fn record_limited() {
    with(|s| bucket(s, unix_now()).limited += 1);
}

/// A call the fallback endpoint refused for rate or quota.
pub fn record_fallback_limited() {
    with(|s| bucket(s, unix_now()).fallback_limited += 1);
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
        ops: None,
    })
    .map(|mut r| {
        r.ops = ops_json();
        r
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
    *EVENTS.lock().unwrap_or_else(|e| e.into_inner()) = Some(Events { dir: dir.clone().into(), name: name.clone(), ..Default::default() });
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

/// Calls the fallback endpoint refused in `rpc` at or after `since`.
pub fn fallback_limited(rpc: &[Minute], since: i64) -> u64 {
    rpc.iter().filter(|m| m.ts >= since).map(|m| m.fallback_limited).sum()
}

/// Calls, credits and the primary endpoint's refusals in `rpc` at or after `since`.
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

// ---------------------------------------------------------------- ops

/// The `ops` object's shape version (docs/OPS.md).
pub const OPS_VERSION: u32 = 1;

#[derive(Default)]
struct Ops {
    hours: crate::ops::Hourly,
    last_ok: BTreeMap<String, i64>,
    failures: crate::ops::Causes,
    streaks: crate::ops::Streaks,
}

static OPS: Mutex<Option<Ops>> = Mutex::new(None);

/// A process's own part of `ops`, worked out when the report is written.
type Section = std::sync::Arc<dyn Fn(i64) -> serde_json::Value + Send + Sync>;
static SECTIONS: Mutex<Vec<(String, Section)>> = Mutex::new(Vec::new());

fn with_ops<R>(f: impl FnOnce(&mut Ops) -> R) -> R {
    let mut g = OPS.lock().unwrap_or_else(|e| e.into_inner());
    f(g.get_or_insert_with(Ops::default))
}

/// Count one `key` in `group` this hour (`sent`, `failed`, `refused`,
/// `skipped`, `timeouts`...; the groups each process uses are in docs/OPS.md).
pub fn count(group: &str, key: &str) {
    with_ops(|o| o.hours.add(group, key, unix_now()));
}

/// `action` was sent and confirmed: counted under `sent`, and its last success is now.
pub fn done(action: &str) {
    let now = unix_now();
    with_ops(|o| {
        o.hours.add("sent", action, now);
        o.last_ok.insert(action.chars().take(64).collect(), now);
    });
}

/// `action` failed with `cause` (see [`crate::ops::classify`]): counted under
/// `failed`, grouped by cause in `failures` with `example` (scrubbed), and,
/// with a `streak` key (an agent, or a market and action), the streak of
/// failures in a row extended. Returns the streak (0 without a key).
pub fn failed(action: &str, cause: &str, market: Option<&str>, example: &str, streak: Option<&str>) -> u32 {
    let now = unix_now();
    with_ops(|o| {
        o.hours.add("failed", action, now);
        o.failures.record(cause, action, market, example, now);
        streak.map_or(0, |k| o.streaks.failed(k, cause, action, market, example, now))
    })
}

/// The thing behind `streak` worked: its streak of failures ends.
pub fn streak_ended(streak: &str) {
    with_ops(|o| o.streaks.ok(streak));
}

/// Add or replace a section of `ops` named `name`, worked out by `f(now)`
/// each time the report is written (keep it small: bounded maps, short strings).
pub fn section(name: &str, f: impl Fn(i64) -> serde_json::Value + Send + Sync + 'static) {
    with_ops(|_| ());
    let mut g = SECTIONS.lock().unwrap_or_else(|e| e.into_inner());
    g.retain(|(n, _)| n != name);
    g.push((name.to_string(), std::sync::Arc::new(f)));
}

/// The `ops` object, or None if this process recorded nothing.
fn ops_json() -> Option<serde_json::Value> {
    let now = unix_now();
    let mut o = {
        let g = OPS.lock().unwrap_or_else(|e| e.into_inner());
        let ops = g.as_ref()?;
        serde_json::json!({
            "v": OPS_VERSION,
            "hours": ops.hours.json(),
            "last_ok": ops.last_ok,
            "failures": ops.failures.json(now),
            "stuck": ops.streaks.stuck_json(now),
        })
    };
    // Sections lock their own state: call them with no lock of ours held.
    let sections: Vec<(String, Section)> = SECTIONS.lock().unwrap_or_else(|e| e.into_inner()).clone();
    for (name, f) in sections {
        o[name.as_str()] = f(now);
    }
    Some(o)
}

// ---------------------------------------------------------------- events

/// How bad an event is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Level {
    Info,
    Warn,
    Error,
}

/// The same event (kind, market and message, numbers aside) is written at
/// most once in this many seconds; the next one says how many were held back.
pub const EVENT_REPEAT_SECS: i64 = 600;
/// An events file past this size is moved to `<name>.events.jsonl.1` (the
/// gateway normally takes the lines and truncates the file long before).
pub const MAX_EVENTS_BYTES: u64 = 4 << 20;
const RECENT_KEYS: usize = 512;

#[derive(Default)]
struct Events {
    dir: std::path::PathBuf,
    name: String,
    /// Dedupe key to (when last written, how many held back since).
    recent: std::collections::HashMap<String, (i64, u64)>,
}

static EVENTS: Mutex<Option<Events>> = Mutex::new(None);

impl Events {
    /// The JSON line for an event, or None if the same one was written lately.
    fn line(&mut self, now: i64, kind: &str, level: Level, msg: &str, market: Option<&str>, data: Option<serde_json::Value>) -> Option<String> {
        let key: String = format!("{kind}|{}|{msg}", market.unwrap_or("")).chars().filter(|c| !c.is_ascii_digit()).take(400).collect();
        if let Some((at, held)) = self.recent.get_mut(&key) {
            if now - *at < EVENT_REPEAT_SECS {
                *held += 1;
                return None;
            }
        }
        let held = self.recent.insert(key, (now, 0)).map_or(0, |(_, h)| h);
        if self.recent.len() > RECENT_KEYS {
            self.recent.retain(|_, (at, _)| now - *at < EVENT_REPEAT_SECS);
            if self.recent.len() > RECENT_KEYS {
                self.recent.clear();
            }
        }
        let mut data = data.filter(|d| !d.is_null());
        if held > 0 {
            match data.as_mut().and_then(|d| d.as_object_mut()) {
                Some(o) => {
                    o.insert("repeats".into(), held.into());
                }
                None => data = Some(serde_json::json!({ "repeats": held })),
            }
        }
        let mut v = serde_json::json!({
            "ts": now,
            "kind": kind.chars().take(64).collect::<String>(),
            "level": level,
            "msg": crate::ops::scrub(msg),
        });
        if let Some(m) = market {
            v["market"] = m.chars().take(64).collect::<String>().into();
        }
        if let Some(d) = data {
            v["data"] = d;
        }
        serde_json::to_string(&v).ok()
    }
}

/// Append one line to `<dir>/<name>.events.jsonl`. The file is created
/// readable and writable by everyone (mode 666), so the gateway, running as
/// another user, can truncate it after reading; the folder's sticky bit keeps
/// others from replacing or removing it.
fn append_event(dir: &std::path::Path, name: &str, line: &str) -> std::io::Result<()> {
    use std::io::Write;
    let path = dir.join(format!("{name}.events.jsonl"));
    let existed = match std::fs::metadata(&path) {
        Ok(m) if m.len() > MAX_EVENTS_BYTES => {
            std::fs::rename(&path, dir.join(format!("{name}.events.jsonl.1")))?;
            false
        }
        Ok(_) => true,
        Err(_) => false,
    };
    let mut f = std::fs::OpenOptions::new().create(true).append(true).open(&path)?;
    #[cfg(unix)]
    if !existed {
        use std::os::unix::fs::PermissionsExt;
        let _ = f.set_permissions(std::fs::Permissions::from_mode(0o666));
    }
    #[cfg(not(unix))]
    let _ = existed;
    f.write_all(format!("{line}\n").as_bytes())
}

/// Record an event worth keeping (a send failure, a refusal that blocks a
/// market, something stuck, a witness or source failing, readings posted or
/// missed, a settlement): one JSON line in
/// `$PREDICANT_HEALTH_DIR/<name>.events.jsonl`, which the gateway takes into
/// its event log. `kind` is snake_case (docs/OPS.md lists them), `msg` one
/// sentence (scrubbed and capped), `market` a base58 address. Does nothing
/// before [`spawn_writer`] or without `PREDICANT_HEALTH_DIR`; repeats within
/// [`EVENT_REPEAT_SECS`] are held back and counted.
pub fn event(kind: &str, level: Level, msg: &str, market: Option<&str>, data: Option<serde_json::Value>) {
    let mut g = EVENTS.lock().unwrap_or_else(|e| e.into_inner());
    let Some(ev) = g.as_mut() else { return };
    if let Some(line) = ev.line(unix_now(), kind, level, msg, market, data) {
        if let Err(e) = append_event(&ev.dir, &ev.name, &line) {
            eprintln!("event not written: {e}");
        }
    }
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
            fallback_limited: 0,
        };
        let rpc = vec![m(0, 1, 5, 0), m(60, 2, 3, 4)];
        assert_eq!(totals(&rpc, 0), (11, 15 + 23, 4));
        assert_eq!(totals(&rpc, 60), (5, 23, 4));
    }

    #[test]
    fn the_fallbacks_refusals_are_counted_apart_from_the_providers() {
        let rpc = vec![
            Minute { ts: 0, limited: 1, fallback_limited: 300, ..Default::default() },
            Minute { ts: 60, limited: 0, fallback_limited: 2, ..Default::default() },
        ];
        assert_eq!(totals(&rpc, 0).2, 1, "only the primary's refusals");
        assert_eq!((fallback_limited(&rpc, 0), fallback_limited(&rpc, 60)), (302, 2));
        // Old reports have no fallback count; a minute without one doesn't write it.
        let old: Minute = serde_json::from_str(r#"{"ts":0,"calls":{},"limited":3}"#).unwrap();
        assert_eq!((old.limited, old.fallback_limited), (3, 0));
        assert!(!serde_json::to_string(&old).unwrap().contains("fallback_limited"));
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

    #[test]
    fn events_are_one_json_line_each_and_repeats_are_held_back() {
        let mut ev = Events::default();
        let a = ev.line(1_000, "send_failed", Level::Warn, "clear failed: needs 34.52 at https://rpc.x/?api-key=K", Some("Mkt"), Some(serde_json::json!({"cause": "x"}))).unwrap();
        let v: serde_json::Value = serde_json::from_str(&a).unwrap();
        assert_eq!(v["ts"], 1_000);
        assert_eq!(v["kind"], "send_failed");
        assert_eq!(v["level"], "warn");
        assert_eq!(v["market"], "Mkt");
        assert_eq!(v["data"]["cause"], "x");
        assert!(!a.contains("api-key=K") && !a.contains('\n'), "{a}");
        // The same failure with other numbers, soon after: held back.
        assert!(ev.line(1_010, "send_failed", Level::Warn, "clear failed: needs 34.53 at https://rpc.x/?api-key=K", Some("Mkt"), None).is_none());
        assert!(ev.line(1_020, "send_failed", Level::Warn, "clear failed: needs 34.54 at https://rpc.x/?api-key=K", Some("Mkt"), None).is_none());
        // Another market is another event.
        assert!(ev.line(1_020, "send_failed", Level::Warn, "clear failed: needs 34.54", Some("Other"), None).is_some());
        // After the window it is written again, saying how many were held back.
        let b = ev.line(1_000 + EVENT_REPEAT_SECS, "send_failed", Level::Warn, "clear failed: needs 35.00 at https://rpc.x/?api-key=K", Some("Mkt"), None).unwrap();
        let v: serde_json::Value = serde_json::from_str(&b).unwrap();
        assert_eq!(v["data"]["repeats"], 2);
        let c = ev.line(5_000, "settled", Level::Info, "settled YES", None, None).unwrap();
        let v: serde_json::Value = serde_json::from_str(&c).unwrap();
        assert!(v.get("market").is_none() && v.get("data").is_none());
        for i in 0..2_000 {
            ev.line(6_000, &format!("k{i}"), Level::Info, "m", None, None);
        }
        assert!(ev.recent.len() <= RECENT_KEYS + 1, "bounded");
    }

    #[test]
    fn events_append_to_the_process_file() {
        let dir = std::env::temp_dir().join(format!("predicant-events-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        append_event(&dir, "keeper", r#"{"ts":1}"#).unwrap();
        append_event(&dir, "keeper", r#"{"ts":2}"#).unwrap();
        let text = std::fs::read_to_string(dir.join("keeper.events.jsonl")).unwrap();
        assert_eq!(text, "{\"ts\":1}\n{\"ts\":2}\n");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(dir.join("keeper.events.jsonl")).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o666, "the gateway can truncate it");
        }
        // Too big (nobody is taking the lines): moved aside, a new file started.
        let big = std::fs::OpenOptions::new().append(true).open(dir.join("keeper.events.jsonl")).unwrap();
        big.set_len(MAX_EVENTS_BYTES + 1).unwrap();
        append_event(&dir, "keeper", r#"{"ts":3}"#).unwrap();
        assert_eq!(std::fs::read_to_string(dir.join("keeper.events.jsonl")).unwrap(), "{\"ts\":3}\n");
        assert!(dir.join("keeper.events.jsonl.1").exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn ops_appear_in_the_report_once_recorded() {
        done("clear");
        count("refused", "over_budget");
        assert_eq!(failed("deliver", "blockhash_not_found", Some("Mkt"), "Blockhash not found", Some("Mkt:deliver")), 1);
        section("extra", |_| serde_json::json!({"n": 1}));
        let r = report("keeper", None);
        let ops = r.ops.expect("ops");
        assert_eq!(ops["v"], OPS_VERSION);
        let hour = ops["hours"].as_array().unwrap().last().unwrap().clone();
        assert!(hour["sent"]["clear"].as_u64().unwrap() >= 1);
        assert!(hour["failed"]["deliver"].as_u64().unwrap() >= 1);
        assert!(ops["last_ok"]["clear"].as_i64().is_some());
        assert!(ops["failures"]["blockhash_not_found"]["hour"].as_u64().unwrap() >= 1);
        assert_eq!(ops["extra"]["n"], 1);
        // It survives the trip through the file the gateway reads.
        let back: Report = serde_json::from_str(&serde_json::to_string(&Report { ops: Some(ops.clone()), ..Default::default() }).unwrap()).unwrap();
        assert_eq!(back.ops, Some(ops));
    }
}
