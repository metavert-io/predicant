//! GET /v1/history/{owner}: how a wallet has done, market by market and over
//! time, from the gateway's own records (the order book and the program's
//! events). No RPC calls.
//!
//! Money follows /v1/pnl: cost is collateral spent on filled buys (amount +
//! fee), placement fees and complete sets; received is collateral from filled
//! sells (amount − fee), sets turned back in and redemptions; value is the
//! shares held now at the current price, or at the payout once settled.
//! Shares held come from ledger.rs, so shares sent between wallets aren't seen.

use std::collections::{HashMap, HashSet};

use anchor_lang::prelude::Pubkey;
use axum::extract::{Path, State};
use axum::Json;
use predicant::state::{outcome, status};
use predicant_sdk::events::Event;
use predicant_sdk::{outcome_name, render, status_name, Market};
use serde_json::{json, Value};

use crate::api::{key, R};
use crate::state::{Cache, Shared};
use crate::trades::Status;

/// Most income items returned (newest first).
const MAX_INCOME_ITEMS: usize = 100;
/// Calibration buckets over the price paid: 0–20¢, 20–40¢, … 80–100¢.
const BUCKETS: usize = 5;
const DAY: i64 = 86_400;

/// What `yes` and `no` shares are worth: the payout once settled (INVALID at the
/// market's averaged closing price), else at the current price.
pub fn worth(m: &Market, yes: u64, no: u64) -> f64 {
    if m.status == status::SETTLED {
        match m.outcome {
            outcome::YES => yes as f64,
            outcome::NO => no as f64,
            _ => predicant::invalid::payout(yes, no, m.invalid_yes_ppm()) as f64,
        }
    } else {
        let p = predicant_sdk::price_yes(m);
        yes as f64 * p + no as f64 * (1.0 - p)
    }
}

#[derive(Default)]
struct Row {
    bought_yes: u128,
    cost_yes: u128,
    bought_no: u128,
    cost_no: u128,
    cost: u128,
    received: u128,
    fees: u128,
    orders: usize,
    first_ts: Option<i64>,
    last_ts: Option<i64>,
    /// (slot, item) so trades and events interleave in chain order.
    fills: Vec<(u64, Value)>,
}

impl Row {
    fn seen(&mut self, ts: Option<i64>) {
        if let Some(t) = ts {
            self.first_ts = Some(self.first_ts.map_or(t, |f| f.min(t)));
            self.last_ts = Some(self.last_ts.map_or(t, |l| l.max(t)));
        }
    }
}

#[derive(Default, Clone, Copy)]
struct Bucket {
    orders: usize,
    shares: u128,
    won_orders: usize,
    won_shares: u128,
    /// Σ price × shares, for the share-weighted average price.
    paid: f64,
}

#[derive(Default)]
struct Income {
    amount: u128,
    count: usize,
}

fn income_json(i: &Income) -> Value {
    json!({"amount": i.amount as u64, "count": i.count})
}

/// The whole history for `owner`, from a cache snapshot.
pub fn compute(c: &Cache, owner: &Pubkey) -> Value {
    let os = owner.to_string();
    let by_str: HashMap<String, Pubkey> = c.markets.keys().map(|k| (k.to_string(), *k)).collect();
    let mut rows: HashMap<Pubkey, Row> = HashMap::new();

    // Orders: fills, refunds and the ones still waiting.
    let mut buys: Vec<(Pubkey, bool, f64, u64)> = vec![];
    for t in c.trades.rows().iter().filter(|t| t.trader == os) {
        let Some(mk) = by_str.get(&t.market) else { continue };
        let m = &c.markets[mk];
        let r = rows.entry(*mk).or_default();
        r.seen(t.ts);
        r.orders += 1;
        r.cost += m.order_fee as u128;
        r.fees += m.order_fee as u128;
        let buy = t.action == "buy";
        let yes = t.side == "yes";
        let (amount, fee) = (t.amount.unwrap_or(0) as u128, t.fee.unwrap_or(0) as u128);
        let kind = match t.status {
            Status::Filled if buy => {
                r.cost += amount + fee;
                if yes {
                    r.bought_yes += t.shares as u128;
                    r.cost_yes += amount + fee;
                } else {
                    r.bought_no += t.shares as u128;
                    r.cost_no += amount + fee;
                }
                r.fees += fee;
                if let Some(p) = t.price {
                    buys.push((*mk, yes, p, t.shares));
                }
                "buy"
            }
            Status::Filled => {
                r.received += amount.saturating_sub(fee);
                r.fees += fee;
                "sell"
            }
            Status::Refunded => "refund",
            Status::Placed => "placed",
        };
        r.fills.push((
            t.slot,
            json!({"kind": kind, "action": t.action, "side": t.side, "shares": t.shares, "price": t.price, "amount": t.amount, "fee": t.fee,
                   "placement_fee": m.order_fee, "batch_id": t.batch_id, "ts": t.ts, "slot": t.slot, "signature": t.signature}),
        ));
    }

    // Events: sets, redemptions, settlements and income.
    let mut my_addresses: HashSet<[u8; 20]> = c.witnesses.iter().filter(|w| w.operator == *owner).map(|w| w.address).collect();
    let mut settled_ts: HashMap<Pubkey, Option<i64>> = HashMap::new();
    let mut fees_by_market: HashMap<Pubkey, u128> = HashMap::new();
    let (mut bounties, mut keeper, mut witness, mut slash) = (Income::default(), Income::default(), Income::default(), Income::default());
    let mut created: Vec<(Pubkey, u64)> = vec![];
    let mut items: Vec<Value> = vec![];
    let item = |kind: &str, market: Option<&Pubkey>, amount: u64, unit: &str, e: &crate::state::Indexed| {
        json!({"kind": kind, "market": market.map(|m| m.to_string()), "amount": amount, "unit": unit, "ts": e.ts, "slot": e.slot, "signature": e.signature})
    };
    for e in &c.events {
        match &e.event {
            Event::SetsMinted(x) if x.owner == *owner => {
                let r = rows.entry(x.market).or_default();
                r.seen(e.ts);
                if x.minted {
                    r.cost += x.amount as u128;
                } else {
                    r.received += x.amount as u128;
                }
                r.fills.push((e.slot, json!({"kind": if x.minted { "sets_in" } else { "sets_out" }, "shares": x.amount, "amount": x.amount, "ts": e.ts, "slot": e.slot, "signature": e.signature})));
            }
            Event::Redeemed(x) if x.owner == *owner => {
                let r = rows.entry(x.market).or_default();
                r.seen(e.ts);
                r.received += x.paid as u128;
                r.fills.push((e.slot, json!({"kind": "redeem", "yes": x.yes, "no": x.no, "amount": x.paid, "ts": e.ts, "slot": e.slot, "signature": e.signature})));
            }
            Event::Settled(x) => {
                settled_ts.insert(x.market, e.ts);
                if x.bounty_to == *owner && x.bounty > 0 {
                    bounties.amount += x.bounty as u128;
                    bounties.count += 1;
                    items.push(item("settle_bounty", Some(&x.market), x.bounty, "collateral", e));
                }
            }
            Event::BatchCleared(x) => {
                *fees_by_market.entry(x.market).or_default() += x.fees as u128;
                if x.keeper == *owner && x.keeper_reward > 0 {
                    keeper.amount += x.keeper_reward as u128;
                    keeper.count += 1;
                    items.push(item("keeper_reward", Some(&x.market), x.keeper_reward, "collateral", e));
                }
            }
            Event::WitnessRegistered(x) if x.operator == *owner => {
                my_addresses.insert(x.address);
            }
            Event::WitnessPaid(x) if my_addresses.contains(&x.address) && x.amount > 0 => {
                witness.amount += x.amount as u128;
                witness.count += 1;
                items.push(item("witness_pay", Some(&x.market), x.amount, "collateral", e));
            }
            Event::WitnessSlashed(x) if x.reporter == *owner && x.reward > 0 => {
                slash.amount += x.reward as u128;
                slash.count += 1;
                items.push(item("slash_reward", None, x.reward, "lamports", e));
            }
            Event::MarketCreated(x) if x.creator == *owner => created.push((x.market, x.subsidy)),
            _ => {}
        }
    }

    // Shares held now.
    let held = crate::ledger::holdings_of(c, Some(owner));

    let mut out_rows = vec![];
    let (mut value_all, mut cost_all, mut received_all, mut fees_all) = (0f64, 0u128, 0u128, 0u128);
    let (mut won, mut lost, mut even, mut settled_n) = (0usize, 0usize, 0usize, 0usize);
    let (mut realized, mut open_pnl) = (0f64, 0f64);
    let mut best: Option<(f64, Pubkey)> = None;
    let mut worst: Option<(f64, Pubkey)> = None;
    let mut by_day: HashMap<i64, f64> = HashMap::new();
    for (mk, r) in rows.iter_mut() {
        let Some(m) = c.markets.get(mk) else { continue };
        let h = held.get(&(os.clone(), mk.to_string())).copied().unwrap_or_default();
        let (yes, no) = (h.yes.max(0) as u64, h.no.max(0) as u64);
        let value = worth(m, yes, no);
        let pnl = value + r.received as f64 - r.cost as f64;
        let settled = m.status == status::SETTLED;
        let result = if !settled {
            "open"
        } else if pnl > 0.5 {
            "won"
        } else if pnl < -0.5 {
            "lost"
        } else {
            "even"
        };
        if settled {
            settled_n += 1;
            match result {
                "won" => won += 1,
                "lost" => lost += 1,
                _ => even += 1,
            }
            realized += pnl;
            if best.is_none_or(|(b, _)| pnl > b) {
                best = Some((pnl, *mk));
            }
            if worst.is_none_or(|(w, _)| pnl < w) {
                worst = Some((pnl, *mk));
            }
            let at = settled_ts.get(mk).copied().flatten().or(r.last_ts).unwrap_or(m.close_ts);
            *by_day.entry(at.div_euclid(DAY) * DAY).or_default() += pnl;
        } else {
            open_pnl += pnl;
        }
        value_all += value;
        cost_all += r.cost;
        received_all += r.received;
        fees_all += r.fees;
        let side = match (r.bought_yes > 0, r.bought_no > 0) {
            (true, true) => "both",
            (true, false) => "yes",
            (false, true) => "no",
            _ => "none",
        };
        let avg = |cost: u128, shares: u128| (shares > 0).then(|| cost as f64 / shares as f64);
        r.fills.sort_by_key(|(s, _)| *s);
        out_rows.push(json!({
            "market": mk.to_string(), "title": render::market_title(m), "status": status_name(m.status),
            "outcome": settled.then(|| outcome_name(m.outcome)), "settled_ts": settled.then(|| settled_ts.get(mk).copied().flatten()).flatten(),
            "close_ts": m.close_ts, "first_ts": r.first_ts, "last_ts": r.last_ts, "result": result, "side": side,
            "held": {"yes": yes, "no": no},
            "bought": {"yes": r.bought_yes as u64, "no": r.bought_no as u64},
            "avg_price": {"yes": avg(r.cost_yes, r.bought_yes), "no": avg(r.cost_no, r.bought_no)},
            "orders": r.orders, "fees": r.fees as u64,
            "cost": r.cost as u64, "received": r.received as u64, "value": value.round() as u64,
            "pnl": pnl.round() as i64, "pnl_pct": (r.cost > 0).then(|| pnl / r.cost as f64),
            "fills": r.fills.iter().map(|(_, v)| v.clone()).collect::<Vec<_>>(),
        }));
    }
    // Newest activity first.
    out_rows.sort_by_key(|r| std::cmp::Reverse(r["settled_ts"].as_i64().or(r["last_ts"].as_i64()).unwrap_or(0)));

    // Realized gain by the day markets settled.
    let mut days: Vec<(i64, f64)> = by_day.into_iter().collect();
    days.sort_by_key(|(d, _)| *d);
    let mut cum = 0f64;
    let daily: Vec<Value> = days
        .iter()
        .map(|(d, p)| {
            cum += p;
            json!({"day": d, "pnl": p.round() as i64, "cumulative": cum.round() as i64})
        })
        .collect();

    // Calibration: buys in markets that settled YES or NO, by the price paid.
    let mut buckets = [Bucket::default(); BUCKETS];
    for (mk, yes, price, shares) in &buys {
        let Some(m) = c.markets.get(mk) else { continue };
        if m.status != status::SETTLED || (m.outcome != outcome::YES && m.outcome != outcome::NO) {
            continue;
        }
        let i = ((price * BUCKETS as f64) as usize).min(BUCKETS - 1);
        let w = (m.outcome == outcome::YES) == *yes;
        let b = &mut buckets[i];
        b.orders += 1;
        b.shares += *shares as u128;
        b.paid += price * *shares as f64;
        if w {
            b.won_orders += 1;
            b.won_shares += *shares as u128;
        }
    }
    let calibration: Vec<Value> = buckets
        .iter()
        .enumerate()
        .map(|(i, b)| {
            let sh = b.shares as f64;
            json!({
                "from": i as f64 / BUCKETS as f64, "to": (i + 1) as f64 / BUCKETS as f64,
                "orders": b.orders, "won_orders": b.won_orders, "shares": b.shares as u64, "won_shares": b.won_shares as u64,
                "avg_price": (b.shares > 0).then(|| b.paid / sh), "won_rate": (b.shares > 0).then(|| b.won_shares as f64 / sh),
            })
        })
        .collect();
    let (cal_shares, cal_won, cal_paid) = buckets.iter().fold((0f64, 0f64, 0f64), |(s, w, p), b| (s + b.shares as f64, w + b.won_shares as f64, p + b.paid));

    // Markets this wallet created: subsidy put in and the trading fees they earned.
    let creator_fees: u128 = created.iter().map(|(mk, _)| fees_by_market.get(mk).copied().unwrap_or(0)).sum();
    let subsidy: u128 = created.iter().map(|(_, s)| *s as u128).sum();
    items.sort_by_key(|v| std::cmp::Reverse(v["slot"].as_u64().unwrap_or(0)));
    items.truncate(MAX_INCOME_ITEMS);

    let decided = won + lost;
    let name = |p: Option<(f64, Pubkey)>| p.map(|(v, k)| json!({"market": k.to_string(), "title": c.markets.get(&k).map(render::market_title), "pnl": v.round() as i64}));
    let pnl_all = value_all + received_all as f64 - cost_all as f64;
    json!({
        "slot": c.slot,
        "now": c.chain_ts,
        "owner": os,
        "summary": {
            "value": value_all.round() as u64, "cost": cost_all as u64, "received": received_all as u64,
            "pnl": pnl_all.round() as i64, "pnl_pct": (cost_all > 0).then(|| pnl_all / cost_all as f64),
            "realized": realized.round() as i64, "open_pnl": open_pnl.round() as i64, "fees": fees_all as u64,
        },
        "record": {
            "markets": out_rows.len(), "settled": settled_n, "won": won, "lost": lost, "even": even,
            "win_rate": (decided > 0).then(|| won as f64 / decided as f64),
            "avg_settled_pnl": (settled_n > 0).then(|| (realized / settled_n as f64).round() as i64),
            "best": name(best.filter(|(v, _)| *v > 0.5)), "worst": name(worst.filter(|(v, _)| *v < -0.5)),
        },
        "daily": daily,
        "calibration": {
            "buckets": calibration,
            "shares": cal_shares as u64,
            "won_rate": (cal_shares > 0.0).then(|| cal_won / cal_shares),
            "avg_price": (cal_shares > 0.0).then(|| cal_paid / cal_shares),
        },
        "income": {
            "settle_bounties": income_json(&bounties),
            "keeper_rewards": income_json(&keeper),
            "witness_pay": income_json(&witness),
            "slash_rewards_lamports": income_json(&slash),
            "creator": {"markets": created.len(), "subsidy": subsidy as u64, "fees_earned": creator_fees as u64},
            "items": items,
        },
        "markets": out_rows,
    })
}

pub async fn get(State(st): State<Shared>, Path(owner): Path<String>) -> R {
    let o = key(&owner)?;
    let c = st.cache.read().await;
    Ok(Json(compute(&c, &o)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::Indexed;
    use crate::trades::{Clearing, Outcome, Trade};
    use anchor_lang::{AnchorDeserialize, Space};
    use predicant::events as ev;

    const U: u64 = 1_000_000;

    fn market(settled: Option<u8>) -> Market {
        let zeros = vec![0u8; Market::INIT_SPACE + 64];
        let mut m = Market::deserialize(&mut &zeros[..]).unwrap();
        m.opened = true;
        m.collateral_decimals = 6;
        m.b = 100 * U;
        m.order_fee = 1_000;
        m.close_ts = 1_800_000_000;
        if let Some(o) = settled {
            m.status = status::SETTLED;
            m.outcome = o;
        }
        m
    }

    /// One filled buy of `shares` at `price` for `me`, at `slot`.
    fn buy(c: &mut Cache, market: &Pubkey, batch: u64, me: &Pubkey, yes: bool, shares: u64, price: f64, slot: u64, ts: i64) {
        let ms = market.to_string();
        c.trades.place(Trade::placed(&ms, batch, 0, &me.to_string(), yes, true, shares, slot, Some(ts), &format!("sig{batch}")));
        let e12 = (price * 1e12) as u64;
        let amount = (shares as f64 * price) as u64;
        c.trades.clear(&ms, batch, Clearing { price_yes_e12: if yes { e12 } else { 1_000_000_000_000 - e12 }, price_no_e12: if yes { 1_000_000_000_000 - e12 } else { e12 }, filled: 1, excluded: 0, slot: slot + 1 }, Some(&[Outcome { state: 1, amount, fee: amount / 100 }]));
    }

    #[test]
    fn history_scores_each_market_and_the_record() {
        let me = Pubkey::new_unique();
        let (a, b, open) = (Pubkey::new_unique(), Pubkey::new_unique(), Pubkey::new_unique());
        let mut c = Cache::default();
        c.markets.insert(a, market(Some(outcome::YES)));
        c.markets.insert(b, market(Some(outcome::NO)));
        c.markets.insert(open, market(None));
        // A: 10 YES at 40¢, settled YES, redeemed for $10. B: 5 YES at 70¢, settled NO. Open: 4 NO at 50¢.
        buy(&mut c, &a, 0, &me, true, 10 * U, 0.4, 10, 1_000 * DAY);
        buy(&mut c, &b, 1, &me, true, 5 * U, 0.7, 20, 1_001 * DAY);
        buy(&mut c, &open, 2, &me, false, 4 * U, 0.5, 30, 1_002 * DAY);
        let settled = |m: Pubkey, o: u8, bounty: u64| Event::Settled(ev::Settled { market: m, outcome: o, value: 0, settled_by: me, bounty_to: me, bounty });
        c.events.push(Indexed { slot: 40, ts: Some(1_003 * DAY + 5), event: settled(a, outcome::YES, 50_000), signature: "sa".into() });
        c.events.push(Indexed { slot: 41, ts: Some(1_004 * DAY + 5), event: settled(b, outcome::NO, 0), signature: "sb".into() });
        c.events.push(Indexed { slot: 50, ts: Some(1_005 * DAY), event: Event::Redeemed(ev::Redeemed { market: a, owner: me, yes: 10 * U, no: 0, paid: 10 * U }), signature: "r".into() });

        let h = compute(&c, &me);
        let row = |m: &Pubkey| h["markets"].as_array().unwrap().iter().find(|r| r["market"] == m.to_string()).unwrap().clone();
        let ra = row(&a);
        // Spent 4.00 + 0.04 fee + 0.001 placement; got back 10.00; holds nothing now.
        assert_eq!(ra["cost"], 4 * U + 40_000 + 1_000);
        assert_eq!(ra["received"], 10 * U);
        assert_eq!(ra["pnl"], (10 * U - 4 * U - 41_000) as i64);
        assert_eq!((ra["result"].as_str(), ra["side"].as_str(), ra["outcome"].as_str()), (Some("won"), Some("yes"), Some("yes")));
        assert_eq!(ra["held"]["yes"], 0);
        assert_eq!(ra["fills"].as_array().unwrap().iter().map(|f| f["kind"].as_str().unwrap()).collect::<Vec<_>>(), ["buy", "redeem"]);
        let rb = row(&b);
        assert_eq!(rb["result"], "lost");
        assert_eq!(rb["value"], 0);
        let ro = row(&open);
        assert_eq!(ro["result"], "open");
        assert_eq!(ro["value"], 2 * U, "4 NO at the open market's 50¢");

        let r = &h["record"];
        assert_eq!((r["settled"].as_u64(), r["won"].as_u64(), r["lost"].as_u64()), (Some(2), Some(1), Some(1)));
        assert_eq!(r["win_rate"], 0.5);
        assert_eq!(r["best"]["market"], a.to_string());
        assert_eq!(r["worst"]["market"], b.to_string());

        // Realized gain by settle day, cumulative.
        let d = h["daily"].as_array().unwrap();
        assert_eq!(d.len(), 2);
        assert_eq!(d[0]["day"], 1_003 * DAY);
        assert_eq!(d[1]["cumulative"], ra["pnl"].as_i64().unwrap() + rb["pnl"].as_i64().unwrap());

        // Calibration: the 40¢ buy won, the 70¢ buy lost; the open market's buy isn't scored.
        let k = h["calibration"]["buckets"].as_array().unwrap();
        assert_eq!((k[2]["orders"].as_u64(), k[2]["won_rate"].as_f64()), (Some(1), Some(1.0)));
        assert_eq!((k[3]["orders"].as_u64(), k[3]["won_rate"].as_f64()), (Some(1), Some(0.0)));
        assert_eq!(h["calibration"]["shares"], 15 * U);

        assert_eq!(h["income"]["settle_bounties"]["amount"], 50_000);
        assert_eq!(h["income"]["items"][0]["kind"], "settle_bounty");
    }

    #[test]
    fn someone_elses_wallet_has_an_empty_history() {
        let mut c = Cache::default();
        let m = Pubkey::new_unique();
        c.markets.insert(m, market(None));
        buy(&mut c, &m, 0, &Pubkey::new_unique(), true, U, 0.5, 1, DAY);
        let h = compute(&c, &Pubkey::new_unique());
        assert_eq!(h["markets"].as_array().unwrap().len(), 0);
        assert_eq!(h["record"]["win_rate"], Value::Null);
    }
}
