//! Live money checks: the checks the invariant tests make after every step
//! (crates/predicant-sdk/tests/invariants.rs), made on the chain's live data the
//! indexer already holds.
//!
//! - The vault covers what the market owes: before settlement the larger of
//!   every YES and every NO token that exists or is owed to a filled buy; after
//!   settlement the winning side's, or for INVALID what the INVALID terms pay.
//! - Before settlement, the market's own books (`vault_tracked`, version 2
//!   markets) equal the vault's real balance. Less is money missing (critical);
//!   more is someone sending collateral straight to the vault (a warning).
//!
//! The YES and NO supplies come from the indexer's registry pass (every 75 s),
//! read in the same call as every vault and in the room its last 100-key chunk
//! has left, so they cost no extra call. The program-account scan comes from a
//! call just before, so a transaction landing between the two can make one pass
//! look wrong: a check must fail on two passes in a row before it's reported.

use std::collections::HashMap;

use anchor_lang::prelude::Pubkey;
use predicant_sdk::{outcome, pda, status, Market};
use serde::Serialize;
use serde_json::json;

use crate::state::{Cache, Shared, Supplies};

/// Passes in a row a check must fail before it's an issue.
pub const CONFIRM_PASSES: u32 = 2;
/// Keys one getMultipleAccounts call takes.
pub const CHUNK: usize = 100;

/// An SPL (or Token-2022) mint's supply.
pub fn mint_supply(data: &[u8]) -> Option<u64> {
    // mint_authority: COption<Pubkey> (4 + 32), then supply: u64.
    (data.len() >= 82).then(|| u64::from_le_bytes(data[36..44].try_into().unwrap()))
}

/// The markets whose two mints fit in the room the last chunk of a read of
/// `used` keys leaves: opened, unsettled markets first, then settled ones,
/// each list taken from a point that moves with `rotation` so every market is
/// checked in turn when they don't all fit. (market, YES mint, NO mint).
pub fn mint_markets(markets: &[(Pubkey, Market)], used: usize, rotation: usize) -> Vec<(Pubkey, Pubkey, Pubkey)> {
    let room = (CHUNK - used % CHUNK) % CHUNK;
    let pairs = room / 2;
    if pairs == 0 {
        return vec![];
    }
    let mut open: Vec<&(Pubkey, Market)> = markets.iter().filter(|(_, m)| m.opened && m.status != status::SETTLED).collect();
    let mut settled: Vec<&(Pubkey, Market)> = markets.iter().filter(|(_, m)| m.opened && m.status == status::SETTLED).collect();
    open.sort_by_key(|(k, _)| *k);
    settled.sort_by_key(|(k, _)| *k);
    let rotate = |v: &mut Vec<&(Pubkey, Market)>| {
        if !v.is_empty() {
            let n = rotation % v.len();
            v.rotate_left(n);
        }
    };
    if open.len() > pairs {
        rotate(&mut open);
    }
    rotate(&mut settled);
    open.into_iter().chain(settled).take(pairs).map(|(k, m)| (*k, m.yes_mint, m.no_mint)).collect()
}

/// One failed check.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Failure {
    /// "vault_covers" or "vault_books".
    pub check: &'static str,
    /// "critical" or "warning".
    pub level: &'static str,
    /// What the check expected and found, in base units.
    pub expected: u128,
    pub found: u128,
    /// What it means, without the market's title.
    pub what: String,
}

/// What a market owes in collateral, in base units (the invariant tests' rule).
pub fn owed(m: &Market, s: &Supplies) -> u128 {
    let (ly, ln) = (s.yes as u128 + m.pending_yes as u128, s.no as u128 + m.pending_no as u128);
    if m.status == status::SETTLED {
        match m.outcome {
            outcome::YES => ly,
            outcome::NO => ln,
            outcome::INVALID => predicant::invalid::liability(ly, ln, m.invalid_yes_ppm()),
            _ => ly.max(ln),
        }
    } else {
        ly.max(ln)
    }
}

fn amount(units: u128, decimals: u8) -> String {
    format!("{:.2}", units as f64 / 10f64.powi(decimals as i32))
}

/// The checks for one market, given its vault's balance and supplies read together.
pub fn check(m: &Market, vault: u64, s: &Supplies) -> Vec<Failure> {
    let mut out = vec![];
    let owes = owed(m, s);
    let d = m.collateral_decimals;
    if (vault as u128) < owes {
        let terms = if m.status != status::SETTLED {
            "the larger of its YES and NO tokens"
        } else {
            match m.outcome {
                outcome::YES => "every YES token",
                outcome::NO => "every NO token",
                _ => "what its INVALID terms pay",
            }
        };
        out.push(Failure {
            check: "vault_covers",
            level: "critical",
            expected: owes,
            found: vault as u128,
            what: format!("its vault holds {} but owes {} ({terms}).", amount(vault as u128, d), amount(owes, d)),
        });
    }
    if m.status != status::SETTLED && m.version >= 2 && m.vault_tracked != vault {
        let (level, what) = if vault < m.vault_tracked {
            ("critical", format!("its vault holds {}, less than the {} the market's books say it took in.", amount(vault as u128, d), amount(m.vault_tracked as u128, d)))
        } else {
            ("warning", format!("its vault holds {}, more than the {} the market's books say it took in (someone sent collateral straight to the vault).", amount(vault as u128, d), amount(m.vault_tracked as u128, d)))
        };
        out.push(Failure { check: "vault_books", level, expected: m.vault_tracked as u128, found: vault as u128, what });
    }
    out
}

/// A failure as reported: the market, its title and what failed.
pub type Reported = (Pubkey, String, Failure);

/// The checks' state across passes.
#[derive(Default)]
pub struct MoneyState {
    /// The registry pass last checked.
    pub gen: u64,
    pub checked_ts: Option<i64>,
    pub markets_checked: usize,
    /// Markets on chain whose supplies weren't read in that pass.
    pub markets_unchecked: usize,
    /// Consecutive failing passes by (market, check).
    streaks: HashMap<(Pubkey, &'static str), u32>,
    /// The failures reported (confirmed), with the market's title.
    pub failures: Vec<Reported>,
    /// Failures seen once, waiting for the next pass.
    pub pending: usize,
    /// Checks made since start.
    pub checks_total: u64,
}

impl MoneyState {
    /// Fold in one pass's results: (market, title, failures) for every market
    /// checked. Returns the failures newly confirmed and the ones that cleared.
    pub fn apply(&mut self, results: Vec<(Pubkey, String, Vec<Failure>)>) -> (Vec<Reported>, Vec<Reported>) {
        let checked: std::collections::HashSet<Pubkey> = results.iter().map(|(k, _, _)| *k).collect();
        let mut next: HashMap<(Pubkey, &'static str), u32> = HashMap::new();
        let mut confirmed = vec![];
        for (k, title, fails) in results {
            for f in fails {
                let n = self.streaks.get(&(k, f.check)).copied().unwrap_or(0) + 1;
                next.insert((k, f.check), n);
                if n >= CONFIRM_PASSES {
                    confirmed.push((k, title.clone(), f));
                }
            }
        }
        // A market not checked this pass keeps its streak (and its reported failure).
        for (key, n) in &self.streaks {
            if !checked.contains(&key.0) {
                next.insert(*key, *n);
            }
        }
        let kept: Vec<(Pubkey, String, Failure)> = self.failures.iter().filter(|(k, _, _)| !checked.contains(k)).cloned().collect();
        let opened: Vec<_> = confirmed.iter().filter(|(k, _, f)| !self.failures.iter().any(|(k2, _, f2)| k2 == k && f2.check == f.check)).cloned().collect();
        let cleared: Vec<_> = self
            .failures
            .iter()
            .filter(|(k, _, f)| checked.contains(k) && !confirmed.iter().any(|(k2, _, f2)| k2 == k && f2.check == f.check))
            .cloned()
            .collect();
        self.pending = next.values().filter(|n| **n < CONFIRM_PASSES).count();
        self.streaks = next;
        self.failures = kept.into_iter().chain(confirmed).collect();
        (opened, cleared)
    }
}

/// Every market whose supplies came from the latest registry pass, checked.
pub fn run_checks(c: &Cache) -> Vec<(Pubkey, String, Vec<Failure>)> {
    let mut out = vec![];
    for (k, m) in &c.markets {
        let Some(s) = c.supplies.get(k).filter(|s| s.gen == c.registry_gen) else { continue };
        let Some(vault) = c.vaults.get(&pda::vault(k)).copied() else { continue };
        let fails = check(m, vault, s);
        let title = if fails.is_empty() { String::new() } else { crate::watchdog::title(c, k, m) };
        out.push((*k, title, fails));
    }
    out
}

/// After each registry pass: check, and log failures as they open and close.
pub async fn tick(st: &Shared) {
    let (gen, results, total) = {
        let c = st.cache.read().await;
        if c.registry_gen == 0 || st.monitor.money.lock().unwrap().gen == c.registry_gen {
            return;
        }
        (c.registry_gen, run_checks(&c), c.markets.values().filter(|m| m.opened).count())
    };
    let checked = results.len();
    let (opened, cleared) = {
        let mut ms = st.monitor.money.lock().unwrap();
        ms.gen = gen;
        ms.checked_ts = Some(predicant_sdk::health::unix_now());
        ms.markets_checked = checked;
        ms.markets_unchecked = total.saturating_sub(checked);
        ms.checks_total += checked as u64;
        ms.apply(results)
    };
    for (k, title, f) in opened {
        let level = if f.level == "critical" { "error" } else { "warn" };
        let text = format!("Money check failed for \u{201c}{title}\u{201d}: {}", f.what);
        tracing::warn!("{text}");
        let data = json!({"check": f.check, "expected": f.expected.to_string(), "found": f.found.to_string()});
        crate::opsevents::record(st, crate::opsevents::Event::gateway("money_check_failed", level, &text, Some(data)).market(k));
    }
    for (k, title, f) in cleared {
        let text = format!("The {} money check passes again for \u{201c}{title}\u{201d}.", f.check);
        crate::opsevents::record(st, crate::opsevents::Event::gateway("money_check_cleared", "info", &text, None).market(k));
    }
}

/// The `money_checks` section of `/v1/health/detail`.
pub fn section(st: &Shared) -> serde_json::Value {
    let ms = st.monitor.money.lock().unwrap();
    json!({
        "checked_ts": ms.checked_ts,
        "registry_pass": ms.gen,
        "markets_checked": ms.markets_checked,
        "markets_unchecked": ms.markets_unchecked,
        "checks_total": ms.checks_total,
        "pending": ms.pending,
        "failures": ms.failures.iter().map(|(k, title, f)| json!({
            "market": k.to_string(),
            "title": title,
            "check": f.check,
            "level": f.level,
            "expected": f.expected.to_string(),
            "found": f.found.to_string(),
            "text": format!("\u{201c}{title}\u{201d}: {}", f.what),
        })).collect::<Vec<_>>(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn market() -> Market {
        let mut m = crate::test_support::zeroed_market();
        m.version = 2;
        m.opened = true;
        m.collateral_decimals = 6;
        m
    }

    fn sup(yes: u64, no: u64) -> Supplies {
        Supplies { yes, no, gen: 1 }
    }

    #[test]
    fn before_settlement_the_vault_covers_the_larger_side_and_matches_its_books() {
        let mut m = market();
        m.pending_yes = 5;
        m.vault_tracked = 120;
        // YES 100 + 5 owed to filled buys, NO 80: owes 105.
        assert_eq!(owed(&m, &sup(100, 80)), 105);
        assert!(check(&m, 120, &sup(100, 80)).is_empty());
        let f = check(&m, 104, &sup(100, 80));
        assert_eq!(f.iter().map(|f| (f.check, f.level)).collect::<Vec<_>>(), vec![("vault_covers", "critical"), ("vault_books", "critical")]);
        assert_eq!(f[0].what, "its vault holds 0.00 but owes 0.00 (the larger of its YES and NO tokens).");
        // More than the books: a transfer straight in, a warning only.
        let f = check(&m, 150, &sup(100, 80));
        assert_eq!(f.iter().map(|f| (f.check, f.level)).collect::<Vec<_>>(), vec![("vault_books", "warning")]);
        // Version 1 markets keep no books.
        m.version = 1;
        assert!(check(&m, 150, &sup(100, 80)).is_empty());
    }

    #[test]
    fn after_settlement_the_vault_covers_the_outcome() {
        let mut m = market();
        m.status = status::SETTLED;
        m.vault_tracked = 999; // not compared after settlement
        m.outcome = outcome::NO;
        assert!(check(&m, 80, &sup(100, 80)).is_empty(), "NO won: only NO tokens are owed");
        m.outcome = outcome::YES;
        assert_eq!(check(&m, 80, &sup(100, 80))[0].check, "vault_covers");
        // INVALID at the averaged price: 30% YES pays 0.3·100 + 0.7·80 = 86.
        m.outcome = outcome::INVALID;
        m.price_avg_ts = 1;
        m.invalid_yes_ppm = 300_000;
        assert_eq!(owed(&m, &sup(100, 80)), 86);
        assert!(check(&m, 86, &sup(100, 80)).is_empty());
        assert_eq!(check(&m, 85, &sup(100, 80))[0].expected, 86);
        // Markets from before the average pay half.
        m.price_avg_ts = 0;
        assert_eq!(owed(&m, &sup(100, 80)), 90);
    }

    #[test]
    fn a_failure_is_reported_only_on_the_second_pass_in_a_row() {
        let k = Pubkey::new_unique();
        let other = Pubkey::new_unique();
        let f = check(&{ let mut m = market(); m.vault_tracked = 10; m }, 5, &sup(1, 1));
        assert_eq!(f.len(), 1);
        let mut ms = MoneyState::default();
        let (opened, _) = ms.apply(vec![(k, "M".into(), f.clone()), (other, String::new(), vec![])]);
        assert!(opened.is_empty() && ms.failures.is_empty());
        assert_eq!(ms.pending, 1);
        // A pass that didn't read this market keeps its streak.
        let (opened, _) = ms.apply(vec![(other, String::new(), vec![])]);
        assert!(opened.is_empty());
        let (opened, cleared) = ms.apply(vec![(k, "M".into(), f.clone())]);
        assert_eq!((opened.len(), cleared.len(), ms.failures.len(), ms.pending), (1, 0, 1, 0));
        // Still failing: reported, not reopened.
        let (opened, _) = ms.apply(vec![(k, "M".into(), f)]);
        assert!(opened.is_empty());
        assert_eq!(ms.failures.len(), 1);
        let (opened, cleared) = ms.apply(vec![(k, "M".into(), vec![])]);
        assert_eq!((opened.len(), cleared.len(), ms.failures.len()), (0, 1, 0));
    }

    #[test]
    fn mints_ride_in_the_room_the_last_chunk_leaves() {
        let mk = |settled: bool| {
            let mut m = market();
            m.yes_mint = Pubkey::new_unique();
            m.no_mint = Pubkey::new_unique();
            if settled {
                m.status = status::SETTLED;
            }
            (Pubkey::new_unique(), m)
        };
        let markets: Vec<(Pubkey, Market)> = (0..30).map(|i| mk(i % 3 == 0)).collect();
        // 32 keys used: room for 68 more, 34 markets: all 30 fit.
        assert_eq!(mint_markets(&markets, 32, 0).len(), 30);
        // 80 used: room for 10 markets, unsettled first.
        let some = mint_markets(&markets, 80, 0);
        assert_eq!(some.len(), 10);
        assert!(some.iter().all(|(k, _, _)| markets.iter().any(|(k2, m)| k2 == k && m.status != status::SETTLED)));
        // ...and the next pass moves on to others.
        assert_ne!(mint_markets(&markets, 80, 1)[0].0, some[0].0);
        // Exactly full: nothing rides along.
        assert!(mint_markets(&markets, 100, 0).is_empty());
        assert!(mint_markets(&markets, 99, 0).is_empty(), "one free key isn't room for a pair");
        let mut data = vec![0u8; 82];
        data[36..44].copy_from_slice(&1234u64.to_le_bytes());
        assert_eq!(mint_supply(&data), Some(1234));
        assert_eq!(mint_supply(&data[..50]), None);
    }
}
