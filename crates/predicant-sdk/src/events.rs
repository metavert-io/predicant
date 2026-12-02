//! Decode Predicant events from transaction logs ("Program data: <base64>").

use anchor_lang::{AnchorDeserialize, Discriminator};
use base64::{engine::general_purpose::STANDARD as B64, Engine};
use predicant::events as ev;

#[derive(Debug, Clone)]
pub enum Event {
    MarketCreated(ev::MarketCreated),
    OrderPlaced(ev::OrderPlaced),
    BatchCleared(ev::BatchCleared),
    OrderClaimed(ev::OrderClaimed),
    Observed(ev::Observed),
    Settled(ev::Settled),
    Redeemed(ev::Redeemed),
    SetsMinted(ev::SetsMinted),
    Proposed(ev::Proposed),
    VotingStarted(ev::VotingStarted),
}

fn decode<T: AnchorDeserialize + Discriminator>(data: &[u8]) -> Option<T> {
    let d = T::DISCRIMINATOR;
    if data.len() < d.len() || &data[..d.len()] != d {
        return None;
    }
    T::deserialize(&mut &data[d.len()..]).ok()
}

pub fn decode_event(data: &[u8]) -> Option<Event> {
    decode::<ev::MarketCreated>(data).map(Event::MarketCreated)
        .or_else(|| decode::<ev::OrderPlaced>(data).map(Event::OrderPlaced))
        .or_else(|| decode::<ev::BatchCleared>(data).map(Event::BatchCleared))
        .or_else(|| decode::<ev::OrderClaimed>(data).map(Event::OrderClaimed))
        .or_else(|| decode::<ev::Observed>(data).map(Event::Observed))
        .or_else(|| decode::<ev::Settled>(data).map(Event::Settled))
        .or_else(|| decode::<ev::Redeemed>(data).map(Event::Redeemed))
        .or_else(|| decode::<ev::SetsMinted>(data).map(Event::SetsMinted))
        .or_else(|| decode::<ev::Proposed>(data).map(Event::Proposed))
        .or_else(|| decode::<ev::VotingStarted>(data).map(Event::VotingStarted))
}

/// Every Predicant event in a transaction's logs, in order.
pub fn from_logs(logs: &[String]) -> Vec<Event> {
    logs.iter()
        .filter_map(|l| l.strip_prefix("Program data: "))
        .filter_map(|b| B64.decode(b.trim()).ok())
        .filter_map(|d| decode_event(&d))
        .collect()
}
