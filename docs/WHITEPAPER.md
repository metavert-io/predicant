---
title: "Predicant: Zero-Trust Settlement for Open Prediction Markets"
subtitle: "Prediction markets settled by code, for people and agents who'd rather verify than trust: the program checks signed evidence, and the trust that remains is written into every market."
byline: "Jon Radoff (Metavert LLC)"
version: "Version 1.0, December 2026 (Solana devnet)"
---

> "Yes, but who will watch the warders?"
>
> — Juvenal, *Satires* VI

## Abstract

Every prediction market eventually has to answer one question: who decides what happened? In most markets today the answer is a person, a company, a committee or a token vote—and every one of those deciders can be pressured, captured or simply wrong.

Predicant is a decentralized prediction-market protocol on Solana built around a different answer, which I call **zero-trust settlement**. Each market fixes its settlement rule before the first trade, and the program applies that rule on-chain to authenticated Pyth price updates or to reports signed by staked witnesses. Nobody is trusted because of the role they hold. The trust that remains is written into the market where you can see it, and so is the point at which the evidence stops being good enough for a YES or a NO.

Prices come from Hanson's logarithmic market scoring rule, cleared in frequent batches at a single price per batch, so once your order is in a batch, arriving first buys you nothing. Outcomes come from two kinds of evidence. Price markets settle on the median of three verified Pyth readings taken over the minute after close—whether a price ends above a level, inside a range, or a set percentage away from where it opened—and only tokens the program pairs with their feed, and that trade at least $50 million a day, qualify. Everything else settles on an agreement of public sources the market lists—up to three, each with its own check—read and signed by a panel of n staked witnesses that tolerates f faulty members (n ≥ 3f + 1). People don't decide what happened; an agreement of verifiable online sources does. People still matter, though: the creator chooses the sources and the witnesses, and a panel that colludes or goes quiet can push a market to a false answer or to INVALID, which is why every market shows who they are. Each market pays out in a token its creator chooses; the reference app uses USDC.

The same design makes the markets usable by AI agents. The controls that make a market hard for a person to trust (a decider, rules in prose, access someone else grants) are the ones that make it unsafe to delegate, so every Predicant market can be read, verified and traded as code, by anyone, with no account or key, and an agent's authority can be limited on-chain.

When the evidence is missing or in doubt, the market settles INVALID, rather than letting anyone pick an answer, and each token redeems for what the market said it was worth when trading ended. No key can override a market, and there is no protocol wallet, fee switch or pause. The devnet program itself can still be upgraded until it has been reviewed, and section 9 says what that means. The program, SDK, CLI, gateway and web app are open source and running on Solana devnet.

## 1. Who decides what happened?

A prediction market is two machines bolted together. The first is a pricing machine: people buy and sell shares in an outcome, and the price moves as they do. The second is a settlement machine—after the event, something has to decide which shares pay 1 and which pay 0.

The pricing machine gets almost all of the attention, since it's the part that looks like a market. But the settlement machine is where trust actually lives, because whoever controls it controls the money.

Consider three cases from the last two years.

In March 2025, a Polymarket market asking whether Ukraine would agree to a minerals deal with the United States before April resolved YES, although reporting at the time said no agreement had been reached [1]. Its settlement ran through a vote of UMA token holders, and one researcher reported that a single holder cast about a quarter of the votes [2]. Polymarket called the situation unprecedented and declined to issue refunds—because, in its words, "this wasn't a market failure" [2]. By the system's own rules nothing had failed, since the vote was the settlement.

In June 2026, Strategy disclosed in a filing that it had sold 32 bitcoin in the last days of May. Polymarket's market on whether the company would sell any bitcoin by May 31 jumped toward YES. Then the operator posted "additional context" saying that confirmation outside the market's time frame didn't qualify, the YES price fell below a cent, and token holders voted NO [3]. Traders argued that the note changed the rule after they had bet on it; the operator's position was that it only clarified it.

And in April 2026, attackers took roughly $280 million to $295 million from Drift, a Solana trading protocol that had also launched a prediction market, without exploiting a flaw in its contract code. They obtained two of the five signatures on its Security Council multisig through months of social engineering and used pre-signed transactions to take over its admin controls [4].

Disputes like these are common. A post on the Oxford Business Law Blog, citing Bloomberg, counts nearly 2,000 disputed Polymarket contracts in a year [5], and the Wall Street Journal reported that at least 60% of active UMA voters were linked to Polymarket accounts [6].

I don't think any of these cases needed a villain. When settlement depends on a decider, the decider becomes the most valuable thing to influence in the whole system, and the larger the market grows, the larger that prize becomes. I wrote years ago that permission is a tax on innovation [7], and that what blockchains are actually good for is letting people exchange value without a central gatekeeper in the middle [8]. A decider puts the gatekeeper right back. It is a permission layer sitting on top of every market, and it charges its tax in the one place a market can least afford it.

Removing the decider runs into a harder problem, which the research describes well: no mechanism makes a market truth-proof. Manski showed that the price itself doesn't identify what traders believe [9], and Wolfers and Zitzewitz showed that prices approximate average beliefs only under particular assumptions [10]. A signed reading proves who signed it, not that the source was right [11]. Stake doesn't measure the value riding on an oracle, because nobody can see all of it [12]. A design that removes the decider has to start from the fact that some of its inputs will be wrong.

That's the core idea of this paper. Instead of hiding trust inside a decider, Predicant makes trust explicit, bounded and testable—what I call **zero-trust settlement**, borrowing the term from network security. NIST's definition of zero trust starts from the premise that no implicit trust is granted to anything based on where it sits [13]. Every request is verified, and the architecture assumes some parties are already compromised. Applied to a prediction market, that means three things:

- No role is trusted. There is no resolver, no admin, no voter and no oracle committee; anyone can post evidence, and anyone can challenge it.
- Every input is verified by the program. Pyth readings are checked on-chain against the receiver program's verification, and witness readings are checked signature by signature against the market's own list.
- The trust that remains is declared. Each market states, before trading, which sources it reads and exactly what it checks there, how many of those sources must agree, which witnesses read them, how many of the witnesses may be faulty, and what happens if the evidence fails.

To be precise about what zero-trust settlement is not: it is not "trustless." A web-proof market still trusts that its sources publish the truth (and that they really are independent of each other) and that no more than f of its witnesses are faulty. A price market still trusts Pyth's publishers. What changes is that those assumptions are written into the market, visible to you before you trade, and enforced by code rather than by somebody's judgment after the fact.

![Two columns. Left, a decider settles it: the event happens, someone decides (a token vote, an admin key or a committee), shares pay 1 or 0. Right, zero-trust settlement: the event happens, public sources named in the rule show it, witnesses fetch and sign (n ≥ 3f + 1, any f may lie), the program checks every signature, threshold and time, and shares pay 1, 0 or their closing price.](figures/fig-trust.svg)
*Figure 1. Where the trust sits. A decider is one point of control over the money; zero-trust settlement spreads it across declared sources and witnesses, and lets the program check the rest.*

In this paper, I will cover:

- **Who** it is for: people who would rather check than trust, and the agents they want to trade for them.
- **What** Predicant is: the market model, the pricing, the batches and the two kinds of evidence.
- **Why** it is designed this way: the threat model, the fault-tolerance bound, and what the measurements say about manipulation and front-running.
- **How** it is built on Solana, how it compares with other prediction markets, and what it still can't do.

## 2. Markets an agent can read

Delegation is an old problem, and it has a known price. Jensen and Meckling described an agency relationship as one that "involves delegating some decision making authority to the agent," and showed that it always costs something: what the principal spends watching the agent, what the agent spends showing it can be trusted, and whatever is lost anyway [39]. Equity markets handed much of their trading to software long ago, and it helped. Hendershott, Jones and Menkveld found that as algorithmic trading grew on the New York Stock Exchange, spreads narrowed and quotes became more informative [40].

Prediction markets will go the same way, and more and more of the agents trading them will be language models rather than hand-written strategies. The early results are mixed. In Prophet Arena, models showed "promising market returns," but aggregated information more slowly than the markets as resolution approached, and sometimes misread the data sources a market depended on [41]. That last finding is the interesting one, because it points at the market as much as at the model.

Hand a prediction market to an agent and it inherits every problem from section 1, in a worse form:

- **It can't follow a dispute.** A person can read an operator's "additional context," watch a token vote and decide whether to keep trusting the venue. An agent can't lobby a committee, and a rule clarified after the bet is a rule it priced wrong.
- **It has to interpret prose, and interpretation is where it can be attacked.** Greshake and colleagues showed that instructions planted in content a language model retrieves can take control of it remotely [42], and OWASP now ranks prompt injection first among the risks of LLM applications [43]. A market's title, its description and the page it says it reads from are all content an agent retrieves. Even the Model Context Protocol, which most agents now use to reach tools, says tool descriptions "should be considered untrusted" unless they come from a trusted server [44].
- **It needs bounded authority.** An agent holding the keys to a wallet is a liability. Delegating safely means limits the agent can't exceed—Jensen and Meckling's monitoring and bonding, which recent work on authorized AI agents frames as scoped, auditable permissions [45].

So the things that make a market hard for a person to trust are the same things that make it unsafe to hand to an agent: a decider who can change the outcome, rules that live in prose, and access that somebody else grants and can take away. Agents need what sceptical people need, only more strictly, since they can't fall back on judgment.

That is the second reason Predicant settles by code, and it changes what an agent can do on it:

- **Read the rule as data.** Every market's rule is a typed structure, fixed at creation and hashed into the market's identity, and its English description is generated from it. An agent can call `verify_market`, which recomputes the market's identity from the rule stored on-chain and returns the rule, the evidence it requires and its trust assumption. The title, tags and description come back set apart as untrusted data, because a creator wrote them.
- **Price its own order.** The clearing code is a pure module shared by the program, the SDK and the gateway, so an agent's quote comes from the same code that will clear its order.
- **Act without anyone's permission.** The MCP server and the REST API need no key and no sign-up. Tools return unsigned transactions that the agent signs with its own key, and all of it also works straight against Solana if our server disappears.
- **Stay inside its limits.** An agent budget is a Swig smart wallet owned by a passkey. It lets the agent's key trade on Predicant only, up to a budget and until a date, and the chain enforces it.
- **Not lose a race it can't win.** Inside a batch, arrival order changes nothing, so a slower agent isn't picked off by a faster one.

None of this makes an agent a good forecaster. It makes the market something an agent can be held to. Szabo wrote that in smart contract design "we want to get the most out of intermediaries and adjudicator, while minimizing exposure to them" [46], which is also a fair description of what an agent needs from a market: the most out of the data, and the least exposure to anyone's discretion. Agents find the tools through `/llms.txt`, `/skill.md` and `/.well-known/mcp.json`, and the repository includes agent skills and a short reference agent that finds, verifies, prices and trades (section 7).

## 3. Background

### Prices and what they mean

Prediction markets have a long history of forecasting surprisingly well. Rhode and Strumpf found that the election betting markets of 1868 to 1940 forecast outcomes well and stayed fairly efficient despite active attempts to manipulate the odds [14]. A recent Federal Reserve working paper found that Kalshi's headline-CPI markets significantly improved on the Bloomberg consensus, while its core-CPI and unemployment markets did about as well as the consensus [15].

That's useful evidence, and it's also a reminder to keep claims narrow. A price is a market-implied number, not a probability—and Predicant labels it that way.

### Market makers

Thin markets need a counterparty. Robin Hanson's market scoring rules turn a scoring rule into an automated market maker that always quotes a price, with a worst-case loss for whoever subsidizes it that is known in advance [16]. The logarithmic version (LMSR) is the canonical one [17].

Paradigm's pm-AMM is the best-known recent alternative, designed so that liquidity providers' losses to arbitrage stay uniform across prices [18], and Moallemi, Robinson and Zhu have since generalized that result [19]. I chose LMSR for Predicant because its worst case is a single number fixed when the market opens, and because it prices every outcome from one cost function, which makes a single batch price easy to define.

### Batch auctions

Continuous trading rewards speed. Budish, Cramton and Shim argued that clearing orders in frequent batches at one uniform price turns a race on speed into competition on price [20], and SPEEDEX showed a version of the idea on a blockchain, fixing valuations for every trade in a block so that trades commute [21]. Neither model covers a block producer who controls which transactions get in, or positions carried from one batch to the next. Section 6 measures those cases directly instead of assuming them away.

### Settlement elsewhere

Most decentralized prediction markets settle through some form of vote or bond. Augur pioneered reporter staking with escalating dispute bonds, plus an INVALID outcome that pays equal value to every outcome token [12]; Predicant borrows the INVALID outcome, but pays each token its closing price (section 5.9). Polymarket settles through UMA's optimistic oracle, where a proposed answer stands unless someone disputes it and disputes go to a vote of UMA token holders. Other markets settle automatically from an oracle network. World, which launched inside the Phantom wallet in July 2026 and opened its own site in September [48], resolves every market from Chainlink data: crypto prices, match results, tournaments and other events. Results are posted on-chain through World's protocol authority, and sports and other event markets get a provisional result and a dispute window before they finalize [47]. It is the closest design to Predicant's. Like Predicant, it settles short price markets on a sustained price (a 60-second average) rather than one tick, and it pays both sides a fixed share when an event is cancelled. The differences are where the checking happens, who can create a market and which data a market can use. Predicant asks how much of settlement can move into code without handing outcomes to an oracle network: it still uses Pyth for prices, verified on-chain, and for everything else a small witness protocol that each market configures and the program checks.

A recent paper by Liu and colleagues formalizes stake-backed settlement with escalation to a second tier that can identify and slash incorrect votes [22]. All of these either trust a decider at some level or stop at price data. Predicant tries to cover web data too, without a decider at any level.

### Byzantine fault tolerance

The witness panel in section 5.6 draws on more than forty years of work on agreement among parties that may lie. Lamport, Shostak and Pease named the Byzantine generals problem [23].¹ Castro and Liskov's PBFT made it practical with 3f + 1 replicas: a decision needs n − f matching votes, and f + 1 matching replies guarantee that at least one came from an honest replica [24].

Predicant uses the same quorum arithmetic for a different job—deciding whether a claim about a web page is in doubt. Douceur's warning about Sybil identities applies here too: "f faulty out of n" means nothing if one operator can run several of the n [25].

### Solana

Solana orders transactions with a rotating leader and Proof of History [26]. Predicant relies on a few specific features: slots (200 ms since October 2026) to time batches and challenge windows, fast finality since Alpenglow, the Pyth receiver program for verified prices [27], [28], Token-2022 mints with on-chain metadata for outcome tokens, and the `secp256k1_recover` syscall for checking witness signatures [29].

## 4. Design goals

These are the rules I set before writing any code, and the ones the code still enforces:

1. **Permissionless.** Anyone can create a market, trade, run a keeper, run a witness, run a gateway or build an interface. Nobody approves anything.
2. **No override.** No key can change a market's rule or outcome, move its funds or pause it, and there is no protocol wallet or fee switch. Trading fees go to each market's liquidity provider; slashed stakes are half paid to the reporter and half burned. (The devnet program can still be upgraded until it has been reviewed; section 9 covers that.)
3. **Rules fixed before trading.** A market's rule can't change after creation. Its plain-English description is generated from the rule, so the words can't say something the rule doesn't do.
4. **Explicit trust.** Every market shows what it relies on—witnesses, operators, f, sources—and what happens if that fails.
5. **Fair execution inside a batch.** Once a batch has admitted its orders, the order they arrived in changes nothing: everyone on a side pays one price, and the program, not the clock, decides who is left out. Getting into a batch is another matter. A batch admits at most 32 orders, first come first served, and an order is public once it lands, which section 6 measures.
6. **Honest failure.** When evidence is missing or contradictory, the market settles INVALID instead of picking an answer.
7. **API-first, and agent-ready.** Every action is available to people and to software alike: a CLI with JSON output, a Rust SDK, a REST and WebSocket gateway, an MCP server for AI agents with no key, a `verify_market` check of any market's rule, and paid bulk data over x402.

Put together, this is what decentralization means here, role by role:

| | Who can do it |
|---|---|
| Create a market, fund its liquidity | Anyone |
| Trade | Any wallet, or an agent within its budget |
| Clear batches, deliver fills, post Pyth readings, settle | Anyone (the reference keeper is one option) |
| Read and sign web evidence | Any registered, staked witness the market lists |
| Challenge a claim | Anyone holding the opposite readings |
| Run a gateway or an interface | Anyone; the app also works without one |
| Override a result, move a market's funds, pause the program, take a protocol fee | Nobody |
| Upgrade the program | The devnet deployer, until review (section 9) |

## 5. The protocol

![A timeline of a market: create (the creator funds the subsidy), opening checks (price markets only: a feed the program lists, daily volume and a plausible opening price), trading in batches, close (orders stop shortly before, or before a final result can count), evidence (the median of three Pyth readings, or n − f witness readings for each source), the challenge window, settlement as YES, NO or INVALID, and redemption.](figures/fig-lifecycle.svg)
*Figure 2. A market's life. Every step after trading is open to anyone: posting the evidence, challenging it, settling and redeeming.*

### 5.1 Markets and rules

A market is made from an event (a rule plus a close time) and parameters chosen by its creator. The SHA-256 hash of the event is its event id, so two markets on the same question share an id no matter who created them.

The parameters are the liquidity b, the opening price, the trading-fee rate, the batch length (at least 5 slots), the challenge window, a keeper bounty, an optional vault cap, a placement fee per order (at least a cent) with a clearing reward, and for web markets a fee per witness.

There are two rule types. A price rule names a token that trades on Solana (its mint), the Pyth feed that prices it, and one of three questions about the price at close: is it above (or below) a level; has it moved at least some percentage from the market's opening price, up or down; or does it fall inside a range. A web-proof rule names one to three public sources, each a URL with its own check (a JSON pointer with a test, or text that must appear after a marker), how many of those sources must agree, a list of witnesses, a threshold and a mode:

- In _final result_ mode, the outcome is whatever the source shows once it is final. The page must pass a guard (a game's status field reading "Final," for example) or contain a marker, and readings from before an `observe_after` time don't count. Trading stops before that time, because from then on the result may already be on the page.
- In _before deadline_ mode, the answer is YES if n − f of the market's witnesses observed the condition on the listed sources at some moment before the cutoff, and NO only after close, once every YES reading has had time to be posted. That's narrower than "the condition held before the deadline," and the difference matters when a page changes. If a source posts something and later corrects it, a YES that was witnessed before the correction stands. It can't be challenged at all: n − f witnesses saw the condition hold, and a page that changes afterward, or a second source that hadn't caught up yet, doesn't make that untrue. The claim that can be wrong here is NO, so that's the one open to challenge, by f + 1 witnesses who saw the condition hold before close. While a market in this mode is still trading, a YES has to reach the chain within 30 seconds of the witnesses' fetch, and a batch can't clear until 30 seconds after its last order, so an order placed after the witnesses saw the result is refunded rather than filled. That costs about 30 seconds on every fill in this mode. So this mode suits sources where a posting is itself the event (an agency publishing a number, a company filing a document), and _final result_ mode suits pages that get revised. Each source's on-chain record counts its retractions, so a page that tends to walk things back shows it.

Each market also names its collateral, the token it is funded and paid out in. Any classic SPL token works. Token-2022 tokens don't, and the program refuses them at creation, because some of their extensions (a permanent delegate, transfer fees, a transfer hook) could take money out of a market's vault or pay it out short. A freeze authority is allowed, since USDC has one, but it means the issuer could freeze a market's payouts, and the app says so. The reference app creates markets in USDC (on devnet, a test dollar called pUSDC), and it warns you when a market is settled in anything that isn't a known dollar stablecoin, since a payout in a volatile token can gain or lose value by itself.

A creator can also give a market up to three tags—short lowercase words like `nba` or `playoffs`—in the same transaction or later, once. They live in a small account of their own beside the market, with fixed slots so any client can ask the chain for every market carrying a tag. They help people find markets and nothing more: no rule reads them, and the program only checks their form, not whether they fit the question.

### 5.2 Pricing

The market maker is Hanson's LMSR [17]:

C(q_YES, q_NO) = b · ln(e^(q_YES / b) + e^(q_NO / b))

Buying Δ shares costs C(q + Δ) − C(q). The creator funds the subsidy when the market opens, b · ln(1 / min(p, 1 − p)) for an opening price p, and that is the most the market maker can ever lose. It's fixed before the first trade.

_Technical note: the math runs in Q64.64 fixed point with precomputed series coefficients, rounds every cost in the market's favor, and ends every clearing with a solvency check against the real token supplies—the vault must cover every YES share or every NO share that exists or is owed._

### 5.3 Batches

Orders don't trade one by one. Each market collects orders for a batch of slots, and then anyone can clear the batch.

Clearing nets every YES order and every NO order, then prices the whole batch at one price: YES at p and NO at 1 − p, where p is the average YES price along the net move. Because adding equal YES and NO shares to an LMSR costs exactly that many units of collateral, the batch still pays exactly C(q + d) − C(q), and selling a complete set into a batch can never return more than the 1 it cost to mint. An earlier design gave each side its own price; a simulation found that it let a complete set be sold for more than it cost, which is why it went.

Orders carry limits, and a batch's price can break some of them. The program decides which orders are left out—not whoever clears the batch, and not arrival order. It takes the groups (YES buys, YES sells, NO buys, NO sells) in a fixed order. Within a group the loosest limits fill first and orders with equal limits stand or fall together, and a binary search finds the fewest strict orders to leave out. Then it puts back whatever fits, trying each group's left-out orders from the loosest down, so an order too big to fill at the price its own size creates can't keep a smaller, fillable one out.

![Six orders arrive at different moments during one batch window. Clearing nets YES against NO and prices the whole batch at one YES price p: every YES order fills at p = 47 cents, every NO order at 1 − p = 53 cents, and a YES buy with a 45-cent limit is left out and refunded, less its placement fee.](figures/fig-batch.svg)
*Figure 3. One batch, one price. The numbers are illustrative; what matters is that once orders are in the batch, the order they arrived in changes nothing, and the program, not the person clearing, chooses who is left out.*

A batch holds at most 32 orders, and each order pays a small placement fee (at least a cent) that is burned, so filling a batch with orders that can never fill isn't free. Orders stop 15 seconds and one batch length before trading ends, so no batch is still collecting when it does. Trading ends at close, at the creator's own end of trading if they set an earlier one, or for a final-result market at its `observe_after` time, whichever comes first. A batch still collecting when the deciding evidence or reading was fetched is refunded whole, so nobody can trade on a result they've already seen. For web evidence that moment is the (f + 1)-th earliest fetch among the claim's readings, so one faulty witness can't backdate it and refund honest orders.

The search is bounded, too: at most 26 price evaluations and at most 10⁹ base units of shares per order (1,000 shares of a six-decimal stablecoin), which keeps the worst batch I could construct at about 1.24 million of Solana's 1.4 million compute units. If the search runs out before it settles, the program keeps the best valid set of orders it has found and refunds the rest, and only if it hasn't found one does it refund the whole batch. A batch nobody clears in time can be cleared by anyone with every order refunded, so a market can never get stuck.

Why would a creator stop trading before the result is read? Because the market maker loses most of its money in the last stretch. Late in a market's life some traders know more than the price does: they're watching the game, or the price feed is a few seconds from its reading and already sitting on one side of the line. Every trade they make is a trade the creator's liquidity takes the wrong side of, and the subsidy that should have paid for the forecast pays for their head start instead. So the creator can set `trading_end_ts` anywhere between creation and close—for a game, its start time; for a price, some time before the reading. It's fixed before the market opens, so nobody trades under one schedule and settles under another. Only trading moves: the reading, the evidence, the grace period and settlement still run from close, and the INVALID price average stops where trading stops.

### 5.4 Fees

The trading fee is rate × shares × p × (1 − p): largest at 50/50 and shrinking toward certainty, which is the shape prediction-market traders tend to expect, since an outcome that is nearly decided carries little risk to price. You pay the same fee whether you buy YES at p or NO at 1 − p. The creator sets the rate (2% by default, 7% at most). Eighty percent goes to the market's fee vault, which belongs to its liquidity provider, and twenty percent goes to whoever clears the batch.

There is no protocol cut.

I thought about one, and about a protocol wallet to fund future development, and decided against both. A wallet with an owner is a decider by another name, and the whole point is that there isn't one.

![Three lanes of payments. Traders: 80% of the trading fee to the market's liquidity provider, 20% to whoever clears the batch, and the placement fee burned. The creator: the subsidy to the market maker, n times the witness fee to the listed witnesses, the keeper bounty to whoever posts the deciding reading, and a clearing reserve for clearing rewards. A witness that signed two answers: half its stake to whoever reports it, half burned.](figures/fig-fees.svg)
*Figure 4. Where the money goes. Every payment ends with a participant or is burned; none of it reaches the protocol.*

### 5.5 Settlement by price

A price market doesn't settle on one print. It takes three readings, at close, 30 seconds after and 60 seconds after, and settles on the median. Each reading is the first update the feed published at or after its own time, and anyone can post one as a Pyth `PriceUpdateV2` account. The program checks that the receiver program owns the account and fully verified it, that the feed id and exponent match, that the update was published at or after the reading's time and inside the allowed delay, and that its confidence band is narrow enough.

An update that is provably the first after its time settles that reading at once—the program can tell, because each update carries the time of the one before it. Any other update opens a challenge window for that reading, in which an earlier one can replace it. The window never restarts, so nobody can delay settlement by stepping back a second at a time. Once all three readings are final, anyone can settle on the median; if one of them never arrives, the market settles INVALID after a grace period of a day. The day is there for outages: when an RPC provider or a keeper's host goes down, anyone holding the right updates can still post them, and because the first update after a reading's time can replace any other during its window, posting late gives nobody a choice of price—provided someone who has that first update posts it before the window closes. If nobody does, a later update stands. To move the median, a manipulator has to hold the price through at least two of the three readings, which are spread across a minute, instead of for one second.

Which token a feed prices isn't up to the market's creator. The program keeps a short table that pairs each Pyth feed it accepts with the one token it prices (SOL/USD with wrapped SOL, BTC/USD with Coinbase's cbBTC, ETH/USD with Wormhole's ETH), and it refuses to create a market that names any other pairing. Adding a feed means upgrading the program, which is the point.

Before a price market can open, it also has to show that its token is worth trading on. Thin assets are cheap to push around at the moment of settlement, so the program sets a minimum: the token must trade at least $50 million a day. That's an eligibility screen, not an estimate of what manipulation would cost, which depends on how deep the order books are at the moment of each reading. A Solana program can't see trading volume either, so this is the one place a price market borrows the witness machinery from section 5.6. The market lists its own panel of witnesses (n ≥ 3f + 1), and before opening, anyone posts n − f of their readings, fetched in the previous ten minutes, of the token's 24-hour volume from one of two public market-data sources the program fixes (CoinGecko's price endpoint for that Solana mint, or GeckoTerminal's, which counts volume in Solana's on-chain pools). Either one is enough, so a source that is down or rate-limiting the witnesses doesn't stop a market from opening. The program writes the source address and the check itself, so a creator can't point it at a friendlier one, and the minimum is a constant in the program, so nobody can lower it for one market.

The same witnesses then read the token's price from that source, and the program requires each reading to be within 2% of a verified Pyth price published in the last minute, which it records as the market's opening price. That's a plausibility check on the opening price: the feed table already decides which token the feed stands for. A move market ("SOL up 5% by Friday") is measured from that recorded price, so the starting point is on-chain evidence rather than anyone's screenshot.

![Two checks before a price market opens. First, n − f witnesses read 24-hour volume from CoinGecko or GeckoTerminal, at most ten minutes old, and it must be at least $50 million a day. Second, a verified Pyth price at most 60 seconds old and n − f witness price readings must agree within 2%, a plausibility check, and that price is recorded as the opening price. Then the market opens, and at close, +30 s and +60 s three Pyth readings are taken; the market settles on the median.](figures/fig-price-open.svg)
*Figure 5. Before a price market opens. The volume floor keeps thin tokens out, the price check makes sure the opening price is plausible, and at close the median of three readings decides.*

### 5.6 Settlement by web witnesses

Most of the questions people want to trade on aren't prices—who won the game, or whether an agency published a number—and for those Predicant uses witnesses.

A witness is a key that anyone can register by staking SOL (at least 0.1) and proving it holds the key. Its operator runs software that fetches a public URL server-to-server, applies the market's check, and signs a statement of what it saw: the URL, the check, the second it fetched, the HTTP status, a hash of the page, the extracted value and the result. Each witness also sets a horizon, the furthest ahead any market may tie up its stake.

A market's creator lists n registered witnesses (one to five) and a threshold. The program requires n ≥ 3f + 1, where f is the number of faulty witnesses the market tolerates, and a claim needs n − f readings:

- **Claim.** Anyone posts n − f readings of the same result, each signed by a listed witness about its own fetch, inside the window the mode allows. Trading stops.
- **Challenge.** During the challenge window, anyone can post f + 1 opposite readings from listed witnesses. For a final result, they must be fetched between a minute before the claim's first reading and a minute after the claim was posted, so posting old readings late can't shut out fresh ones. For a before-deadline NO, they're readings that saw the condition hold before close; a before-deadline YES can't be challenged and settles as soon as it's posted. If at most f witnesses are faulty, at least one of those f + 1 is honest, so the claim is genuinely in doubt and the market will settle INVALID. Nobody forfeits anything, and the keeper bounty goes to whoever showed the doubt.
- **Silence.** If nobody posts evidence by the end of the grace period, the market settles INVALID.

Why n ≥ 3f + 1? It isn't Lamport's result, because with unforgeable signatures the generals can agree despite any number of traitors [23]. It's the quorum arithmetic from PBFT [24]. A claim needs n − f readings, which with n ≥ 3f + 1 is at least 2f + 1, so every claim includes at least f + 1 honest witnesses—and the f + 1 needed to challenge can't be reached by the f faulty witnesses alone.

![Three panels with four witnesses, W4 faulty. A claim needs three readings, so at least two of them are honest even if W4 is among them. A challenge needs two opposite readings, so at least one is honest. W4 alone can reach neither number.](figures/fig-quorum.svg)
*Figure 6. The thresholds with four witnesses and one allowed fault. The same arithmetic holds for any n ≥ 3f + 1.*

I learned this the hard way. An earlier version used a simple majority, and a design review turned up a counterexample where two colluding witnesses out of three could post a false claim that the honest third couldn't challenge. The current thresholds came out of that.

Witnesses are paid for showing up, not for agreeing. The creator funds n times the witness fee when the market opens, and each listed witness is paid once for any timely signed reading, including a failed fetch, submitted by anyone.

A witness that signs two different statements about the same URL, check and second can be slashed by anyone holding the two signatures: half of its stake goes to the reporter and half is burned. That is the only offense the program can prove; section 6 covers what it leaves out.

Each source host also gets an on-chain record that counts its sightings, disagreements and retractions, moved only by evidence from markets whose panels tolerate a faulty witness, so one witness key can't build (or damage) a record by itself. An operator running several keys still can, which makes the counts a history of activity rather than proof of a source's integrity. Over time that becomes a public track record of which sources hold still.

### 5.7 An agreement of sources

Witnesses protect against dishonest readers. They don't protect against a source that is wrong: if a sports site posts the wrong final score, every honest witness will faithfully sign it. So a web market can list up to three sources, each with its own address and its own check, and say how many of them have to agree.

When every source has to agree, a claim isn't complete until n − f witnesses have shown the same result on each of them. The readings are posted source by source, since one Solana transaction can't carry them all, and the challenge window starts only when the last one lands; if the deadline passes first, the market settles INVALID. When any one source is enough, a second source can stand in while the first is down or blocking the witnesses. Either way, f + 1 witnesses who saw the opposite on any listed source, inside the challenge window, void the market—a source that disagrees can't be outvoted, only shown.

![A grid of four witnesses against two sources that must both agree. All four witnesses saw the result on source A and three on source B, which meets n − f = 3 on each, so the claim is complete, the challenge window starts and the market settles YES. A box below lists what voids it: f + 1 opposite readings on any listed source around the claim, or too few sources shown by the deadline.](figures/fig-sources.svg)
*Figure 7. An agreement of sources. Each source has to clear the witness threshold on its own, and one source showing the opposite is enough to void the market.*

The protocol can't tell whether two sources are really independent. A sports site and a league's own feed might both resell the same supplier's data, and nothing on-chain can see that. So that judgment belongs to the market's creator, and the market's job is to make it visible: every source's address, exactly what is checked there, how many must agree, and each source's on-chain record of sightings, disagreements and retractions sit on the market page before you trade. Over time, that record becomes a source's reputation, built from evidence rather than from anyone's opinion of it.

This is where zero-trust settlement ends up. People don't decide what happened. An agreement of verifiable online sources does, read by a panel of witnesses that tolerates some of its members lying, under rules anyone can read before the first trade.

### 5.8 The Strategy market, replayed

It's worth running one of the disputes from section 1 through these rules. The Strategy market asked whether the company would sell any bitcoin by May 31, and the trouble came from a filing published in June that disclosed a sale made in the last days of May [3]. Was the question about when the sale happened, or about when the world found out? The market's wording didn't say, and the operator answered after people had already bet.

A Predicant market can't leave that open, because its rule has to name three things before it accepts a single order:

- **The event cutoff.** The sale has to happen on or before May 31.
- **The publication cutoff.** That's the market's close. In before-deadline mode, a sale that is disclosed only after close doesn't count.
- **The accepted record.** For a company that files with the SEC, the natural choice is its filing list on EDGAR, which is durable, public and authoritative, with a check for the kind of filing that reports a sale.

Then the answer follows from which market the creator wrote. If the publication cutoff is May 31 too, the June filing comes too late, and the market settles NO. If the creator allows, say, a week for the disclosure, the filing lands inside the window, the witnesses see it, and the market settles YES. Either way, a trader knows which question they're betting on before they bet, and no note posted afterward can change it, since the rule can't be edited once the market exists.

There's a cost to this, and I want to be upfront about it. A check reads what a page shows; it can't read a filing the way a lawyer would, so it can confirm that a filing of a certain kind appeared, but not what its prose says about when the sale happened. A creator has to choose a record with something a machine can check, such as a form type on a filing list or a date in a structured field, and some questions won't have one. For those, Predicant's answer is INVALID rather than an argument.

### 5.9 What INVALID pays

When a market settles INVALID, nobody wins. Each YES token redeems for the market's own YES price, averaged over the hours before trading ended, and each NO token for the rest, so a complete set still redeems for exactly 1.

The first version paid 0.5 for every token, as Augur does [12]. That turned out to be a bribe. At 95% YES a NO token costs 0.05 and paid 0.50 on INVALID, so anyone who could stall two witnesses, or knock a source offline, made ten times their money on cheap tokens. Paying the closing price takes that away: holders get back about what their position was worth when trading ended. That doesn't make INVALID worthless to everyone—someone who expects their position to lose would still rather be paid the closing price—but it no longer pays ten to one on cheap tokens.

The price is a time average for the same reason. Each batch folds in the price that held since the one before, weighted by how long it held, with a one-hour time constant, so a price has to hold for about an hour to count fully and a spike in the last batch moves the average by a few seconds' worth. Only time before the end of trading counts. Markets opened before this rule keep paying half, so nobody's terms changed mid-market.

It also changes what a price means, for the better. If INVALID pays about the price p, a YES token is worth P(YES) + p · P(INVALID). Setting that equal to p gives p = P(YES) ÷ (1 − P(INVALID)): the chance of YES if the market resolves at all. The app still labels it a market price and spells out the INVALID payout under it.

Solvency doesn't change either. With Y YES and N NO tokens outstanding, p · Y + (1 − p) · N is never more than the larger of the two, which the vault already has to hold for a YES or NO result.

![A bar split into P(YES) 0.60, P(INVALID) 0.10 and P(NO) 0.30. A bracket covers all of YES and two thirds of INVALID: when INVALID pays the price itself, a YES token is worth 0.60 ÷ 0.90 ≈ 0.667, the chance of YES if the market resolves.](figures/fig-invalid.svg)
*Figure 8. What a price means here. INVALID pays each token about its closing price, so a YES price settles at the chance of YES if the market resolves.*

## 6. Security and economic analysis

### The threat model

I assume attackers can trade, create markets, run keepers, register witnesses (as many as they can afford to stake), watch every landed transaction, and hold positions elsewhere that Predicant can't see. I don't assume they can forge signatures or break Solana's consensus.

An attacker's reward isn't bounded by any one market's vault [12]. So the question for each attack is whether its full cost exceeds its full benefit, and where the protocol can't answer that, it should say so to the people trading.

### What the witness panel does and doesn't secure

It helps to separate three questions that are easy to blur together: what the program verifies, when the result matches what actually happened, and when the market settles on time.

What the program verifies is narrow, and it holds no matter what. Every reading in a claim or a challenge was signed by a witness the market lists, about the market's own URL and check, fetched inside the window the rule allows, and no witness is counted twice. A claim has n − f of them, and a challenge has f + 1.

Whether the result matches the event depends on two assumptions: at most f of the witnesses are faulty, and the sources show the truth. If both hold, a false claim can't even be assembled, since its n − f readings would include at least f + 1 honest witnesses, and honest witnesses only sign what the page showed. Listing several sources weakens the second assumption: when every source must agree, one wrong source can't settle a market by itself, and when any one is enough, one wrong source can still be contradicted by the others.

Whether the market settles on time depends on liveness, which signatures can't guarantee. Enough witnesses have to be online, the sources have to be reachable, somebody has to post the evidence, and a challenger's transaction has to land inside the challenge window. When any of that fails, the market doesn't guess. It waits out its deadline and settles INVALID.

| What happens | What the program verifies | Does the result match the event? | Does it settle on time? |
|---|---|---|---|
| **Agreement:** n − f readings of one result, no challenge | Signatures, listed witnesses, the window for each reading | Yes, if at most f witnesses are faulty and the sources are right | After the challenge window |
| **Disagreement:** f + 1 opposite readings in the challenge window | The same, for both sets | Settles INVALID: the panel couldn't agree, so nobody picks | At the end of the challenge window |
| **Missing data:** too few readings, or too few sources, by the deadline | That nothing valid arrived in time | INVALID, by design | After the grace period |
| **Late evidence:** readings fetched or posted outside the rule's windows | Rejects them | Counts as missing, unless timely evidence also exists | After the grace period |

Price markets follow the same pattern with Pyth in the witnesses' place: three verified readings settle on their median, and a reading that never arrives makes the market INVALID once its grace period is over.

More than f colluding witnesses can post a false claim or void a market. Because each false reading carries its own second, none of them signs two conflicting statements, so none of them can be slashed. The release-gate tests confirm the arithmetic for every configuration from 1-of-1 to 4-of-5: a false claim stands exactly when at least n − f witnesses sign it, and a false challenge voids a true claim exactly when f + 1 sign it.

That's why stake in Predicant is a cost of entry, not insurance. It makes registering many keys expensive and pays for proven equivocation, but no stake-to-exposure ratio makes collusion unprofitable [22]. The real protections are visibility and independence.

Still, a market shouldn't hold far more than the people who decide it have put up. When a web market opens, the program caps the money it can hold at 20 times the stake of its cheapest quorum—the `threshold` least-staked listed witnesses that can still sign—valued at Pyth's SOL/USD price less its confidence, with a unit of collateral counted as a dollar. Three witnesses with 0.5 SOL each at $70 put up $105, so their market can hold $2,100. A creator who asked for more gets the cap; one whose liquidity alone would fill it can't open the market at all. It's an honesty device. Until a lie about a web page can be proved on-chain, slashing only catches a witness that signs both answers, so a quorum that tells one consistent false story loses nothing, and the cap doesn't change that. What it does is keep the prize within sight of the stake, so nobody can hand a $105 panel a million-dollar vault. Twenty is a judgment call: one times would make every market too small to be useful with the stakes witnesses hold today, while twenty still rules out markets where the stake is a rounding error and leaves the rest of the deterrent to a witness's reputation and the fees it would stop earning. The same stake backs every market a witness is listed in, so the cap limits each market and doesn't reserve anything. Delegation, letting other people stake behind a witness they trust, is planned, so that caps can grow without one operator holding all of it.

Independence has to be counted against both thresholds, not just one. An operator who runs n − f of a market's witnesses can post a false claim by themselves. An operator who runs f + 1 can't choose the outcome, but can void any market (by signing the opposite of a true claim) or stall it (by not signing at all) until it settles INVALID, which costs everyone the trade they wanted even though nobody profits from it. Every market page shows its witnesses, their operators, their servers and f, and the app warns at both levels: when one operator or one server could decide a market, and when it could void or stall one. On devnet today all of the demo witnesses share one operator, and the app says so.

### The measurement, not the oracle

A witness that reports a page faithfully can still report something an attacker changed at the source.

Dai, Jia and Yu found that after Polymarket launched five-minute Bitcoin contracts, order flow on Binance spiked at the settlement instant and then reversed, and that the effect largely disappeared in longer contracts [30]. Pyth's own white paper names exchange manipulation as a risk that publisher diversity can reduce but not remove [27]. That's why a Predicant price market doesn't settle on one print: it takes the median of three readings spread across the minute after close, so a manipulator has to hold a distorted price through two of them rather than spike it for a second. The volume minimum works on the same problem from the other side, by keeping thin tokens out entirely. Neither one measures what an attack would cost. That depends on how deep the order books behind the feed are at the moment of each reading, which the program can't see, so the $50 million is an eligibility screen and nothing more. Large tokens such as SOL and bitcoin trade far more than that, which makes them the natural subjects for price markets. Together these raise the cost of an attack; they don't rule one out, and the app says so on every price market.

The same logic applies to web markets and anyone who can edit the source page, or influence the event itself. Chakraborty and Das showed that when the people who decide an outcome can also trade on it, markets can settle into collusive, uninformative equilibria [31].

### Prices that someone wants to move

The evidence on price manipulation points both ways. In Hanson, Oprea and Porter's laboratory market, other traders countered a manipulator and prices stayed accurate [32]; in Deck, Lin and Porter's, well-funded manipulators paid to mislead observers destroyed the market's ability to aggregate information [33]. Rhode and Strumpf found that attacks on historical election markets faded quickly [34], while a randomized experiment on Manifold found shocks still visible after 60 days [35].

None of those studies used an LMSR on Solana, so the app shows each market's depth next to its price and leaves the interpretation to the trader.

### Front-running on Solana

Solana has no universal public mempool, but a landed order is public, and a batch collects orders for a couple of seconds before it clears. Batching removes the advantage of being slightly faster; it doesn't remove the advantage of knowing about an order.

So I measured it. The release-gate tests replay sandwich attacks against the compiled program in LiteSVM, a local Solana virtual machine, and compare each victim's execution with the same order and no attacker, across 216 settings per attack shape (three liquidity levels, three fee rates, two order sizes, four slippage limits and three attacker sizes):

- A worked example of the classic three-batch sandwich, computed from the LMSR formulas by hand, reproduces in the real program to within three base units.
- With a 0.5% slippage limit, none of the fixed-size sandwiches was profitable. The attacker broke the victim's limit, the victim was refunded, and the attacker paid for its own round trip.
- An attacker who sees a landed order and sizes its own to the victim's limit captures nearly the whole slippage allowance: up to 0.5% at a 0.5% limit, 2% at 2% and 5% at 5%. With no limit at all, it took up to 91% of what the victim would have paid alone.
- Every one of the 720 arrival orders of a six-order batch cleared identically (LiteSVM). That's the order-invariance claim, and it holds within a batch. Which orders make it into a batch is a separate matter: the cap of 32 admits orders as they arrive, and a later order goes to the next batch.

In other words, a trader's own limit is what protects them, so Predicant's app and SDK default to a 2% slippage limit, show the cost before you sign, and refuse buy limits far above what the shares could cost. Commit-reveal or encrypted orders would hide the information itself, at the price of extra latency and new ways to censor, and they're on the list for later.

### Griefing

Some attacks don't profit; they just waste other people's time.

Filling a batch's 32 places costs 32 placement fees, which are burned. Contradicting a claim requires f + 1 listed witnesses, so a single faulty witness can't void a market unless f = 0, and the app marks every market with f = 0 as serious. A witness can't be tied up beyond the horizon it chose.

One griefing path remains in clearing, and it's documented. A batch built so that trimming one side keeps hurting the other can exhaust the search's 26 evaluations; the program then keeps the best valid set it has seen, and if it hasn't seen one, it refunds the whole batch, as section 5.3 describes. Building such a batch costs the attacker a placement fee per order, the same as stuffing it.

### Timing

To choose the length of the challenge window I measured the round trip it has to cover, on the real network this time rather than in LiteSVM. A witness on a home connection fetched, checked and signed real MLB, ESPN, Treasury and NOAA data in 43 to 303 ms at the median (2.2 seconds at worst), and a transaction on Solana devnet confirmed in about 1.4 seconds and was final about 150 ms later. A full challenge round trip is therefore on the order of five to ten seconds, while the minimum challenge window for web markets is 600 slots—about two minutes at 200 ms a slot. That margin was measured on a quiet network, and I'd like to remeasure it under congestion.

## 7. Implementation

Predicant is a Solana program plus optional, replaceable pieces around it. The program holds every rule and every token; everything else only reads the chain or builds transactions for people to sign.

- The program is written in Rust with Anchor. Its clearing code is a pure module shared with the SDK and the gateway, so a quote is computed by the same code that will clear the order.
- The SDK and CLI expose every action, each with JSON output. The CLI includes a keeper that clears batches, delivers fills, posts evidence, challenges, pays witnesses and settles, and earns the clearing share and bounties for it. Anyone can run one, and if nobody does, users can do each step themselves. Not every step pays for itself, though: a batch that is refunded earns no clearing reward, so a market that everyone walks away from can sit unsettled until someone pays the fees to finish it.
- The witness service fetches only HTTPS on port 443 from public addresses, pins the resolved address, follows no redirects, sends no cookies, reads at most 2 MB, and never signs twice for one URL, check and second. One process can serve several keys, and when a source blocks a server's address it can retry through a Cloudflare WARP route.
- The gateway indexes markets and events; serves REST, a WebSocket stream, an OpenAPI document and an MCP endpoint for AI agents; builds unsigned transactions; and reports pilot statistics that separate our own demo activity from everyone else's. MongoDB is only a cache, rebuilt from the chain.
- The web app reads Solana directly when no gateway answers. Every market page shows who and what it trusts, the evidence (with a button that re-verifies every signature in your browser), worked examples of how it settles YES, NO and INVALID, and plain-language warnings.
- Agent mandates let you give an AI agent a trading budget without handing over your wallet: a Swig smart wallet owned by a passkey limits the agent to Predicant, to a collateral budget and to a time window, all enforced on-chain.
- For agents, `verify_market` (an MCP tool, a REST endpoint and `predicant verify`) recomputes a market's identity from its on-chain rule and separates authoritative fields from creator-written text. The site publishes `/llms.txt`, `/skill.md` and `/.well-known/mcp.json`, and the repository includes agent skills and a reference agent that finds, verifies, prices and trades within a budget.
- The app is a complete product around the protocol: templates for creating markets, a Portfolio that charts gains and losses over time with win rate, best and worst markets, fees and redemptions, and fourteen non-transferable badges, minted by a separate program from what people did on-chain, that reward trying more of the platform.

Testing runs against the compiled program in LiteSVM: lifecycle tests, web-proof tests, release-gate tests and an adversarial simulator that uses the program's own clearing code. Every number in section 6 can be reproduced from the repository. The LiteSVM figures (the sandwich grids, the 720 arrival orders and the compute budget of the worst batch) come from `crates/predicant-sdk/tests/gates.rs` at commit `06101d9`: run `anchor build`, then `cargo test -p predicant-sdk --test gates -- --nocapture`, which prints each table, with the grid's parameters at the top of the file. The timings are devnet measurements from the witness service and the web app's finality timer, and they'll vary with the network and the connection. The release gates found two clearing bugs that are now fixed—a full batch could run out of the program's heap memory before it cleared, and an oversized order could push a smaller one out of its group. The program is unaudited, and devnet is where it belongs until it has been reviewed and its upgrade authority removed.

## 8. How it compares

The table compares settlement and privileges, the parts this paper is about. Each row is a simplification, and the references have the details.

| | Who decides the outcome | Privileged keys | When the evidence fails |
|---|---|---|---|
| **Predicant** | Code checks the median of three Pyth readings (for tokens the program pairs with their feed and that trade at least $50M a day), or an agreement of up to three listed sources, each read by n − f signed witnesses; f + 1 opposite readings on any source force INVALID | No market-level override; the devnet program is still upgradeable until review | INVALID, each token at its averaged closing price |
| **Polymarket** | UMA's optimistic oracle; disputes go to a vote of UMA token holders | Operated by a company that also posts rule clarifications [3] | Whatever the vote decides [2] |
| **Augur** | REP reporters, escalating dispute bonds and forking [12] | REP holders, collectively | Invalid pays equal value to every outcome |
| **PREDICT pm-AMM** | The market's authority, after expiry [36] | A single-key upgrade authority, per its guide | Vault markets can be voided after a grace period |
| **World** | Chainlink data, posted on-chain through World's protocol authority; event markets finalize after a dispute window [47] | World's protocol authority [47] | Cancelled events pay both sides a fixed share |
| **Other oracle-resolved markets** | A price feed, such as Chainlink or Pyth | Varies | Varies |

## 9. Limitations and what's next

The biggest limitation is the one I've repeated throughout: the witness panel is only as independent as the people running it, and on devnet there's one operator. The same goes for sources, whose independence is the creator's claim rather than something the protocol can check; showing every source and its record is the protocol's whole answer to that. The most useful thing anyone could do for this project right now is run a witness of their own.

I'd also like to recruit people who aren't me to create and trade markets, and then publish the numbers from that pilot—including the ones that don't flatter the design. These are the ones I plan to report:

- how many independent witness operators there are, and how many markets have a panel where no single operator reaches f + 1;
- the INVALID rate, broken down by cause (missing data, disagreement, late evidence);
- how long a challenge takes to land on-chain once the opposite readings exist;
- the time from close to payout, for price markets and for web markets;
- witness uptime and failed fetches, by source.

The volume minimum depends on a third-party data source and on the witnesses who read it. If both sources misreported a token's volume, or a market's panel colluded, a thin token could qualify. The feed table limits what that buys an attacker, since only the feeds the program lists can be used at all. Measuring volume on-chain, from the exchanges that trade on Solana itself, would remove that dependency, and it's something I'd like to build.

A few parts of the design are still rough, and an outside review pointed at most of them. Settlement should have a budget set when a market opens, paying for each step toward payout (evidence, challenges, refunded batches, settling) so that finishing a market never depends on someone's goodwill. The INVALID price is averaged batch by batch, so the same price history can average out a little differently depending on how often batches clear; a fixed window would remove that. In a web market with several sources, the first source posted decides whether the claim being built is YES or NO, and the others can only add to it; that should be an explicit rule with a table for partial, conflicting and late evidence, not a side effect of arrival order. And creators should be able to see what a market cost and earned them—fees, the market maker's loss, keeper and witness spending, and how long their money was tied up—before anyone treats market-making here as a business.

A web market's cap counts collateral at a dollar a unit. That's true of USDC on mainnet and the test pUSDC on devnet, but a market in some other token is capped as if each unit were a dollar.

A witness's signed fetch time is its own assertion. TLS-provenance systems such as DECO can prove that bytes came from a particular server [11], which would be a stronger kind of evidence, though DECO assumes the server is honest and isn't an on-chain verifier today. That's the most promising direction I see for web evidence.

Some questions can't be settled by any source. Self-resolving markets pay against a later reference forecast instead of an observed outcome [37]; that's a different product, and an interesting one, but it doesn't make a witness panel truthful.

An interface can choose what to promote, but the protocol is open, and someone else can list anything. Predicant's reference app follows a published market policy and hides markets with serious warnings behind a "show all" button, which is all a frontend can do.

Legal status depends on jurisdiction and on what each participant does. The frontend, creators, witnesses, liquidity providers and traders are all in different positions, and regulators have treated some prediction markets as swaps that require registration [38]. That's a question for counsel before any real-money deployment, and this paper doesn't try to answer it.

The last limitation is the upgrade authority. No key can override a market, but during the hackathon the devnet program itself can be upgraded, which is how the fixes described here got deployed, and whoever holds that key could in principle change the rules for every market at once. The plan has three steps. First, an independent review of the program. Second, a verifiable build, so that anyone can check that the code running on-chain was compiled from the published source. That one's done: both devnet programs are reproducible builds of the repository, a daily check compares them, and `SECURITY.md` shows how to check it yourself. Third, removing the upgrade authority, after which nobody—including me—can change the program.

Immutability has a cost of its own: a bug found afterward can't be patched. The way out is migration, not repair. A fixed version would be deployed as a new program, interfaces would point new markets at it, and markets on the old program would run to settlement under the rules they were created with, since those rules are what their traders agreed to.

## Where this goes

Prediction markets are already good at gathering what people believe. What they still lack is a settlement layer that a large enough bet can't buy, and I think the way to build one is to keep shrinking what has to be trusted, then show traders exactly what remains.

Predicant is open source and running on Solana devnet. Here are a few ways to get involved: run a witness, create a market on a source you know well, point an AI agent at the MCP endpoint, or read the code and tell me where it's wrong.

What would you want a market like this to settle?

## Reference Implementation

The reference implementation of Predicant is open source at [github.com/metavert-io/predicant](https://github.com/metavert-io/predicant): the Solana program, the Rust SDK and CLI, the gateway, the witness service and the web app this paper is published in.

## References

1. Danny Park. "Polymarket says governance attack by UMA whale to hijack a bet's resolution is 'unprecedented'." *The Block*, 26 March 2025. https://www.theblock.co/post/348171/polymarket-says-governance-attack-by-uma-whale-to-hijack-a-bets-resolution-is-unprecedented
2. Zoltan Vardai. "Polymarket Trump-Ukraine bet: whale governance attack." *Cointelegraph*, 26 March 2025. https://cointelegraph.com/news/polymarket-trump-ukraine-bet-whale-governance-attack (the vote-share figure is a researcher's claim reported there).
3. Timmy Shen. "Polymarket faces backlash over Strategy bitcoin sale market." *The Block*, 2 June 2026. https://www.theblock.co/news/ecosystems/2026-06-02-polymarket-faces-backlash-strategy-bitcoin-sale-403312 ; and "Polymarket upholds No outcome on Strategy bitcoin sale market," 4 June 2026. https://www.theblock.co/news/ecosystems/2026-06-04-polymarket-upholds-no-outcome-strategy-bitcoin-sale-market-403600
4. Shaurya Malwa. "How a Solana feature designed for convenience let an attacker drain $270 million from Drift." *CoinDesk*, 2 April 2026. https://www.coindesk.com/tech/2026/04/02/how-a-solana-feature-designed-for-convenience-let-an-attacker-drain-usd270-million-from-drift ; Olivier Acuna. "Drift outlines a recovery plan for users after $295 million DPRK-linked exploit." *CoinDesk*, 5 May 2026. https://www.coindesk.com/business/2026/05/05/drift-outlines-a-recovery-plan-for-users-after-usd295-million-dprk-linked-exploit
5. Anna-Sophie Hochgürtel and Horst Eidenmüller. "The Illusion of Justice: Dispute Resolution on Polymarket." *Oxford Business Law Blog*, 19 November 2026. https://blogs.law.ox.ac.uk/oblb/blog-post/2026/11/illusion-justice-dispute-resolution-polymarket
6. Tanya Chepkova. "Polymarket's arbitration model faces conflict-of-interest questions." *Finance Magnates*, 18 May 2026, reporting a *Wall Street Journal* investigation of 17 May 2026. https://financemagnates.com/fintech/polymarkets-arbitration-model-faces-conflict-of-interest-questions
7. Jon Radoff. "The Permissionless Metaverse." Substack (meditations.metavert.io), 11 April 2021. https://meditations.metavert.io/p/the-permissionless-metaverse-658872a35da4
8. Jon Radoff. "Blockchain Games: Myths and Realities." Substack (meditations.metavert.io), 9 February 2022. https://meditations.metavert.io/p/blockchain-games-myths-and-realities-fe45bc05942b
9. Charles F. Manski. "Interpreting the Predictions of Prediction Markets." NBER Working Paper 10359, 2004; *Economics Letters* 91(3):425–429, 2006. https://doi.org/10.1016/j.econlet.2006.01.004
10. Justin Wolfers and Eric Zitzewitz. "Interpreting Prediction Market Prices as Probabilities." NBER Working Paper 12200, 2006. https://doi.org/10.3386/w12200
11. Fan Zhang, Sai Krishna Deepak Maram, Harjasleen Malvai, Steven Goldfeder and Ari Juels. "DECO: Liberating Web Data Using Decentralized Oracles for TLS." *ACM CCS 2020*, pp. 1919–1938. https://doi.org/10.1145/3372297.3417239
12. Jack Peterson, Joseph Krug, Micah Zoltu, Austin K. Williams and Stephanie Alexander. "Augur: a Decentralized Oracle and Prediction Market Platform (v2.0)." Forecast Foundation, 2020. arXiv:1501.01042. https://arxiv.org/abs/1501.01042
13. Scott Rose, Oliver Borchert, Stu Mitchell and Sean Connelly. *Zero Trust Architecture*. NIST Special Publication 800-207, August 2020. https://doi.org/10.6028/NIST.SP.800-207
14. Paul W. Rhode and Koleman S. Strumpf. "Historical Presidential Betting Markets." *Journal of Economic Perspectives* 18(2):127–141, 2004. https://doi.org/10.1257/0895330041371277
15. Anthony M. Diercks, Jared Dean Katz and Jonathan H. Wright. "Kalshi and the Rise of Macro Markets." Finance and Economics Discussion Series 2026-010, Federal Reserve Board, 2026 (working paper). https://doi.org/10.17016/FEDS.2026.010
16. Robin Hanson. "Combinatorial Information Market Design." *Information Systems Frontiers* 5(1):107–119, 2003. https://doi.org/10.1023/A:1022058209073
17. Robin Hanson. "Logarithmic Market Scoring Rules for Modular Combinatorial Information Aggregation." *The Journal of Prediction Markets* 1(1):3–15, 2007. https://doi.org/10.5750/jpm.v1i1.417
18. Ciamac Moallemi and Dan Robinson. "pm-AMM: A Uniform AMM for Prediction Markets." Paradigm research post, 5 November 2024 (not peer reviewed). https://www.paradigm.xyz/2024/11/pm-amm
19. Ciamac C. Moallemi, Dan Robinson and Brian Zhu. "Uniform-Loss Automated Market Making for Prediction Markets (Extended Abstract)." *AFT 2026*, LIPIcs 395, 14:1–14:3. https://doi.org/10.4230/LIPIcs.AFT.2026.14
20. Eric Budish, Peter Cramton and John Shim. "The High-Frequency Trading Arms Race: Frequent Batch Auctions as a Market Design Response." *Quarterly Journal of Economics* 130(4):1547–1621, 2015. https://doi.org/10.1093/qje/qjv027
21. Geoffrey Ramseyer, Ashish Goel and David Mazières. "SPEEDEX: A Scalable, Parallelizable, and Economically Efficient Decentralized EXchange." *USENIX NSDI '23*, pp. 849–875. https://www.usenix.org/conference/nsdi23/presentation/ramseyer
22. Jiayu Liu, Sen Yang, Xueyuan Zhao, Kartik Nayak and Fan Zhang. "The Oracle Is Not Enough: Secure Settlement for Prediction Markets." arXiv:2611.31866, 2026 (preprint). https://arxiv.org/abs/2611.31866
23. Leslie Lamport, Robert Shostak and Marshall Pease. "The Byzantine Generals Problem." *ACM Transactions on Programming Languages and Systems* 4(3):382–401, 1982. https://doi.org/10.1145/357172.357176
24. Miguel Castro and Barbara Liskov. "Practical Byzantine Fault Tolerance." *OSDI '99*, USENIX, 1999. https://www.usenix.org/conference/osdi-99/practical-byzantine-fault-tolerance
25. John R. Douceur. "The Sybil Attack." *IPTPS 2002*, LNCS 2429, pp. 251–260. https://doi.org/10.1007/3-540-45748-8_24
26. Anatoly Yakovenko. "Solana: A new architecture for a high performance blockchain v0.8.14." Solana Labs, 2018. https://github.com/solana-labs/whitepaper/blob/master/solana-whitepaper-en.pdf
27. Pyth Data Association. "Pyth Network: A First-Party Financial Oracle." Version 2.0, 28 September 2023. https://pyth.network/whitepaper
28. Pyth Network. "Use Prices on Solana and SVM Chains" (pull integration) and `pyth-solana-receiver-sdk` 2.0.0 documentation, accessed 2 December 2026. https://docs.pyth.network/price-feeds/core/use-real-time-data/pull-integration/solana
29. Certicom Research. "SEC 2: Recommended Elliptic Curve Domain Parameters" (secp256k1). Version 2.0, 2010. https://www.secg.org/sec2-v2.pdf
30. David Dai, Ruizhe Jia and Shihao Yu. "Settlement Manipulation in Prediction Markets." arXiv:2606.31675, 2026 (preprint). https://arxiv.org/abs/2606.31675
31. Mithun Chakraborty and Sanmay Das. "Trading on a Rigged Game: Outcome Manipulation in Prediction Markets." *IJCAI-16*, pp. 158–163. https://www.ijcai.org/Abstract/16/030
32. Robin Hanson, Ryan Oprea and David Porter. "Information Aggregation and Manipulation in an Experimental Market." *Journal of Economic Behavior & Organization* 60(4):449–459, 2006. https://doi.org/10.1016/j.jebo.2004.09.011
33. Cary Deck, Shengle Lin and David Porter. "Affecting Policy by Manipulating Prediction Markets: Experimental Evidence." *Journal of Economic Behavior & Organization* 85:48–62, 2013. https://doi.org/10.1016/j.jebo.2012.10.017
34. Paul W. Rhode and Koleman S. Strumpf. "Manipulating Political Stock Markets: A Field Experiment and a Century of Observational Data." Preliminary draft, February 2006. https://conference.nber.org/confer/2006/daes06/rhode.pdf
35. Itzhak Rasooly and Roberto Rozzi. "How Manipulable Are Prediction Markets?" arXiv:2503.03312, 2025 (preprint). https://arxiv.org/abs/2503.03312
36. sparkfun-labs. "pm-amm" repository (PREDICT Spark), commit d5b407b6, 15 October 2026. https://github.com/sparkfun-labs/pm-amm
37. Siddarth Srinivasan, Ezra Karger and Yiling Chen. "Self-Resolving Prediction Markets for Unverifiable Outcomes." *EC '25*, pp. 547–573. https://doi.org/10.1145/3736252.3742593
38. U.S. Commodity Futures Trading Commission. *In the Matter of Blockratize, Inc. d/b/a Polymarket.com*, CFTC Docket No. 22-09, settled order, 3 January 2022. https://www.cftc.gov/PressRoom/PressReleases/8478-22
39. Michael C. Jensen and William H. Meckling. "Theory of the Firm: Managerial Behavior, Agency Costs and Ownership Structure." *Journal of Financial Economics* 3(4), 1976, pp. 305–360. https://doi.org/10.1016/0304-405X(76)90026-X
40. Terrence Hendershott, Charles M. Jones and Albert J. Menkveld. "Does Algorithmic Trading Improve Liquidity?" *Journal of Finance* 66(1), 2011, pp. 1–33. https://doi.org/10.1111/j.1540-6261.2010.01624.x
41. Qingchuan Yang, Simon Mahns, Sida Li, Anri Gu, Jibang Wu and Haifeng Xu. "LLM-as-a-Prophet: Understanding Predictive Intelligence with Prophet Arena." *ICLR 2026*; arXiv:2510.17638. https://arxiv.org/abs/2510.17638
42. Kai Greshake, Sahar Abdelnabi, Shailesh Mishra, Christoph Endres, Thorsten Holz and Mario Fritz. "Not What You've Signed Up For: Compromising Real-World LLM-Integrated Applications with Indirect Prompt Injection." *AISec '23*, pp. 79–90. https://doi.org/10.1145/3605764.3623985
43. OWASP. "LLM01:2025 Prompt Injection." *OWASP Top 10 for LLM Applications 2025*. https://genai.owasp.org/llmrisk/llm01-prompt-injection/
44. Model Context Protocol. *Specification*, revision 2026-07-28. https://modelcontextprotocol.io/specification/latest
45. Tobin South, Samuele Marro, Thomas Hardjono, Robert Mahari, Cedric Deslandes Whitney, Dazza Greenwood, Alan Chan and Alex Pentland. "Authenticated Delegation and Authorized AI Agents." arXiv:2501.09674, 2025 (preprint). https://arxiv.org/abs/2501.09674
46. Nick Szabo. "Formalizing and Securing Relationships on Public Networks." *First Monday* 2(9), 1997. https://firstmonday.org/ojs/index.php/fm/article/view/548
47. World. "Market Resolution" and "Market Types." World developer documentation, accessed 7 December 2026. https://docs.world.xyz/concepts/market-resolution
48. "World XYZ Opens Solana Prediction Market to 1M-Person Waitlist, With Chainlink Powering Resolution." *The Defiant*, September 2026. https://thedefiant.io/news/markets/world-xyz-opens-solana-prediction-market-to-1m-person-waitlist-with-chainlink-powering-resolution

## Notes

¹ Lamport tells the story behind the name on his own publications page: he wanted a nationality for the generals that would offend no one, first chose Albania (then so closed off that he doubted any Albanians would object), and switched to the Byzantine generals after a colleague, Jack Goldberg, pointed out that there were Albanians outside Albania. See [Lamport's note on the paper](https://lamport.azurewebsites.net/pubs/pubs.html#byz).

## Legal Notices

### Legal Disclaimer

#### Experimental Project; No Real-Value Transactions

This project is an experimental blockchain-based prediction market developed for educational, research, demonstration and hackathon purposes. The application operates exclusively on the Solana Devnet network and uses test SOL obtained through publicly available faucet mechanisms, together with a test USDC token (pUSDC) issued by the project's own devnet faucet.

Devnet SOL and the devnet test USDC token are test network assets that are not intended to have monetary or investment value, are not redeemable for fiat currency or mainnet digital assets, and do not represent an ownership interest, financial instrument or claim against any person or entity.

All predictions, wagers, balances, market positions, transactions and settlement activities within the application are simulated activities conducted using test network assets. They are not intended to constitute actual financial transactions, commercial wagering, investment activity or monetary betting.

The project does not accept deposits of real currency or economically valuable digital assets, facilitate withdrawals of real assets, or provide mechanisms for converting test network balances into assets with monetary value.

#### No Offer or Solicitation

Nothing in this white paper, the application, or any associated communications constitutes an offer, solicitation, recommendation or invitation to purchase, sell, subscribe for, or otherwise transact in any security, commodity, derivative, financial instrument, cryptocurrency or other investment product.

The project is not represented as a registered securities exchange, derivatives exchange, designated contract market, broker-dealer, investment adviser, money services business, money transmitter, gambling operator or licensed gaming establishment.

The application is not intended to provide financial, investment, gambling, legal, tax or other professional advice.

#### Gambling and Financial Regulatory Considerations

The application is designed as a simulated prediction market operating exclusively with non-redeemable test network assets. It is not intended to facilitate real-money gambling, wagering or financial trading.

No representation is made that the project's architecture, functionality or future development would qualify for any particular regulatory exemption or authorization under applicable laws in the United States, Canada or any other jurisdiction.

Any future introduction of mainnet assets, real-value transactions, cash prizes, redeemable tokens, liquidity incentives or other economically valuable rewards would constitute a material change in the nature of the project and may require additional legal, regulatory and compliance assessments before implementation.

#### No Warranties

The project and all associated software, smart contracts, interfaces, documentation and services are provided on an "AS IS" and "AS AVAILABLE" basis, without warranties of any kind, whether express, implied or statutory.

No representation or warranty is made regarding the accuracy, reliability, availability, security or uninterrupted operation of the application, smart contracts, market data, oracle systems or settlement mechanisms.

Blockchain software may contain vulnerabilities, bugs, errors or other defects. Users should not rely on the application for financial, commercial or other consequential purposes.

#### Forward-Looking Statements

This white paper may contain forward-looking statements concerning the project's proposed functionality, development roadmap, technical architecture, potential integrations, future features, ecosystem participation, adoption, partnerships and other anticipated developments.

Forward-looking statements are based on assumptions, expectations and estimates as of the date of publication and are subject to significant uncertainties and risks. Actual development, implementation and outcomes may differ materially from those expressed or implied in such statements.

These statements are not guarantees of future performance, delivery, adoption or results. Technical, regulatory, commercial, operational and other circumstances may change, and proposed features or milestones may be modified, delayed, abandoned or never implemented.

The project expressly disclaims any obligation to update or revise forward-looking statements, except where required by applicable law.

#### No Reliance

This white paper is provided for informational and demonstrative purposes only. It should not be relied upon as the basis for any investment, financial, legal, tax or commercial decision.

Participation in the application is voluntary. Users are responsible for understanding the experimental nature of the project and the limitations of blockchain test networks.

#### Jurisdictional Notice

The project is not intended to be offered as a commercial gambling, wagering, investment or financial service in any jurisdiction. Access to the application does not imply that any future commercial version of the project would be lawful or authorized in a user's jurisdiction.

The project may modify, restrict or discontinue access to the application where necessary or appropriate.

By accessing or interacting with the application, users acknowledge that they are participating in an experimental devnet demonstration and that all associated balances and activities have no intended real-world monetary value.
