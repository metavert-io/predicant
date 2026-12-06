//! The deadline watchdog: markets, batches and orders whose next step is late,
//! from the indexer's memory alone (no RPC calls). Each finding is an issue on
//! the Health page with a severity, the market and a plain sentence, and opens
//! and closes in the event log (monitor.rs).
//!
//! - Price markets past close + 60 s (per reading time) still missing readings:
//!   a warning while the readings window is open, critical once it's closed
//!   (readings published in the window may still be posted during the grace
//!   period), and once the grace period is over anyone can settle INVALID.
//! - Web-proof markets past close (or their `observe_after`) + 10 min with no
//!   witness evidence: critical in the last quarter of the evidence window and
//!   after it.
//! - Batches past their close slot + 150 slots (about a minute) not cleared;
//!   critical after about ten minutes.
//! - Orders cleared but not delivered after about ten minutes.
//! - Markets closed and unsettled: a warning after ten minutes (unless they're
//!   in a challenge window), critical past their grace period.
//!
//! Markets the live end-to-end tests create (their creator is one of the
//! tests' wallets, `PREDICANT_TEST_KEYS_FILE`) are test markets: their findings
//! are the same, at level "info" and marked as a test market. A short test
//! price market can miss its readings when devnet's Pyth feed pushes nothing in
//! its window, and settle INVALID: expected, nothing for anyone to do.

use anchor_lang::prelude::Pubkey;
use predicant::instructions::resolve::INVALID_GRACE_SECS;
use predicant_sdk::{batch_status, order_state, pda, readings, status, Market, Rule, PRICE_READINGS};
use serde::Serialize;
use serde_json::{json, Value};

use std::str::FromStr;

use crate::state::Cache;
use crate::stats::KnownKeys;

/// A reading is late this long after its reading time.
pub const READING_LATE_SECS: i64 = 60;
/// Evidence for a web market is late this long after close.
pub const EVIDENCE_LATE_SECS: i64 = 600;
/// A batch is late this many slots after it closed (about a minute)...
pub const BATCH_LATE_SLOTS: u64 = 150;
/// ...and critical after this many (about ten minutes).
pub const BATCH_CRITICAL_SLOTS: u64 = 1_500;
/// A cleared order is late for delivery this many slots after the clear (about ten minutes).
pub const DELIVERY_LATE_SLOTS: u64 = 1_500;
/// An unsettled market is late this long after close.
pub const UNSETTLED_LATE_SECS: i64 = 600;
/// Markets without a formal grace period (token rules, retired questions, price
/// markets whose readings are all in): late enough to be critical.
pub const SOFT_GRACE_SECS: i64 = 3_600;
/// Seconds a slot takes, for turning slot gaps into time (on the slow side).
const SLOT_SECS: f64 = 0.4;

/// One late thing.
#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct Finding {
    /// price_readings_missing, price_invalid_possible, web_evidence_missing,
    /// web_invalid_possible, batch_overdue, orders_undelivered,
    /// market_unsettled, market_past_grace.
    pub kind: &'static str,
    /// "critical" or "warning"; "info" for a test market's.
    pub level: &'static str,
    pub market: String,
    pub title: String,
    pub text: String,
    /// The numbers behind it.
    pub detail: Value,
}

/// A market's title as the API shows it.
pub fn title(c: &Cache, _k: &Pubkey, m: &Market) -> String {
    c.title(m)
}

pub fn ago(secs: i64) -> String {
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

fn slots_secs(slots: u64) -> i64 {
    (slots as f64 * SLOT_SECS) as i64
}

fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// Everything late now. `now` is the wall clock (used until the chain's clock
/// is known); markets created by `test_keys`, and markets the operator marked
/// as test markets (testmarkets.rs), are test markets.
pub fn check(c: &Cache, now: i64, test_keys: &KnownKeys) -> Vec<Finding> {
    let mut out = late(c, now);
    for f in &mut out {
        let test = Pubkey::from_str(&f.market).ok().is_some_and(|k| c.is_test(&k) || c.markets.get(&k).is_some_and(|m| test_keys.has(&m.creator)));
        if test {
            f.level = "info";
            f.text = format!("Test market (live end-to-end tests): {}", f.text);
            if let Some(d) = f.detail.as_object_mut() {
                d.insert("test_market".into(), json!(true));
            }
        }
    }
    out
}

fn late(c: &Cache, now: i64) -> Vec<Finding> {
    let chain_now = c.chain_now(now);
    let slot = c.slot_now();
    let mut out = vec![];
    let mut keys: Vec<&Pubkey> = c.markets.keys().collect();
    keys.sort();
    for k in keys {
        let m = &c.markets[k];
        if !m.opened {
            continue;
        }
        let mut name: Option<String> = None;
        let mut title_of = || name.get_or_insert_with(|| title(c, k, m)).clone();
        let mut covered = false;
        let settled = m.status == status::SETTLED;
        let late = chain_now - m.close_ts;

        // ---- Price readings
        if let (Rule::PythPrice { max_delay_secs, .. }, false) = (&m.rule, settled) {
            let rd = c.program_accounts.get(&pda::price_readings(k)).and_then(|a| predicant_sdk::decode_price_readings(&a.data));
            let missing: Vec<usize> = (0..PRICE_READINGS)
                .filter(|i| chain_now > readings::reading_time(m, *i) + READING_LATE_SECS && !rd.as_ref().is_some_and(|r| r.anchors[*i].posted))
                .collect();
            if !missing.is_empty() {
                covered = true;
                let window_end = m.close_ts + *max_delay_secs as i64;
                let invalid_at = window_end + INVALID_GRACE_SECS;
                let n = missing.len();
                let t = title_of();
                let (kind, level, text) = if chain_now >= invalid_at {
                    ("price_invalid_possible", "critical", format!("\u{201c}{t}\u{201d} closed {} ago without its readings; anyone can now settle it INVALID.", ago(late)))
                } else if chain_now > window_end {
                    (
                        "price_readings_missing",
                        "critical",
                        format!(
                            "\u{201c}{t}\u{201d} is missing {n} of its {PRICE_READINGS} price readings and its readings window closed {} ago; readings published in time can still be posted for {}, then anyone can settle it INVALID.",
                            ago(chain_now - window_end),
                            ago(invalid_at - chain_now)
                        ),
                    )
                } else {
                    (
                        "price_readings_missing",
                        "warning",
                        format!("\u{201c}{t}\u{201d} closed {} ago and is still missing {n} of its {PRICE_READINGS} price readings (the readings window closes in {}).", ago(late), ago(window_end - chain_now)),
                    )
                };
                out.push(Finding {
                    kind,
                    level,
                    market: k.to_string(),
                    title: t,
                    text,
                    detail: json!({"missing": missing, "close_ts": m.close_ts, "window_end_ts": window_end, "invalid_from_ts": invalid_at}),
                });
            }
        }

        // ---- Web-proof evidence
        if let (Rule::WebProof { grace_secs, observe_after, .. }, false) = (&m.rule, settled) {
            let due = m.close_ts.max(*observe_after) + EVIDENCE_LATE_SECS;
            let has_evidence = c.web_records.iter().any(|(mk, r)| mk == k && !r.evidence.is_empty());
            if chain_now > due && !has_evidence {
                covered = true;
                let grace = *grace_secs as i64;
                let grace_end = m.close_ts + grace;
                let t = title_of();
                let (kind, level, text) = if chain_now > grace_end {
                    ("web_invalid_possible", "critical", format!("\u{201c}{t}\u{201d}'s evidence window closed {} ago with no witness evidence; anyone can now settle it INVALID.", ago(chain_now - grace_end)))
                } else {
                    let level = if (grace_end - chain_now) * 4 < grace { "critical" } else { "warning" };
                    (
                        "web_evidence_missing",
                        level,
                        format!("\u{201c}{t}\u{201d} closed {} ago with no witness evidence; the evidence window closes in {}, then it settles INVALID.", ago(late), ago(grace_end - chain_now)),
                    )
                };
                out.push(Finding { kind, level, market: k.to_string(), title: t, text, detail: json!({"close_ts": m.close_ts, "evidence_due_ts": due, "grace_end_ts": grace_end}) });
            }
        }

        // ---- Batches and deliveries
        let batches = c.batches.get(k).map(Vec::as_slice).unwrap_or(&[]);
        let overdue: Vec<(u64, u64)> = batches
            .iter()
            // A before-deadline batch can't clear until 30 s after its last order:
            // it's late only once that wait is over too.
            .filter(|(_, b)| {
                b.status == batch_status::OPEN
                    && slot > b.close_slot + BATCH_LATE_SLOTS
                    && chain_now >= predicant_sdk::client::clear_not_before(m, b, slot) + slots_secs(BATCH_LATE_SLOTS)
            })
            .map(|(_, b)| (b.id, slot - b.close_slot))
            .collect();
        if let Some(&(id, lag)) = overdue.iter().max_by_key(|(_, lag)| *lag) {
            let t = title_of();
            let n = overdue.len();
            out.push(Finding {
                kind: "batch_overdue",
                level: if lag > BATCH_CRITICAL_SLOTS { "critical" } else { "warning" },
                market: k.to_string(),
                title: t.clone(),
                text: format!("\u{201c}{t}\u{201d} has {} closed about {} ago and not cleared (oldest: batch {id}).", plural(n, "batch", "batches"), ago(slots_secs(lag))),
                detail: json!({"batches": overdue.iter().map(|(id, _)| id).collect::<Vec<_>>(), "oldest_batch": id, "late_slots": lag}),
            });
        }
        let mut undelivered = 0usize;
        let mut oldest: Option<(u64, u64)> = None;
        for (_, b) in batches.iter().filter(|(_, b)| b.status == batch_status::CLEARED && slot > b.cleared_slot + DELIVERY_LATE_SLOTS) {
            let n = b.orders.iter().filter(|o| o.state == order_state::FILLED || o.state == order_state::EXCLUDED).count();
            if n > 0 {
                undelivered += n;
                let lag = slot - b.cleared_slot;
                if oldest.is_none_or(|(_, l)| lag > l) {
                    oldest = Some((b.id, lag));
                }
            }
        }
        if let Some((id, lag)) = oldest {
            let t = title_of();
            out.push(Finding {
                kind: "orders_undelivered",
                level: "warning",
                market: k.to_string(),
                title: t.clone(),
                text: format!("\u{201c}{t}\u{201d} has {} cleared about {} ago and not delivered (oldest: batch {id}).", plural(undelivered, "order", "orders"), ago(slots_secs(lag))),
                detail: json!({"orders": undelivered, "oldest_batch": id, "late_slots": lag}),
            });
        }

        // ---- Settlement
        if settled || covered || late < UNSETTLED_LATE_SECS {
            continue;
        }
        // In a challenge window, or a web market whose evidence isn't due yet: waiting, as it should.
        if m.status == status::OBSERVED && m.challenge_end_slot > slot {
            continue;
        }
        if let Rule::WebProof { observe_after, .. } = &m.rule {
            if chain_now <= m.close_ts.max(*observe_after) + EVIDENCE_LATE_SECS {
                continue;
            }
        }
        let grace_end = match &m.rule {
            Rule::WebProof { grace_secs, .. } => m.close_ts + *grace_secs as i64 + UNSETTLED_LATE_SECS,
            _ => m.close_ts + SOFT_GRACE_SECS,
        };
        let t = title_of();
        let (kind, level, text) = if chain_now > grace_end {
            ("market_past_grace", "critical", format!("\u{201c}{t}\u{201d} closed {} ago, is past its grace period and still hasn't settled.", ago(late)))
        } else {
            ("market_unsettled", "warning", format!("\u{201c}{t}\u{201d} closed {} ago and hasn't settled.", ago(late)))
        };
        out.push(Finding { kind, level, market: k.to_string(), title: t, text, detail: json!({"close_ts": m.close_ts, "late_secs": late, "grace_end_ts": grace_end}) });
    }
    out
}

/// The `deadlines` section of `/v1/health/detail`: the findings by rule.
pub fn section(findings: &[Finding], checked_ts: i64) -> Value {
    let pick = |kinds: &[&str]| findings.iter().filter(|f| kinds.contains(&f.kind)).collect::<Vec<_>>();
    json!({
        "checked_ts": checked_ts,
        "price_readings": pick(&["price_readings_missing", "price_invalid_possible"]),
        "web_evidence": pick(&["web_evidence_missing", "web_invalid_possible"]),
        "batches_overdue": pick(&["batch_overdue"]),
        "undelivered": pick(&["orders_undelivered"]),
        "unsettled": pick(&["market_unsettled", "market_past_grace"]),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use predicant_sdk::{Batch, Order, PriceAnchor, PriceReadings};

    const NOW: i64 = 1_800_000_000;

    fn price_market(close: i64) -> Market {
        let mut m = crate::test_support::zeroed_market();
        m.opened = true;
        m.close_ts = close;
        m.rule = Rule::PythPrice {
            feed_id: [0; 32],
            expo: -8,
            mint: Pubkey::default(),
            test: predicant_sdk::PriceTest::Level { cmp: predicant_sdk::Cmp::Gte, level: 0 },
            max_conf_bps: 100,
            max_delay_secs: 300,
            witnesses: vec![],
            threshold: 1,
        };
        m
    }

    fn cache_with(k: Pubkey, m: Market) -> Cache {
        let mut c = Cache { chain_ts: NOW, slot: 10_000, ..Default::default() };
        c.markets.insert(k, m);
        c
    }

    fn readings(posted: [bool; 3]) -> predicant_sdk::rpc::AccountData {
        use anchor_lang::{AccountSerialize, Discriminator};
        let a = |p: bool| PriceAnchor { posted: p, canonical: p, price: 1, publish_time: 1, end_slot: 0, by: Pubkey::default() };
        let r = PriceReadings { market: Pubkey::default(), bump: 0, anchors: [a(posted[0]), a(posted[1]), a(posted[2])] };
        let mut data = vec![];
        r.try_serialize(&mut data).unwrap();
        assert_eq!(&data[..8], PriceReadings::DISCRIMINATOR);
        predicant_sdk::rpc::AccountData { lamports: 1, owner: predicant_sdk::PROGRAM_ID, data }
    }

    fn kinds(f: &[Finding]) -> Vec<(&str, &str)> {
        f.iter().map(|f| (f.kind, f.level)).collect()
    }

    #[test]
    fn a_live_test_markets_late_deadlines_are_notes() {
        let tester = Pubkey::new_unique();
        let tests = KnownKeys::of(&[&tester.to_string()]);
        let (test, real) = (Pubkey::new_unique(), Pubkey::new_unique());
        // Both missing all three readings with the window closed (critical for a real market).
        let mut tm = price_market(NOW - 400);
        tm.creator = tester;
        let mut c = cache_with(test, tm);
        c.markets.insert(real, price_market(NOW - 400));
        let f = check(&c, NOW, &tests);
        let by = |k: &Pubkey| f.iter().find(|f| f.market == k.to_string()).unwrap();
        assert_eq!((by(&real).kind, by(&real).level), ("price_readings_missing", "critical"));
        assert!(by(&real).detail.get("test_market").is_none());
        assert_eq!((by(&test).kind, by(&test).level), ("price_readings_missing", "info"));
        assert!(by(&test).text.starts_with("Test market (live end-to-end tests): "), "{}", by(&test).text);
        assert_eq!(by(&test).detail["test_market"], true);
        // Without the list, a test market is like any other.
        assert!(check(&c, NOW, &KnownKeys::default()).iter().all(|f| f.level == "critical"));
        // Every rule is downgraded, not just readings: past the grace period too.
        c.markets.get_mut(&test).unwrap().close_ts = NOW - 400 - INVALID_GRACE_SECS;
        assert_eq!(kinds(&check(&c, NOW, &tests).into_iter().filter(|f| f.market == test.to_string()).collect::<Vec<_>>()), vec![("price_invalid_possible", "info")]);
    }

    #[test]
    fn price_readings_are_late_a_minute_after_each_reading_time() {
        let k = Pubkey::new_unique();
        // Closed 70 s ago: only the first reading (at close) is late.
        let mut c = cache_with(k, price_market(NOW - 70));
        let f = check(&c, NOW, &KnownKeys::default());
        assert_eq!(kinds(&f), vec![("price_readings_missing", "warning")]);
        assert_eq!(f[0].detail["missing"], json!([0]));
        assert!(f[0].text.contains("missing 1 of its 3 price readings"), "{}", f[0].text);
        // The first posted: nothing late yet.
        c.program_accounts.insert(pda::price_readings(&k), readings([true, false, false]));
        assert!(check(&c, NOW, &KnownKeys::default()).is_empty());
        // Past the readings window (300 s): critical.
        c.markets.get_mut(&k).unwrap().close_ts = NOW - 400;
        let f = check(&c, NOW, &KnownKeys::default());
        assert_eq!(kinds(&f), vec![("price_readings_missing", "critical")]);
        assert_eq!(f[0].detail["missing"], json!([1, 2]));
        // Past the grace period too: anyone can settle INVALID.
        c.markets.get_mut(&k).unwrap().close_ts = NOW - 400 - INVALID_GRACE_SECS;
        let f = check(&c, NOW, &KnownKeys::default());
        assert_eq!(kinds(&f), vec![("price_invalid_possible", "critical")]);
        assert!(f[0].text.ends_with("anyone can now settle it INVALID."));
        // All three in, but an hour on and still not settled: past its (soft) grace.
        c.program_accounts.insert(pda::price_readings(&k), readings([true, true, true]));
        c.markets.get_mut(&k).unwrap().close_ts = NOW - 2 * SOFT_GRACE_SECS;
        assert_eq!(kinds(&check(&c, NOW, &KnownKeys::default())), vec![("market_past_grace", "critical")]);
        // Settled: nothing.
        c.markets.get_mut(&k).unwrap().status = status::SETTLED;
        assert!(check(&c, NOW, &KnownKeys::default()).is_empty());
    }

    #[test]
    fn web_markets_without_evidence() {
        let k = Pubkey::new_unique();
        let mut m = crate::test_support::zeroed_market();
        m.opened = true;
        m.close_ts = NOW - 700;
        m.rule = Rule::WebProof {
            sources: vec![],
            sources_needed: 1,
            witnesses: vec![],
            threshold: 1,
            max_age_secs: 60,
            grace_secs: 3_600,
            mode: predicant_sdk::WebMode::FinalResult,
            observe_after: 0,
        };
        let mut c = cache_with(k, m);
        assert_eq!(kinds(&check(&c, NOW, &KnownKeys::default())), vec![("web_evidence_missing", "warning")]);
        // The last quarter of the window: critical.
        c.markets.get_mut(&k).unwrap().close_ts = NOW - 3_000;
        assert_eq!(kinds(&check(&c, NOW, &KnownKeys::default())), vec![("web_evidence_missing", "critical")]);
        c.markets.get_mut(&k).unwrap().close_ts = NOW - 4_000;
        assert_eq!(kinds(&check(&c, NOW, &KnownKeys::default())), vec![("web_invalid_possible", "critical")]);
        // Readings that can't count before observe_after: not late yet.
        if let Rule::WebProof { observe_after, .. } = &mut c.markets.get_mut(&k).unwrap().rule {
            *observe_after = NOW - 100;
        }
        c.markets.get_mut(&k).unwrap().close_ts = NOW - 700;
        assert!(check(&c, NOW, &KnownKeys::default()).is_empty());
    }

    fn batch(id: u64, status: u8, close_slot: u64, cleared_slot: u64, states: &[u8]) -> (Pubkey, Batch) {
        let orders = states
            .iter()
            .map(|s| Order { owner: Pubkey::default(), side: 1, is_buy: true, shares: 1, limit: 1, state: *s, amount: 0, fee: 0 })
            .collect();
        (
            Pubkey::new_unique(),
            Batch {
                market: Pubkey::default(),
                id,
                bump: 0,
                opened_by: Pubkey::default(),
                open_slot: 0,
                close_slot,
                status,
                cleared_slot,
                cleared_by: Pubkey::default(),
                price_yes_e12: 0,
                price_no_e12: 0,
                claimed: 0,
                orders,
                order_fees: 0,
                last_order_ts: 0,
            },
        )
    }

    #[test]
    fn batches_overdue_and_orders_undelivered() {
        let k = Pubkey::new_unique();
        let mut m = price_market(NOW + 3_600);
        m.status = status::TRADING;
        let mut c = cache_with(k, m);
        c.batches.insert(
            k,
            vec![
                batch(1, batch_status::CLEARED, 1_000, 2_000, &[order_state::CLAIMED, order_state::FILLED, order_state::EXCLUDED]),
                batch(2, batch_status::CLEARED, 9_000, 9_500, &[order_state::FILLED]), // cleared recently
                batch(3, batch_status::OPEN, 9_900, 0, &[order_state::PENDING]),       // closed 100 slots ago: on time
            ],
        );
        let f = check(&c, NOW, &KnownKeys::default());
        assert_eq!(kinds(&f), vec![("orders_undelivered", "warning")]);
        assert_eq!(f[0].detail["orders"], 2);
        assert!(f[0].text.contains("2 orders cleared about 53 min ago"), "{}", f[0].text);
        c.batches.get_mut(&k).unwrap().push(batch(4, batch_status::OPEN, 9_800, 0, &[order_state::PENDING]));
        let f = check(&c, NOW, &KnownKeys::default());
        assert_eq!(kinds(&f), vec![("batch_overdue", "warning"), ("orders_undelivered", "warning")]);
        assert_eq!(f[0].detail["oldest_batch"], 4);
        c.batches.get_mut(&k).unwrap().push(batch(5, batch_status::OPEN, 5_000, 0, &[order_state::PENDING]));
        let f = check(&c, NOW, &KnownKeys::default());
        assert_eq!(kinds(&f)[0], ("batch_overdue", "critical"));
        assert!(f[0].text.contains("2 batches closed about 33 min ago"), "{}", f[0].text);
    }

    #[test]
    fn unsettled_markets_wait_out_their_challenge_window() {
        let k = Pubkey::new_unique();
        let mut m = crate::test_support::zeroed_market();
        m.opened = true;
        m.close_ts = NOW - 900;
        m.rule = Rule::TokenSupply { mint: Pubkey::default(), cmp: predicant_sdk::Cmp::Gte, threshold: 1 };
        let mut c = cache_with(k, m);
        let f = check(&c, NOW, &KnownKeys::default());
        assert_eq!(kinds(&f), vec![("market_unsettled", "warning")]);
        assert!(f[0].text.ends_with("\u{201d} closed 15 min ago and hasn't settled."), "{}", f[0].text);
        {
            let m = c.markets.get_mut(&k).unwrap();
            m.status = status::OBSERVED;
            m.challenge_end_slot = 20_000;
        }
        assert!(check(&c, NOW, &KnownKeys::default()).is_empty());
        c.markets.get_mut(&k).unwrap().challenge_end_slot = 0;
        c.markets.get_mut(&k).unwrap().close_ts = NOW - 2 * SOFT_GRACE_SECS;
        assert_eq!(kinds(&check(&c, NOW, &KnownKeys::default())), vec![("market_past_grace", "critical")]);
        // Not opened: nothing to watch.
        c.markets.get_mut(&k).unwrap().opened = false;
        assert!(check(&c, NOW, &KnownKeys::default()).is_empty());
    }
}
