# Predicant

**Prediction markets settled by code and signed evidence, with no discretionary adjudication.**

Predicant is an open prediction-market protocol on Solana, built as a public
good. It is permissionless: anyone can create a market, trade, settle or run
the infrastructure, and nobody needs anyone's permission or account.

The protocol fixes three problems prediction markets keep having:

| Problem | What happens elsewhere | What Predicant does |
|---|---|---|
| **Who decides the outcome** | Token-weighted oracle votes and admin keys decide disputed markets, and the voters often hold positions. | Every market has a typed rule, fixed at creation and hashed into its event id. Price markets settle from Pyth readings verified on-chain. Real-world markets settle from public web data signed by staked **witnesses** listed in the rule: n witnesses tolerate f faulty ones (n ≥ 3f + 1), a claim needs n − f signatures, and f + 1 same-minute dissents settle the market INVALID. Nobody votes or judges; the trust assumption is printed on every market. **The program has no admin key.** |
| **Ambiguous wording** | Rules get "clarified" after people have traded. | The English description is generated from the rule, so it can't promise anything the rule doesn't do. If no reading arrives in time, the market settles INVALID and every token pays half. |
| **Unfair trading** | Speed races, sandwiching, off-chain matching that later fails on-chain. | **Fair batches.** Orders collect for a few seconds and clear together at one price: YES at p, NO at 1 − p. The program itself decides which orders can't fill, independent of arrival order. A batch still open when the result arrives is refunded, and orders stop 15 s before close. |

Liquidity comes from an LMSR market maker funded by each market's creator.
The most the creator can lose is fixed before the market opens: b·ln(1/min(p, 1−p)).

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
| [`crates/predicant-sdk`](crates/predicant-sdk) | Rust SDK: addresses, instruction builders, decoding, quotes from the program's own clearing code, plain-language rules. Its tests run the compiled program in LiteSVM. |
| [`crates/predicant-cli`](crates/predicant-cli) | The `predicant` CLI. Every action has a `--json` option. It also runs a keeper (clears batches, posts evidence, pays witnesses, settles) and a market-maker bot. |
| [`crates/predicant-witness`](crates/predicant-witness) | A witness service: fetches a public URL (https, public addresses only), applies the market's check and signs what it saw. Anyone can run one. |
| [`crates/predicant-gateway`](crates/predicant-gateway) | An optional gateway: indexer, REST, WebSocket, unsigned transactions, an MCP server for AI agents and x402 paid data. |
| [`web`](web) | React app. It reads through a gateway when one is up and directly from Solana when not. |
| [`docs`](docs) | [How it works](docs/ARCHITECTURE.md) · [Gateway API](docs/API.md) · [Market policy](docs/MARKET-POLICY.md) |

## Try it

Build the program and run the tests:

```sh
export PATH="$HOME/.local/share/solana/install/active_release/bin:$PATH"
anchor build
cargo test --workspace
```

Use the CLI against devnet:

```sh
cargo build --release -p predicant-cli
alias predicant=./target/release/predicant
predicant feeds                                   # live Pyth prices
predicant markets                                 # every market, read from chain
predicant show <market>                           # rule in words, price, and warnings about its design
predicant --keypair ~/my.json --collateral <test-usdc-mint> \
  create price --feed SOL/USD --above 80 --at +1h --liquidity 100
predicant --keypair ~/my.json buy <market> yes --budget 10
predicant --keypair ~/my.json keeper              # clear batches, post readings, settle; earns fees
```

Run a gateway (MongoDB is optional):

```sh
cargo run --release -p predicant-gateway -- serve      # http://127.0.0.1:4881
curl -s 127.0.0.1:4881/v1/markets | jq
predicant stats                                         # pilot metrics from the gateway (GET /v1/stats)
```

List your own demo, bot and operator keys in `PREDICANT_KNOWN_KEYS` (comma-separated) or
`PREDICANT_KNOWN_KEYS_FILE` so `/v1/stats` reports their activity as "ours", apart from
everyone else's.

Connect an AI agent over MCP, using an MCP client config like this:

```json
{ "mcpServers": { "predicant": { "type": "http", "url": "http://127.0.0.1:4881/mcp" } } }
```

The MCP tools include `find_markets`, `describe_market`, `quote`, `build_order`,
`build_create_market`, `build_settle`, `witnesses`, `web_sources`, `positions`,
`live_prices` and `pilot_stats`. Build tools return unsigned transactions, which the agent
signs with its own key.

To let an agent trade for you, give it a budget on the web app's Agents page: a Swig smart
wallet owned by your passkey lets the agent's key buy on Predicant only, up to the budget, until
a date ([how it works](docs/ARCHITECTURE.md#agent-mandates)).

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
- Lamport, Shostak & Pease (1982) and Castro & Liskov (1999), for the n ≥ 3f + 1 thresholds witnesses use.
- PREDICT's pm-AMM on Solana ([sparkfun-labs/pm-amm](https://github.com/sparkfun-labs/pm-amm),
  MIT) showed where creator-resolved markets need a trustless settlement
  layer. Predicant's code is its own.
- The RPC client is adapted from Sunlit Market (MIT).

## Licence

MIT. See [LICENSE](LICENSE). Report security issues through
[GitHub security advisories](https://github.com/metavert-io/predicant/security/advisories/new).
