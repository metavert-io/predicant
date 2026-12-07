//! OpenAPI 3.1 description of the gateway (see docs/API.md for prose).

use serde_json::{json, Value};

fn get(summary: &str, params: Value) -> Value {
    json!({"get": {"summary": summary, "parameters": params, "responses": {"200": {"description": "OK", "content": {"application/json": {}}}}}})
}

fn post(summary: &str, required: &[&str], props: Value) -> Value {
    json!({"post": {
        "summary": summary,
        "requestBody": {"required": true, "content": {"application/json": {"schema": {"type": "object", "required": required, "properties": props}}}},
        "responses": {
            "200": {"description": "Unsigned transactions to sign and send in order", "content": {"application/json": {"schema": {"$ref": "#/components/schemas/Unsigned"}}}},
            "400": {"description": "A field that can't be read (numbers may be JSON numbers or numeric text; nothing unreadable is replaced by a default): {error} names it", "content": {"application/json": {"schema": {"type": "object", "properties": {"error": {"type": "string"}}}}}}
        }
    }})
}

fn path_param(name: &str) -> Value {
    json!({"name": name, "in": "path", "required": true, "schema": {"type": "string"}})
}

fn q(name: &str, ty: &str) -> Value {
    json!({"name": name, "in": "query", "required": false, "schema": {"type": ty}})
}

pub fn document() -> Value {
    let mut d = base();
    add_tags(&mut d);
    add_witnesses(&mut d);
    add_monitoring(&mut d);
    add_context(&mut d);
    add_verify(&mut d);
    d
}

/// GET /v1/markets/{address}/verify (kept apart from `base` for the same reason as `add_tags`).
fn add_verify(d: &mut Value) {
    let s = json!({"type": "string"});
    let b = json!({"type": "boolean"});
    let check = json!({"type": "object", "required": ["name", "ok", "detail"], "properties": {
        "name": {"type": "string", "enum": predicant_sdk::verify::CHECKS},
        "ok": b, "detail": s}});
    let result = json!({"type": "object", "properties": {
        "source": s, "result": {"type": "string", "enum": ["holds", "does_not_hold", "unreadable", "not_final"]},
        "extracted": s, "witness": {"type": ["string", "null"]}}});
    d["components"]["schemas"]["MarketVerification"] = json!({
        "type": "object",
        "required": ["market", "verified", "checks", "rule", "rule_symbolic", "settlement", "authoritative", "untrusted", "preview"],
        "properties": {
            "market": s,
            "verified": {"type": "boolean", "description": "Every check passed"},
            "checks": {"type": "array", "items": check},
            "rule": {"type": "object", "description": "The typed rule as the program stores it"},
            "rule_symbolic": {"type": "string", "description": "The rule as code checks it (deterministic, never written by a model)"},
            "settlement": {"type": "object", "description": "kind, close_ts, trading_end_ts, invalid_terms, trust (one deterministic sentence) and the kind's parameters"},
            "authoritative": {"type": "array", "items": s},
            "untrusted": {"type": "object", "description": "title, tags, description: written by the creator or generated; decide nothing", "properties": {"title": s, "tags": {"type": "array", "items": s}, "description": {"type": ["string", "null"]}, "note": s}},
            "preview": {"type": ["object", "null"], "properties": {"as_of": {"type": "integer"}, "results": {"type": "array", "items": result}, "note": s}},
        }
    });
    let mut op = get(
        "Verify a market from chain data: its typed rule hashes to its event id, the address derives from that id and the creator, the Predicant program owns it, its collateral is a classic SPL token, and what settles it (Pyth feed in the program's table, or registered staked witnesses with n >= 3f + 1). Same JSON as `predicant verify --json` and the MCP tool verify_market",
        json!([path_param("address"), {"name": "preview", "in": "query", "required": false, "schema": {"type": "string", "enum": ["0", "1"]}, "description": "1: also ask the market's witnesses (web) or read the verified Pyth price (price) for what they show now; not evidence, nothing is posted; rate limited like other witness requests"}]),
    );
    op["get"]["responses"]["200"]["content"]["application/json"] = json!({"schema": {"$ref": "#/components/schemas/MarketVerification"}});
    d["paths"]["/v1/markets/{address}/verify"] = op;
}

/// A market view's `context` (context.rs), kept apart from `base` for the same reason as `add_tags`.
fn add_context(d: &mut Value) {
    let s = json!({"type": "string"});
    let ns = json!({"type": ["string", "null"]});
    let i = json!({"type": "integer"});
    let ni = json!({"type": ["integer", "null"]});
    let source = json!({"type": "object", "properties": {"host": s, "name": ns}});
    let team = json!({"type": "object", "properties": {"name": s, "short_name": ns, "abbreviation": ns, "record": ns}});
    d["components"]["schemas"]["MarketContext"] = json!({
        "description": "What a market is about, from its rule and the sources it reads (never AI-written; decides nothing). null when there's nothing reliable to say yet. Fetched in the background and kept in MongoDB: a station's name once; a game once, then every 6 hours until it starts, records at most daily.",
        "oneOf": [
            {"type": "object", "title": "sports", "properties": {
                "kind": {"const": "sports"}, "source": {"type": "string", "enum": ["espn", "mlb"]}, "sport": ns, "league": ns, "league_name": ns, "event_id": s,
                "season_type": ns, "match_class": ns, "start_ts": ni, "neutral_site": {"type": "boolean"},
                "venue": {"type": ["object", "null"], "properties": {"name": s, "city": ns, "state": ns}},
                "home": team, "away": team,
                "yes": {"type": ["string", "null"], "enum": ["home", "away", null], "description": "The team YES backs, from the rule's winner check"},
                "fetched_ts": i, "records_ts": i}},
            {"type": "object", "title": "weather", "properties": {
                "kind": {"const": "weather"}, "station": s, "station_name": ns, "place": ns, "city": ns, "measure": {"const": "temperature"}, "unit": {"const": "celsius"},
                "cmp": s, "threshold": s, "threshold_f": s, "mode": s, "deadline_ts": i, "sources": {"type": "array", "items": source}, "sources_needed": i}},
            {"type": "object", "title": "price", "properties": {
                "kind": {"const": "price"}, "feed": ns, "symbol": ns, "name": ns, "quote": ns, "test": {"type": "object", "description": "As rule.test"}, "open_price": ns, "close_ts": i}},
            {"type": "object", "title": "web", "properties": {
                "kind": {"const": "web"}, "mode": s, "deadline_ts": i, "sources": {"type": "array", "items": source}, "sources_needed": i}}
        ]
    });
    d["components"]["schemas"]["MarketLabels"] = json!({
        "type": ["object", "null"],
        "description": "Display names the title uses for a market whose first source is exactly a create-page template (ESPN game summary, ESPN cricket summary, MLB schedule, NWS latest observation). null until fetched and for other markets; without labels the title is the rule-only one. Fields a market lacks are left out. Third-party text; never part of the rule.",
        "properties": {
            "yes_team": {"type": "string", "description": "The team YES backs: the one the rule's check names"},
            "other_team": {"type": "string", "description": "Its opponent in the same game"},
            "event_date": {"type": "string", "format": "date", "description": "Scheduled date (MLB's official date; ESPN's start in US Eastern time for North American leagues, in UTC for soccer elsewhere and cricket)"},
            "match_class": {"type": "string", "description": "A cricket match's class as ESPN prints it (Test, ODI, T20I, Twenty20)"},
            "station_name": {"type": "string", "description": "NWS's name for the station the rule reads"}
        }
    });
    for path in ["/v1/markets", "/v1/markets/{address}"] {
        d["paths"][path]["get"]["description"] = json!("Each market carries `context` (components/schemas/MarketContext): what it is about, for a line under its question; and `labels` (components/schemas/MarketLabels): display names its `title` uses.");
    }
}

/// The monitoring routes: health history, the event log, the logs and browser
/// error reports (kept apart from `base` for the same reason as `add_tags`).
fn add_monitoring(d: &mut Value) {
    let s = json!({"type": "string"});
    let bearer = json!([{"opsToken": []}]);
    d["components"]["securitySchemes"]["opsToken"] = json!({"type": "http", "scheme": "bearer", "description": "The operator's PREDICANT_OPS_TOKEN (also accepted as X-Ops-Token)"});
    let p = &mut d["paths"];
    p["/v1/health/history"] = json!({"get": {
        "summary": "Hourly health snapshots (RPC calls and credits per process, issue counts, wallet balances, feed and process status), oldest first; kept 90 days, the last 30 served",
        "parameters": [{"name": "range", "in": "query", "required": false, "schema": {"type": "string", "enum": ["24h", "7d", "30d"], "default": "24h"}}],
        "responses": {"200": {"description": "range, now, stored, snapshots[] ({hour, rpc: {calls, credits, by_process}, issues, wallets, feed, processes, money, client_errors, logs, commit}); by_method only for 24h"}, "400": {"description": "range isn't 24h, 7d or 30d"}}
    }});
    p["/v1/ops/events"] = json!({"get": {
        "summary": "The event log, newest first: deploys, feed drops, issues opening and closing, money checks, send failures, the bots' events. Without the operator's token only public events, without data",
        "parameters": [q("kind", "string"), q("level", "string"), q("since", "integer"), q("market", "string"), q("source", "string"), q("limit", "integer")],
        "security": [{}, {"opsToken": []}],
        "responses": {"200": {"description": "now, full, source (mongodb or memory), events[] ({ts, kind, level, msg, market, source}; with the token also data and public)"}, "400": {"description": "A filter isn't valid"}}
    }});
    p["/v1/faucet/log"] = json!({"get": {
        "summary": "The devnet faucet's claims, newest first (wallet, pUSDC, SOL, transaction, whether the wallet is ours), its refusals by reason, totals for the last 24 h and 7 d, and the faucet wallet's SOL and runway. From memory: no RPC call, no IP addresses",
        "parameters": [q("limit", "integer"), q("since", "integer"), {"name": "ours", "in": "query", "required": false, "schema": {"type": "string", "enum": ["all", "true", "false"], "default": "all"}}],
        "responses": {"200": {"description": "now, enabled, stored, covers_from, keep_days, wallet ({address, sol, lamports, low_sol, runway}) or null, issues[] ({level, kind, text}), totals {24h, 7d} ({claims, wallets, pusdc, sol_lamports, claims_with_sol, refused {hourly_limit, wallet_limit, cluster, faucet_empty}, refused_total, ours {claims, wallets, pusdc, sol_lamports}, ours_share}), claims[] ({ts, wallet, pusdc, sol_lamports, signatures, ours}), more, refusals[] ({ts, reason, count})", "content": {"application/json": {}}}, "400": {"description": "ours isn't true, false or all"}}
    }});
    p["/v1/ops/logs"] = json!({"get": {
        "summary": "Every process's log lines, kept 30 days: the newest `limit` that match, oldest first. Operator's token only; off (404) when PREDICANT_OPS_TOKEN isn't set",
        "parameters": [q("process", "string"), q("level", "string"), q("since", "integer"), q("until", "integer"), q("q", "string"), q("limit", "integer"), q("format", "string")],
        "security": bearer,
        "responses": {"200": {"description": "since, until, truncated, lines[] ({ts, ts_ms, process, level, msg}); text/plain with format=text"}, "401": {"description": "No or wrong token"}, "404": {"description": "The route is off"}}
    }});
    p["/v1/ops/test-markets"] = json!({"post": {
        "summary": "Mark markets as test markets (or clear the mark): an off-chain mark the gateway keeps, nothing changes on chain. Marked markets' views carry test: true, /v1/trades without a market and /v1/totals leave them out, and /v1/stats counts them as ours. Operator's token only; off (404) when PREDICANT_OPS_TOKEN isn't set",
        "requestBody": {"required": true, "content": {"application/json": {"schema": {"type": "object", "required": ["markets"], "properties": {
            "markets": {"type": "array", "minItems": 1, "maxItems": 500, "items": s.clone(), "description": "Market addresses (base58); a market not indexed yet is marked all the same"},
            "test": {"type": "boolean", "default": true, "description": "false clears the mark"}
        }}}}},
        "security": bearer.clone(),
        "responses": {"200": {"description": "test, markets[], changed (how many changed), not_indexed[] (addresses the gateway hasn't indexed), total (test markets now), stored (mongodb, file or memory)"}, "400": {"description": "Not an address, no markets, more than 500, or not the body above"}, "401": {"description": "No or wrong token"}, "404": {"description": "The route is off"}, "503": {"description": "The change couldn't be kept; nothing changed"}}
    }});
    p["/v1/telemetry/client"] = json!({"post": {
        "summary": "A browser reports a failed send or simulation (no wallet address, IP or user agent is kept; body at most 2 KB)",
        "requestBody": {"required": true, "content": {"application/json": {"schema": {"type": "object", "required": ["action", "error"], "properties": {
            "action": {"type": "string", "description": "order, claim, redeem, sets, create_market, open_market, tag_market, faucet, badge, settle, observe, evidence, mandate, withdraw or other"},
            "phase": {"type": "string", "enum": ["simulate", "sign", "send", "confirm"]},
            "error": {"type": "string", "description": "The message (cut to 200 characters; addresses, signatures, long numbers, URLs and e-mail addresses replaced)"},
            "error_name": {"type": "string", "description": "The program's error name, e.g. SlippageExceeded"},
            "app_version": s, "browser": {"type": "string", "description": "chrome, firefox, safari, edge, brave, opera, samsung, mobile-safari, mobile-chrome or other"}
        }}}}},
        "responses": {"202": {"description": "Counted"}, "400": {"description": "Not a report"}, "413": {"description": "Larger than 2 KB"}, "429": {"description": "Too many from this address"}}
    }});
}

/// The Witness schema with its payoff, and the two witness routes' responses
/// (kept apart from `base` for the same reason as `add_tags`).
fn add_witnesses(d: &mut Value) {
    let s = json!({"type": "string"});
    let i = json!({"type": "integer"});
    let ts = json!({"type": ["integer", "null"], "description": "Unix seconds (block time); null when unknown"});
    let amounts = json!({"type": "array", "description": "One row per collateral mint, largest first", "items": {"type": "object", "properties": {
        "mint": {"type": ["string", "null"], "description": "Collateral mint (null when the paying market is no longer on chain)"},
        "decimals": i, "amount": {"type": "integer", "description": "Base units"}
    }}});
    let witness = json!({"type": "object", "properties": {
        "address": {"type": "string", "description": "0x address (secp256k1 key the witness signs with)"},
        "account": s, "operator": s, "name": s, "endpoint": s,
        "stake": {"type": "integer", "description": "Lamports staked"},
        "registered_slot": i, "unbond_at_slot": {"type": "integer", "description": "0 unless unbonding: the stake unlocks at this slot (and not before obligations_until)"},
        "slashed": {"type": "boolean"}, "attestations": i, "last_attested_slot": i,
        "obligations_until": {"type": "integer", "description": "Unix seconds: the latest moment a market listing it may still need it"},
        "max_obligation_secs": i, "active": {"type": "boolean"},
        "payoff": {"type": "object", "description": "From indexed WitnessPaid and WitnessRegistered events and cached markets (rebuilt from chain)", "properties": {
            "earned": amounts.clone(),
            "paid_readings": {"type": "integer", "description": "WitnessPaid events (one per market at most)"},
            "paid_by_result": {"type": "object", "properties": {"holds": i, "does_not_hold": i, "malformed": i, "fetch_failed": i}},
            "markets_paid": i,
            "first_paid_ts": ts.clone(), "last_paid_ts": ts.clone(),
            "backing": {"type": "object", "description": "Markets not yet settled whose rule lists this witness", "properties": {
                "markets": i, "web_markets": i, "price_markets": i,
                "addresses": {"type": "array", "items": s},
                "at_stake": {"description": "Collateral in the web markets among them (a price market's witnesses only check volume and the opening price; Pyth decides it)", "allOf": [amounts]}
            }},
            "registered_ts": ts
        }}
    }});
    d["components"]["schemas"]["Witness"] = witness;
    let top = |item: &str, schema: Value| {
        json!({"type": "object", "properties": {
            "slot": {"type": "integer"},
            "sol_usd": {"type": ["number", "null"], "description": "SOL/USD from Pyth's sponsored account, as the gateway last read it (null if never)"},
            "indexed_slot": {"type": "integer", "description": "Slot of the last completed event-ingest pass (0: payoffs not built yet)"},
            item: schema
        }})
    };
    let resp = |schema: Value| json!({"200": {"description": "OK", "content": {"application/json": {"schema": schema}}}});
    let r = json!({"$ref": "#/components/schemas/Witness"});
    d["paths"]["/v1/witnesses"]["get"]["summary"] = json!("Registered web witnesses with what each has earned and what it backs now");
    d["paths"]["/v1/witnesses"]["get"]["responses"] = resp(top("witnesses", json!({"type": "array", "items": r.clone()})));
    d["paths"]["/v1/witnesses/{address}"]["get"]["responses"] = resp(top("witness", r));
}

/// Market tags: the tag filter, GET /v1/tags, tags on create-market and
/// POST /v1/tx/tag-market (kept apart from `base`, whose json! is at the
/// macro recursion limit).
fn add_tags(d: &mut Value) {
    let s = json!({"type": "string"});
    let tags = json!({"type": "array", "items": s, "minItems": 1, "maxItems": 3});
    let paths = &mut d["paths"];
    if let Some(params) = paths["/v1/markets"]["get"]["parameters"].as_array_mut() {
        let mut t = q("tag", "string");
        t["description"] = json!("Only markets carrying this tag (normalized as the program does, so case-insensitive)");
        params.push(t);
    }
    paths["/v1/tags"] = get("Every tag in use: {tag, markets, open} (open = not settled), most used first; tags_supported says whether the deployed program takes tags", json!([]));
    if let Some(props) = paths["/v1/tx/create-market"]["post"]["requestBody"]["content"]["application/json"]["schema"]["properties"].as_object_mut() {
        let mut t = tags.clone();
        t["description"] = json!("Optional 1–3 tags (lowercased; letters, digits and single hyphens; 1–24 characters), added in the create transaction; tags_skipped in the response when the deployed program doesn't take tags yet");
        props.insert("tags".into(), t);
        props.insert(
            "trading_end_ts".into(),
            json!({"oneOf": [{"type": "integer"}, {"type": "string", "pattern": "^\\s*-?[0-9]+\\s*$"}], "description": "Optional: stop trading before close (unix seconds, after now, at most close_ts), e.g. a game's start or a while before a price reading. Readings and settlement stay at close. Added to the create transaction (set_trading_end)."}),
        );
    }
    paths["/v1/tx/tag-market"] = post(
        "The market's creator tags it once with 1–3 tags (lowercased; letters, digits and single hyphens; 1–24 characters). Tags can't change",
        &["creator", "market", "tags"],
        json!({"creator": s, "market": s, "tags": tags, "payer": {"type": "string", "description": "Pays the tags account's rent (default: the creator); signs"}}),
    );
}

fn base() -> Value {
    let s = json!({"type": "string"});
    let i = json!({"type": "integer"});
    // Request bodies take whole numbers as JSON numbers or as their text.
    let n = json!({"oneOf": [{"type": "integer"}, {"type": "string", "pattern": "^\\s*-?[0-9]+\\s*$"}]});
    let mut doc = json!({
        "openapi": "3.1.0",
        "info": {
            "title": "Predicant Gateway",
            "version": env!("CARGO_PKG_VERSION"),
            "description": "Optional, replaceable gateway for the Predicant prediction-market protocol on Solana. Reads reflect chain state (each response carries the slot). Writes return unsigned transactions; the gateway never holds user keys. Anyone can run one.",
            "license": {"name": "MIT"}
        },
        "paths": {
            "/v1/health": get("Gateway and chain status", json!([])),
            "/v1/health/detail": get("The deployment's health: issues, RPC use and projected credits, processes, overdue markets, wallets with runway, deadlines, the transaction feed, money checks, the deploy, browser error counts, event and log counts", json!([])),
            "/witness/{index}/identity": get("A hosted witness's identity (forwarded to the witness service; 404 when there is none)", json!([path_param("index")])),
            "/witness/{index}/attest": {"post": {"summary": "A hosted witness's signed reading of a market's source (forwarded to the witness service; body at most 16 KB)", "parameters": [path_param("index")], "requestBody": {"required": true, "content": {"application/json": {}}}, "responses": {"200": {"description": "The witness's signed statement", "content": {"application/json": {}}}}}},
            "/v1/markets": get("List markets", json!([q("status", "string"), q("kind", "string"), q("q", "string"), q("limit", "integer")])),
            "/v1/markets/{address}": get("One market with its batches", json!([path_param("address")])),
            "/v1/markets/{address}/history": get("YES price after each cleared batch", json!([path_param("address")])),
            "/v1/markets/{address}/integrity": get("Who trades, concentration and wash-trading flags, from delivered orders", json!([path_param("address")])),
            "/v1/events/{event_id}": get("All markets on one event", json!([path_param("event_id")])),
            "/v1/quote": get("Quote an order with the program's own clearing code", json!([q("market", "string"), q("side", "string"), q("action", "string"), q("shares", "integer"), q("budget", "integer")])),
            "/v1/positions/{owner}": get("Holdings, pending and undelivered orders, and redeemable winnings", json!([path_param("owner")])),
            "/v1/balances/{owner}": get("A wallet's SOL (lamports) and pUSDC (base units), read with the gateway's RPC", json!([path_param("owner")])),
            "/v1/feeds": get("Live Pyth prices", json!([])),
            "/v1/trades": {"get": {
                "summary": "Recent trades, newest first: one row per order, placed then filled or refunded",
                "description": "Rows appear when an order is placed (status placed) and change when its batch clears (filled at the batch's price for its side, or refunded when left out) and when it is delivered (exact amount and fee). The same rows arrive live as `trade` messages on /v1/stream. Rebuilt from the chain when the gateway starts.",
                "parameters": [
                    {"name": "limit", "in": "query", "required": false, "schema": {"type": "integer", "default": 50, "minimum": 1, "maximum": 200}},
                    {"name": "before", "in": "query", "required": false, "schema": s, "description": "Cursor: the `next` value of the previous page (a trade id)"},
                    {"name": "market", "in": "query", "required": false, "schema": s, "description": "Only this market"}
                ],
                "responses": {
                    "200": {"description": "OK", "content": {"application/json": {"schema": {"type": "object", "properties": {
                        "slot": i, "now": i,
                        "trades": {"type": "array", "items": {"$ref": "#/components/schemas/Trade"}},
                        "next": {"type": ["string", "null"], "description": "Cursor for the next (older) page; null at the end"},
                        "summary": {"type": "object", "properties": {"trades_1h": i, "volume_24h": i, "traders_24h": i}}
                    }}}}},
                    "400": {"description": "Unknown cursor or bad market address"}
                }
            }},
            "/v1/markets/{address}/explainer": {
                "get": {"summary": "Neutral plain-language description of a market (AI-written, decides nothing), if one was written", "parameters": [path_param("address")], "responses": {"200": {"description": "OK", "content": {"application/json": {}}}}},
                "post": {"summary": "Ask for the description to be written (needs a gateway with an AI key)", "parameters": [path_param("address")], "responses": {"200": {"description": "Already up to date"}, "202": {"description": "Being written"}, "501": {"description": "No AI configured"}}}
            },
            "/v1/witnesses": get("Registered web witnesses", json!([])),
            "/v1/witnesses/{address}": get("One witness by its 0x address", json!([path_param("address")])),
            "/v1/sources": get("Integrity records of web sources (one per host)", json!([])),
            "/v1/sources/{host}": get("One web source's integrity record", json!([path_param("host")])),
            "/v1/lookup/metar": {"get": {
                "summary": "The latest METAR report of up to 10 airports from the Aviation Weather Center (aviationweather.gov, US National Weather Service), for the create page's world-weather picker",
                "description": "aviationweather.gov sends no CORS header, so browsers read it through here. Only that host is read; each airport's answer is kept 5 minutes and outside requests are capped. Witnesses fetch reports themselves: this is a preview and decides nothing.",
                "parameters": [{"name": "ids", "in": "query", "required": true, "description": "Comma-separated ICAO codes (four letters or digits each, at most 10), like EGLL,RJTT", "schema": {"type": "string", "pattern": "^[A-Za-z0-9]{4}(,[A-Za-z0-9]{4}){0,9}$"}}],
                "responses": {
                    "200": {"description": "{reports: [{icao, name, temp_c (°C as reported, the field the METAR template reads), observed_ts, raw}], missing: [codes with no report], source}"},
                    "400": {"description": "ids missing, not ICAO codes, or more than 10"},
                    "429": {"description": "Rate limited; see Retry-After"},
                    "502": {"description": "The Aviation Weather Center didn't answer"},
                    "503": {"description": "Too many outside requests this minute; see Retry-After"}
                }
            }},
            "/v1/stats": {"get": {
                "summary": "Pilot metrics, split into the gateway's known demo/bot/operator keys (ours) and everyone else (others)",
                "description": "Market lifecycles and INVALID rate, close-to-settlement and close-to-first-payout times, challenges and disputes, batch fills and refunds by reason, execution cost against the price before each batch, witness readings, FETCH_FAILED share and reading-to-post latency, and per-host source success rates. Computed from indexed program events and cached accounts. Known keys come from PREDICANT_KNOWN_KEYS / PREDICANT_KNOWN_KEYS_FILE (default none).",
                "parameters": [],
                "responses": {"200": {"description": "OK", "content": {"application/json": {"schema": {"$ref": "#/components/schemas/Stats"}}}}}
            }},
            "/v1/tx/create-market": post("Create and fund a market", &["creator", "rule", "close_ts"], json!({"creator": s, "rule": {"type": "object", "description": "{kind: pyth_price | web_proof, ...} (token_balance and token_supply are retired); pyth_price takes feed (SOL/USD | BTC/USD) or feed_id, mint (optional, defaults to the feed's token), test ({type: level, cmp, level} | {type: move, bps} | {type: range, low, high}; prices as decimal text), witnesses, threshold, max_conf_bps, max_delay_secs, and returns only the create transaction (then check-volume, open-price, open); web_proof takes url, check (the shape rule.check has in a MarketView: text_contains needs marker; json needs guard when mode is final_result), witnesses (0x addresses), threshold, max_age_secs, grace_secs, mode (final_result | before_deadline), observe_after"}, "close_ts": n, "params": {"type": "object", "additionalProperties": false, "description": "Whole numbers (JSON numbers or numeric text); unknown keys are refused. b, initial_price_bps, fee_bps, batch_slots, challenge_slots, keeper_bounty, max_vault, witness_fee, clear_reward, clear_reserve, order_fee"}, "collateral_mint": s})),
            "/v1/tx/check-volume": post("Price markets, step 2 of 4: the gateway asks the market's witnesses for the token's 24-hour volume and returns a check_volume transaction with n − f readings showing at least $50M", &["submitter", "market"], json!({"submitter": s, "market": s})),
            "/v1/tx/open-price": post("Price markets, step 3 of 4: witnesses' prices and a fresh Pyth reading; returns a record_open_price transaction (send at once: the reading must be ≤ 60 s old when it lands)", &["submitter", "market"], json!({"submitter": s, "market": s, "price_update": s})),
            "/v1/tx/open": post("Open a created market (price markets: step 4 of 4, within 10 minutes of the checks); the creator signs and funds it", &["submitter", "market"], json!({"submitter": {"type": "string", "description": "The market's creator"}, "market": s})),
            "/v1/tx/order": post("Place an order in the open batch", &["owner", "market", "side"], json!({"owner": s, "market": s, "side": {"enum": ["yes", "no"]}, "action": {"enum": ["buy", "sell"]}, "shares": n, "budget": {"oneOf": [{"type": "integer"}, {"type": "string", "pattern": "^\\s*-?[0-9]+\\s*$"}], "description": "Total to spend on a buy, the market's placement fee (order_fee) included"}, "limit": n, "slippage_bps": n})),
            "/v1/tx/claim": post("Deliver a cleared order", &["payer", "market", "batch_id", "index"], json!({"payer": s, "market": s, "batch_id": n, "index": n})),
            "/v1/tx/send": post("Relay a signed Predicant transaction through the gateway's RPC (422: not one it carries; send it yourself)", &["transaction"], json!({"transaction": s})),
            "/v1/tx/status": post("Statuses of up to 32 transaction signatures", &["signatures"], json!({"signatures": {"type": "array", "items": s}})),
            "/v1/blockhash": get("A recent blockhash at confirmed", json!([])),
            "/v1/tx/sets": post("Mint or redeem complete sets", &["owner", "market", "amount", "mint"], json!({"owner": s, "market": s, "amount": n, "mint": {"oneOf": [{"type": "boolean"}, {"enum": ["true", "false"]}]}})),
            "/v1/tx/observe": post("Post the deciding reading", &["observer", "market"], json!({"observer": s, "market": s, "price_update": s})),
            "/v1/tx/settle": post("Settle a market", &["settler", "market"], json!({"settler": s, "market": s})),
            "/v1/tx/redeem": post("Redeem all holdings in a settled market", &["owner", "market"], json!({"owner": s, "market": s})),
            "/v1/faucet": {"post": {"summary": "Devnet only: receive 100 pUSDC (Predicant's devnet test dollar), once per wallet per hour; a wallet's first claim also brings 0.03 SOL, once", "requestBody": {"content": {"application/json": {"schema": {"type": "object", "properties": {"owner": s}}}}}, "responses": {"200": {"description": "Sent"}, "429": {"description": "This wallet claimed within the last hour"}}}},
            "/v1/pnl/{owner}": {"get": {"summary": "A wallet's gain or loss: value of shares held now plus collateral received, minus collateral spent (base units)", "parameters": [{"name": "owner", "in": "path", "required": true, "schema": s}], "responses": {"200": {"description": "value, cost, received, pnl, pnl_pct, markets[]"}}}},
            "/v1/history/{owner}": {"get": {"summary": "How a wallet has done: every market it traded with its result and fills, its record, realized gain by day, calibration by price paid, and other income (base units)", "parameters": [{"name": "owner", "in": "path", "required": true, "schema": s}], "responses": {"200": {"description": "summary, record, daily[], calibration, income, markets[]"}}}},
            "/v1/totals": {"get": {"summary": "Open positions across every wallet and the collateral in the markets, from the gateway's records", "responses": {"200": {"description": "open_positions, wallets_with_open_positions, open_markets, held_in_markets, held_in_open_markets (base units), collateral_mint"}}}},
            "/v1/faucet/{owner}": {"get": {"summary": "The faucet's terms and when this wallet may claim next", "parameters": [{"name": "owner", "in": "path", "required": true, "schema": s}], "responses": {"200": {"description": "enabled, symbol, mint, amount, every_secs, next_claim_at (null = now), now, sol {amount, available, received, note}"}}}},
            "/v1/premium/history/{address}": {"get": {"summary": "Paid (x402 V2): full fill-by-fill history", "parameters": [path_param("address")], "responses": {"200": {"description": "History"}, "402": {"description": "Payment required; see the PAYMENT-REQUIRED header"}}}},
            "/v1/stream": {"get": {"summary": "WebSocket stream of market changes, program events and trade rows ({type: trade, market, slot, ts, trade: Trade})", "responses": {"101": {"description": "Switching protocols"}}}},
            "/mcp": {"post": {"summary": "Model Context Protocol endpoint for AI agents (JSON-RPC)", "responses": {"200": {"description": "JSON-RPC response"}}}},
            "/.well-known/mcp.json": {"get": {"summary": "Discovery document for the MCP server: name, URL, transport http, auth none, every tool with a one-line summary, links to the docs", "responses": {"200": {"description": "name, title, description, url, transport, protocolVersion, auth, tools[{name, summary}], docs"}}}}
        },
        "components": {"schemas": {
            "Trade": {"type": "object", "properties": {
                "id": {"type": "string", "description": "market:batch_id:index"},
                "market": s, "title": {"type": ["string", "null"]}, "kind": {"type": ["string", "null"], "description": "The market's rule kind"},
                "batch_id": i, "index": i, "trader": {"type": "string", "description": "The order's owner"},
                "side": {"enum": ["yes", "no"]}, "action": {"enum": ["buy", "sell"]}, "shares": i,
                "price": {"type": ["number", "null"], "description": "Per share, the batch's price for this side (filled only)"},
                "amount": {"type": ["integer", "null"], "description": "Collateral paid (buy) or received before fee (sell); 0 when refunded"},
                "fee": {"type": ["integer", "null"], "description": "Known once delivered"},
                "status": {"enum": ["placed", "filled", "refunded"]},
                "slot": i, "ts": {"type": ["integer", "null"]}, "signature": {"type": "string", "description": "The placing transaction"},
                "updated_slot": i
            }},
            "Warning": {"type": "object", "properties": {
                "code": {"type": "string", "description": "Stable code, e.g. no_fault_tolerance (docs/MARKET-POLICY.md lists them)"},
                "severity": {"enum": ["info", "caution", "serious"]},
                "text": {"type": "string", "description": "Plain-language explanation"}
            }},
            "Dist": {"type": "object", "properties": {"n": i, "mean": {"type": ["number", "null"]}, "median": {"type": ["number", "null"]}, "p90": {"type": ["number", "null"]}, "max": {"type": ["number", "null"]}}},
            "StatsSection": {"type": "object", "properties": {
                "markets": {"type": "object", "description": "created, opened, trading, awaiting_result, settled, yes, no, invalid, invalid_rate"},
                "settlement": {"type": "object", "description": "close_to_settle_secs, close_to_first_payout_secs, settle_to_first_payout_secs (Dist)"},
                "disputes": {"type": "object", "description": "web_challenges, price_readings_replaced, retractions"},
                "batches": {"type": "object", "description": "cleared, with_fills, orders_filled, orders_left_out, whole_batch_refunds {result, stale, limit}"},
                "orders": {"type": "object", "description": "placed, delivered, filled, refunded, refunds_by_reason {limit, result, stale, cap: null}, fill_rate, unique_traders, volume"},
                "execution": {"type": "object", "description": "fills_measured, cost_vs_pre_batch_price_bps, fee_bps, limit_headroom_bps (Dist)"},
                "witnesses": {"type": "object", "description": "readings_paid, by_result, fetch_failed_share, claim_signatures, challenge_signatures, reading_to_post_secs (Dist), per_witness"},
                "sources": {"type": "array", "items": {"type": "object", "description": "host, readings, readable, malformed, fetch_failed, success_rate"}}
            }},
            "Stats": {"type": "object", "properties": {
                "slot": i, "generated_ts": i, "known_keys": i, "split": s,
                "share_ours": {"type": "object", "description": "markets, orders, volume, witness_readings: ours as a share of all"},
                "ours": {"$ref": "#/components/schemas/StatsSection"},
                "others": {"$ref": "#/components/schemas/StatsSection"},
                "all": {"$ref": "#/components/schemas/StatsSection"},
                "network": {"type": "object", "description": "source_records (on-chain per-host counters), source_disagreements, witness_slashings, registered_witnesses"},
                "notes": {"type": "array", "items": s}
            }},
            "Unsigned": {"type": "object", "properties": {
            "transactions": {"type": "array", "items": {"type": "string", "description": "base64 legacy transaction with empty signatures"}},
            "transaction": {"type": "string"},
            "message": {"type": "string", "description": "What the transaction does, in words"}
        }}}}
    });
    badge_paths(&mut doc);
    doc
}

/// Badges (predicant-badges): progress and claim transactions.
fn badge_paths(doc: &mut Value) {
    let s = json!({"type": "string"});
    let paths = &mut doc["paths"];
    paths["/v1/badges/{owner}"] = get(
        "A wallet's badges: each with what it asks for, progress, and state locked | claimable | owned | burned; evidence (transaction signatures) for earned attested badges",
        json!([path_param("owner")]),
    );
    paths["/v1/tx/claim-badge"] = post(
        "Mint one earned badge (non-transferable Token-2022). The owner signs and pays; attested badges carry the gateway's voucher in an ed25519 instruction valid for 10 minutes",
        &["owner", "badge"],
        json!({"owner": s, "badge": {"type": "string", "description": "Slug (regular, called-it, ...) or id"}, "tier": {"enum": ["bronze", "silver", "gold"]}}),
    );
}

#[cfg(test)]
mod tests {
    #[test]
    fn documents_tags() {
        let d = super::document();
        assert!(d["paths"]["/v1/tags"]["get"].is_object());
        assert!(d["paths"]["/v1/tx/tag-market"]["post"].is_object());
        assert!(d["paths"]["/v1/markets"]["get"]["parameters"].as_array().unwrap().iter().any(|p| p["name"] == "tag"));
        assert!(d["paths"]["/v1/tx/create-market"]["post"]["requestBody"]["content"]["application/json"]["schema"]["properties"]["tags"].is_object());
    }

    #[test]
    fn documents_witness_payoffs() {
        let d = super::document();
        let w = &d["components"]["schemas"]["Witness"]["properties"];
        for k in ["earned", "paid_readings", "markets_paid", "first_paid_ts", "last_paid_ts", "backing", "registered_ts"] {
            assert!(w["payoff"]["properties"][k].is_object(), "payoff.{k}");
        }
        let list = &d["paths"]["/v1/witnesses"]["get"]["responses"]["200"]["content"]["application/json"]["schema"]["properties"];
        assert!(list["sol_usd"].is_object() && list["witnesses"]["items"]["$ref"].is_string());
        assert!(d["paths"]["/v1/witnesses/{address}"]["get"]["responses"]["200"]["content"]["application/json"]["schema"]["properties"]["witness"].is_object());
    }
}
