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
        out.push(("faucet".into(), f.pubkey(), SOL / 2));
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
    /// "critical" (something is failing now) or "warning".
    level: &'static str,
    area: &'static str,
    text: String,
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
    json!({"calls": calls, "credits": credits, "limited": limited})
}

pub async fn detail(State(st): State<Shared>) -> R {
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
    let (_, _, limited_10m) = health::totals(&merged, now - 600);
    // Project a month from each process's recent steady rate: its last hour of
    // whole minutes, leaving out its first five minutes (a gateway replays the
    // chain's history when it starts, which says nothing about the month).
    let (projected_month, measured_secs) = project_month(&all, now);
    let plan_credits: Option<u64> = std::env::var("PREDICANT_RPC_PLAN_CREDITS").ok().and_then(|v| v.parse().ok());
    let plan_name = std::env::var("PREDICANT_RPC_PLAN_NAME").ok().filter(|v| !v.is_empty());
    if limited_10m > 0 {
        issues.push(Issue {
            level: "critical",
            area: "rpc",
            text: format!(
                "The RPC provider refused {limited_10m} call{} in the last 10 minutes (a rate limit or a used-up plan). Keepers can't settle markets while this lasts.",
                if limited_10m == 1 { "" } else { "s" }
            ),
        });
    }
    let fallback_10m: u64 = merged
        .iter()
        .filter(|m| m.ts >= now - 600)
        .flat_map(|m| m.calls.iter())
        .filter(|(method, _)| method.starts_with(health::FALLBACK_PREFIX))
        .map(|(_, n)| n)
        .sum();
    if fallback_10m > 0 {
        issues.push(Issue {
            level: "warning",
            area: "rpc",
            text: format!(
                "The main RPC endpoint failed, so {fallback_10m} call{} in the last 10 minutes went to the fallback endpoint.",
                if fallback_10m == 1 { "" } else { "s" }
            ),
        });
    }
    if let Some(plan) = plan_credits.filter(|p| *p > 0) {
        let share = projected_month / plan as f64;
        if share > 1.0 {
            issues.push(Issue {
                level: "critical",
                area: "rpc",
                text: format!("At the current rate this deployment would use {:.0}% of the RPC plan's monthly credits.", share * 100.0),
            });
        } else if share > 0.7 {
            issues.push(Issue {
                level: "warning",
                area: "rpc",
                text: format!("At the current rate this deployment would use {:.0}% of the RPC plan's monthly credits.", share * 100.0),
            });
        }
    }

    // ---- Processes
    let processes: Vec<Value> = all
        .iter()
        .map(|r| {
            let reporting = r.name == "gateway" || now - r.updated_ts <= REPORT_STALE_SECS;
            json!({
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
    let limits: [(&str, &str, i64, &'static str); 4] = [
        ("gateway", "the index of the chain", 90, "critical"),
        ("keeper", "the keeper (clears batches, posts readings, settles)", 120, "critical"),
        ("market-maker", "the market maker", 600, "warning"),
        ("swarm", "the agent swarm", 1800, "warning"),
    ];
    for (name, what, max_secs, level) in limits {
        let Some(r) = all.iter().find(|r| r.name == name) else {
            if has_dir && name == "keeper" {
                issues.push(Issue { level: "warning", area: "processes", text: "The keeper isn't reporting its health.".into() });
            }
            continue;
        };
        if r.name != "gateway" && now - r.updated_ts > REPORT_STALE_SECS {
            issues.push(Issue { level, area: "processes", text: format!("{} stopped reporting {} ago.", capital(what), ago(now - r.updated_ts)) });
            continue;
        }
        let since_ok = now - r.last_ok_ts.unwrap_or(r.started_ts);
        if since_ok > max_secs && now - r.started_ts > max_secs {
            let why = r.last_error.as_deref().map(|e| format!(" Last error: {e}")).unwrap_or_default();
            issues.push(Issue {
                level,
                area: "processes",
                text: format!("{} hasn't finished a pass in {}.{why}", capital(what), ago(since_ok)),
            });
        }
    }

    // ---- Chain, markets and wallets
    let c = st.cache.read().await;
    let lag_slots = c.slot.saturating_sub(c.indexed_slot);
    if c.slot > 0 && lag_slots > 300 {
        issues.push(Issue {
            level: "warning",
            area: "chain",
            text: format!("Trade history is {lag_slots} slots (about {}) behind the chain.", ago((lag_slots as f64 * 0.4) as i64)),
        });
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
    for o in &overdue {
        let title = o["title"].as_str().unwrap_or_default();
        let late = ago(o["late_secs"].as_i64().unwrap_or(0));
        if o["invalid_possible"].as_bool() == Some(true) {
            issues.push(Issue {
                level: "critical",
                area: "markets",
                text: format!("\u{201c}{title}\u{201d} closed {late} ago without its readings; anyone can now settle it INVALID."),
            });
        } else {
            issues.push(Issue { level: "warning", area: "markets", text: format!("\u{201c}{title}\u{201d} closed {late} ago and hasn't settled.") });
        }
    }
    // Price markets still missing readings a minute after their time: the live
    // feed account has moved on (or soon will), so only the feed's history can
    // supply them, and the market settles INVALID if none arrives in the grace
    // period. Shown as soon as it happens, not when the market is overdue.
    let mut missing = vec![];
    for (k, m) in &c.markets {
        if !m.opened || m.status == status::SETTLED || !matches!(m.rule, Rule::PythPrice { .. }) || chain_now < m.close_ts {
            continue;
        }
        let rd = c.program_accounts.get(&predicant_sdk::pda::price_readings(k)).and_then(|a| predicant_sdk::decode_price_readings(&a.data));
        let late = predicant_sdk::readings::late_readings(m, rd.as_ref(), chain_now);
        if late.is_empty() {
            continue;
        }
        let invalid_from = predicant_sdk::readings::invalid_from(m).unwrap_or(0);
        let title = c.market_view(k, m, c.slot)["title"].as_str().unwrap_or_default().to_string();
        missing.push(json!({
            "address": k.to_string(),
            "title": title,
            "close_ts": m.close_ts,
            "missing": late,
            "invalid_from": invalid_from,
        }));
        // Once INVALID is possible the overdue issue above says so.
        if chain_now < invalid_from {
            let names: Vec<&str> = late.iter().map(|i| ["close", "+30 s", "+60 s"][*i as usize]).collect();
            issues.push(Issue {
                level: "warning",
                area: "markets",
                text: format!(
                    "\u{201c}{title}\u{201d} is missing {} of its 3 price readings ({}), {} after close. The keeper can still post them from the feed's history (Hermes) for {}; after that anyone can settle it INVALID.",
                    late.len(),
                    names.join(", "),
                    ago(chain_now - m.close_ts),
                    ago(invalid_from - chain_now)
                ),
            });
        }
    }
    missing.sort_by_key(|v| v["close_ts"].as_i64().unwrap_or(0));
    let wallets: Vec<Value> = c
        .wallets
        .iter()
        .map(|w| json!({"label": w.label, "address": w.address, "sol": w.lamports.map(|l| l as f64 / SOL as f64), "low_sol": w.low_lamports as f64 / SOL as f64}))
        .collect();
    for w in &c.wallets {
        if let Some(l) = w.lamports.filter(|l| *l < w.low_lamports) {
            issues.push(Issue {
                level: if l < w.low_lamports / 5 { "critical" } else { "warning" },
                area: "wallets",
                text: format!("The {} wallet has {:.3} SOL left.", w.label, l as f64 / SOL as f64),
            });
        }
    }
    let chain = json!({"slot": c.slot, "indexed_slot": c.indexed_slot, "lag_slots": lag_slots, "chain_ts": c.chain_ts});
    drop(c);

    issues.sort_by_key(|i| if i.level == "critical" { 0 } else { 1 });
    let series: Vec<Value> = series.into_iter().map(|(ts, credits)| json!({"ts": ts, "credits": credits})).collect();
    Ok(Json(json!({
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
        "markets": {"overdue": overdue, "missing_readings": missing},
        "wallets": wallets,
        "reports_configured": has_dir,
    })))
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

    async fn state() -> Shared {
        let rpc = crate::test_support::MockRpc::start(&[]).await;
        let cfg = crate::state::Config { cluster: "devnet".into(), collateral_mint: None, x402_pay_to: None, x402_price: 0, known: Default::default() };
        std::sync::Arc::new(crate::state::AppState::new(cfg, predicant_sdk::rpc::Rpc::new(&rpc.url), None, 16, None, None))
    }

    #[test]
    fn the_projection_leaves_out_the_startup_replay() {
        let now = 1_800_000_000 - 1_800_000_000 % 60 + 30;
        let start = now - 2 * 3600;
        let minute = |ts: i64, n: u64| Minute { ts, calls: [("getTransaction".to_string(), n)].into(), limited: 0 };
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
        assert!(texts[0].contains("missing 2 of its 3 price readings (+30 s, +60 s), 2 min after close"), "{}", texts[0]);
        assert!(texts[0].contains("for 24.0 h"), "{}", texts[0]);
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
}
