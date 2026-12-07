//! Follows the chain: market and batch accounts by reading every program account,
//! history by decoding the program's events. MongoDB only mirrors what this derives
//! from the chain; `reindex` rebuilds it from scratch.
//!
//! With the transaction feed up (feed.rs), accounts are read when a transaction
//! lands, and every 30 s for the clock; events come from the feed's logs, and the
//! history is checked against the chain every minute for anything the feed missed.
//! Without it, everything is polled every few seconds as before.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use anchor_lang::prelude::Pubkey;
use mongodb::bson::{doc, to_document};
use predicant_sdk::events::{self, Event};
use predicant_sdk::witness::address_hex;
use predicant_sdk::rpc::AccountData;
use predicant_sdk::{client, pda, PROGRAM_ID};
use serde_json::json;

use crate::state::{Fill, Point, Shared};
use crate::trades::{self, Trade};

/// A market's money check as read: the market, the accounts read for it, and
/// its vault's balance when that was read in the same call already.
type MoneyRead<'a> = (Pubkey, &'a [Option<AccountData>], Option<u64>);

/// One refresh of accounts. Broadcasts a `market` message for every market whose view changed.
pub async fn refresh_accounts(state: &Shared) -> anyhow::Result<()> {
    refresh(state, false, None).await
}

/// The price feeds the bots read each pass: SOL/USD first, then every Pyth feed an
/// opened, unsettled price market reads (the keeper's list). Read with the vaults,
/// in the same call, so the localhost endpoint can answer the keeper from memory.
fn feed_accounts(snap: &client::Snapshot) -> Vec<Pubkey> {
    let mut feeds: Vec<Pubkey> = client::sol_feed_account().into_iter().collect();
    for (_, m) in &snap.markets {
        if let Some(a) = client::pyth_account_for(&m.rule).filter(|a| m.opened && m.status != predicant::state::status::SETTLED && !feeds.contains(a)) {
            feeds.push(a);
        }
    }
    feeds
}

/// One pass of the indexer in two RPC calls: every program account in one scan,
/// then the clock, the vault balances, the price feeds and (with `registry`) the
/// operators' wallets in one read. Paid RPC plans bill per call; this used to take
/// four to seven.
///
/// `touched`: the events of the transactions that landed since the last read (their
/// debug text). A vault's balance moves only in a program transaction naming its
/// market, so only those markets' vaults are read again and the rest are kept from
/// the last read. None reads every vault (the registry passes, every 75 s, and
/// whenever the feed is down).
pub async fn refresh(state: &Shared, registry: bool, touched: Option<&str>) -> anyhow::Result<()> {
    let snap = client::snapshot(&state.rpc).await?;
    let version = accounts_version(&snap);
    let pairs: Vec<(Pubkey, Pubkey)> = snap.markets.iter().map(|(k, _)| (*k, pda::vault(k))).collect();
    let (kept_vaults, kept_accounts): (HashMap<Pubkey, u64>, HashMap<Pubkey, predicant_sdk::rpc::AccountData>) = match touched {
        Some(text) => {
            let c = state.cache.read().await;
            let keep: Vec<Pubkey> = pairs.iter().filter(|(m, v)| c.vaults.contains_key(v) && !text.contains(&m.to_string())).map(|(_, v)| *v).collect();
            (
                keep.iter().map(|v| (*v, c.vaults[v])).collect(),
                keep.iter().filter_map(|v| c.other_accounts.get(v).map(|a| (*v, a.clone()))).collect(),
            )
        }
        None => Default::default(),
    };
    let vault_keys: Vec<Pubkey> = pairs.iter().map(|(_, v)| *v).filter(|v| !kept_vaults.contains_key(v)).collect();
    let mut keys = vault_keys.clone();
    let feeds = feed_accounts(&snap);
    let feeds_at = keys.len();
    keys.extend(feeds.iter().copied());
    // The operators' wallets ride along in the same read (for the health page).
    let watched = if registry { crate::health::watched_wallets(state) } else { vec![] };
    let wallets_at = keys.len();
    keys.extend(watched.iter().map(|(_, k, _)| *k));
    // The money checks (money.rs) need each market's account, vault and YES and
    // NO supply from one instant, so from one call. They ride along in registry
    // passes, in the room the last 100-key chunk has left, so they never add a
    // call: unsettled markets first, then settled ones in turn. When the read
    // takes more than one call, the vault is read again in that last one.
    let money_with_vault = 1 + keys.len() > crate::money::CHUNK;
    let mint_markets = if registry {
        let rotation = state.cache.read().await.registry_gen as usize;
        crate::money::mint_markets(&snap.markets, 1 + keys.len(), rotation, money_with_vault)
    } else {
        vec![]
    };
    let mints_at = keys.len();
    for (m, yes, no) in &mint_markets {
        keys.extend(crate::money::read_keys(m, yes, no, money_with_vault));
    }
    let mut all = vec![client::CLOCK_SYSVAR];
    all.extend_from_slice(&keys);
    let mut got = Vec::with_capacity(all.len());
    for chunk in all.chunks(100) {
        got.extend(state.rpc.multiple_accounts(chunk).await?);
    }
    let clock = got.remove(0).filter(|a| a.data.len() >= 40).ok_or_else(|| anyhow::anyhow!("no clock"))?;
    let slot = u64::from_le_bytes(clock.data[0..8].try_into().unwrap());
    let ts = i64::from_le_bytes(clock.data[32..40].try_into().unwrap());
    let mut vaults = HashMap::new();
    for (k, a) in vault_keys.iter().zip(got.iter()) {
        let bal = a.as_ref().filter(|a| a.data.len() >= 72).map(|a| u64::from_le_bytes(a.data[64..72].try_into().unwrap()));
        vaults.insert(*k, bal.unwrap_or(0));
    }
    vaults.extend(kept_vaults);
    let per = crate::money::keys_per_market(money_with_vault);
    let money_reads: Vec<MoneyRead> = mint_markets
        .iter()
        .enumerate()
        .filter_map(|(i, (k, _, _))| {
            let at = mints_at + per * i;
            let vault = if money_with_vault { None } else { Some(*vaults.get(&pda::vault(k))?) };
            Some((*k, got.get(at..at + per)?, vault))
        })
        .collect();
    // Witnesses, evidence and sources come from the scan already made, so they
    // are as fresh as the markets (the API serves evidence from here, not from RPC).
    let sol_price = client::sol_feed_account()
        .filter(|f| feeds.first() == Some(f))
        .and_then(|_| got.get(feeds_at).cloned().flatten())
        .and_then(|a| client::sol_price_from(&a.data));
    registry_from(state, &snap, sol_price).await;
    {
        // Raw copies for the localhost RPC endpoint (bots on this machine); the
        // mints only ride along for the money checks and aren't kept fresh.
        let mut other: HashMap<Pubkey, predicant_sdk::rpc::AccountData> =
            keys.iter().zip(got.iter()).take(mints_at).filter_map(|(k, a)| a.clone().map(|a| (*k, a))).collect();
        other.extend(kept_accounts);
        other.insert(client::CLOCK_SYSVAR, clock);
        let mut c = state.cache.write().await;
        c.program_accounts = snap.accounts.iter().cloned().collect();
        c.other_accounts = other;
        c.read_at = Some(Instant::now());
    }
    if registry {
        let wallets = watched
            .iter()
            .enumerate()
            .map(|(i, (label, k, low))| crate::health::Wallet {
                label: label.clone(),
                address: k.to_string(),
                lamports: got.get(wallets_at + i).map(|a| a.as_ref().map(|a| a.lamports).unwrap_or(0)),
                low_lamports: *low,
            })
            .collect();
        state.cache.write().await.wallets = wallets;
    }
    let client::Snapshot { markets, batches, .. } = snap;

    // A market changed when anything in its public view changed (ignoring the slot).
    let mut changed = vec![];
    {
        let mut c = state.cache.write().await;
        c.slot = slot;
        c.chain_ts = ts;
        c.accounts_version = version;
        c.markets = markets.into_iter().collect();
        c.batches = batches;
        c.vaults = vaults;
        if registry {
            // Every vault is read in a registry pass, with the supplies: the money
            // checks compare the two only when they come from the same read.
            c.registry_gen += 1;
            let gen = c.registry_gen;
            for (k, got, vault) in money_reads {
                if let Some(s) = crate::money::from_read(got, vault, gen) {
                    c.supplies.insert(k, s);
                }
            }
        }
        let keys: Vec<Pubkey> = c.markets.keys().copied().collect();
        for k in keys {
            let m = &c.markets[&k];
            let mut v = c.market_view(&k, m, 0);
            v["slot"] = json!(0);
            let fingerprint = v.to_string();
            if c.last_views.get(&k) != Some(&fingerprint) {
                c.last_views.insert(k, fingerprint);
                changed.push(k);
            }
        }
    }
    if !changed.is_empty() {
        let c = state.cache.read().await;
        for k in changed {
            if let Some(m) = c.markets.get(&k) {
                let v = c.market_view(&k, m, slot);
                let _ = state.stream.send(json!({"type": "market", "market": k.to_string(), "slot": slot, "data": v}).to_string());
                if let Some(db) = &state.db {
                    if let Ok(mut d) = to_document(&v) {
                        d.insert("_id", k.to_string());
                        let _ = db
                            .collection::<mongodb::bson::Document>("markets")
                            .replace_one(doc! {"_id": k.to_string()}, d)
                            .upsert(true)
                            .await;
                    }
                }
            }
        }
    }
    Ok(())
}

/// A fingerprint of every program account (address, lamports and data), in a
/// fixed order. Not for security: it only says whether anything changed.
pub fn accounts_version(snap: &client::Snapshot) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut sorted: Vec<&(Pubkey, predicant_sdk::rpc::AccountData)> = snap.accounts.iter().collect();
    sorted.sort_by_key(|(k, _)| *k);
    let mut h = std::collections::hash_map::DefaultHasher::new();
    for (k, a) in sorted {
        k.to_bytes().hash(&mut h);
        a.lamports.hash(&mut h);
        a.data.hash(&mut h);
    }
    h.finish()
}

/// How far behind the newest ingested slot (about five minutes) a pass still looks for signatures
/// it hasn't read: RPC nodes can lag a little, or list one slot's signatures
/// in another order.
const RESCAN_SLOTS: u64 = 750;

/// Ingest program transactions newer than the last one seen (or all of them when `full`).
pub async fn ingest_transactions(state: &Shared, full: bool) -> anyhow::Result<usize> {
    ingest_counted(state, full).await.map(|(n, _)| n)
}

/// Like `ingest_transactions`, also counting the transactions read that the
/// live feed never delivered: (events, such transactions).
pub async fn ingest_counted(state: &Shared, full: bool) -> anyhow::Result<(usize, u64)> {
    let (until, seen) = if full {
        (None, HashMap::new())
    } else {
        let c = state.cache.read().await;
        (c.last_signature.clone(), c.recent_signatures.clone())
    };
    // Page backwards from the newest signature until we reach `until`, or a slot
    // before everything recently read. Stopping only at `until` re-read the
    // whole program history whenever a node listed it differently.
    let floor = if full { None } else { seen.values().max().map(|s| s.saturating_sub(RESCAN_SLOTS)) };
    let mut sigs = vec![];
    let mut before: Option<String> = None;
    'outer: loop {
        let page = state.rpc.signatures_for_address(&PROGRAM_ID, before.as_deref(), 1000).await?;
        if page.is_empty() {
            break;
        }
        for s in &page {
            if Some(&s.signature) == until.as_ref() || floor.is_some_and(|f| s.slot < f) {
                break 'outer;
            }
            if !seen.contains_key(&s.signature) {
                sigs.push(s.clone());
            }
        }
        before = page.last().map(|s| s.signature.clone());
        if page.len() < 1000 {
            break;
        }
    }
    if sigs.is_empty() {
        return Ok((0, 0));
    }
    sigs.reverse();
    let unseen = sigs.iter().filter(|s| state.feed.seen(&s.signature).is_none()).count() as u64;
    let mut n = 0;
    // Record only transactions actually read, so one the RPC node can't serve
    // yet is retried on the next pass instead of skipped.
    let mut read: Vec<(String, u64)> = vec![];
    let mut kept: Vec<crate::txlog::Tx> = vec![];
    for s in sigs {
        if s.err.is_none() {
            let Some(t) = state.rpc.transaction_logs(&s.signature).await? else { break };
            kept.push(crate::txlog::record(&s.signature, t.slot, t.block_time, &t.logs));
            for (i, e) in events::from_logs(&t.logs).into_iter().enumerate() {
                n += 1;
                handle_event(state, &s.signature, i, t.slot, t.block_time, e, !full).await;
            }
        }
        read.push((s.signature.clone(), s.slot));
    }
    if full {
        if !crate::txlog::save_complete(state, kept).await && state.db.is_some() {
            tracing::warn!("the transactions weren't all kept: the next start replays the chain again");
        }
    } else {
        crate::txlog::save(state, kept).await;
    }
    let mut c = state.cache.write().await;
    if let Some((sig, _)) = read.last() {
        c.last_signature = Some(sig.clone());
    }
    c.recent_signatures.extend(read);
    if let Some(newest) = c.recent_signatures.values().max().copied() {
        c.recent_signatures.retain(|_, s| *s + RESCAN_SLOTS >= newest);
    }
    c.indexed_slot = c.slot;
    Ok((n, unseen))
}

/// MongoDB to mirror into: none while restoring from it (it already holds what the replay derives).
fn mirror(state: &Shared) -> Option<&mongodb::Database> {
    state.db.as_ref().filter(|_| !state.restoring.load(std::sync::atomic::Ordering::Relaxed))
}

/// `live` is false while replaying history (at start or in `reindex`): then no
/// extra account reads, since most old batches are closed and their deliveries
/// follow in the replay anyway.
async fn handle_event(state: &Shared, sig: &str, index: usize, slot: u64, ts: Option<i64>, e: Event, live: bool) {
    // A wallet named in an event may hold different tokens now.
    let named = format!("{e:?}");
    state.wallet_cache.touch_named_in(&named);
    state.local_memo.touch_named_in(&named);
    {
        // Keep every event in memory for /v1/stats (the chain replay at start rebuilds it).
        let mut c = state.cache.write().await;
        if c.event_keys.insert((sig.to_string(), index)) {
            c.events.push(crate::state::Indexed { slot, ts, event: e.clone(), signature: sig.to_string() });
        }
    }
    let (market, msg) = match &e {
        Event::BatchCleared(b) => {
            let p = Point {
                market: b.market.to_string(),
                batch_id: b.batch_id,
                slot,
                ts,
                price_yes: b.marginal_yes_e12 as f64 / 1e12,
                price_yes_paid: (b.price_yes_e12 > 0).then(|| b.price_yes_e12 as f64 / 1e12),
                price_no_paid: (b.price_no_e12 > 0).then(|| b.price_no_e12 as f64 / 1e12),
                volume: b.volume,
                filled: b.filled,
                signature: sig.to_string(),
            };
            {
                let mut c = state.cache.write().await;
                let h = c.history.entry(p.market.clone()).or_default();
                if !h.iter().any(|x| x.batch_id == p.batch_id) {
                    h.push(p.clone());
                    h.sort_by_key(|x| x.batch_id);
                }
            }
            update_trades_on_clear(state, b, slot, live).await;
            if let Some(db) = mirror(state) {
                if let Ok(mut d) = to_document(&p) {
                    let id = format!("{}:{}", p.market, p.batch_id);
                    d.insert("_id", id.clone());
                    let _ = db
                        .collection::<mongodb::bson::Document>("history")
                        .replace_one(doc! {"_id": id}, d)
                        .upsert(true)
                        .await;
                }
            }
            (b.market, json!({"type": "batch_cleared", "batch_id": b.batch_id, "price_yes": p.price_yes, "price_yes_paid": p.price_yes_paid, "price_no_paid": p.price_no_paid, "filled": b.filled, "excluded": b.excluded, "volume": b.volume, "keeper": b.keeper.to_string(), "keeper_reward": b.keeper_reward}))
        }
        Event::OrderPlaced(o) => {
            let t = Trade::placed(&o.market.to_string(), o.batch_id, o.index, &o.owner.to_string(), o.side == 1, o.is_buy, o.shares, slot, ts, sig);
            {
                let mut c = state.cache.write().await;
                if c.trades.place(t.clone()) {
                    let _ = state.stream.send(trades::message(&t, &c));
                }
            }
            (o.market, json!({"type": "order_placed", "batch_id": o.batch_id, "index": o.index, "owner": o.owner.to_string(), "side": if o.side == 1 { "yes" } else { "no" }, "action": if o.is_buy { "buy" } else { "sell" }, "shares": o.shares, "close_slot": o.close_slot}))
        }
        Event::Observed(o) => (o.market, json!({"type": "observed", "value": o.value.to_string(), "publish_time": o.publish_time, "by": o.by.to_string(), "replaced": o.replaced, "challenge_end_slot": o.challenge_end_slot})),
        Event::Settled(s) => (s.market, json!({"type": "settled", "outcome": predicant_sdk::outcome_name(s.outcome), "value": s.value.to_string(), "bounty_to": s.bounty_to.to_string(), "bounty": s.bounty})),
        Event::MarketCreated(m) => (m.market, json!({"type": "market_created", "creator": m.creator.to_string()})),
        Event::OrderClaimed(o) => {
            let f = Fill {
                market: o.market.to_string(),
                batch_id: o.batch_id,
                index: o.index,
                owner: o.owner.to_string(),
                side: if o.side == 1 { "yes".into() } else { "no".into() },
                action: if o.is_buy { "buy".into() } else { "sell".into() },
                shares: o.shares,
                amount: o.filled_amount,
                fee: o.fee,
                filled: o.state == 1,
                slot,
                ts,
                signature: sig.to_string(),
            };
            {
                let mut c = state.cache.write().await;
                let v = c.fills.entry(f.market.clone()).or_default();
                if !v.iter().any(|x| x.batch_id == f.batch_id && x.index == f.index) {
                    v.push(f.clone());
                }
                let market = o.market.to_string();
                let owner = o.owner.to_string();
                let claim = trades::Claim {
                    market: &market,
                    batch_id: o.batch_id,
                    index: o.index,
                    trader: &owner,
                    side_yes: o.side == 1,
                    buy: o.is_buy,
                    shares: o.shares,
                    filled: f.filled,
                    amount: o.filled_amount,
                    fee: o.fee,
                    slot,
                    ts,
                    signature: sig,
                };
                if let Some(t) = c.trades.claim(&claim) {
                    let _ = state.stream.send(trades::message(&t, &c));
                }
            }
            if let Some(db) = mirror(state) {
                if let Ok(mut d) = to_document(&f) {
                    let id = format!("{}:{}:{}", f.market, f.batch_id, f.index);
                    d.insert("_id", id.clone());
                    let _ = db.collection::<mongodb::bson::Document>("fills").replace_one(doc! {"_id": id}, d).upsert(true).await;
                }
            }
            (o.market, json!({"type": "order_claimed", "batch_id": o.batch_id, "index": o.index, "owner": o.owner.to_string(), "side": f.side, "action": f.action, "shares": o.shares, "filled": f.filled, "amount": o.filled_amount, "fee": o.fee}))
        }
        Event::Redeemed(r) => (r.market, json!({"type": "redeemed", "owner": r.owner.to_string(), "paid": r.paid})),
        Event::SetsMinted(s) => (s.market, json!({"type": "sets", "owner": s.owner.to_string(), "amount": s.amount, "minted": s.minted})),
        Event::WebProven(w) => (w.market, json!({"type": "web_proven", "url": w.url, "fetched_at": w.fetched_at, "content_sha256": hex::encode(w.content_sha256), "extracted": w.extracted, "signers": addresses(&w.signers), "by": w.by.to_string()})),
        Event::WebChallenged(w) => (w.market, json!({"type": "web_challenged", "challenger": w.challenger.to_string()})),
        Event::WitnessPaid(w) => (w.market, json!({"type": "witness_paid", "address": address_hex(&w.address), "result": w.result, "amount": w.amount})),
        Event::SourceRetraction(r) => (r.market, json!({"type": "source_retraction", "host": r.host, "witness": address_hex(&r.witness)})),
        Event::MarketTagged(t) => {
            {
                let mut c = state.cache.write().await;
                c.tags.insert(t.market, t.tags.clone());
                c.tags_supported = Some(true);
            }
            (t.market, json!({"type": "market_tagged", "tags": t.tags}))
        }
        Event::SourceDisagreement(d) => {
            return broadcast(state, sig, index, slot, ts, json!({"type": "source_disagreement", "host": d.host, "witness_a": address_hex(&d.witness_a), "witness_b": address_hex(&d.witness_b)})).await;
        }
        // Registry events concern no market: broadcast them on their own.
        Event::WitnessRegistered(w) => {
            return broadcast(state, sig, index, slot, ts, json!({"type": "witness_registered", "witness": w.witness.to_string(), "address": address_hex(&w.address), "operator": w.operator.to_string(), "stake": w.stake})).await;
        }
        Event::WitnessSlashed(w) => {
            return broadcast(state, sig, index, slot, ts, json!({"type": "witness_slashed", "witness": w.witness.to_string(), "address": address_hex(&w.address), "reporter": w.reporter.to_string(), "reward": w.reward, "burned": w.burned})).await;
        }
        // Events this gateway doesn't map yet still count as ingested.
        #[allow(unreachable_patterns)]
        _ => return,
    };
    let mut msg = msg;
    msg["market"] = json!(market.to_string());
    broadcast(state, sig, index, slot, ts, msg).await;
}

/// A batch cleared: settle its trade rows. When some orders filled and some
/// didn't, read the batch account once (cache first) for each order's outcome;
/// failing that, the deliveries that follow settle them.
async fn update_trades_on_clear(state: &Shared, b: &predicant::events::BatchCleared, slot: u64, live: bool) {
    let mixed = b.filled > 0 && b.excluded > 0;
    let mut outcomes: Option<Vec<trades::Outcome>> = None;
    if mixed {
        let c = state.cache.read().await;
        outcomes = c
            .batches
            .get(&b.market)
            .and_then(|v| v.iter().find(|(_, x)| x.id == b.batch_id && x.status == predicant_sdk::batch_status::CLEARED))
            .map(|(_, x)| x.orders.iter().map(trades::Outcome::from).collect());
    }
    if mixed && outcomes.is_none() && live {
        if let Ok(Some(a)) = state.rpc.account(&pda::batch(&b.market, b.batch_id)).await {
            outcomes = predicant_sdk::decode_batch(&a.data)
                .filter(|x| x.status == predicant_sdk::batch_status::CLEARED)
                .map(|x| x.orders.iter().map(trades::Outcome::from).collect());
        }
    }
    let clearing = trades::Clearing { price_yes_e12: b.price_yes_e12, price_no_e12: b.price_no_e12, filled: b.filled, excluded: b.excluded, slot };
    let mut c = state.cache.write().await;
    for t in c.trades.clear(&b.market.to_string(), b.batch_id, clearing, outcomes.as_deref()) {
        let _ = state.stream.send(trades::message(&t, &c));
    }
}

fn addresses(v: &[[u8; 20]]) -> Vec<String> {
    v.iter().map(address_hex).collect()
}

/// Stamp an event message with where it came from, mirror it to MongoDB and stream it.
async fn broadcast(state: &Shared, sig: &str, index: usize, slot: u64, ts: Option<i64>, mut msg: serde_json::Value) {
    msg["slot"] = json!(slot);
    msg["ts"] = json!(ts);
    msg["signature"] = json!(sig);
    msg["log_index"] = json!(index);
    if let Some(db) = mirror(state) {
        if let Ok(mut d) = to_document(&msg) {
            let id = format!("{sig}:{index}");
            d.insert("_id", id.clone());
            let _ = db.collection::<mongodb::bson::Document>("events").replace_one(doc! {"_id": id}, d).upsert(true).await;
        }
    }
    let _ = state.stream.send(msg.to_string());
}

/// Replay the transactions kept in MongoDB (txlog.rs) instead of fetching them:
/// the same events in the same order, so the same trades, fills, history and stats.
/// Afterwards only newer transactions are read from the chain. Returns how many
/// transactions were replayed, or None when there was nothing to trust (then the
/// chain is replayed in full).
pub async fn restore(state: &Shared) -> anyhow::Result<Option<usize>> {
    let Some(txs) = crate::txlog::load(state).await? else { return Ok(None) };
    let Some(last) = txs.last() else { return Ok(None) };
    state.restoring.store(true, std::sync::atomic::Ordering::Relaxed);
    for t in &txs {
        for (i, e) in t.data.iter().enumerate().filter_map(|(i, b)| events::decode_b64(b).map(|e| (i, e))) {
            handle_event(state, &t.signature, i, t.slot as u64, t.ts, e, false).await;
        }
    }
    state.restoring.store(false, std::sync::atomic::Ordering::Relaxed);
    let newest = last.slot as u64;
    let mut c = state.cache.write().await;
    c.last_signature = Some(last.signature.clone());
    for t in txs.iter().rev().take_while(|t| t.slot as u64 + RESCAN_SLOTS >= newest) {
        c.recent_signatures.insert(t.signature.clone(), t.slot as u64);
    }
    Ok(Some(txs.len()))
}

/// Load history mirrored in MongoDB (if any) so restarts don't need a full replay.
pub async fn load_from_mongo(state: &Shared) -> anyhow::Result<usize> {
    let Some(db) = &state.db else { return Ok(0) };
    use futures::TryStreamExt;
    let mut cur = db.collection::<Point>("history").find(doc! {}).await?;
    let mut n = 0;
    let mut c = state.cache.write().await;
    while let Some(p) = cur.try_next().await? {
        c.history.entry(p.market.clone()).or_default().push(p);
        n += 1;
    }
    for v in c.history.values_mut() {
        v.sort_by_key(|x| x.batch_id);
        v.dedup_by_key(|x| x.batch_id);
    }
    Ok(n)
}

/// Witness registry, evidence records, source records and the SOL price
/// (for warnings and /v1/stats), on their own (at start; the indexer's passes
/// refresh them from their own scan).
pub async fn refresh_registry(state: &Shared) -> anyhow::Result<()> {
    let snap = client::snapshot(&state.rpc).await?;
    let sol_price = client::sol_price(&state.rpc).await;
    registry_from(state, &snap, sol_price).await;
    Ok(())
}

async fn registry_from(state: &Shared, snap: &client::Snapshot, sol_price: Option<f64>) {
    use anchor_lang::{AccountDeserialize, Discriminator};
    use predicant_sdk::{WebProofRecord, WebSource, Witness};
    let witnesses: Vec<Witness> =
        snap.with_discriminator(Witness::DISCRIMINATOR).filter_map(|(_, a)| predicant_sdk::decode_witness(&a.data)).collect();
    let web_records: Vec<(Pubkey, WebProofRecord)> = snap
        .with_discriminator(WebProofRecord::DISCRIMINATOR)
        .filter_map(|(_, a)| predicant_sdk::decode_web_proof(&a.data).map(|r| (r.market, r)))
        .collect();
    let sources: Vec<WebSource> = snap
        .with_discriminator(WebSource::DISCRIMINATOR)
        .filter_map(|(_, a)| WebSource::try_deserialize(&mut a.data.as_slice()).ok())
        .collect();
    // The collateral mints' freeze authorities (usually one or two mints).
    let mints: Vec<Pubkey> = state.cache.read().await.markets.values().map(|m| m.collateral_mint).collect();
    let freeze = client::mint_freeze_authorities(&state.rpc, &mints).await;
    let mut c = state.cache.write().await;
    c.collateral_freeze.extend(freeze);
    c.witnesses = witnesses;
    c.web_records = web_records;
    c.sources = sources;
    if sol_price.is_some() {
        c.sol_price = sol_price;
    }
    c.registry_loaded = true;
}

/// Events of transactions from the feed, each once (the history check skips them).
/// Run after an account read that started after they arrived, so a clear's batch
/// is in the cache when its event is handled.
pub async fn process_feed(state: &Shared, items: Vec<crate::feed::LogsItem>) -> usize {
    if items.is_empty() {
        return 0;
    }
    // The feed's logs carry no block time; the transaction landed moments ago.
    let now = Some(predicant_sdk::health::unix_now());
    let mut n = 0;
    let mut kept = vec![];
    for it in items {
        if state.cache.read().await.recent_signatures.contains_key(&it.signature) {
            continue;
        }
        if it.err.is_none() {
            kept.push(crate::txlog::record(&it.signature, it.slot, now, &it.logs));
            for (i, e) in events::from_logs(&it.logs).into_iter().enumerate() {
                n += 1;
                handle_event(state, &it.signature, i, it.slot, now, e, true).await;
            }
        }
        state.cache.write().await.recent_signatures.insert(it.signature, it.slot);
    }
    crate::txlog::save(state, kept).await;
    let mut c = state.cache.write().await;
    if let Some(newest) = c.recent_signatures.values().max().copied() {
        c.recent_signatures.retain(|_, s| *s + RESCAN_SLOTS >= newest);
    }
    c.indexed_slot = c.slot;
    n
}

/// With the feed up: accounts are read at most this often while transactions land,
/// at least this often for the clock, and the history checked this often.
const MIN_GAP: Duration = Duration::from_millis(2000);
const BASELINE: Duration = Duration::from_secs(30);
const HISTORY_CHECK: Duration = Duration::from_secs(60);
/// Registry, SOL price and operators' wallets (was every 25 passes of 3 s).
const REGISTRY_EVERY: Duration = Duration::from_secs(75);
/// Transactions landing together are read together.
const SETTLE: Duration = Duration::from_millis(300);

async fn pass(state: &Shared, registry: bool, tag_check: bool, touched: Option<&str>) {
    if registry {
        // Tags; until the program is known to take them, re-read its code every ~10 minutes.
        let check = tag_check && state.cache.read().await.tags_supported != Some(true);
        if let Err(e) = crate::tags::refresh(state, check).await {
            tracing::warn!("tags refresh failed: {e:#}");
        }
    }
    match refresh(state, registry, touched).await {
        Ok(()) => predicant_sdk::health::pass_ok(),
        Err(e) => {
            tracing::warn!("account refresh failed: {e:#}");
            predicant_sdk::health::pass_failed(&format!("{e:#}"));
        }
    }
}

/// The events of successful transactions, as text that names every account they mention.
fn touched_text(items: &[crate::feed::LogsItem]) -> String {
    items.iter().filter(|it| it.err.is_none()).flat_map(|it| events::from_logs(&it.logs)).map(|e| format!("{e:?}")).collect::<Vec<_>>().join("\n")
}

/// `live`: the feed was up all along, so anything found here is something it missed.
async fn check_history(state: &Shared, live: bool) {
    match ingest_counted(state, false).await {
        Ok((_, missed)) if live => {
            state.feed.record_history_check(missed);
            if missed > 0 {
                tracing::warn!("the history check found {missed} transaction(s) the feed missed");
                let text = format!("The minute-by-minute history check found {missed} transaction{} the live feed missed.", if missed == 1 { "" } else { "s" });
                crate::opsevents::record(state, crate::opsevents::Event::gateway("history_catch", "warn", &text, Some(json!({"missed": missed}))));
            }
        }
        Ok(_) => {}
        Err(e) => tracing::warn!("transaction ingest failed: {e:#}"),
    }
}

pub async fn run(state: Shared) {
    let mut tick = 0u64;
    let mut registry_passes = 0u64;
    let mut was_live = false;
    let mut last_read = Instant::now();
    let mut last_history = Instant::now();
    let mut last_registry: Option<Instant> = None;
    loop {
        if !state.feed.is_live() {
            // No feed: poll as before. A pass costs two RPC calls (plus the history
            // read every other pass), every 3 s.
            was_live = false;
            let registry = tick % 25 == 0;
            if registry {
                registry_passes += 1;
            }
            pass(&state, registry, tick % 500 == 0, None).await;
            if tick % 2 == 0 {
                check_history(&state, false).await;
            }
            tick += 1;
            last_read = Instant::now();
            last_history = Instant::now();
            if registry {
                last_registry = Some(Instant::now());
            }
            // Wake early if the feed comes up.
            let _ = tokio::time::timeout(Duration::from_millis(3000), state.feed.notify.notified()).await;
            continue;
        }
        let just_live = !was_live;
        was_live = true;
        let landed = state.feed.has_queued();
        let registry = last_registry.is_none_or(|t| t.elapsed() >= REGISTRY_EVERY);
        if just_live || landed || registry || last_read.elapsed() >= BASELINE {
            if landed && last_read.elapsed() < MIN_GAP {
                tokio::time::sleep(MIN_GAP - last_read.elapsed()).await;
            }
            // What arrived up to here is reflected by the read that follows; anything
            // later stays queued for the next pass.
            let target = state.feed.arrived();
            let items = state.feed.drain();
            if registry {
                registry_passes += 1;
            }
            // Between full reads, only the vaults of markets these transactions name.
            let touched = (!registry && !just_live).then(|| touched_text(&items));
            pass(&state, registry, registry_passes % 8 == 1, touched.as_deref()).await;
            last_read = Instant::now();
            if registry {
                last_registry = Some(Instant::now());
            }
            process_feed(&state, items).await;
            state.feed.mark_covered(target);
        } else {
            // Every arrival counted here and no longer queued was drained before a read
            // (push queues an item before counting it).
            let n = state.feed.arrived();
            if !state.feed.has_queued() {
                state.feed.mark_covered(n);
            }
        }
        // Back from a gap (or every minute): read what the feed may have missed.
        if just_live || last_history.elapsed() >= HISTORY_CHECK {
            check_history(&state, !just_live).await;
            last_history = Instant::now();
        }
        let next = BASELINE.saturating_sub(last_read.elapsed()).min(HISTORY_CHECK.saturating_sub(last_history.elapsed()));
        if tokio::time::timeout(next.max(Duration::from_millis(100)), state.feed.notify.notified()).await.is_ok() {
            tokio::time::sleep(SETTLE).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::MockRpc;

    #[test]
    fn the_accounts_fingerprint_changes_with_any_account_and_not_with_order() {
        let acct = |b: u8| predicant_sdk::rpc::AccountData { lamports: 1, owner: PROGRAM_ID, data: vec![b; 8] };
        let (a, b) = (Pubkey::new_unique(), Pubkey::new_unique());
        let snap = |x: Vec<(Pubkey, predicant_sdk::rpc::AccountData)>| client::Snapshot::from_accounts(x);
        let v = accounts_version(&snap(vec![(a, acct(1)), (b, acct(2))]));
        assert_eq!(v, accounts_version(&snap(vec![(b, acct(2)), (a, acct(1))])));
        assert_ne!(v, accounts_version(&snap(vec![(a, acct(1)), (b, acct(3))])));
        assert_ne!(v, accounts_version(&snap(vec![(a, acct(1))])));
    }

    #[tokio::test]
    async fn an_unreachable_primary_hands_calls_to_the_fallback() {
        let fallback = MockRpc::start(&[("getProgramAccounts", json!([]))]).await;
        // Nothing listens on port 9: every call to the primary fails to connect.
        let rpc = predicant_sdk::rpc::Rpc::new("http://127.0.0.1:9").with_fallback(Some(&fallback.url));
        assert!(rpc.account(&PROGRAM_ID).await.unwrap().is_none());
        assert!(rpc.on_fallback());
        assert_eq!(fallback.count("getAccountInfo"), 1);
        // The fallback has no getProgramAccountsV2: the scan uses the classic call there.
        assert!(rpc.program_accounts(&PROGRAM_ID, &[]).await.unwrap().is_empty());
        assert_eq!((fallback.count("getProgramAccountsV2"), fallback.count("getProgramAccounts")), (1, 1));
        // Without a fallback, the same failure is the caller's.
        assert!(predicant_sdk::rpc::Rpc::new("http://127.0.0.1:9").with_fallback(None).account(&PROGRAM_ID).await.is_err());
    }

    #[tokio::test]
    async fn a_node_that_lists_history_differently_costs_one_read_not_a_replay() {
        // The node doesn't list the last signature read, as a lagging node or a
        // different order within a slot can do: only the one new signature is read.
        let sigs = json!([
            {"signature": "s4", "slot": 1001, "err": null, "blockTime": 4},
            {"signature": "s3", "slot": 1000, "err": null, "blockTime": 3},
            {"signature": "s2", "slot": 999, "err": null, "blockTime": 2},
            {"signature": "s1", "slot": 200, "err": null, "blockTime": 1},
        ]);
        let tx = json!({"slot": 1001, "blockTime": 4, "meta": {"err": null, "logMessages": []}});
        let rpc = MockRpc::start(&[("getSignaturesForAddress", sigs), ("getTransaction", tx)]).await;
        let cfg = crate::state::Config { cluster: "devnet".into(), collateral_mint: None, x402_pay_to: None, x402_price: 0, known: Default::default(), test_keys: Default::default() };
        let st: Shared = std::sync::Arc::new(crate::state::AppState::new(cfg, predicant_sdk::rpc::Rpc::new(&rpc.url), None, 16, None, None));
        {
            let mut c = st.cache.write().await;
            c.last_signature = Some("not-listed".into());
            c.recent_signatures = [("s3".to_string(), 1000), ("s2".to_string(), 999)].into();
        }
        ingest_transactions(&st, false).await.unwrap();
        // s1 is far older than anything recently read: never paged back to.
        assert_eq!(rpc.count("getTransaction"), 1);
        let c = st.cache.read().await;
        assert_eq!(c.last_signature.as_deref(), Some("s4"));
        assert!(c.recent_signatures.contains_key("s4") && c.recent_signatures.contains_key("s3"));
    }
}
