//! Read Predicant state straight from RPC, and work out what a keeper should do.

use anchor_lang::prelude::Pubkey;
use anchor_lang::solana_program::instruction::Instruction;
use std::str::FromStr;

use crate::ix::{self, MarketKeys};
use crate::rpc::{Rpc, RpcError};
use crate::{batch_status, clearing, feeds, order_state, outcome, pda, status, Batch, Market, Rule, PROGRAM_ID};

pub async fn markets(rpc: &Rpc) -> Result<Vec<(Pubkey, Market)>, RpcError> {
    let accs = rpc.program_accounts(&PROGRAM_ID, &[(0, crate::market_discriminator().to_vec())]).await?;
    let mut out: Vec<(Pubkey, Market)> =
        accs.into_iter().filter_map(|(k, a)| crate::decode_market(&a.data).map(|m| (k, m))).collect();
    out.sort_by_key(|(_, m)| std::cmp::Reverse(m.created_slot));
    Ok(out)
}

pub async fn market(rpc: &Rpc, key: &Pubkey) -> Result<Option<Market>, RpcError> {
    Ok(rpc.account(key).await?.and_then(|a| crate::decode_market(&a.data)))
}

pub async fn batch(rpc: &Rpc, market: &Pubkey, id: u64) -> Result<Option<Batch>, RpcError> {
    Ok(rpc.account(&pda::batch(market, id)).await?.and_then(|a| crate::decode_batch(&a.data)))
}

/// All batch accounts still on chain for a market (closed batches are gone).
pub async fn batches(rpc: &Rpc, market: &Pubkey) -> Result<Vec<(Pubkey, Batch)>, RpcError> {
    let mut f = vec![(0, crate::batch_discriminator().to_vec())];
    f.push((8, market.as_ref().to_vec()));
    let accs = rpc.program_accounts(&PROGRAM_ID, &f).await?;
    let mut out: Vec<(Pubkey, Batch)> =
        accs.into_iter().filter_map(|(k, a)| crate::decode_batch(&a.data).map(|b| (k, b))).collect();
    out.sort_by_key(|(_, b)| b.id);
    Ok(out)
}

/// The batch currently collecting orders, if any.
pub async fn open_batch(rpc: &Rpc, market_key: &Pubkey, m: &Market, slot: u64) -> Result<Option<Batch>, RpcError> {
    if m.open_batch_live && slot < m.open_batch_close_slot && m.next_batch_id > 0 {
        return batch(rpc, market_key, m.next_batch_id - 1).await;
    }
    Ok(None)
}

/// Which batch id an order sent now should name.
pub fn batch_for_new_order(m: &Market, slot: u64) -> u64 {
    if m.open_batch_live && slot < m.open_batch_close_slot {
        m.next_batch_id - 1
    } else {
        m.next_batch_id
    }
}

/// Token balance (amount) of a token account, 0 if missing.
pub async fn token_balance(rpc: &Rpc, account: &Pubkey) -> Result<u64, RpcError> {
    Ok(rpc
        .account(account)
        .await?
        .filter(|a| a.data.len() >= 72)
        .map(|a| u64::from_le_bytes(a.data[64..72].try_into().unwrap()))
        .unwrap_or(0))
}

/// The sponsored Pyth account to read for a price market, if we know one.
pub fn pyth_account_for(rule: &Rule) -> Option<Pubkey> {
    match rule {
        Rule::PythPrice { feed_id, .. } => feeds::by_id(feed_id).map(|f| f.account()),
        _ => None,
    }
}

/// One thing a keeper can do now, with the instructions to do it.
#[derive(Debug)]
pub struct KeeperAction {
    pub market: Pubkey,
    pub what: String,
    pub ixs: Vec<Instruction>,
}

/// Work out everything a keeper can usefully do for one market right now.
/// `pyth` is the current sponsored Pyth account data for price markets.
pub async fn keeper_actions(
    rpc: &Rpc,
    keeper: &Pubkey,
    market_key: &Pubkey,
    m: &Market,
    slot: u64,
    now: i64,
) -> Result<Vec<KeeperAction>, RpcError> {
    let k = MarketKeys::from_market(*market_key, m);
    let mut out = vec![];
    if !m.opened {
        return Ok(out); // never funded: nothing to clear, observe or settle
    }

    // 1. Clear the next batch if its window has passed, then push its claims.
    for (bkey, b) in batches(rpc, market_key).await? {
        let _ = bkey;
        if b.status == batch_status::OPEN && b.id == m.next_to_clear && slot >= b.close_slot {
            let (_, c) = clearing::find_mask(&m.lmsr(), &b.orders, m.fee_rate_bps());
            out.push(KeeperAction {
                market: *market_key,
                what: format!("clear batch {} ({} filled, {} left out)", b.id, c.filled, c.excluded),
                ixs: vec![
                    ix::create_ata_idempotent(keeper, keeper, &k.collateral_mint, &k.collateral_program),
                    ix::clear_batch(&k, keeper, b.id),
                ],
            });
        }
        if b.status == batch_status::CLEARED {
            for (i, o) in b.orders.iter().enumerate() {
                if o.state == order_state::FILLED || o.state == order_state::EXCLUDED {
                    out.push(KeeperAction {
                        market: *market_key,
                        what: format!("deliver order {} of batch {}", i, b.id),
                        ixs: vec![ix::claim_order(&k, keeper, b.id, i as u8, &o.owner, o.side)],
                    });
                }
            }
            if b.claimed as usize == b.orders.len() {
                out.push(KeeperAction {
                    market: *market_key,
                    what: format!("close batch {}", b.id),
                    ixs: vec![ix::close_batch(&k, b.id, &b.opened_by)],
                });
            }
        }
    }

    // 2. Observe and settle (web evidence for YES can arrive before close).
    let web_ready = matches!(m.rule, Rule::WebProof { .. }) && m.has_observation;
    if (now >= m.close_ts || web_ready) && m.status != status::SETTLED {
        match &m.rule {
            Rule::PythPrice { .. } => {
                let rd = rpc.account(&pda::price_readings(market_key)).await?.and_then(|a| crate::decode_price_readings(&a.data));
                if let Some(acct) = pyth_account_for(&m.rule) {
                    if let Some(a) = rpc.account(&acct).await? {
                        if let Ok(r) = predicant::pyth::parse_price_update(&a.data) {
                            let due = crate::readings::postable(&m, rd.as_ref(), r.publish_time, r.prev_publish_time, now, slot);
                            if !due.is_empty() {
                                out.push(KeeperAction {
                                    market: *market_key,
                                    what: format!("post the Pyth update published at {} as reading {:?}", r.publish_time, due),
                                    ixs: due.iter().map(|&i| ix::observe_pyth(market_key, keeper, &acct, i)).collect(),
                                });
                            }
                        }
                    }
                }
                let all_cleared = m.next_to_clear == m.next_batch_id;
                match crate::readings::settle_state(&m, rd.as_ref(), now, slot) {
                    crate::readings::PriceSettle::Median { bounty_owner, .. } if all_cleared => out.push(KeeperAction {
                        market: *market_key,
                        what: "settle on the median of the three readings".into(),
                        ixs: vec![
                            ix::create_ata_idempotent(keeper, &bounty_owner, &k.collateral_mint, &k.collateral_program),
                            ix::settle_price(&k, keeper, &bounty_owner),
                        ],
                    }),
                    crate::readings::PriceSettle::Invalid if all_cleared => out.push(KeeperAction {
                        market: *market_key,
                        what: "settle INVALID (a reading is missing)".into(),
                        ixs: vec![
                            ix::create_ata_idempotent(keeper, keeper, &k.collateral_mint, &k.collateral_program),
                            if rd.is_some() { ix::settle_price(&k, keeper, keeper) } else { ix::settle(&k, keeper, keeper) },
                        ],
                    }),
                    _ => {}
                }
            }
            Rule::TokenSupply { mint: target, .. } | Rule::TokenBalance { account: target, .. } => {
                if !m.has_observation {
                    out.push(KeeperAction {
                        market: *market_key,
                        what: "read the on-chain value".into(),
                        ixs: vec![ix::observe_account(market_key, keeper, target)],
                    });
                } else if m.next_to_clear == m.next_batch_id {
                    out.push(KeeperAction {
                        market: *market_key,
                        what: "settle from the on-chain reading".into(),
                        ixs: vec![
                            ix::create_ata_idempotent(keeper, &m.obs_by, &k.collateral_mint, &k.collateral_program),
                            ix::settle(&k, keeper, &m.obs_by),
                        ],
                    });
                }
            }
            Rule::WebProof { grace_secs, .. } => {
                let all_cleared = m.next_to_clear == m.next_batch_id;
                if all_cleared && m.has_observation && slot >= m.challenge_end_slot {
                    let rec = rpc.account(&crate::pda::web_proof(market_key)).await?;
                    if let Some(r) = rec.and_then(|a| crate::decode_web_proof(&a.data)) {
                        {
                            let w = predicant::instructions::web::web_settlement(&r);
                            let (result, owner) = (w.outcome, w.bounty_owner);
                            let owner = if owner == Pubkey::default() { *keeper } else { owner };
                            let what = match result {
                                outcome::YES => "settle YES from the posted web evidence",
                                outcome::NO => "settle NO from the posted web evidence",
                                _ => "settle INVALID (the source contradicted itself)",
                            };
                            out.push(KeeperAction {
                                market: *market_key,
                                what: what.into(),
                                ixs: vec![
                                    ix::create_ata_idempotent(keeper, &owner, &k.collateral_mint, &k.collateral_program),
                                    ix::settle_web(&k, keeper, &owner),
                                ],
                            });
                        }
                    }
                } else if all_cleared && !m.has_observation && now > m.close_ts + *grace_secs as i64 {
                    out.push(KeeperAction {
                        market: *market_key,
                        what: "settle INVALID (no readable evidence in the grace period)".into(),
                        ixs: vec![
                            ix::create_ata_idempotent(keeper, keeper, &k.collateral_mint, &k.collateral_program),
                            ix::settle(&k, keeper, keeper),
                        ],
                    });
                }
            }
            // Retired question markets: nobody decides; INVALID after close.
            Rule::Question { .. } => {
                if m.next_to_clear == m.next_batch_id && now >= m.close_ts {
                    out.push(KeeperAction {
                        market: *market_key,
                        what: "settle a retired question market as INVALID".into(),
                        ixs: vec![
                            ix::create_ata_idempotent(keeper, keeper, &k.collateral_mint, &k.collateral_program),
                            ix::settle(&k, keeper, keeper),
                        ],
                    });
                }
            }
        }
    }
    Ok(out)
}

pub fn parse_pubkey(s: &str) -> Result<Pubkey, String> {
    Pubkey::from_str(s).map_err(|e| format!("bad address {s}: {e}"))
}

/// Every registered witness.
pub async fn witnesses(rpc: &Rpc) -> Result<Vec<crate::Witness>, RpcError> {
    use anchor_lang::Discriminator;
    let mut out: Vec<crate::Witness> = rpc
        .program_accounts(&PROGRAM_ID, &[(0, crate::Witness::DISCRIMINATOR.to_vec())])
        .await?
        .into_iter()
        .filter_map(|(_, a)| crate::decode_witness(&a.data))
        .collect();
    out.sort_by(|a, b| b.attestations.cmp(&a.attestations).then(b.stake.cmp(&a.stake)));
    Ok(out)
}

/// The SOL/USD price from Pyth's sponsored feed account (None if it can't be read).
/// Used to compare witness stake (SOL) with a market's size (in a dollar stablecoin).
pub async fn sol_price(rpc: &Rpc) -> Option<f64> {
    let feed = feeds::by_symbol("SOL/USD")?;
    let a = rpc.account(&feed.account()).await.ok()??;
    let r = predicant::pyth::parse_price_update(&a.data).ok()?;
    Some(r.price as f64 * 10f64.powi(r.expo))
}

/// Everything `warnings::market_warnings` can use, read from RPC: the vault
/// balance, and for web markets the witness registry and the SOL price.
pub async fn market_warnings(rpc: &Rpc, key: &Pubkey, m: &Market) -> Result<Vec<crate::warnings::Warning>, RpcError> {
    let vault = token_balance(rpc, &pda::vault(key)).await?;
    let web = matches!(m.rule, Rule::WebProof { .. });
    let records = if web { Some(witnesses(rpc).await?) } else { None };
    let price = if web { sol_price(rpc).await } else { None };
    let ctx = crate::warnings::Context { witnesses: records.as_deref(), vault_balance: Some(vault), sol_price: price };
    Ok(crate::warnings::market_warnings(m, &ctx))
}

fn unix_now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

/// A price market's readings account, if any reading has been posted.
pub async fn price_readings(rpc: &Rpc, market_key: &Pubkey) -> Result<Option<crate::PriceReadings>, RpcError> {
    Ok(rpc.account(&pda::price_readings(market_key)).await?.and_then(|a| crate::decode_price_readings(&a.data)))
}

/// Instructions posting a Pyth update account as every reading time it can
/// fill now (close, +30 s, +60 s). Empty: this update can't be posted now.
pub async fn price_observe_ixs(
    rpc: &Rpc,
    market_key: &Pubkey,
    m: &Market,
    observer: &Pubkey,
    price_update: &Pubkey,
) -> Result<Vec<Instruction>, RpcError> {
    let Some(a) = rpc.account(price_update).await? else { return Ok(vec![]) };
    let Ok(r) = predicant::pyth::parse_price_update(&a.data) else { return Ok(vec![]) };
    let rd = price_readings(rpc, market_key).await?;
    let slot = rpc.slot("confirmed").await?;
    let due = crate::readings::postable(m, rd.as_ref(), r.publish_time, r.prev_publish_time, unix_now(), slot);
    Ok(due.into_iter().map(|i| ix::observe_pyth(market_key, observer, price_update, i)).collect())
}

/// Instructions settling a price market now, or None if it can't settle yet.
pub async fn price_settle_ixs(rpc: &Rpc, k: &MarketKeys, m: &Market, settler: &Pubkey) -> Result<Option<Vec<Instruction>>, RpcError> {
    let rd = price_readings(rpc, &k.market).await?;
    let slot = rpc.slot("confirmed").await?;
    Ok(match crate::readings::settle_state(m, rd.as_ref(), unix_now(), slot) {
        crate::readings::PriceSettle::Median { bounty_owner, .. } => Some(vec![
            ix::create_ata_idempotent(settler, &bounty_owner, &k.collateral_mint, &k.collateral_program),
            ix::settle_price(k, settler, &bounty_owner),
        ]),
        crate::readings::PriceSettle::Invalid => Some(vec![
            ix::create_ata_idempotent(settler, settler, &k.collateral_mint, &k.collateral_program),
            if rd.is_some() { ix::settle_price(k, settler, settler) } else { ix::settle(k, settler, settler) },
        ]),
        crate::readings::PriceSettle::Wait => None,
    })
}
