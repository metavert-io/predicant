//! Market integrity report: who trades, how concentrated it is, and patterns
//! that look like wash trading. Everything is derived from delivered orders on
//! chain, so anyone can recompute it.

use std::collections::{HashMap, HashSet};

use axum::extract::{Path, State};
use axum::Json;
use serde_json::{json, Value};

use crate::api::{key, ApiError};
use crate::state::{Fill, Shared};

#[derive(Default)]
struct Wallet {
    volume: u64,
    bought: HashMap<String, u64>,
    sold: HashMap<String, u64>,
    batches: HashSet<u64>,
}

pub fn report(fills: &[Fill]) -> Value {
    let filled: Vec<&Fill> = fills.iter().filter(|f| f.filled).collect();
    let mut wallets: HashMap<&str, Wallet> = HashMap::new();
    // owner -> batch -> (side,action) seen, to find same-batch self-crossing
    let mut seen: HashMap<(&str, u64), HashSet<(String, String)>> = HashMap::new();
    let mut total: u64 = 0;
    let mut self_cross_volume: u64 = 0;
    let mut self_cross_wallets: HashSet<&str> = HashSet::new();
    for f in &filled {
        total += f.amount;
        let w = wallets.entry(f.owner.as_str()).or_default();
        w.volume += f.amount;
        w.batches.insert(f.batch_id);
        let side = f.side.clone();
        if f.action == "buy" {
            *w.bought.entry(side.clone()).or_default() += f.shares;
        } else {
            *w.sold.entry(side.clone()).or_default() += f.shares;
        }
        let set = seen.entry((f.owner.as_str(), f.batch_id)).or_default();
        let opposite = (side.clone(), if f.action == "buy" { "sell".to_string() } else { "buy".to_string() });
        if set.contains(&opposite) {
            self_cross_volume += f.amount;
            self_cross_wallets.insert(f.owner.as_str());
        }
        set.insert((side, f.action.clone()));
    }
    // Round trips: shares a wallet both bought and sold on the same side (no net position).
    let mut round_trip_volume: u64 = 0;
    let mut round_trippers = vec![];
    for (owner, w) in &wallets {
        let mut rt = 0u64;
        for (side, b) in &w.bought {
            rt += (*b).min(*w.sold.get(side).unwrap_or(&0));
        }
        if rt > 0 {
            round_trip_volume += rt;
            round_trippers.push(json!({"owner": owner, "round_trip_shares": rt}));
        }
    }
    let mut by_volume: Vec<(&str, u64)> = wallets.iter().map(|(k, w)| (*k, w.volume)).collect();
    by_volume.sort_by_key(|(_, v)| std::cmp::Reverse(*v));
    let top_share = |n: usize| -> f64 {
        if total == 0 {
            return 0.0;
        }
        by_volume.iter().take(n).map(|(_, v)| *v).sum::<u64>() as f64 / total as f64
    };
    let hhi: f64 = if total == 0 {
        0.0
    } else {
        by_volume.iter().map(|(_, v)| (*v as f64 / total as f64).powi(2)).sum()
    };
    let mut flags = vec![];
    if self_cross_volume > 0 {
        flags.push(json!({"kind": "self_cross", "words": "Some wallets bought and sold the same side in the same batch, which moves nothing but volume.", "wallets": self_cross_wallets.len(), "volume": self_cross_volume}));
    }
    if total > 0 && top_share(1) > 0.5 {
        flags.push(json!({"kind": "concentration", "words": "One wallet accounts for more than half of all volume.", "share": top_share(1)}));
    }
    if !round_trippers.is_empty() {
        flags.push(json!({"kind": "round_trips", "words": "Some wallets bought and later sold the same shares; normal for traders, suspicious in bulk.", "wallets": round_trippers.len()}));
    }
    json!({
        "delivered_orders": filled.len(),
        "unique_traders": wallets.len(),
        "volume": total,
        "top1_share": top_share(1),
        "top5_share": top_share(5),
        "hhi": hhi,
        "self_cross_volume": self_cross_volume,
        "round_trip_shares": round_trip_volume,
        "flags": flags,
        "top_traders": by_volume.iter().take(10).map(|(o, v)| json!({"owner": o, "volume": v})).collect::<Vec<_>>(),
        "method": "Computed from delivered orders (OrderClaimed events). Predicant pays no volume rewards, so there is nothing to farm; this report makes any remaining wash trading visible.",
    })
}

pub async fn integrity(State(st): State<Shared>, Path(addr): Path<String>) -> Result<Json<Value>, ApiError> {
    key(&addr)?;
    let c = st.cache.read().await;
    let fills = c.fills.get(&addr).cloned().unwrap_or_default();
    let mut v = report(&fills);
    v["market"] = json!(addr);
    v["slot"] = json!(c.slot);
    Ok(Json(v))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fill(owner: &str, batch: u64, side: &str, action: &str, shares: u64, amount: u64) -> Fill {
        Fill {
            market: "m".into(),
            batch_id: batch,
            index: 0,
            owner: owner.into(),
            side: side.into(),
            action: action.into(),
            shares,
            amount,
            fee: 0,
            filled: true,
            slot: 0,
            ts: None,
            signature: String::new(),
        }
    }

    #[test]
    fn flags_self_crossing_and_concentration() {
        let fills = vec![
            fill("wash", 1, "yes", "buy", 100, 60),
            fill("wash", 1, "yes", "sell", 100, 59),
            fill("alice", 1, "no", "buy", 10, 4),
        ];
        let r = report(&fills);
        assert_eq!(r["unique_traders"], 2);
        assert!(r["self_cross_volume"].as_u64().unwrap() > 0);
        let kinds: Vec<&str> = r["flags"].as_array().unwrap().iter().map(|f| f["kind"].as_str().unwrap()).collect();
        assert!(kinds.contains(&"self_cross") && kinds.contains(&"concentration"));
    }
}
