//! Market tags: the creator's 1–3 lowercase words per market (MarketTags
//! accounts, set once by `tag_market`). The gateway mirrors them from the
//! chain, filters markets by them, counts them, and builds the unsigned
//! tag_market transaction.

use std::collections::HashMap;

use anchor_lang::prelude::Pubkey;
use anchor_lang::solana_program::instruction::Instruction;
use axum::extract::State;
use axum::Json;
use predicant_sdk::{client, ix, pda, status, tx, Market};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::api::{self, ApiError, R};
use crate::state::{Cache, Shared};

/// Said when the deployed program predates tags.
pub const NOT_SUPPORTED: &str = "the deployed program doesn't take tags yet";

/// A tag from a query or a request, normalized as the program does.
pub fn query_tag(raw: &str) -> Result<String, ApiError> {
    predicant_sdk::normalize_tag(raw).map_err(|e| ApiError::bad_request(format!("tag {raw:?}: {}", predicant_sdk::tag_error_text(e))))
}

/// A market's tags as the program would store them.
pub fn request_tags(raw: &[String]) -> Result<Vec<String>, ApiError> {
    predicant_sdk::normalize_tags(raw).map_err(|e| ApiError::bad_request(format!("tags: {}", predicant_sdk::tag_error_text(e))))
}

/// Every tag in use with how many markets carry it (and how many of those
/// aren't settled), most used first.
pub fn tag_counts(markets: &HashMap<Pubkey, Market>, tags: &HashMap<Pubkey, Vec<String>>) -> Vec<Value> {
    let mut counts: HashMap<&str, (u64, u64)> = HashMap::new();
    for (k, ts) in tags {
        let Some(m) = markets.get(k) else { continue };
        for t in ts {
            let e = counts.entry(t.as_str()).or_default();
            e.0 += 1;
            if m.status != status::SETTLED {
                e.1 += 1;
            }
        }
    }
    let mut rows: Vec<(&str, (u64, u64))> = counts.into_iter().collect();
    rows.sort_by(|a, b| b.1 .0.cmp(&a.1 .0).then(a.0.cmp(b.0)));
    rows.into_iter().map(|(t, (n, open))| json!({"tag": t, "markets": n, "open": open})).collect()
}

/// GET /v1/tags
pub async fn list_tags(State(st): State<Shared>) -> R {
    let c = st.cache.read().await;
    Ok(Json(json!({"slot": c.slot, "tags": tag_counts(&c.markets, &c.tags), "tags_supported": c.tags_supported})))
}

/// Put the tag instruction in the first group (the create transaction) when
/// it fits there, else in its own transaction right after it.
pub fn add_to_groups(groups: &mut Vec<Vec<Instruction>>, tag: Instruction, payer: &Pubkey) {
    let Some(first) = groups.first_mut() else {
        groups.push(vec![tag]);
        return;
    };
    let mut with = vec![ix::compute_limit(1_000_000)];
    with.extend(first.iter().cloned());
    with.push(tag.clone());
    if tx::wire(&tx::message(&with, payer, Default::default()), &[]).len() <= tx::LEGACY_TX_LIMIT {
        first.push(tag);
    } else {
        groups.insert(1, vec![tag]);
    }
}

/// What the create-market builder does with `tags`: Ok(None) when none were
/// given, the instruction to add when the deployed program takes tags, and a
/// note (tags_skipped) when it doesn't, so the market can still be created.
pub fn create_tags(cache: &Cache, creator: &Pubkey, market: &Pubkey, raw: Option<&[String]>) -> Result<Option<Result<(Instruction, Vec<String>), &'static str>>, ApiError> {
    let Some(raw) = raw.filter(|r| !r.is_empty()) else { return Ok(None) };
    let tags = request_tags(raw)?;
    if cache.tags_supported != Some(true) {
        return Ok(Some(Err(NOT_SUPPORTED)));
    }
    Ok(Some(Ok((ix::tag_market(creator, creator, market, &tags), tags))))
}

#[derive(Deserialize)]
pub struct TagBody {
    /// The market's creator: signs.
    pub creator: String,
    pub market: String,
    pub tags: Vec<String>,
    /// Pays the tags account's rent (default: the creator); signs.
    pub payer: Option<String>,
}

pub async fn build_tag_market(st: &Shared, b: TagBody) -> R {
    let creator = api::key(&b.creator)?;
    let payer = b.payer.as_deref().map(api::key).transpose()?.unwrap_or(creator);
    let market = api::key(&b.market)?;
    let tags = request_tags(&b.tags)?;
    if st.cache.read().await.tags_supported == Some(false) {
        return Err(ApiError::bad_request(NOT_SUPPORTED));
    }
    let m = client::market(&st.rpc, &market).await?.ok_or_else(|| api::not_found_pub("no such market"))?;
    if m.creator != creator {
        return Err(ApiError::bad_request("only the market's creator can tag it"));
    }
    let existing = client::market_tags(&st.rpc, &market).await?;
    if !existing.is_empty() {
        return Err(ApiError::bad_request(format!("this market is already tagged {} (tags are fixed once set)", existing.join(", "))));
    }
    let i = ix::tag_market(&payer, &creator, &market, &tags);
    let title = st.cache.read().await.title(&m);
    let message = format!("Tag the market \"{title}\" with {} (once: tags can't change).", tags.join(", "));
    api::unsigned(st, vec![vec![i]], &payer, message, json!({"market": market.to_string(), "tags": tags, "tags_account": pda::market_tags(&market).to_string()})).await
}

/// POST /v1/tx/tag-market
pub async fn tx_tag_market(State(st): State<Shared>, api::Body(b): api::Body<TagBody>) -> R {
    build_tag_market(&st, b).await
}

/// Mirror every MarketTags account (one getProgramAccounts), and find out once
/// whether the deployed program takes tag_market at all.
pub async fn refresh(state: &Shared, check_support: bool) -> anyhow::Result<()> {
    let tags = client::all_market_tags(&state.rpc).await?;
    let supported = if !tags.is_empty() {
        Some(true)
    } else if check_support {
        Some(client::tags_supported(&state.rpc).await?)
    } else {
        None
    };
    let mut c = state.cache.write().await;
    c.tags = tags;
    if let Some(s) = supported {
        c.tags_supported = Some(s);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn queries_are_normalized_like_the_program() {
        assert_eq!(query_tag("NBA").ok().as_deref(), Some("nba"));
        assert!(query_tag("nba finals").unwrap_err().message().contains("letters, digits"));
        assert_eq!(request_tags(&["Sol".into(), "price".into()]).ok(), Some(vec!["sol".to_string(), "price".to_string()]));
        assert!(request_tags(&["a".into(), "A".into()]).is_err());
    }

    #[test]
    fn the_tag_goes_in_the_create_transaction_when_it_fits() {
        let creator = Pubkey::new_unique();
        let market = Pubkey::new_unique();
        let tag = ix::tag_market(&creator, &creator, &market, &["nba"]);
        let small = Instruction { program_id: predicant_sdk::PROGRAM_ID, accounts: vec![], data: vec![1; 10] };
        let mut g = vec![vec![small.clone()], vec![small.clone()]];
        add_to_groups(&mut g, tag.clone(), &creator);
        assert_eq!(g.len(), 2);
        assert_eq!(g[0].len(), 2);
        // A create that already fills its transaction: the tag goes right after it.
        let big = Instruction { program_id: predicant_sdk::PROGRAM_ID, accounts: vec![], data: vec![1; 1_000] };
        let mut g = vec![vec![big], vec![small]];
        add_to_groups(&mut g, tag, &creator);
        assert_eq!(g.len(), 3);
        assert_eq!(g[1][0].data, ix::tag_market(&creator, &creator, &market, &["nba"]).data);
    }

    #[test]
    fn counts_tags_across_markets() {
        let mk = |status: u8| {
            let mut m = blank_market();
            m.status = status;
            m
        };
        let (a, b, c) = (Pubkey::new_unique(), Pubkey::new_unique(), Pubkey::new_unique());
        let markets: HashMap<Pubkey, Market> = [(a, mk(status::TRADING)), (b, mk(status::SETTLED)), (c, mk(status::TRADING))].into_iter().collect();
        let tags: HashMap<Pubkey, Vec<String>> = [
            (a, vec!["nba".into(), "playoffs".into()]),
            (b, vec!["nba".into()]),
            (c, vec!["sol".into()]),
            (Pubkey::new_unique(), vec!["ghost".into()]),
        ]
        .into_iter()
        .collect();
        let rows = tag_counts(&markets, &tags);
        assert_eq!(rows[0], json!({"tag": "nba", "markets": 2, "open": 1}));
        assert_eq!(rows[1], json!({"tag": "playoffs", "markets": 1, "open": 1}));
        assert_eq!(rows[2], json!({"tag": "sol", "markets": 1, "open": 1}));
        assert_eq!(rows.len(), 3, "a market the gateway doesn't know isn't counted");
    }

    fn blank_market() -> Market {
        use anchor_lang::{AnchorDeserialize, Space};
        let zeros = vec![0u8; Market::INIT_SPACE + 64];
        Market::deserialize(&mut &zeros[..]).unwrap()
    }
}
