//! What each registered witness has earned and what it backs now, for
//! /v1/witnesses. Everything here is derived from indexed program events
//! (`WitnessPaid`, `WitnessRegistered`) and cached Market accounts and vault
//! balances, so it rebuilds from the chain like the rest of the cache.
//!
//! - Earned: the sum of `WitnessPaid.amount` for the witness, per collateral
//!   mint (the paying market's), with the count of paid readings, the markets
//!   that paid and the first and last payment's block time.
//! - Backing: markets whose rule lists the witness (web-proof sources or a
//!   price market's opening checks) and that are not settled yet, with the
//!   collateral in the web markets' vaults (a price market's witnesses only
//!   check volume and the opening price; Pyth decides its result).

use std::collections::{BTreeMap, BTreeSet, HashMap};

use anchor_lang::prelude::Pubkey;
use predicant_sdk::events::Event;
use predicant_sdk::{pda, status, Market, Rule};
use serde_json::{json, Value};

use crate::state::{Cache, Indexed};

/// An amount of one collateral token (base units).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Amount {
    pub decimals: u8,
    pub amount: u64,
}

#[derive(Clone, Debug, Default)]
pub struct Payoff {
    /// Fees received, per collateral mint (None: the paying market is no longer cached).
    pub earned: BTreeMap<Option<Pubkey>, Amount>,
    pub paid_readings: u64,
    /// Paid readings by result: holds, does_not_hold, malformed, fetch_failed.
    pub by_result: [u64; 4],
    pub markets_paid: BTreeSet<Pubkey>,
    pub first_paid_ts: Option<i64>,
    pub last_paid_ts: Option<i64>,
    /// Unsettled markets listing it, split by kind.
    pub backing_web: BTreeSet<Pubkey>,
    pub backing_price: BTreeSet<Pubkey>,
    /// Collateral in the web markets' vaults, per mint.
    pub at_stake: BTreeMap<Pubkey, Amount>,
    /// Block time of its registration (its latest WitnessRegistered event).
    pub registered_ts: Option<i64>,
}

fn listed(m: &Market) -> Option<(&[[u8; 20]], bool)> {
    match &m.rule {
        Rule::WebProof { witnesses, .. } => Some((witnesses.as_slice(), true)),
        Rule::PythPrice { witnesses, .. } => Some((witnesses.as_slice(), false)),
        _ => None,
    }
}

/// Every witness's payoff, keyed by its 0x address, from the cached markets,
/// vault balances and indexed events. Addresses with no record are absent.
pub fn compute(markets: &HashMap<Pubkey, Market>, vaults: &HashMap<Pubkey, u64>, events: &[Indexed]) -> HashMap<[u8; 20], Payoff> {
    // A payment from a market the cache can't read (older devnet accounts in a
    // retired layout) counts in the collateral every cached market uses, when
    // they all use one; otherwise it stays under an unknown mint.
    let mut mints = markets.values().map(|m| (m.collateral_mint, m.collateral_decimals));
    let only = mints.next().filter(|first| mints.all(|m| m == *first));
    let mut out: HashMap<[u8; 20], Payoff> = HashMap::new();
    for e in events {
        match &e.event {
            Event::WitnessPaid(x) => {
                let p = out.entry(x.address).or_default();
                let m = markets.get(&x.market);
                let (mint, decimals) = match m {
                    Some(m) => (Some(m.collateral_mint), m.collateral_decimals),
                    None => only.map_or((None, 0), |(k, d)| (Some(k), d)),
                };
                let slot = p.earned.entry(mint).or_insert(Amount { decimals, amount: 0 });
                slot.amount = slot.amount.saturating_add(x.amount);
                p.paid_readings += 1;
                if (1..=4).contains(&x.result) {
                    p.by_result[x.result as usize - 1] += 1;
                }
                p.markets_paid.insert(x.market);
                if let Some(ts) = e.ts {
                    p.first_paid_ts = Some(p.first_paid_ts.map_or(ts, |t| t.min(ts)));
                    p.last_paid_ts = Some(p.last_paid_ts.map_or(ts, |t| t.max(ts)));
                }
            }
            Event::WitnessRegistered(x) => {
                if let Some(ts) = e.ts {
                    out.entry(x.address).or_default().registered_ts = Some(ts);
                }
            }
            _ => {}
        }
    }
    for (k, m) in markets {
        if m.status == status::SETTLED {
            continue;
        }
        let Some((ws, web)) = listed(m) else { continue };
        let vault = vaults.get(&pda::vault(k)).copied().unwrap_or(0);
        for a in ws {
            let p = out.entry(*a).or_default();
            if !web {
                // A price market's witnesses only check volume and the opening
                // price; Pyth decides it, so its money isn't counted as theirs.
                p.backing_price.insert(*k);
                continue;
            }
            p.backing_web.insert(*k);
            let s = p.at_stake.entry(m.collateral_mint).or_insert(Amount { decimals: m.collateral_decimals, amount: 0 });
            s.amount = s.amount.saturating_add(vault);
        }
    }
    out
}

/// The payoffs of every witness in the cache.
pub fn from_cache(c: &Cache) -> HashMap<[u8; 20], Payoff> {
    compute(&c.markets, &c.vaults, &c.events)
}

fn amounts_json<K: std::fmt::Display>(m: impl Iterator<Item = (Option<K>, Amount)>) -> Value {
    let mut rows: Vec<(Option<String>, Amount)> = m.map(|(k, a)| (k.map(|k| k.to_string()), a)).collect();
    rows.sort_by(|a, b| b.1.amount.cmp(&a.1.amount));
    Value::from(rows.into_iter().map(|(mint, a)| json!({"mint": mint, "decimals": a.decimals, "amount": a.amount})).collect::<Vec<_>>())
}

/// The `payoff` object of a Witness view (docs/API.md).
pub fn payoff_json(p: Option<&Payoff>) -> Value {
    let empty = Payoff::default();
    let p = p.unwrap_or(&empty);
    let backing: Vec<String> = p.backing_web.iter().chain(p.backing_price.iter()).map(|k| k.to_string()).collect();
    json!({
        "earned": amounts_json(p.earned.iter().map(|(k, a)| (*k, *a))),
        "paid_readings": p.paid_readings,
        "paid_by_result": {
            "holds": p.by_result[0],
            "does_not_hold": p.by_result[1],
            "malformed": p.by_result[2],
            "fetch_failed": p.by_result[3],
        },
        "markets_paid": p.markets_paid.len(),
        "first_paid_ts": p.first_paid_ts,
        "last_paid_ts": p.last_paid_ts,
        "backing": {
            "markets": backing.len(),
            "web_markets": p.backing_web.len(),
            "price_markets": p.backing_price.len(),
            "addresses": backing,
            "at_stake": amounts_json(p.at_stake.iter().map(|(k, a)| (Some(*k), *a))),
        },
        "registered_ts": p.registered_ts,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use anchor_lang::{AnchorDeserialize, Space};
    use predicant::events as ev;
    use predicant_sdk::web_result;

    fn pk(b: u8) -> Pubkey {
        Pubkey::new_from_array([b; 32])
    }

    fn market(web: bool, witnesses: Vec<[u8; 20]>, mint: Pubkey) -> Market {
        let zeros = vec![0u8; Market::INIT_SPACE + 64];
        let mut m = Market::deserialize(&mut &zeros[..]).unwrap();
        m.collateral_mint = mint;
        m.collateral_decimals = 6;
        m.rule = if web {
            Rule::WebProof {
                sources: vec![predicant_sdk::SourceSpec { url: "https://a.example/x".into(), check: predicant_sdk::WebCheck::TextContains { text: "Final".into(), marker: "Box".into(), visible: true, case_insensitive: false } }],
                sources_needed: 1,
                witnesses,
                threshold: 3,
                max_age_secs: 300,
                grace_secs: 3600,
                mode: predicant_sdk::WebMode::FinalResult,
                observe_after: 0,
            }
        } else {
            Rule::PythPrice { feed_id: [0; 32], expo: -8, mint: pk(90), test: predicant_sdk::PriceTest::Move { bps: 100 }, witnesses, threshold: 3, max_conf_bps: 100, max_delay_secs: 120 }
        };
        m
    }

    fn ev(slot: u64, ts: Option<i64>, e: Event) -> Indexed {
        Indexed { slot, ts, event: e, signature: String::new() }
    }

    fn paid(m: Pubkey, a: u8, result: u8, amount: u64) -> Event {
        Event::WitnessPaid(ev::WitnessPaid { market: m, address: [a; 20], result, amount })
    }

    #[test]
    fn sums_fees_and_counts_backing_from_events_and_accounts() {
        let usdc = pk(77);
        let ws = vec![[1; 20], [2; 20], [3; 20], [4; 20]];
        let (settled, open_web, open_price) = (pk(10), pk(11), pk(12));
        let mut markets = HashMap::new();
        let mut s = market(true, ws.clone(), usdc);
        s.status = status::SETTLED;
        markets.insert(settled, s);
        markets.insert(open_web, market(true, ws.clone(), usdc));
        markets.insert(open_price, market(false, ws[..3].to_vec(), usdc));
        let vaults = HashMap::from([(pda::vault(&settled), 9_000_000), (pda::vault(&open_web), 40_000_000), (pda::vault(&open_price), 10_000_000)]);
        let events = vec![
            ev(1, Some(100), Event::WitnessRegistered(ev::WitnessRegistered { witness: pk(1), address: [1; 20], operator: pk(2), stake: 1_000_000_000 })),
            ev(5, Some(500), paid(settled, 1, web_result::HOLDS, 250_000)),
            ev(6, Some(600), paid(settled, 4, web_result::FETCH_FAILED, 250_000)),
            ev(7, None, paid(open_web, 1, web_result::DOES_NOT_HOLD, 250_000)),
            // A market the cache can't read: counted in the one collateral every cached market uses.
            ev(8, Some(800), paid(pk(13), 1, web_result::HOLDS, 100_000)),
        ];
        let all = compute(&markets, &vaults, &events);

        let w1 = &all[&[1; 20]];
        assert_eq!(w1.paid_readings, 3);
        assert_eq!(w1.markets_paid.len(), 3);
        assert_eq!(w1.by_result, [2, 1, 0, 0]);
        assert_eq!(w1.earned[&Some(usdc)], Amount { decimals: 6, amount: 600_000 });
        assert!(!w1.earned.contains_key(&None));
        assert_eq!((w1.first_paid_ts, w1.last_paid_ts), (Some(500), Some(800)), "an event with no block time doesn't move them");
        assert_eq!(w1.registered_ts, Some(100));
        // Backs the open web market and the open price market, not the settled one.
        assert_eq!((w1.backing_web.len(), w1.backing_price.len()), (1, 1));
        assert_eq!(w1.at_stake[&usdc].amount, 40_000_000, "only the web market's money");

        // Witness 4 is not in the price market: backs one market, paid once for a failed fetch.
        let w4 = &all[&[4; 20]];
        assert_eq!((w4.backing_web.len(), w4.backing_price.len(), w4.at_stake[&usdc].amount), (1, 0, 40_000_000));
        assert_eq!(w4.by_result, [0, 0, 0, 1]);

        let v = payoff_json(Some(w1));
        assert_eq!(v["earned"], json!([{"mint": usdc.to_string(), "decimals": 6, "amount": 600_000}]));

        // With two collaterals in the cache, an unreadable market's payment stays under an unknown mint.
        markets.insert(pk(14), market(true, ws.clone(), pk(78)));
        let mixed = compute(&markets, &vaults, &events);
        assert_eq!(mixed[&[1; 20]].earned[&None].amount, 100_000);
        assert_eq!(v["paid_readings"], 3);
        assert_eq!(v["paid_by_result"]["does_not_hold"], 1);
        assert_eq!(v["backing"]["markets"], 2);
        assert_eq!(v["backing"]["addresses"].as_array().unwrap().len(), 2);
        assert_eq!(v["backing"]["at_stake"][0]["amount"], 40_000_000);
        assert_eq!(v["first_paid_ts"], 500);

        // No record at all: zeros and nulls, never missing fields.
        let v = payoff_json(None);
        assert_eq!(v["earned"], json!([]));
        assert_eq!(v["paid_readings"], 0);
        assert_eq!(v["first_paid_ts"], Value::Null);
        assert_eq!(v["backing"]["at_stake"], json!([]));
    }
}
