# Predicant: a guide for reviewers

**Prediction markets settled by code, for people and agents who'd rather verify than trust.**

**Live app (Solana devnet):** https://predicant.metavert.io ·
**Code (MIT):** https://github.com/metavert-io/predicant ·
**White paper:** https://predicant.metavert.io/#/whitepaper ·
**Video (3 minutes):** https://youtu.be/zFYBJDPXHG4 ·
**Technical walkthrough (5 minutes):** https://youtu.be/bqRCBxoaEgQ

**What was built during the hackathon is a whole ecosystem, not one feature:** creating markets,
trading, settlement the program checks itself, budgets for agents, a portfolio, badges, a developer
portal, a white paper, an open MCP server, a swarm of test agents and a test harness that runs on
the live chain. The [README](../README.md#what-we-built) has the table with a link to each part.

## The pitch

A prediction market is only as trustworthy as whoever decides what happened. On today's
large markets that is a token vote, a company that "clarifies" the rules after people have
bet, or an admin key. Many people stay away for exactly that reason, and some of those who
did trade left after a disputed result.

The same weakness makes these markets hard to hand to an AI agent. An agent can't lobby a
committee or follow a clarification thread, and a rule written in prose is something it has
to interpret, which is also where it can be tricked: text placed where an agent reads it
can steer what it does. Delegating money to an agent needs what a sceptical person needs:
a rule it can check, an outcome nobody can overrule, and limits it can't exceed.

The question we set ourselves for this hackathon was how much settlement could move into
code without handing outcomes to an oracle network. For prices, Predicant uses Pyth and
verifies every reading on-chain. For everything else, it uses its own small witness
protocol: each market names its sources and its panel, anyone can run a witness, and the
program checks every signature, threshold and deadline itself. The trust that remains, in
the sources and the panel, is written into the market.

Predicant is a prediction market built on that idea, on Solana, with four parts:

- **Settlement you can check before you bet.** Each market's rule is typed code, fixed at
  creation and part of the market's on-chain identity. Price markets settle on Pyth readings
  the program verifies itself. Real-world markets (football, cricket, airport weather,
  exchange rates) settle on public sources read and signed by a panel of staked witnesses,
  and the program checks every signature. If the evidence is missing or in doubt, the market
  settles INVALID and each share pays what the market said it was worth when trading ended.
- **Fair execution.** Orders collect for a few seconds and clear together at one price, so
  arriving first buys nothing, and the program, not the clock, decides which orders fill.
- **Built for agents.** Every market can be read, verified and traded as code: an open MCP
  server and REST API with no key or sign-up, a `verify_market` check, published agent
  skills, a reference agent, and budgets that limit an agent's key on-chain.
- **Nobody gates it.** Anyone can create a market, trade from any wallet, run the keeper
  that clears and settles, run a witness or run a gateway. No key can override a result or
  pause a market, and there is no protocol wallet or fee switch. The app keeps working
  against Solana directly if our server is down.

It is a complete product, not a protocol demo. A market's whole life runs on devnet today:
create from a template, open, trade, post and challenge evidence, settle (including
INVALID), and redeem. More than 140 markets have been created, 34 have settled, and more
than 20 alpha testers have traded. The Portfolio charts your gains and losses over time,
win rate, best and worst markets, fees and what's ready to redeem. Fourteen badges reward
trying more of the platform. Everything here was built during the hackathon: the first
commit is dated 1 December 2026.

## How it meets the judging criteria

### A real user and problem

Predicant is for people who distrust centralized control of markets: traders who left
after a disputed resolution, people who never joined because they won't trust a central
authority, and the agents both groups would like to delegate to. The problem is
well documented: in March 2025 a Polymarket market resolved YES by a token-holder vote
although no agreement had been reached, and in June 2026 an operator note reversed a
market's direction after a company's filing (sources in the white paper, section 1).
Predicant's answer is that the rule and the evidence decide, and both are on-chain where
anyone, person or program, can check them.

### A working end-to-end demo

Every role is built and live: creator (templates for game results, airport temperatures,
exchange rates and token prices), trader, keeper, witness and settler. The five-minute tour
below walks through it, and a browser test drives the whole path with a real wallet after
every deploy: connect, faucet, create, trade, sell, redeem, mint a badge, give an agent a
budget.

### A reason it belongs on Solana

- Prices settle on readings verified on-chain by Pyth's receiver program, not reported by
  a server.
- Batches of a few seconds, cleared on-chain, need sub-second slots and fees of a fraction
  of a cent. That is what makes the fairness real rather than promised.
- The program decides which orders fill within Solana's compute budget (the worst batch
  uses about 1.24 million of 1.4 million compute units), so no off-chain matcher is trusted.
- Witness signatures are checked on-chain with Solana's `secp256k1_recover`.
- Agent budgets are Swig smart wallets owned by a passkey, enforced by the chain.

### Quality of execution

- **Automated tests at every level.** Property tests of the pricing and clearing math;
  the compiled program run in a local Solana runtime (LiteSVM) for every lifecycle; release
  gates that clear all 720 arrival orders of a six-order batch identically and replay
  sandwich attacks; nightly fuzzing and weekly mutation testing; Rust and TypeScript checked
  against the same test vectors; gateway contract snapshots; browser tests with screenshot
  comparison at desktop and phone sizes; real Phantom, Solflare and Backpack extensions; a
  full local stack; and the live check after every deploy.
- **Live operation, observed.** The Health page shows the indexer, keeper, witnesses,
  deadlines and money checks that confirm every market's vault covers what it owes. A daily
  workflow rebuilds both programs and checks that devnet runs exactly this code.
- **Built on the literature.** The design started from a review of prior work: Hanson's
  market scoring rules, frequent batch auctions (Budish, Cramton and Shim), Byzantine fault
  tolerance (Lamport; Castro and Liskov), Augur's and UMA's dispute designs, TLS provenance
  (DECO) and recent work on prediction-market settlement. Design reviews then changed it:
  witness thresholds moved to a supermajority after a counterexample showed two colluding
  witnesses out of three could post a false claim the honest third couldn't challenge; INVALID stopped paying half after it turned out to
  reward voiding a market; batches moved to one price after a per-order split allowed an
  arbitrage; and before-deadline markets gained a 30-second posting window so nobody can
  trade on a result they have already seen. The white paper cites all of it.

## Five minutes on the live site

**Shortest path: watch a market settle.** A new SOL/USD market opens every five minutes
and closes five minutes later (the "five-minute market" strip on the home page). Take a
position, and about six minutes after it closes the program settles it from three verified
Pyth readings; then redeem on your Portfolio. The **Start here** checklist in the header
(also for visitors with no wallet yet) walks through this and the steps below.

1. **Browse.** Markets on European football, international cricket, airport weather around
   the world, euro exchange rates and SOL and BTC prices. Open one, for example
   [Arsenal v Fulham](https://predicant.metavert.io/#/m/DUcwoD2eaUXRtkSiW6T68FqBnmaJ3tPWkjh6CygxVKwH)
   or [EUR/CNY on 30 Dec](https://predicant.metavert.io/#/m/9uaxiY6SErnnFQtRgMvoBhTcYejmAEAuoMcHpzeF7Ynq).
   Each market page shows the rule in plain English and as code, its sources and witnesses,
   and its trust assumption in one sentence.
2. **Get test money.** Connect Phantom, Solflare or Backpack on devnet, then open
   **Faucet** for 100 pUSDC (the app's test dollar) and a little SOL on your first claim.
3. **Trade.** Buy YES or NO. Your order joins the open batch and fills at the batch's
   price within your limit.
4. **Portfolio.** Gains and losses over time, win rate, best and worst markets, fees, and
   anything ready to redeem.
5. **See settled markets.** [Bruins v Red Wings](https://predicant.metavert.io/#/m/2NcdKFvMvMLZF7F4ujw3kpxg1utN7tYPmiKECSbds2SF)
   settled from the final score, signed by the witnesses;
   [SOL up 2% by 4 Dec](https://predicant.metavert.io/#/m/GZZFEzY1FtYtLyjLqmFHsNxjQNizovZnKxXLZJHghhVi)
   settled NO from verified Pyth readings. The evidence panel re-checks every signature in
   your browser.
6. **Rewards.** The gift box in the header shows badges you've earned and can mint.
7. **Create.** Pick a template, see the generated rule and its warnings, and open a market.

## Build an agent in five minutes

- **Connect.** Point any MCP client at `https://predicant.metavert.io/mcp`. No key, no
  sign-up. Tools return unsigned transactions that your agent signs with its own key.
- **Verify before trading.** `verify_market` (also `predicant verify <market>` and
  `GET /v1/markets/{address}/verify`) recomputes the market's identity from its on-chain
  rule and returns the rule, the trust assumption and the checks, with creator-written text
  set apart as untrusted.
- **Start from working code.** Agent skills are in [`skills/`](../skills), and
  [`examples/agent`](../examples/agent) is a short reference agent that finds, verifies,
  quotes and trades. Discovery files: `/llms.txt`, `/skill.md`, `/.well-known/mcp.json`.
- **Give it a budget.** On the **Agents** page, a passkey-owned Swig wallet limits an agent
  to Predicant, a budget and a date, enforced on-chain.

REST, WebSocket and OpenAPI (`/v1/openapi.json`) cover everything the MCP tools do, and the
`predicant` CLI has every action with `--json`.

## Check it yourself

- **The deployed programs are this code.** [SECURITY.md](../SECURITY.md) shows how to
  rebuild them with Docker and compare hashes with devnet.
- **Run the tests.** `anchor build && cargo test --workspace`, and `cd web && npm test`.
- **Watch it run.** The **Health** page, live.

## Status and the road to mainnet

Predicant runs on Solana devnet with test money. Two things stand between it and real
value: independent witness operators (on devnet one operator runs all four witnesses, which
every web market's card says), and an independent audit, after which the programs' upgrade
authority will be removed so that nobody, including us, can change them. The white paper's
section 9 lists the rest.

## Where to look in the code

- `programs/predicant`: the Anchor program (pricing, batch clearing, settlement by Pyth and
  by witnesses).
- `crates/`: SDK, CLI with keeper and market maker, gateway (REST, WebSocket, MCP), witness
  service.
- `web/`: the React app. `skills/` and `examples/agent`: for agents.
- `docs/`: white paper, architecture, API, market policy, release gates.
