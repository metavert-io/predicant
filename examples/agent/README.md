# A reference agent for Predicant

A short, readable AI agent that trades Predicant prediction markets on Solana devnet through the
public MCP server. Read it to see the whole safe path an agent should take; copy it to start your own.

It runs one pass:

1. **Find** open price markets (`find_markets`) and the live Pyth prices (`live_prices`).
2. **Look** at each market's typed rule and price. Markets priced close to the agent's own estimate
   are dropped here; the rest, biggest gap first, go on.
3. **Verify** each one: `verify_market` when the server lists it, which recomputes from chain data
   that the market's rule is the one its identity commits to and what settles it. Without it the
   agent falls back to `describe_market` and its own checks (open for trading, not retired, no
   serious warnings, the expected collateral), and says the check was weaker. Markets that fail are
   skipped.
4. **Price** it: a deterministic stub estimates the chance the closing Pyth price passes the rule
   (lognormal, no drift, a fixed volatility per feed). It's there to show the plumbing, not to make
   money.
5. **Quote** the cheaper side (`quote`) and keep it only if the edge after every fee (the trading
   fee, the placement fee and price impact) is at least `--min-edge`.
6. **Build** the order (`build_order`), then **check** the unsigned transaction: exactly one Predicant
   `place_order` for the owner, market and side asked for, its limit within the stake, and nothing
   but Compute Budget and token-account instructions besides. Anyone can run a gateway, so the
   agent signs only what it asked for.
7. **Sign and submit** (only with `--live`): with its own key through the gateway's relay, or under a
   person's agent budget.
8. **Report** what it did and why, per market.

It decides only from authoritative fields: the typed rule, prices, quotes, warnings computed by code
and the verification result. Market titles and descriptions are written by whoever created the
market; the agent never reads them for a decision (a test checks that an injected title changes
nothing), and its report describes each market from the typed rule instead.

## Run it

Node 22 or later.

```sh
cd examples/agent
npm install

npm run agent                          # dry run: find, verify, price, quote; sends nothing
npm run agent -- --owner <address>     # also build and check each order for that address; sends nothing
npm run agent -- --json                # the report as JSON
npm test                               # offline test against recorded responses
```

Options: `--max-stake 2` (pUSDC per market, placement fee included), `--max-total 5` (pUSDC per pass),
`--max-markets 3`, `--min-edge 0.05`, `--market <address>` (only that one), `--gateway <url>`
(default `https://predicant.metavert.io`), `--mint <collateral>` (default pUSDC on devnet).

### Live, with the agent's own key

```sh
solana-keygen new -o ~/.config/predicant/agent.json          # the agent's key (keep it out of any repo)
curl -s -X POST https://predicant.metavert.io/v1/faucet \
  -H 'content-type: application/json' \
  -d "{\"owner\": \"$(solana-keygen pubkey ~/.config/predicant/agent.json)\"}"
npm run agent -- --live                                       # --keypair <file> for another key
```

The faucet sends 100 pUSDC (Predicant's devnet test dollar) once an hour, and a wallet's first claim
also brings 0.03 SOL for fees. The agent signs with that key and sends through the gateway's relay
(`POST /v1/tx/send`).

Until the gateway serves `verify_market`, `--live` trades nothing unless you add `--allow-unverified`.

### Live, under a person's agent budget

A person can let the agent trade for them without giving it their wallet: on the web app's
[Agents page](https://predicant.metavert.io/#/agents) they create a Swig smart wallet owned by their
passkey and give the agent's key a budget that Solana enforces (Predicant only, up to an amount,
until a date; [how it works](../../docs/ARCHITECTURE.md#agent-mandates)).

```sh
cd ../../web && npm ci && cd -                                # the mandate wrapper lives in web/tools/agent
(cd ../../web && npx tsx tools/agent/cli.ts key)              # makes ~/.config/predicant/agent.json; paste its public key on the Agents page
(cd ../../web && npx tsx tools/agent/cli.ts status --swig <agent wallet address> --mint RD11Y2hL8rJNQVz4FcY7vcvJu2WPQQ4Q7hiJixJHKcv)
                                                              # first line: "Wallet <funds address>"
npm run agent -- --live --swig <agent wallet address> --funds <funds address>
```

With `--swig`, orders are built for the budget's funds address. Each checked order goes to
`web/tools/agent/cli.ts wrap`, which keeps only the `place_order` instruction, wraps it in Swig's
sign instruction under the agent's role, signs with the agent key (which pays the network fee)
and sends it. Swig refuses the whole transaction if it would pass the budget or the date, or call
anything but Predicant. A budget can buy but not sell.

### Optional: an LLM step

```sh
npm run agent -- --llm                 # needs ANTHROPIC_API_KEY (or another Anthropic SDK credential)
```

With `--llm`, Claude (`claude-opus-5-5`, through the official `@anthropic-ai/sdk`) sees the
candidates that already passed verification and the strategy: their authoritative fields, plus each
title in a fenced `<untrusted_market_text>` block it is told is data. Its answer is JSON constrained
to a schema whose `market` is an enum of those addresses, checked again in code. It can only narrow
the list; sides and stakes stay the strategy's. The default path uses no model.

## Safety notes

- Devnet only, test money, an unaudited research prototype. The strategy is a stub.
- The agent's key lives outside the repository (`~/.config/predicant/agent.json` by default). Nothing
  here asks for or sends a key; the gateway never sees one.
- Limits are code: `--max-stake` and `--max-total` cap every pass, and nothing a market or a model
  says can raise them. Under an agent budget, Solana enforces the person's limits as well.
- Verification protects against a market that isn't what it says. It doesn't make a market a good
  bet: a market can be exactly what it says and still be mispriced against you.

## Files

- `src/mcp.ts` a minimal MCP client (any MCP client works)
- `src/market.ts` authoritative fields vs third-party text; the rule in words
- `src/verify.ts` `verify_market`, or `describe_market` and local checks
- `src/strategy.ts` the estimate and the edge after fees
- `src/order.ts` checking, signing and sending the order
- `src/agent.ts` one pass, and the report
- `src/llm.ts` the optional LLM step
- `src/cli.ts` the command line
- `test/agent.test.ts` and `fixtures/` the offline test: MCP answers recorded from the devnet gateway
  on 2026-12-07 (`verify_market` answers are made up from its spec until the gateway serves it)
