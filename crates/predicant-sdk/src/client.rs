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

/// A market's tags; empty when its creator hasn't tagged it (or the deployed
/// program predates tags).
pub async fn market_tags(rpc: &Rpc, market: &Pubkey) -> Result<Vec<String>, RpcError> {
    Ok(rpc
        .account(&pda::market_tags(market))
        .await?
        .and_then(|a| crate::decode_market_tags(&a.data))
        .filter(|t| t.market == *market)
        .map(|t| t.tag_strings())
        .unwrap_or_default())
}

/// The upgradeable BPF loader (program → programdata).
const UPGRADEABLE_LOADER: Pubkey = Pubkey::from_str_const("BPFLoaderUpgradeab1e11111111111111111111111");

/// Whether `code` (a program's executable bytes) has the instruction whose
/// Anchor discriminator is `discriminator`: Anchor keeps each instruction's
/// discriminator in the binary, once.
pub fn code_has_instruction(code: &[u8], discriminator: &[u8]) -> bool {
    !discriminator.is_empty() && code.windows(discriminator.len()).any(|w| w == discriminator)
}

/// Whether the deployed program takes `tag_market` (programs deployed before
/// tags don't). Reads the program's code once (~750 KB): call it rarely.
pub async fn tags_supported(rpc: &Rpc) -> Result<bool, RpcError> {
    use anchor_lang::Discriminator;
    let disc = predicant::instruction::TagMarket::DISCRIMINATOR;
    let Some(program) = rpc.account(&PROGRAM_ID).await? else { return Ok(false) };
    if program.owner == UPGRADEABLE_LOADER && program.data.len() >= 36 && program.data[..4] == [2, 0, 0, 0] {
        let programdata = Pubkey::new_from_array(program.data[4..36].try_into().unwrap());
        let Some(code) = rpc.account(&programdata).await? else { return Ok(false) };
        return Ok(code_has_instruction(&code.data, disc));
    }
    Ok(code_has_instruction(&program.data, disc))
}

/// Every tagged market's tags, keyed by market.
pub async fn all_market_tags(rpc: &Rpc) -> Result<std::collections::HashMap<Pubkey, Vec<String>>, RpcError> {
    let accs = rpc.program_accounts(&PROGRAM_ID, &[(0, crate::market_tags_discriminator().to_vec())]).await?;
    Ok(accs
        .into_iter()
        .filter_map(|(k, a)| crate::decode_market_tags(&a.data).filter(|t| pda::market_tags(&t.market) == k))
        .map(|t| (t.market, t.tag_strings()))
        .collect())
}

/// The markets carrying `tag` (normalized first; an invalid tag matches
/// nothing), found with one memcmp query per tag slot.
pub async fn markets_with_tag(rpc: &Rpc, tag: &str) -> Result<Vec<Pubkey>, RpcError> {
    let Ok(tag) = crate::normalize_tag(tag) else { return Ok(vec![]) };
    let bytes = crate::MarketTags::memcmp_bytes(&tag);
    let mut out = vec![];
    for i in 0..crate::MAX_TAGS {
        let f = vec![(0, crate::market_tags_discriminator().to_vec()), (crate::MarketTags::slot_offset(i), bytes.clone())];
        for (k, a) in rpc.program_accounts(&PROGRAM_ID, &f).await? {
            if let Some(t) = crate::decode_market_tags(&a.data).filter(|t| pda::market_tags(&t.market) == k) {
                if !out.contains(&t.market) {
                    out.push(t.market);
                }
            }
        }
    }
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

/// Every market and batch account, from one scan of all the program's accounts.
/// Paid RPC plans bill per call, so bots and the gateway take this once a pass
/// instead of one scan for markets, one for batches and one per market.
#[derive(Default)]
pub struct Snapshot {
    /// Newest first, like `markets`.
    pub markets: Vec<(Pubkey, Market)>,
    /// By market, sorted by batch id, like `batches`.
    pub batches: std::collections::HashMap<Pubkey, Vec<(Pubkey, Batch)>>,
    /// Every account the program owns (witnesses, web proofs, tags, ...), undecoded.
    pub accounts: Vec<(Pubkey, crate::rpc::AccountData)>,
}

impl Snapshot {
    pub fn from_accounts(accounts: Vec<(Pubkey, crate::rpc::AccountData)>) -> Self {
        let mut s = Snapshot::default();
        for (k, a) in &accounts {
            if let Some(m) = crate::decode_market(&a.data) {
                s.markets.push((*k, m));
            } else if let Some(b) = crate::decode_batch(&a.data) {
                s.batches.entry(b.market).or_default().push((*k, b));
            }
        }
        s.markets.sort_by_key(|(_, m)| std::cmp::Reverse(m.created_slot));
        for v in s.batches.values_mut() {
            v.sort_by_key(|(_, b)| b.id);
        }
        s.accounts = accounts;
        s
    }

    /// A market's batches (empty when it has none on chain).
    pub fn batches_of(&self, market: &Pubkey) -> &[(Pubkey, Batch)] {
        self.batches.get(market).map(Vec::as_slice).unwrap_or(&[])
    }

    /// The undecoded accounts whose data starts with `discriminator`.
    pub fn with_discriminator<'a>(&'a self, discriminator: &'a [u8]) -> impl Iterator<Item = &'a (Pubkey, crate::rpc::AccountData)> + 'a {
        self.accounts.iter().filter(move |(_, a)| a.data.starts_with(discriminator))
    }
}

pub async fn snapshot(rpc: &Rpc) -> Result<Snapshot, RpcError> {
    Ok(Snapshot::from_accounts(rpc.program_accounts(&PROGRAM_ID, &[]).await?))
}

pub const CLOCK_SYSVAR: Pubkey = anchor_lang::pubkey!("SysvarC1ock11111111111111111111111111111111");

/// The chain clock (slot, unix time) and `keys`, in as few calls as
/// `getMultipleAccounts` allows (one for up to 99 keys).
pub async fn clock_and(rpc: &Rpc, keys: &[Pubkey]) -> Result<((u64, i64), Vec<Option<crate::rpc::AccountData>>), RpcError> {
    let mut all = vec![CLOCK_SYSVAR];
    all.extend_from_slice(keys);
    let mut got = Vec::with_capacity(all.len());
    for chunk in all.chunks(100) {
        got.extend(rpc.multiple_accounts(chunk).await?);
    }
    let clock = got.remove(0).filter(|a| a.data.len() >= 40).ok_or_else(|| RpcError::Decode("no clock".into()))?;
    let slot = u64::from_le_bytes(clock.data[0..8].try_into().unwrap());
    let ts = i64::from_le_bytes(clock.data[32..40].try_into().unwrap());
    Ok(((slot, ts), got))
}

/// The SOL/USD price in a Pyth price-update account's data.
pub fn sol_price_from(data: &[u8]) -> Option<f64> {
    let r = predicant::pyth::parse_price_update(data).ok()?;
    Some(r.price as f64 * 10f64.powi(r.expo))
}

/// The SOL/USD feed account `sol_price` reads.
pub fn sol_feed_account() -> Option<Pubkey> {
    feeds::by_symbol("SOL/USD").map(|f| f.account())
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
    /// Collateral (base units) the program pays the sender for this, as far as
    /// can be told before sending: the keeper's share of a batch's fees and
    /// the clearing reward, or the keeper bounty when it goes to the sender.
    pub reward: u64,
    /// Accounts the sender pays rent for if they don't exist yet, as
    /// (address, data size, whether someone else owns it). Token accounts
    /// created for an order's owner or a bounty's owner belong to them.
    pub creates: Vec<(Pubkey, usize, bool)>,
    /// The batch it works on (clearing, delivering, closing), if any.
    pub batch: Option<u64>,
}

/// Data size used to price a token account's rent (Token-2022 accounts with
/// the immutable-owner extension; plain token accounts are a little smaller).
pub const TOKEN_ACCOUNT_SPACE: usize = 170;

/// Work out everything a keeper can usefully do for one market right now.
/// `pyth` is the current sponsored Pyth account data for price markets.
///
/// `known` holds accounts the caller already read this pass: every program
/// account from a [`snapshot`] (so a program account missing from it doesn't
/// exist) plus any others, such as the SOL price feed. Accounts not covered are
/// read from `rpc`.
#[allow(clippy::too_many_arguments)]
pub async fn keeper_actions(
    rpc: &Rpc,
    keeper: &Pubkey,
    market_key: &Pubkey,
    m: &Market,
    batches: &[(Pubkey, Batch)],
    slot: u64,
    now: i64,
    known: Option<&std::collections::HashMap<Pubkey, crate::rpc::AccountData>>,
) -> Result<Vec<KeeperAction>, RpcError> {
    let k = MarketKeys::from_market(*market_key, m);
    let mut out = vec![];
    if !m.opened {
        return Ok(out); // never funded: nothing to clear, observe or settle
    }

    // 1. Clear the next batch if its window has passed, then push its claims.
    for (_, b) in batches {
        if b.status == batch_status::OPEN && b.id == m.next_to_clear && slot >= b.close_slot && now >= clear_not_before(m, b, slot) {
            out.push(clear_action(keeper, market_key, m, b, slot));
        }
        if b.status == batch_status::CLEARED {
            for (i, o) in b.orders.iter().enumerate() {
                if o.state == order_state::FILLED || o.state == order_state::EXCLUDED {
                    out.push(deliver_action(keeper, market_key, m, b, i));
                }
            }
            if b.claimed as usize == b.orders.len() {
                out.push(close_batch_action(market_key, m, b));
            }
        }
    }

    // 2. Observe and settle (web evidence for YES can arrive before close).
    let web_ready = matches!(m.rule, Rule::WebProof { .. }) && m.has_observation;
    if (now >= m.close_ts || web_ready) && m.status != status::SETTLED {
        match &m.rule {
            Rule::PythPrice { .. } => {
                let readings = pda::price_readings(market_key);
                let rd = match known {
                    Some(k) => k.get(&readings).cloned(),
                    None => rpc.account(&readings).await?,
                }
                .and_then(|a| crate::decode_price_readings(&a.data));
                if let Some(acct) = pyth_account_for(&m.rule) {
                    let feed = match known.and_then(|k| k.get(&acct)) {
                        Some(a) => Some(a.clone()),
                        None => rpc.account(&acct).await?,
                    };
                    if let Some(a) = feed {
                        if let Ok(r) = predicant::pyth::parse_price_update(&a.data) {
                            let due = crate::readings::postable(&m, rd.as_ref(), r.publish_time, r.prev_publish_time, now, slot);
                            if !due.is_empty() {
                                out.push(KeeperAction {
                                    market: *market_key,
                                    what: format!("post the Pyth update published at {} as reading {:?}", r.publish_time, due),
                                    ixs: due.iter().map(|&i| ix::observe_pyth(market_key, keeper, &acct, i)).collect(),
                                    // The poster of the median reading earns the bounty.
                                    reward: bounty(m),
                                    creates: vec![(pda::price_readings(market_key), 8 + <crate::PriceReadings as anchor_lang::Space>::INIT_SPACE, false)],
                                    batch: None,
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
                        reward: if bounty_owner == *keeper { bounty(m) } else { 0 },
                        creates: bounty_account(keeper, &bounty_owner, &k),
                        batch: None,
                    }),
                    crate::readings::PriceSettle::Invalid if all_cleared => out.push(KeeperAction {
                        market: *market_key,
                        what: "settle INVALID (a reading is missing)".into(),
                        ixs: vec![
                            ix::create_ata_idempotent(keeper, keeper, &k.collateral_mint, &k.collateral_program),
                            if rd.is_some() { ix::settle_price(&k, keeper, keeper) } else { ix::settle(&k, keeper, keeper) },
                        ],
                        reward: bounty(m),
                        creates: vec![],
                        batch: None,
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
                        // The observer is paid the bounty at settlement.
                        reward: bounty(m),
                        creates: vec![],
                        batch: None,
                    });
                } else if m.next_to_clear == m.next_batch_id {
                    out.push(KeeperAction {
                        market: *market_key,
                        what: "settle from the on-chain reading".into(),
                        ixs: vec![
                            ix::create_ata_idempotent(keeper, &m.obs_by, &k.collateral_mint, &k.collateral_program),
                            ix::settle(&k, keeper, &m.obs_by),
                        ],
                        reward: if m.obs_by == *keeper { bounty(m) } else { 0 },
                        creates: bounty_account(keeper, &m.obs_by, &k),
                        batch: None,
                    });
                }
            }
            Rule::WebProof { grace_secs, .. } => {
                let all_cleared = m.next_to_clear == m.next_batch_id;
                // A complete or challenged claim settles once its challenge window
                // ends; one with too few sources has no window (its end slot is
                // never) and settles INVALID after close + grace, as the program does.
                if all_cleared && m.has_observation && (slot >= m.challenge_end_slot || now > m.close_ts + *grace_secs as i64) {
                    let proof = crate::pda::web_proof(market_key);
                    let rec = match known {
                        Some(k) => k.get(&proof).cloned(),
                        None => rpc.account(&proof).await?,
                    };
                    let ready = |r: &predicant::state::WebProofRecord| {
                        if !r.complete && !r.challenged { now > m.close_ts + *grace_secs as i64 } else { slot >= m.challenge_end_slot }
                    };
                    if let Some(r) = rec.and_then(|a| crate::decode_web_proof(&a.data)).filter(|r| ready(r)) {
                        {
                            let w = predicant::instructions::web::web_settlement(&r);
                            let (result, owner) = (w.outcome, w.bounty_owner);
                            let owner = if owner == Pubkey::default() { *keeper } else { owner };
                            let what = match result {
                                outcome::YES => "settle YES from the posted web evidence",
                                outcome::NO => "settle NO from the posted web evidence",
                                _ if r.challenged => "settle INVALID (the claim was challenged)",
                                _ => "settle INVALID (too few sources showed the claim in time)",
                            };
                            out.push(KeeperAction {
                                market: *market_key,
                                what: what.into(),
                                ixs: vec![
                                    ix::create_ata_idempotent(keeper, &owner, &k.collateral_mint, &k.collateral_program),
                                    ix::settle_web(&k, keeper, &owner),
                                ],
                                reward: if owner == *keeper { bounty(m) } else { 0 },
                                creates: bounty_account(keeper, &owner, &k),
                                batch: None,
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
                        reward: bounty(m),
                        creates: vec![],
                        batch: None,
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
                        reward: bounty(m),
                        creates: vec![],
                        batch: None,
                    });
                }
            }
        }
    }
    Ok(out)
}

/// Clearing batch `b` of the market at `market_key` (it must be the next to
/// clear and past its window): the transaction, and what it pays the sender.
pub fn clear_action(keeper: &Pubkey, market_key: &Pubkey, m: &Market, b: &Batch, slot: u64) -> KeeperAction {
    let k = MarketKeys::from_market(*market_key, m);
    let (_, c) = clearing::find_mask(&m.lmsr(), &b.orders, m.fee_rate_bps());
    KeeperAction {
        market: *market_key,
        what: format!("clear batch {} ({} filled, {} left out)", b.id, c.filled, c.excluded),
        ixs: vec![
            ix::create_ata_idempotent(keeper, keeper, &k.collateral_mint, &k.collateral_program),
            ix::clear_batch(&k, keeper, b.id),
        ],
        reward: clear_reward(m, b, slot, c.filled, c.fees_total),
        creates: vec![],
        batch: Some(b.id),
    }
}

/// Delivering order `i` of cleared batch `b`: its fill, or its refund.
/// (The instruction is the same whichever it turns out to be, so it can be
/// sent right after the batch is cleared, from the orders as they were.)
pub fn deliver_action(keeper: &Pubkey, market_key: &Pubkey, m: &Market, b: &Batch, i: usize) -> KeeperAction {
    let k = MarketKeys::from_market(*market_key, m);
    let o = &b.orders[i];
    let outcome_mint = if o.side == crate::side::YES { m.yes_mint } else { m.no_mint };
    KeeperAction {
        market: *market_key,
        what: format!("deliver order {} of batch {}", i, b.id),
        ixs: vec![ix::claim_order(&k, keeper, b.id, i as u8, &o.owner, o.side)],
        // Delivering earns nothing, and creates the owner's accounts if missing.
        reward: 0,
        creates: vec![
            (pda::ata(&o.owner, &k.collateral_mint, &k.collateral_program), TOKEN_ACCOUNT_SPACE, true),
            (pda::ata(&o.owner, &outcome_mint, &crate::TOKEN_2022_PROGRAM), TOKEN_ACCOUNT_SPACE, true),
        ],
        batch: Some(b.id),
    }
}

/// Closing batch `b` once every order in it has been delivered.
pub fn close_batch_action(market_key: &Pubkey, m: &Market, b: &Batch) -> KeeperAction {
    let k = MarketKeys::from_market(*market_key, m);
    KeeperAction {
        market: *market_key,
        what: format!("close batch {}", b.id),
        ixs: vec![ix::close_batch(&k, b.id, &b.opened_by)],
        // The batch's rent goes back to whoever opened it.
        reward: 0,
        creates: vec![],
        batch: Some(b.id),
    }
}

/// The earliest unix time (chain clock) the program lets batch `b` clear: in
/// a before-deadline web market, a batch that would fill waits until
/// `LIVE_POST_SECS` have passed since its last order (see `clear_batch`);
/// 0 for every other batch. Mirrors the program.
pub fn clear_not_before(m: &Market, b: &Batch, slot: u64) -> i64 {
    use predicant::instructions::trade::STALE_BATCH_SLOTS;
    use predicant::instructions::web::LIVE_POST_SECS;
    let before_deadline = matches!(m.rule, Rule::WebProof { mode: crate::WebMode::BeforeDeadline, .. });
    let caught_by_result =
        m.has_observation && (b.close_slot > m.obs_slot || (m.obs_first_fetched > 0 && b.last_order_ts >= m.obs_first_fetched));
    let refunded = caught_by_result || slot > b.close_slot + STALE_BATCH_SLOTS;
    if !before_deadline || refunded || b.orders.is_empty() {
        return 0;
    }
    b.last_order_ts + LIVE_POST_SECS + 1
}

/// Batches whose window has passed that wait behind the next one to clear:
/// the open batches right after `m.next_to_clear`, in order, up to the first
/// that is missing or still collecting orders, at most `max`. Batches clear
/// strictly in order, so each can be cleared once the one before it is.
/// (What clearing one pays is estimated from the market as scanned.)
pub fn queued_clears<'a>(m: &Market, batches: &'a [(Pubkey, Batch)], slot: u64, now: i64, max: usize) -> Vec<&'a Batch> {
    let mut out = vec![];
    let mut id = m.next_to_clear + 1;
    while out.len() < max {
        match batches.iter().find(|(_, b)| b.id == id) {
            Some((_, b)) if b.status == batch_status::OPEN && slot >= b.close_slot && now >= clear_not_before(m, b, slot) => out.push(b),
            _ => break,
        }
        id += 1;
    }
    out
}

/// The keeper bounty settlement pays (capped by what is still reserved for it).
pub fn bounty(m: &Market) -> u64 {
    m.keeper_bounty.min(m.escrow_reserved)
}

/// What clearing `b` now pays the clearer: its share of the trading fees and,
/// for a batch with a fill, the market's clearing reward while the reserve
/// lasts. A stale batch (caught by the result, or left too long) is cleared
/// with every order refunded, so it pays nothing. Mirrors `clear_batch`.
pub fn clear_reward(m: &Market, b: &Batch, slot: u64, filled: u8, fees_total: u128) -> u64 {
    use predicant::instructions::trade::{KEEPER_SHARE_BPS, STALE_BATCH_SLOTS};
    let caught_by_result =
        m.has_observation && (b.close_slot > m.obs_slot || (m.obs_first_fetched > 0 && b.last_order_ts >= m.obs_first_fetched));
    if caught_by_result || slot > b.close_slot + STALE_BATCH_SLOTS {
        return 0;
    }
    let share = (fees_total * KEEPER_SHARE_BPS as u128 / 10_000).min(u64::MAX as u128) as u64;
    let reward = if filled > 0 { m.clear_reward.min(m.clear_budget) } else { 0 };
    share.saturating_add(reward)
}

/// The bounty owner's collateral account, when settling creates it for someone else.
fn bounty_account(keeper: &Pubkey, owner: &Pubkey, k: &MarketKeys) -> Vec<(Pubkey, usize, bool)> {
    if owner == keeper {
        vec![]
    } else {
        vec![(pda::ata(owner, &k.collateral_mint, &k.collateral_program), TOKEN_ACCOUNT_SPACE, true)]
    }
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

/// Whether each of `mints` has a freeze authority (`warnings::mint_freeze_authority`);
/// mints that can't be read are left out.
pub async fn mint_freeze_authorities(rpc: &Rpc, mints: &[Pubkey]) -> std::collections::HashMap<Pubkey, bool> {
    let mut want: Vec<Pubkey> = mints.to_vec();
    want.sort();
    want.dedup();
    let mut out = std::collections::HashMap::new();
    for chunk in want.chunks(100) {
        let Ok(got) = rpc.multiple_accounts(chunk).await else { continue };
        for (k, a) in chunk.iter().zip(got) {
            if let Some(f) = a.and_then(|a| crate::warnings::mint_freeze_authority(&a.data)) {
                out.insert(*k, f);
            }
        }
    }
    out
}

/// Everything `warnings::market_warnings` can use, read from RPC: the vault
/// balance, the collateral's freeze authority, and for web markets the
/// witness registry and the SOL price.
pub async fn market_warnings(rpc: &Rpc, key: &Pubkey, m: &Market) -> Result<Vec<crate::warnings::Warning>, RpcError> {
    let vault = token_balance(rpc, &pda::vault(key)).await?;
    let web = matches!(m.rule, Rule::WebProof { .. });
    let records = if web { Some(witnesses(rpc).await?) } else { None };
    let price = if web { sol_price(rpc).await } else { None };
    let freeze = mint_freeze_authorities(rpc, &[m.collateral_mint]).await.get(&m.collateral_mint).copied();
    let ctx = crate::warnings::Context { witnesses: records.as_deref(), vault_balance: Some(vault), sol_price: price, collateral_freeze_authority: freeze };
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

#[cfg(test)]
mod tests {
    use super::*;
    use anchor_lang::{AnchorDeserialize, Space};

    fn zeroed<T: AnchorDeserialize + Space>() -> T {
        let zeros = vec![0u8; T::INIT_SPACE + 64];
        T::deserialize(&mut &zeros[..]).expect("zeroed account")
    }

    #[test]
    fn clearing_pays_the_fee_share_and_reward_only_for_a_live_batch() {
        let mut m: Market = zeroed();
        m.clear_reward = 50_000;
        m.clear_budget = 30_000;
        let mut b: Batch = zeroed();
        b.close_slot = 1_000;
        // 20% of 100,000 in fees, plus the reward capped by what is left of the budget.
        assert_eq!(clear_reward(&m, &b, 1_010, 2, 100_000), 20_000 + 30_000);
        assert_eq!(clear_reward(&m, &b, 1_010, 0, 0), 0, "nothing filled: no reward, no fees");
        assert_eq!(clear_reward(&m, &b, 1_000 + 1_501, 2, 100_000), 0, "a stale batch is refunded whole");
        m.has_observation = true;
        m.obs_slot = 900;
        assert_eq!(clear_reward(&m, &b, 1_010, 2, 100_000), 0, "still collecting when the result arrived");
        m.keeper_bounty = 7;
        m.escrow_reserved = 5;
        assert_eq!(bounty(&m), 5, "the bounty is capped by what is reserved");
    }

    #[test]
    fn a_before_deadline_batch_that_fills_waits_for_the_evidence_window() {
        let rule = |mode| Rule::WebProof {
            sources: vec![], sources_needed: 1, witnesses: vec![], threshold: 1, max_age_secs: 300, grace_secs: 3_600, mode, observe_after: 0,
        };
        let mut m: Market = zeroed();
        m.rule = rule(crate::WebMode::BeforeDeadline);
        let mut b: Batch = zeroed();
        b.close_slot = 1_000;
        b.last_order_ts = 5_000;
        assert_eq!(clear_not_before(&m, &b, 1_010), 0, "no orders, no wait");
        b.orders.push(zeroed());
        assert_eq!(clear_not_before(&m, &b, 1_010), 5_000 + predicant::instructions::web::LIVE_POST_SECS + 1);
        assert_eq!(clear_not_before(&m, &b, 1_000 + 1_501), 0, "a stale batch is refunded at once");
        m.has_observation = true;
        m.obs_slot = 900;
        assert_eq!(clear_not_before(&m, &b, 1_010), 0, "caught by the result: refunded at once");
        m.has_observation = false;
        m.rule = rule(crate::WebMode::FinalResult);
        assert_eq!(clear_not_before(&m, &b, 1_010), 0, "final-result markets don't wait");
    }

    #[tokio::test]
    async fn a_claim_with_too_few_sources_is_settled_invalid_after_the_grace_period() {
        use anchor_lang::AccountSerialize;
        let (keeper, key) = (Pubkey::new_unique(), Pubkey::new_unique());
        let mut m: Market = zeroed();
        m.rule = Rule::WebProof {
            sources: vec![], sources_needed: 2, witnesses: vec![], threshold: 1, max_age_secs: 300, grace_secs: 3_600,
            mode: crate::WebMode::FinalResult, observe_after: 0,
        };
        m.opened = true;
        m.has_observation = true;
        m.status = crate::status::OBSERVED;
        m.close_ts = 10_000;
        m.challenge_end_slot = u64::MAX; // an incomplete claim has no challenge window
        let mut r: crate::WebProofRecord = zeroed();
        r.complete = false;
        let mut data = vec![];
        r.try_serialize(&mut data).unwrap();
        let known: std::collections::HashMap<Pubkey, crate::rpc::AccountData> =
            [(crate::pda::web_proof(&key), crate::rpc::AccountData { lamports: 1, owner: crate::PROGRAM_ID, data })].into();
        // Nothing reaches this address: everything the keeper reads is in `known`.
        let rpc = Rpc::new("http://127.0.0.1:9");
        let settles = |acts: &[KeeperAction]| acts.iter().any(|a| a.what.starts_with("settle INVALID"));
        let before = keeper_actions(&rpc, &keeper, &key, &m, &[], 1_000, 10_000 + 3_600, Some(&known)).await.unwrap();
        assert!(!settles(&before), "not before close + grace");
        let after = keeper_actions(&rpc, &keeper, &key, &m, &[], 1_000, 10_000 + 3_601, Some(&known)).await.unwrap();
        assert!(settles(&after), "INVALID once close + grace has passed: {:?}", after.iter().map(|a| &a.what).collect::<Vec<_>>());
    }
}
