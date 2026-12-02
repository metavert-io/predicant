# Predicant Gateway API (v1)

The gateway is optional. Everything it does can be done directly against Solana
RPC with the SDK. Anyone can run one (`predicant-gateway serve`). Its MongoDB is
a cache that can be rebuilt from the chain at any time (`predicant-gateway reindex`).

Every read response includes `"slot"` (the chain slot the data reflects) and the
on-chain addresses involved, so a client can verify any answer against RPC.

Write endpoints never take private keys. They return an **unsigned** transaction
(base64, legacy wire format) for the client to sign and send itself.

Amounts are integers in base units (the collateral mint's decimals, 6 for USDC).
Prices are floats in [0, 1].

## Types

```jsonc
// MarketView
{
  "address": "base58",            // market account
  "event_id": "hex64",            // sha256 of the event spec; shared by all markets on the same event
  "creator": "base58",
  "title": "SOL/USD ≥ 80.00 at 2026-12-05 21:00:00 UTC",   // generated from the rule
  "rule_kind": "pyth_price" | "token_supply" | "token_balance" | "web_proof" | "question" (retired: settles INVALID),
  "rule": { ... },                // rule fields, e.g. {"feed_id":"hex","feed_symbol":"SOL/USD","feed_account":"base58","cmp":"gte","threshold":8000000000,"expo":-8,"threshold_display":"80.00","max_conf_bps":100,"max_delay_secs":60}
  "rule_text": "YES if the SOL/USD price is at or above 80.00 in the first Pyth reading ...",
  "rule_symbolic": "rule        pyth_price\nfeed        SOL/USD\n...",   // exactly what code checks
  "close_ts": 1796000000,
  "created_ts": 1795990000,
  "status": "trading" | "observed" | "settled",
  "outcome": "none" | "yes" | "no" | "invalid",
  "price_yes": 0.62,
  "b": 100000000, "subsidy": 69314721, "initial_price_bps": 5000,
  "fee_bps": 100, "batch_slots": 5, "challenge_slots": 150, "keeper_bounty": 2000000,
  "volume": 123000000, "trades": 14,
  "collateral_mint": "base58", "collateral_decimals": 6, "collateral_program": "base58",
  "q_yes": "decimal string", "q_no": "decimal string",   // LMSR state (with the opening offset), for exact local quotes
  "max_vault": null | 250000000, "opened": true,
  "yes_mint": "base58", "no_mint": "base58",
  "vault_balance": 190000000,
  "open_batch": null | { "id": 3, "close_slot": 412345678, "orders": 2 },
  "next_batch_id": 4, "next_to_clear": 3,
  "observation": null | { "value": 8123000000, "value_display": "81.23", "publish_time": 1796000002, "by": "base58", "challenge_end_slot": 412345900 },
  // Only in GET /v1/markets/{address}, for web_proof markets: the posted evidence (null until someone posts it)
  "evidence": null | { "claim": "holds" | "does_not_hold", "claim_outcome": "yes" | "no",
    "sightings": [{ "witness": "0x…", "fetched_at": 1796000000, "http_status": 200, "content_sha256": "hex64", "extracted": "true" }],
    "posted_by": "base58", "posted_slot": 1, "posted_ts": 1796000010,
    "challenged": false, "challenger": null | "base58", "challenged_ts": 0, "challenge_sightings": [],
    "settles": "yes" | "no" | "invalid" },
  "slot": 412345000
}

// Witness
{ "address": "0x…", "account": "base58", "operator": "base58", "name": "…", "endpoint": "https://…", "stake": 1000000000,
  "registered_slot": 1, "unbond_at_slot": 0, "slashed": false, "attestations": 3, "last_attested_slot": 9,
  "obligations_until": 1796100000, "max_obligation_secs": 5184000, "active": true }

// WebSource (one per host)
{ "host": "statsapi.mlb.com", "account": "base58", "proofs": 4,
  "sightings": { "holds": 9, "does_not_hold": 2, "malformed": 0, "fetch_failed": 1 },
  "disagreements": 0, "retractions": 0, "first_seen_slot": 1, "last_seen_slot": 9 }

// BatchView
{ "address": "base58", "market": "base58", "id": 3, "status": "open" | "cleared",
  "open_slot": 1, "close_slot": 6, "cleared_slot": 9,
  "price_yes": 0.61, "price_no": 0.40,          // per-share price paid in this batch (null if that side did not trade)
  "orders": [ { "index": 0, "owner": "base58", "side": "yes"|"no", "action": "buy"|"sell", "shares": 1000000, "limit": 700000,
                "state": "pending"|"filled"|"excluded"|"claimed", "amount": 610000, "fee": 6100 } ] }

// Quote (unchanged shape; side and action are strings)
{ "side": "yes", "action": "buy", "shares": 10000000, "amount": 6100000, "fee": 61000,
  "avg_price": 0.61, "price_yes_after": 0.64, "batch_orders": 2, "suggested_limit": 6222000 }
```

## Reads

| Method | Path | Returns |
|---|---|---|
| GET | `/v1/health` | `{ ok, cluster, program_id, rpc_slot, indexed_slot, version, mongo: bool }` |
| GET | `/v1/markets?status=&kind=&q=&limit=` | `{ slot, markets: [MarketView] }` (newest first) |
| GET | `/v1/markets/{address}` | `{ slot, market: MarketView, batches: [BatchView] (latest 10) }` |
| GET | `/v1/markets/{address}/history` | `{ slot, points: [{ slot, ts, price_yes, volume }] }` (one per cleared batch) |
| GET | `/v1/markets/{address}/integrity` | `{ unique_traders, volume, top1_share, top5_share, hhi, self_cross_volume, round_trip_shares, flags: [{kind, words, …}], top_traders }` from delivered orders |
| GET | `/v1/events/{event_id}` | `{ slot, markets: [MarketView] }` all markets on one event |
| GET | `/v1/quote?market=&side=yes\|no&action=buy\|sell&shares=` or `&budget=` | `{ slot, quote: Quote, order_fee }` (a budget includes the market's placement fee, which comes out of it first) |
| GET | `/v1/positions/{owner}` | `{ slot, positions: [{ market, title, yes, no, status, outcome, redeemable }], usdc }` |
| GET | `/v1/markets/{address}/explainer` | `{ market, note: null \| { description, sources: [{url, title}], model, created_ts, … }, stale, generating, available }` — a neutral, AI-written description of the market (what it asks; what decides YES / NO / INVALID; for web-proof markets what the source and check mean). No odds or predictions; it decides nothing. `POST` the same path to have it written (202 while writing, 501 if the gateway has no AI key) |
| GET | `/v1/witnesses` | `{ slot, witnesses: [Witness] }` every registered witness |
| GET | `/v1/witnesses/{address}` | `{ slot, witness: Witness }` by 0x address |
| GET | `/v1/sources` | `{ slot, sources: [WebSource] }` most proofs first |
| GET | `/v1/sources/{host}` | `{ slot, source: WebSource }` |
| GET | `/v1/feeds` | `{ feeds: [{ symbol, feed_id, account, price, publish_time }] }` live Pyth readings |
| GET | `/openapi.json` | OpenAPI 3.1 document |

## Writes (unsigned transactions)

All return `{ transactions: ["base64", ...], transaction: "<transactions[0]>", message: "what this does, in words", ...extra }`.
Sign and send `transactions` in order, waiting for each to confirm (create-market returns two).

| Path | Body | Extra |
|---|---|---|
| POST `/v1/tx/create-market` | `{ creator, rule: {kind, ...}, close_ts, params: { b, initial_price_bps, fee_bps, batch_slots, challenge_slots, keeper_bounty, max_vault, witness_fee, clear_reward, clear_reserve, order_fee }, collateral_mint? }`. Kinds: `pyth_price` and `web_proof` (`token_balance` and `token_supply` are retired). `web_proof` rules take `{ url, check, witnesses: ["0x…"], threshold, max_age_secs?, grace_secs?, mode?: "final_result" \| "before_deadline", observe_after? }` with `check` in the shape `rule.check` has in a MarketView: `text_contains` needs a `marker` (text that must be on the page for a reading to count), and a `json` check needs a `guard` (the page saying the result is final) when `mode` is `final_result`; `challenge_slots` defaults to 300 for them | `market, event_id, title` |
| POST `/v1/tx/order` | `{ owner, market, side, action, shares? , budget?, limit?, slippage_bps? }`. Every order also pays the market's non-refundable `order_fee`; a `budget` includes it | `batch_id, quote, limit, order_fee, max_spend` |
| POST `/v1/tx/claim` | `{ payer, market, batch_id, index }` | |
| POST `/v1/tx/sets` | `{ owner, market, amount, mint: bool }` | |
| POST `/v1/tx/observe` | `{ observer, market, price_update? }` (Pyth markets, and token markets created before they were retired; web-proof evidence is posted with the CLI or SDK) | |
| POST `/v1/tx/settle` | `{ settler, market }` (web-proof markets settle from their evidence record: YES/NO, or INVALID if challenged) | |
| POST `/v1/tx/redeem` | `{ owner, market }` (redeems everything the owner holds) | `paid` |
| POST `/v1/faucet` | `{ owner }` devnet only: the gateway mints 1,000 test USDC and sends it | `signature` |

## Streams

`GET /v1/stream` (WebSocket). Messages: `{ "type": "market" | "batch_cleared" | "order_placed" | "order_claimed" | "observed" | "web_proven" | "settled" | "redeemed" | "sets" | "market_created" | "explainer_ready", "market": "base58", "slot": n, ...payload }`, plus `witness_registered` and `witness_slashed` (no `market`).

## Agents

`POST /mcp` is a Model Context Protocol server (streamable HTTP, JSON responses). Tools:
`find_markets`, `describe_market`, `quote`, `build_order`, `build_create_market`, `build_settle`,
`witnesses`, `web_sources`, `positions`, `live_prices`. Build tools return unsigned transactions; agents sign with their own keys.

## Paid endpoints (x402)

`GET /v1/premium/history/{address}` returns every delivered order (`fills`: owner, side, action, shares, amount, fee) plus the per-batch price points.
Without payment it answers `402 Payment Required` with x402 V2 payment requirements
(Solana, USDC). Retry with the `PAYMENT-SIGNATURE` header carrying a signed payment
transaction. Everything a trader needs stays free; payment only buys bulk data from
a gateway operator.
