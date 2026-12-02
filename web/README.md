# Predicant web app

A static React app for Predicant: browse markets, trade in fair batches, create markets, settle
them and redeem, from any Solana wallet. It reads through an optional gateway and falls back to
reading Solana directly, so it keeps working when no gateway is running.

Stack: React 19, Vite 7, Tailwind 4, TypeScript 5.9, `@solana/web3.js` 1.x, wallet-adapter
(Wallet Standard: Phantom, Solflare, Backpack), `@anchor-lang/core` with the program IDL.

## Run

```sh
cd web
npm install

npm run dev:mock        # demo fixtures, no network: http://127.0.0.1:4880
npm run dev             # devnet; uses VITE_GATEWAY_URL if set, Solana RPC otherwise

npm run typecheck
npm run test            # vitest: borsh/event ids, PDAs, LMSR, clearing and quotes vs Rust; chain decoding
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
| `VITE_MOCK` | off | `1` shows fixtures and a simulated keeper; nothing touches the network. |

## The three data modes

Every page reads through one interface, `DataSource` (`src/lib/source.ts`), whose shapes are the
gateway's JSON types from `docs/API.md` (`src/lib/types.ts`):

- **Gateway** (`src/lib/gateway.ts`): REST reads, `/v1/stream` WebSocket for live updates,
  `/v1/tx/*` for unsigned transactions (every transaction in `transactions` is signed by the
  wallet, then sent in order, each confirmed before the next), `/v1/faucet` for test USDC.
- **Direct to Solana** (`src/lib/chain.ts`): `getProgramAccounts` with the Anchor discriminator
  filter, decoded with the IDL; batches by a `memcmp` on their market; positions from Token-2022
  accounts; price history from `BatchCleared` events in recent transaction logs (falling back to
  batch accounts); live Pyth SOL/USD from the `PriceUpdateV2` account; `onProgramAccountChange`
  for live updates. Every transaction is built in the browser with the Anchor program client.
- **Mock** (`src/lib/mock.ts`): fixtures in the same shapes plus a small simulation (slots tick,
  bots place orders, a keeper clears batches with the real clearing code). Clearly labelled.

`src/lib/data.tsx` picks the source. In "Automatic" it uses the gateway while `/v1/health`
answers (checked every 4 s) and Solana otherwise; any gateway call that cannot reach it flips
to Solana at once and retries there, and the header says "Reading directly from Solana". The
same happens for writes: if the gateway cannot build a transaction, the browser builds it. The
source switch in the header also offers "Gateway only" and "Solana only".

Sealed votes on question markets are always built in the browser (the gateway has no endpoint
for them). The vote's random salt is kept in `localStorage` and downloaded as a file so it can
be revealed from another device.

## Code map

- `src/lib/eventspec.ts` borsh encoding of `EventSpec` and the event id (sha256), vote commitments
- `src/lib/pda.ts` every address, same seeds as `crates/predicant-sdk/src/pda.rs`
- `src/lib/lmsr.ts`, `src/lib/clearing.ts` LMSR, the Shapley batch split, clearing, quotes,
  shares for a budget (floats and BigInt; for display and limits, the program enforces the real numbers)
- `src/lib/render.ts` the rule in plain words, generated from the rule, never typed by a creator
- `src/lib/send.ts` sign, send and time transactions (processed, confirmed, finalized)
- `src/components/` layout, order ticket, finality timer, settlement and question flows, `useDialog()`
- `src/pages/` Markets, Market, Create, Portfolio, Agents and API
- `src/idl/` the program IDL and its TypeScript type (copied from `target/` after `anchor build`)

## Test vectors

`src/lib/rust-vectors.json` comes from `tools/rust-vectors`, a small Rust program that calls the
program's own `EventSpec::event_id`, `lmsr` and `clearing`, so the TypeScript ports are checked
against the code that runs on-chain:

```sh
cd web/tools/rust-vectors && cargo run --release -q > ../../src/lib/rust-vectors.json
```

After changing the program, run `anchor build` and copy `target/idl/predicant.json` and
`target/types/predicant.ts` into `src/idl/`.

## Design

Tokens were dealt by the `design-taste-frontend` skill (kind software, trade fintech): palette
warm-black-gold, Familjen Grotesk with IBM Plex Mono, sharp radius, tonal buttons. The fonts are
bundled (fontsource), so the build makes no third-party requests besides RPC and the gateway.
