#![recursion_limit = "256"]
//! Rust SDK for Predicant.
//!
//! Everything a client needs without trusting anyone's server: derive every
//! address, build every instruction, decode every account, quote a batch with
//! the same code the program runs, and render a market's rule in plain words.

pub mod airports;
pub mod attest;
pub mod check;
pub mod client;
pub mod events;
pub mod feeds;
pub mod ix;
pub mod jsonarg;
pub mod net;
pub mod pda;
pub mod pyth_history;
pub mod pyth_post;
pub mod quote;
pub mod readings;
pub mod render;
pub mod health;
pub mod ops;
pub mod rpc;
pub mod tx;
pub mod verify;
pub mod view;
pub mod warnings;
pub mod witness;

pub use predicant::clearing;
pub use predicant::lmsr;
pub use predicant::state::{
    batch_status, order_state, outcome, side, status, Batch, Cmp, EventSpec, Market, MarketParams, Order, PriceTest, Rule, SourceSpec, SourceEvidence, WebCheck,
    web_result, JsonGuard, JsonSelect, JsonTest, Sighting, WebMode, WebSource, WitnessSighting, WebProofRecord, WebStatement, Witness,
    PriceAnchor, PriceReadings, PRICE_READINGS, PRICE_SPACING_SECS,
};
pub use predicant::state::{MarketTags, TagSlot};
pub use predicant::tags::{self, normalize_tag, normalize_tags, TagError, MAX_TAGS, MAX_TAG_LEN};
pub use predicant::ID as PROGRAM_ID;
pub use predicant::instructions::web::{challenge_threshold, fault_tolerance};

/// Web-proof types the check engine uses.
pub mod state_web {
    pub use predicant::state::{web_result, Cmp, JsonGuard, JsonSelect, JsonTest, WebCheck, WebMode};
}

use anchor_lang::prelude::Pubkey;
use anchor_lang::{AccountDeserialize, Discriminator};

pub const TOKEN_PROGRAM: Pubkey = anchor_spl::token::ID;
pub const TOKEN_2022_PROGRAM: Pubkey = anchor_spl::token_2022::ID;
pub const ATA_PROGRAM: Pubkey = anchor_spl::associated_token::ID;
pub const PYTH_RECEIVER: Pubkey = predicant::pyth::RECEIVER_PROGRAM;

pub fn decode_market(data: &[u8]) -> Option<Market> {
    let mut d = data;
    Market::try_deserialize(&mut d).ok()
}

pub fn decode_batch(data: &[u8]) -> Option<Batch> {
    let mut d = data;
    Batch::try_deserialize(&mut d).ok()
}

pub fn decode_witness(data: &[u8]) -> Option<Witness> {
    let mut d = data;
    Witness::try_deserialize(&mut d).ok()
}

pub fn decode_web_proof(data: &[u8]) -> Option<WebProofRecord> {
    let mut d = data;
    WebProofRecord::try_deserialize(&mut d).ok()
}

pub fn decode_price_readings(data: &[u8]) -> Option<PriceReadings> {
    let mut d = data;
    PriceReadings::try_deserialize(&mut d).ok()
}

pub fn decode_web_source(data: &[u8]) -> Option<WebSource> {
    let mut d = data;
    WebSource::try_deserialize(&mut d).ok()
}

/// Why tags were refused, in words for people (the program's own messages).
pub fn tag_error_text(e: TagError) -> &'static str {
    match e {
        TagError::Count => "a market takes 1 to 3 tags",
        TagError::Length => "a tag is 1 to 24 characters",
        TagError::Character => "a tag uses only letters, digits and hyphens",
        TagError::Hyphen => "a tag can't start or end with a hyphen or have two in a row",
        TagError::Duplicate => "the same tag appears twice (tags are case-insensitive)",
    }
}

pub fn decode_market_tags(data: &[u8]) -> Option<MarketTags> {
    let mut d = data;
    MarketTags::try_deserialize(&mut d).ok()
}

pub fn market_tags_discriminator() -> &'static [u8] {
    MarketTags::DISCRIMINATOR
}

pub fn market_discriminator() -> &'static [u8] {
    Market::DISCRIMINATOR
}

pub fn batch_discriminator() -> &'static [u8] {
    Batch::DISCRIMINATOR
}

/// Event id of a spec: sha256(borsh(spec)), hex encoded.
pub fn event_id_hex(spec: &EventSpec) -> String {
    hex::encode(spec.event_id())
}

/// Current marginal YES price of a market, 0..1.
pub fn price_yes(m: &Market) -> f64 {
    lmsr::price_yes(&m.lmsr()).to_num::<f64>()
}

pub fn status_name(s: u8) -> &'static str {
    match s {
        status::TRADING => "trading",
        status::OBSERVED => "observed",
        status::PROPOSED => "proposed",
        status::VOTING => "voting",
        status::SETTLED => "settled",
        _ => "unknown",
    }
}

/// The status a market view shows at unix time `now`: the program's status,
/// except that a market that was created but never opened, and can no longer
/// open because its end of trading has passed (`open_market` refuses it), is
/// "never_opened". Nobody could ever trade it and it never settles, so
/// "trading" would be untrue. `trading_end` is `Market::trading_end()`.
pub fn market_status_name(status: u8, opened: bool, trading_end: i64, now: i64) -> &'static str {
    if !opened && status == status::TRADING && now >= trading_end {
        "never_opened"
    } else {
        status_name(status)
    }
}

/// [`market_status_name`] for a market at `now`.
pub fn market_status(m: &Market, now: i64) -> &'static str {
    market_status_name(m.status, m.opened, m.trading_end(), now)
}

pub fn outcome_name(o: u8) -> &'static str {
    match o {
        outcome::YES => "yes",
        outcome::NO => "no",
        outcome::INVALID => "invalid",
        _ => "none",
    }
}

/// Why create_market would refuse a price rule's confidence and delay limits
/// (BadRule), in plain words, or None: the confidence limit is 1 to 10,000
/// basis points, and the reading window at least
/// create_market::MIN_PRICE_DELAY_SECS (three readings 30 s apart) and at most
/// a day. The gateway's builder and the CLI check this before building, so a
/// rule the program refuses never reaches a wallet.
pub fn price_limits_problem(max_conf_bps: u16, max_delay_secs: u32) -> Option<String> {
    use predicant::instructions::create_market::MIN_PRICE_DELAY_SECS;
    if max_conf_bps == 0 || max_conf_bps > 10_000 {
        return Some("max_conf_bps must be between 1 and 10000".into());
    }
    if !(MIN_PRICE_DELAY_SECS..=86_400).contains(&max_delay_secs) {
        return Some(format!(
            "max_delay_secs must be between {MIN_PRICE_DELAY_SECS} (readings at close, +30 s and +60 s, the last with 30 s to find an update) and 86400"
        ));
    }
    None
}

#[cfg(test)]
mod price_limit_tests {
    #[test]
    fn price_limits_are_the_programs() {
        let min = predicant::instructions::create_market::MIN_PRICE_DELAY_SECS;
        assert_eq!(min, 90);
        assert_eq!(super::price_limits_problem(100, min), None);
        assert_eq!(super::price_limits_problem(100, 120), None);
        assert_eq!(super::price_limits_problem(10_000, 86_400), None);
        assert!(super::price_limits_problem(100, 60).unwrap().contains("between 90"));
        assert!(super::price_limits_problem(100, min - 1).is_some());
        assert!(super::price_limits_problem(100, 86_401).is_some());
        assert!(super::price_limits_problem(0, 120).is_some());
        assert!(super::price_limits_problem(10_001, 120).is_some());
    }
}

#[cfg(test)]
mod status_tests {
    use super::*;

    #[test]
    fn a_market_that_never_opened_says_so_once_it_no_longer_can() {
        // Unopened before its end of trading: it may still open (price markets open in steps).
        assert_eq!(market_status_name(status::TRADING, false, 1_000, 999), "trading");
        assert_eq!(market_status_name(status::TRADING, false, 1_000, 1_000), "never_opened");
        assert_eq!(market_status_name(status::TRADING, false, 1_000, 5_000), "never_opened");
        // Opened markets keep the program's status, closed or not.
        assert_eq!(market_status_name(status::TRADING, true, 1_000, 5_000), "trading");
        assert_eq!(market_status_name(status::SETTLED, false, 1_000, 5_000), "settled");
        assert_eq!(market_status_name(status::OBSERVED, false, 1_000, 5_000), "observed");
    }
}
