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
    WitnessRegistered(ev::WitnessRegistered),
    WitnessSlashed(ev::WitnessSlashed),
    WebProven(ev::WebProven),
    WebChallenged(ev::WebChallenged),
    WitnessPaid(ev::WitnessPaid),
    SourceDisagreement(ev::SourceDisagreement),
    SourceRetraction(ev::SourceRetraction),
    MarketTagged(ev::MarketTagged),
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
        .or_else(|| decode::<ev::WitnessRegistered>(data).map(Event::WitnessRegistered))
        .or_else(|| decode::<ev::WitnessSlashed>(data).map(Event::WitnessSlashed))
        .or_else(|| decode::<ev::WebProven>(data).map(Event::WebProven))
        .or_else(|| decode::<ev::WebChallenged>(data).map(Event::WebChallenged))
        .or_else(|| decode::<ev::WitnessPaid>(data).map(Event::WitnessPaid))
        .or_else(|| decode::<ev::SourceDisagreement>(data).map(Event::SourceDisagreement))
        .or_else(|| decode::<ev::SourceRetraction>(data).map(Event::SourceRetraction))
        .or_else(|| decode::<ev::MarketTagged>(data).map(Event::MarketTagged))
}

/// Every Predicant event in a transaction's logs, in order. Only "Program
/// data" lines written while the Predicant program itself is executing are
/// accepted (tracked through the invoke/success/failed log frames), so another
/// program in the same transaction cannot forge events.
pub fn from_logs(logs: &[String]) -> Vec<Event> {
    program_data(logs).iter().filter_map(|b| decode_b64(b)).collect()
}

/// The base64 data of this program's events in a transaction's logs, in order:
/// one entry per event `from_logs` returns. Small enough to keep, so an indexer can
/// replay a transaction's events later without fetching it again.
pub fn program_data(logs: &[String]) -> Vec<String> {
    let me = crate::PROGRAM_ID.to_string();
    let mut stack: Vec<String> = vec![];
    let mut out = vec![];
    for l in logs {
        if let Some(rest) = l.strip_prefix("Program ") {
            let mut parts = rest.split_whitespace();
            let id = parts.next().unwrap_or("");
            // Only a program id opens or closes a frame: "Program log: invoke …"
            // is text a program printed (the app's predicantEventData agrees).
            if id.parse::<anchor_lang::prelude::Pubkey>().is_err() {
                parts = "".split_whitespace();
            }
            match parts.next() {
                Some("invoke") => {
                    stack.push(id.to_string());
                    continue;
                }
                Some("success") | Some("failed:") | Some("failed") => {
                    stack.pop();
                    continue;
                }
                _ => {}
            }
        }
        if let Some(b) = l.strip_prefix("Program data: ") {
            if stack.last().map(|s| s == &me).unwrap_or(false) && decode_b64(b.trim()).is_some() {
                out.push(b.trim().to_string());
            }
        }
    }
    out
}

/// One event from its base64 data (a `Program data:` line's payload).
pub fn decode_b64(b: &str) -> Option<Event> {
    B64.decode(b).ok().and_then(|d| decode_event(&d))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ignores_data_from_other_programs() {
        let me = crate::PROGRAM_ID.to_string();
        let ev = predicant::events::SetsMinted {
            market: Default::default(),
            owner: Default::default(),
            amount: 5,
            minted: true,
        };
        let mut bytes = <predicant::events::SetsMinted as Discriminator>::DISCRIMINATOR.to_vec();
        bytes.extend(anchor_lang::prelude::borsh::to_vec(&ev).unwrap());
        let data = format!("Program data: {}", B64.encode(&bytes));
        let logs = vec![
            "Program Evil111111111111111111111111111111111111 invoke [1]".to_string(),
            data.clone(),
            "Program Evil111111111111111111111111111111111111 success".to_string(),
            format!("Program {me} invoke [1]"),
            data,
            format!("Program {me} success"),
        ];
        assert_eq!(from_logs(&logs).len(), 1);
    }

    #[test]
    fn log_text_that_reads_like_a_frame_is_not_one() {
        let me = crate::PROGRAM_ID.to_string();
        let ev = predicant::events::SetsMinted { market: Default::default(), owner: Default::default(), amount: 5, minted: true };
        let mut bytes = <predicant::events::SetsMinted as Discriminator>::DISCRIMINATOR.to_vec();
        bytes.extend(anchor_lang::prelude::borsh::to_vec(&ev).unwrap());
        let data = format!("Program data: {}", B64.encode(&bytes));
        // "Program log: success" once popped Predicant's frame (dropping its event),
        // and "Program log: invoke" pushed a frame that no success line closed.
        let logs = vec![format!("Program {me} invoke [1]"), "Program log: success".into(), "Program log: invoke".into(), data, format!("Program {me} success")];
        assert_eq!(from_logs(&logs).len(), 1);
    }
}
