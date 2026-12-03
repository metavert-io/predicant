# Predicant

**Prediction markets settled by code and signed evidence, with no discretionary adjudication.**

Predicant is a decentralized prediction-market protocol on Solana, built as a public
good. It is permissionless: anyone can create a market, trade, settle or run
the infrastructure, and nobody needs anyone's permission or account.

The protocol fixes three problems prediction markets keep having:

| Problem | What happens elsewhere | What Predicant does |
|---|---|---|
| **Who decides the outcome** | Token-weighted oracle votes and admin keys decide disputed markets, and the voters often hold positions. | Every market has a typed rule, fixed at creation and hashed into its event id. Price markets on Solana tokens (SOL, BTC and any token trading at least $50M a day: above or below a level, a move from the opening price, or a range) settle from Pyth readings verified on-chain. Real-world markets settle from an **agreement of public sources** listed in the rule (up to three, each with its own check; the creator says how many must agree, and any source showing the opposite voids the market), read and signed by staked **witnesses**: n witnesses tolerate f faulty ones (n ≥ 3f + 1), a claim needs n − f signatures, and f + 1 dissenting witnesses settle the market INVALID (around the claim for a final result; for a before-deadline NO, the condition seen holding before close). Nobody votes or judges; the trust assumption is printed on every market. **The program has no admin key.** |
| **Ambiguous wording** | Rules get "clarified" after people have traded. | The English description is generated from the rule, so it can't promise anything the rule doesn't do. If no reading arrives in time, the market settles INVALID and each token pays what the market said it was worth when trading ended. |
| **Unfair trading** | Speed races, sandwiching, off-chain matching that later fails on-chain. | **Fair batches.** Orders collect for a few seconds and clear together at one price: YES at p, NO at 1 − p. The program itself decides which orders can't fill, independent of arrival order. A batch still open when the result was fetched is refunded, and orders stop 15 s and one batch before trading ends (at close, or when a final result can first count). |

Liquidity comes from an LMSR market maker funded by each market's creator.
The most the creator can lose is fixed before the market opens: b·ln(1/min(p, 1−p)).

Markets pay out in a token their creator chooses (any classic SPL token). The reference
app uses USDC (on devnet, a test dollar called pUSDC, from the app's faucet) and warns when a market is settled in anything
that isn't a known dollar stablecoin.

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

> **Status:** built for the Solana Foundation *Perps and Prediction Markets*
> hackathon (December 2026). Unaudited research prototype. Devnet only. On
> devnet the demo witnesses are run by one operator on one server; a real
> deployment needs independent witness operators.

## How it compares

Checked against public documentation and reporting as of December 2026.

| | Who decides the outcome | Who can create markets | How orders fill | Open API for bots and agents |
|---|---|---|---|---|
| **Predicant** | Code: Pyth readings verified on-chain, or public web data signed by the market's listed witnesses under a declared fault tolerance; disagreement settles INVALID. No votes, no admin key. | Anyone | Fair batches on-chain: one price per side per batch | REST, WebSocket, MCP, unsigned transactions; also works with no server at all |
| Polymarket | UMA token-holder votes on disputes ([Oxford Business Law Blog, Nov 2026](https://blogs.law.ox.ac.uk/oblb/blog-post/2026/11/illusion-justice-dispute-resolution-polymarket)) | Its markets team | Off-chain order book, on-chain settlement | Yes, rate-limited |
| Jupiter Predict | Defers to Polymarket or Kalshi ([docs](https://docs.jup.ag/user-docs/trade/predict/faq)) | No creation flow | Routed to those venues | REST (beta) |
| World | Chainlink automation, no dispute window ([crypto.news, Sep 2026](https://crypto.news/world-prediction-market-third-resolution-model/)) | Not disclosed | Liquidity providers quote orders | None found |
| PREDICT pm-AMM | The market creator's key ([repo](https://github.com/sparkfun-labs/pm-amm)) | Anyone | One AMM swap at a time | SDK |

## What's in the repository

| Path | What it is |
|---|---|
| [`programs/predicant`](programs/predicant) | The Anchor program: markets, LMSR, fair batches, settlement, the witness registry and web evidence. |
| [`programs/predicant-badges`](programs/predicant-badges) | Badges: a separate program that mints non-transferable Token-2022 badges for things people did on Predicant, from Predicant's accounts or a gateway's signed voucher. The worked example in [Building on Predicant](docs/BUILDING-ON-PREDICANT.md). |
| [`crates/predicant-sdk`](crates/predicant-sdk) | Rust SDK: addresses, instruction builders, decoding, quotes from the program's own clearing code, plain-language rules. Its tests run the compiled program in LiteSVM. |
| [`crates/predicant-cli`](crates/predicant-cli) | The `predicant` CLI. Every action has a `--json` option. It also runs a keeper (clears batches, posts evidence, pays witnesses, settles) and a market-maker bot. |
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
predicant create price --feed BTC/USD --move-up 5 --at +3d --liquidity 100 \
  --witness 0x… --witness 0x… --witness 0x… --witness 0x…   # volume check, opening price, open
predicant buy <market> yes --budget 10
predicant keeper              # clear batches, post readings, settle; earns fees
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
everyone else's.

Connect an AI agent over MCP, using an MCP client config like this:

```json
{ "mcpServers": { "predicant": { "type": "http", "url": "http://127.0.0.1:4881/mcp" } } }
```

The MCP tools include `find_markets`, `describe_market`, `quote`, `build_order`,
`build_create_market`, `build_tag_market`, `build_settle`, `witnesses`, `web_sources`, `positions`,
`recent_trades`, `live_prices`, `pilot_stats`, `badges` and `build_claim_badge`. Build tools return unsigned transactions, which the agent
signs with its own key.

To let an agent trade for you, give it a budget on the web app's Agents page: a Swig smart
wallet owned by your passkey lets the agent's key buy on Predicant only, up to the budget, until
a date ([how it works](docs/ARCHITECTURE.md#agent-mandates)).

The public devnet deployment also runs a swarm of thirty-four procedural test agents (no language
model) that trade through the same MCP tools and mandates, so the site has live activity and the
agent path is always exercised. It runs only on devnet, its addresses are counted as "ours" in
`/v1/stats`, and `SWARM_ENABLE=0` turns it off
([details](docs/ARCHITECTURE.md#devnet-test-apparatus-the-agent-swarm)).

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
