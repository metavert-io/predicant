//! Who holds what, from the gateway's own records: the order book (fills) and
//! the program's events (complete sets, redemptions). No RPC calls.
//!
//! Outcome shares are ordinary tokens, so a wallet can also send them to
//! another wallet; those transfers aren't program events and aren't seen here.
//! A sell order still waiting for its batch counts as held: the shares come
//! back if it is left out.

use std::collections::HashMap;

use anchor_lang::prelude::Pubkey;
use axum::extract::State;
use axum::Json;
use predicant::state::status;
use predicant_sdk::events::Event;
use predicant_sdk::pda;
use serde_json::json;

use crate::api::R;
use crate::state::{Cache, Shared};
use crate::trades::Status;

/// YES and NO shares one wallet holds in one market.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Held {
    pub yes: i128,
    pub no: i128,
}

impl Held {
    pub fn any(&self) -> bool {
        self.yes > 0 || self.no > 0
    }
}

/// Every wallet's shares, by (wallet, market).
pub fn holdings(c: &Cache) -> HashMap<(String, String), Held> {
    holdings_of(c, None)
}

/// Shares by (wallet, market), for one wallet only when `only` is given.
pub fn holdings_of(c: &Cache, only: Option<&Pubkey>) -> HashMap<(String, String), Held> {
    let only_s = only.map(|o| o.to_string());
    let mut out: HashMap<(String, String), Held> = HashMap::new();
    for t in c.trades.rows() {
        if t.status != Status::Filled || only_s.as_ref().is_some_and(|o| *o != t.trader) {
            continue;
        }
        let h = out.entry((t.trader.clone(), t.market.clone())).or_default();
        let n = if t.action == "buy" { t.shares as i128 } else { -(t.shares as i128) };
        if t.side == "yes" {
            h.yes += n;
        } else {
            h.no += n;
        }
    }
    for e in &c.events {
        let (owner, market, yes, no) = match &e.event {
            Event::SetsMinted(x) => {
                let n = if x.minted { x.amount as i128 } else { -(x.amount as i128) };
                (x.owner, x.market, n, n)
            }
            Event::Redeemed(x) => (x.owner, x.market, -(x.yes as i128), -(x.no as i128)),
            _ => continue,
        };
        if only.is_some_and(|o| *o != owner) {
            continue;
        }
        let h = out.entry((owner.to_string(), market.to_string())).or_default();
        h.yes += yes;
        h.no += no;
    }
    out
}

/// Open positions (a wallet holding shares in a market that hasn't settled) and
/// the wallets holding them. Test markets (testmarkets.rs) aren't counted.
pub fn open_positions(c: &Cache) -> (usize, usize) {
    let open: std::collections::HashSet<String> =
        c.markets.iter().filter(|(k, m)| m.status != status::SETTLED && !c.is_test(k)).map(|(k, _)| k.to_string()).collect();
    let mut wallets = std::collections::HashSet::new();
    let mut n = 0;
    for ((owner, market), h) in holdings(c) {
        if h.any() && open.contains(&market) {
            n += 1;
            wallets.insert(owner);
        }
    }
    (n, wallets.len())
}

/// Collateral the markets hold right now (base units), all markets and the unsettled ones,
/// counting only markets in `mint` when one is given. Test markets (testmarkets.rs) aren't counted.
pub fn held_in_markets(c: &Cache, mint: Option<&Pubkey>) -> (u64, u64) {
    let (mut all, mut open) = (0u64, 0u64);
    for (k, m) in &c.markets {
        if mint.is_some_and(|x| *x != m.collateral_mint) || c.is_test(k) {
            continue;
        }
        // The indexer keys balances by the vault account's address, not the market's.
        let v = c.vaults.get(&pda::vault(k)).copied().unwrap_or(0);
        all = all.saturating_add(v);
        if m.status != status::SETTLED {
            open = open.saturating_add(v);
        }
    }
    (all, open)
}

/// GET /v1/totals: open positions and the money in the markets, from the cache.
pub async fn totals(State(st): State<Shared>) -> R {
    let c = st.cache.read().await;
    let (positions, wallets) = open_positions(&c);
    let (held, held_open) = held_in_markets(&c, st.cfg.collateral_mint.as_ref());
    let open_markets = c.markets.iter().filter(|(k, m)| m.status != status::SETTLED && !c.is_test(k)).count();
    Ok(Json(json!({
        "slot": c.slot,
        "open_positions": positions,
        "wallets_with_open_positions": wallets,
        "open_markets": open_markets,
        "held_in_markets": held,
        "held_in_open_markets": held_open,
        "collateral_mint": st.cfg.collateral_mint.map(|m| m.to_string()),
    })))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::Indexed;
    use crate::trades::{Clearing, Trade};
    use predicant::events as ev;

    #[test]
    fn holdings_follow_fills_sets_and_redemptions() {
        let me = Pubkey::new_unique();
        let you = Pubkey::new_unique();
        let m = Pubkey::new_unique();
        let ms = m.to_string();
        let mut c = Cache::default();
        // Batch 0: I buy 10 YES and you buy 5 NO, both filled. Batch 1: I sell 4 YES (filled)
        // and you sell 5 NO (left out, so you keep them). Batch 2: my buy is still placed.
        c.trades.place(Trade::placed(&ms, 0, 0, &me.to_string(), true, true, 10, 1, None, "a"));
        c.trades.place(Trade::placed(&ms, 0, 1, &you.to_string(), false, true, 5, 1, None, "b"));
        c.trades.place(Trade::placed(&ms, 1, 0, &me.to_string(), true, false, 4, 2, None, "c"));
        c.trades.place(Trade::placed(&ms, 1, 1, &you.to_string(), false, false, 5, 2, None, "d"));
        c.trades.place(Trade::placed(&ms, 2, 0, &me.to_string(), true, true, 7, 3, None, "e"));
        let clr = |filled, excluded| Clearing { price_yes_e12: 500_000_000_000, price_no_e12: 500_000_000_000, filled, excluded, slot: 5 };
        c.trades.clear(&ms, 0, clr(2, 0), None);
        c.trades.clear(&ms, 1, clr(1, 1), Some(&[
            crate::trades::Outcome { state: 1, amount: 2, fee: 0 },
            crate::trades::Outcome { state: 2, amount: 0, fee: 0 },
        ]));
        c.events.push(Indexed { slot: 6, ts: None, event: Event::SetsMinted(ev::SetsMinted { market: m, owner: you, amount: 3, minted: true }), signature: "s".into() });
        c.events.push(Indexed { slot: 7, ts: None, event: Event::Redeemed(ev::Redeemed { market: m, owner: you, yes: 3, no: 8, paid: 8 }), signature: "r".into() });
        let h = holdings(&c);
        assert_eq!(h[&(me.to_string(), ms.clone())], Held { yes: 6, no: 0 });
        assert_eq!(h[&(you.to_string(), ms.clone())], Held { yes: 0, no: 0 });
        assert!(!h[&(you.to_string(), ms)].any());
    }

    #[test]
    fn money_in_markets_reads_each_markets_vault() {
        use anchor_lang::{AnchorDeserialize, Space};
        let usdc = Pubkey::new_unique();
        let other = Pubkey::new_unique();
        let market = |mint: Pubkey, st: u8| {
            let zeros = vec![0u8; predicant_sdk::Market::INIT_SPACE + 64];
            let mut m = predicant_sdk::Market::deserialize(&mut &zeros[..]).unwrap();
            m.collateral_mint = mint;
            m.status = st;
            m
        };
        let (open, settled, foreign) = (Pubkey::new_unique(), Pubkey::new_unique(), Pubkey::new_unique());
        let mut c = Cache::default();
        c.markets.insert(open, market(usdc, status::TRADING));
        c.markets.insert(settled, market(usdc, status::SETTLED));
        c.markets.insert(foreign, market(other, status::TRADING));
        c.vaults.insert(pda::vault(&open), 40_000_000);
        c.vaults.insert(pda::vault(&settled), 9_000_000);
        c.vaults.insert(pda::vault(&foreign), 5_000_000);
        // A balance stored under the market's own address is not a vault and isn't counted.
        c.vaults.insert(open, 1);
        assert_eq!(held_in_markets(&c, Some(&usdc)), (49_000_000, 40_000_000));
        assert_eq!(held_in_markets(&c, None), (54_000_000, 45_000_000));
        // A test market's money isn't counted.
        c.test_markets.insert(open);
        assert_eq!(held_in_markets(&c, Some(&usdc)), (9_000_000, 0));
    }
}
