//! The LMSR math over any input the fuzzer finds: no panic or overflow
//! anywhere in the range create_market allows, prices are probabilities that
//! sum to 1, buying moves the price the right way, complete sets cost exactly
//! their count, and the subsidy plus payments cover every outcome.
#![no_main]

use arbitrary::Arbitrary;
use libfuzzer_sys::fuzz_target;
use predicant::lmsr::{self, State, MAX_B};

const ONE: i128 = 1 << 64;

#[derive(Arbitrary, Debug)]
struct Input {
    b: u64,
    bps: u16,
    x: u64,
    y: u64,
    d: i64,
}

fuzz_target!(|i: Input| {
    let b = 1_000 + i.b % (MAX_B - 999);
    let bps = 100 + i.bps % 9_801;
    let (x, y) = ((i.x >> 14) as i128, (i.y >> 14) as i128); // up to 2^50 shares outstanding
    let d = (i.d >> 24) as i128; // a move of up to 2^40 shares either way
    let (qy, qn, subsidy) = lmsr::opening(b, bps);
    let s0 = State { q_yes: qy, q_no: qn, b };
    let s = s0.shifted(x, y);

    let p = lmsr::price_yes_q64(&s) as i128;
    let mirror = lmsr::price_yes_q64(&State { q_yes: s.q_no, q_no: s.q_yes, b }) as i128;
    assert!((0..=ONE).contains(&p));
    assert!((p + mirror - ONE).abs() <= 2, "prices {p} + {mirror} != 1");

    let moved = s.shifted(d, 0);
    if d > 0 {
        assert!(lmsr::price_yes_q64(&moved) >= lmsr::price_yes_q64(&s));
        assert!(lmsr::cost_q64(&moved) >= lmsr::cost_q64(&s));
    } else if d < 0 {
        assert!(lmsr::price_yes_q64(&moved) <= lmsr::price_yes_q64(&s));
    }
    assert_eq!(lmsr::cost_q64(&s.shifted(d, d)), lmsr::cost_q64(&s) + (d << 64));

    let net = lmsr::net_price_yes(&s, d);
    assert!(net >= lmsr::Fx::ZERO && net <= lmsr::Fx::ONE);

    let paid = lmsr::cost_q64(&s) - lmsr::cost_q64(&s0);
    assert!(((subsidy as i128) << 64) + paid >= x.max(y) << 64, "vault short: b {b}, bps {bps}, x {x}, y {y}");
});
