//! The live feed of program transactions: one WebSocket to the RPC provider,
//! subscribed to the logs of every transaction that mentions the program.
//!
//! Polling the chain every few seconds cost the same whether anything happened
//! or not. With the feed, the indexer reads accounts only when a transaction has
//! landed (plus a slow baseline for the clock), and takes each transaction's
//! events straight from its logs instead of listing signatures and fetching
//! every transaction. Providers bill streamed data by size (Helius: 2 credits per
//! 0.1 MB), far below what the polling cost.
//!
//! If the socket drops, `is_live` goes false and the indexer polls as before
//! until it's back; on reconnecting it reads the history it missed.

use std::{
    collections::{HashMap, VecDeque},
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Mutex,
    },
    time::{Duration, Instant},
};

use futures::{SinkExt, StreamExt};
use predicant_sdk::PROGRAM_ID;
use serde_json::{json, Value};
use tokio::sync::{watch, Notify};
use tokio_tungstenite::tungstenite::Message;

use crate::state::Shared;

/// One transaction from the feed.
#[derive(Debug, Clone)]
pub struct LogsItem {
    pub signature: String,
    pub slot: u64,
    pub err: Option<Value>,
    pub logs: Vec<String>,
}

/// How long a signature seen on the feed is remembered (for status answers).
const SEEN_FOR: Duration = Duration::from_secs(15 * 60);
/// No message (not even a pong) for this long: the socket is treated as dead.
const SILENT_LIMIT: Duration = Duration::from_secs(90);

pub struct Feed {
    live: AtomicBool,
    queue: Mutex<VecDeque<LogsItem>>,
    /// Woken when a transaction arrives or the feed comes up.
    pub notify: Notify,
    /// Transactions received so far; the indexer marks how many its last account
    /// read covers, so a reader can wait until what it just saw land is reflected.
    arrived: AtomicU64,
    covered: watch::Sender<u64>,
    /// Signatures seen on the feed: slot, error, when.
    seen: Mutex<HashMap<String, (u64, Option<Value>, Instant)>>,
    /// Bytes received not yet counted as a billing unit.
    bytes: AtomicU64,
    /// Connection and coverage counters for the Health page.
    stats: Mutex<FeedStats>,
}

/// How the feed has fared since the gateway started.
#[derive(Debug, Default, Clone)]
pub struct FeedStats {
    /// Times the subscription was confirmed (the first is the start, not a reconnect).
    pub connects: u64,
    /// When the socket dropped (unix seconds), the last day's worth at most.
    pub drops: VecDeque<i64>,
    /// When the last message (of any kind) arrived.
    pub last_message: Option<Instant>,
    pub live_since: Option<i64>,
    /// Seconds spent polling instead (the feed down), not counting the current stretch.
    pub polling_secs: u64,
    /// Since when the feed has been down (None while live). The gateway starts down.
    pub down_since: Option<Instant>,
    /// Minute-by-minute history checks run while the feed was live, and the
    /// transactions they found that the feed never delivered (unix seconds, count).
    pub history_checks: u64,
    pub missed: VecDeque<(i64, u64)>,
    pub missed_total: u64,
}

impl Default for Feed {
    fn default() -> Self {
        Feed {
            live: AtomicBool::new(false),
            queue: Mutex::new(VecDeque::new()),
            notify: Notify::new(),
            arrived: AtomicU64::new(0),
            covered: watch::channel(0).0,
            seen: Mutex::new(HashMap::new()),
            bytes: AtomicU64::new(0),
            stats: Mutex::new(FeedStats { down_since: Some(Instant::now()), ..Default::default() }),
        }
    }
}

impl Feed {
    pub fn is_live(&self) -> bool {
        self.live.load(Ordering::Relaxed)
    }

    pub fn arrived(&self) -> u64 {
        self.arrived.load(Ordering::Relaxed)
    }

    pub fn has_queued(&self) -> bool {
        !self.queue.lock().unwrap().is_empty()
    }

    /// Takes every transaction received since the last call.
    pub fn drain(&self) -> Vec<LogsItem> {
        self.queue.lock().unwrap().drain(..).collect()
    }

    /// The indexer's account read now reflects the first `n` transactions received.
    pub fn mark_covered(&self, n: u64) {
        self.covered.send_if_modified(|c| {
            if n > *c {
                *c = n;
                true
            } else {
                false
            }
        });
    }

    /// Waits (up to `limit`) until the indexer's accounts reflect every transaction
    /// received so far. False when it timed out.
    pub async fn wait_fresh(&self, limit: Duration) -> bool {
        let target = self.arrived();
        let mut rx = self.covered.subscribe();
        if *rx.borrow() >= target {
            return true;
        }
        tokio::time::timeout(limit, rx.wait_for(|c| *c >= target)).await.map(|r| r.is_ok()).unwrap_or(false)
    }

    /// A signature the feed saw: (slot, error).
    pub fn seen(&self, sig: &str) -> Option<(u64, Option<Value>)> {
        self.seen.lock().unwrap().get(sig).map(|(s, e, _)| (*s, e.clone()))
    }

    /// Takes one transaction off the socket (also used by tests).
    pub fn push(&self, item: LogsItem) {
        {
            let mut seen = self.seen.lock().unwrap();
            if seen.len() > 20_000 {
                seen.retain(|_, (_, _, at)| at.elapsed() < SEEN_FOR);
            }
            seen.insert(item.signature.clone(), (item.slot, item.err.clone(), Instant::now()));
        }
        self.queue.lock().unwrap().push_back(item);
        self.arrived.fetch_add(1, Ordering::Relaxed);
        self.notify.notify_one();
    }

    #[cfg(test)]
    pub fn force_live_for_tests(&self) {
        self.live.store(true, Ordering::Relaxed);
    }

    fn set_live(&self, live: bool) {
        if self.live.swap(live, Ordering::Relaxed) != live {
            let mut s = self.stats.lock().unwrap();
            let now = predicant_sdk::health::unix_now();
            if live {
                s.connects += 1;
                s.live_since = Some(now);
                if let Some(t) = s.down_since.take() {
                    s.polling_secs += t.elapsed().as_secs();
                }
            } else {
                s.live_since = None;
                s.down_since = Some(Instant::now());
                s.drops.push_back(now);
                while s.drops.front().is_some_and(|t| *t < now - 86_400) || s.drops.len() > 2_000 {
                    s.drops.pop_front();
                }
            }
            drop(s);
            self.notify.notify_one();
        }
    }

    fn heard(&self) {
        self.stats.lock().unwrap().last_message = Some(Instant::now());
    }

    /// A history check while the feed was live found `missed` transactions it never delivered.
    pub fn record_history_check(&self, missed: u64) {
        let mut s = self.stats.lock().unwrap();
        s.history_checks += 1;
        if missed > 0 {
            let now = predicant_sdk::health::unix_now();
            s.missed.push_back((now, missed));
            s.missed_total += missed;
            while s.missed.front().is_some_and(|(t, _)| *t < now - 86_400) || s.missed.len() > 2_000 {
                s.missed.pop_front();
            }
        }
    }

    pub fn stats(&self) -> FeedStats {
        self.stats.lock().unwrap().clone()
    }

    /// The feed's numbers for `/v1/health/detail`.
    pub fn stats_json(&self, now: i64) -> Value {
        let s = self.stats();
        let down_now = s.down_since.map(|t| t.elapsed().as_secs());
        let missed_in = |secs: i64| s.missed.iter().filter(|(t, _)| *t >= now - secs).map(|(_, n)| n).sum::<u64>();
        json!({
            "live": self.is_live(),
            "live_since_ts": s.live_since,
            "connects": s.connects,
            "reconnects": s.connects.saturating_sub(1),
            "drops_last_hour": s.drops.iter().filter(|t| **t >= now - 3600).count(),
            "drops_last_24h": s.drops.len(),
            "last_message_age_secs": s.last_message.map(|t| t.elapsed().as_secs()),
            "polling_secs": s.polling_secs + down_now.unwrap_or(0),
            "down_for_secs": down_now,
            "history_checks": s.history_checks,
            "missed_last_hour": missed_in(3600),
            "missed_last_24h": missed_in(86_400),
            "missed_total": s.missed_total,
        })
    }

    fn count_bytes(&self, n: usize) {
        let total = self.bytes.fetch_add(n as u64, Ordering::Relaxed) + n as u64;
        if total >= predicant_sdk::health::WS_UNIT_BYTES {
            let units = total / predicant_sdk::health::WS_UNIT_BYTES;
            self.bytes.fetch_sub(units * predicant_sdk::health::WS_UNIT_BYTES, Ordering::Relaxed);
            for _ in 0..units {
                predicant_sdk::health::record_call(predicant_sdk::health::WS_UNIT);
            }
        }
    }
}

/// Parses one socket message: a transaction, the subscription's confirmation, or nothing.
enum Parsed {
    Item(LogsItem),
    Subscribed,
    Other,
}

fn parse(text: &str) -> Parsed {
    let Ok(v) = serde_json::from_str::<Value>(text) else { return Parsed::Other };
    if v.get("id").and_then(|i| i.as_u64()) == Some(1) && v.get("result").is_some_and(|r| r.is_u64()) {
        return Parsed::Subscribed;
    }
    if v.get("method").and_then(|m| m.as_str()) != Some("logsNotification") {
        return Parsed::Other;
    }
    let r = &v["params"]["result"];
    let Some(sig) = r.pointer("/value/signature").and_then(|s| s.as_str()) else { return Parsed::Other };
    let err = r.pointer("/value/err").cloned().filter(|e| !e.is_null());
    let logs = r
        .pointer("/value/logs")
        .and_then(|l| l.as_array())
        .map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect())
        .unwrap_or_default();
    Parsed::Item(LogsItem { signature: sig.to_string(), slot: r.pointer("/context/slot").and_then(|s| s.as_u64()).unwrap_or(0), err, logs })
}

/// Keeps the socket up for as long as the gateway runs.
pub async fn run(state: Shared) {
    let url = state.rpc.ws_url();
    let mut wait = Duration::from_secs(1);
    loop {
        let started = Instant::now();
        let outcome = listen(&state, &url).await;
        match &outcome {
            Ok(()) => tracing::warn!("transaction feed closed"),
            Err(e) => tracing::warn!("transaction feed failed: {e:#}"),
        }
        if state.feed.is_live() {
            let why = match &outcome {
                Ok(()) => "the provider closed it".to_string(),
                Err(e) => crate::logs::mask(&format!("{e:#}")),
            };
            crate::opsevents::record(
                &state,
                crate::opsevents::Event::gateway("feed_disconnected", "warn", &format!("The transaction feed dropped ({why}); polling until it's back."), None),
            );
        }
        state.feed.set_live(false);
        if started.elapsed() > Duration::from_secs(120) {
            wait = Duration::from_secs(1);
        }
        tokio::time::sleep(wait).await;
        wait = (wait * 2).min(Duration::from_secs(60));
    }
}

async fn listen(state: &Shared, url: &str) -> anyhow::Result<()> {
    let (mut ws, _) = tokio::time::timeout(Duration::from_secs(15), tokio_tungstenite::connect_async(url))
        .await
        .map_err(|_| anyhow::anyhow!("connect timed out"))?
        // The URL carries the provider's key: never print it.
        .map_err(|e| anyhow::anyhow!("connect: {}", strip_url(&e.to_string(), url)))?;
    let sub = json!({"jsonrpc": "2.0", "id": 1, "method": "logsSubscribe", "params": [{"mentions": [PROGRAM_ID.to_string()]}, {"commitment": "confirmed"}]});
    ws.send(Message::Text(sub.to_string().into())).await?;
    let mut ping = tokio::time::interval(Duration::from_secs(30));
    ping.tick().await;
    let mut last = Instant::now();
    loop {
        tokio::select! {
            msg = ws.next() => {
                let Some(msg) = msg else { return Ok(()) };
                last = Instant::now();
                state.feed.heard();
                match msg? {
                    Message::Text(t) => {
                        state.feed.count_bytes(t.len());
                        match parse(&t) {
                            Parsed::Item(item) => state.feed.push(item),
                            Parsed::Subscribed => {
                                tracing::info!("transaction feed live");
                                let back = state.feed.stats().connects > 0;
                                state.feed.set_live(true);
                                if back {
                                    crate::opsevents::record(state, crate::opsevents::Event::gateway("feed_reconnected", "info", "The transaction feed is back.", None));
                                }
                            }
                            Parsed::Other => {}
                        }
                    }
                    Message::Binary(b) => state.feed.count_bytes(b.len()),
                    Message::Ping(p) => ws.send(Message::Pong(p)).await?,
                    Message::Close(_) => return Ok(()),
                    _ => {}
                }
            }
            _ = ping.tick() => {
                if last.elapsed() > SILENT_LIMIT {
                    anyhow::bail!("no message for {} s", last.elapsed().as_secs());
                }
                ws.send(Message::Ping(Default::default())).await?;
            }
        }
    }
}

fn strip_url(msg: &str, url: &str) -> String {
    msg.replace(url, "<rpc>")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_a_logs_notification_and_the_subscription_reply() {
        let n = r#"{"jsonrpc":"2.0","method":"logsNotification","params":{"result":{"context":{"slot":5208469},"value":{"signature":"5h6x","err":null,"logs":["Program log: hi"]}},"subscription":24040}}"#;
        let Parsed::Item(i) = parse(n) else { panic!("not an item") };
        assert_eq!((i.signature.as_str(), i.slot, i.err.is_none(), i.logs.len()), ("5h6x", 5208469, true, 1));
        let failed = r#"{"jsonrpc":"2.0","method":"logsNotification","params":{"result":{"context":{"slot":7},"value":{"signature":"s","err":{"InstructionError":[0,{"Custom":6001}]},"logs":[]}}}}"#;
        let Parsed::Item(i) = parse(failed) else { panic!("not an item") };
        assert!(i.err.is_some());
        assert!(matches!(parse(r#"{"jsonrpc":"2.0","result":24040,"id":1}"#), Parsed::Subscribed));
        assert!(matches!(parse("not json"), Parsed::Other));
    }

    #[tokio::test]
    async fn readers_wait_until_the_accounts_reflect_what_landed() {
        let f = Feed::default();
        assert!(f.wait_fresh(Duration::from_millis(10)).await);
        f.push(LogsItem { signature: "a".into(), slot: 1, err: None, logs: vec![] });
        assert!(!f.wait_fresh(Duration::from_millis(20)).await);
        assert_eq!(f.seen("a").map(|s| s.0), Some(1));
        let n = f.arrived();
        f.mark_covered(n);
        assert!(f.wait_fresh(Duration::from_millis(10)).await);
        assert_eq!(f.drain().len(), 1);
        assert!(!f.has_queued());
    }
}
