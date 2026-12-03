//! Vectors for what crosses the wire between the program, the Rust SDK (CLI,
//! gateway, bots) and the app: every PDA, every instruction's data and
//! accounts as the SDK builds them, every program event as the program logs
//! it, log-frame parsing, and the text the app and CLI both render.

use anchor_lang::prelude::Pubkey;
use anchor_lang::solana_program::instruction::Instruction;
use anchor_lang::Event as _;
use anchor_lang::Space;
use base64::{engine::general_purpose::STANDARD as B64, Engine};
use predicant::events as ev;
use predicant::state::*;
use predicant_sdk::{ix, pda};
use serde_json::{json, Value};

fn pk(b: u8) -> Pubkey {
    Pubkey::new_from_array([b; 32])
}

fn ix_json(name: &str, args: Value, i: &Instruction) -> Value {
    json!({
        "name": name,
        "args": args,
        "data": hex::encode(&i.data),
        "accounts": i.accounts.iter().map(|a| json!({"pubkey": a.pubkey.to_string(), "signer": a.is_signer, "writable": a.is_writable})).collect::<Vec<_>>(),
    })
}

pub fn params() -> MarketParams {
    MarketParams {
        b: 100_000_000,
        initial_price_bps: 6_200,
        fee_bps: 200,
        batch_slots: 20,
        challenge_slots: 150,
        keeper_bounty: 250_000,
        max_vault: 5_000_000_000,
        witness_fee: 1_000_000,
        clear_reward: 10_000,
        clear_reserve: 500_000,
        order_fee: 20_000,
    }
}

fn params_json(p: &MarketParams) -> Value {
    json!({
        "b": p.b.to_string(), "initial_price_bps": p.initial_price_bps, "fee_bps": p.fee_bps, "batch_slots": p.batch_slots,
        "challenge_slots": p.challenge_slots, "keeper_bounty": p.keeper_bounty.to_string(), "max_vault": p.max_vault.to_string(),
        "witness_fee": p.witness_fee.to_string(), "clear_reward": p.clear_reward.to_string(), "clear_reserve": p.clear_reserve.to_string(),
        "order_fee": p.order_fee.to_string(),
    })
}

/// Every address the app derives, for one market and one owner.
fn pdas() -> Value {
    let creator = pk(3);
    let event_id = [7u8; 32];
    let m = pda::market(&event_id, &creator);
    let owner = pk(5);
    let usdc = pk(9);
    let address = [0xab; 20];
    let token = anchor_spl_token_id();
    let yes = pda::yes_mint(&m);
    let batches: Vec<Value> = [0u64, 1, 255, 256, 4_294_967_303].iter().map(|&b| json!({"id": b.to_string(), "batch": pda::batch(&m, b).to_string()})).collect();
    let sources: Vec<Value> = ["api.espn.com", "API.Example.org", "a.b.c.example"].iter().map(|h| json!({"host": h, "pda": pda::web_source(h).to_string()})).collect();
    json!({
        "event_id": hex::encode(event_id), "creator": creator.to_string(), "market": m.to_string(),
        "yes": yes.to_string(), "no": pda::no_mint(&m).to_string(), "vault": pda::vault(&m).to_string(),
        "fee_vault": pda::fee_vault(&m).to_string(), "escrow": pda::escrow(&m).to_string(),
        "escrow_yes": pda::escrow_yes(&m).to_string(), "escrow_no": pda::escrow_no(&m).to_string(),
        "web_proof": pda::web_proof(&m).to_string(), "price_readings": pda::price_readings(&m).to_string(),
        "market_tags": pda::market_tags(&m).to_string(),
        "batches": batches,
        "witness": {"address": format!("0x{}", hex::encode(address)), "pda": pda::witness(&address).to_string(),
                    "pay_receipt": pda::witness_pay_receipt(&m, &address).to_string()},
        "sources": sources,
        "owner": owner.to_string(),
        "outcome_ata": pda::outcome_ata(&owner, &yes).to_string(),
        "collateral": {"mint": usdc.to_string(), "token_program": token.to_string(), "ata": pda::ata(&owner, &usdc, &token).to_string()},
    })
}

fn anchor_spl_token_id() -> Pubkey {
    // The classic SPL Token program (collateral).
    Pubkey::from_str_const("TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA")
}

fn keys(order_fee: u64) -> ix::MarketKeys {
    let market = pda::market(&[7u8; 32], &pk(3));
    ix::MarketKeys {
        market,
        collateral_mint: pk(9),
        collateral_program: anchor_spl_token_id(),
        yes_mint: pda::yes_mint(&market),
        no_mint: pda::no_mint(&market),
        creator: pk(3),
        order_fee,
    }
}

/// Each instruction as the SDK builds it. `args` uses the IDL's field names;
/// 64-bit and wider integers are strings, byte arrays hex.
fn instructions(specs: &[(&str, EventSpec)]) -> Vec<Value> {
    let k = keys(20_000);
    let free = keys(0);
    let (owner, keeper, settler, operator) = (pk(5), pk(6), pk(8), pk(10));
    let address = [0xab; 20];
    let mut out = vec![];
    for (name, spec) in specs {
        // Only web-proof markets pay their witnesses (the app sends 0 otherwise).
        let mut p = params();
        if !matches!(spec.rule, Rule::WebProof { .. }) {
            p.witness_fee = 0;
        }
        let (_, ixs) = ix::create_and_open(&pk(3), spec, &p, &pk(9), &anchor_spl_token_id());
        out.push(ix_json(
            "create_market",
            json!({"event_id": hex::encode(spec.event_id()), "params": params_json(&p), "case": name}),
            &ixs[0],
        ));
        out.push(ix_json("open_market", json!({"case": name}), &ixs[1]));
    }
    out.push(ix_json("place_order", json!({"batch_id": "3", "side": 1, "is_buy": true, "shares": "25000000", "limit": "17500000"}), &ix::place_order(&k, &owner, 3, 1, true, 25_000_000, 17_500_000)));
    out.push(ix_json("place_order", json!({"batch_id": "4", "side": 0, "is_buy": false, "shares": "1000000", "limit": "1"}), &ix::place_order(&k, &owner, 4, 0, false, 1_000_000, 1)));
    out.push(ix_json("place_order", json!({"batch_id": "4294967303", "side": 1, "is_buy": false, "shares": "18446744073709551615", "limit": "0"}), &ix::place_order(&free, &owner, 4_294_967_303, 1, false, u64::MAX, 0)));
    out.push(ix_json("clear_batch", json!({}), &ix::clear_batch(&k, &keeper, 3)));
    out.push(ix_json("claim_order", json!({"index": 7}), &ix::claim_order(&k, &keeper, 3, 7, &owner, 1)));
    out.push(ix_json("close_batch", json!({}), &ix::close_batch(&k, 3, &keeper)));
    out.push(ix_json("sets", json!({"amount": "5000000", "mint": true}), &ix::sets(&k, &owner, 5_000_000, true)));
    out.push(ix_json("sets", json!({"amount": "1", "mint": false}), &ix::sets(&k, &owner, 1, false)));
    out.push(ix_json("settle", json!({}), &ix::settle(&k, &settler, &settler)));
    out.push(ix_json("settle_price", json!({}), &ix::settle_price(&k, &settler, &owner)));
    out.push(ix_json("settle_web", json!({}), &ix::settle_web(&k, &settler, &owner)));
    out.push(ix_json("redeem", json!({"yes": "3000000", "no": "0"}), &ix::redeem(&k, &owner, 3_000_000, 0)));
    out.push(ix_json("creator_withdraw", json!({}), &ix::creator_withdraw(&k)));
    let proof = [0x5a; 65];
    out.push(ix_json(
        "register_witness",
        json!({"address": hex::encode(address), "proof": hex::encode(proof), "name": "Ünïcode witness ✓", "endpoint": "https://witness.example/attest", "stake": "2000000000", "max_obligation_secs": 604800}),
        &ix::register_witness(&operator, address, proof, "Ünïcode witness ✓", "https://witness.example/attest", 2_000_000_000, 604_800),
    ));
    out.push(ix_json("add_stake", json!({"amount": "500000000"}), &ix::add_stake(&operator, &address, 500_000_000)));
    out.push(ix_json(
        "update_witness",
        json!({"name": "", "endpoint": "https://w2.example", "max_obligation_secs": 0}),
        &ix::update_witness(&operator, &address, "", "https://w2.example", 0),
    ));
    out.push(ix_json("request_unbond", json!({}), &ix::request_unbond(&operator, &address)));
    out.push(ix_json("withdraw_stake", json!({}), &ix::withdraw_stake(&operator, &address)));
    out.push(ix_json("tag_market", json!({"tags": ["nba", "playoffs", "q4-2027"]}), &ix::tag_market(&owner, &pk(3), &k.market, &["nba", "playoffs", "q4-2027"])));
    out.push(ix_json("set_trading_end", json!({"trading_end_ts": "1799000000"}), &ix::set_trading_end(&pk(3), &k.market, 1_799_000_000)));
    out.push(ix_json("set_trading_end", json!({"trading_end_ts": "-1"}), &ix::set_trading_end(&pk(3), &k.market, -1)));
    let sightings = vec![
        Sighting { fetched_at: 1_799_000_123, http_status: 200, content_sha256: [0x11; 32], extracted: "1234567890".into(), signature: [0x22; 65] },
        Sighting { fetched_at: -5, http_status: 404, content_sha256: [0; 32], extracted: String::new(), signature: [0xff; 65] },
    ];
    let sightings_json: Vec<Value> = sightings
        .iter()
        .map(|s| json!({"fetched_at": s.fetched_at.to_string(), "http_status": s.http_status, "content_sha256": hex::encode(s.content_sha256), "extracted": s.extracted, "signature": hex::encode(s.signature)}))
        .collect();
    out.push(ix_json(
        "check_volume",
        json!({"source": 1, "sightings": sightings_json}),
        &ix::check_volume(&k.market, &owner, 1, sightings, &[[0x11; 20], [0x22; 20]]),
    ));
    out
}

fn event_json<E: anchor_lang::Event>(name: &str, e: &E, fields: Value) -> Value {
    let data = e.data();
    let decoded_by_sdk = predicant_sdk::events::decode_event(&data).is_some();
    json!({"name": name, "data": B64.encode(&data), "fields": fields, "sdk_decodes": decoded_by_sdk})
}

/// Every program event as the program logs it ("Program data: <base64>"),
/// with its fields (pubkeys base58, 64-bit and wider integers as strings,
/// byte arrays hex).
fn events() -> Vec<Value> {
    let (m, o, b) = (pk(1), pk(2), pk(4));
    let a20 = [0xcd; 20];
    let h = |x: &[u8]| hex::encode(x);
    vec![
        event_json("MarketCreated", &ev::MarketCreated { market: m, event_id: [9; 32], creator: o, close_ts: 1_799_000_000, b: 100_000_000, subsidy: 69_314_718, initial_price_bps: 6200 },
            json!({"market": m.to_string(), "event_id": h(&[9; 32]), "creator": o.to_string(), "close_ts": "1799000000", "b": "100000000", "subsidy": "69314718", "initial_price_bps": 6200})),
        event_json("OrderPlaced", &ev::OrderPlaced { market: m, batch: b, batch_id: 4_294_967_303, index: 255, owner: o, side: 1, is_buy: true, shares: u64::MAX, limit: 1, close_slot: 529_039_105 },
            json!({"market": m.to_string(), "batch": b.to_string(), "batch_id": "4294967303", "index": 255, "owner": o.to_string(), "side": 1, "is_buy": true, "shares": "18446744073709551615", "limit": "1", "close_slot": "529039105"})),
        event_json("BatchCleared", &ev::BatchCleared { market: m, batch: b, batch_id: 3, filled: 5, excluded: 2, net_yes: -170_141_183_460_469_231_731_687_303_715_884_105_727, net_no: 12_345_678_901_234_567_890, price_yes_e12: 620_000_000_000, price_no_e12: 380_000_000_000, marginal_yes_e12: 625_500_000_000, volume: 42_000_000, fees: 84_000, keeper: o, keeper_reward: 10_000 },
            json!({"market": m.to_string(), "batch": b.to_string(), "batch_id": "3", "filled": 5, "excluded": 2, "net_yes": "-170141183460469231731687303715884105727", "net_no": "12345678901234567890", "price_yes_e12": "620000000000", "price_no_e12": "380000000000", "marginal_yes_e12": "625500000000", "volume": "42000000", "fees": "84000", "keeper": o.to_string(), "keeper_reward": "10000"})),
        event_json("OrderClaimed", &ev::OrderClaimed { market: m, batch_id: 3, index: 1, owner: o, state: 1, side: 0, is_buy: false, shares: 2_000_000, filled_amount: 760_000, paid_out: 744_800, fee: 15_200 },
            json!({"market": m.to_string(), "batch_id": "3", "index": 1, "owner": o.to_string(), "state": 1, "side": 0, "is_buy": false, "shares": "2000000", "filled_amount": "760000", "paid_out": "744800", "fee": "15200"})),
        event_json("Observed", &ev::Observed { market: m, value: -12_345, publish_time: 1_799_000_031, by: o, challenge_end_slot: 9, replaced: true },
            json!({"market": m.to_string(), "value": "-12345", "publish_time": "1799000031", "by": o.to_string(), "challenge_end_slot": "9", "replaced": true})),
        event_json("PriceReadingPosted", &ev::PriceReadingPosted { market: m, slot_index: 2, price: 18_412_345_678, publish_time: 1_799_000_060, canonical: false, by: o, end_slot: 77, replaced: false },
            json!({"market": m.to_string(), "slot_index": 2, "price": "18412345678", "publish_time": "1799000060", "canonical": false, "by": o.to_string(), "end_slot": "77", "replaced": false})),
        event_json("Settled", &ev::Settled { market: m, outcome: 3, value: 0, settled_by: o, bounty_to: b, bounty: 250_000 },
            json!({"market": m.to_string(), "outcome": 3, "value": "0", "settled_by": o.to_string(), "bounty_to": b.to_string(), "bounty": "250000"})),
        event_json("Redeemed", &ev::Redeemed { market: m, owner: o, yes: 3, no: 8, paid: 8 },
            json!({"market": m.to_string(), "owner": o.to_string(), "yes": "3", "no": "8", "paid": "8"})),
        event_json("SetsMinted", &ev::SetsMinted { market: m, owner: o, amount: 5_000_000, minted: false },
            json!({"market": m.to_string(), "owner": o.to_string(), "amount": "5000000", "minted": false})),
        event_json("WitnessRegistered", &ev::WitnessRegistered { witness: b, address: a20, operator: o, stake: 2_000_000_000 },
            json!({"witness": b.to_string(), "address": h(&a20), "operator": o.to_string(), "stake": "2000000000"})),
        event_json("WitnessSlashed", &ev::WitnessSlashed { witness: b, address: a20, reporter: o, reward: 500, burned: 501 },
            json!({"witness": b.to_string(), "address": h(&a20), "reporter": o.to_string(), "reward": "500", "burned": "501"})),
        event_json("WebProven", &ev::WebProven { market: m, source: 2, url: "https://api.example.org/v1/level?x=1&y=é".into(), fetched_at: 1_799_000_100, content_sha256: [0x33; 32], extracted: "Final ✓".into(), signers: vec![[1; 20], [2; 20], [3; 20]], by: o, complete: true },
            json!({"market": m.to_string(), "source": 2, "url": "https://api.example.org/v1/level?x=1&y=é", "fetched_at": "1799000100", "content_sha256": h(&[0x33; 32]), "extracted": "Final ✓", "signers": [h(&[1; 20]), h(&[2; 20]), h(&[3; 20])], "by": o.to_string(), "complete": true})),
        event_json("SourceReported", &ev::SourceReported { source: b, host: "api.espn.com".into(), witness: a20, result: 4, fetched_at: 1 },
            json!({"source": b.to_string(), "host": "api.espn.com", "witness": h(&a20), "result": 4, "fetched_at": "1"})),
        event_json("SourceDisagreement", &ev::SourceDisagreement { source: b, host: "x.example".into(), witness_a: [1; 20], witness_b: [2; 20] },
            json!({"source": b.to_string(), "host": "x.example", "witness_a": h(&[1; 20]), "witness_b": h(&[2; 20])})),
        event_json("SourceRetraction", &ev::SourceRetraction { source: b, host: "".into(), market: m, witness: a20 },
            json!({"source": b.to_string(), "host": "", "market": m.to_string(), "witness": h(&a20)})),
        event_json("WebChallenged", &ev::WebChallenged { market: m, challenger: o },
            json!({"market": m.to_string(), "challenger": o.to_string()})),
        event_json("WitnessPaid", &ev::WitnessPaid { market: m, address: a20, result: 1, amount: 1_000_000 },
            json!({"market": m.to_string(), "address": h(&a20), "result": 1, "amount": "1000000"})),
        event_json("VolumeChecked", &ev::VolumeChecked { market: m, mint: b, checked_ts: 1_799_000_000 },
            json!({"market": m.to_string(), "mint": b.to_string(), "checked_ts": "1799000000"})),
        event_json("OpenPriceRecorded", &ev::OpenPriceRecorded { market: m, price: -1, publish_time: 0 },
            json!({"market": m.to_string(), "price": "-1", "publish_time": "0"})),
        event_json("MarketTagged", &ev::MarketTagged { market: m, tags: vec!["nba".into(), "q4-2027".into()] },
            json!({"market": m.to_string(), "tags": ["nba", "q4-2027"]})),
        event_json("MarketTagged", &ev::MarketTagged { market: m, tags: vec![] }, json!({"market": m.to_string(), "tags": []})),
    ]
}

/// Transaction logs and which of their "Program data" lines are Predicant's
/// own events (the SDK's `events::from_logs` and the app's `predicantEventData`).
fn logs() -> Vec<Value> {
    let me = predicant::ID.to_string();
    let other = "TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA";
    let a = ev::SetsMinted { market: pk(1), owner: pk(2), amount: 1, minted: true }.data();
    let b = ev::Redeemed { market: pk(1), owner: pk(2), yes: 1, no: 0, paid: 1 }.data();
    let (a, b) = (B64.encode(a), B64.encode(b));
    let cases: Vec<(&str, Vec<String>)> = vec![
        ("plain", vec![format!("Program {me} invoke [1]"), "Program log: Instruction: Sets".into(), format!("Program data: {a}"), format!("Program {me} consumed 9000 of 200000 compute units"), format!("Program {me} success")]),
        ("inside a CPI and after it", vec![
            format!("Program {me} invoke [1]"), format!("Program {other} invoke [2]"), format!("Program data: {b}"), format!("Program {other} success"),
            format!("Program data: {a}"), format!("Program {me} success"),
        ]),
        ("another program's forgery", vec![format!("Program {other} invoke [1]"), format!("Program data: {a}"), format!("Program {other} success")]),
        ("after a failure", vec![format!("Program {me} invoke [1]"), format!("Program {other} invoke [2]"), format!("Program {other} failed: custom program error: 0x1"), format!("Program data: {b}"), format!("Program {me} success")]),
        // Log text that reads like a frame isn't one: only a program id opens or closes a frame.
        ("text that looks like a frame", vec![
            format!("Program {me} invoke [1]"), "Program log: invoke [2]".into(), "Program log: success".into(), format!("Program data: {a}"),
            format!("Program {other} invoke [2]"), "Program log: failed".into(), format!("Program {other} success"), format!("Program data: {b}"), format!("Program {me} success"),
        ]),
        ("none", vec![]),
    ];
    cases
        .into_iter()
        .map(|(name, logs)| {
            // The SDK decodes each accepted line; the app returns their base64.
            let want: Vec<String> = predicant_sdk::events::from_logs(&logs)
                .iter()
                .map(|e| match e {
                    predicant_sdk::events::Event::SetsMinted(x) => B64.encode(x.data()),
                    predicant_sdk::events::Event::Redeemed(x) => B64.encode(x.data()),
                    other => panic!("unexpected {other:?}"),
                })
                .collect();
            json!({"name": name, "logs": logs, "events": want})
        })
        .collect()
}

/// Text the app renders the same way as the SDK (CLI, gateway).
fn format() -> Value {
    use predicant_sdk::render;
    let dollars: Vec<Value> = [(0u64, 6u8), (1, 6), (9_999, 6), (10_000, 6), (5_097_450_000, 6), (1_234_567_890_123, 6), (u64::MAX, 6), (123, 0), (999_999_999, 9), (1, 2)]
        .iter()
        .map(|(u, d)| json!({"units": u.to_string(), "decimals": d, "text": render::fmt_dollars(*u, *d)}))
        .collect();
    let scaled: Vec<Value> = [(8_000_000_000i128, -8), (-8_000_000_001, -8), (0, -8), (5, -1), (123, 0), (7, 3), (1, -12), (-1, -30), (12, 30), (10_000_000_000, 30), (-10_000_000_000, 30), (12, 31), (12, -31)]
        .iter()
        .map(|(v, e)| json!({"value": v.to_string(), "expo": e, "text": render::fmt_scaled(*v, *e)}))
        .collect();
    let base = |close: i64, trading_end: i64| {
        let zeros = vec![0u8; Market::INIT_SPACE + 64];
        let mut m = <Market as anchor_lang::AnchorDeserialize>::deserialize(&mut &zeros[..]).unwrap();
        m.close_ts = close;
        m.trading_end_ts = trading_end;
        m.collateral_decimals = 6;
        m
    };
    let schedules: Vec<Value> = [(1_799_000_000i64, 0i64), (1_799_000_000, 1_798_996_400), (1_799_000_000, 1_799_000_000), (1_799_000_000, 1_799_000_001), (1_799_000_000, -5)]
        .iter()
        .map(|(c, t)| json!({"close_ts": c, "trading_end_ts": t, "text": render::schedule_text(&base(*c, *t))}))
        .collect();
    let caps: Vec<Value> = [(2_000_000_000u64, 1_500_000_000u64, 3u8), (123_456_789, 50_000, 2), (0, 1, 3), (1, 1_234_567_891, 7)]
        .iter()
        .map(|(cap, quorum, threshold)| {
            let mut m = base(1_799_000_000, 0);
            m.rule = Rule::WebProof {
                sources: vec![],
                sources_needed: 1,
                witnesses: vec![[1; 20]; *threshold as usize],
                threshold: *threshold,
                max_age_secs: 300,
                grace_secs: 3600,
                mode: WebMode::FinalResult,
                observe_after: 0,
            };
            m.stake_cap = *cap;
            m.quorum_stake = *quorum;
            json!({"cap": cap.to_string(), "quorum_lamports": quorum.to_string(), "threshold": threshold, "decimals": 6, "text": render::stake_cap_text(&m)})
        })
        .collect();
    let times: Vec<Value> = [0i64, 1_799_000_000, 1_798_934_399, 4_102_444_800].iter().map(|t| json!({"ts": t, "text": render::fmt_time(*t)})).collect();
    let durations: Vec<Value> = [1i64, 45, 60, 90, 3600, 5400, 7200, 86_400, 21_600, 604_800].iter().map(|s| json!({"secs": s, "text": render::duration_words(*s)})).collect();
    let fmt_durations: Vec<Value> = [1i64, 59, 60, 90, 120, 3600, 5400, 7200, 86_400, 172_800, 90_000, 604_800].iter().map(|s| json!({"secs": s, "text": render::fmt_duration(*s)})).collect();
    json!({"dollars": dollars, "scaled": scaled, "schedules": schedules, "stake_caps": caps, "times": times, "duration_words": durations, "durations": fmt_durations})
}

pub fn wire(specs: &[(&str, EventSpec)]) -> Value {
    json!({
        "program_id": predicant::ID.to_string(),
        "pdas": pdas(),
        "instructions": instructions(specs),
        "events": events(),
        "logs": logs(),
        "format": format(),
    })
}
