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

/// Reading `a` can no longer change: posted, and either the feed's first update
/// at or after its time (canonical) or past its challenge window.
pub fn is_final(a: &crate::PriceAnchor, slot: u64) -> bool {
    a.posted && (a.canonical || slot >= a.end_slot)
}

/// Readings the live feed account can't supply any more but the feed's history
/// can (Hermes), each with the moment to ask for: the reading's time, since
/// Hermes answers with the first update at or after it, which is the update the
/// program wants. `live` is the live account's (publish time, previous publish
/// time), if it could be read.
///
/// - A missing reading, once the live account has moved past the reading
///   window (or can't be read and the window is over). Until then the live
///   account fills it.
/// - A posted reading an earlier update could still replace (it isn't the
///   first update at or after its time and its challenge window is open), when
///   the live account can't replace it. The first update closes the window.
///   With `own` (a keeper's key), readings it posted itself within
///   [`OWN_SLACK_SECS`] of their time are left to their window: a keeper on
///   time posts the live update a second or two after the reading time, and
///   replacing that changes nothing but how soon the reading is final.
pub fn from_history(m: &Market, rd: Option<&PriceReadings>, live: Option<(i64, i64)>, now: i64, slot: u64, own: Option<&Pubkey>) -> Vec<(u8, i64)> {
    let Some(end) = window_end(m) else { return vec![] };
    let live_slots = live.map(|(pt, prev)| postable(m, rd, pt, prev, now, slot)).unwrap_or_default();
    let mut out = vec![];
    for i in 0..PRICE_READINGS {
        let at = reading_time(m, i);
        if now < at || live_slots.contains(&(i as u8)) {
            continue;
        }
        let needed = match rd.map(|r| r.anchors[i]) {
            Some(a) if a.posted => !is_final(&a, slot) && !(own == Some(&a.by) && a.publish_time <= at + OWN_SLACK_SECS),
            _ => match live {
                Some((pt, _)) => pt > end,
                None => now > end,
            },
        };
        if needed {
            out.push((i as u8, at));
        }
    }
    out
}

/// See [`from_history`]: a keeper's own reading published at most this long
/// after its time isn't replaced from history.
pub const OWN_SLACK_SECS: i64 = 5;

/// How long after its time a missing reading counts as late (the keeper
/// normally posts it within seconds).
pub const READING_LATE_SECS: i64 = 60;

/// Readings still missing a minute after their time (or once the reading
/// window is over, if that comes first): from then on only the feed's history
/// can supply them, and the market settles INVALID if none arrives in the grace
/// period.
pub fn late_readings(m: &Market, rd: Option<&PriceReadings>, now: i64) -> Vec<u8> {
    let Some(end) = window_end(m) else { return vec![] };
    (0..PRICE_READINGS)
        .filter(|&i| !rd.is_some_and(|r| r.anchors[i].posted))
        .filter(|&i| now >= (reading_time(m, i) + READING_LATE_SECS).min(end))
        .map(|i| i as u8)
        .collect()
}

/// When a price market with a missing reading can be settled INVALID.
pub fn invalid_from(m: &Market) -> Option<i64> {
    window_end(m).map(|end| end + predicant::instructions::resolve::INVALID_GRACE_SECS)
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

    fn anchor(price: i64, publish_time: i64, canonical: bool, end_slot: u64) -> PriceAnchor {
        PriceAnchor { posted: true, canonical, price, publish_time, end_slot, by: Pubkey::default() }
    }

    fn readings(anchors: [Option<PriceAnchor>; 3]) -> PriceReadings {
        let none = PriceAnchor { posted: false, canonical: false, price: 0, publish_time: 0, end_slot: 0, by: Pubkey::default() };
        PriceReadings { market: Pubkey::default(), bump: 0, anchors: anchors.map(|a| a.unwrap_or(none)) }
    }

    #[test]
    fn history_is_asked_only_once_the_live_account_has_moved_past_the_window() {
        let m = market(1_000); // readings at 1000, 1030, 1060; window ends 1120
        // Nothing posted, the live account still inside the window: it fills them.
        assert!(from_history(&m, None, Some((1_065, 1_064)), 1_066, 10, None).is_empty());
        // Before the feed has reached a reading time, wait for it.
        assert!(from_history(&m, None, Some((999, 998)), 1_000, 10, None).is_empty());
        // The keeper was late (the incident: first look 16 min after close):
        // every reading comes from history, each at its own time.
        assert_eq!(from_history(&m, None, Some((1_960, 1_959)), 1_960, 10, None), vec![(0, 1_000), (1, 1_030), (2, 1_060)]);
        // The live account unreadable: only once the window is over.
        assert!(from_history(&m, None, None, 1_100, 10, None).is_empty());
        assert_eq!(from_history(&m, None, None, 1_121, 10, None).len(), 3);
        // Only the missing ones, and not before their time.
        let rd = readings([Some(anchor(5, 1_000, true, 0)), None, None]);
        assert_eq!(from_history(&m, Some(&rd), Some((1_200, 1_199)), 1_200, 10, None), vec![(1, 1_030), (2, 1_060)]);
        // Still asked during the INVALID grace, while the market is unsettled.
        assert_eq!(from_history(&m, Some(&rd), Some((50_000, 49_999)), 50_000, 10, None).len(), 2);
    }

    #[test]
    fn a_replaceable_reading_comes_from_history_only_when_the_live_account_cannot_replace_it() {
        let m = market(1_000);
        // Reading 0 posted from an update that wasn't the first after close (its
        // previous update was after close too); its window is open until slot 100.
        let rd = readings([Some(anchor(5, 1_002, false, 100)), Some(anchor(6, 1_030, true, 0)), Some(anchor(7, 1_060, true, 0))]);
        // The live account is later than the posted update: it can't replace it.
        assert_eq!(from_history(&m, Some(&rd), Some((1_070, 1_069)), 1_070, 50, None), vec![(0, 1_000)]);
        // An earlier live update can (the live path posts it): nothing from history.
        assert!(from_history(&m, Some(&rd), Some((1_001, 999)), 1_070, 50, None).is_empty());
        // Window over: final, nothing to do.
        assert!(from_history(&m, Some(&rd), Some((1_070, 1_069)), 1_070, 100, None).is_empty());
        // A keeper's own prompt reading is left to its window; a late one, or
        // someone else's, is replaced.
        let me = Pubkey::new_unique();
        let mut own = rd.clone();
        own.anchors[0].by = me;
        assert!(from_history(&m, Some(&own), Some((1_070, 1_069)), 1_070, 50, Some(&me)).is_empty());
        own.anchors[0].publish_time = 1_006;
        assert_eq!(from_history(&m, Some(&own), Some((1_070, 1_069)), 1_070, 50, Some(&me)), vec![(0, 1_000)]);
        assert_eq!(from_history(&m, Some(&rd), Some((1_070, 1_069)), 1_070, 50, Some(&me)), vec![(0, 1_000)]);
        // Canonical readings are final at once.
        let rd = readings([Some(anchor(5, 1_000, true, 0)), Some(anchor(6, 1_030, true, 0)), Some(anchor(7, 1_060, true, 0))]);
        assert!(from_history(&m, Some(&rd), Some((5_000, 4_999)), 5_000, 0, None).is_empty());
    }

    #[test]
    fn readings_count_as_late_a_minute_after_their_time() {
        let m = market(1_000);
        assert!(late_readings(&m, None, 1_059).is_empty());
        assert_eq!(late_readings(&m, None, 1_060), vec![0]);
        assert_eq!(late_readings(&m, None, 1_090), vec![0, 1]);
        // Reading 2 is due at +60 s and late at +120 s, when the window ends anyway.
        assert_eq!(late_readings(&m, None, 1_120), vec![0, 1, 2]);
        let rd = readings([Some(anchor(5, 1_000, true, 0)), None, Some(anchor(7, 1_060, true, 0))]);
        assert_eq!(late_readings(&m, Some(&rd), 2_000), vec![1]);
        assert_eq!(invalid_from(&m), Some(1_120 + predicant::instructions::resolve::INVALID_GRACE_SECS));
    }
}
