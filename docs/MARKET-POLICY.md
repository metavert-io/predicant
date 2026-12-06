# Market policy of the reference app

Predicant is an open protocol. Anyone can create a market and anyone can trade one: the program
has no admin, no list of approved markets and no way to remove a market. Nothing on this page
changes that.

This page is about something smaller: what the reference web app in `web/` shows people first,
and what it tells them before they trade. A frontend's policy limits what that frontend promotes.
It does not stop anyone creating or trading a market through another app, the CLI, the gateway's
unsigned transactions or the program directly, and other interfaces may list anything they like.

## Warnings

Every market gets a list of warnings worked out from its decoded state, its rule and, for web
markets, its witnesses' public registry records. The same code produces them everywhere:

- the SDK: `predicant_sdk::warnings` (Rust), and in every market view (`view::market_view`)
- the gateway: `warnings` in each market of `GET /v1/markets` and `GET /v1/markets/{address}`, and
  in the reply of `POST /v1/tx/create-market` (the MCP tools return the same)
- the CLI: `predicant show` and `predicant markets` (and `--json`), and printed before `predicant create`
  sends anything (it never asks a question; the warnings are for you to read)
- the web app: `web/src/lib/warnings.ts`, a port checked against the Rust code on shared test vectors

Each warning has a stable code, a level and a sentence in plain words. The levels:

- **Serious**: someone could decide, void or stall the outcome, or the market can't work as a forecast.
- **Caution**: a real weakness to weigh before trading.
- **Good to know** (`info`): normal for this kind of market, but worth knowing.

| Code | Level | What it detects |
|---|---|---|
| `retired_question` | serious | A retired market decided by votes. Nothing decides it: it settles INVALID after close. |
| `controllable_outcome` | serious | A wallet-balance or token-supply market. Whoever controls the account or the token can set the number just before the reading. (These kinds are retired for new markets; old ones still trade.) |
| `single_witness` | serious | A web market with one witness: it decides alone. |
| `no_fault_tolerance` | serious | A web market where every listed witness has to sign (f = 0, which is every panel of 2 or 3). Any one witness can stall it or void it. |
| `one_controller_decides` | serious | Enough witnesses to settle the market (n − f or more) share one operator key or one endpoint server. Sharing is followed through: if A and B share an operator and B and C a server, all three count as one. |
| `creator_runs_witness` | serious or caution | The market's creator operates some of its witnesses. Serious when they are enough to settle it; a caution otherwise, because a creator who trades has a reason to sign a convenient result. |
| `witness_slashed` | serious | A listed witness was caught signing contradictory readings. Its readings no longer count, leaving fewer witnesses to settle the market. |
| `one_controller_can_void` | caution | One operator or server runs more than f of the witnesses: enough to void the market (f + 1 opposite readings) or stall it by staying silent, not enough to choose the outcome. |
| `witness_unregistered` | caution | A listed witness is no longer in the registry. |
| `small_witness_stake` | caution | The stake of the cheapest set of witnesses that could settle the market is worth less than the market holds (vault balance or the creator's subsidy, whichever is larger). Uses the SOL/USD price from Pyth and assumes the collateral is a dollar stablecoin; skipped without a price. Stake is only lost for signing contradictory readings, so even a large stake is a deterrent, not insurance. The program separately caps every web market at 20× that same stake when it opens (`stake_cap`), so this caution shows long before the cap is reached. |
| `text_check` | caution | Decided by looking for words on a page rather than a value in a data feed. Wording and layout change more often than APIs. |
| `short_match_text` | caution | The text it looks for is under four characters and could appear by accident. |
| `before_deadline` | caution | YES if the page shows the result at any moment before close. A page that is edited, briefly wrong or changed back can still settle it YES, and a YES claim can't be challenged. |
| `no_observe_after` | caution (text) / info (JSON) | A final-result market that counts readings from the moment it opened. A text check then relies on its marker phrase only ever appearing on a final page; a JSON check on the page's own "final" flag. |
| `short_challenge_window` | caution | Less than about 10 minutes (3,000 slots at 200 ms) to contradict posted evidence. |
| `short_grace` | info | Less than an hour after close for readable evidence: a short outage of the source makes it INVALID. |
| `volume_check_no_tolerance` | caution | A price market whose volume-check panel has no fault tolerance (f = 0: one witness, or all n must sign), so the check that its token trades at least $50M a day rests on every listed witness. |
| `unknown_feed` | caution | A Pyth feed this app doesn't recognise. |
| `wide_confidence` | caution | Accepts a Pyth reading whose confidence interval is wider than 1% of the price. |
| `late_reading_allowed` | caution | The deciding Pyth price may be one published more than 5 minutes after close. |
| `price_single_moment` | info | Every price market: one reading at one moment. Heavy trading in the underlying asset around close can move it. |
| `high_fee` | info | A trading fee rate of 5% (500 bps) or more. |
| `collateral_not_stablecoin` | caution | Collateral that isn't a dollar stablecoin this app knows (USDC, USDT, Circle's devnet USDC, Predicant's devnet test dollar, pUSDC): payouts can gain or lose value on their own. |
| `collateral_freezable` | info | The collateral's mint has a freeze authority: its issuer could freeze the market's accounts, and payouts would stop until it unfroze them. Normal for real USDC and USDT. Skipped when the mint wasn't read. (The program accepts only classic SPL Token collateral, so Token-2022 extensions such as permanent delegates or transfer fees can't apply.) |
| `thin_liquidity` | info | Liquidity (LMSR b) under 10 units of collateral: small orders move the price a lot. |

## What the app lists

- **By default** the market list shows every market without a serious warning. Markets with a
  caution or info warning are listed normally; their warnings are on their page.
- **Behind "Show all"** (one click on the market list, remembered on that device) are the markets
  with a serious warning. Their cards carry a red "Serious warning" badge.
- **Never featured**: the market at the top of the home page is chosen only from the default list.
- **Every market page** shows its warnings in a "Before you trade" panel next to "Who this market
  trusts", whatever list it came from. A link to a hidden market still works.
- **Tags** filter the same list: a tag never brings back a market hidden by the rule above. Tags are
  the creator's own labels, set once with the market; the app shows them as they are and doesn't
  check them against the rule, rank by them or warn about them.

**On devnet** the reference app lists every market, warnings shown on each card. The demo
witnesses there are all run by one operator, so every web market carries the serious
`one_controller_decides` warning; hiding them would hide the demo. The rule above applies on
mainnet.

## What the app won't promote

These kinds of market stay out of the default list, as far as the chain lets the app tell:

- **Outcomes a participant can control.** A token supply, which its issuer can move around the
  reading. A web page that the creator or a trader runs can't be detected
  from the chain: judge the source yourself.
- **Panels with no room for a faulty witness** (f = 0), a single witness, or a panel where one
  operator or one server runs enough witnesses to settle.
- **Markets whose creator runs enough witnesses to settle them.**
- **Markets that can only settle INVALID** (retired kinds).

These are listed with a caution rather than hidden, because they are weaker but not decided by one
party:

- **Sources that can change**: words on a page, or "YES if the page ever shows it before close".
- **Short windows** to contradict evidence, and witness stakes small next to the market. (The
  program never lets a web market hold more than 20 times its cheapest quorum's stake; the app
  shows that cap on the market and warns long before it.)
- **Loose price rules**: wide confidence, late readings, feeds the app doesn't know.

## What warnings can't see

Warnings only use what is on chain and in the witness registry. They can't tell:

- whether the creator or a trader can influence the real-world event itself (a player betting on
  their own game, an author on their own release date);
- whether a source's owner can edit a page after the fact, or how widely a price feed's underlying
  asset trades;
- whether trading stops early enough. A market that trades until its reading lets people who
  already know the answer trade against the creator's liquidity. Creators can stop trading earlier
  than close (`trading_end_ts`); the market page then shows both times, and the app treats the
  market as closed from the earlier one.
- whether different operator keys belong to the same person. Shared keys and shared servers are
  detected; separate keys on separate servers run by one person are not.

The app says so on its policy page. Read the market's rule (in words and as code) before trading.

## Changing the policy

The levels and thresholds live in `crates/predicant-sdk/src/warnings.rs` and its TypeScript port
`web/src/lib/warnings.ts`. After changing them, rewrite the shared test vectors and run both test
suites:

```sh
PREDICANT_WRITE_VECTORS=1 cargo test -p predicant-sdk --lib warnings
cargo test -p predicant-sdk --lib warnings
cd web && npx vitest run src/lib/warnings.test.ts
```
