# Predicant

**Prediction markets settled by code, for people and agents who'd rather verify than trust.**

<p align="center">
  <a href="https://predicant.metavert.io"><img alt="Live demo: predicant.metavert.io" src="https://img.shields.io/badge/%E2%96%B6%20Live%20demo-predicant.metavert.io-c9a45a?style=for-the-badge&labelColor=181512"></a>
</p>

> [!TIP]
> ### ▶ Try the live demo: [predicant.metavert.io](https://predicant.metavert.io)
> It runs on Solana **devnet**, so nothing costs real money. Bring any Solana wallet set to devnet
> (Phantom: *Settings → Developer Settings → Testnet Mode*; the site walks you through it), take free
> test SOL and pUSDC from the [faucet](https://predicant.metavert.io/#/faucet), and follow
> **Start here**. A new five-minute SOL/USD market opens every five minutes, so you can trade one
> and watch the program settle it in a single visit. You can browse everything without a wallet.

Predicant is a whole prediction-market ecosystem on Solana, built from scratch during the
Solana Foundation *Perps and Prediction Markets* hackathon. It rests on three principles:
**anyone can open a market, no key can settle one, and the program checks the evidence
itself.** Everything around those principles is built and running on devnet: creating
markets, trading, settlement, tools for agents, a portfolio, badges, a developer portal,
and the tests that check all of it against the live chain.

https://github.com/user-attachments/assets/04a55ad5-c7c9-472a-8035-9dcd807941ba

**[Live demo](https://predicant.metavert.io)** · **[Watch on YouTube](https://youtu.be/zFYBJDPXHG4)** ·
**[Technical walkthrough](https://youtu.be/bqRCBxoaEgQ)** ·
**[Guide for reviewers](docs/REVIEWERS.md)** · **[White paper](docs/WHITEPAPER.md)**

> **Status:** built for the Solana Foundation *Perps and Prediction Markets*
> hackathon (December 2026). Unaudited research prototype. Devnet only. On
> devnet the demo witnesses are run by one operator on one server; a real
> deployment needs independent witness operators.

## What we built

Not one feature: every part a prediction market needs, each one live on devnet and open
in this repository.

| Part | What it does | Live | Code |
|---|---|---|---|
| **Create a market** | Pick a template, see the generated rule and its warnings, fund it. No permission needed. | [Create](https://predicant.metavert.io/#/create) | [`programs/predicant`](programs/predicant), [`web`](web) |
| **Trade** | Orders collect for about two seconds and clear together at one price, on-chain. | [Markets](https://predicant.metavert.io) · [Live](https://predicant.metavert.io/#/live) | [`programs/predicant`](programs/predicant) |
| **Settle** | The rule is code, fixed at creation. Evidence is signed and the program checks every signature. No key can override it. | [Witnesses](https://predicant.metavert.io/#/witnesses) · [Sources](https://predicant.metavert.io/#/sources) | [`programs/predicant`](programs/predicant), [`crates/predicant-witness`](crates/predicant-witness) |
| **Agents** | An open MCP server and REST API with no key, `verify_market`, unsigned transactions, and budgets the chain enforces. | [Agents](https://predicant.metavert.io/#/agents) | [`crates/predicant-gateway`](crates/predicant-gateway), [`skills`](skills), [`examples/agent`](examples/agent) |
| **Portfolio** | Gains and losses over time, win rate, fees paid, anything ready to redeem. | [Portfolio](https://predicant.metavert.io/#/portfolio) | [`web`](web) |
| **Badges** | Fourteen non-transferable badges, minted by a second program from what you did on-chain. | [Rewards](https://predicant.metavert.io/#/rewards) | [`programs/predicant-badges`](programs/predicant-badges) |
| **Developer portal** | Eight ways to take part, and what you can build on the program. | [Get involved](https://predicant.metavert.io/#/get-involved) · [Build](https://predicant.metavert.io/#/build) | [Building on Predicant](docs/BUILDING-ON-PREDICANT.md) |
| **CLI and SDK** | Every action from the command line with `--json`, and a Rust SDK. | | [`crates/predicant-cli`](crates/predicant-cli), [`crates/predicant-sdk`](crates/predicant-sdk) |
| **Services anyone can run** | Keeper, market maker, witness and gateway. Nobody has to run ours. | [Health](https://predicant.metavert.io/#/health) | [`crates`](crates) |
| **Test harness** | Tests from the math to the live site, and a swarm of thirty-four test agents trading on devnet. | [Health](https://predicant.metavert.io/#/health) | [Testing](#testing) |
| **White paper** | The design, its trust assumptions and its limits. | [White paper](https://predicant.metavert.io/#/whitepaper) | [`docs/WHITEPAPER.md`](docs/WHITEPAPER.md) |

### Technical walkthrough (5 minutes)

How it works, from the product down to the program: the architecture, the rule as code, liquidity, batch
trading, settlement by signed evidence, fault tolerance, price markets, agents, data and badges, testing, and
why it needs Solana. Also [on YouTube](https://youtu.be/bqRCBxoaEgQ).

https://github.com/user-attachments/assets/66335f58-687f-41ea-8611-01fded3c0886

## What it settles

Football, cricket and North American leagues. Airport weather around the world. Public
debt. Exchange rates. Token prices. More generally, anything a public web page can show:
a market's rule names its sources (a URL and a check on the page's JSON or text) and how
many of them must agree.

Fallbacks are part of the rule. A market can list up to three sources, so a second can
stand in while the first is down, and its witnesses tolerate a stated number of faults
(n ≥ 3f + 1). A quorum of witnesses reads each source and signs what it saw, and the
program verifies every signature, threshold and deadline on-chain before anything
settles. Token prices come from Pyth readings the program verifies the same way. Nobody
votes and nobody posts the result. When the evidence fails or contradicts itself, the
market settles INVALID and everyone is paid what their position was worth
([details](#price-markets), [white paper](docs/WHITEPAPER.md)).

## Quality of execution

- **Tested at every level:** property tests, fuzzing and mutation testing of the math; the
  compiled program in LiteSVM; the real keeper, market-maker and seeder binaries; browser
  tests with screenshot comparison; real wallet extensions; a full local stack
  ([Testing](#testing)).
- **Tested live:** after every deploy and every night, a real wallet goes through connect,
  faucet, create, trade, sell, redeem, badge and agent budget on the deployed site.
- **Watched live:** the [Health page](https://predicant.metavert.io/#/health) checks every
  market's vault against what it owes, and a daily workflow fails if devnet isn't running
  exactly this code.
- **No admin key:** no pause, no fee switch, no protocol wallet.

## How it was built

Predicant was built with agentic engineering: AI coding agents wrote, tested and reviewed
the code under human direction. That is what made it possible to go past one part of the
problem (a settlement mechanism, say) and build the ecosystem around it in the time a
hackathon allows: two on-chain programs, the services, the app, the agent tools and the
tests.

## Why it exists

Predicant is a decentralized prediction-market protocol on Solana, built as a public
good, for people who don't want to trust a central authority with the outcome, and for the
AI agents they'd like to trade for them. The controls that make today's markets hard for a
person to trust (a vote or a company that decides what happened, rules "clarified" after
people have bet, admin keys) are the same ones that make them unsafe to hand to an agent.
An agent can't lobby a committee, and a rule written in prose is something it has to
interpret, which is also where it can be steered. Both need a rule they can check, an
outcome nobody can overrule, and limits that hold.

Nobody gates Predicant. Anyone can create a market, trade from any wallet, run the keeper
that clears and settles, run a witness or run a gateway, without an account, an API key or
anyone's permission. No key can override a result or pause a market, there is no protocol
wallet or fee switch, and the app keeps working against Solana directly if our server is
down.

We built it to see how much settlement could move into code without handing outcomes to an
oracle network. For prices, Predicant uses Pyth and verifies every reading on-chain. For
everything else, it uses its own small witness protocol: each market names its sources and
its panel, anyone can run a witness, and the program checks every signature, threshold and
deadline itself. The trust that remains, in the sources and the panel, is written into the
market.

The protocol fixes four problems prediction markets keep having:

| Problem | What happens elsewhere | What Predicant does |
|---|---|---|
| **Who decides the outcome** | Token-weighted oracle votes and admin keys decide disputed markets, and the voters often hold positions. | Every market has a typed rule, fixed at creation and hashed into its event id. Price markets on Solana tokens (SOL, BTC and any token trading at least $50M a day: above or below a level, a move from the opening price, or a range) settle from Pyth readings verified on-chain. Real-world markets settle from an **agreement of public sources** listed in the rule (up to three, each with its own check; the creator says how many must agree, and any source showing the opposite voids the market), read and signed by staked **witnesses**: n witnesses tolerate f faulty ones (n ≥ 3f + 1), a claim needs n − f signatures, and f + 1 dissenting witnesses settle the market INVALID (around the claim for a final result; for a before-deadline NO, the condition seen holding before close). Nobody votes or judges; the trust assumption is printed on every market. **The program has no admin key.** |
| **Ambiguous wording** | Rules get "clarified" after people have traded. | The English description is generated from the rule, so it can't promise anything the rule doesn't do. If no reading arrives in time, the market settles INVALID and each token pays what the market said it was worth when trading ended. |
| **Hard to delegate to agents** | Agents get prose rules to interpret, keys to an API that can be revoked, and text they read can steer them. | Every market can be read, verified and traded as code: `verify_market` recomputes a market's identity from its on-chain rule and returns the rule and its trust assumption, with creator-written text marked untrusted. An open MCP server and REST API need no key, tools return unsigned transactions the agent signs itself, and agent budgets limit an agent's key on-chain. |
| **Unfair trading** | Speed races, sandwiching, off-chain matching that later fails on-chain. | **Fair batches.** Orders collect for a few seconds and clear together at one price: YES at p, NO at 1 − p. The program itself decides which orders can't fill, independent of arrival order. A batch still open when the result was fetched is refunded, and orders stop 15 s and one batch before trading ends (at close, or when a final result can first count). |

Liquidity comes from an LMSR market maker funded by each market's creator.
The most the creator can lose is fixed before the market opens: b·ln(1/min(p, 1−p)).

Markets pay out in a token their creator chooses (any classic SPL token). The reference
app uses USDC (on devnet, a test dollar called pUSDC, from the app's faucet) and warns when a market is settled in anything
that isn't a known dollar stablecoin.

## What you can do today

All of this runs on Solana devnet at https://predicant.metavert.io, with test money:

- **Watch a market settle in about ten minutes.** A SOL/USD market opens every five minutes
  and closes five minutes later; about six minutes after that the program settles it from
  verified Pyth readings. The home page shows the one open now, and the **Start here**
  checklist in the header walks a first-time visitor from no wallet to a settled position.
- **Trade markets on** European football, international cricket and US leagues (from
  public ESPN results), airport weather around the world (METAR), euro exchange rates (ECB
  reference rates), and SOL and BTC prices (Pyth). Each market page shows the rule in plain
  English and as code, its sources and witnesses, its trust assumption and the evidence.
- **Create a market** from a template (a game result, an airport temperature, an exchange
  rate, a token price) and see the generated rule and its warnings before you sign.
- **Follow your predictions** in the Portfolio: gains and losses over time, win rate, best
  and worst markets, fees paid and anything ready to redeem.
- **Earn badges** for trying more of the platform: fourteen non-transferable badges, minted
  from what you did on-chain.
- **Hand it to an agent.** Connect any MCP client to `https://predicant.metavert.io/mcp` (no
  key), verify a market with `verify_market`, trade with the [agent skills](skills) or the
  [reference agent](examples/agent), and give the agent a budget it can't exceed on the
  Agents page. Agents find all of this from `/llms.txt`, `/skill.md` and
  `/.well-known/mcp.json`.
- **Do everything from the CLI**, with `--json`, or run your own keeper, witness or gateway.

## Price markets

Three questions about a token's price at a set time, settled by the first verified
Pyth reading after close:

| Kind | Example | YES if |
|---|---|---|
| Level | BTC ≥ $60,000 on Monday | the price is above (or below) the level |
| Move | SOL up 5% by Monday | the price is at least X% above (or below) the market's opening price |
| Range | SOL between $70 and $75 on Saturday | low ≤ price < high |

Thin assets are cheap to push around at the moment of settlement, so a token qualifies
only if it trades at least **$50M a day**. A Solana program can't see trading volume, so
before a price market opens, n − f of its listed witnesses (n ≥ 3f + 1) show it from a
source the program fixes (CoinGecko's price endpoint for the token's Solana mint), and
the same witnesses' price for the token must be within 2% of a fresh verified Pyth
reading, which is recorded on-chain as the opening price. The minimum is a constant in
the program; nobody can lower it for one market. Each feed is paired with its token in a
table in the program, and at close the market settles on the median of three Pyth
readings (close, +30 s, +60 s), so one print can't decide it.

## How it compares

Checked against public documentation and reporting as of December 2026.

| | Who decides the outcome | Who can create markets | How orders fill | Open API for bots and agents |
|---|---|---|---|---|
| **Predicant** | Code: Pyth readings verified on-chain, or public web data signed by the market's listed witnesses under a declared fault tolerance; disagreement settles INVALID. No votes, no admin key. | Anyone | Fair batches on-chain: one price per side per batch | REST, WebSocket and MCP with no key, `verify_market`, unsigned transactions; also works with no server at all |
| Polymarket | UMA token-holder votes on disputes ([Oxford Business Law Blog, Nov 2026](https://blogs.law.ox.ac.uk/oblb/blog-post/2026/11/illusion-justice-dispute-resolution-polymarket)) | Its markets team | Off-chain order book, on-chain settlement | Yes, rate-limited |
| Jupiter Predict | Defers to Polymarket or Kalshi ([docs](https://docs.jup.ag/user-docs/trade/predict/faq)) | No creation flow | Routed to those venues | REST (beta) |
| World | Chainlink data, posted on-chain through World's protocol authority; sports and other event markets get a provisional result and a per-market dispute window ([docs](https://docs.world.xyz/concepts/market-resolution)) | World ([docs](https://docs.world.xyz/concepts/onchain-reference)) | Liquidity providers quote through World's order API ([docs](https://docs.world.xyz/concepts/flow-of-funds)) | REST, WebSocket, TypeScript SDK and a docs MCP server; API keys on request ([docs](https://docs.world.xyz/ai/introduction)) |
| PREDICT pm-AMM | The market creator's key ([repo](https://github.com/sparkfun-labs/pm-amm)) | Anyone | One AMM swap at a time | SDK |

World and Predicant both settle from data, with no vote or panel. Predicant differs in where
the checking happens (the program verifies the Pyth proof or every witness signature
itself, and enforces the challenge window), in who can create markets and trade (anyone,
with no key), and in which data a market can use (any public source its creator names,
with up to three sources required to agree).

## What's in the repository

| Path | What it is |
|---|---|
| [`programs/predicant`](programs/predicant) | The Anchor program: markets, LMSR, fair batches, settlement, the witness registry and web evidence. |
| [`programs/predicant-badges`](programs/predicant-badges) | Badges: a separate program that mints non-transferable Token-2022 badges for things people did on Predicant, from Predicant's accounts or a gateway's signed voucher. The worked example in [Building on Predicant](docs/BUILDING-ON-PREDICANT.md). |
| [`crates/predicant-sdk`](crates/predicant-sdk) | Rust SDK: addresses, instruction builders, decoding, quotes from the program's own clearing code, plain-language rules. Its tests run the compiled program in LiteSVM. |
| [`crates/predicant-cli`](crates/predicant-cli) | The `predicant` CLI. Every action has a `--json` option. It also runs a keeper (clears batches, posts evidence, pays witnesses, settles), a market-maker bot and a price-market seeder. |
| [`crates/predicant-witness`](crates/predicant-witness) | A witness service: fetches a public URL (https, public addresses only), applies the market's check and signs what it saw. Anyone can run one. |
| [`crates/predicant-gateway`](crates/predicant-gateway) | An optional gateway: indexer, REST, WebSocket, unsigned transactions, an MCP server for AI agents and x402 paid data. |
| [`web`](web) | React app. It reads through a gateway when one is up and directly from Solana when not. |
| [`docs`](docs) | [White paper](docs/WHITEPAPER.md) · [How it works](docs/ARCHITECTURE.md) · [Gateway API](docs/API.md) · [Building on Predicant](docs/BUILDING-ON-PREDICANT.md) · [Market policy](docs/MARKET-POLICY.md) · [Release gates](docs/RELEASE-GATES.md) |

## Try it

Build the program and run the tests:

```sh
export PATH="$HOME/.local/share/solana/install/active_release/bin:$PATH"
anchor build
cargo test --workspace
```

Install the CLI (macOS or Linux). The script checks the download's SHA-256 against the site's checksum and
the one published on GitHub (release `cli`), and refuses to install if either differs:

```sh
curl -fsSL https://predicant.metavert.io/install.sh | sh
predicant wallet new        # a wallet of your own (~/.config/predicant/id.json)
predicant faucet claim      # 100 pUSDC, once an hour; devnet SOL: https://faucet.solana.com
```

Or build it from source (`cargo build --release -p predicant-cli`). Use it against devnet:

```sh
predicant feeds                                   # live Pyth prices
predicant markets                                 # every market, read from chain
predicant show <market>                           # rule in words, price, and warnings about its design
predicant verify <market> [--preview]             # check from chain that the rule shown is what settles it
predicant create price --feed BTC/USD --move-up 5 --at +3d --liquidity 100 \
  --witness 0x… --witness 0x… --witness 0x… --witness 0x…   # volume check, opening price, open
predicant buy <market> yes --budget 10
predicant keeper              # clear batches, post readings, settle; earns fees
predicant seed-prices --dry-run   # price markets near the live SOL and BTC prices that a pass would create
predicant observe <market> --from-chain    # a reading the live Pyth account moved past, rebuilt from chain history
                                           # (--from-hermes takes it from Pyth's Hermes instead; needs PYTH_API_KEY)
```

A creator can give a market up to three tags, short lowercase words people find it by
(`nba`, `playoffs`). They go in with the market (`create … --tag nba --tag playoffs`) or later
(`predicant tag <market> nba playoffs`), once: tags can't change after they're set. List
markets by tag with `predicant markets --tag nba`. Tags are the creator's labels; nothing
checks them against the rule.

Run a gateway (MongoDB is optional):

```sh
cargo run --release -p predicant-gateway -- serve      # http://127.0.0.1:4881
curl -s 127.0.0.1:4881/v1/markets | jq
curl -s '127.0.0.1:4881/v1/markets?tag=nba' | jq                # one tag; GET /v1/tags lists them
predicant stats                                         # pilot metrics from the gateway (GET /v1/stats)
predicant trades --limit 20                             # recent trades, newest first (GET /v1/trades)
predicant badges                                        # your badges: progress, ready to mint, held (GET /v1/badges)
predicant badges claim first-prediction                 # mint one you've earned (checked before you sign)
```

Badges are non-transferable tokens for things done on Predicant (Called It, Regular,
Hat Trick and eleven more). They come from a separate program that only reads Predicant;
the web app shows them on its Rewards page, behind the gift box in the header. A gateway
vouches for history-based badges only with an attester key (`PREDICANT_BADGE_ATTESTER_KEYPAIR`,
a keypair file or its JSON) that the badge program's config names.

List your own demo, bot and operator keys in `PREDICANT_KNOWN_KEYS` (comma-separated) or
`PREDICANT_KNOWN_KEYS_FILE` so `/v1/stats` reports their activity as "ours", apart from
everyone else's. The container adds the live end-to-end tests' wallets
(`web/e2e-live/known-keys.txt`) to that list; `PREDICANT_E2E_KNOWN_KEYS=0` leaves them out.

Connect an AI agent over MCP, using an MCP client config like this:

```json
{ "mcpServers": { "predicant": { "type": "http", "url": "http://127.0.0.1:4881/mcp" } } }
```

The MCP tools include `find_markets`, `describe_market`, `verify_market`, `quote`, `build_order`,
`build_create_market`, `build_tag_market`, `build_settle`, `witnesses`, `web_sources`, `positions`,
`recent_trades`, `live_prices`, `pilot_stats`, `badges`, `build_claim_badge` and `verify_market`. Build tools return unsigned transactions, which the agent
signs with its own key. The live server is `https://predicant.metavert.io/mcp`, with no key.

Agents should call `verify_market` before trading (or run `predicant verify`, which needs no
gateway): it checks from chain data that a market's typed rule is the one it was created with,
and returns the rule, its trust assumption and the checks, so an agent decides from code
rather than prose. Every answer keeps titles, tags and descriptions apart under `untrusted`, as
text that decides nothing.

For agents that discover things on their own, the live site serves
[`/llms.txt`](https://predicant.metavert.io/llms.txt) (a docs index),
[`/skill.md`](https://predicant.metavert.io/skill.md) (what an agent can do and the safe workflow) and
[`/.well-known/mcp.json`](https://predicant.metavert.io/.well-known/mcp.json) (the MCP server and its
tools). [`skills/`](skills) has Agent Skills for Claude Code and other agents
(`npx skills add metavert-io/predicant`), and [`examples/agent`](examples/agent) is a short reference
agent that finds, verifies, quotes and trades, dry run by default.

To let an agent trade for you, give it a budget on the web app's Agents page: a Swig smart
wallet owned by your passkey lets the agent's key buy on Predicant only, up to the budget, until
a date ([how it works](docs/ARCHITECTURE.md#agent-mandates)).

The public devnet deployment also runs a swarm of thirty-four procedural test agents (no language
model) that trade through the same MCP tools and mandates, so the site has live activity and the
agent path is always exercised. It runs only on devnet, its addresses are counted as "ours" in
`/v1/stats`, and `SWARM_ENABLE=0` turns it off
([details](docs/ARCHITECTURE.md#devnet-test-apparatus-the-agent-swarm)).

## Testing

Every claim Predicant makes about itself is meant to be checked by a test or a live check,
at every level of the project:

| Level | What runs | When |
|---|---|---|
| Math | Property tests of pricing and clearing; fuzzing; mutation testing | Every PR; fuzz nightly; mutants weekly |
| Program | The compiled program in LiteSVM: lifecycles, web evidence, release gates (720 arrival orders, sandwich grids, worst-case compute), random-walk invariants | Every PR |
| Bots | The real keeper, market maker and seeder binaries against the program | Every PR |
| Contracts | Rust and TypeScript against the same vectors; gateway routes, OpenAPI and docs kept identical; snapshots | Every PR |
| App | Browser tests with screenshot comparison at desktop and phone sizes; coverage floors | Every PR |
| Wallets | Real Phantom, Solflare and Backpack extensions against the live site | Nightly |
| Full stack | Both programs, CLI, witness, keeper and gateway on a local validator | Nightly |
| Live | A real wallet through connect, faucet, create, trade, sell, redeem, badge and agent budget on the deployed site | After every deploy and nightly |

**Live checks.** The Health page shows the indexer, keeper, witnesses, deadlines and money
checks (every market's vault against what it owes), and stored logs back it up. A daily
workflow rebuilds both programs and fails if devnet isn't running exactly this code
([SECURITY.md](SECURITY.md) shows how to check it yourself).

`cargo test --workspace` (after `anchor build`) and `cd web && npm test` run the unit,
LiteSVM and web tests that every pull request must pass. The layers below sit on top.

**The program's math.** Property tests (proptest, in `crates/predicant-sim/tests`) check
that the LMSR's prices are probabilities summing to 1, that complete sets cost exactly
their count, that the creator's subsidy covers every outcome, and that every batch
clearing fills each order at its side's price within its limit, adds up, and never pays
out more than the curve charges. Pinned tests fail on any change to the order-matching
search the program runs on chain. A seeded LiteSVM test
(`crates/predicant-sdk/tests/invariants.rs`) drives random orders, clears, claims,
settlements and redemptions through the compiled program. After every step it checks
that the vault covers what it owes, token supplies match holdings, and nobody is paid
twice. Run them with `cargo test -p predicant-sim` and, after `anchor build`,
`cargo test -p predicant-sdk --test invariants` (`PROPTEST_CASES=5000`, or
`PREDICANT_INVARIANT_SEEDS=40 PREDICANT_INVARIANT_STEPS=300`, for longer runs). CI also
fuzzes the math nightly (`cd fuzz && cargo +nightly fuzz run clearing`, or `lmsr`) and
runs mutation testing weekly (`cargo mutants -f programs/predicant/src/lmsr.rs -f
programs/predicant/src/clearing.rs --test-package predicant --test-package predicant-sim`).

**Bots and coverage.** `crates/predicant-cli/tests/bots.rs` runs the real
`predicant keeper` and `predicant mm` binaries, as separate processes, against the
compiled program in LiteSVM behind a local JSON-RPC endpoint, moving the chain clock
between passes. The keeper tests cover clearing when due, delivering only in sponsored
markets, posting the three Pyth readings and settling, taking missed readings from a
(local) Hermes when it was late, its SOL caps, and backing off witnesses that time out.
With `PREDICANT_PYTH_PROGRAMS` naming a folder of Pyth's receiver and Wormhole programs
dumped from devnet (see `load_pyth` there), the Hermes test posts through them end to end. The market-maker tests cover its creator list, its spend limit
and its exposure cap. The seeder tests run `predicant seed-prices` against a local witness that signs
the volume and price checks: it opens markets near the price through all four steps, skips what
exists, stops at its daily limit and its SOL and collateral floors, and withdraws from a settled market. Run them with `anchor build && cargo test -p predicant-cli --test bots`.
The Coverage workflow checks line coverage per Rust crate (`cargo llvm-cov`) and for
`web/src` (vitest) against `coverage-floor.json`. `node scripts/coverage.mjs` fails if
anything drops below its floor, and `--raise` moves the floors up as tests are added.

**Shared vectors and the gateway's contract.** `web/src/lib/rust-vectors.json` holds
answers computed by the Rust code: LMSR, clearing, quotes, PDAs, instruction encodings,
events and formatting. `wire.test.ts` and `protocol.test.ts` check that the web app gives
the same answers. The gateway's `contract` tests check that the router, `openapi.rs` and
`docs/API.md` list the same routes. They also compare read endpoints with
`crates/predicant-gateway/snapshots/` (type-checked against the web types by
`contract.test.ts`) and replay a recorded run through the indexer. CI runs both in
`contracts.yml`. After changing the program, SDK or formatters, regenerate the vectors with
`cd web/tools/rust-vectors && cargo run --release -q > ../../src/lib/rust-vectors.json`;
`cargo test --release` there fails until you do. After an intended API change, run
`UPDATE_SNAPSHOTS=1 cargo test -p predicant-gateway contract` and review the diff.

**End to end.** End-to-end tests (`web/e2e`, Playwright) run Chromium against the demo
build with the clock frozen, so every run sees the same prices, countdowns and pixels. They
cover the main flows (markets, trading, portfolio, rewards, faucet, header) and check that
every page fits a 390 px phone. `cd web && npm run e2e` builds the demo and runs them
locally. The screenshot comparisons run only on Linux, against baselines in
`web/e2e/__screenshots__` that match CI's renders. `npm run e2e:docker` runs everything in
the pinned Playwright image CI uses. After a deliberate design change, run
`npm run e2e:docker -- --update-snapshots` and review every changed image before
committing. CI runs these as the `e2e` check and uploads the report and traces when a
test fails.

**Live, on devnet.** `cd web && npm run e2e:live` drives the deployed app
(https://predicant.metavert.io, or `PREDICANT_E2E_URL`) in Chromium with a test wallet
against devnet and the live gateway: connect, the faucet, creating and opening a short
test market, buying and selling, redeeming, a badge, a donation, an agent budget with a
passkey, and the Health page, each with real simulation, transactions and confirmations.
Every test also fails on a page error, a browser error report or a refused send. Each run
uses a fresh wallet funded from a devnet treasury (`PREDICANT_E2E_TREASURY`) and swept back
afterwards, and prints what it cost; its wallets count as "ours" in `/v1/stats`. It runs
nightly (`e2e-live.yml`) and after each deploy from `scripts/canary.sh`; see
[docs/E2E-LIVE.md](docs/E2E-LIVE.md).

**Real wallets.** `web/e2e-wallets` drives the live site with the real Phantom, Solflare
and Backpack extensions in headless Chromium: connect, donate, a small order and a badge
mint, each approved in the wallet's own window. It records the wallets' warnings, what
each wallet changed in a transaction before signing, and any browser error report the app
sends. Each run funds a fresh devnet wallet from the e2e treasury and sweeps it back.
`cd web && npm run e2e:wallets` runs all three (`-- --project phantom` for one); it runs on
the Mac, not in CI, and nightly once `web/e2e-wallets/install-nightly.sh` is installed.
Versions, setup and known flakiness are in [docs/WALLET-TESTS.md](docs/WALLET-TESTS.md).

**Full stack and load.** `scripts/fullstack/run.sh` runs both programs, the CLI, a
witness, the keeper and the gateway on a local Surfpool (1.9 or newer, everything on
127.0.0.1). It trades and settles a price market and a web-proof market, then checks the
gateway's `/v1` answers. A run takes about 4 minutes, and it also runs nightly in
`.github/workflows/fullstack.yml`. Build first with
`anchor build && cargo build -p predicant-cli -p predicant-gateway -p predicant-witness`.
Add `FULLSTACK_AFTER="k6 run scripts/load/gateway.js"` to load-test that local gateway;
never point k6 at the live site. After a deploy, `scripts/canary.sh [url] [commit]` checks
health, the commit served, totals, markets and the web bundle, and
`scripts/credits.sh [url]` projects the month's RPC credits against the plan.

## Why it belongs on Solana

- **Sub-second finality.** Alpenglow (live on mainnet since 21 October 2026)
  with 200 ms slots makes two-second batches feel instant. The apps measure and
  show each transaction's time to finality rather than claim a number.
- **On-chain verified prices.** Settlement reads Pyth readings verified by
  the Pyth receiver program, so no committee is involved.
- **Fees cheap enough for everything to be on-chain.** Every order, clearing,
  delivery and observation is a Solana instruction. Nothing is matched off-chain.
- **Token-2022.** YES/NO tokens carry their own metadata and can be traded,
  lent or used anywhere on Solana.
- **The program does the hard parts itself.** It searches for the fill set of a batch within
  Solana's compute budget (the worst batch uses about 1.24 million of 1.4 million compute
  units) and checks every witness signature with `secp256k1_recover`.
- **Bounded agents.** Agent budgets are Swig smart wallets owned by a passkey, so an
  agent's limits are enforced by the chain, not by a server.

## Learned from, credited

- Hanson, *Logarithmic Market Scoring Rules* (2002), for the market maker.
- Budish, Cramton & Shim, *Frequent Batch Auctions* (QJE 2015), for batch clearing.
- Augur, for an honest Invalid outcome; Kleros and UMA, studied as the decider designs we chose not to build.
- Lamport, Shostak & Pease (1982), for the Byzantine fault model; Castro & Liskov's PBFT (1999), for the
  quorum arithmetic (n ≥ 3f + 1, n − f to decide, f + 1 to show doubt) witnesses use.
- PREDICT's pm-AMM on Solana ([sparkfun-labs/pm-amm](https://github.com/sparkfun-labs/pm-amm),
  MIT) showed where creator-resolved markets need a trustless settlement
  layer. Predicant's code is its own.
- The RPC client is adapted from Sunlit Market (MIT).

## Licence

MIT. See [LICENSE](LICENSE). Report security issues through
[GitHub security advisories](https://github.com/metavert-io/predicant/security/advisories/new).
