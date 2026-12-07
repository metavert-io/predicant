//! JSON views of markets and batches, as documented in docs/API.md.

use anchor_lang::prelude::Pubkey;
use serde_json::{json, Value};

use crate::render;
use crate::{batch_status, feeds, order_state, outcome_name, side, Batch, Cmp, Market, Order, Rule};

fn cmp_name(c: Cmp) -> &'static str {
    match c {
        Cmp::Gte => "gte",
        Cmp::Gt => "gt",
        Cmp::Lte => "lte",
        Cmp::Lt => "lt",
        Cmp::Eq => "eq",
        Cmp::Ne => "ne",
    }
}

pub fn rule_json(rule: &Rule) -> Value {
    match rule {
        Rule::PythPrice { feed_id, test, expo, mint, max_conf_bps, max_delay_secs, witnesses, threshold } => {
            let feed = feeds::by_id(feed_id);
            json!({
                "kind": "pyth_price",
                "feed_id": hex::encode(feed_id),
                "feed_symbol": feed.map(|f| f.symbol),
                "feed_account": feed.map(|f| f.account),
                "mint": mint.to_string(),
                "expo": expo,
                "test": price_test_json(test, *expo),
                "test_text": render::price_test_words(test, *expo),
                "max_conf_bps": max_conf_bps,
                "max_delay_secs": max_delay_secs,
                "witnesses": witnesses.iter().map(crate::witness::address_hex).collect::<Vec<_>>(),
                "threshold": threshold,
                "fault_tolerance": crate::fault_tolerance(witnesses.len(), *threshold),
                "volume_sources": (0..predicant::instructions::price::PRICE_SOURCES).map(|i| predicant::instructions::price::market_data_url(mint, i)).collect::<Vec<_>>(),
                "min_daily_volume_usd": predicant::instructions::price::MIN_DAILY_VOLUME_USD,
                "max_price_gap_bps": predicant::instructions::price::MAX_PRICE_GAP_BPS as i64,
            })
        }
        Rule::TokenSupply { mint, cmp, threshold } => {
            json!({"kind": "token_supply", "mint": mint.to_string(), "cmp": cmp_name(*cmp), "threshold": threshold})
        }
        Rule::TokenBalance { account, cmp, threshold } => {
            json!({"kind": "token_balance", "account": account.to_string(), "cmp": cmp_name(*cmp), "threshold": threshold})
        }
        Rule::Question { text, source, proposal_bond } => {
            json!({"kind": "question", "text": text, "source": source, "proposal_bond": proposal_bond, "retired": true})
        }
        Rule::WebProof { sources, sources_needed, witnesses, threshold, max_age_secs, grace_secs, mode, observe_after } => json!({
            "kind": "web_proof",
            // The first source, for clients that show one.
            "url": sources.first().map(|s| s.url.as_str()).unwrap_or(""),
            "host": sources.first().map(|s| render::host_of(&s.url)).unwrap_or_default(),
            "check": sources.first().map(|s| check_json(&s.check)).unwrap_or(Value::Null),
            "check_text": sources.first().map(|s| render::check_text(&s.check)).unwrap_or_default(),
            "sources": sources.iter().map(|s| json!({
                "url": s.url,
                "host": render::host_of(&s.url),
                "check": check_json(&s.check),
                "check_text": render::check_text(&s.check),
            })).collect::<Vec<_>>(),
            "sources_needed": sources_needed,
            "witnesses": witnesses.iter().map(crate::witness::address_hex).collect::<Vec<_>>(),
            "threshold": threshold,
            "max_age_secs": max_age_secs,
            "grace_secs": grace_secs,
            "mode": mode_name(*mode),
            "observe_after": observe_after,
            "fault_tolerance": crate::fault_tolerance(witnesses.len(), *threshold),
            "challenge_threshold": crate::challenge_threshold(witnesses.len(), *threshold),
        }),
    }
}

pub fn check_json(c: &crate::WebCheck) -> Value {
    match c {
        crate::WebCheck::TextContains { text, marker, visible, case_insensitive } => json!({
            "type": "text_contains", "text": text, "marker": marker, "visible": visible, "case_insensitive": case_insensitive,
        }),
        crate::WebCheck::Json { guard, select, test } => json!({
            "type": "json",
            "guard": guard.as_ref().map(|g| json!({"select": select_json(&g.select), "equals": g.value})),
            "select": select_json(select),
            "test": match test {
                crate::JsonTest::Equals { value } => json!({"type": "equals", "value": value}),
                crate::JsonTest::Number { cmp, value, decimals, allow_string } => json!({
                    "type": "number", "cmp": cmp_name(*cmp), "value": exact_i64(*value), "decimals": decimals,
                    "allow_string": allow_string,
                }),
                crate::JsonTest::Floor { cmp, value } => json!({"type": "floor", "cmp": cmp_name(*cmp), "value": exact_i64(*value)}),
            },
        }),
    }
}

/// An i64 as JSON: a number when JavaScript can hold it exactly (|v| ≤ 2^53 − 1), else a string.
pub fn exact_i64(v: i64) -> Value {
    const SAFE: i64 = (1 << 53) - 1;
    if (-SAFE..=SAFE).contains(&v) { json!(v) } else { json!(v.to_string()) }
}

pub fn select_json(sel: &crate::JsonSelect) -> Value {
    match sel {
        crate::JsonSelect::Pointer { pointer } => json!({"type": "pointer", "pointer": pointer}),
        crate::JsonSelect::Find { array, key, key_value, field } => {
            json!({"type": "find", "array": array, "key": key, "key_value": key_value, "field": field})
        }
    }
}

pub fn mode_name(m: crate::WebMode) -> &'static str {
    match m {
        crate::WebMode::FinalResult => "final_result",
        crate::WebMode::BeforeDeadline => "before_deadline",
    }
}

/// A price test as JSON: {type: level, cmp, level} | {type: move, bps} | {type: range, low, high}.
pub fn price_test_json(t: &crate::PriceTest, expo: i32) -> Value {
    match *t {
        crate::PriceTest::Level { cmp, level } => json!({"type": "level", "cmp": cmp_name(cmp), "level": level.to_string(), "level_display": render::fmt_scaled(level as i128, expo)}),
        crate::PriceTest::Move { bps } => json!({"type": "move", "bps": bps}),
        crate::PriceTest::Range { low, high } => json!({"type": "range", "low": low.to_string(), "high": high.to_string(),
            "low_display": render::fmt_scaled(low as i128, expo), "high_display": render::fmt_scaled(high as i128, expo)}),
    }
}

/// A price test from JSON (prices as decimal text in the feed's units, e.g. "80.5", or integers in its exponent as strings).
pub fn price_test_from_json(v: &Value, expo: i32) -> Result<crate::PriceTest, String> {
    let price = |k: &str| -> Result<i64, String> {
        let raw = v.get(k).ok_or(format!("missing {k}"))?;
        let s = raw.as_str().map(str::to_string).unwrap_or_else(|| raw.to_string());
        predicant::instructions::price::decimal_in_expo(&s, expo)
            .and_then(|x| i64::try_from(x).ok())
            .ok_or(format!("{k} must be a positive decimal price"))
    };
    match v.get("type").and_then(Value::as_str) {
        Some("level") => Ok(crate::PriceTest::Level { cmp: cmp_from_name(Some(v.get("cmp").and_then(Value::as_str).unwrap_or("gte")))?, level: price("level")? }),
        Some("move") => Ok(crate::PriceTest::Move { bps: crate::jsonarg::opt_named::<i32>(v, "bps", "test.bps")?.ok_or("move needs bps")? }),
        Some("range") => Ok(crate::PriceTest::Range { low: price("low")?, high: price("high")? }),
        _ => Err("test.type must be level, move or range".into()),
    }
}


/// The rule as a deterministic, symbolic listing: exactly what code checks.
pub fn rule_symbolic(rule: &Rule, close_ts: i64, created_ts: i64) -> String {
    let close = render::fmt_time(close_ts);
    match rule {
        Rule::PythPrice { feed_id, test, expo, mint, max_conf_bps, max_delay_secs, witnesses, threshold } => format!(
            "rule        pyth_price\nfeed        {}\nmint        {mint}\nopen        {k} of {n} witnesses: 24h volume >= ${min} and price within {gap:.2}% of\n            a verified Pyth reading (<= 60s old), recorded as the opening price\nreading     first PriceUpdateV2 with publish_time >= {close}\n            and publish_time <= close + {max_delay_secs}s, verified by the Pyth receiver\n            conf <= {:.2}% of price; earliest valid reading replaces later ones\nYES  iff    price {}\nINVALID     if no valid reading is posted by close + {max_delay_secs}s + {grace}s",
            crate::feeds::by_id(feed_id).map(|f| f.symbol.to_string()).unwrap_or_else(|| hex::encode(feed_id)),
            *max_conf_bps as f64 / 100.0,
            render::price_test_symbol(test, *expo),
            k = threshold,
            n = witnesses.len(),
            min = predicant::instructions::price::MIN_DAILY_VOLUME_USD,
            grace = predicant::instructions::resolve::INVALID_GRACE_SECS,
            gap = predicant::instructions::price::MAX_PRICE_GAP_BPS as f64 / 100.0,
        ),
        Rule::TokenSupply { mint, cmp, threshold } => format!(
            "rule        token_supply\nmint        {mint}\nreading     supply at the first observation at or after {close}\n            (observation must be alone in its transaction; closed mint reads 0)\nYES  iff    supply {} {threshold}",
            render::cmp_symbol(*cmp)
        ),
        Rule::TokenBalance { account, cmp, threshold } => format!(
            "rule        token_balance\naccount     {account}\nreading     amount at the first observation at or after {close}\n            (observation must be alone in its transaction; closed account reads 0)\nYES  iff    amount {} {threshold}",
            render::cmp_symbol(*cmp)
        ),
        Rule::Question { .. } => format!("rule        retired_question\nresult      INVALID after {close} (every token pays 0.5)"),
        Rule::WebProof { sources, sources_needed, witnesses, threshold, max_age_secs, grace_secs, mode, observe_after } => {
            let select_expr = |sel: &crate::JsonSelect| match sel {
                crate::JsonSelect::Pointer { pointer } => format!("json_pointer({pointer:?})"),
                crate::JsonSelect::Find { array, key, key_value, field } => format!(
                    "json_pointer(only(item in json_pointer({array:?}) where item{key} == {key_value}), {field:?})"
                ),
            };
            let lines_of = |check: &crate::WebCheck| -> (String, String) { match check {
                crate::WebCheck::TextContains { text, marker, visible, case_insensitive } => {
                    let f = if *case_insensitive { "lowercase" } else { "nfc" };
                    let body = if *visible { "visible_text(body)" } else { "body" };
                    (format!("{f}({body}) contains {marker:?}"), format!("{f}({body}) contains {text:?}"))
                }
                crate::WebCheck::Json { guard, select, test } => {
                    let pre = match guard {
                        Some(g) => format!("strict_json(body) and {} == {}", select_expr(&g.select), g.value),
                        None => "strict_json(body)".to_string(),
                    };
                    let line = match test {
                        crate::JsonTest::Equals { value } => format!("{} == {value}", select_expr(select)),
                        crate::JsonTest::Number { cmp, value, decimals, allow_string } => format!(
                            "fixed_point({}({}), {decimals}) {} {value}",
                            if *allow_string { "number_or_numeric_string" } else { "number" },
                            select_expr(select),
                            render::cmp_symbol(*cmp)
                        ),
                        crate::JsonTest::Floor { cmp, value } => {
                            format!("floor(number({})) {} {value}", select_expr(select), render::cmp_symbol(*cmp))
                        }
                    };
                    (pre, line)
                }
            } };
            let src_block = sources
                .iter()
                .enumerate()
                .map(|(i, src)| {
                    let (pre, check_line) = lines_of(&src.check);
                    format!(
                        "source {}    GET {}  (no cookies, no redirects)\n\
                         readable    http_status in 200..299 and {pre}\n\
                         check       {check_line}",
                        i + 1,
                        src.url
                    )
                })
                .collect::<Vec<_>>()
                .join("\n");
            let s_count = sources.len();
            let agree = if s_count == 1 {
                String::new()
            } else {
                format!(", on >= {sources_needed} of the {s_count} sources (each with its own readings)")
            };
            let n = witnesses.len();
            let f = crate::fault_tolerance(n, *threshold);
            let created = render::fmt_time(created_ts.max(*observe_after));
            let windows = match mode {
                crate::WebMode::FinalResult => format!(
                    "mode        final_result\n\
                     YES  iff    >= {threshold} witnesses sign check == true{agree}\n\
                     NO   iff    >= {threshold} witnesses sign check == false{agree}\n\
                     \x20           fetched >= {created}, posted by close + {grace_secs}s; first evidence stops trading"
                ),
                crate::WebMode::BeforeDeadline => format!(
                    "mode        before_deadline\n\
                     YES  iff    >= {threshold} witnesses sign check == true{agree}, fetched in [{created}, {close})\n\
                     NO   iff    >= {threshold} witnesses sign check == false{agree}, fetched >= {close},\n\
                     \x20           posted in [close + {max_age_secs}s, close + {grace_secs}s]"
                ),
            };
            // web::challenge_window: a final result from around the claim; a
            // before-deadline NO from before close; a before-deadline YES never.
            let c = crate::challenge_threshold(n, *threshold);
            let challenge = match mode {
                crate::WebMode::FinalResult => format!(
                    "challenge   >= {c} (f + 1) witnesses sign check == opposite on any listed source, fetched >= {created} and in\n\
                     \x20           [claim's first reading - 60s, max(its last reading, completion) + 60s],\n\
                     \x20           during the challenge window -> INVALID (nothing forfeited)"
                ),
                crate::WebMode::BeforeDeadline => format!(
                    "challenge   against YES: none (its readings show the check held at that moment)\n\
                     \x20           against NO:  >= {c} (f + 1) witnesses sign check == true on any listed source,\n\
                     \x20           fetched in [{created}, {close}), during the challenge window -> INVALID (nothing forfeited)"
                ),
            };
            format!(
                "rule        web_proof\n\
                 {src_block}\n\
                 \x20           (unreadable or failed fetches are never evidence either way)\n\
                 witnesses   n = {n}, tolerates f = {f} faulty (n >= 3f + 1):\n{}\n\
                 freshness   posted_at - fetched_at <= {max_age_secs}s\n\
                 {windows}\n\
                 {challenge}\n\
                 INVALID     no evidence by close + {grace_secs}s",
                witnesses.iter().map(|w| format!("              {}", crate::witness::address_hex(w))).collect::<Vec<_>>().join("\n"),
            )
        }
    }
}

pub fn observation_display(m: &Market) -> Option<String> {
    match &m.rule {
        Rule::PythPrice { expo, .. } => Some(render::fmt_scaled(m.obs_value, *expo)),
        _ => Some(m.obs_value.to_string()),
    }
}

/// What INVALID pays: `terms` "closing_average" (each YES token the market's
/// YES price averaged over time up to the end of trading, each NO token the
/// rest; see `predicant::invalid`) or "half" (markets opened before the
/// average, and retired question markets). `price_avg` is the average so far
/// (as of `price_avg_ts`); `yes_pays` and `no_pays` are fixed once the market
/// settles INVALID.
pub fn invalid_json(m: &Market) -> Value {
    let ppm = predicant::invalid::PPM as f64;
    let half = m.price_avg_ts == 0 || matches!(m.rule, Rule::Question { .. });
    let settled_invalid = m.status == predicant::state::status::SETTLED && m.outcome == predicant::state::outcome::INVALID;
    let yes_pays = if settled_invalid { Some(m.invalid_yes_ppm() as f64 / ppm) } else if half { Some(0.5) } else { None };
    json!({
        "terms": if half { "half" } else { "closing_average" },
        "price_avg": if m.price_avg_ts == 0 { Value::Null } else { json!(m.price_avg_ppm as f64 / ppm) },
        "price_avg_ts": if m.price_avg_ts == 0 { Value::Null } else { json!(m.price_avg_ts) },
        "yes_pays": yes_pays,
        "no_pays": yes_pays.map(|y| 1.0 - y),
        "text": render::invalid_text(m),
    })
}

/// A web-proof market's stake cap (`predicant::stake_cap`): the combined
/// stake of its cheapest quorum when it opened and the most collateral it may
/// hold, 20 times that in dollars. Null for other markets and web markets
/// opened before the cap.
pub fn stake_cap_json(m: &Market) -> Value {
    if m.stake_cap == 0 {
        return Value::Null;
    }
    json!({
        "multiple": predicant::stake_cap::STAKE_CAP_MULTIPLE,
        "quorum_stake_lamports": m.quorum_stake,
        "cap": m.stake_cap,
        "text": render::stake_cap_text(m),
    })
}

pub fn market_view(key: &Pubkey, m: &Market, vault_balance: Option<u64>, open_batch: Option<&Batch>, slot: u64) -> Value {
    let ctx = crate::warnings::Context { vault_balance, ..Default::default() };
    market_view_with(key, m, vault_balance, open_batch, slot, &ctx)
}

/// `market_view` with warnings computed from outside facts (witness records, the SOL price).
pub fn market_view_with(
    key: &Pubkey,
    m: &Market,
    vault_balance: Option<u64>,
    open_batch: Option<&Batch>,
    slot: u64,
    ctx: &crate::warnings::Context,
) -> Value {
    let is_question = matches!(m.rule, Rule::Question { .. });
    let warnings = crate::warnings::market_warnings(m, ctx);
    json!({
        "address": key.to_string(),
        "event_id": hex::encode(m.event_id),
        "creator": m.creator.to_string(),
        "title": render::market_title(m),
        "rule_kind": render::rule_kind(&m.rule),
        "rule": rule_json(&m.rule),
        "rule_text": render::market_rule_text(m),
        "rule_symbolic": rule_symbolic(&m.rule, m.close_ts, m.created_ts),
        "close_ts": m.close_ts,
        "trading_end": m.trading_end(),
        // The creator's own end of trading before close (null = at close).
        "trading_end_ts": if m.trading_end_ts > 0 { json!(m.trading_end_ts) } else { Value::Null },
        "schedule_text": render::schedule_text(m),
        "created_ts": m.created_ts,
        // "never_opened" once a market that never opened can no longer open (see `market_status`).
        "status": crate::market_status(m, crate::health::unix_now()),
        "outcome": outcome_name(m.outcome),
        "price_yes": crate::price_yes(m),
        "invalid": invalid_json(m),
        "b": m.b,
        "subsidy": m.subsidy,
        "initial_price_bps": m.initial_price_bps,
        "fee_bps": m.fee_bps,
        "batch_slots": m.batch_slots,
        "challenge_slots": m.challenge_slots,
        "keeper_bounty": m.keeper_bounty,
        "witness_fee": m.witness_fee,
        "witness_budget": m.witness_budget,
        "clear_reward": m.clear_reward,
        "clear_budget": m.clear_budget,
        "order_fee": m.order_fee,
        "obs_first_fetched": m.obs_first_fetched,
        "volume": m.volume,
        "trades": m.trades,
        "collateral_mint": m.collateral_mint.to_string(),
        "collateral_decimals": m.collateral_decimals,
        "collateral_program": m.collateral_program.to_string(),
        // Whether the collateral's issuer can freeze accounts (null = not read).
        "collateral_freezable": ctx.collateral_freeze_authority,
        "q_yes": m.q_yes.to_string(),
        "q_no": m.q_no.to_string(),
        "max_vault": if m.max_vault == u64::MAX { Value::Null } else { json!(m.max_vault) },
        "stake_cap": stake_cap_json(m),
        "opened": m.opened,
        "yes_mint": m.yes_mint.to_string(),
        "no_mint": m.no_mint.to_string(),
        "vault_balance": vault_balance,
        "open_batch": open_batch.map(|b| json!({"id": b.id, "close_slot": b.close_slot, "orders": b.orders.len()})),
        "next_batch_id": m.next_batch_id,
        "next_to_clear": m.next_to_clear,
        "observation": if m.has_observation { json!({
            "value": m.obs_value.to_string(),
            "value_display": observation_display(m),
            "publish_time": m.obs_publish_time,
            "by": m.obs_by.to_string(),
            "challenge_end_slot": m.challenge_end_slot,
        }) } else { Value::Null },
        "retired": is_question,
        // Filled in by callers that read the market's MarketTags account (`set_tags`).
        "tags": [],
        "warnings": crate::warnings::warnings_json(&warnings),
        "warnings_basis": ctx.basis(),
        "slot": slot,
    })
}

/// Put a market's tags into its view (`market_view`).
pub fn set_tags(view: &mut Value, tags: &[String]) {
    if let Some(o) = view.as_object_mut() {
        o.insert("tags".into(), json!(tags));
    }
}

fn order_state_name(s: u8) -> &'static str {
    match s {
        order_state::PENDING => "pending",
        order_state::FILLED => "filled",
        order_state::EXCLUDED => "excluded",
        order_state::CLAIMED => "claimed",
        _ => "unknown",
    }
}

pub fn batch_view(key: &Pubkey, b: &Batch) -> Value {
    let price = |e12: u64| if e12 == 0 { Value::Null } else { json!(e12 as f64 / 1e12) };
    json!({
        "address": key.to_string(),
        "market": b.market.to_string(),
        "id": b.id,
        "status": if b.status == batch_status::OPEN { "open" } else { "cleared" },
        "open_slot": b.open_slot,
        "close_slot": b.close_slot,
        "cleared_slot": b.cleared_slot,
        "price_yes": price(b.price_yes_e12),
        "price_no": price(b.price_no_e12),
        "orders": b.orders.iter().enumerate().map(|(i, o)| order_view(i, o)).collect::<Vec<_>>(),
    })
}

/// One order in a batch, as `batch_view` lists it (also used for a wallet's own orders).
pub fn order_view(index: usize, o: &Order) -> Value {
    json!({
        "index": index,
        "owner": o.owner.to_string(),
        "side": if o.side == side::YES { "yes" } else { "no" },
        "action": if o.is_buy { "buy" } else { "sell" },
        "shares": o.shares,
        "limit": o.limit,
        "state": order_state_name(o.state),
        "amount": o.amount,
        "fee": o.fee,
    })
}

/// A web check in the JSON shape `view::check_json` produces.
pub fn check_from_json(c: &Value) -> Result<crate::WebCheck, String> {
    let st = |v: &Value, k: &str| v.get(k).and_then(|x| x.as_str()).map(String::from);
    let req = |v: &Value, k: &str, what: &str| st(v, k).ok_or_else(|| bad(format!("check: {what}.{k} is required")));
    let flag = |v: &Value, k: &str, d: bool| -> Result<bool, String> { Ok(crate::jsonarg::opt_bool(v, k, &format!("check.{k}"))?.unwrap_or(d)) };
    // JSON literals may be given as JSON values ("Final", 3, true) or as their text.
    let literal = |v: &Value, k: &str, what: &str| -> Result<String, String> {
        match v.get(k) {
            Some(Value::String(s)) => Ok(s.clone()),
            Some(Value::Null) | None => Err(bad(format!("check: {what}.{k} is required"))),
            Some(other) => Ok(other.to_string()),
        }
    };
    Ok(match st(c, "type").as_deref() {
        Some("text_contains") => {
            let text = req(c, "text", "check")?;
            if text.trim().is_empty() || text.len() > 96 {
                return Err(bad("check.text must be 1 to 96 bytes"));
            }
            let marker = req(c, "marker", "check")?;
            if marker.trim().is_empty() || marker.len() > 64 {
                return Err(bad("check.marker (text that must be on the page for it to count) must be 1 to 64 bytes"));
            }
            crate::WebCheck::TextContains {
                text,
                marker,
                visible: flag(c, "visible", true)?,
                case_insensitive: flag(c, "case_insensitive", false)?,
            }
        }
        Some("json") => {
            let pointer_ok = |p: &str| p.is_empty() || p.starts_with('/');
            let select_of = |sel: &Value| -> Result<crate::JsonSelect, String> { Ok(match st(sel, "type").as_deref() {
                Some("pointer") => {
                    let pointer = st(sel, "pointer").unwrap_or_default();
                    if !pointer_ok(&pointer) || pointer.len() > 96 {
                        return Err(bad("check.select.pointer must be empty or start with /"));
                    }
                    crate::JsonSelect::Pointer { pointer }
                }
                Some("find") => {
                    let array = st(sel, "array").unwrap_or_default();
                    let key = req(sel, "key", "select")?;
                    let key_value = literal(sel, "key_value", "select")?;
                    let field = st(sel, "field").unwrap_or_default();
                    if !pointer_ok(&array) || !pointer_ok(&field) || !key.starts_with('/') {
                        return Err(bad("check.select: array and field are empty or start with /, key starts with /"));
                    }
                    if array.len() > 96 || field.len() > 96 || key.len() > 64 || key_value.is_empty() || key_value.len() > 64 {
                        return Err(bad("check.select: a field is too long"));
                    }
                    crate::JsonSelect::Find { array, key, key_value, field }
                }
                _ => return Err(bad("check.select.type must be pointer or find")),
            }) };
            let select = select_of(c.get("select").ok_or_else(|| bad("check.select is required"))?)?;
            let guard = match c.get("guard") {
                None | Some(Value::Null) => None,
                Some(g) => {
                    let value = literal(g, "equals", "guard")?;
                    if value.is_empty() || value.len() > 64 {
                        return Err(bad("check.guard.equals must be 1 to 64 bytes"));
                    }
                    Some(crate::JsonGuard { select: select_of(g.get("select").ok_or_else(|| bad("check.guard.select is required"))?)?, value })
                }
            };
            let t = c.get("test").ok_or_else(|| bad("check.test is required"))?;
            let test = match st(t, "type").as_deref() {
                Some("equals") => {
                    let value = literal(t, "value", "test")?;
                    if value.is_empty() || value.len() > 96 {
                        return Err(bad("check.test.value must be 1 to 96 bytes"));
                    }
                    crate::JsonTest::Equals { value }
                }
                Some("number") => {
                    let decimals: u64 = crate::jsonarg::opt_named(t, "decimals", "check.test.decimals")?.unwrap_or(0);
                    if decimals > 18 {
                        return Err(bad("check.test.decimals must be at most 18"));
                    }
                    crate::JsonTest::Number {
                        cmp: cmp_from_name(t.get("cmp").and_then(|v| v.as_str()))?,
                        value: t.get("value").and_then(|v| v.as_i64().or_else(|| v.as_str().and_then(|x| x.parse().ok()))).ok_or_else(|| bad("check.test.value must be an integer (fixed point with decimals), as a number or a string"))?,
                        decimals: decimals as u8,
                        allow_string: flag(t, "allow_string", false)?,
                    }
                }
                Some("floor") => crate::JsonTest::Floor {
                    cmp: cmp_from_name(t.get("cmp").and_then(|v| v.as_str()))?,
                    value: t.get("value").and_then(|v| v.as_i64().or_else(|| v.as_str().and_then(|x| x.parse().ok()))).ok_or_else(|| bad("check.test.value must be an integer"))?,
                },
                _ => return Err(bad("check.test.type must be equals, number or floor")),
            };
            crate::WebCheck::Json { guard, select, test }
        }
        _ => return Err(bad("check.type must be text_contains or json")),
    })
}


fn bad(msg: impl Into<String>) -> String {
    msg.into()
}

/// "gte" | "gt" | "lte" | "lt" | "eq" | "ne" (default gte).
pub fn cmp_from_name(s: Option<&str>) -> Result<crate::Cmp, String> {
    Ok(match s.unwrap_or("gte") {
        "gte" => crate::Cmp::Gte,
        "gt" => crate::Cmp::Gt,
        "lte" => crate::Cmp::Lte,
        "lt" => crate::Cmp::Lt,
        "eq" => crate::Cmp::Eq,
        "ne" => crate::Cmp::Ne,
        other => return Err(format!("unknown cmp {other}")),
    })
}

/// A price market's three readings (close, +30 s, +60 s) as JSON, with the
/// median once all three are in.
pub fn price_readings_view(m: &Market, rd: &crate::PriceReadings) -> Value {
    let expo = match &m.rule {
        Rule::PythPrice { expo, .. } => *expo,
        _ => 0,
    };
    let rows: Vec<Value> = rd
        .anchors
        .iter()
        .enumerate()
        .map(|(i, a)| {
            json!({
                "at": crate::readings::reading_time(m, i),
                "posted": a.posted,
                "canonical": a.canonical,
                "price": a.price.to_string(),
                "price_display": if a.posted { Some(render::fmt_scaled(a.price as i128, expo)) } else { None },
                "publish_time": a.publish_time,
                "end_slot": a.end_slot,
                "by": if a.posted { Some(a.by.to_string()) } else { None },
            })
        })
        .collect();
    let median = if rd.all_posted() { Some(rd.median_index()) } else { None };
    json!({ "readings": rows, "median_index": median })
}
