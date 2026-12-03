//! What an INVALID market pays: each YES token the market's own YES price at
//! the end of trading, averaged over time, and each NO token the rest.
//!
//! Paying half to every token made voiding a market worth money: at 95% YES a
//! NO token costs 0.05 and paid 0.50 on INVALID, so whoever could stall the
//! witnesses or knock the source over earned ten times their stake in cheap
//! tokens. Paying what the market said a token was worth takes that away:
//! holders get back about what their position was worth, and nobody gains by
//! forcing INVALID.
//!
//! The price is a time average, so one late batch can't set it. Every batch
//! clear folds in the price that held since the previous update, weighted by
//! how long it held: avg ← avg + (spot − avg) · Δt / (Δt + τ), τ = one hour.
//! A price that held for hours dominates; a spike that lasted one batch moves
//! the average by about Δt/τ of the gap (a few seconds in an hour). Only time
//! up to the end of trading counts.
//!
//! Markets opened before this rule (no average recorded) and retired question
//! markets keep paying half, so nobody's terms change mid-market.
//!
//! Solvency: with p in [0, 1], p·Y + (1 − p)·N ≤ max(Y, N) for the YES and NO
//! tokens that exist or are owed (Y, N). The LMSR subsidy and every clear's
//! solvency check already keep the vault at or above max(Y, N), so the vault
//! covers INVALID at any p. Redemptions round down and the creator's
//! reserve rounds up, so the rounding can never leave the vault short.

use crate::lmsr;

/// Parts per million: 1 collateral unit per token = 1_000_000.
pub const PPM: u32 = 1_000_000;
/// Half a unit: what INVALID pays markets that predate the average.
pub const HALF_PPM: u32 = 500_000;
/// The average's time constant: a price must hold about this long to count fully.
pub const PRICE_AVG_TAU_SECS: i64 = 3_600;

/// The YES price at state `s`, in parts per million (rounded to nearest).
pub fn spot_ppm(s: &lmsr::State) -> u32 {
    let p = lmsr::price_yes_q64(s); // Q64.64 in [0, 1]
    let v = (p * PPM as u128 + (1u128 << 63)) >> 64;
    v.min(PPM as u128) as u32
}

/// The average after `spot` held for `dt` seconds. Stays between `avg` and
/// `spot`; rounds toward `avg`.
pub fn advance(avg: u32, spot: u32, dt: i64) -> u32 {
    if dt <= 0 {
        return avg.min(PPM);
    }
    let diff = spot.min(PPM) as i128 - avg.min(PPM) as i128;
    let dt = dt as i128;
    let step = diff * dt / (dt + PRICE_AVG_TAU_SECS as i128);
    (avg.min(PPM) as i128 + step) as u32
}

/// One update of the running average: `spot` has held since `avg_ts`; fold it
/// in up to `now` or `trading_end`, whichever is earlier, since after trading
/// stops the price can't move and nothing later counts. Returns the new
/// average and its timestamp (unchanged when there's nothing to add).
pub fn fold(avg: u32, avg_ts: i64, spot: u32, now: i64, trading_end: i64) -> (u32, i64) {
    let until = now.min(trading_end);
    if until > avg_ts {
        (advance(avg, spot, until - avg_ts), until)
    } else {
        (avg, avg_ts)
    }
}

/// What redeeming `yes` and `no` tokens pays after INVALID at YES price
/// `yes_ppm`, rounded down.
pub fn payout(yes: u64, no: u64, yes_ppm: u32) -> u64 {
    let p = yes_ppm.min(PPM) as u128;
    let v = (yes as u128 * p + no as u128 * (PPM as u128 - p)) / PPM as u128;
    // ≤ max(yes, no), so it fits.
    v as u64
}

/// What all `yes` and `no` tokens can still claim after INVALID, rounded up:
/// the amount the vault must keep.
pub fn liability(yes: u128, no: u128, yes_ppm: u32) -> u128 {
    let p = yes_ppm.min(PPM) as u128;
    (yes * p + no * (PPM as u128 - p)).div_ceil(PPM as u128)
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOUR: i64 = 3_600;

    #[test]
    fn a_price_held_for_hours_dominates() {
        let mut avg = 500_000;
        // 80% for six hours, one clear a minute.
        for _ in 0..360 {
            avg = advance(avg, 800_000, 60);
        }
        assert!((avg as i64 - 800_000).abs() < 2_000, "{avg}");
    }

    #[test]
    fn a_late_spike_moves_it_little() {
        let mut avg = 950_000;
        for _ in 0..120 {
            avg = advance(avg, 950_000, 60);
        }
        // The last batch before the end of trading pushes the price to 5% and
        // holds for one 2-second batch.
        let after = advance(avg, 50_000, 2);
        assert!(after > 949_000, "{after}");
        // Even a spike held for five minutes moves it less than a tenth of the gap.
        let after5 = advance(avg, 50_000, 300);
        assert!(after5 > 950_000 - 90_000, "{after5}");
    }

    #[test]
    fn monotone_and_bounded() {
        for &(avg, dt) in &[(0u32, 1i64), (500_000, 60), (1_000_000, 3_600), (123_456, 86_400 * 365)] {
            let mut last = 0u32;
            for spot in (0..=PPM).step_by(50_000) {
                let v = advance(avg, spot, dt);
                assert!(v >= last, "monotone in spot");
                assert!(v >= avg.min(spot) && v <= avg.max(spot), "between avg and spot");
                last = v;
            }
        }
        assert_eq!(advance(700_000, 100_000, 0), 700_000, "no time, no change");
        assert_eq!(advance(700_000, 100_000, -5), 700_000);
        // Out-of-range inputs are clamped, extreme times don't overflow.
        assert!(advance(u32::MAX, u32::MAX, i64::MAX) <= PPM);
        assert!(advance(0, PPM, i64::MAX) >= PPM - 1, "an endless hold reaches the spot");
        assert_eq!(advance(0, PPM, HOUR), 500_000, "one τ: halfway");
    }

    #[test]
    fn payout_and_liability_round_safely() {
        assert_eq!(payout(10, 10, HALF_PPM), 10);
        assert_eq!(payout(3, 0, HALF_PPM), 1, "rounds down");
        assert_eq!(payout(1_000_000, 0, 800_000), 800_000);
        assert_eq!(payout(0, 1_000_000, 800_000), 200_000);
        assert_eq!(payout(u64::MAX, u64::MAX, 123_457), u64::MAX, "p·Y + (1 − p)·Y = Y");
        assert_eq!(payout(u64::MAX, 0, PPM), u64::MAX);
        assert_eq!(liability(3, 0, HALF_PPM), 2, "rounds up");
        assert_eq!(liability(7, 5, HALF_PPM), 6, "matches the old (Y + N) / 2 at half");
        // The sum of any split of holdings never exceeds the reserve.
        let p = 333_333;
        let holders = [(1u64, 2u64), (5, 0), (0, 7), (13, 11), (999_999, 1)];
        let paid: u128 = holders.iter().map(|&(y, n)| payout(y, n, p) as u128).sum();
        let (y, n) = holders.iter().fold((0u128, 0u128), |a, &(y, n)| (a.0 + y as u128, a.1 + n as u128));
        assert!(paid <= liability(y, n, p));
        assert!(liability(y, n, p) <= y.max(n), "never more than max(Y, N)");
    }

    #[test]
    fn spot_matches_the_lmsr_price() {
        assert_eq!(spot_ppm(&lmsr::State { q_yes: 0, q_no: 0, b: 1_000 }), HALF_PPM);
        let (qy, qn, _) = lmsr::opening(1_000_000_000, 8_000);
        let s = spot_ppm(&lmsr::State { q_yes: qy, q_no: qn, b: 1_000_000_000 });
        assert!((s as i64 - 800_000).abs() <= 2, "{s}");
        assert_eq!(spot_ppm(&lmsr::State { q_yes: 10_000_000, q_no: 0, b: 1 }), PPM);
        assert_eq!(spot_ppm(&lmsr::State { q_yes: 0, q_no: 10_000_000, b: 1 }), 0);
    }

    #[test]
    fn the_average_stops_at_the_end_of_trading() {
        // Trading ends at 10_000 (an early end of trading, well before close).
        let end = 10_000;
        // Before the end: time up to now counts.
        assert_eq!(fold(HALF_PPM, 6_400, 900_000, 8_000, end), (advance(HALF_PPM, 900_000, 1_600), 8_000));
        // Settled long after: only time up to the end counts, one τ here.
        let (avg, ts) = fold(HALF_PPM, 6_400, 900_000, 50_000, end);
        assert_eq!((avg, ts), (700_000, end));
        // Nothing more is added once the average has reached the end.
        assert_eq!(fold(avg, ts, 0, 90_000, end), (avg, ts));
        // Without the early end the same settlement would have counted far more time.
        assert!(fold(HALF_PPM, 6_400, 900_000, 50_000, i64::MAX).0 > avg);
    }
}
