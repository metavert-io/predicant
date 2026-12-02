//! Runs every experiment and writes CSVs plus a Markdown digest to `out/`.
//!
//!   cargo run -p predicant-sim --profile server -- [all | props baseline displacement doomed
//!       sandwich creator sets spam race]

use predicant_sim::props::{self, Impl, Mismatch};
use predicant_sim::rng::Rng;
use predicant_sim::strategies::{self as s, f, Audit, Table};
use predicant_sim::*;
use std::fmt::Write as _;
use std::fs;
use std::path::PathBuf;
use std::time::Instant;

const SOL_USD: f64 = 150.0;

fn out_dir() -> PathBuf {
    let d = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("out");
    fs::create_dir_all(&d).unwrap();
    d
}

fn save(t: &Table, digest: &mut String) {
    fs::write(out_dir().join(format!("{}.csv", t.name)), t.csv()).unwrap();
    let _ = writeln!(digest, "\n### {}\n\n{}", t.name, t.md());
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let want = |k: &str| args.is_empty() || args.iter().any(|a| a == k || a == "all");
    let mut digest = String::new();
    let mut audit = Audit::default();
    let mut excl_rates = [0.0f64; 2];

    if want("props") {
        let t0 = Instant::now();
        props_campaign(&mut digest);
        eprintln!("props: {:?}", t0.elapsed());
    }
    if want("baseline") {
        let t0 = Instant::now();
        let (t, rates) = s::baseline(30, 200, &mut audit);
        excl_rates = rates;
        let _ = writeln!(digest, "\nbaseline exclusion rate overall: 1% slippage {:.4}, 5% slippage {:.4}", rates[0], rates[1]);
        save(&t, &mut digest);
        save(&s::slippage_exclusions(&mut audit), &mut digest);
        eprintln!("baseline: {:?}", t0.elapsed());
    }
    if want("displacement") {
        let t0 = Instant::now();
        save(&s::displacement(&mut audit), &mut digest);
        eprintln!("displacement: {:?}", t0.elapsed());
    }
    if want("doomed") {
        let t0 = Instant::now();
        save(&s::doomed_displacement(&mut audit), &mut digest);
        eprintln!("doomed: {:?}", t0.elapsed());
    }
    if want("sandwich") {
        let t0 = Instant::now();
        let (t, gap) = s::sandwich(&mut audit);
        let _ = writeln!(digest, "\nlargest per-share price gap between attacker and victim in the same batch: {gap:.3e}");
        save(&t, &mut digest);
        eprintln!("sandwich: {:?}", t0.elapsed());
    }
    if want("creator") {
        let t0 = Instant::now();
        save(&s::creator_thresholds(&mut audit), &mut digest);
        eprintln!("creator: {:?}", t0.elapsed());
    }
    if want("sets") {
        let t0 = Instant::now();
        save(&s::set_extraction(&mut audit), &mut digest);
        save(&set_before_after(), &mut digest);
        eprintln!("sets: {:?}", t0.elapsed());
    }
    if want("spam") {
        let t0 = Instant::now();
        let mech = s::spam_mechanics(&mut audit);
        save(&mech, &mut digest);
        if excl_rates == [0.0, 0.0] {
            let (_, r) = s::baseline(6, 120, &mut audit);
            excl_rates = r;
        }
        save(&spam_deterrents(excl_rates, &mut audit), &mut digest);
        save(&spam_timeline(), &mut digest);
        save(&reserve_farming(&mut audit), &mut digest);
        eprintln!("spam: {:?}", t0.elapsed());
    }
    if want("race") {
        let t0 = Instant::now();
        save(&s::race_table(&mut audit), &mut digest);
        save(&race_delay(&mut audit), &mut digest);
        save(&race_drift(&mut audit), &mut digest);
        eprintln!("race: {:?}", t0.elapsed());
    }

    let _ = writeln!(
        digest,
        "\n### conservation audit\n\nmarkets {}, batches {}, ledger checks {}, violations {}\n",
        audit.markets,
        audit.batches,
        audit.checks,
        audit.violations.len()
    );
    for v in &audit.violations {
        let _ = writeln!(digest, "- {v}");
    }
    let name = if args.is_empty() || args.iter().any(|a| a == "all") { "tables.md".to_string() } else { format!("tables-{}.md", args.join("-")) };
    fs::write(out_dir().join(&name), &digest).unwrap();
    eprintln!("wrote {}", out_dir().join(name).display());
    eprintln!("audit: {} markets, {} batches, {} checks, {} violations", audit.markets, audit.batches, audit.checks, audit.violations.len());
}

fn props_campaign(digest: &mut String) {
    let mut t = Table::new(
        "props",
        &["impl", "brute_force_cases", "invalid", "not_minimal_subset", "fewer_exclusions_exist", "perm_cases", "perm_failures", "tie_cases", "tie_failures", "set_cases", "set_failures", "codex_profit_fee0", "codex_profit_fee200", "codex_profit_fee700", "gemini_case_price_sum"],
    );
    let n_bf = 20_000;
    let n_perm = 20_000;
    let n_tie = 5_000;
    let n_set = 20_000;
    let mut repros = String::new();
    for imp in [Impl::Legacy, Impl::Current, Impl::Readmit] {
        let mut rng = Rng::new(101);
        let (mut inv, mut nm, mut few) = (0, 0, 0);
        let mut first_nm: Option<props::Case> = None;
        let mut first_few: Option<props::Case> = None;
        for _ in 0..n_bf {
            let n = rng.range(1, 6) as usize;
            let c = props::random_case(&mut rng, n);
            match props::brute_force(imp, &c) {
                None => {}
                Some(Mismatch::Invalid { .. }) => inv += 1,
                Some(Mismatch::NotMinimalSubset { .. }) => {
                    nm += 1;
                    if first_nm.as_ref().is_none_or(|x| c.orders.len() < x.orders.len()) {
                        first_nm = Some(c);
                    }
                }
                Some(Mismatch::FewerExist { .. }) => {
                    few += 1;
                    if first_few.as_ref().is_none_or(|x| c.orders.len() < x.orders.len()) {
                        first_few = Some(c);
                    }
                }
            }
        }
        let mut rng = Rng::new(202);
        let mut perm_fail = 0;
        let mut first_perm: Option<(props::Case, String)> = None;
        for _ in 0..n_perm {
            let n = rng.range(2, 8) as usize;
            let c = props::random_case(&mut rng, n);
            if let Some(e) = props::permutation_check(imp, &c, &mut rng, 4) {
                perm_fail += 1;
                if first_perm.as_ref().is_none_or(|x| c.orders.len() < x.0.orders.len()) {
                    first_perm = Some((c, e));
                }
            }
        }
        let mut rng = Rng::new(303);
        let mut tie_fail = 0;
        let mut first_tie: Option<props::Case> = None;
        for _ in 0..n_tie {
            if let Some(c) = props::tie_check(imp, &mut rng) {
                tie_fail += 1;
                if first_tie.as_ref().is_none_or(|x| c.orders.len() < x.orders.len()) {
                    first_tie = Some(c);
                }
            }
        }
        let mut rng = Rng::new(404);
        let mut set_fail = 0;
        let mut first_set: Option<(props::Case, String)> = None;
        for _ in 0..n_set {
            let n = rng.range(2, 8) as usize;
            let c = props::random_case(&mut rng, n);
            if let Some(e) = props::set_price_check(imp, &c, 2) {
                set_fail += 1;
                if first_set.as_ref().is_none_or(|x| c.orders.len() < x.0.orders.len()) {
                    first_set = Some((c, e));
                }
            }
        }
        let codex: Vec<String> = [0u16, 200, 700].iter().map(|&fee| f(props::set_sale_profit(imp, &props::codex_set_case(fee)) as f64 / DEC as f64, 4)).collect();
        let gem = props::set_case(100, 200, 200, 0);
        let go = props::find(imp, &gem.state, &gem.orders, gem.fee);
        t.push(vec![
            format!("{imp:?}"),
            n_bf.to_string(),
            inv.to_string(),
            nm.to_string(),
            few.to_string(),
            n_perm.to_string(),
            perm_fail.to_string(),
            n_tie.to_string(),
            tie_fail.to_string(),
            n_set.to_string(),
            set_fail.to_string(),
            codex[0].clone(),
            codex[1].clone(),
            codex[2].clone(),
            f((go.py + go.pn) as f64 / 1e12, 6),
        ]);
        // Minimal reproductions.
        let _ = writeln!(repros, "\n#### {imp:?}\n");
        if let Some(c) = first_nm {
            let c = props::shrink(&c, |x| matches!(props::brute_force(imp, x), Some(Mismatch::NotMinimalSubset { .. })));
            let Some(Mismatch::NotMinimalSubset { found, better }) = props::brute_force(imp, &c) else { unreachable!() };
            let _ = writeln!(repros, "not minimal: find_mask leaves out {found:#b}, but leaving out only {better:#b} meets every limit\n```\n{}```", c.describe());
        }
        if let Some(c) = first_few {
            let c = props::shrink(&c, |x| matches!(props::brute_force(imp, x), Some(Mismatch::FewerExist { .. })));
            if let Some(Mismatch::FewerExist { found, better }) = props::brute_force(imp, &c) {
                let _ = writeln!(repros, "fewer exclusions exist: find_mask {found:#b}, valid {better:#b}\n```\n{}```", c.describe());
            }
        }
        if let Some((c, e)) = first_perm {
            let mut r2 = Rng::new(9);
            let c = props::shrink(&c, |x| props::permutation_check(imp, x, &mut Rng::new(9), 24).is_some());
            let e2 = props::permutation_check(imp, &c, &mut r2, 24).unwrap_or(e);
            let _ = writeln!(repros, "permutation: {e2}\n```\n{}```", c.describe());
        }
        if let Some(c) = first_tie {
            let _ = writeln!(repros, "tie split (orders #0 and its copy treated differently)\n```\n{}```", c.describe());
        }
        if let Some((c, e)) = first_set {
            let c = props::shrink(&c, |x| props::set_price_check(imp, x, 2).is_some());
            let e2 = props::set_price_check(imp, &c, 2).unwrap_or(e);
            let _ = writeln!(repros, "complete set: {e2}\n```\n{}```", c.describe());
        }
    }
    save(&t, digest);
    // The doomed-order displacement repro under each implementation.
    let m = Market::new(1000.0, 5000, 200);
    let (_, _, limit) = m.quote(side::YES, true, 10 * DEC, Some(100)).unwrap();
    let c = props::Case { state: m.st, orders: vec![props::order(side::YES, true, 10 * DEC, limit), props::order(side::NO, false, 41 * DEC, 41 * DEC)], fee: 200 };
    let _ = writeln!(repros, "\n#### doomed-order displacement\n```\n{}```", c.describe());
    for imp in [Impl::Legacy, Impl::Current, Impl::Readmit] {
        let _ = writeln!(repros, "- {imp:?}: mask {:#b}", props::find(imp, &c.state, &c.orders, c.fee).mask);
    }
    let _ = writeln!(digest, "\n### minimal reproductions\n{repros}");
}

/// Best complete-set extraction profit before (Shapley split) and after (single price).
fn set_before_after() -> Table {
    let mut t = Table::new("sets_before_after", &["b", "fee_bps", "victim_YES_buy_shares", "legacy_best_sets", "legacy_best_profit_usdc", "current_best_profit_usdc"]);
    for &b in &s::BS {
        for &fee in &s::FEES {
            for &vr in &[0.1, 0.5, 1.0, 2.0, 10.0] {
                let v = (vr * b) as u64;
                let mut best_l = (0u64, 0i128);
                let mut best_c = 0i128;
                for a in s::attack_grid(b, v) {
                    let c = props::set_case(b as u64, v, a / DEC, fee);
                    let pl = props::set_sale_profit(Impl::Legacy, &c);
                    let pc = props::set_sale_profit(Impl::Current, &c);
                    if pl > best_l.1 {
                        best_l = (a / DEC, pl);
                    }
                    best_c = best_c.max(pc);
                }
                t.push(vec![f(b, 0), fee.to_string(), v.to_string(), best_l.0.to_string(), f(best_l.1 as f64 / DEC as f64, 4), f(best_c as f64 / DEC as f64, 4)]);
            }
        }
    }
    t
}

fn spam_deterrents(excl: [f64; 2], audit: &mut Audit) -> Table {
    let mut t = Table::new(
        "spam_deterrents",
        &[
            "fee_bps",
            "deterrent",
            "amount_usdc",
            "tx_fee_sol",
            "attacker_usdc_per_blocked_batch",
            "attacker_usdc_per_hour_10slot_batches",
            "attacker_usdc_per_hour_150slot_batches",
            "creator_attacker_usdc_per_batch",
            "honest_cost_20sh_order_1pct",
            "honest_cost_20sh_order_5pct",
            "honest_cost_1sh_order_5pct",
        ],
    );
    for &fee in &[0u16, 200, 700] {
        // Trading fee on a 1-share and a 20-share order at p = 0.5, b = 1000, from the real code.
        let m = Market::new(1000.0, 5000, fee);
        let fee1 = m.quote(side::YES, true, DEC, Some(0)).unwrap().1 as f64 / DEC as f64;
        let fee20 = m.quote(side::YES, true, 20 * DEC, Some(0)).unwrap().1 as f64 / DEC as f64;
        // Real cost of a self-crossing (filled) spam batch, b = 1000, p = 0.5.
        let (_, cross, _, _) = s::spam_batches(1000.0, 5000, fee, s::Role::Outsider, 10, audit);
        let (_, cross_creator, _, _) = s::spam_batches(1000.0, 5000, fee, s::Role::CreatorKeeper, 10, audit);
        for (name, amounts) in [("none", vec![0.0]), ("placement fee to LP (as built)", vec![0.001, 0.01, 0.05]), ("placement fee burned", vec![0.001, 0.01, 0.05]), ("deposit forfeited if left out", vec![0.001, 0.01, 0.05]), ("minimum fee credited against trading fee", vec![0.001, 0.01, 0.05])] {
            for &a in &amounts {
                for &tx in &[0.000005f64, 0.00002] {
                    let txc = 64.0 * tx * SOL_USD; // place + claim for 32 orders
                    let (excluded, crossing, creator_excl, creator_cross, h1, h5, h1sh) = match name {
                        "none" => (0.0, cross, 0.0, cross_creator, 0.0, 0.0, 0.0),
                        "placement fee to LP (as built)" => (32.0 * a, cross + 32.0 * a, 0.0, cross_creator, a, a, a),
                        "placement fee burned" => (32.0 * a, cross + 32.0 * a, 32.0 * a, cross_creator + 32.0 * a, a, a, a),
                        "deposit forfeited if left out" => (32.0 * a, cross, 32.0 * a, cross_creator, a * excl[0], a * excl[1], a * excl[1]),
                        _ => {
                            let extra = 32.0 * (a - fee1).max(0.0);
                            (
                                32.0 * a,
                                cross + extra,
                                32.0 * a,
                                cross_creator + extra,
                                (a - fee20).max(0.0) * (1.0 - excl[0]) + a * excl[0],
                                (a - fee20).max(0.0) * (1.0 - excl[1]) + a * excl[1],
                                (a - fee1).max(0.0) * (1.0 - excl[1]) + a * excl[1],
                            )
                        }
                    };
                    let per_batch = txc + excluded.min(crossing);
                    let creator = txc + creator_excl.min(creator_cross);
                    t.push(vec![
                        fee.to_string(),
                        name.into(),
                        f(a, 3),
                        f(tx, 6),
                        f(per_batch, 4),
                        f(per_batch * 900.0, 2),
                        f(per_batch * 60.0, 2),
                        f(creator, 4),
                        f(h1, 4),
                        f(h5, 4),
                        f(h1sh, 4),
                    ]);
                }
            }
        }
    }
    t
}

fn spam_timeline() -> Table {
    let mut t = Table::new(
        "spam_timeline",
        &["batch_slots", "capacity_orders_per_s", "honest_orders_per_s", "spam_duty", "mean_delay_s", "p95_delay_s", "blocked_batches_per_h", "sol_per_h_at_5000_lamports", "sol_per_h_at_20000_lamports", "extra_delay_s_per_sol_5000"],
    );
    for &bs in &[10u64, 150] {
        for &rate in &[0.2, 2.0] {
            let (base, _, _) = s::spam_timeline(bs, rate, 0.0, 2.0, 1);
            for &duty in &[0.0, 0.5, 0.9, 0.99] {
                let (mean, p95, blocked) = s::spam_timeline(bs, rate, duty, 2.0, 1);
                let sol5 = blocked * 64.0 * 0.000005;
                let sol20 = blocked * 64.0 * 0.00002;
                let per_sol = if sol5 > 0.0 { (mean - base) * rate * 3600.0 / sol5 } else { 0.0 };
                t.push(vec![bs.to_string(), f(32.0 / (bs as f64 * 0.4), 2), f(rate, 1), f(duty, 2), f(mean, 2), f(p95, 1), f(blocked, 0), f(sol5, 4), f(sol20, 4), f(per_sol, 0)]);
            }
        }
    }
    t
}

fn reserve_farming(audit: &mut Audit) -> Table {
    let mut t = Table::new("reserve_farming", &["fee_bps", "order_fee_usdc", "clear_reward_usdc", "farmer_pnl_per_batch_usdc"]);
    for &fee in &[0u16, 200, 700] {
        for &of in &[0.0, 0.01, 0.05] {
            for &cr in &[0.001, 0.01, 0.05, 0.1] {
                let p = s::reserve_farming(1000.0, fee, usdc(of), usdc(cr), 20, audit);
                t.push(vec![fee.to_string(), f(of, 3), f(cr, 3), f(p, 5)]);
            }
        }
    }
    t
}

fn race_delay(audit: &mut Audit) -> Table {
    let mut t = Table::new("race_delay", &["b", "halt_delay_D_s", "reaction_mean_s", "share_of_events_trader_gets_in", "expected_LP_loss_usdc", "expected_LP_loss_over_b"]);
    for &b in &s::BS {
        let (_, _, loss) = s::race_jump(b, 5000, 200, 1, audit);
        for &d in &[0.0, 0.4, 1.0, 2.0, 5.0, 30.0] {
            for &r in &[0.5, 2.0, 10.0] {
                let share = s::race_delay(d, r, 10, 7, 20_000);
                t.push(vec![f(b, 0), f(d, 1), f(r, 1), f(share, 3), f(share * loss, 2), f(share * loss / b, 4)]);
            }
        }
    }
    t
}

fn race_drift(audit: &mut Audit) -> Table {
    let mut t = Table::new("race_drift", &["b", "fee_bps", "LP_PnL_mean_trading_during_event", "se", "LP_PnL_over_b", "LP_fee_income", "arbitrageur_pnl", "LP_PnL_if_closed_at_start", "entropy_bound_b_ln2"]);
    for &b in &s::BS {
        for &fee in &s::FEES {
            let mut lp = Vec::new();
            let mut fees = Vec::new();
            let mut arb = Vec::new();
            for seed in 0..20 {
                let (l, fe, a) = s::race_drift(b, fee, 5000, 3600.0, 10, true, 500 + seed, audit);
                lp.push(l);
                fees.push(fe);
                arb.push(a);
            }
            t.push(vec![
                f(b, 0),
                fee.to_string(),
                f(s::mean(&lp), 2),
                f(s::se(&lp), 2),
                f(s::mean(&lp) / b, 4),
                f(s::mean(&fees), 2),
                f(s::mean(&arb), 2),
                "0.00".into(),
                f(-b * std::f64::consts::LN_2, 2),
            ]);
        }
    }
    t
}
