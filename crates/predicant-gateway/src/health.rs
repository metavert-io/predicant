//! `GET /v1/health/detail`: the hosted deployment's health in one answer, for
//! the web app's Health page. RPC use (this gateway's calls plus the reports the
//! keeper, market maker and swarm write to `PREDICANT_HEALTH_DIR`), whether each
//! part is still finishing its work, how far behind the chain the index is,
//! markets that closed but haven't settled, and the operators' SOL balances,
//! with the problems spelled out in plain words.
//!
//! Settings (all optional):
//! - `PREDICANT_HEALTH_DIR`: the folder the other processes write reports to.
//! - `PREDICANT_RPC_PLAN_CREDITS`, `PREDICANT_RPC_PLAN_NAME`: the RPC plan's
//!   monthly credits and name, to compare use against.
//! - `PREDICANT_HEALTH_WALLETS`: more wallets to watch, `label=address,...`.

use std::collections::BTreeMap;

use anchor_lang::prelude::Pubkey;
use axum::extract::State;
use axum::Json;
use predicant_sdk::health::{self, Minute, Report};
use predicant_sdk::{status, Rule};
use serde::Serialize;
use serde_json::{json, Value};

use crate::api::R;
use crate::state::Shared;

/// A wallet whose SOL balance the health page shows.
#[derive(Clone, Debug, Serialize)]
pub struct Wallet {
    pub label: String,
    pub address: String,
    /// None until read (or when the account doesn't exist yet).
    pub lamports: Option<u64>,
    /// Below this the page warns.
    pub low_lamports: u64,
}

const SOL: u64 = 1_000_000_000;
/// A wallet with fewer days of SOL than this at its last day's rate is a warning...
pub(crate) const RUNWAY_WARN_DAYS: f64 = 3.0;
/// ...and with fewer than this, critical.
pub(crate) const RUNWAY_CRITICAL_DAYS: f64 = 1.0;
/// The faucet wallet's warning line.
pub(crate) const FAUCET_LOW_LAMPORTS: u64 = SOL / 2;

/// A wallet's `runway` object (`wallets[]` here, `wallet` in `/v1/faucet/log`).
pub(crate) fn runway_json(r: &crate::snapshots::Runway) -> Value {
    json!({
        "burn_sol_per_day": r.burn_lamports_per_day.map(|b| (b / SOL as f64 * 1e4).round() / 1e4),
        "days_left": r.days_left.map(|d| (d * 10.0).round() / 10.0),
        "measured_hours": (r.measured_secs as f64 / 360.0).round() / 10.0,
        "topped_up_sol": r.topped_up_lamports as f64 / SOL as f64,
    })
}
/// The feed down this long is a warning.
/// How long after the gateway starts its bots' fallback calls aren't an issue
/// (they start first and reach the localhost endpoint once it's up).
const STARTUP_GRACE_SECS: i64 = 180;
const FEED_DOWN_SECS: u64 = 300;
/// Browser error reports in an hour that make a warning.
const CLIENT_ERRORS_WARN: u64 = 10;
/// Reports older than this mean the process stopped (they're written every minute).
const REPORT_STALE_SECS: i64 = 180;

fn health_dir() -> Option<String> {
    std::env::var("PREDICANT_HEALTH_DIR").ok().filter(|d| !d.is_empty())
}

/// The other processes' reports.
pub fn reports() -> Vec<Report> {
    health_dir().map(|d| health::read_reports(&d)).unwrap_or_default()
}

/// The wallets to watch: each reporting process's own, the faucet's and any in
/// `PREDICANT_HEALTH_WALLETS`.
pub fn watched_wallets(st: &Shared) -> Vec<(String, Pubkey, u64)> {
    let mut out: Vec<(String, Pubkey, u64)> = vec![];
    for r in reports() {
        if let Some(k) = r.pubkey.as_deref().and_then(|p| p.parse().ok()) {
            out.push((r.name.clone(), k, SOL / 2));
        }
    }
    if let Some(f) = &st.faucet {
        use solana_signer::Signer;
        out.push(("faucet".into(), f.pubkey(), FAUCET_LOW_LAMPORTS));
    }
    if let Ok(list) = std::env::var("PREDICANT_HEALTH_WALLETS") {
        for item in list.split(',').map(str::trim).filter(|s| !s.is_empty()) {
            if let Some((label, addr)) = item.split_once('=') {
                if let Ok(k) = addr.trim().parse() {
                    out.push((label.trim().to_string(), k, SOL));
                }
            }
        }
    }
    let mut seen = std::collections::HashSet::new();
    out.retain(|(_, k, _)| seen.insert(*k));
    out
}

#[derive(Serialize)]
struct Issue {
    /// "critical" (something is failing now), "warning", or "info" (a note:
    /// nothing to act on, such as a live-test market's late deadline).
    level: &'static str,
    area: &'static str,
    /// What kind of problem (snake_case), for grouping and the event log.
    kind: &'static str,
    text: String,
    /// The market it concerns, if any.
    #[serde(skip_serializing_if = "Option::is_none")]
    market: Option<String>,
    /// Stable while the problem lasts (kind plus market, process or wallet):
    /// the event log notes when it opens and closes.
    id: String,
}

impl Issue {
    fn new(level: &'static str, area: &'static str, kind: &'static str, about: &str, text: String) -> Issue {
        Issue { level, area, kind, text, market: None, id: if about.is_empty() { kind.to_string() } else { format!("{kind}:{about}") } }
    }

    fn for_market(level: &'static str, area: &'static str, kind: &'static str, market: &str, text: String) -> Issue {
        Issue { market: Some(market.to_string()), ..Issue::new(level, area, kind, market, text) }
    }
}

/// Each process's `ops` object from its report file, verbatim (the bots'
/// per-action counts, refusals, failures; their shape is theirs). Missing is
/// normal; one over 32 KB is left out.
fn ops_objects() -> std::collections::HashMap<String, Value> {
    let Some(dir) = health_dir() else { return Default::default() };
    let Ok(rd) = std::fs::read_dir(&dir) else { return Default::default() };
    let mut out = std::collections::HashMap::new();
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        if !name.ends_with(".json") || name.starts_with('.') {
            continue;
        }
        let Ok(bytes) = std::fs::read(e.path()) else { continue };
        if bytes.len() > 4 << 20 {
            continue;
        }
        let Ok(v) = serde_json::from_slice::<Value>(&bytes) else { continue };
        let (Some(n), Some(ops)) = (v["name"].as_str(), v.get("ops")) else { continue };
        let ops = if ops.to_string().len() <= 32 * 1024 { ops.clone() } else { json!({"omitted": "larger than 32 KB"}) };
        out.insert(n.to_string(), ops);
    }
    out
}

/// Issues in order of severity: critical, warning, then notes.
fn level_rank(level: &str) -> u8 {
    match level {
        "critical" => 0,
        "warning" => 1,
        _ => 2,
    }
}

fn ago(secs: i64) -> String {
    let s = secs.max(0);
    if s < 90 {
        format!("{s} s")
    } else if s < 5400 {
        format!("{} min", s / 60)
    } else if s < 172_800 {
        format!("{:.1} h", s as f64 / 3600.0)
    } else {
        format!("{} days", s / 86_400)
    }
}

fn window(rpc: &[Minute], since: i64) -> Value {
    let (calls, credits, limited) = health::totals(rpc, since);
    json!({"calls": calls, "credits": credits, "limited": limited, "fallback_limited": health::fallback_limited(rpc, since)})
}

/// The RPC issues from the last ten minutes' refusals: the paid provider's are
/// critical (`rpc_limited`); the free fallback's (`rpc_fallback_limited`) only
/// a note, since that endpoint is used while the gateway restarts or the
/// provider fails, and refusing there costs nothing and blocks nothing the
/// provider can't do.
fn refusal_issues(merged: &[Minute], now: i64) -> Vec<Issue> {
    let mut out = vec![];
    let (_, _, limited) = health::totals(merged, now - 600);
    let plural = |n: u64| if n == 1 { "" } else { "s" };
    if limited > 0 {
        out.push(Issue::new(
            "critical",
            "rpc",
            "rpc_limited",
            "",
            format!("The RPC provider refused {limited} call{} in the last 10 minutes (a rate limit or a used-up plan). Keepers can't settle markets while this lasts.", plural(limited)),
        ));
    }
    let fallback = health::fallback_limited(merged, now - 600);
    if fallback > 0 {
        out.push(Issue::new(
            "info",
            "rpc",
            "rpc_fallback_limited",
            "",
            format!(
                "The free fallback RPC endpoint refused {fallback} call{} in the last 10 minutes (its rate limit). The bots use it only while the gateway restarts or the main endpoint fails; those calls are retried.",
                plural(fallback)
            ),
        ));
    }
    out
}

pub async fn detail(State(st): State<Shared>) -> R {
    Ok(Json(compute(&st).await))
}

/// The answer of `/v1/health/detail` (also worked out every minute by the monitor).
pub async fn compute(st: &Shared) -> Value {
    let now = health::unix_now();
    let me = health::report("gateway", None);
    let mut parts = reports();
    parts.retain(|r| r.name != "gateway");
    let has_dir = health_dir().is_some();
    let mut all = vec![me];
    all.extend(parts);

    let mut issues: Vec<Issue> = vec![];

    // ---- RPC use
    let hour = now - 3600;
    let day = now - 86_400;
    let mut series: BTreeMap<i64, u64> = BTreeMap::new();
    let mut by_process = vec![];
    for r in &all {
        let mut methods: BTreeMap<&str, u64> = BTreeMap::new();
        for m in r.rpc.iter().filter(|m| m.ts >= day) {
            for (method, n) in &m.calls {
                *methods.entry(method).or_insert(0) += n;
                *series.entry(m.ts - m.ts.rem_euclid(600)).or_insert(0) += n * health::credits(method);
            }
        }
        let mut by_method: Vec<Value> = methods
            .iter()
            .map(|(method, n)| json!({"method": method, "calls": n, "credits": n * health::credits(method)}))
            .collect();
        by_method.sort_by_key(|v| std::cmp::Reverse(v["credits"].as_u64().unwrap_or(0)));
        by_process.push(json!({
            "name": r.name,
            "last_hour": window(&r.rpc, hour),
            "last_24h": window(&r.rpc, day),
            "by_method": by_method,
        }));
    }
    let merged: Vec<Minute> = all.iter().flat_map(|r| r.rpc.iter().cloned()).collect();
    // Project a month from each process's recent steady rate: its last hour of
    // whole minutes, leaving out its first five minutes (a gateway replays the
    // chain's history when it starts, which says nothing about the month).
    let (projected_month, measured_secs) = project_month(&all, now);
    let plan_credits: Option<u64> = std::env::var("PREDICANT_RPC_PLAN_CREDITS").ok().and_then(|v| v.parse().ok());
    let plan_name = std::env::var("PREDICANT_RPC_PLAN_NAME").ok().filter(|v| !v.is_empty());
    issues.extend(refusal_issues(&merged, now));
    // While the gateway starts, the bots (started first) reach its localhost
    // endpoint only after it's up and use the fallback meanwhile: expected, not a failure.
    let settled_from = now - st.started.elapsed().as_secs() as i64 + STARTUP_GRACE_SECS;
    let fallback_10m: u64 = merged
        .iter()
        .filter(|m| m.ts >= now - 600 && m.ts >= settled_from)
        .flat_map(|m| m.calls.iter())
        .filter(|(method, _)| method.starts_with(health::FALLBACK_PREFIX))
        .map(|(_, n)| n)
        .sum();
    if fallback_10m > 0 {
        issues.push(Issue::new(
            "warning",
            "rpc",
            "rpc_fallback",
            "",
            format!(
                "The main RPC endpoint failed, so {fallback_10m} call{} in the last 10 minutes went to the fallback endpoint.",
                if fallback_10m == 1 { "" } else { "s" }
            ),
        ));
    }
    if let Some(plan) = plan_credits.filter(|p| *p > 0) {
        let share = projected_month / plan as f64;
        if share > 0.7 {
            issues.push(Issue::new(
                if share > 1.0 { "critical" } else { "warning" },
                "rpc",
                "rpc_plan",
                "",
                format!("At the current rate this deployment would use {:.0}% of the RPC plan's monthly credits.", share * 100.0),
            ));
        }
    }

    // ---- Processes
    let ops = ops_objects();
    let processes: Vec<Value> = all
        .iter()
        .map(|r| {
            let reporting = r.name == "gateway" || now - r.updated_ts <= REPORT_STALE_SECS;
            json!({
                "ops": ops.get(&r.name),
                "name": r.name,
                "pubkey": r.pubkey,
                "started_ts": r.started_ts,
                "updated_ts": r.updated_ts,
                "reporting": reporting,
                "last_ok_ts": r.last_ok_ts,
                "last_error_ts": r.last_error_ts,
                "last_error": r.last_error,
            })
        })
        .collect();
    // How long each part may go without finishing a pass before it's a problem.
    let limits: [(&str, &str, i64, &'static str); 5] = [
        ("gateway", "the index of the chain", 90, "critical"),
        ("keeper", "the keeper (clears batches, posts readings, settles)", 120, "critical"),
        ("market-maker", "the market maker", 600, "warning"),
        ("swarm", "the agent swarm", 1800, "warning"),
        // One pass an hour: three missed is a problem.
        ("seeder", "the price-market seeder", 3 * 3_600 + 600, "warning"),
    ];
    for (name, what, max_secs, level) in limits {
        let Some(r) = all.iter().find(|r| r.name == name) else {
            if has_dir && name == "keeper" {
                issues.push(Issue::new("warning", "processes", "process_missing", name, "The keeper isn't reporting its health.".into()));
            }
            continue;
        };
        if r.name != "gateway" && now - r.updated_ts > REPORT_STALE_SECS {
            issues.push(Issue::new(level, "processes", "process_stale", name, format!("{} stopped reporting {} ago.", capital(what), ago(now - r.updated_ts))));
            continue;
        }
        let since_ok = now - r.last_ok_ts.unwrap_or(r.started_ts);
        if since_ok > max_secs && now - r.started_ts > max_secs {
            let why = r.last_error.as_deref().map(|e| format!(" Last error: {e}")).unwrap_or_default();
            issues.push(Issue::new(level, "processes", "process_stuck", name, format!("{} hasn't finished a pass in {}.{why}", capital(what), ago(since_ok))));
        }
    }

    // The keeper's slow lane (witnesses, readings from the past) runs beside its
    // passes, which say nothing about it.
    if let Some(text) = all.iter().find(|r| r.name == "keeper" && now - r.updated_ts <= REPORT_STALE_SECS).and_then(|r| slow_lane_issue(r, now)) {
        issues.push(Issue::new("warning", "processes", "keeper_slow_lane", "keeper", text));
    }

    // The witness serves requests rather than running passes: a problem when it
    // stops reporting (web markets can't get evidence), or when a source it reads
    // hasn't answered once in a while (direct fetches that its fallback rescues,
    // like a site refusing this server's address, are normal and not counted).
    if let Some(w) = all.iter().find(|r| r.name == "witness") {
        if now - w.updated_ts > REPORT_STALE_SECS {
            issues.push(Issue::new("critical", "witnesses", "witness_stale", "witness", format!("The witness stopped reporting {} ago; web markets can't get evidence while it's down.", ago(now - w.updated_ts))));
        } else {
            for (host, s) in w.ops.as_ref().and_then(|o| o.get("sources")).and_then(|s| s.as_object()).into_iter().flatten() {
                if let Some(text) = source_failing(host, s, now) {
                    issues.push(Issue::new("warning", "witnesses", "source_failing", "", text));
                }
            }
        }
    }

    // The WARP route (scripts/warp-supervisor.sh): witnesses and the context fetcher read sites
    // that refuse this server's address (ESPN) through it.
    if let Some(w) = all.iter().find(|r| r.name == "warp") {
        if let Some((level, text)) = warp_issue(w, now) {
            issues.push(Issue::new(level, "witnesses", "warp_down", "", text));
        }
    }

    // ---- Chain, markets and wallets
    let c = st.cache.read().await;
    let lag_slots = c.slot.saturating_sub(c.indexed_slot);
    if c.slot > 0 && lag_slots > 300 {
        issues.push(Issue::new(
            "warning",
            "chain",
            "index_lag",
            "",
            format!("Trade history is {lag_slots} slots (about {}) behind the chain.", ago((lag_slots as f64 * 0.4) as i64)),
        ));
    }
    let chain_now = if c.chain_ts > 0 { c.chain_ts } else { now };
    let mut overdue = vec![];
    for (k, m) in &c.markets {
        if !m.opened || m.status == status::SETTLED || m.close_ts <= 0 || chain_now < m.close_ts {
            continue;
        }
        let late = chain_now - m.close_ts;
        // A price market whose reading window and grace period are over can be
        // settled INVALID by anyone.
        let invalid_from = match &m.rule {
            Rule::PythPrice { max_delay_secs, .. } => Some(m.close_ts + *max_delay_secs as i64 + predicant::instructions::resolve::INVALID_GRACE_SECS),
            _ => None,
        };
        let invalid_possible = invalid_from.is_some_and(|t| chain_now >= t);
        if late < 600 && !invalid_possible {
            continue;
        }
        let title = c.market_view(k, m, c.slot)["title"].as_str().unwrap_or_default().to_string();
        overdue.push(json!({
            "address": k.to_string(),
            "title": title,
            "close_ts": m.close_ts,
            "late_secs": late,
            "invalid_possible": invalid_possible,
        }));
    }
    overdue.sort_by_key(|v| std::cmp::Reverse(v["late_secs"].as_i64().unwrap_or(0)));
    // The deadline watchdog: everything late, from memory.
    let findings = crate::watchdog::check(&c, now, &st.cfg.test_keys);
    for f in &findings {
        let area = if matches!(f.kind, "batch_overdue" | "orders_undelivered") { "batches" } else { "markets" };
        issues.push(Issue::for_market(f.level, area, f.kind, &f.market, f.text.clone()));
    }
    let deadlines = crate::watchdog::section(&findings, now);
    // Price markets missing readings, in the shape the keeper-hermes change (PR #53) gives them.
    let mut missing_readings: Vec<Value> = findings
        .iter()
        .filter(|f| f.kind.starts_with("price_"))
        .map(|f| json!({"address": f.market, "title": f.title, "close_ts": f.detail["close_ts"], "missing": f.detail["missing"], "invalid_from": f.detail["invalid_from_ts"], "test_market": f.detail["test_market"] == true}))
        .collect();
    missing_readings.sort_by_key(|v| v["close_ts"].as_i64().unwrap_or(0));
    let runways: Vec<crate::snapshots::Runway> = {
        let h = st.monitor.wallets.lock().unwrap();
        c.wallets.iter().map(|w| h.runway(&w.address, now)).collect()
    };
    let wallets: Vec<Value> = c
        .wallets
        .iter()
        .zip(&runways)
        .map(|(w, r)| {
            json!({
                "label": w.label,
                "address": w.address,
                "sol": w.lamports.map(|l| l as f64 / SOL as f64),
                "lamports": w.lamports,
                "low_sol": w.low_lamports as f64 / SOL as f64,
                "runway": runway_json(r),
            })
        })
        .collect();
    for (w, r) in c.wallets.iter().zip(&runways) {
        if let Some(l) = w.lamports.filter(|l| *l < w.low_lamports) {
            issues.push(Issue::new(
                if l < w.low_lamports / 5 { "critical" } else { "warning" },
                "wallets",
                "wallet_low",
                &w.label,
                format!("The {} wallet has {:.3} SOL left.", w.label, l as f64 / SOL as f64),
            ));
        }
        if let (Some(days), Some(burn)) = (r.days_left, r.burn_lamports_per_day) {
            if days < RUNWAY_WARN_DAYS {
                issues.push(Issue::new(
                    if days < RUNWAY_CRITICAL_DAYS { "critical" } else { "warning" },
                    "wallets",
                    "wallet_runway",
                    &w.label,
                    format!("The {} wallet spends about {:.3} SOL a day: {:.1} days left at that rate.", w.label, burn / SOL as f64, days),
                ));
            }
        }
    }
    let chain = json!({"slot": c.slot, "indexed_slot": c.indexed_slot, "lag_slots": lag_slots, "chain_ts": c.chain_ts});
    drop(c);

    // ---- The transaction feed
    let feed = st.feed.stats_json(now);
    if let Some(down) = feed["down_for_secs"].as_u64().filter(|d| *d > FEED_DOWN_SECS && st.started.elapsed().as_secs() > FEED_DOWN_SECS) {
        issues.push(Issue::new(
            "warning",
            "feed",
            "feed_down",
            "",
            format!("The transaction feed has been down for {}; the gateway polls the chain every 3 s instead (more RPC calls).", ago(down as i64)),
        ));
    }
    if let Some(n) = feed["missed_last_hour"].as_u64().filter(|n| *n > 0) {
        issues.push(Issue::new(
            "warning",
            "feed",
            "feed_missed",
            "",
            format!("The history check found {n} transaction{} in the last hour that the live feed missed (indexed late, not lost).", if n == 1 { "" } else { "s" }),
        ));
    }

    // ---- Money checks
    let money_checks = crate::money::section(st);
    for f in money_checks["failures"].as_array().into_iter().flatten() {
        let level = if f["level"] == "critical" { "critical" } else { "warning" };
        let kind = if f["check"] == "vault_covers" { "money_vault_covers" } else { "money_vault_books" };
        issues.push(Issue::for_market(level, "money", kind, f["market"].as_str().unwrap_or_default(), format!("Money check: {}", f["text"].as_str().unwrap_or_default())));
    }

    // ---- Browsers' reports, events and logs (counts only)
    let client_errors = st.monitor.clients.section(now);
    if let Some(n) = client_errors["last_hour"].as_u64().filter(|n| *n >= CLIENT_ERRORS_WARN) {
        issues.push(Issue::new("warning", "web", "client_errors", "", format!("Browsers reported {n} failed sends or simulations in the last hour.")));
    }
    let logs = st.monitor.logs.counts(now);
    if logs["stored_bytes_today"].as_u64().unwrap_or(0) >= logs["daily_cap_bytes"].as_u64().unwrap_or(u64::MAX) {
        issues.push(Issue::new("warning", "logs", "logs_over_cap", "", "Today's log allowance is used up: log lines aren't kept until midnight UTC.".into()));
    }
    let events = st.monitor.events.counts(now);
    let snapshots = {
        let list = st.monitor.snapshots.lock().unwrap();
        json!({"kept_in_memory": list.len(), "last_hour": list.back().and_then(|v| v["hour"].as_i64()), "stored": st.db.is_some()})
    };

    issues.sort_by_key(|i| level_rank(i.level));
    let series: Vec<Value> = series.into_iter().map(|(ts, credits)| json!({"ts": ts, "credits": credits})).collect();
    json!({
        "now": now,
        "ok": !issues.iter().any(|i| i.level == "critical"),
        "issues": issues,
        "rpc": {
            "plan": plan_credits.map(|p| json!({"name": plan_name, "credits_month": p})),
            "last_hour": window(&merged, hour),
            "last_24h": window(&merged, day),
            "measured_secs": measured_secs.min(86_400),
            "projected_month_credits": projected_month.round() as u64,
            "series": series,
            "by_process": by_process,
            "pricing": "Helius: 10 credits for getProgramAccounts, 1 for every other call. Counted by these processes; the provider's dashboard is the bill.",
        },
        "processes": processes,
        "chain": chain,
        "markets": {"overdue": overdue, "missing_readings": missing_readings},
        "wallets": wallets,
        "reports_configured": has_dir,
        "deadlines": deadlines,
        "feed": feed,
        "money_checks": money_checks,
        "deploy": crate::monitor::deploy_section(st),
        "client_errors": client_errors,
        "events": events,
        "logs": logs,
        "snapshots": snapshots,
    })
}

/// How long a source may go without one successful fetch, while it's being asked, before it's an issue.
const SOURCE_SILENT_SECS: i64 = 900;

/// A source host the witness keeps asking that hasn't answered once in
/// `SOURCE_SILENT_SECS` (its `ops.sources` entry), as an issue's text.
fn source_failing(host: &str, s: &Value, now: i64) -> Option<String> {
    let asked = s["requests_hour"].as_u64().unwrap_or(0);
    let last_ok = s["last_ok_ts"].as_i64();
    let silent = match last_ok {
        Some(t) => now - t,
        None => i64::MAX,
    };
    if asked == 0 || silent <= SOURCE_SILENT_SECS {
        return None;
    }
    let since = if last_ok.is_some() { format!("in {}", ago(silent)) } else { "since the witness started".into() };
    let why = s["last_error"].as_str().map(|e| format!(" Last error: {e}.")).unwrap_or_default();
    Some(format!("{host} hasn't answered the witness successfully {since} ({asked} requests in the last hour). Markets reading it can't get evidence.{why}"))
}

/// The keeper's slow lane on one pass this long, or without a finished pass, is a
/// problem: every market's work in it has a deadline of a minute at most.
const SLOW_LANE_STUCK_SECS: i64 = 15 * 60;

/// The keeper's slow lane (`ops.lanes.slow`, docs/OPS.md) stuck, as an issue's text.
/// None for a keeper that doesn't report its lanes.
fn slow_lane_issue(r: &health::Report, now: i64) -> Option<String> {
    const WHAT: &str = "The keeper's slow lane (web evidence and challenges, paying witnesses, price readings from the past)";
    let slow = r.ops.as_ref()?.get("lanes")?.get("slow")?;
    match slow["running_since_ts"].as_i64() {
        Some(t) if now - t > SLOW_LANE_STUCK_SECS => Some(format!("{WHAT} has been on one pass for {}. Clearing, readings and settling go on.", ago(now - t))),
        Some(_) => None,
        None => {
            let last = slow["last_ts"].as_i64().unwrap_or(r.started_ts);
            (now - last > SLOW_LANE_STUCK_SECS && now - r.started_ts > SLOW_LANE_STUCK_SECS)
                .then(|| format!("{WHAT} hasn't finished a pass in {}. Clearing, readings and settling go on.", ago(now - last)))
        }
    }
}

/// The WARP route down this long is a warning...
const WARP_WARN_SECS: i64 = 300;
/// ...and this long, critical (sports markets read through it close unread).
const WARP_CRITICAL_SECS: i64 = 1800;

/// The WARP supervisor's report (`warp.json`) as an issue: stopped reporting, or no
/// traffic through the tunnel for a while.
fn warp_issue(r: &health::Report, now: i64) -> Option<(&'static str, String)> {
    const WHY: &str = "witnesses and market context can't read sites that refuse this server's address (ESPN) while it lasts";
    if now - r.updated_ts > REPORT_STALE_SECS {
        return Some(("warning", format!("The WARP route's supervisor stopped reporting {} ago; {WHY}.", ago(now - r.updated_ts))));
    }
    let ops = r.ops.as_ref()?;
    if ops["state"] == "healthy" {
        return None;
    }
    let down = now - ops["since_ts"].as_i64().unwrap_or(r.started_ts);
    if down < WARP_WARN_SECS {
        return None;
    }
    let level = if down >= WARP_CRITICAL_SECS { "critical" } else { "warning" };
    let doing = match (ops["state"].as_str(), ops["next_registration_ts"].as_i64()) {
        (Some("waiting" | "unregistered"), Some(t)) if t > now => format!("No endpoint worked; it registers a new WARP device in {}.", ago(t - now)),
        (Some("waiting" | "unregistered"), _) => "No endpoint worked; it is registering a new WARP device.".to_string(),
        _ => format!(
            "It is trying endpoint {} of {} ({}).",
            ops["endpoints_tried"].as_u64().unwrap_or(0) + 1,
            ops["endpoints"].as_u64().unwrap_or(0),
            ops["endpoint"].as_str().unwrap_or("?")
        ),
    };
    let why = r.last_error.as_deref().map(|e| format!(" Last error: {e}.")).unwrap_or_default();
    Some((level, format!("The WARP route has passed no traffic for {}: {WHY}. {doing}{why}", ago(down))))
}

fn capital(s: &str) -> String {
    let mut c = s.chars();
    c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
}

/// Credits a month at each process's steady rate (see `detail`), and the longest
/// window measured.
fn project_month(all: &[health::Report], now: i64) -> (f64, i64) {
    const MONTH: f64 = 30.0 * 86_400.0;
    let mut total = 0.0;
    let mut longest = 0;
    for r in all {
        // Whole minutes only, up to the process's last report (written each minute).
        let last = if r.updated_ts > 0 { r.updated_ts.min(now) } else { now };
        let end = last - last.rem_euclid(60);
        let warm = r.warm_ts.unwrap_or(if r.started_ts > 0 { r.started_ts + 300 } else { 0 });
        let from = (end - 3600).max(warm - warm.rem_euclid(60) + 60);
        let secs = end - from;
        if secs < 120 {
            // Just started: everything so far, over at least ten minutes.
            let (_, c, _) = health::totals(&r.rpc, end - 3600);
            total += c as f64 * MONTH / (last - r.started_ts).max(600) as f64;
            continue;
        }
        let credits: u64 = r
            .rpc
            .iter()
            .filter(|m| m.ts >= from && m.ts < end)
            .flat_map(|m| m.calls.iter().map(|(method, n)| n * health::credits(method)))
            .sum();
        total += credits as f64 * MONTH / secs as f64;
        longest = longest.max(secs);
    }
    (total, longest.max(600))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_warp_route_down_is_an_issue() {
        let now = 1_800_000_000;
        let rep = |state: &str, since: i64, updated: i64| health::Report {
            name: "warp".into(),
            started_ts: now - 7200,
            updated_ts: updated,
            last_error: Some("no traffic through the tunnel for 180 s via 162.159.192.1:2408 (no handshake yet)".into()),
            ops: Some(json!({"state": state, "since_ts": since, "endpoint": "162.159.192.1:500", "endpoints_tried": 3, "endpoints": 7, "next_registration_ts": null})),
            ..Default::default()
        };
        assert_eq!(warp_issue(&rep("healthy", now - 7200, now - 10), now), None);
        // A short gap: still trying, nothing to report yet.
        assert_eq!(warp_issue(&rep("failing", now - 120, now - 10), now), None);
        let (level, text) = warp_issue(&rep("failing", now - 600, now - 10), now).unwrap();
        assert_eq!(level, "warning");
        assert!(text.starts_with("The WARP route has passed no traffic for 10 min"), "{text}");
        assert!(text.contains("trying endpoint 4 of 7 (162.159.192.1:500)"), "{text}");
        assert_eq!(warp_issue(&rep("failing", now - 3600, now - 10), now).unwrap().0, "critical");
        let mut waiting = rep("waiting", now - 3600, now - 10);
        waiting.ops.as_mut().unwrap()["next_registration_ts"] = json!(now + 300);
        assert!(warp_issue(&waiting, now).unwrap().1.contains("registers a new WARP device in 5 min"));
        let (level, text) = warp_issue(&rep("healthy", now, now - 600), now).unwrap();
        assert_eq!(level, "warning");
        assert!(text.starts_with("The WARP route's supervisor stopped reporting 10 min ago"), "{text}");
    }

    #[test]
    fn a_stuck_keeper_slow_lane_is_an_issue() {
        let now = 1_800_000_000;
        let rep = |slow: Value| health::Report { name: "keeper".into(), started_ts: now - 7200, updated_ts: now - 10, ops: Some(json!({"lanes": {"slow": slow}})), ..Default::default() };
        assert_eq!(slow_lane_issue(&rep(json!({"last_ts": now - 30, "running_since_ts": now - 5})), now), None);
        // One pass running for 20 minutes.
        let text = slow_lane_issue(&rep(json!({"last_ts": now - 1300, "running_since_ts": now - 1200})), now).unwrap();
        assert!(text.contains("has been on one pass for 20 min"), "{text}");
        // None finished for 20 minutes, none running.
        let text = slow_lane_issue(&rep(json!({"last_ts": now - 1200, "running_since_ts": null})), now).unwrap();
        assert!(text.contains("hasn't finished a pass in 20 min"), "{text}");
        // A keeper that doesn't report lanes, or one just started: nothing.
        assert_eq!(slow_lane_issue(&health::Report { ops: Some(json!({"v": 1})), ..rep(json!({})) }, now), None);
        let fresh = health::Report { started_ts: now - 60, ..rep(json!({"last_ts": null, "running_since_ts": null})) };
        assert_eq!(slow_lane_issue(&fresh, now), None);
    }

    #[test]
    fn only_the_providers_refusals_are_critical() {
        let now = 1_800_000_000;
        let m = |limited, fallback_limited| Minute { ts: now - 120, limited, fallback_limited, ..Default::default() };
        let of = |minutes: &[Minute]| refusal_issues(minutes, now).into_iter().map(|i| (i.kind, i.level)).collect::<Vec<_>>();
        // The keeper on the public fallback while the gateway restarted: a note.
        assert_eq!(of(&[m(0, 302)]), vec![("rpc_fallback_limited", "info")]);
        assert!(refusal_issues(&[m(0, 302)], now)[0].text.starts_with("The free fallback RPC endpoint refused 302 calls"));
        // The paid provider refusing: critical, as before.
        assert_eq!(of(&[m(3, 0)]), vec![("rpc_limited", "critical")]);
        assert_eq!(of(&[m(1, 1)]), vec![("rpc_limited", "critical"), ("rpc_fallback_limited", "info")]);
        // Older than ten minutes: nothing.
        assert!(refusal_issues(&[Minute { ts: now - 700, limited: 5, fallback_limited: 5, ..Default::default() }], now).is_empty());
        assert!(level_rank("critical") < level_rank("warning") && level_rank("warning") < level_rank("info"));
    }

    async fn state() -> Shared {
        let rpc = crate::test_support::MockRpc::start(&[]).await;
        let cfg = crate::state::Config { cluster: "devnet".into(), collateral_mint: None, x402_pay_to: None, x402_price: 0, known: Default::default(), test_keys: Default::default() };
        std::sync::Arc::new(crate::state::AppState::new(cfg, predicant_sdk::rpc::Rpc::new(&rpc.url), None, 16, None, None))
    }

    #[test]
    fn the_projection_leaves_out_the_startup_replay() {
        let now = 1_800_000_000 - 1_800_000_000 % 60 + 30;
        let start = now - 2 * 3600;
        let minute = |ts: i64, n: u64| Minute { ts, calls: [("getTransaction".to_string(), n)].into(), ..Default::default() };
        // A replay of 5,000 calls in the first two minutes, then 10 calls a minute.
        let mut rpc = vec![minute(start - start % 60, 3_000), minute(start - start % 60 + 60, 2_000)];
        let mut t = start - start % 60 + 120;
        while t < now {
            rpc.push(minute(t, 10));
            t += 60;
        }
        let r = health::Report { name: "gateway".into(), pubkey: None, started_ts: start, warm_ts: None, updated_ts: now, last_ok_ts: Some(now), last_error_ts: None, last_error: None, rpc, ops: None };
        let (month, secs) = project_month(&[r.clone()], now);
        assert_eq!(secs, 3600);
        assert!((month - 10.0 * 60.0 * 24.0 * 30.0).abs() < 1.0, "{month}");
        // A replay that ran past five minutes: counted from when the gateway says it ended.
        let mut long = r;
        long.started_ts = now - 30 * 60;
        let replay_end = long.started_ts + 12 * 60;
        long.warm_ts = Some(replay_end);
        for m in long.rpc.iter_mut().filter(|m| m.ts >= long.started_ts - 60 && m.ts < replay_end) {
            m.calls.insert("getTransaction".into(), 1_000);
        }
        let (month, _) = project_month(&[long], now);
        assert!((month - 10.0 * 60.0 * 24.0 * 30.0).abs() < 1.0, "{month}");
    }

    #[tokio::test]
    async fn low_wallets_are_issues_and_the_answer_has_every_part() {
        let st = state().await;
        st.cache.write().await.wallets = vec![
            Wallet { label: "keeper".into(), address: Pubkey::new_unique().to_string(), lamports: Some(SOL / 4), low_lamports: SOL / 2 },
            Wallet { label: "deployer".into(), address: Pubkey::new_unique().to_string(), lamports: Some(SOL / 10), low_lamports: SOL },
            Wallet { label: "faucet".into(), address: Pubkey::new_unique().to_string(), lamports: Some(3 * SOL), low_lamports: SOL / 2 },
        ];
        let Ok(Json(v)) = detail(State(st)).await else { panic!("detail failed") };
        let issues = v["issues"].as_array().unwrap();
        let wallet_issues: Vec<(&str, &str)> =
            issues.iter().filter(|i| i["area"] == "wallets").map(|i| (i["level"].as_str().unwrap(), i["text"].as_str().unwrap())).collect();
        // Critical ones come first.
        assert_eq!(wallet_issues, vec![("critical", "The deployer wallet has 0.100 SOL left."), ("warning", "The keeper wallet has 0.250 SOL left.")]);
        assert_eq!(v["ok"], false);
        assert_eq!(v["wallets"].as_array().unwrap().len(), 3);
        assert_eq!(v["processes"][0]["name"], "gateway");
        for k in ["plan", "last_hour", "last_24h", "projected_month_credits", "series", "by_process"] {
            assert!(v["rpc"].get(k).is_some(), "rpc.{k}");
        }
        assert!(v["markets"]["overdue"].as_array().unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_price_market_missing_readings_after_close_is_an_issue_at_once() {
        use anchor_lang::{AccountSerialize, AnchorDeserialize, Space};
        use predicant_sdk::{pda, Cmp, Market, PriceAnchor, PriceReadings, PriceTest};
        let st = state().await;
        let close = 1_800_000_000;
        let zeros = vec![0u8; Market::INIT_SPACE + 64];
        let mut m = Market::deserialize(&mut &zeros[..]).unwrap();
        let sol = predicant_sdk::feeds::by_symbol("SOL/USD").unwrap();
        m.rule = Rule::PythPrice {
            feed_id: sol.id(),
            expo: -8,
            mint: sol.mint(),
            test: PriceTest::Level { cmp: Cmp::Gte, level: 7_050_000_000 },
            max_conf_bps: 100,
            max_delay_secs: 120,
            witnesses: vec![],
            threshold: 1,
        };
        m.opened = true;
        m.status = status::OBSERVED;
        m.close_ts = close;
        let key = Pubkey::new_unique();
        // Reading 0 arrived; +30 s and +60 s didn't.
        let none = PriceAnchor { posted: false, canonical: false, price: 0, publish_time: 0, end_slot: 0, by: Pubkey::default() };
        let rd = PriceReadings { market: key, bump: 255, anchors: [PriceAnchor { posted: true, canonical: true, price: 7_100_000_000, publish_time: close, ..none }, none, none] };
        let mut data = vec![];
        rd.try_serialize(&mut data).unwrap();
        {
            let mut c = st.cache.write().await;
            c.markets.insert(key, m);
            c.program_accounts.insert(pda::price_readings(&key), predicant_sdk::rpc::AccountData { lamports: 1, owner: predicant_sdk::PROGRAM_ID, data });
            // Just past the reading window: not overdue yet, but already a problem.
            c.chain_ts = close + 130;
        }
        let Ok(Json(v)) = detail(State(st.clone())).await else { panic!("detail failed") };
        let texts: Vec<&str> = v["issues"].as_array().unwrap().iter().filter(|i| i["area"] == "markets").map(|i| i["text"].as_str().unwrap()).collect();
        assert_eq!(texts.len(), 1, "{texts:?}");
        // The deadline watchdog's wording: which readings, that the window closed, and how long they can still be posted.
        assert!(texts[0].contains("missing 2 of its 3 price readings"), "{}", texts[0]);
        assert!(texts[0].contains("readings window closed"), "{}", texts[0]);
        assert!(texts[0].contains("24.0 h"), "{}", texts[0]);
        let missing = &v["markets"]["missing_readings"][0];
        assert_eq!(missing["missing"], json!([1, 2]));
        assert_eq!(missing["invalid_from"], close + 120 + predicant::instructions::resolve::INVALID_GRACE_SECS);
        assert!(v["markets"]["overdue"].as_array().unwrap().is_empty());

        // A minute after close only reading 0 counts as late; with it posted, nothing.
        st.cache.write().await.chain_ts = close + 60;
        let Ok(Json(v)) = detail(State(st)).await else { panic!("detail failed") };
        assert!(v["markets"]["missing_readings"].as_array().unwrap().is_empty());
        assert!(!v["issues"].as_array().unwrap().iter().any(|i| i["area"] == "markets"));
    }

    #[test]
    fn a_source_is_failing_only_when_nothing_has_worked_for_a_while() {
        let now = 1_800_000_000;
        // ESPN refusing this server directly while the fallback answers: half "errors", all fine.
        let espn = json!({"requests_hour": 928, "errors_hour": 464, "fallback": 464, "last_ok_ts": now - 5, "last_error": "HTTP 403"});
        assert!(source_failing("site.api.espn.com", &espn, now).is_none());
        let down = json!({"requests_hour": 40, "errors_hour": 40, "last_ok_ts": now - 1_200, "last_error": "timed out"});
        let t = source_failing("api.weather.gov", &down, now).unwrap();
        assert!(t.contains("api.weather.gov") && t.contains("20 min") && t.contains("timed out"), "{t}");
        // Not asked lately, or never answered since start.
        assert!(source_failing("x.io", &json!({"requests_hour": 0, "last_ok_ts": now - 9_000}), now).is_none());
        assert!(source_failing("y.io", &json!({"requests_hour": 3, "last_ok_ts": null}), now).unwrap().contains("since the witness started"));
    }
}
