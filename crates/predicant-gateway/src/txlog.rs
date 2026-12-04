//! The program's transactions as the indexer read them (signature, slot, time and
//! the base64 data of their events), mirrored to MongoDB so a restart replays
//! history from there instead of fetching every transaction again: a full replay
//! cost one RPC call per transaction (thousands of credits, and minutes during
//! which the gateway wasn't up). Only transactions newer than the last one kept are
//! read from the chain.
//!
//! Like everything in MongoDB, this is a cache: `reindex` drops it and the next
//! start rebuilds it from the chain. It is trusted only once a full replay has
//! written all of it (the `complete` marker); until then a start replays the chain.

use std::sync::Mutex;

use futures::TryStreamExt;
use mongodb::bson::doc;
use serde::{Deserialize, Serialize};

use crate::state::Shared;

pub const COLLECTION: &str = "transactions";
const META: &str = "meta";
const MARKER: &str = "transactions_complete";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Tx {
    #[serde(rename = "_id")]
    pub signature: String,
    pub slot: i64,
    pub ts: Option<i64>,
    /// Order among transactions of the same slot (the order they were read in).
    pub ord: i64,
    /// Base64 data of each of the program's events, in order.
    pub data: Vec<String>,
}

/// Increasing across calls and restarts (nanoseconds since the epoch, at least one more than the last).
fn next_ord() -> i64 {
    static LAST: Mutex<i64> = Mutex::new(0);
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos() as i64).unwrap_or(0);
    let mut last = LAST.lock().unwrap();
    *last = (*last + 1).max(now);
    *last
}

pub fn record(signature: &str, slot: u64, ts: Option<i64>, logs: &[String]) -> Tx {
    Tx { signature: signature.to_string(), slot: slot as i64, ts, ord: next_ord(), data: predicant_sdk::events::program_data(logs) }
}

/// Keep transactions just read. A transaction already kept is left as it is.
pub async fn save(state: &Shared, txs: Vec<Tx>) {
    let Some(db) = &state.db else { return };
    if txs.is_empty() {
        return;
    }
    // Unordered: a duplicate (already kept) fails alone and the rest are written.
    let Err(e) = db.collection::<Tx>(COLLECTION).insert_many(txs).ordered(false).await else { return };
    if only_duplicates(&e) {
        return;
    }
    // A transaction missing from the middle would be missing from every later replay:
    // the next start replays the chain instead.
    tracing::warn!("couldn't keep a transaction ({e}): the next start replays the chain");
    let _ = db.collection::<mongodb::bson::Document>(META).delete_one(doc! {"_id": MARKER}).await;
}

/// Every failure was "already kept" (duplicate key, code 11000).
pub(crate) fn only_duplicates(e: &mongodb::error::Error) -> bool {
    match e.kind.as_ref() {
        mongodb::error::ErrorKind::InsertMany(m) => {
            m.write_concern_error.is_none() && m.write_errors.as_ref().is_some_and(|w| !w.is_empty() && w.iter().all(|x| x.code == 11000))
        }
        _ => false,
    }
}

/// After a full replay: replace whatever was kept with `txs` and mark it complete.
/// Returns whether it was all written (if not, the next start replays the chain again).
pub async fn save_complete(state: &Shared, txs: Vec<Tx>) -> bool {
    let Some(db) = &state.db else { return false };
    let coll = db.collection::<Tx>(COLLECTION);
    let meta = db.collection::<mongodb::bson::Document>(META);
    if meta.delete_one(doc! {"_id": MARKER}).await.is_err() || coll.delete_many(doc! {}).await.is_err() {
        return false;
    }
    if !txs.is_empty() {
        if let Err(e) = coll.insert_many(txs).await {
            tracing::warn!("couldn't keep the transactions for the next start: {e}");
            return false;
        }
    }
    meta.replace_one(doc! {"_id": MARKER}, doc! {"_id": MARKER, "complete": true}).upsert(true).await.is_ok()
}

/// Everything kept, oldest first, or None when there's nothing trustworthy (no
/// database, or no full replay completed yet).
pub async fn load(state: &Shared) -> anyhow::Result<Option<Vec<Tx>>> {
    let Some(db) = &state.db else { return Ok(None) };
    let complete = db.collection::<mongodb::bson::Document>(META).find_one(doc! {"_id": MARKER}).await?.is_some();
    if !complete {
        return Ok(None);
    }
    let mut cur = db.collection::<Tx>(COLLECTION).find(doc! {}).await?;
    let mut txs = vec![];
    while let Some(t) = cur.try_next().await? {
        txs.push(t);
    }
    txs.sort_by_key(|t| (t.slot, t.ord));
    Ok(Some(txs))
}

/// For `reindex`: forget everything kept.
pub async fn drop_all(db: &mongodb::Database) -> anyhow::Result<()> {
    db.collection::<Tx>(COLLECTION).drop().await?;
    db.collection::<mongodb::bson::Document>(META).delete_one(doc! {"_id": MARKER}).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn order_increases_even_within_one_clock_tick() {
        let a = next_ord();
        let b = next_ord();
        let c = next_ord();
        assert!(a < b && b < c);
    }

    #[test]
    fn keeps_only_this_programs_event_data() {
        let me = predicant_sdk::PROGRAM_ID.to_string();
        let logs = vec![
            format!("Program {me} invoke [1]"),
            "Program log: Instruction: Mint".to_string(),
            "Program data: bm90IGFuIGV2ZW50".to_string(),
            format!("Program {me} success"),
        ];
        let t = record("sig", 9, Some(1), &logs);
        // "not an event" isn't one of the program's events: nothing to keep.
        assert!(t.data.is_empty());
        assert_eq!((t.signature.as_str(), t.slot), ("sig", 9));
    }
}
