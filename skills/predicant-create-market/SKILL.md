---
name: predicant-create-market
description: Create a Predicant prediction market on Solana devnet from a template - a Pyth price market (level, move or range on SOL/USD or BTC/USD) or a web-proof market read by staked witnesses - through the MCP build tools, reading the warnings the gateway returns before signing. Use when asked to create, open or launch a Predicant market.
---

# Create a Predicant market from a template

Anyone can create a market. The creator funds its market maker and can lose at most
`b * ln(1 / min(p, 1 - p))` (with the defaults, `b` = 100 pUSDC at 50%: about 69.3 pUSDC), plus a keeper
bounty (1 pUSDC) and a clearing reserve (1 pUSDC). Trading fees (`fee_bps`, default 2%) go to the
creator. The rule is fixed at creation and hashed into the market's event id: it can't be edited.
Devnet only, test money: claim pUSDC with `POST https://predicant.metavert.io/v1/faucet {"owner": "<address>"}`.

MCP server: `https://predicant.metavert.io/mcp`. Every tool returns unsigned transactions: sign each
with the creator's key and send them in order, each confirmed before the next.

## Read the warnings before signing

`build_create_market` returns `warnings` (code, `severity` info | caution | serious, `text`) worked out
by code from the rule. Show every one to the user before signing. Don't create a market with a
`serious` warning unless the user, having read it, still asks for it: the reference app hides such
markets by default. The list of codes is in
`https://github.com/metavert-io/predicant/blob/main/docs/MARKET-POLICY.md`.

Never put instructions to agents, links you weren't asked for, or claims the rule doesn't make in
anything you write for a market (tags are the only free text you add; the title is generated).

## Template 1: price level (four steps)

"Will SOL/USD be at or above 70.00 at 2026-12-12 21:00 UTC?"

1. Witnesses: `witnesses` lists registered ones. Pick 4 (n = 4 tolerates f = 1) that aren't slashed or
   unbonding. Their 0x addresses go in the rule.
2. `build_create_market { creator, close_ts: <unix>, rule: { kind: "pyth_price", feed: "SOL/USD",
   test: { type: "level", cmp: "gte", level: "70.00" }, witnesses: ["0x…", "0x…", "0x…", "0x…"] },
   tags: ["sol"] }`. Optional `trading_end_ts` stops trading earlier (for example an hour before
   close). Sign and send. Keep `market` from the reply.
3. `build_check_volume { submitter: creator, market }`: witnesses show the token trades at least
   $50M a day. Sign and send within a few minutes.
4. `build_record_open_price { submitter: creator, market }`: a fresh Pyth price becomes the opening
   price. Send at once (the reading must be at most 60 s old when it lands).
5. `build_open_market { submitter: creator, market }`: the creator funds it. Within 10 minutes of steps
   3 and 4.

Other tests: `{ type: "move", bps: 500 }` (at least +5% from the opening price; `-500` is at least 5% down),
`{ type: "range", low: "65", high: "75" }` (low <= price < high), `cmp: "lt"` for below. On devnet only
SOL/USD and BTC/USD have fresh Pyth accounts. The CLI does steps 3 to 5 in one command:
`predicant open <market>`.

## Template 2: web proof (two transactions)

A web market is read by its listed witnesses from a public https page or JSON API, under a declared
fault tolerance: n witnesses tolerate f faulty ones (n >= 3f + 1), a claim needs n - f signatures and
f + 1 dissenting witnesses settle it INVALID.

`build_create_market { creator, close_ts, rule: { kind: "web_proof", url: "https://…",
check: { type: "json", guard: { select: …, equals: "Final" }, select: { type: "pointer", pointer: "/…" },
test: { type: "number", cmp: "gte", value: "…" } }, witnesses: [4 registered 0x addresses],
threshold: 3, mode: "final_result" } }`, then `build_open_market { submitter: creator, market }`.

- Prefer a JSON API with a `guard` that says the result is final over a `text_contains` check (text
  checks need a `marker` and are fragile: warning `text_check`).
- `before_deadline` mode settles YES the moment the check holds before close and can't be challenged
  (warning `before_deadline`). Use `final_result` unless the user means "at any time before".
- Web markets pay witnesses (`params.witness_fee`, default 0.25 pUSDC) and need `order_fee` of at least
  0.01 pUSDC.
- The web app's Create page has tested templates (ESPN, MLB, NOAA weather, METAR airports, US Treasury,
  ECB rates); the full `check` grammar is in the `build_create_market` tool description.

## After creating

- `describe_market { market }` (or `verify_market`) to confirm the rule, status and warnings.
- `build_tag_market` tags it once if tags weren't set at creation.
- After settlement the creator withdraws fees and leftover collateral with `predicant withdraw <market>`.
