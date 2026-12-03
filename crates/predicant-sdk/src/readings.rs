//! Price markets settle on the median of three Pyth readings, taken at close,
//! close + 30 s and close + 60 s. Each reading is the feed's first update at or
//! after its time; until its challenge window ends, an earlier update (or the
//! canonical first one) can replace it. These helpers work out what can be
//! posted and whether a market can settle, the same way the program does.

use anchor_lang::prelude::Pubkey;

use crate::{Market, PriceReadings, Rule, PRICE_READINGS, PRICE_SPACING_SECS};

/// The time reading `i` is taken (unix seconds).
pub fn reading_time(m: &Market, i: usize) -> i64 {
    m.close_ts + i as i64 * PRICE_SPACING_SECS
}

/// The last publish time any reading may have.
pub fn window_end(m: &Market) -> Option<i64> {
    match &m.rule {
        Rule::PythPrice { max_delay_secs, .. } => Some(m.close_ts + *max_delay_secs as i64),
        _ => None,
    }
}

/// The reading slots a Pyth update (its publish time and previous publish
/// time) can be posted to now, given what's already posted.
pub fn postable(m: &Market, rd: Option<&PriceReadings>, publish_time: i64, prev_publish_time: i64, now: i64, slot: u64) -> Vec<u8> {
    let Some(end) = window_end(m) else { return vec![] };
    let mut out = vec![];
    for i in 0..PRICE_READINGS {
        let at = reading_time(m, i);
        if now < at || publish_time < at || publish_time > end {
            continue;
        }
        let ok = match rd.map(|r| r.anchors[i]) {
            Some(a) if a.posted => {
                let canonical = prev_publish_time < at;
                slot < a.end_slot && (publish_time < a.publish_time || (canonical && !a.canonical && publish_time == a.publish_time))
            }
            _ => true,
        };
        if ok {
            out.push(i as u8);
        }
    }
    out
}

/// Where a price market stands on settlement.
#[derive(Debug, Clone, PartialEq)]
pub enum PriceSettle {
    /// All three readings are final: settle on the median. The keeper bounty
    /// goes to whoever posted the median reading.
    Median { price: i64, bounty_owner: Pubkey },
    /// A reading is still missing after the deadline: settles INVALID (the
    /// settler takes the bounty).
    Invalid,
    /// Waiting for readings or for a challenge window.
    Wait,
}

pub fn settle_state(m: &Market, rd: Option<&PriceReadings>, now: i64, slot: u64) -> PriceSettle {
    let Some(end) = window_end(m) else { return PriceSettle::Wait };
    match rd {
        Some(r) if r.all_posted() => {
            if r.final_at(slot) {
                let a = r.anchors[r.median_index()];
                PriceSettle::Median { price: a.price, bounty_owner: a.by }
            } else {
                PriceSettle::Wait
            }
        }
        _ if now > end + predicant::instructions::resolve::INVALID_GRACE_SECS => PriceSettle::Invalid,
        _ => PriceSettle::Wait,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::PriceAnchor;

    fn market(close: i64) -> Market {
        use anchor_lang::{AnchorDeserialize, Space};
        let zeros = vec![0u8; Market::INIT_SPACE + 64];
        let mut m = Market::deserialize(&mut &zeros[..]).expect("zeroed market");
        m.close_ts = close;
        m.rule = Rule::PythPrice {
            feed_id: [0; 32],
            expo: -8,
            mint: Pubkey::default(),
            test: crate::PriceTest::Level { cmp: crate::Cmp::Gte, level: 0 },
            max_conf_bps: 100,
            max_delay_secs: 120,
            witnesses: vec![],
            threshold: 1,
        };
        m
    }

    #[test]
    fn an_update_fills_every_reading_time_it_is_first_for() {
        let m = market(1_000);
        // Published at +70 s with the previous update at +5 s: the first
        // update after +30 s and +60 s, a later one for close.
        assert_eq!(postable(&m, None, 1_070, 1_005, 1_075, 10), vec![0, 1, 2]);
        // Before +60 s nothing can go into the last slot yet.
        assert_eq!(postable(&m, None, 1_031, 1_029, 1_040, 10), vec![0, 1]);
        // Outside the window.
        assert!(postable(&m, None, 1_121, 1_119, 1_130, 10).is_empty());
    }

    #[test]
    fn median_settles_and_a_gap_goes_invalid() {
        let m = market(1_000);
        let a = |price, by| PriceAnchor { posted: true, canonical: true, price, publish_time: 1_000, end_slot: 0, by };
        let (x, y, z) = (Pubkey::new_unique(), Pubkey::new_unique(), Pubkey::new_unique());
        let mut r = PriceReadings { market: Pubkey::default(), bump: 0, anchors: [a(300, x), a(100, y), a(200, z)] };
        assert_eq!(settle_state(&m, Some(&r), 1_200, 5), PriceSettle::Median { price: 200, bounty_owner: z });
        r.anchors[2].posted = false;
        assert_eq!(settle_state(&m, Some(&r), 1_500, 5), PriceSettle::Wait);
        assert_eq!(settle_state(&m, Some(&r), 1_000 + 120 + predicant::instructions::resolve::INVALID_GRACE_SECS + 1, 5), PriceSettle::Invalid);
        assert_eq!(settle_state(&m, Some(&r), 1_000 + 120 + predicant::instructions::resolve::INVALID_GRACE_SECS, 5), PriceSettle::Wait);
    }
}
