use anchor_lang::prelude::Pubkey;
use predicant::clearing;
use predicant::lmsr::{self, Fx};
use predicant::state::*;
use serde_json::{json, Value};
use std::str::FromStr;

use k256::ecdsa::SigningKey;

// Ethereum-style address of a k256 key, and an r ‖ s ‖ v signature with low s
// (the same as predicant-sdk's witness module).
fn address_of(key: &SigningKey) -> [u8; 20] {
    let point = key.verifying_key().to_encoded_point(false);
    let h = predicant::crypto::keccak(&[&point.as_bytes()[1..]]);
    let mut a = [0u8; 20];
    a.copy_from_slice(&h[12..]);
    a
}

fn sign(key: &SigningKey, digest: &[u8; 32]) -> [u8; 65] {
    let (sig, recid) = key.sign_prehash_recoverable(digest).expect("sign");
    let (sig, recid) = match sig.normalize_s() {
        Some(low) => (low, k256::ecdsa::RecoveryId::new(!recid.is_y_odd(), recid.is_x_reduced())),
        None => (sig, recid),
    };
    let mut out = [0u8; 65];
    out[..64].copy_from_slice(&sig.to_bytes());
    out[64] = 27 + recid.to_byte();
    out
}

fn f(x: Fx) -> f64 {
    x.to_num::<f64>()
}

fn order(side: u8, is_buy: bool, shares: u64, limit: u64) -> Order {
    Order { owner: Pubkey::default(), side, is_buy, shares, limit, state: order_state::PENDING, amount: 0, fee: 0 }
}

// Same as predicant-sdk quote::quote, without needing a full Market account.
fn quote(state: &lmsr::State, pending: &[Order], fee_bps: u16, side: u8, is_buy: bool, shares: u64, slippage_bps: u16) -> Value {
    let mut orders: Vec<Order> = pending.to_vec();
    orders.push(order(side, is_buy, shares, if is_buy { u64::MAX / 4 } else { 0 }));
    let (mask, c) = clearing::find_mask(state, &orders, fee_bps);
    let me = orders.len() - 1;
    if mask & (1 << me) != 0 {
        return Value::Null;
    }
    let fl = c.fills[me];
    let after = f(lmsr::price_yes(&state.shifted(c.d_yes, c.d_no)));
    let slip = |x: u64, up: bool| {
        let d = (x as u128 * slippage_bps as u128 / 10_000) as u64;
        if up { x.saturating_add(d) } else { x.saturating_sub(d) }
    };
    let lim = if is_buy { slip(fl.amount + fl.fee, true) } else { slip(fl.amount.saturating_sub(fl.fee), false) };
    json!({"side": side, "is_buy": is_buy, "shares": shares, "amount": fl.amount, "fee": fl.fee,
           "avg_price": fl.amount as f64 / shares as f64, "price_yes_after": after, "suggested_limit": lim,
           "price_yes_e12": c.price_yes.e12(), "price_no_e12": c.price_no.e12(), "mask": mask})
}

// Same as predicant-sdk quote::shares_for_budget.
fn budget(state: &lmsr::State, pending: &[Order], fee_bps: u16, side: u8, budget: u64, slippage_bps: u16) -> Value {
    let target = (budget as u128 * 10_000 / (10_000 + slippage_bps as u128)) as u64;
    let cost = |n: u64| -> Option<u64> {
        let q = quote(state, pending, fee_bps, side, true, n, 0);
        if q.is_null() { None } else { Some(q["amount"].as_u64().unwrap() + q["fee"].as_u64().unwrap()) }
    };
    let mut hi = target.max(1);
    for _ in 0..40 {
        match cost(hi) {
            Some(c) if c <= target => hi = hi.saturating_mul(2),
            _ => break,
        }
    }
    let mut lo = 0u64;
    let mut best = 0u64;
    for _ in 0..64 {
        if lo >= hi {
            break;
        }
        let mid = lo + (hi - lo).div_ceil(2);
        match cost(mid) {
            Some(c) if c <= target => {
                lo = mid;
                best = mid;
            }
            _ => hi = mid - 1,
        }
    }
    json!({"budget": budget, "slippage_bps": slippage_bps, "side": side, "shares": best, "cost": cost(best)})
}

const FEE: u16 = 200;

/// Price markets: the fixed source and checks, constants, and decimal_in_expo.
fn price_vectors(mint: &Pubkey) -> Value {
    use predicant::instructions::price as p;
    let decimals: Vec<Value> = [
        ("59555", -8), ("72.12", -8), ("0.241145", -8), ("1.123456789123", -8), ("146.37", -2), ("146.379", -2), ("7", 0), ("7.9", 0),
        ("", -8), ("-1", -8), ("1e5", -8), ("1.2.3", -8), (".5", -8), ("abc", -8), ("1,000", -8), ("5.", -8), ("00012.50", -8),
    ]
    .iter()
    .map(|(t, e)| json!({"text": t, "expo": e, "value": p::decimal_in_expo(t, *e).map(|v| v.to_string())}))
    .collect();
    // render::move_level: a move market's level once trading has opened, rounded the safe way.
    let move_levels: Vec<Value> = [
        (5_937_936_538_639i64, -8, -300), (5_861_990_259_999, -8, 200), (7_239_434_039, -8, 500), (7_047_281_457, -8, 200), (10_000_000_000, -8, 500),
        (10_000_000_000, -8, -500), (12_345_678, -8, 100), (12_345, -8, -100), (3, -8, 100), (12_345_678, -8, -9_999), (14_637, -2, 1), (14_637, -2, -1), (7, 0, 100_000), (99_999_999, -8, 1),
    ]
    .iter()
    .map(|(open, expo, bps)| json!({"open": open.to_string(), "expo": expo, "bps": bps, "level": predicant_sdk::render::move_level(*open, *expo, *bps)}))
    .collect();
    json!({
        "move_levels": move_levels,
        "mint": mint.to_string(),
        "price_sources": p::PRICE_SOURCES,
        "sources": (0..p::PRICE_SOURCES).map(|i| json!({
            "market_data_url": p::market_data_url(mint, i),
            "volume_check": predicant_sdk::view::check_json(&p::volume_check(mint, i)),
            "price_check": predicant_sdk::view::check_json(&p::price_check(mint, i)),
        })).collect::<Vec<_>>(),
        "min_daily_volume_usd": p::MIN_DAILY_VOLUME_USD,
        "volume_max_age_secs": p::VOLUME_MAX_AGE_SECS,
        "price_witness_window_secs": p::PRICE_WITNESS_WINDOW_SECS,
        "max_price_gap_bps": p::MAX_PRICE_GAP_BPS as i64,
        "open_price_max_age_secs": p::OPEN_PRICE_MAX_AGE_SECS,
        // What create_market accepts (instructions/create_market.rs validate), so the
        // app's defaults and checks can't drift from the program's.
        "create": {
            "min_price_delay_secs": predicant::instructions::create_market::MIN_PRICE_DELAY_SECS,
            "price_spacing_secs": PRICE_SPACING_SECS,
            "price_readings": PRICE_READINGS,
            "min_price_challenge_slots": predicant::instructions::create_market::MIN_PRICE_CHALLENGE_SLOTS,
            "min_web_challenge_slots": predicant::instructions::create_market::MIN_WEB_CHALLENGE_SLOTS,
            "max_challenge_slots": predicant::instructions::create_market::MAX_CHALLENGE_SLOTS,
            "min_batch_slots": predicant::instructions::create_market::MIN_BATCH_SLOTS,
            "max_fee_rate_bps": predicant::instructions::create_market::MAX_FEE_RATE_BPS,
            "min_trading_secs": predicant::instructions::create_market::MIN_TRADING_SECS,
            "min_no_window_secs": predicant::instructions::create_market::MIN_NO_WINDOW_SECS,
            "pre_close_halt_secs": PRE_CLOSE_HALT_SECS,
        },
        "decimals": decimals,
        "feeds": predicant_sdk::feeds::FEEDS.iter().map(|f| json!({"symbol": f.symbol, "feed_id": f.feed_id_hex, "account": f.account, "expo": f.expo, "mint": f.mint})).collect::<Vec<_>>(),
    })
}
const CREATED_TS: i64 = 1_795_000_000;

mod wire;

fn vectors() -> Value {
    let sol_feed = hex::decode("ef0d8b6fda2ceba41da15d4095d1da392a0d2f8ed0c6c7bc0f4cfac8c280b56d").unwrap();
    let mut feed_id = [0u8; 32];
    feed_id.copy_from_slice(&sol_feed);
    let mint = Pubkey::from_str("4zMMC9srt5Ri5X14GAgXhaHii3GnPAEERYPJgZJDncDU").unwrap();
    let acct = Pubkey::from_str("7UVimffxr9ow1uXYxsr4LHAcV58mLzhmwaeKvJ1pjLiE").unwrap();
    let creator = Pubkey::from_str("9WzDXwBbmkg8ZTbNMqUxvQRAyrZzDsGYdLVL9zYtAWWM").unwrap();
    let wsol = Pubkey::from_str("So11111111111111111111111111111111111111112").unwrap();
    let cbbtc = Pubkey::from_str("cbbtcf3aa214zXHbiAZQwf4122FBYbraNdFqgw4iMij").unwrap();
    let btc_feed = predicant_sdk::feeds::by_symbol("BTC/USD").unwrap().id();
    let four = vec![[0x11; 20], [0x22; 20], [0x33; 20], [0x44; 20]];
    // A price rule: feed, exponent, mint, test, limits and the opening panel.
    let price = |feed_id: [u8; 32], expo: i32, mint: Pubkey, test: PriceTest, max_conf_bps: u16, max_delay_secs: u32, witnesses: Vec<[u8; 20]>, threshold: u8| Rule::PythPrice {
        feed_id, expo, mint, test, max_conf_bps, max_delay_secs, witnesses, threshold,
    };
    let specs = vec![
        ("pyth", EventSpec { version: 1, rule: price(feed_id, -8, wsol, PriceTest::Level { cmp: Cmp::Gte, level: 8_000_000_000 }, 100, 60, four.clone(), 3), close_ts: 1_796_000_000 }),
        ("pyth_lt", EventSpec { version: 1, rule: price(feed_id, -2, cbbtc, PriceTest::Level { cmp: Cmp::Lt, level: -123 }, 250, 3600, vec![[0x01; 20]], 1), close_ts: 1_765_000_123 }),
        ("pyth_move_up", EventSpec { version: 1, rule: price(feed_id, -8, wsol, PriceTest::Move { bps: 500 }, 100, 120, four.clone(), 3), close_ts: 1_796_100_000 }),
        ("pyth_move_down", EventSpec { version: 1, rule: price(btc_feed, -8, cbbtc, PriceTest::Move { bps: -250 }, 50, 120, four[..3].to_vec(), 3), close_ts: 1_796_200_000 }),
        ("pyth_move_tiny", EventSpec { version: 1, rule: price(feed_id, -8, wsol, PriceTest::Move { bps: 1 }, 10_000, 86_400, vec![[0xaa; 20], [0xbb; 20], [0xcc; 20], [0xdd; 20], [0xee; 20]], 4), close_ts: 1_796_300_000 }),
        ("pyth_move_big_fall", EventSpec { version: 1, rule: price(feed_id, -8, wsol, PriceTest::Move { bps: -9_999 }, 100, 120, four.clone(), 4), close_ts: 1_796_300_001 }),
        ("pyth_range", EventSpec { version: 1, rule: price(btc_feed, -8, cbbtc, PriceTest::Range { low: 9_000_000_000_000, high: 9_512_345_678_900 }, 100, 120, four.clone(), 3), close_ts: 1_796_400_000 }),
        ("pyth_range_unknown_feed", EventSpec { version: 1, rule: price([0xab; 32], -6, mint, PriceTest::Range { low: 0, high: 1 }, 100, 120, four.clone(), 3), close_ts: 1_796_500_000 }),
        ("supply", EventSpec { version: 1, rule: Rule::TokenSupply { mint, cmp: Cmp::Gt, threshold: 1_000_000_000_000 }, close_ts: 1_800_000_000 }),
        ("balance", EventSpec { version: 1, rule: Rule::TokenBalance { account: acct, cmp: Cmp::Gte, threshold: 10_000_000_000 }, close_ts: 1_797_000_000 }),
        ("web_text", EventSpec { version: 1, rule: Rule::WebProof {
            sources: vec![SourceSpec { url: "https://example.org/news/launch".into(),
            check: WebCheck::TextContains { text: "Launched ✓ Café".into(), marker: "Example News".into(), visible: true, case_insensitive: false } }],
            sources_needed: 1,
            witnesses: vec![[0x11; 20], [0x22; 20], [0x33; 20]],
            threshold: 3, max_age_secs: 120, grace_secs: 3600, mode: WebMode::BeforeDeadline, observe_after: 0,
        }, close_ts: 1_799_000_000 }),
        ("web_espn", EventSpec { version: 1, rule: Rule::WebProof {
            sources: vec![SourceSpec { url: "https://site.api.espn.com/apis/site/v2/sports/basketball/nba/summary?event=401704567".into(),
            check: WebCheck::Json {
                guard: Some(JsonGuard { select: JsonSelect::Pointer { pointer: "/header/competitions/0/status/type/completed".into() }, value: "true".into() }),
                select: JsonSelect::Find { array: "/header/competitions/0/competitors".into(), key: "/team/abbreviation".into(), key_value: "\"BOS\"".into(), field: "/winner".into() },
                test: JsonTest::Equals { value: "true".into() },
            } }],
            sources_needed: 1,
            witnesses: vec![[0xaa; 20], [0xbb; 20], [0xcc; 20], [0xdd; 20]],
            threshold: 3, max_age_secs: 300, grace_secs: 86_400, mode: WebMode::FinalResult, observe_after: 1_799_109_000,
        }, close_ts: 1_799_100_000 }),
        ("web_number", EventSpec { version: 1, rule: Rule::WebProof {
            sources: vec![SourceSpec { url: "https://api.weather.gov/stations/KNYC/observations/latest".into(),
            check: WebCheck::Json {
                guard: None,
                select: JsonSelect::Pointer { pointer: "/properties/temperature/value".into() },
                test: JsonTest::Number { cmp: Cmp::Gte, value: -125, decimals: 1, allow_string: true },
            } }],
            sources_needed: 1,
            witnesses: vec![[0x01; 20]],
            threshold: 1, max_age_secs: 600, grace_secs: 7200, mode: WebMode::BeforeDeadline, observe_after: 1_799_150_000,
        }, close_ts: 1_799_200_000 }),
        ("pyth_ne", EventSpec { version: 1, rule: price(feed_id, 0, wsol, PriceTest::Level { cmp: Cmp::Ne, level: 5 }, 1, 1, four[..3].to_vec(), 3), close_ts: 1_765_000_000 }),
        // The program's own volume check (JsonTest::Floor), read by a price market's witnesses.
        ("web_floor", EventSpec { version: 1, rule: Rule::WebProof {
            sources: vec![SourceSpec { url: predicant::instructions::price::market_data_url(&wsol, 0),
            check: predicant::instructions::price::volume_check(&wsol, 0) }],
            sources_needed: 1,
            witnesses: four.clone(),
            threshold: 3, max_age_secs: 600, grace_secs: 3600, mode: WebMode::FinalResult, observe_after: 0,
        }, close_ts: 1_796_600_000 }),
        ("web_floor_lt", EventSpec { version: 1, rule: Rule::WebProof {
            sources: vec![SourceSpec { url: "https://api.example.org/v1/level".into(),
            check: WebCheck::Json {
                guard: None,
                select: JsonSelect::Find { array: "/items".into(), key: "/id".into(), key_value: "7".into(), field: "/value".into() },
                test: JsonTest::Floor { cmp: Cmp::Lt, value: -42 },
            } }],
            sources_needed: 1,
            witnesses: vec![[0x05; 20]],
            threshold: 1, max_age_secs: 300, grace_secs: 600, mode: WebMode::BeforeDeadline, observe_after: 1_796_650_000,
        }, close_ts: 1_796_700_000 }),
        // Two sources, both must agree: MLB's own Stats API and ESPN's summary of the same game, by side.
        ("web_two_all", EventSpec { version: 1, rule: Rule::WebProof {
            sources: vec![
                SourceSpec {
                    url: "https://statsapi.mlb.com/api/v1/schedule?sportId=1&gamePk=778412".into(),
                    check: WebCheck::Json {
                        guard: Some(JsonGuard {
                            select: JsonSelect::Find { array: "/dates/0/games".into(), key: "/gamePk".into(), key_value: "778412".into(), field: "/status/abstractGameState".into() },
                            value: "\"Final\"".into(),
                        }),
                        select: JsonSelect::Find { array: "/dates/0/games".into(), key: "/gamePk".into(), key_value: "778412".into(), field: "/teams/home/isWinner".into() },
                        test: JsonTest::Equals { value: "true".into() },
                    },
                },
                SourceSpec {
                    url: "https://site.api.espn.com/apis/site/v2/sports/baseball/mlb/summary?event=401816943".into(),
                    check: WebCheck::Json {
                        guard: Some(JsonGuard { select: JsonSelect::Pointer { pointer: "/header/competitions/0/status/type/completed".into() }, value: "true".into() }),
                        select: JsonSelect::Find { array: "/header/competitions/0/competitors".into(), key: "/homeAway".into(), key_value: "\"home\"".into(), field: "/winner".into() },
                        test: JsonTest::Equals { value: "true".into() },
                    },
                },
            ],
            sources_needed: 2,
            witnesses: vec![[0xaa; 20], [0xbb; 20], [0xcc; 20], [0xdd; 20]],
            threshold: 3, max_age_secs: 300, grace_secs: 172_800, mode: WebMode::FinalResult, observe_after: 1_799_310_000,
        }, close_ts: 1_799_300_000 }),
        // Two sources, any one is enough (a before-deadline reading; one text check, one JSON check).
        ("web_two_any", EventSpec { version: 1, rule: Rule::WebProof {
            sources: vec![
                SourceSpec {
                    url: "https://api.weather.gov/stations/KNYC/observations/latest".into(),
                    check: WebCheck::Json {
                        guard: None,
                        select: JsonSelect::Pointer { pointer: "/properties/temperature/value".into() },
                        test: JsonTest::Number { cmp: Cmp::Gte, value: 300, decimals: 1, allow_string: false },
                    },
                },
                SourceSpec {
                    url: "https://example.org/weather/central-park".into(),
                    check: WebCheck::TextContains { text: "30 °C".into(), marker: "Central Park".into(), visible: true, case_insensitive: true },
                },
            ],
            sources_needed: 1,
            witnesses: vec![[0x11; 20], [0x22; 20], [0x33; 20], [0x44; 20]],
            threshold: 3, max_age_secs: 300, grace_secs: 21_600, mode: WebMode::BeforeDeadline, observe_after: 0,
        }, close_ts: 1_799_400_000 }),
        // Three sources, at least two must agree.
        ("web_three_two", EventSpec { version: 1, rule: Rule::WebProof {
            sources: vec![
                SourceSpec { url: predicant::instructions::price::market_data_url(&wsol, 0), check: predicant::instructions::price::volume_check(&wsol, 0) },
                SourceSpec { url: predicant::instructions::price::market_data_url(&wsol, 1), check: predicant::instructions::price::volume_check(&wsol, 1) },
                SourceSpec {
                    url: "https://api.example.org/v1/level".into(),
                    check: WebCheck::Json {
                        guard: None,
                        select: JsonSelect::Find { array: "/items".into(), key: "/id".into(), key_value: "7".into(), field: "/value".into() },
                        test: JsonTest::Floor { cmp: Cmp::Lt, value: -42 },
                    },
                },
            ],
            sources_needed: 2,
            witnesses: four.clone(),
            threshold: 3, max_age_secs: 600, grace_secs: 3600, mode: WebMode::FinalResult, observe_after: 0,
        }, close_ts: 1_799_500_000 }),
        // The ESPN template on a soccer game: its rule text says a draw is NO.
        ("web_soccer", EventSpec { version: 1, rule: Rule::WebProof {
            sources: vec![SourceSpec { url: "https://site.api.espn.com/apis/site/v2/sports/soccer/fra.1/summary?event=401876370".into(),
            check: WebCheck::Json {
                guard: Some(JsonGuard { select: JsonSelect::Pointer { pointer: "/header/competitions/0/status/type/completed".into() }, value: "true".into() }),
                select: JsonSelect::Find { array: "/header/competitions/0/competitors".into(), key: "/team/abbreviation".into(), key_value: "\"PSG\"".into(), field: "/winner".into() },
                test: JsonTest::Equals { value: "true".into() },
            } }],
            sources_needed: 1,
            witnesses: four.clone(),
            threshold: 3, max_age_secs: 300, grace_secs: 172_800, mode: WebMode::FinalResult, observe_after: 1_797_092_100,
        }, close_ts: 1_797_092_100 }),
        // The cricket template (a Test: the longest grace): "post" guard, the string "true".
        ("web_cricket", EventSpec { version: 1, rule: Rule::WebProof {
            sources: vec![SourceSpec { url: "https://site.api.espn.com/apis/site/v2/sports/cricket/24270/summary?event=1528711".into(),
            check: WebCheck::Json {
                guard: Some(JsonGuard { select: JsonSelect::Pointer { pointer: "/header/competitions/0/status/type/state".into() }, value: "\"post\"".into() }),
                select: JsonSelect::Find { array: "/header/competitions/0/competitors".into(), key: "/team/abbreviation".into(), key_value: "\"AUS\"".into(), field: "/winner".into() },
                test: JsonTest::Equals { value: "\"true\"".into() },
            } }],
            sources_needed: 1,
            witnesses: four.clone(),
            threshold: 3, max_age_secs: 300, grace_secs: 604_800, mode: WebMode::FinalResult, observe_after: 1_796_782_800,
        }, close_ts: 1_796_782_800 }),
        // The create page's world-weather template: an airport's METAR report, whole °C.
        ("web_metar", EventSpec { version: 1, rule: Rule::WebProof {
            sources: vec![SourceSpec { url: "https://aviationweather.gov/api/data/metar?ids=EGLL&format=json".into(),
                check: WebCheck::Json { guard: None, select: JsonSelect::Pointer { pointer: "/0/temp".into() }, test: JsonTest::Number { cmp: Cmp::Gte, value: 12, decimals: 0, allow_string: false } } }],
            sources_needed: 1,
            witnesses: four.clone(),
            threshold: 3, max_age_secs: 300, grace_secs: 21_600, mode: WebMode::BeforeDeadline, observe_after: 0,
        }, close_ts: 1_796_752_800 }),
        // The create page's exchange-rate template: the ECB's euro reference rate on one day.
        ("web_ecb", EventSpec { version: 1, rule: Rule::WebProof {
            sources: vec![SourceSpec { url: "https://data-api.ecb.europa.eu/service/data/EXR/D.INR.EUR.SP00.A?startPeriod=2026-12-15&endPeriod=2026-12-15&format=jsondata".into(),
                check: WebCheck::Json {
                    guard: Some(JsonGuard { select: JsonSelect::Pointer { pointer: "/structure/dimensions/observation/0/values/0/id".into() }, value: "\"2026-12-15\"".into() }),
                    select: JsonSelect::Pointer { pointer: "/dataSets/0/series/0:0:0:0:0/observations/0/0".into() },
                    test: JsonTest::Number { cmp: Cmp::Gte, value: 1_010_000, decimals: 4, allow_string: false },
                } }],
            sources_needed: 1,
            witnesses: four.clone(),
            threshold: 3, max_age_secs: 300, grace_secs: 259_200, mode: WebMode::FinalResult, observe_after: 1_797_346_800,
        }, close_ts: 1_797_346_800 }),
    ];
    let mut ev = serde_json::Map::new();
    for (name, s) in &specs {
        let bytes = anchor_lang::prelude::borsh::to_vec(s).unwrap();
        let id = s.event_id();
        let (market, _) = Pubkey::find_program_address(&[b"market", &id, creator.as_ref()], &predicant::ID);
        let (batch3, _) = Pubkey::find_program_address(&[b"batch", market.as_ref(), &3u64.to_le_bytes()], &predicant::ID);
        let (yes, _) = Pubkey::find_program_address(&[b"yes", market.as_ref()], &predicant::ID);
        let (web_record, _) = Pubkey::find_program_address(&[WebProofRecord::SEED, market.as_ref()], &predicant::ID);
        ev.insert(name.to_string(), json!({"borsh": hex::encode(&bytes), "event_id": hex::encode(id),
            "market": market.to_string(), "batch3": batch3.to_string(), "yes_mint": yes.to_string(),
            "web_record": web_record.to_string(),
            "title": predicant_sdk::render::title(&s.rule, s.close_ts, 6),
            "rule_text": predicant_sdk::render::rule_text(&s.rule, s.close_ts),
            "rule_symbolic": predicant_sdk::view::rule_symbolic(&s.rule, s.close_ts, CREATED_TS),
            "rule_json": predicant_sdk::view::rule_json(&s.rule)}));
    }

    // A retired question market: still shown, never created.
    let question = Rule::Question { text: "Will \"it\" ship?".into(), source: "example.org".into(), proposal_bond: 5 };
    let retired = json!({"close_ts": 1_798_000_000i64, "title": predicant_sdk::render::title(&question, 1_798_000_000, 6),
        "rule_text": predicant_sdk::render::rule_text(&question, 1_798_000_000),
        "rule_symbolic": predicant_sdk::view::rule_symbolic(&question, 1_798_000_000, CREATED_TS),
        "rule_json": predicant_sdk::view::rule_json(&question)});

    // LMSR
    let mut costs = vec![];
    for (qy, qn, b) in [(0i128, 0i128, 100_000_000u64), (5_000_000_000, 0, 1_000_000_000), (0, 3_000_000_000, 1_000_000_000), (-2_000_000_000, 7_000_000_000, 1_000_000_000), (69_314_718, 0, 100_000_000), (123_456_789, 98_765_432, 50_000_000)] {
        let s = lmsr::State { q_yes: qy, q_no: qn, b };
        costs.push(json!({"q_yes": qy.to_string(), "q_no": qn.to_string(), "b": b, "cost": f(lmsr::cost(&s)), "price_yes": f(lmsr::price_yes(&s))}));
    }
    let mut openings = vec![];
    for (b, bps) in [(100_000_000u64, 5000u16), (100_000_000, 7300), (100_000_000, 2500), (50_000_000, 100), (1_000_000_000, 9900), (250_000_000, 6200)] {
        let (qy, qn, sub) = lmsr::opening(b, bps);
        openings.push(json!({"b": b, "bps": bps, "q_yes": qy.to_string(), "q_no": qn.to_string(), "subsidy": sub}));
    }
    let mut splits = vec![];
    for (qy, qn, b, dy, dn) in [(0i128, 0i128, 50_000_000u64, 20_000_000i128, 20_000_000i128), (0, 0, 50_000_000, 30_000_000, -10_000_000), (99_000_000, 0, 100_000_000, 15_000_000, 0), (0, 40_000_000, 100_000_000, -5_000_000, 12_000_000)] {
        let s = lmsr::State { q_yes: qy, q_no: qn, b };
        let sp = lmsr::split(&s, dy, dn);
        splits.push(json!({"q_yes": qy.to_string(), "q_no": qn.to_string(), "b": b, "d_yes": dy.to_string(), "d_no": dn.to_string(),
            "yes": f(sp.yes), "no": f(sp.no), "price_yes_after": f(sp.price_yes_after), "mid_price_yes": f(sp.mid_price_yes)}));
    }

    // Clearing and quotes
    let (qy, qn, _) = lmsr::opening(100_000_000, 6200);
    let st = lmsr::State { q_yes: qy, q_no: qn, b: 100_000_000 };
    let pending = vec![order(side::YES, true, 10_000_000, 9_000_000), order(side::NO, true, 4_000_000, 2_000_000), order(side::YES, false, 2_000_000, 1_000_000)];
    let mut quotes = vec![];
    for (sd, buy, sh, slip) in [(side::YES, true, 25_000_000u64, 100u16), (side::NO, true, 25_000_000, 200), (side::YES, false, 3_000_000, 100), (side::NO, false, 1_000_000, 0)] {
        quotes.push(json!({"side": sd, "is_buy": buy, "shares": sh, "slippage_bps": slip, "with_pending": quote(&st, &pending, FEE, sd, buy, sh, slip), "alone": quote(&st, &[], FEE, sd, buy, sh, slip)}));
    }
    let strict = vec![
        order(side::YES, true, 20_000_000, 20_000_000),
        order(side::YES, true, 20_000_000, 9_000_000),
        order(side::YES, true, 20_000_000, 20_000_000),
    ];
    let (mask, c) = clearing::find_mask(&lmsr::State { q_yes: 0, q_no: 0, b: 50_000_000 }, &strict, 0);
    let fills: Vec<Value> = c.fills.iter().map(|x| json!({"state": x.state, "amount": x.amount, "fee": x.fee})).collect();
    // Mixed groups: two strict YES buys, a strict NO sell and loose orders.
    let mixed = vec![
        order(side::YES, true, 30_000_000, 30_000_000),
        order(side::YES, true, 30_000_000, 8_000_000),
        order(side::NO, false, 10_000_000, 9_000_000),
        order(side::YES, true, 25_000_000, 9_000_000),
        order(side::NO, true, 12_000_000, 12_000_000),
        order(side::NO, false, 5_000_000, 0),
    ];
    let (mmask, mc) = clearing::find_mask(&st, &mixed, FEE);
    let mfills: Vec<Value> = mc.fills.iter().map(|x| json!({"state": x.state, "amount": x.amount, "fee": x.fee})).collect();
    let budgets = vec![
        budget(&st, &[], FEE, side::YES, 25_000_000, 100),
        budget(&st, &pending, FEE, side::NO, 10_000_000, 300),
        budget(&st, &pending, FEE, side::YES, 500_000_000, 50),
    ];
    let full: Vec<Order> = (0..32).map(|_| order(side::YES, true, 1_000_000, 1_000_000)).collect();
    let full_quote = quote(&st, &full[..31], FEE, side::YES, true, 1_000_000, 0);

    // The trading fee on one fill (clearing::fee), across prices, amounts and rates.
    let mut fees = vec![];
    for (amount, num, rate) in [
        (500_000u128, 500_000_000_000u128, 200u16),
        (1_000_000, 500_000_000_000, 200),
        (950_000, 950_000_000_000, 200),
        (50_000, 50_000_000_000, 200),
        (123_456_789, 617_283_950_617, 700),
        (1, 999_999_999_999, 700),
        (7, 1, 1),
        (10_000_000, 0, 200),
        (10_000_000, 1_000_000_000_000, 200),
        (0, 400_000_000_000, 200),
        (999_999_999_999, 333_333_333_334, 0),
        (18_446_744_073_709, 734_000_000_001, 450),
    ] {
        let p = clearing::GroupPrice { num, den: clearing::E12 };
        fees.push(json!({"amount": amount.to_string(), "num": num.to_string(), "den": clearing::E12.to_string(), "rate_bps": rate,
            "fee": clearing::fee(amount, p, rate).unwrap().to_string()}));
    }

    // A witness statement: its borsh bytes, digest and a signature that recovers to the witness.
    let key = SigningKey::from_slice(&[7u8; 32]).unwrap();
    let address = address_of(&key);
    let by = |name: &str| specs.iter().find(|(n, _)| *n == name).unwrap().1.rule.clone();
    let espn = match &by("web_espn") { Rule::WebProof { sources, .. } => (sources[0].url.clone(), sources[0].check.clone()), _ => unreachable!() };
    let text = match &by("web_text") { Rule::WebProof { sources, .. } => (sources[0].url.clone(), sources[0].check.clone()), _ => unreachable!() };
    let floor = match &by("web_floor") { Rule::WebProof { sources, .. } => (sources[0].url.clone(), sources[0].check.clone()), _ => unreachable!() };
    let mut witness_vectors = vec![];
    for (i, (url, check, extracted, result)) in [
        (espn.0.clone(), espn.1.clone(), "true".to_string(), web_result::HOLDS),
        (text.0.clone(), text.1.clone(), "Launched ✓ Café".to_string(), web_result::HOLDS),
        (espn.0.clone(), espn.1.clone(), "false".to_string(), web_result::DOES_NOT_HOLD),
        (floor.0.clone(), floor.1.clone(), "294010286.63858014".to_string(), web_result::HOLDS),
    ].into_iter().enumerate() {
        let statement = WebStatement {
            version: 2,
            url,
            check,
            fetched_at: 1_799_000_100 + i as i64,
            http_status: 200,
            content_sha256: [0x5a + i as u8; 32],
            extracted,
            result,
        };
        let bytes = anchor_lang::prelude::borsh::to_vec(&statement).unwrap();
        let digest = predicant::instructions::witness::statement_digest(&statement).unwrap();
        let sig = sign(&key, &digest);
        let recovered = predicant::crypto::recover_address(&digest, &sig).unwrap();
        assert_eq!(recovered, address);
        witness_vectors.push(json!({"fetched_at": statement.fetched_at, "http_status": statement.http_status,
            "content_sha256": hex::encode(statement.content_sha256), "extracted": statement.extracted, "result": result,
            "spec": match i { 1 => "web_text", 3 => "web_floor", _ => "web_espn" },
            "borsh": hex::encode(&bytes), "digest": hex::encode(digest), "signature": hex::encode(sig), "address": hex::encode(address)}));
    }
    let host = "Site.API.ESPN.com";
    let lower = host.to_ascii_lowercase();
    let hh = host_hash(&lower);
    let (source_pda, _) = Pubkey::find_program_address(&[WebSource::SEED, hh.as_ref()], &predicant::ID);
    let (witness_pda, _) = Pubkey::find_program_address(&[Witness::SEED, address.as_ref()], &predicant::ID);
    let pdas = json!({"host": host, "host_hash": hex::encode(hh), "source": source_pda.to_string(), "witness_address": hex::encode(address), "witness": witness_pda.to_string()});

    // ---------------------------------------------------------------- exact LMSR and the batch price
    let states: Vec<(i128, i128, u64)> = vec![
        (0, 0, 100_000_000), (qy, qn, 100_000_000), (5_000_000_000, 0, 1_000_000_000), (-2_000_000_000, 7_000_000_000, 1_000_000_000),
        (182_178_141, 0, 174_000_000), (123_456_789, 98_765_432, 50_000_000), (0, 4_400_000_000, 100_000_000), (9_000_000_000_000, 0, 1_000),
    ];
    let mut exact = vec![];
    for &(qy0, qn0, b) in &states {
        let s = lmsr::State { q_yes: qy0, q_no: qn0, b };
        let nets: Vec<Value> = [0i128, 1, -1, 1_000_000, -1_000_000, 37_500_000, -37_500_000, 250_000_000, -250_000_000, 3_000_000_000]
            .iter()
            .map(|&d| {
                let p = lmsr::net_price_yes(&s, d);
                let up = clearing::side_price(1, p);
                let down = clearing::side_price(-1, p);
                let no_up = clearing::side_price(1, Fx::ONE - p);
                json!({"d_net": d.to_string(), "p_bits": p.to_bits().to_string(), "side_up": up.num.to_string(), "side_down": down.num.to_string(), "no_up": no_up.num.to_string()})
            })
            .collect();
        exact.push(json!({"q_yes": qy0.to_string(), "q_no": qn0.to_string(), "b": b.to_string(),
            "cost_q64": lmsr::cost_q64(&s).to_string(), "price_yes_q64": lmsr::price_yes_q64(&s).to_string(),
            "price_yes_bits": lmsr::price_yes(&s).to_bits().to_string(), "nets": nets}));
    }

    // ---------------------------------------------------------------- find_mask on many batches
    let o = |sd: u8, buy: bool, sh: u64, lim: u64| order(sd, buy, sh, lim);
    let mut batches: Vec<(String, lmsr::State, u16, Vec<Order>)> = vec![];
    let z = lmsr::State { q_yes: 0, q_no: 0, b: 100_000_000 };
    // Ties: equal per-share limits are kept or left out together, whatever the arrival order.
    let big = o(side::YES, true, 100_000_000, 60_000_000);
    let small = o(side::YES, true, 1_000_000, 600_000);
    batches.push(("tie".into(), z, 0, vec![big, small]));
    batches.push(("tie_swapped".into(), z, 0, vec![small, big]));
    let mixed5 = vec![
        o(side::YES, true, 30_000_000, 18_000_000), o(side::NO, true, 30_000_000, 12_000_000), o(side::YES, false, 10_000_000, 6_000_000),
        o(side::NO, true, 5_000_000, 3_000_000), o(side::YES, true, 5_000_000, 3_000_000),
    ];
    let mut rev = mixed5.clone();
    rev.reverse();
    batches.push(("mixed5".into(), z, 200, mixed5.clone()));
    batches.push(("mixed5_reversed".into(), z, 200, rev));
    let mut rot = mixed5.clone();
    rot.rotate_left(2);
    batches.push(("mixed5_rotated".into(), z, 200, rot));
    // Complete sets sold into a batch with a large YES buy.
    batches.push(("complete_sets".into(), z, 0, vec![o(side::YES, true, 1_000_000_000, 2_000_000_000), o(side::YES, false, 1_000_000_000, 0), o(side::NO, false, 1_000_000_000, 0)]));
    // Re-admission (clearing.rs tests): an order that can never fill can't push a victim out.
    let b1 = lmsr::State { q_yes: 0, q_no: 0, b: 1_000_000_000 };
    batches.push(("readmit_victim".into(), b1, 200, vec![o(side::YES, true, 10_000_000, 5_113_125), o(side::NO, false, 41_000_000, 41_000_000)]));
    let b2 = lmsr::State { q_yes: 182_178_141, q_no: 0, b: 174_000_000 };
    batches.push(("readmit_fillable".into(), b2, 0, vec![o(side::YES, false, 12_000_000, 7_998_908), o(side::NO, true, 61_000_000, 17_506_632), o(side::YES, false, 79_000_000, 49_798_100)]));
    // Nets out exactly (d_net = 0): the marginal price.
    batches.push(("nets_out".into(), st, FEE, vec![o(side::YES, true, 20_000_000, 20_000_000), o(side::NO, true, 20_000_000, 20_000_000)]));
    // Deterministic pseudo-random batches (an LCG), mixing groups, ties and strict limits.
    let mut seed: u64 = 0x5eed_1234;
    let mut next = move || {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (seed >> 33) as u64
    };
    for i in 0..60 {
        let b = 20_000_000 + next() % 400_000_000;
        let q0 = (next() % 600_000_000) as i128 - 300_000_000;
        let stx = lmsr::State { q_yes: q0.max(0), q_no: (-q0).max(0), b };
        let fee = [0u16, 100, 200, 700][(next() % 4) as usize];
        let n = 1 + (next() % 12) as usize;
        let mut orders = vec![];
        for _ in 0..n {
            let sd = if next() % 2 == 0 { side::YES } else { side::NO };
            let buy = next() % 3 != 0;
            let sh = (1 + next() % 80) * 1_000_000;
            // Per-share limit around the price, on a coarse grid so ties happen.
            let per = (5 + next() % 19) * 5; // cents: 25..115 in steps of 5
            let lim = if buy { sh * per / 100 } else { sh * per.saturating_sub(40) / 100 };
            orders.push(o(sd, buy, sh, lim.min(sh + sh / 50 + 1)));
        }
        batches.push((format!("random_{i}"), stx, fee, orders));
    }
    let clearings: Vec<Value> = batches
        .iter()
        .map(|(name, sx, fee, orders)| {
            let (mask, c) = clearing::find_mask(sx, orders, *fee);
            json!({
                "name": name, "q_yes": sx.q_yes.to_string(), "q_no": sx.q_no.to_string(), "b": sx.b.to_string(), "fee_bps": fee,
                "orders": orders.iter().map(|x| json!({"side": x.side, "is_buy": x.is_buy, "shares": x.shares.to_string(), "limit": x.limit.to_string()})).collect::<Vec<_>>(),
                "mask": mask,
                "price_yes_num": c.price_yes.num.to_string(), "price_no_num": c.price_no.num.to_string(),
                "fills": c.fills.iter().map(|x| json!({"state": x.state, "amount": x.amount.to_string(), "fee": x.fee.to_string()})).collect::<Vec<_>>(),
            })
        })
        .collect();

    // ---------------------------------------------------------------- web-proof thresholds and hosts
    let thresholds: Vec<Value> = (1..=5usize)
        .flat_map(|n| {
            (1..=n as u8).map(move |k| {
                let f = predicant::instructions::web::fault_tolerance(n, k);
                // create_market::validate: 1 <= k <= min(n, 4) and n >= 3f + 1.
                let valid = k <= 4 && n >= 3 * f + 1;
                json!({"n": n, "k": k, "f": f, "challenge": predicant::instructions::web::challenge_threshold(n, k), "valid": valid})
            })
        })
        .collect();
    let hosts: Vec<Value> = [
        "https://statsapi.mlb.com/api?x=1", "https://API.Weather.gov:443/x", "https://user:pw@evil.com/", "https://good.com:pw@evil.com/",
        "https://evil.com\\@good.com/", "https://good.com:8443/", "https://[::1]/", "https://localhost/", "http://good.com/", "https://g%6fod.com/",
        "https://site.api.espn.com/apis/site/v2/sports/basketball/nba/summary?event=1", "https://a-b.example.org#frag", "https://example.org/path\\x",
    ]
    .iter()
    .map(|u| json!({"url": u, "host": url_host(u)}))
    .collect();

    // Market tags: the program's own normalizer, one tag and whole lists.
    let tag_result = |r: Result<String, predicant::tags::TagError>| match r {
        Ok(t) => json!({"tag": t}),
        Err(e) => json!({"error": e.code()}),
    };
    let one_tags: Vec<Value> = [
        "nba", "NBA", "Sol-Price-2027", "a", "0", "xxxxxxxxxxxxxxxxxxxxxxxx", "xxxxxxxxxxxxxxxxxxxxxxxxx", "", " nba", "nba ",
        "nba playoffs", "nba_playoffs", "café", "ÉTÉ", "ＮＢＡ", "İ", "ß", "a.b", "nba!", "-nba", "nba-", "nba--finals", "-", "--",
        "a-b-c", "a--!", "!--", "é-", "2027", "q4-earnings", "\u{0}", "tab\t", "ééééééééééééé",
    ]
    .iter()
    .map(|t| json!({"input": t, "result": tag_result(predicant::tags::normalize_tag(t))}))
    .collect();
    let list_tags: Vec<Value> = [
        vec![], vec!["nba"], vec!["NBA", "Playoffs"], vec!["a", "b", "c"], vec!["a", "b", "c", "d"], vec!["NBA", "nba"],
        vec!["nba", "x y"], vec!["x y", "a", "a"], vec!["a", "A", "x y"], vec!["one", "two", ""],
    ]
    .into_iter()
    .map(|l: Vec<&str>| {
        let r = match predicant::tags::normalize_tags(&l) {
            Ok(t) => json!({"tags": t}),
            Err(e) => json!({"error": e.code()}),
        };
        json!({"input": l, "result": r})
    })
    .collect();
    let tag_market = anchor_lang::prelude::Pubkey::new_from_array([42; 32]);
    let tags = json!({
        "max_tags": predicant::tags::MAX_TAGS,
        "max_tag_len": predicant::tags::MAX_TAG_LEN,
        "account_len": predicant::state::MarketTags::LEN,
        "slot_offsets": (0..predicant::tags::MAX_TAGS).map(predicant::state::MarketTags::slot_offset).collect::<Vec<_>>(),
        "one": one_tags,
        "lists": list_tags,
        "pda": {"market": tag_market.to_string(), "tags": predicant_sdk::pda::market_tags(&tag_market).to_string()},
    });

    // The status a market view shows: "never_opened" once an unopened market is past its end of trading.
    let market_status: Vec<Value> = [status::TRADING, status::OBSERVED, status::SETTLED]
        .iter()
        .flat_map(|&s| {
            [false, true].into_iter().flat_map(move |opened| {
                [999i64, 1_000, 1_001].into_iter().map(move |now| {
                    json!({"status": predicant_sdk::status_name(s), "opened": opened, "trading_end": 1_000, "now": now,
                           "shown": predicant_sdk::market_status_name(s, opened, 1_000, now)})
                })
            })
        })
        .collect();

    let out = json!({
        "market_status": market_status,
        "tags": tags,
        "pdas": pdas,
        "created_ts": CREATED_TS,
        "retired_question": retired,
        "state_6200": {"q_yes": qy.to_string(), "q_no": qn.to_string(), "b": 100_000_000u64, "fee_bps": FEE},
        "events": ev, "costs": costs, "openings": openings, "splits": splits, "quotes": quotes,
        "strict": {"mask": mask, "fills": fills, "price_yes_e12": c.price_yes.e12()},
        "mixed": {"mask": mmask, "fills": mfills, "price_yes_e12": mc.price_yes.e12(), "price_no_e12": mc.price_no.e12()},
        "budgets": budgets,
        "quote_31_pending_ok": !full_quote.is_null(),
        "fees": fees,
        "witness": witness_vectors,
        "challenge_thresholds": (1..=5usize).flat_map(|n| (1..=n as u8).map(move |k| json!([n, k, predicant::instructions::web::challenge_threshold(n, k)]))).collect::<Vec<_>>(),
        "thresholds": thresholds,
        "hosts": hosts,
        "exact": exact,
        "clearings": clearings,
        "price": price_vectors(&wsol),
        // The METAR and ECB templates' shared tables (the app keeps copies: airports.ts, fx.ts).
        "airports": predicant_sdk::airports::AIRPORTS.iter().map(|a| json!([a.0, a.1, a.2, a.3])).collect::<Vec<_>>(),
        "ecb_currencies": predicant_sdk::render::ECB_CURRENCIES.iter().map(|c| json!([c.0, c.1, c.2, c.3])).collect::<Vec<_>>(),
        "wire": wire::wire(&specs),
    });
    out
}

fn main() {
    println!("{}", serde_json::to_string_pretty(&vectors()).unwrap());
}

#[cfg(test)]
mod tests {
    /// The committed vectors are what this generator prints now. When the program
    /// or SDK changes, regenerate: cargo run --release -q > ../../src/lib/rust-vectors.json
    #[test]
    fn committed_vectors_are_current() {
        let want = format!("{}\n", serde_json::to_string_pretty(&super::vectors()).unwrap());
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../src/lib/rust-vectors.json");
        let have = std::fs::read_to_string(path).expect("web/src/lib/rust-vectors.json");
        if have != want {
            let line = have.lines().zip(want.lines()).position(|(a, b)| a != b).map(|i| i + 1).unwrap_or(have.lines().count().min(want.lines().count()) + 1);
            panic!("web/src/lib/rust-vectors.json is stale (first difference at line {line}). Regenerate: cd web/tools/rust-vectors && cargo run --release -q > ../../src/lib/rust-vectors.json");
        }
    }
}
