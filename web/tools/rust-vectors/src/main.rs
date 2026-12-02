use anchor_lang::prelude::Pubkey;
use predicant::clearing;
use predicant::lmsr::{self, Fx};
use predicant::state::*;
use serde_json::{json, Value};
use std::str::FromStr;

fn f(x: Fx) -> f64 {
    x.to_num::<f64>()
}

fn order(side: u8, is_buy: bool, shares: u64, limit: u64) -> Order {
    Order { owner: Pubkey::default(), side, is_buy, shares, limit, state: order_state::PENDING, amount: 0, fee: 0 }
}

// Same as predicant-sdk quote::quote, without needing a full Market account.
fn quote(state: &lmsr::State, pending: &[Order], fee_bps: u16, side: u8, is_buy: bool, shares: u64, slippage_bps: u16) -> Value {
    let mut orders: Vec<Order> = pending.to_vec();
    orders.push(order(side, is_buy, shares, if is_buy { u64::MAX / 4 } else { 0 }));
    let (mask, c) = clearing::find_mask(state, &orders, fee_bps);
    let me = orders.len() - 1;
    if mask & (1 << me) != 0 {
        return Value::Null;
    }
    let fl = c.fills[me];
    let after = f(lmsr::price_yes(&state.shifted(c.d_yes, c.d_no)));
    let slip = |x: u64, up: bool| {
        let d = (x as u128 * slippage_bps as u128 / 10_000) as u64;
        if up { x.saturating_add(d) } else { x.saturating_sub(d) }
    };
    let lim = if is_buy { slip(fl.amount + fl.fee, true) } else { slip(fl.amount.saturating_sub(fl.fee), false) };
    json!({"side": side, "is_buy": is_buy, "shares": shares, "amount": fl.amount, "fee": fl.fee,
           "avg_price": fl.amount as f64 / shares as f64, "price_yes_after": after, "suggested_limit": lim,
           "price_yes_e12": c.price_yes.e12(), "price_no_e12": c.price_no.e12(), "mask": mask})
}

// Same as predicant-sdk quote::shares_for_budget.
fn budget(state: &lmsr::State, pending: &[Order], fee_bps: u16, side: u8, budget: u64, slippage_bps: u16) -> Value {
    let target = (budget as u128 * 10_000 / (10_000 + slippage_bps as u128)) as u64;
    let cost = |n: u64| -> Option<u64> {
        let q = quote(state, pending, fee_bps, side, true, n, 0);
        if q.is_null() { None } else { Some(q["amount"].as_u64().unwrap() + q["fee"].as_u64().unwrap()) }
    };
    let mut hi = target.max(1);
    for _ in 0..40 {
        match cost(hi) {
            Some(c) if c <= target => hi = hi.saturating_mul(2),
            _ => break,
        }
    }
    let mut lo = 0u64;
    let mut best = 0u64;
    for _ in 0..64 {
        if lo >= hi {
            break;
        }
        let mid = lo + (hi - lo).div_ceil(2);
        match cost(mid) {
            Some(c) if c <= target => {
                lo = mid;
                best = mid;
            }
            _ => hi = mid - 1,
        }
    }
    json!({"budget": budget, "slippage_bps": slippage_bps, "side": side, "shares": best, "cost": cost(best)})
}

fn main() {
    let sol_feed = hex::decode("ef0d8b6fda2ceba41da15d4095d1da392a0d2f8ed0c6c7bc0f4cfac8c280b56d").unwrap();
    let mut feed_id = [0u8; 32];
    feed_id.copy_from_slice(&sol_feed);
    let mint = Pubkey::from_str("4zMMC9srt5Ri5X14GAgXhaHii3GnPAEERYPJgZJDncDU").unwrap();
    let acct = Pubkey::from_str("7UVimffxr9ow1uXYxsr4LHAcV58mLzhmwaeKvJ1pjLiE").unwrap();
    let creator = Pubkey::from_str("9WzDXwBbmkg8ZTbNMqUxvQRAyrZzDsGYdLVL9zYtAWWM").unwrap();
    let specs = vec![
        ("pyth", EventSpec { version: 1, rule: Rule::PythPrice { feed_id, cmp: Cmp::Gte, threshold: 8_000_000_000, expo: -8, max_conf_bps: 100, max_delay_secs: 60 }, close_ts: 1_796_000_000 }),
        ("pyth_lt", EventSpec { version: 1, rule: Rule::PythPrice { feed_id, cmp: Cmp::Lt, threshold: -123, expo: -2, max_conf_bps: 250, max_delay_secs: 3600 }, close_ts: 1_765_000_123 }),
        ("supply", EventSpec { version: 1, rule: Rule::TokenSupply { mint, cmp: Cmp::Gt, threshold: 1_000_000_000_000 }, close_ts: 1_800_000_000 }),
        ("balance", EventSpec { version: 1, rule: Rule::TokenBalance { account: acct, cmp: Cmp::Gte, threshold: 10_000_000_000 }, close_ts: 1_797_000_000 }),
        ("question", EventSpec { version: 1, rule: Rule::Question { text: "Will the Solana Foundation announce the hackathon winners before 2027-01-15?".into(), source: "solana.org/news".into(), proposal_bond: 20_000_000 }, close_ts: 1_798_000_000 }),
        ("question_utf8", EventSpec { version: 1, rule: Rule::Question { text: "Café ≥ 3 ☕?".into(), source: "".into(), proposal_bond: 1 }, close_ts: 1_798_000_001 }),
    ];
    let mut ev = serde_json::Map::new();
    for (name, s) in &specs {
        let bytes = anchor_lang::prelude::borsh::to_vec(s).unwrap();
        let id = s.event_id();
        let (market, _) = Pubkey::find_program_address(&[b"market", &id, creator.as_ref()], &predicant::ID);
        let (batch3, _) = Pubkey::find_program_address(&[b"batch", market.as_ref(), &3u64.to_le_bytes()], &predicant::ID);
        let (yes, _) = Pubkey::find_program_address(&[b"yes", market.as_ref()], &predicant::ID);
        let (bond1, _) = Pubkey::find_program_address(&[b"bond", market.as_ref(), &[1u8]], &predicant::ID);
        let (vote, _) = Pubkey::find_program_address(&[b"vote", market.as_ref(), creator.as_ref()], &predicant::ID);
        ev.insert(name.to_string(), json!({"borsh": hex::encode(&bytes), "event_id": hex::encode(id),
            "market": market.to_string(), "batch3": batch3.to_string(), "yes_mint": yes.to_string(),
            "bond1": bond1.to_string(), "vote": vote.to_string()}));
    }

    // LMSR
    let mut costs = vec![];
    for (qy, qn, b) in [(0i128, 0i128, 100_000_000u64), (5_000_000_000, 0, 1_000_000_000), (0, 3_000_000_000, 1_000_000_000), (-2_000_000_000, 7_000_000_000, 1_000_000_000), (69_314_718, 0, 100_000_000), (123_456_789, 98_765_432, 50_000_000)] {
        let s = lmsr::State { q_yes: qy, q_no: qn, b };
        costs.push(json!({"q_yes": qy.to_string(), "q_no": qn.to_string(), "b": b, "cost": f(lmsr::cost(&s)), "price_yes": f(lmsr::price_yes(&s))}));
    }
    let mut openings = vec![];
    for (b, bps) in [(100_000_000u64, 5000u16), (100_000_000, 7300), (100_000_000, 2500), (50_000_000, 100), (1_000_000_000, 9900), (250_000_000, 6200)] {
        let (qy, qn, sub) = lmsr::opening(b, bps);
        openings.push(json!({"b": b, "bps": bps, "q_yes": qy.to_string(), "q_no": qn.to_string(), "subsidy": sub}));
    }
    let mut splits = vec![];
    for (qy, qn, b, dy, dn) in [(0i128, 0i128, 50_000_000u64, 20_000_000i128, 20_000_000i128), (0, 0, 50_000_000, 30_000_000, -10_000_000), (99_000_000, 0, 100_000_000, 15_000_000, 0), (0, 40_000_000, 100_000_000, -5_000_000, 12_000_000)] {
        let s = lmsr::State { q_yes: qy, q_no: qn, b };
        let sp = lmsr::split(&s, dy, dn);
        splits.push(json!({"q_yes": qy.to_string(), "q_no": qn.to_string(), "b": b, "d_yes": dy.to_string(), "d_no": dn.to_string(),
            "yes": f(sp.yes), "no": f(sp.no), "price_yes_after": f(sp.price_yes_after), "mid_price_yes": f(sp.mid_price_yes)}));
    }

    // Clearing and quotes
    let (qy, qn, _) = lmsr::opening(100_000_000, 6200);
    let st = lmsr::State { q_yes: qy, q_no: qn, b: 100_000_000 };
    let pending = vec![order(side::YES, true, 10_000_000, 9_000_000), order(side::NO, true, 4_000_000, 2_000_000), order(side::YES, false, 2_000_000, 1_000_000)];
    let mut quotes = vec![];
    for (sd, buy, sh, slip) in [(side::YES, true, 25_000_000u64, 100u16), (side::NO, true, 25_000_000, 200), (side::YES, false, 3_000_000, 100), (side::NO, false, 1_000_000, 0)] {
        quotes.push(json!({"side": sd, "is_buy": buy, "shares": sh, "slippage_bps": slip, "with_pending": quote(&st, &pending, 100, sd, buy, sh, slip), "alone": quote(&st, &[], 100, sd, buy, sh, slip)}));
    }
    let strict = vec![
        order(side::YES, true, 20_000_000, 20_000_000),
        order(side::YES, true, 20_000_000, 9_000_000),
        order(side::YES, true, 20_000_000, 20_000_000),
    ];
    let (mask, c) = clearing::find_mask(&lmsr::State { q_yes: 0, q_no: 0, b: 50_000_000 }, &strict, 0);
    let fills: Vec<Value> = c.fills.iter().map(|x| json!({"state": x.state, "amount": x.amount, "fee": x.fee})).collect();
    // Mixed groups: two strict YES buys, a strict NO sell and loose orders.
    let mixed = vec![
        order(side::YES, true, 30_000_000, 30_000_000),
        order(side::YES, true, 30_000_000, 8_000_000),
        order(side::NO, false, 10_000_000, 9_000_000),
        order(side::YES, true, 25_000_000, 9_000_000),
        order(side::NO, true, 12_000_000, 12_000_000),
        order(side::NO, false, 5_000_000, 0),
    ];
    let (mmask, mc) = clearing::find_mask(&st, &mixed, 100);
    let mfills: Vec<Value> = mc.fills.iter().map(|x| json!({"state": x.state, "amount": x.amount, "fee": x.fee})).collect();
    let budgets = vec![
        budget(&st, &[], 100, side::YES, 25_000_000, 100),
        budget(&st, &pending, 100, side::NO, 10_000_000, 300),
        budget(&st, &pending, 100, side::YES, 1_000_000_000, 50),
    ];
    let full: Vec<Order> = (0..32).map(|_| order(side::YES, true, 1_000_000, 1_000_000)).collect();
    let full_quote = quote(&st, &full[..31], 100, side::YES, true, 1_000_000, 0);

    let out = json!({
        "state_6200": {"q_yes": qy.to_string(), "q_no": qn.to_string(), "b": 100_000_000u64, "fee_bps": 100},
        "events": ev, "costs": costs, "openings": openings, "splits": splits, "quotes": quotes,
        "strict": {"mask": mask, "fills": fills, "price_yes_e12": c.price_yes.e12()},
        "mixed": {"mask": mmask, "fills": mfills, "price_yes_e12": mc.price_yes.e12(), "price_no_e12": mc.price_no.e12()},
        "budgets": budgets,
        "quote_31_pending_ok": !full_quote.is_null(),
        "commitment": hex::encode(predicant::instructions::question::vote_commitment(1, &[7u8; 32], &creator)),
    });
    println!("{}", serde_json::to_string_pretty(&out).unwrap());
}
