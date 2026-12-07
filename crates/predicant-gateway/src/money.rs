//! Live money checks: the checks the invariant tests make after every step
//! (crates/predicant-sdk/tests/invariants.rs), made on the chain's live data the
//! indexer already reads.
//!
//! - The vault covers what the market owes: before settlement the larger of
//!   every YES and every NO token that exists or is owed to a filled buy; after
//!   settlement the winning side's, or for INVALID what the INVALID terms pay.
//!   This is the program's own solvency rule (`clear_batch` requires it after
//!   every clear).
//! - Before settlement, the market's own books (`vault_tracked`, version 2
//!   markets) equal the vault's real balance. Less is money missing (critical);
//!   more is someone sending collateral straight to the vault (a warning).
//!
//! Every number a check compares must come from the same instant: a market's
//! account, its vault and its two mints are read together in one
//! `getMultipleAccounts` call of the indexer's registry pass (every 75 s), in
//! the room its last 100-key chunk has left, so they cost no extra call. Mixing
//! reads from different moments makes a solvent market look short: a complete
//! set burned (YES + NO back into collateral, which the swarm's agents do) takes
//! the collateral out of the vault and the tokens out of both supplies at once,
//! so a vault read after the burn against supplies read before it is short by
//! the whole burn. (That is what the checks used to do: supplies from the
//! registry pass, the market and vault from whatever read came last.) A check
//! must still fail on two passes in a row before it's reported.

use std::collections::HashMap;

use anchor_lang::prelude::Pubkey;
use predicant_sdk::rpc::AccountData;
use predicant_sdk::{outcome, status, Market};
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

/// Keys one market's check reads: the market itself, its vault when the read
/// takes more than one call (`with_vault`; otherwise the vault is read in the
/// same call already), then its YES and NO mints.
pub fn keys_per_market(with_vault: bool) -> usize {
    if with_vault {
        4
    } else {
        3
    }
}

/// The markets whose accounts fit in the room the last chunk of a read of
/// `used` keys leaves: opened, unsettled markets first, then settled ones,
/// each list taken from a point that moves on by a whole pass's worth with
/// `rotation` (the registry pass number), so when they don't all fit every
/// unsettled market is checked once every ceil(unsettled / fit) passes.
/// (market, YES mint, NO mint).
pub fn mint_markets(markets: &[(Pubkey, Market)], used: usize, rotation: usize, with_vault: bool) -> Vec<(Pubkey, Pubkey, Pubkey)> {
    let room = (CHUNK - used % CHUNK) % CHUNK;
    let fit = room / keys_per_market(with_vault);
    if fit == 0 {
        return vec![];
    }
    let mut open: Vec<&(Pubkey, Market)> = markets.iter().filter(|(_, m)| m.opened && m.status != status::SETTLED).collect();
    let mut settled: Vec<&(Pubkey, Market)> = markets.iter().filter(|(_, m)| m.opened && m.status == status::SETTLED).collect();
    open.sort_by_key(|(k, _)| *k);
    settled.sort_by_key(|(k, _)| *k);
    let rotate = |v: &mut Vec<&(Pubkey, Market)>| {
        if !v.is_empty() {
            let n = rotation.wrapping_mul(fit) % v.len();
            v.rotate_left(n);
        }
    };
    if open.len() > fit {
        rotate(&mut open);
    }
    rotate(&mut settled);
    open.into_iter().chain(settled).take(fit).map(|(k, m)| (*k, m.yes_mint, m.no_mint)).collect()
}

/// The keys to read for one market's check (see `keys_per_market`).
pub fn read_keys(market: &Pubkey, yes: &Pubkey, no: &Pubkey, with_vault: bool) -> Vec<Pubkey> {
    let mut v = vec![*market];
    if with_vault {
        v.push(predicant_sdk::pda::vault(market));
    }
    v.extend([*yes, *no]);
    v
}

/// One market's money as read in one call: `got` holds what `read_keys` asked
/// for; `vault` is the vault's balance from the same call when it wasn't among
/// them. None when an account is missing or unreadable.
pub fn from_read(got: &[Option<AccountData>], vault: Option<u64>, gen: u64) -> Option<Supplies> {
    let market = predicant_sdk::decode_market(&got.first()?.as_ref()?.data)?;
    let (vault, mints) = match vault {
        Some(v) => (v, got.get(1..3)?),
        None => (token_amount(&got.get(1)?.as_ref()?.data)?, got.get(2..4)?),
    };
    let yes = mint_supply(&mints[0].as_ref()?.data)?;
    let no = mint_supply(&mints[1].as_ref()?.data)?;
    Some(Supplies { yes, no, gen, vault, market: Box::new(market) })
}

/// An SPL token account's balance.
pub fn token_amount(data: &[u8]) -> Option<u64> {
    (data.len() >= 72).then(|| u64::from_le_bytes(data[64..72].try_into().unwrap()))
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

/// Every market read in the latest registry pass, checked on that read alone
/// (never against the market or vault as read since).
pub fn run_checks(c: &Cache) -> Vec<(Pubkey, String, Vec<Failure>)> {
    let mut out = vec![];
    for (k, s) in &c.supplies {
        if s.gen != c.registry_gen {
            continue;
        }
        let fails = check(&s.market, s.vault, s);
        let title = if fails.is_empty() { String::new() } else { crate::watchdog::title(c, k, c.markets.get(k).unwrap_or(&s.market)) };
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
        Supplies { yes, no, gen: 1, vault: 0, market: Box::new(market()) }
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
        // One call (no vault again): three keys a market. 2 keys used: room for 98, 32 markets: all 30 fit.
        assert_eq!(mint_markets(&markets, 2, 0, false).len(), 30);
        // 32 used: room for 68 more, 22 markets.
        assert_eq!(mint_markets(&markets, 32, 0, false).len(), 22);
        // 70 used: room for 10 markets, unsettled first.
        let some = mint_markets(&markets, 70, 0, false);
        assert_eq!(some.len(), 10);
        assert!(some.iter().all(|(k, _, _)| markets.iter().any(|(k2, m)| k2 == k && m.status != status::SETTLED)));
        // ...and the next pass moves on to others: the 20 unsettled markets take two passes of 10.
        let next = mint_markets(&markets, 70, 1, false);
        assert!(next.iter().all(|(k, _, _)| !some.iter().any(|(k2, _, _)| k2 == k)), "a pass moves on by a whole pass");
        let covered: std::collections::HashSet<Pubkey> = some.iter().chain(&next).map(|(k, _, _)| *k).collect();
        assert_eq!(covered.len(), 20, "every unsettled market within ceil(20 / 10) passes");
        // Over one call: the vault is read again with the rest, four keys a market.
        assert_eq!(mint_markets(&markets, 160, 0, true).len(), 10);
        // Exactly full: nothing rides along.
        assert!(mint_markets(&markets, 100, 0, false).is_empty());
        assert!(mint_markets(&markets, 98, 0, false).is_empty(), "two free keys aren't room for a market");
        let (m, y, n) = (Pubkey::new_unique(), Pubkey::new_unique(), Pubkey::new_unique());
        assert_eq!(read_keys(&m, &y, &n, false), vec![m, y, n]);
        assert_eq!(read_keys(&m, &y, &n, true), vec![m, predicant_sdk::pda::vault(&m), y, n]);
        let mut data = vec![0u8; 82];
        data[36..44].copy_from_slice(&1234u64.to_le_bytes());
        assert_eq!(mint_supply(&data), Some(1234));
        assert_eq!(mint_supply(&data[..50]), None);
    }

    fn account(data: Vec<u8>) -> Option<AccountData> {
        Some(AccountData { lamports: 1, owner: Pubkey::default(), data })
    }

    fn market_account(m: &Market) -> Option<AccountData> {
        use anchor_lang::AccountSerialize;
        let mut buf = vec![];
        m.try_serialize(&mut buf).unwrap();
        account(buf)
    }

    fn mint(supply: u64) -> Option<AccountData> {
        let mut d = vec![0u8; 82];
        d[36..44].copy_from_slice(&supply.to_le_bytes());
        account(d)
    }

    fn token(amount: u64) -> Option<AccountData> {
        let mut d = vec![0u8; 165];
        d[64..72].copy_from_slice(&amount.to_le_bytes());
        account(d)
    }

    #[test]
    fn a_read_gives_the_market_its_vault_and_supplies_from_one_call() {
        let mut m = market();
        m.pending_no = 7;
        // The vault already in the same call.
        let s = from_read(&[market_account(&m), mint(100), mint(80)], Some(120), 3).unwrap();
        assert_eq!((s.yes, s.no, s.vault, s.gen, s.market.pending_no), (100, 80, 120, 3, 7));
        // The vault read again with them.
        let s = from_read(&[market_account(&m), token(119), mint(100), mint(80)], None, 4).unwrap();
        assert_eq!((s.yes, s.no, s.vault), (100, 80, 119));
        // A missing account: no check rather than a wrong one.
        assert!(from_read(&[market_account(&m), None, mint(80)], Some(1), 1).is_none());
        assert!(from_read(&[account(vec![1, 2, 3]), mint(1), mint(1)], Some(1), 1).is_none());
    }

    /// The live false alarm of 2026-12-05 09:09 UTC, from the chain's own records:
    /// HE3pu… held 1032.35 in its vault, then an agent burned 163.00 complete sets
    /// (YES + NO back into collateral), leaving 869.35 in the vault and 163.00 fewer
    /// tokens on each side. The old check paired supplies read before the burn
    /// with the vault read after it ("holds 869.35 but owes 1002.16"). Read
    /// together, either side of the burn, the market is solvent.
    #[test]
    fn a_complete_set_burned_between_two_reads_is_not_a_shortfall() {
        const U: u64 = 1_000_000;
        let (yes_before, no_before) = (1_002_157_889u64, 860 * U);
        let (vault_before, burned) = (1_032_345_924u64, 163 * U);
        let mut m = market();
        m.version = 1; // HE3pu… predates the books check
        // Before the burn, read together: covered.
        assert!(check(&m, vault_before, &sup(yes_before, no_before)).is_empty());
        // After it, read together: covered.
        assert!(check(&m, vault_before - burned, &sup(yes_before - burned, no_before - burned)).is_empty());
        // Mixed, as the old check read them: a shortfall that never existed.
        let f = check(&m, vault_before - burned, &sup(yes_before, no_before));
        assert_eq!((f[0].expected, f[0].found), (1_002_157_889, 869_345_924));

        // The checks now take everything from the registry read, never the market
        // or vault the indexer read since.
        let k = Pubkey::new_unique();
        let mut c = Cache { registry_gen: 5, ..Default::default() };
        let mut fresh = m.clone();
        fresh.pending_yes = 0;
        c.markets.insert(k, fresh);
        c.vaults.insert(predicant_sdk::pda::vault(&k), vault_before - burned);
        let read = from_read(&[market_account(&m), mint(yes_before), mint(no_before)], Some(vault_before), 5).unwrap();
        c.supplies.insert(k, read);
        let results = run_checks(&c);
        assert_eq!(results.len(), 1);
        assert!(results[0].2.is_empty(), "{:?}", results[0].2);
        // A read from an older pass isn't checked again.
        c.registry_gen = 6;
        assert!(run_checks(&c).is_empty());
    }

    #[test]
    fn a_real_shortfall_in_one_read_is_still_caught() {
        // The vault short of the larger side, all from one read: critical, and
        // reported once a second pass confirms it.
        let k = Pubkey::new_unique();
        let mut m = market();
        m.pending_yes = 10;
        m.vault_tracked = 105;
        let mut c = Cache { registry_gen: 1, ..Default::default() };
        c.markets.insert(k, m.clone());
        c.supplies.insert(k, from_read(&[market_account(&m), mint(100), mint(50)], Some(105), 1).unwrap());
        let r = run_checks(&c);
        assert_eq!(r[0].2.iter().map(|f| (f.check, f.level, f.expected, f.found)).collect::<Vec<_>>(), vec![("vault_covers", "critical", 110, 105)]);
        let mut ms = MoneyState::default();
        assert!(ms.apply(r.clone()).0.is_empty());
        assert_eq!(ms.apply(r).0.len(), 1);
        // Money taken out of the vault with the books unchanged: both checks fail.
        c.supplies.insert(k, from_read(&[market_account(&m), mint(100), mint(50)], Some(90), 1).unwrap());
        let r = run_checks(&c);
        assert_eq!(r[0].2.iter().map(|f| f.check).collect::<Vec<_>>(), vec!["vault_covers", "vault_books"]);
    }
}
