//! Recent trades: one row per order, from the moment it is placed until its
//! batch decides it. Built only from program events (and, while following the
//! chain live, one read of a cleared batch account), so the chain replay at
//! start rebuilds it. Every trader is treated the same: rows carry the owner's
//! address and nothing else about who they are.

use std::collections::{HashMap, HashSet};

use axum::extract::{Query, State};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::api::{key, ApiError, R};
use crate::state::{Cache, Shared};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    /// In a batch that hasn't cleared (or cleared with an outcome not known yet).
    Placed,
    /// Filled at the batch's price for its side.
    Filled,
    /// Left out of its batch: the escrow comes back in full.
    Refunded,
}

/// One order as a trade row.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Trade {
    /// `market:batch_id:index`, stable for the life of the order (the pagination cursor).
    pub id: String,
    pub market: String,
    pub batch_id: u64,
    pub index: u8,
    /// The order's owner.
    pub trader: String,
    pub side: String,
    pub action: String,
    pub shares: u64,
    /// Price per share paid in the batch for this side (filled orders only).
    pub price: Option<f64>,
    /// Collateral paid (buy) or received before the fee (sell); null until known.
    pub amount: Option<u64>,
    /// Trading fee; null until the order is delivered.
    pub fee: Option<u64>,
    pub status: Status,
    /// Where the order was placed.
    pub slot: u64,
    pub ts: Option<i64>,
    pub signature: String,
    /// Slot of the latest change (placement, clearing or delivery).
    pub updated_slot: u64,
    #[serde(skip)]
    seq: u64,
}

impl Trade {
    #[allow(clippy::too_many_arguments)]
    pub fn placed(market: &str, batch_id: u64, index: u8, trader: &str, side_yes: bool, buy: bool, shares: u64, slot: u64, ts: Option<i64>, signature: &str) -> Trade {
        Trade {
            id: trade_id(market, batch_id, index),
            market: market.to_string(),
            batch_id,
            index,
            trader: trader.to_string(),
            side: if side_yes { "yes" } else { "no" }.into(),
            action: if buy { "buy" } else { "sell" }.into(),
            shares,
            price: None,
            amount: None,
            fee: None,
            status: Status::Placed,
            slot,
            ts,
            signature: signature.to_string(),
            updated_slot: slot,
            seq: 0,
        }
    }

    fn key(&self) -> (u64, u64) {
        (self.slot, self.seq)
    }

    fn is_buy(&self) -> bool {
        self.action == "buy"
    }
}

pub fn trade_id(market: &str, batch_id: u64, index: u8) -> String {
    format!("{market}:{batch_id}:{index}")
}

/// What a cleared batch account says about one of its orders.
#[derive(Clone, Copy, Debug)]
pub struct Outcome {
    /// order_state: 1 filled, 2 excluded, 3 claimed (then `amount > 0` means filled).
    pub state: u8,
    pub amount: u64,
    pub fee: u64,
}

impl From<&predicant_sdk::Order> for Outcome {
    fn from(o: &predicant_sdk::Order) -> Self {
        Outcome { state: o.state, amount: o.amount, fee: o.fee }
    }
}

/// A batch's clearing, as the BatchCleared event reports it.
#[derive(Clone, Copy, Debug)]
pub struct Clearing {
    pub price_yes_e12: u64,
    pub price_no_e12: u64,
    pub filled: u8,
    pub excluded: u8,
    pub slot: u64,
}

/// What an OrderClaimed event reports.
#[derive(Clone, Debug)]
pub struct Claim<'a> {
    pub market: &'a str,
    pub batch_id: u64,
    pub index: u8,
    pub trader: &'a str,
    pub side_yes: bool,
    pub buy: bool,
    pub shares: u64,
    pub filled: bool,
    pub amount: u64,
    pub fee: u64,
    pub slot: u64,
    pub ts: Option<i64>,
    pub signature: &'a str,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
pub struct Summary {
    /// Orders placed in the last hour that weren't refunded.
    pub trades_1h: usize,
    /// Collateral moved by filled orders placed in the last 24 hours.
    pub volume_24h: u64,
    /// Distinct addresses that placed an order in the last 24 hours.
    pub traders_24h: usize,
}

/// Every order seen, oldest first by (slot, arrival).
#[derive(Default)]
pub struct TradeBook {
    rows: Vec<Trade>,
    keys: HashMap<String, (u64, u64)>,
    /// Paid price per side for each cleared batch (e12), for deliveries that arrive without one.
    prices: HashMap<(String, u64), (u64, u64)>,
    next_seq: u64,
}

fn price_of(e12: u64) -> Option<f64> {
    (e12 > 0).then(|| e12 as f64 / 1e12)
}

/// Collateral for `shares` at `price_e12`: buys round up, sells down (as the program clears).
fn amount_at(shares: u64, price_e12: u64, buy: bool) -> u64 {
    let n = shares as u128 * price_e12 as u128;
    let v = if buy { n.div_ceil(1_000_000_000_000) } else { n / 1_000_000_000_000 };
    v.min(u64::MAX as u128) as u64
}

impl TradeBook {
    pub fn len(&self) -> usize {
        self.rows.len()
    }

    /// Every row, oldest first.
    pub fn rows(&self) -> &[Trade] {
        &self.rows
    }

    pub fn get(&self, id: &str) -> Option<&Trade> {
        let k = self.keys.get(id)?;
        self.pos(*k).map(|i| &self.rows[i])
    }

    fn pos(&self, k: (u64, u64)) -> Option<usize> {
        let i = self.rows.partition_point(|t| t.key() < k);
        (i < self.rows.len() && self.rows[i].key() == k).then_some(i)
    }

    fn get_mut(&mut self, id: &str) -> Option<&mut Trade> {
        let k = *self.keys.get(id)?;
        let i = self.pos(k)?;
        Some(&mut self.rows[i])
    }

    /// Add a newly placed order. False when it was already known.
    pub fn place(&mut self, mut t: Trade) -> bool {
        if self.keys.contains_key(&t.id) {
            return false;
        }
        t.seq = self.next_seq;
        self.next_seq += 1;
        let k = t.key();
        self.keys.insert(t.id.clone(), k);
        if self.rows.last().map(|l| l.key() <= k).unwrap_or(true) {
            self.rows.push(t);
        } else {
            let i = self.rows.partition_point(|x| x.key() <= k);
            self.rows.insert(i, t);
        }
        true
    }

    /// A batch cleared. Orders still marked placed become filled or refunded when
    /// the outcome is certain: every order filled, none did, or the batch account
    /// (`outcomes`, by order index) says. Otherwise they wait for their delivery.
    /// Returns the rows that changed.
    pub fn clear(&mut self, market: &str, batch_id: u64, c: Clearing, outcomes: Option<&[Outcome]>) -> Vec<Trade> {
        self.prices.insert((market.to_string(), batch_id), (c.price_yes_e12, c.price_no_e12));
        let mut changed = vec![];
        for index in 0..predicant::state::MAX_ORDERS as u8 {
            let id = trade_id(market, batch_id, index);
            let Some(t) = self.get_mut(&id) else { continue };
            if t.status != Status::Placed {
                continue;
            }
            let price_e12 = if t.side == "yes" { c.price_yes_e12 } else { c.price_no_e12 };
            let filled = match outcomes.and_then(|o| o.get(index as usize)) {
                Some(o) => match o.state {
                    1 => Some((true, Some(o.amount), Some(o.fee))),
                    2 => Some((false, None, None)),
                    3 => Some((o.amount > 0, (o.amount > 0).then_some(o.amount), (o.amount > 0).then_some(o.fee))),
                    _ => None,
                },
                None if c.excluded == 0 && c.filled > 0 => Some((true, Some(amount_at(t.shares, price_e12, t.is_buy())), None)),
                None if c.filled == 0 => Some((false, None, None)),
                None => None,
            };
            let Some((filled, amount, fee)) = filled else { continue };
            if filled {
                t.status = Status::Filled;
                t.price = price_of(price_e12);
                t.amount = amount;
                t.fee = fee;
            } else {
                t.status = Status::Refunded;
                t.price = None;
                t.amount = Some(0);
                t.fee = Some(0);
            }
            t.updated_slot = c.slot;
            changed.push(t.clone());
        }
        changed
    }

    /// An order was delivered: its outcome, amount and fee are now final. Adds the
    /// row if its placement was never seen. Returns it when anything changed.
    pub fn claim(&mut self, c: &Claim) -> Option<Trade> {
        let id = trade_id(c.market, c.batch_id, c.index);
        if !self.keys.contains_key(&id) {
            let t = Trade::placed(c.market, c.batch_id, c.index, c.trader, c.side_yes, c.buy, c.shares, c.slot, c.ts, c.signature);
            self.place(t);
        }
        let price = self.prices.get(&(c.market.to_string(), c.batch_id)).copied();
        let t = self.get_mut(&id)?;
        let before = t.clone();
        if c.filled {
            t.status = Status::Filled;
            t.amount = Some(c.amount);
            t.fee = Some(c.fee);
            let yes = t.side == "yes";
            let e12 = price.map(|(y, n)| if yes { y } else { n }).unwrap_or(0);
            t.price = price_of(e12).or(t.price).or_else(|| (t.shares > 0).then(|| c.amount as f64 / t.shares as f64));
        } else {
            t.status = Status::Refunded;
            t.price = None;
            t.amount = Some(0);
            t.fee = Some(0);
        }
        if *t == before {
            return None;
        }
        t.updated_slot = c.slot;
        Some(t.clone())
    }

    /// Newest first: up to `limit` rows older than the row `before` (exclusive),
    /// optionally on one market, and the cursor for the next page (None at the end).
    pub fn page(&self, limit: usize, before: Option<&str>, market: Option<&str>) -> Result<(Vec<&Trade>, Option<String>), String> {
        self.page_where(limit, before, |t| market.is_none_or(|m| m == t.market))
    }

    /// `page`, keeping only the rows `keep` accepts.
    pub fn page_where(&self, limit: usize, before: Option<&str>, keep: impl Fn(&Trade) -> bool) -> Result<(Vec<&Trade>, Option<String>), String> {
        let end = match before {
            None => self.rows.len(),
            Some(id) => {
                let k = self.keys.get(id).ok_or_else(|| format!("unknown cursor {id}: pass the `next` value of a previous page"))?;
                self.pos(*k).ok_or("cursor not found")?
            }
        };
        let mut out = vec![];
        let mut more = false;
        for t in self.rows[..end].iter().rev() {
            if !keep(t) {
                continue;
            }
            if out.len() == limit {
                more = true;
                break;
            }
            out.push(t);
        }
        let next = if more { out.last().map(|t| t.id.clone()) } else { None };
        Ok((out, next))
    }

    /// Counters for the last hour and day before `now` (unix seconds, the chain's clock).
    pub fn summary(&self, now: i64, market: Option<&str>) -> Summary {
        self.summary_where(now, |t| market.is_none_or(|m| m == t.market))
    }

    /// `summary` over the rows `keep` accepts.
    pub fn summary_where(&self, now: i64, keep: impl Fn(&Trade) -> bool) -> Summary {
        let mut s = Summary::default();
        let mut traders = HashSet::new();
        for t in self.rows.iter().rev() {
            let Some(ts) = t.ts else { continue };
            // Block times can arrive slightly out of slot order; allow a minute of slack.
            if ts < now - 86_400 - 60 {
                break;
            }
            if ts < now - 86_400 || !keep(t) {
                continue;
            }
            traders.insert(t.trader.as_str());
            if t.status == Status::Filled {
                s.volume_24h += t.amount.unwrap_or(0);
            }
            if ts >= now - 3600 && t.status != Status::Refunded {
                s.trades_1h += 1;
            }
        }
        s.traders_24h = traders.len();
        s
    }
}

/// A row as the API and the stream show it: the trade plus its market's title and kind.
pub fn row(t: &Trade, c: &Cache) -> Value {
    let mut v = serde_json::to_value(t).unwrap_or(Value::Null);
    let m = t.market.parse().ok().and_then(|k| c.markets.get(&k));
    v["title"] = json!(m.map(|m| c.title(m)));
    v["kind"] = json!(m.map(|m| predicant_sdk::render::rule_kind(&m.rule)));
    // Only on test markets' orders (testmarkets.rs): interfaces leave them out of feeds.
    if t.market.parse().is_ok_and(|k| c.is_test(&k)) {
        v["test"] = json!(true);
    }
    v
}

/// The `trade` message on /v1/stream.
pub fn message(t: &Trade, c: &Cache) -> String {
    json!({"type": "trade", "market": t.market, "slot": t.updated_slot, "ts": t.ts, "trade": row(t, c)}).to_string()
}

#[derive(Deserialize)]
pub struct TradesQ {
    pub limit: Option<usize>,
    pub before: Option<String>,
    pub market: Option<String>,
}

/// GET /v1/trades?limit=&before=&market=. Without `market`, test markets'
/// orders (testmarkets.rs) are left out of the rows and the counters; a test
/// market's own page asks with `market` and gets them.
pub async fn list(State(st): State<Shared>, Query(q): Query<TradesQ>) -> R {
    if let Some(m) = &q.market {
        key(m)?;
    }
    let c = st.cache.read().await;
    let limit = q.limit.unwrap_or(50).clamp(1, 200);
    let keep = |t: &Trade| match q.market.as_deref() {
        Some(m) => m == t.market,
        None => !t.market.parse().is_ok_and(|k| c.is_test(&k)),
    };
    let (rows, next) = c.trades.page_where(limit, q.before.as_deref(), keep).map_err(|e| ApiError::bad_request(e))?;
    let trades: Vec<Value> = rows.into_iter().map(|t| row(t, &c)).collect();
    let summary = c.trades.summary_where(c.chain_ts, keep);
    Ok(axum::Json(json!({"slot": c.slot, "now": c.chain_ts, "trades": trades, "next": next, "summary": summary})))
}

#[cfg(test)]
mod tests {
    use super::*;

    const M: &str = "Mkt1";

    fn placed(batch: u64, index: u8, trader: &str, yes: bool, buy: bool, slot: u64, ts: i64) -> Trade {
        Trade::placed(M, batch, index, trader, yes, buy, 2_000_000, slot, Some(ts), &format!("sig{batch}{index}"))
    }

    fn clearing(filled: u8, excluded: u8) -> Clearing {
        Clearing { price_yes_e12: 600_000_000_000, price_no_e12: 400_000_000_000, filled, excluded, slot: 50 }
    }

    #[test]
    fn placed_then_all_filled_without_reading_the_batch() {
        let mut b = TradeBook::default();
        assert!(b.place(placed(1, 0, "alice", true, true, 10, 1000)));
        assert!(b.place(placed(1, 1, "bob", false, false, 11, 1001)));
        assert!(!b.place(placed(1, 0, "alice", true, true, 10, 1000)), "dedupe by id");
        let ch = b.clear(M, 1, clearing(2, 0), None);
        assert_eq!(ch.len(), 2);
        let a = b.get(&trade_id(M, 1, 0)).unwrap();
        assert_eq!(a.status, Status::Filled);
        assert_eq!(a.price, Some(0.6));
        assert_eq!(a.amount, Some(1_200_000));
        let n = b.get(&trade_id(M, 1, 1)).unwrap();
        assert_eq!((n.status, n.price, n.amount), (Status::Filled, Some(0.4), Some(800_000)));
        assert_eq!(n.updated_slot, 50);
    }

    #[test]
    fn whole_batch_refund_and_mixed_batch_from_the_account() {
        let mut b = TradeBook::default();
        b.place(placed(1, 0, "alice", true, true, 10, 1000));
        let ch = b.clear(M, 1, clearing(0, 1), None);
        assert_eq!(ch[0].status, Status::Refunded);
        assert_eq!(ch[0].amount, Some(0));

        b.place(placed(2, 0, "alice", true, true, 20, 1010));
        b.place(placed(2, 1, "bob", true, true, 21, 1011));
        // Mixed and no account: both wait for delivery.
        assert!(b.clear(M, 2, clearing(1, 1), None).is_empty());
        assert_eq!(b.get(&trade_id(M, 2, 0)).unwrap().status, Status::Placed);
        // With the account: one filled (exact amount and fee), one left out.
        let outs = [Outcome { state: 1, amount: 1_200_001, fee: 12_000 }, Outcome { state: 2, amount: 0, fee: 0 }];
        let ch = b.clear(M, 2, clearing(1, 1), Some(&outs));
        assert_eq!(ch.len(), 2);
        assert_eq!((ch[0].status, ch[0].amount, ch[0].fee), (Status::Filled, Some(1_200_001), Some(12_000)));
        assert_eq!(ch[1].status, Status::Refunded);
        // Clearing again changes nothing.
        assert!(b.clear(M, 2, clearing(1, 1), Some(&outs)).is_empty());
    }

    #[test]
    fn claimed_orders_in_the_account_count_by_amount() {
        let mut b = TradeBook::default();
        b.place(placed(3, 0, "a", true, true, 10, 1000));
        b.place(placed(3, 1, "b", true, true, 10, 1000));
        let outs = [Outcome { state: 3, amount: 5, fee: 1 }, Outcome { state: 3, amount: 0, fee: 0 }];
        let ch = b.clear(M, 3, clearing(1, 1), Some(&outs));
        assert_eq!(ch[0].status, Status::Filled);
        assert_eq!(ch[1].status, Status::Refunded);
    }

    #[test]
    fn claim_finalizes_and_only_reports_changes() {
        let mut b = TradeBook::default();
        b.place(placed(1, 0, "alice", true, true, 10, 1000));
        b.clear(M, 1, clearing(1, 1), None);
        let claim = |filled, amount, fee| Claim {
            market: M, batch_id: 1, index: 0, trader: "alice", side_yes: true, buy: true, shares: 2_000_000,
            filled, amount, fee, slot: 60, ts: Some(1003), signature: "claimsig",
        };
        let t = b.claim(&claim(true, 1_200_000, 10_000)).unwrap();
        assert_eq!((t.status, t.price, t.amount, t.fee), (Status::Filled, Some(0.6), Some(1_200_000), Some(10_000)));
        assert_eq!(t.signature, "sig10", "keeps the placement's signature");
        assert!(b.claim(&claim(true, 1_200_000, 10_000)).is_none(), "nothing new");
        // A delivery for an order never seen placed still makes a row.
        let mut c2 = claim(false, 0, 0);
        c2.index = 5;
        let t = b.claim(&c2).unwrap();
        assert_eq!(t.status, Status::Refunded);
        assert_eq!(b.len(), 2);
    }

    #[test]
    fn pages_newest_first_with_cursor_and_market_filter() {
        let mut b = TradeBook::default();
        for i in 0..5u8 {
            b.place(placed(1, i, "t", true, true, 10 + i as u64, 1000 + i as i64));
        }
        // An event from an earlier slot arriving late still sorts by slot.
        b.place(placed(0, 0, "t", true, true, 5, 990));
        let mut other = placed(9, 0, "t", true, true, 12, 1002);
        other.market = "Mkt2".into();
        other.id = trade_id("Mkt2", 9, 0);
        b.place(other);

        let (p1, next) = b.page(3, None, None).unwrap();
        let ids: Vec<&str> = p1.iter().map(|t| t.id.as_str()).collect();
        assert_eq!(ids, ["Mkt1:1:4", "Mkt1:1:3", "Mkt2:9:0"]);
        let (p2, next2) = b.page(3, next.as_deref(), None).unwrap();
        let ids: Vec<&str> = p2.iter().map(|t| t.id.as_str()).collect();
        assert_eq!(ids, ["Mkt1:1:2", "Mkt1:1:1", "Mkt1:1:0"]);
        let (p3, end) = b.page(3, next2.as_deref(), None).unwrap();
        assert_eq!(p3.len(), 1);
        assert_eq!(p3[0].id, "Mkt1:0:0");
        assert!(end.is_none());

        let (only, _) = b.page(10, None, Some("Mkt2")).unwrap();
        assert_eq!(only.len(), 1);
        let (m1, more) = b.page(10, None, Some(M)).unwrap();
        assert_eq!(m1.len(), 6);
        assert!(more.is_none());
        assert!(b.page(3, Some("nope"), None).is_err());
    }

    #[test]
    fn summary_counts_the_last_hour_and_day() {
        let mut b = TradeBook::default();
        let now = 100_000;
        b.place(placed(1, 0, "old", true, true, 1, now - 90_000)); // older than a day
        b.place(placed(2, 0, "alice", true, true, 2, now - 7200)); // within a day, not the hour
        b.place(placed(2, 1, "bob", true, true, 3, now - 600));
        b.place(placed(2, 2, "bob", false, true, 4, now - 300));
        b.clear(M, 2, clearing(3, 0), None);
        b.place(placed(3, 0, "carol", true, true, 5, now - 60)); // still placed
        b.place(placed(4, 0, "dan", true, true, 6, now - 30));
        b.clear(M, 4, clearing(0, 1), None); // refunded
        let s = b.summary(now, None);
        assert_eq!(s.traders_24h, 4);
        assert_eq!(s.trades_1h, 3, "bob x2 + carol; dan was refunded");
        assert_eq!(s.volume_24h, 1_200_000 + 1_200_000 + 800_000);
        assert_eq!(b.summary(now, Some("Mkt2")), Summary::default());
    }

    #[tokio::test]
    async fn test_markets_orders_are_left_out_unless_asked_for_by_market() {
        let st = crate::state::AppState::for_tests();
        let (real, test) = (anchor_lang::prelude::Pubkey::new_unique(), anchor_lang::prelude::Pubkey::new_unique());
        {
            let mut c = st.cache.write().await;
            c.chain_ts = 10_000;
            for (i, m) in [real, test, real, test].iter().enumerate() {
                c.trades.place(Trade::placed(&m.to_string(), i as u64, 0, "alice", true, true, 1_000_000, i as u64 + 1, Some(9_900), &format!("s{i}")));
            }
            c.test_markets.insert(test);
        }
        let q = |v: Value| Query(serde_json::from_value::<TradesQ>(v).unwrap());
        let all = list(State(st.clone()), q(json!({}))).await.ok().unwrap().0;
        let rows = all["trades"].as_array().unwrap();
        assert_eq!(rows.len(), 2);
        assert!(rows.iter().all(|r| r["market"] == real.to_string() && r.get("test").is_none()));
        assert_eq!(all["summary"]["trades_1h"], 2, "the counters leave them out too");
        let one = list(State(st.clone()), q(json!({"market": test.to_string()}))).await.ok().unwrap().0;
        let rows = one["trades"].as_array().unwrap();
        assert_eq!(rows.len(), 2, "the test market's own page still gets its orders");
        assert!(rows.iter().all(|r| r["test"] == true));
        assert_eq!(one["summary"]["trades_1h"], 2);
        let c = st.cache.read().await;
        assert!(message(&c.trades.rows()[1], &c).contains("\"test\":true"), "stream messages carry the mark");
    }

    #[test]
    fn amounts_round_like_the_program() {
        assert_eq!(amount_at(3, 333_333_333_333, true), 1);
        assert_eq!(amount_at(3, 333_333_333_334, true), 2);
        assert_eq!(amount_at(3, 333_333_333_334, false), 1);
    }
}
