# Predicant web app

A static React app for Predicant: browse markets, trade in fair batches, create markets, settle
them and redeem, from any Solana wallet. It reads through an optional gateway and falls back to
reading Solana directly, so it keeps working when no gateway is running.

Stack: React 19, Vite 7, Tailwind 4, TypeScript 5.9, `@solana/web3.js` 1.x, wallet-adapter
(Wallet Standard: Phantom, Solflare, Backpack), `@anchor-lang/core` with the program IDL, `@swig-wallet/classic` for agent budgets.

## Run

```sh
cd web
npm install

npm run dev:mock        # demo fixtures, no network: http://127.0.0.1:4880
npm run dev             # devnet; uses VITE_GATEWAY_URL if set, Solana RPC otherwise

npm run typecheck
npm run test            # vitest: borsh/event ids, PDAs, LMSR, clearing and quotes vs Rust; chain decoding; agent mandates
npm run build           # static site in dist/ (relative paths + hash routes: any host or IPFS)
npm run build:mock      # the demo build in dist-mock/
```

The dev server only listens on 127.0.0.1 (port 4880, `strictPort`). Set `PREDICANT_WEB_PORT` to
change the port.

## Settings

Vite reads them at build time (`.env.local`, or the shell). See `.env.example`.

| Variable | Default | What it does |
|---|---|---|
| `VITE_GATEWAY_URL` | none | Gateway base URL (docs/API.md). Optional. |
| `VITE_RPC_URL` | `https://api.devnet.solana.com` | Solana RPC for direct reads and for sending transactions. |
| `VITE_RPC_WS_URL` | derived from the RPC URL | Websocket endpoint for live account changes in direct mode. |
| `VITE_CLUSTER` | `devnet` | Labels and Solana Explorer links. |
| `VITE_COLLATERAL_MINT` | none | Devnet test USDC mint (6 decimals). Needed to create markets. |
| `VITE_DONATE_ADDRESS` | the project's devnet wallet (off mainnet), which funds new users' first SOL and the demo's bots | Where the footer's Donate button sends SOL. No default on mainnet, so the button hides unless set. |
| `VITE_MOCK` | off | `1` shows fixtures and a simulated keeper; nothing touches the network. |

## The three data modes

Every page reads through one interface, `DataSource` (`src/lib/source.ts`), whose shapes are the
gateway's JSON types from `docs/API.md` (`src/lib/types.ts`):

- **Gateway** (`src/lib/gateway.ts`): REST reads, `/v1/stream` WebSocket for live updates,
  `/v1/tx/*` for unsigned transactions (every transaction in `transactions` is signed by the
  wallet, then sent in order, each confirmed before the next), `/v1/faucet` for test USDC (and,
  with a wallet's first claim, a little devnet SOL). Signed transactions go out through the
  gateway's relay (`/v1/blockhash`, `/v1/tx/send`, `/v1/tx/status`, `src/lib/relay.ts`), which
  spares the browser the public RPC's rate limits; the app sends straight to the RPC when the
  relay is missing (404) or unreachable, or declines a transaction (422), and shows a refusal
  (400) or the RPC's rejection (502) as is.
- **Direct to Solana** (`src/lib/chain.ts`): `getProgramAccounts` with the Anchor discriminator
  filter, decoded with the IDL; batches by a `memcmp` on their market; positions from Token-2022
  accounts; price history from `BatchCleared` events in recent transaction logs (falling back to
  batch accounts); live Pyth SOL/USD from the `PriceUpdateV2` account; `onProgramAccountChange`
  for live updates. Every transaction is built in the browser with the Anchor program client.
- **Mock** (`src/lib/mock.ts`): fixtures in the same shapes plus a small simulation (slots tick,
  bots place orders, a keeper clears batches with the real clearing code). Clearly labelled.
  `?demo=no-cash` before the `#` (e.g. `http://127.0.0.1:4880/?demo=no-cash#/`) starts the demo
  wallet with its shares but no pUSDC: selling shows the placement-fee note and its faucet button.

`src/lib/data.tsx` picks the source. In "Automatic" it uses the gateway while `/v1/health`
answers (checked every 4 s) and Solana otherwise; any gateway call that cannot reach it flips
to Solana at once and retries there, and the header says "Reading directly from Solana". The
same happens for writes: if the gateway cannot build a transaction, the browser builds it. The
source switch in the header also offers "Gateway only" and "Solana only".

Web-proof evidence signatures are always read from the evidence account on Solana (the
gateway's view leaves them out), and "Verify signatures" on a market page recomputes each
statement digest and recovers its secp256k1 signer in the browser. Posting evidence,
challenges and re-checks need witness signatures, so keepers and the CLI do them
(`predicant prove | challenge | recheck <market>`); the app shows where they stand and offers
Settle and Collect bond. Question markets (decided by votes) are retired: they show as retired
and settle INVALID.

## Agent budgets (mandates)

The Agents page has "Give an agent a budget": a person lets an AI agent trade for them with
limits Solana enforces. The limits live in a [Swig](https://onswig.com) smart wallet
(`@swig-wallet/classic` 3.0.0, program `swigypWHEksbC64pWKwah1WTeh9JXwx8H1rJHLdbQMB`) whose owner is
the person's passkey (P-256 WebAuthn: Face ID, Touch ID or a security key).

1. **Create** (one passkey prompt to make the passkey; the connected wallet signs): the Swig wallet
   with the passkey as its only full-control role, its USDC account, and 0.06 SOL for the
   refundable rent an order pays when it opens a new batch. The passkey's user handle is the Swig
   id, so "I already have one" finds the wallet again on any device the passkey syncs to.
2. **Fund**: "Get 1,000 test USDC" (the gateway faucet, owner = the funds address) or "Add USDC"
   from the connected wallet. "Move it back" returns it (passkey).
3. **Give a budget** (two passkey prompts): a role limited to the Predicant program, `budget` of
   the collateral mint and 0.05 SOL of batch rent, then a session approving the agent's ed25519
   key until the chosen date (Swig counts it in slots; dates shown are estimates from the measured
   slot time). "Extend 7 days" approves a new window; "Stop agent" removes the role.

Each order counts its whole limit against the budget; refunds when it fills for less do not refill
it. Agents can buy, not sell: selling would move outcome tokens, which the role does not allow.

Passkeys need a named host: open `http://localhost:4880`, not `127.0.0.1` (an IP is not a valid
WebAuthn relying party). The connected wallet only pays fees; it gains no control.

**The agent side** is `tools/agent/cli.ts` (Node, `npx tsx`; the agent signs with its own key and
pays its own fee):

```sh
npx tsx tools/agent/cli.ts key                       # writes ~/.config/predicant/agent.json, prints the public key
npx tsx tools/agent/cli.ts status --swig <agent wallet> --mint <test USDC mint>
npx tsx tools/agent/cli.ts trade  --swig <agent wallet> --market <address> --side yes --budget 5 [--dry-run] [--json]
npx tsx tools/agent/cli.ts wrap   --swig <agent wallet> --tx <base64 | ->
```

`trade` quotes locally with the program's clearing code (or asks `--gateway`), builds `place_order`
with owner = the Swig funds address, wraps it with `getSignInstructions` under the agent's role and
sends it. It checks the budget and the window first and turns Swig's refusals into one sentence.

**An MCP-driven agent** (Claude, or any MCP client) calls `build_order` with `owner` = the funds
address (shown on the page, or `status`), then pipes the returned `transaction` into
`cli.ts wrap --tx -`. `wrap` keeps only the `place_order` instructions (it drops the compute budget
and token-account creation the gateway adds, which the mandate does not allow), refuses orders for
any other owner, wraps, signs and sends. The gateway does not build Swig-wrapped transactions
itself: Swig's instruction layout is only published in its TypeScript SDK, so wrapping stays on
the client rather than re-implementing it in Rust.

**Tests.** `src/lib/mandate.test.ts` and `tools/agent/agent.test.ts` need no network.
`tools/agent/mandate.litesvm.test.ts` runs the compiled Predicant program and the Swig program in
LiteSVM: it creates a wallet with a P-256 owner, adds a 5 USDC mandate, and checks that the agent's
over-budget order, a plain token transfer, an order after expiry and a revoked agent are refused
by Swig, that orders within budget and after an extension go through, that the owner can move
USDC back, and that a WebAuthn-form approval from the page's passkey signer verifies on-chain.
It is skipped unless both programs are present:

```sh
anchor build                                   # target/deploy/predicant.so
solana program dump -u devnet swigypWHEksbC64pWKwah1WTeh9JXwx8H1rJHLdbQMB web/tools/agent/fixtures/swig.so
```

## The devnet agent swarm

`tools/agent/swarm/` is thirty-four procedural test agents that trade devnet markets through the
gateway's MCP tools and Swig mandates, using the agent tool's code for the agent's side
([docs/ARCHITECTURE.md](../docs/ARCHITECTURE.md#devnet-test-apparatus-the-agent-swarm)). It runs
on the devnet server only: `npm run build:swarm` bundles it to `dist-swarm/swarm.cjs`, and the
container starts it when `SWARM_SEED` is set.

- `personas.ts` who the agents are (edit this to change their mix, pace and habits)
- `pacing.ts` the global clock and sessions; `strategy.ts` each persona's buy and exit rules
- `quiet.ts` how recently each market traded (from MCP `recent_trades`), for the scouts and the quiet-market backstop
- `fairvalue.ts` shared fair values (Pyth lognormal, NWS forecast, ESPN odds), cached
- `keys.ts` key derivation from `SWARM_SEED`; `wallets.ts` wallets, mandates, funding, owner housekeeping
- `orders.ts` an order through MCP `build_order` and the mandate; `swarm.ts` the loop; `cli.ts` the commands

`swarm.test.ts` (no network) checks pacing over a long simulated run, persona decisions, the fair
value models on saved NWS and ESPN responses (`fixtures/`), key derivation, the devnet refusal and
mandate renewal and the funding policy. `swarm.quiet.test.ts` runs the whole swarm for a simulated
day against a fake gateway (no market goes past the quiet limit, refused markets are never traded),
and checks the scouts' choice, the treasury gate on new agents and surplus SOL going back.
`swarm.litesvm.test.ts` runs one agent against both programs: setup, an order through the mandate,
a refused sell, the owner merging pairs, renewal and extension, what each step costs in SOL,
handing surplus SOL back, and one turn of the loop.

## Code map

- `src/lib/eventspec.ts` borsh encoding of `EventSpec` and the event id (sha256), and of witness statements and their digest
- `src/lib/webproof.ts` web-proof rules in words and as code (same text as the SDK's `render.rs` and `view.rs`),
  signature recovery, the create page's templates (ESPN, ESPN cricket, MLB, NOAA, US Treasury, METAR airport
  weather, ECB euro reference rates) and rule validation
- `src/lib/pickers.ts`, `src/components/GamePicker.tsx`, `src/components/StationPicker.tsx` the create page's
  finders: games from ESPN's scoreboard (North American leagues and world football, grouped by region),
  cricket matches from ESPN's day-by-day score panel (well-known competitions pinned first, youth and minor
  fixtures behind "Show all") and MLB's schedule, weather stations (`src/lib/stations.ts`, checked
  against the Weather Service) with their latest reading and forecast, and the Treasury's latest debt figure;
  `src/components/AirportPicker.tsx` and `src/lib/airports.ts` world airports (checked against the Aviation Weather
  Center's METAR API) with their latest report, which comes through the gateway's `/v1/lookup/metar` because
  aviationweather.gov sends no CORS header (no gateway: no preview, the market works the same); `src/lib/fx.ts` the
  ECB's currencies, its business days (TARGET: weekdays except 1 Jan, Good Friday, Easter Monday, 1 May, 25 and 26
  Dec), 16:00 Frankfurt time as the close, and its latest rate for level chips.
  The browser asks those sites directly; the finders only fill in the template's fields. Tests answer from
  trimmed real responses in `src/lib/fixtures-api` (`e2e/apis.ts` serves them to every e2e test)
- `src/lib/pda.ts` every address, same seeds as `crates/predicant-sdk/src/pda.rs`
- `src/lib/lmsr.ts`, `src/lib/clearing.ts` LMSR, the Shapley batch split, clearing, quotes,
  shares for a budget (floats and BigInt; for display and limits, the program enforces the real numbers)
- `src/lib/render.ts` the rule in plain words, generated from the rule, never typed by a creator
- `src/lib/time.ts`, `src/lib/timezone.tsx` every time on screen: UTC by default ("21:00 UTC"), or the zone picked
  under "Times" in the header ("4:00 PM EST", "GMT+5:30" where a zone has no short name), kept in the
  `predicant_tz` cookie (an IANA name, checked on read; anything else means UTC). Hovering a time shown in
  another zone gives it in UTC, and relative times ("in 3 h") give the absolute time. Text stored on-chain or
  written by the gateway (rule text, titles) stays in UTC
- `src/lib/send.ts` sign, send and time transactions (processed, confirmed, finalized); `src/lib/relay.ts` the gateway's send relay
- `src/lib/cardclick.ts` market cards that open on a plain click anywhere but keep their text selectable (a drag, a double click or an existing selection doesn't open the market)
- `src/lib/marketlist.ts` the Markets page's sort and sections; `src/lib/faucet.ts` the faucet's pUSDC + one-time SOL wording
- `src/lib/mandate.ts` agent mandates on Swig: permissions, owner actions, reading budgets, wrapping orders
- `src/lib/passkey.ts` WebAuthn passkeys as the owner (make, find, sign)
- `src/lib/orderplan.ts` which batch a new order joins and what it clears against
- `src/lib/warnings.ts` plain-language warnings about a market's design, and the listing policy (docs/MARKET-POLICY.md)
- `tools/agent/` the agent's command-line tool and the mandate tests; `tools/agent/swarm/` the devnet test agents
- `src/components/` layout, order ticket, finality timer, settlement, evidence and rules-as-code panels, `useDialog()`
- `src/pages/` Markets, Market, Create, Witnesses and Sources, Portfolio, Agents and API, Market policy, Pilot stats (needs a gateway)
- `src/idl/` the program IDL and its TypeScript type (copied from `target/` after `anchor build`)

## Test vectors

`src/lib/rust-vectors.json` comes from `tools/rust-vectors`, a small Rust program that calls the
program's own `EventSpec::event_id`, `lmsr`, `clearing` (including `clearing::fee`), witness
statement digests and signature recovery, the tag normalizer and the `MarketTags` layout, and the
SDK's `render::title`, `render::rule_text`,
`view::rule_symbolic` and `view::rule_json`, so the TypeScript ports are checked against the code
that runs on-chain and the text the CLI prints. Its `wire` section holds what crosses between
the SDK and the app: every PDA, each instruction's data and accounts as the SDK builds them
(`wire.test.ts` encodes the same arguments through the app's Anchor coder and checks the IDL's
signer and writable flags; `protocol.test.ts` sends every EventSpec through `createMarketArgs`),
every program event as logged, which log lines count as Predicant's events, and the shared text
(`fmt_dollars`, `fmt_scaled`, schedules, stake caps, times, durations):

```sh
cd web/tools/rust-vectors && cargo run --release -q > ../../src/lib/rust-vectors.json
cargo test --release   # fails while the committed file is out of date (CI: contracts.yml)
```

`contract.test.ts` compiles the gateway's JSON snapshots (`crates/predicant-gateway/snapshots`,
recorded by its contract tests) against the types in `types.ts`, so a renamed or retyped field
fails on one side or the other.

`src/lib/warning-vectors.json` is written by the SDK's warning tests and checked on both sides
(the Rust test fails when the file is out of date; `warnings.test.ts` checks the port against it):

```sh
PREDICANT_WRITE_VECTORS=1 cargo test -p predicant-sdk --lib warnings
```

After changing the program, run `anchor build` and copy `target/idl/predicant.json` (and `predicant_badges.json`, for the Rewards page) and
`target/types/predicant.ts` into `src/idl/`.

## Design

Tokens were dealt by the `design-taste-frontend` skill (kind software, trade fintech): palette
warm-black-gold, Familjen Grotesk with IBM Plex Mono, sharp radius, tonal buttons. The fonts are
bundled (fontsource), so the build makes no third-party requests besides RPC and the gateway.
