//! Monitoring: the state behind the Health page's newer sections and the loop
//! that keeps it current without anyone visiting the page.
//!
//! Every 15 s: new log lines (logs.rs) and the other processes' event files
//! (opsevents.rs) are taken in, and events are written to MongoDB. Every
//! minute: the money checks run after each registry pass (money.rs), the
//! wallets' balances are sampled, the health answer is worked out and every
//! issue that opened, escalated or closed since the last minute goes in the
//! event log, captured log lines are written, and once an hour has ended its
//! snapshot is kept (snapshots.rs). None of this makes an RPC call.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Duration;

use serde_json::{json, Value};

use crate::state::Shared;

#[derive(Default)]
pub struct Monitor {
    pub events: crate::opsevents::EventLog,
    pub tails: crate::opsevents::Tails,
    pub logs: crate::logs::Capture,
    pub money: Mutex<crate::money::MoneyState>,
    pub wallets: Mutex<crate::snapshots::WalletHistory>,
    pub snapshots: Mutex<std::collections::VecDeque<Value>>,
    pub clients: crate::telemetry::ClientErrors,
    /// The faucet's claims and refusals (faucet_log.rs).
    pub faucet: crate::faucet_log::Log,
    deploy: Mutex<Option<Value>>,
    /// Open issues by id.
    issues: Mutex<HashMap<String, OpenIssue>>,
}

/// How the gateway started: the commit it serves, when, how history was
/// rebuilt and how long start-up took.
pub fn set_deploy(st: &Shared, history: &str, replayed: Option<usize>, history_points: usize, startup: Duration) {
    let started_ts = predicant_sdk::health::unix_now() - st.started.elapsed().as_secs() as i64;
    let v = json!({
        "commit": commit(),
        "version": env!("CARGO_PKG_VERSION"),
        "started_ts": started_ts,
        "history": history,
        "replayed_transactions": replayed,
        "history_points_from_cache": history_points,
        "startup_secs": (startup.as_secs_f64() * 10.0).round() / 10.0,
        "mongo": st.db.is_some(),
    });
    let text = format!(
        "Gateway started{} in {:.1} s; history {}.",
        commit().map(|c| format!(" at commit {}", &c[..c.len().min(12)])).unwrap_or_default(),
        startup.as_secs_f64(),
        match history {
            "mongodb" => format!("replayed from MongoDB ({} transactions)", replayed.unwrap_or(0)),
            "chain" => "rebuilt from the whole chain".to_string(),
            "skipped" => "skipped (PREDICANT_SKIP_HISTORY)".to_string(),
            _ => "not rebuilt (the replay failed)".to_string(),
        }
    );
    *st.monitor.deploy.lock().unwrap() = Some(v.clone());
    crate::opsevents::record(st, crate::opsevents::Event::gateway("gateway_started", "info", &text, Some(v)));
}

/// The commit this gateway serves: set at build time, or in the environment.
pub fn commit() -> Option<String> {
    option_env!("PREDICANT_COMMIT")
        .map(String::from)
        .or_else(|| std::env::var("PREDICANT_COMMIT").ok())
        .map(|c| c.trim().to_string())
        .filter(|c| !c.is_empty())
}

/// The `deploy` section of `/v1/health/detail`.
pub fn deploy_section(st: &Shared) -> Value {
    let mut v = st.monitor.deploy.lock().unwrap().clone().unwrap_or_else(|| {
        json!({"commit": commit(), "version": env!("CARGO_PKG_VERSION"), "started_ts": predicant_sdk::health::unix_now() - st.started.elapsed().as_secs() as i64, "history": "starting"})
    });
    v["uptime_secs"] = json!(st.started.elapsed().as_secs());
    v
}

/// An issue as it stood when last seen open.
#[derive(Clone, Debug, PartialEq)]
pub struct OpenIssue {
    pub id: String,
    pub level: String,
    pub since: i64,
    pub text: String,
    pub market: Option<String>,
}

/// What changed in the open issues: (opened, escalated, closed).
pub fn diff_issues(open: &mut HashMap<String, OpenIssue>, issues: &[Value], now: i64) -> (Vec<Value>, Vec<Value>, Vec<OpenIssue>) {
    let mut opened = vec![];
    let mut escalated = vec![];
    let mut seen = std::collections::HashSet::new();
    for i in issues {
        let Some(id) = i["id"].as_str() else { continue };
        let level = i["level"].as_str().unwrap_or("warning").to_string();
        let text = i["text"].as_str().unwrap_or_default().to_string();
        seen.insert(id.to_string());
        match open.get_mut(id) {
            None => {
                open.insert(id.to_string(), OpenIssue { id: id.to_string(), level, since: now, text, market: i["market"].as_str().map(String::from) });
                opened.push(i.clone());
            }
            Some(was) => {
                if was.level != level && level == "critical" {
                    escalated.push(i.clone());
                }
                was.level = level;
                was.text = text;
            }
        }
    }
    let mut closed: Vec<OpenIssue> = open.values().filter(|o| !seen.contains(&o.id)).cloned().collect();
    closed.sort_by(|a, b| a.id.cmp(&b.id));
    for o in &closed {
        open.remove(&o.id);
    }
    (opened, escalated, closed)
}

fn issue_event(kind: &str, i: &Value) -> crate::opsevents::Event {
    let level = match i["level"].as_str() {
        Some("critical") => "error",
        Some("info") => "info",
        _ => "warn",
    };
    let mut e = crate::opsevents::Event::gateway(kind, level, i["text"].as_str().unwrap_or_default(), Some(json!({"id": i["id"], "area": i["area"], "issue_kind": i["kind"]})));
    e.market = i["market"].as_str().map(String::from);
    e
}

/// One minute's work.
pub async fn minute(st: &Shared) {
    crate::money::tick(st).await;
    crate::snapshots::sample_wallets(st).await;
    let detail = crate::health::compute(st).await;
    let now = predicant_sdk::health::unix_now();
    let issues = detail["issues"].as_array().cloned().unwrap_or_default();
    let (opened, escalated, closed) = diff_issues(&mut st.monitor.issues.lock().unwrap(), &issues, now);
    for i in &opened {
        crate::opsevents::record(st, issue_event("issue_opened", i));
    }
    for i in &escalated {
        crate::opsevents::record(st, issue_event("issue_escalated", i));
    }
    for o in closed {
        let text = format!("Resolved after {}: {}", crate::watchdog::ago(now - o.since), o.text);
        let mut e = crate::opsevents::Event::gateway("issue_closed", "info", &text, Some(json!({"id": o.id, "open_secs": now - o.since})));
        e.market = o.market;
        crate::opsevents::record(st, e);
    }
    crate::snapshots::maybe_take(st, &detail).await;
    crate::logs::flush(st).await;
}

pub async fn run(st: Shared) {
    let mut tick = 0u64;
    let mut interval = tokio::time::interval(Duration::from_secs(15));
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        interval.tick().await;
        crate::logs::ingest(&st);
        crate::opsevents::ingest_files(&st);
        crate::faucet_log::tick(&st, false);
        // The first minute waits for the indexer's first passes.
        if tick % 4 == 3 {
            minute(&st).await;
        }
        crate::opsevents::flush(&st).await;
        tick += 1;
    }
}

/// On shutdown: write what's waiting.
pub async fn flush_all(st: &Shared) {
    crate::logs::ingest(st);
    crate::opsevents::ingest_files(st);
    crate::faucet_log::tick(st, true);
    crate::logs::flush(st).await;
    crate::opsevents::flush(st).await;
}

/// Indexes the log, events and snapshots need, with their time-to-live.
pub async fn ensure_indexes(st: &Shared) {
    let Some(db) = &st.db else { return };
    use mongodb::bson::{doc, Document};
    use mongodb::options::IndexOptions;
    use mongodb::IndexModel;
    let ttl = |days: u64| IndexOptions::builder().expire_after(Duration::from_secs(days * 86_400)).build();
    let plan: [(&str, Document, u64); 3] = [
        (crate::opsevents::COLLECTION, doc! {"ts": 1}, crate::opsevents::KEEP_DAYS),
        (crate::logs::COLLECTION, doc! {"ts": 1}, crate::logs::KEEP_DAYS),
        (crate::snapshots::COLLECTION, doc! {"ts": 1}, crate::snapshots::KEEP_DAYS),
    ];
    for (coll, keys, days) in plan {
        let model = IndexModel::builder().keys(keys).options(ttl(days)).build();
        if let Err(e) = db.collection::<Document>(coll).create_index(model).await {
            tracing::warn!("couldn't index {coll}: {}", crate::logs::mask(&e.to_string()));
        }
    }
    // Reading one process's logs.
    let model = IndexModel::builder().keys(doc! {"p": 1, "ts": -1}).build();
    let _ = db.collection::<Document>(crate::logs::COLLECTION).create_index(model).await;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn issues_open_escalate_and_close_once() {
        let mut open = HashMap::new();
        let i = |id: &str, level: &str| json!({"id": id, "level": level, "text": id});
        let (o, e, c) = diff_issues(&mut open, &[i("a", "warning"), i("b", "critical")], 100);
        assert_eq!((o.len(), e.len(), c.len()), (2, 0, 0));
        let (o, e, c) = diff_issues(&mut open, &[i("a", "critical"), i("b", "critical")], 160);
        assert_eq!((o.len(), e.len(), c.len()), (0, 1, 0));
        let (o, e, c) = diff_issues(&mut open, &[i("a", "critical")], 220);
        assert_eq!((o.len(), e.len()), (0, 0));
        assert_eq!(c.iter().map(|o| (o.id.as_str(), o.level.as_str(), o.since)).collect::<Vec<_>>(), vec![("b", "critical", 100)]);
        // Easing back to a warning isn't news; closing is.
        let (o, e, c) = diff_issues(&mut open, &[i("a", "warning")], 280);
        assert_eq!((o.len(), e.len(), c.len()), (0, 0, 0));
        let (_, _, c) = diff_issues(&mut open, &[], 340);
        assert_eq!(c.len(), 1);
        assert!(open.is_empty());
    }
}
