//! JSON views of markets and batches, as documented in docs/API.md.

use anchor_lang::prelude::Pubkey;
use serde_json::{json, Value};

use crate::render;
use crate::{batch_status, feeds, order_state, outcome_name, side, status_name, Batch, Cmp, Market, Rule};

fn cmp_name(c: Cmp) -> &'static str {
    match c {
        Cmp::Gte => "gte",
        Cmp::Gt => "gt",
        Cmp::Lte => "lte",
        Cmp::Lt => "lt",
    }
}

pub fn rule_json(rule: &Rule) -> Value {
    match rule {
        Rule::PythPrice { feed_id, cmp, threshold, expo, max_conf_bps, max_delay_secs } => {
            let feed = feeds::by_id(feed_id);
            json!({
                "kind": "pyth_price",
                "feed_id": hex::encode(feed_id),
                "feed_symbol": feed.map(|f| f.symbol),
                "feed_account": feed.map(|f| f.account),
                "cmp": cmp_name(*cmp),
                "threshold": threshold,
                "expo": expo,
                "threshold_display": render::fmt_scaled(*threshold as i128, *expo),
                "max_conf_bps": max_conf_bps,
                "max_delay_secs": max_delay_secs,
            })
        }
        Rule::TokenSupply { mint, cmp, threshold } => {
            json!({"kind": "token_supply", "mint": mint.to_string(), "cmp": cmp_name(*cmp), "threshold": threshold})
        }
        Rule::TokenBalance { account, cmp, threshold } => {
            json!({"kind": "token_balance", "account": account.to_string(), "cmp": cmp_name(*cmp), "threshold": threshold})
        }
        Rule::Question { text, source, proposal_bond } => {
            json!({"kind": "question", "text": text, "source": source, "proposal_bond": proposal_bond})
        }
    }
}

pub fn observation_display(m: &Market) -> Option<String> {
    match &m.rule {
        Rule::PythPrice { expo, .. } => Some(render::fmt_scaled(m.obs_value, *expo)),
        _ => Some(m.obs_value.to_string()),
    }
}

pub fn market_view(key: &Pubkey, m: &Market, vault_balance: Option<u64>, open_batch: Option<&Batch>, slot: u64) -> Value {
    let is_question = matches!(m.rule, Rule::Question { .. });
    json!({
        "address": key.to_string(),
        "event_id": hex::encode(m.event_id),
        "creator": m.creator.to_string(),
        "title": render::market_title(m),
        "rule_kind": render::rule_kind(&m.rule),
        "rule": rule_json(&m.rule),
        "rule_text": render::rule_text(&m.rule, m.close_ts),
        "close_ts": m.close_ts,
        "created_ts": m.created_ts,
        "status": status_name(m.status),
        "outcome": outcome_name(m.outcome),
        "price_yes": crate::price_yes(m),
        "b": m.b,
        "subsidy": m.subsidy,
        "initial_price_bps": m.initial_price_bps,
        "fee_bps": m.fee_bps,
        "batch_slots": m.batch_slots,
        "challenge_slots": m.challenge_slots,
        "keeper_bounty": m.keeper_bounty,
        "volume": m.volume,
        "trades": m.trades,
        "collateral_mint": m.collateral_mint.to_string(),
        "collateral_decimals": m.collateral_decimals,
        "collateral_program": m.collateral_program.to_string(),
        "q_yes": m.q_yes.to_string(),
        "q_no": m.q_no.to_string(),
        "max_vault": if m.max_vault == u64::MAX { Value::Null } else { json!(m.max_vault) },
        "opened": m.opened,
        "yes_mint": m.yes_mint.to_string(),
        "no_mint": m.no_mint.to_string(),
        "vault_balance": vault_balance,
        "open_batch": open_batch.map(|b| json!({"id": b.id, "close_slot": b.close_slot, "orders": b.orders.len()})),
        "next_batch_id": m.next_batch_id,
        "next_to_clear": m.next_to_clear,
        "observation": if m.has_observation { json!({
            "value": m.obs_value.to_string(),
            "value_display": observation_display(m),
            "publish_time": m.obs_publish_time,
            "by": m.obs_by.to_string(),
            "challenge_end_slot": m.challenge_end_slot,
        }) } else { Value::Null },
        "question": if is_question { json!({
            "proposed_outcome": outcome_name(m.proposed_outcome),
            "current_bond": m.current_bond,
            "dispute_round": m.dispute_round,
            "challenge_end_slot": m.challenge_end_slot,
            "vote_commit_end_slot": m.vote_commit_end_slot,
            "vote_reveal_end_slot": m.vote_reveal_end_slot,
            "votes": {"yes": m.votes[1], "no": m.votes[2], "invalid": m.votes[3]},
            "total_stake": m.total_stake,
            "bond_totals": {"yes": m.bond_totals[1], "no": m.bond_totals[2], "invalid": m.bond_totals[3]},
            "tied": m.tied,
        }) } else { Value::Null },
        "slot": slot,
    })
}

fn order_state_name(s: u8) -> &'static str {
    match s {
        order_state::PENDING => "pending",
        order_state::FILLED => "filled",
        order_state::EXCLUDED => "excluded",
        order_state::CLAIMED => "claimed",
        _ => "unknown",
    }
}

pub fn batch_view(key: &Pubkey, b: &Batch) -> Value {
    let price = |e12: u64| if e12 == 0 { Value::Null } else { json!(e12 as f64 / 1e12) };
    json!({
        "address": key.to_string(),
        "market": b.market.to_string(),
        "id": b.id,
        "status": if b.status == batch_status::OPEN { "open" } else { "cleared" },
        "open_slot": b.open_slot,
        "close_slot": b.close_slot,
        "cleared_slot": b.cleared_slot,
        "price_yes": price(b.price_yes_e12),
        "price_no": price(b.price_no_e12),
        "orders": b.orders.iter().enumerate().map(|(i, o)| json!({
            "index": i,
            "owner": o.owner.to_string(),
            "side": if o.side == side::YES { "yes" } else { "no" },
            "action": if o.is_buy { "buy" } else { "sell" },
            "shares": o.shares,
            "limit": o.limit,
            "state": order_state_name(o.state),
            "amount": o.amount,
            "fee": o.fee,
        })).collect::<Vec<_>>(),
    })
}
