# How Predicant works

Predicant is a Solana program plus optional, replaceable off-chain pieces. The
program holds every rule and every token; everything else only reads the chain
or builds transactions for people to sign.

```
           people, bots, AI agents
             │        │          │
     web app (static) │      MCP / REST / WebSocket
             │        │          │
             │   predicant CLI   predicant-gateway (anyone can run one;
             │   keeper, mm bot     MongoDB is only a cache)
             │        │          │
             └────────┴────┬─────┘
                     Solana RPC
                           │
          ┌────────────────┴────────────────┐
          │      Predicant program           │
          │  markets · batches · LMSR ·      │
          │  settlement · witness registry   │
          └───────┬───────────────┬─────────┘
                  │               │
         Pyth receiver       SPL Token programs
       (verified prices)   (collateral, YES/NO tokens)

   witnesses (anyone can run one): fetch a public URL, apply the
   market's check, sign what they saw; keepers post the signatures
```

## Markets

A market is created from two things:

- **The event** (`EventSpec`): a rule and a close time. Its SHA-256 hash is the
  **event id**. Two markets on the same event share an id, whoever created them,
  so clients and other venues can tell they are the same question.
- **Parameters** chosen by the creator: liquidity `b`, opening price, fee
  rate, batch length (≥ 5 slots), challenge window, keeper bounty, an optional
  vault cap, and for web markets a witness fee; plus a placement fee per order
  (at least 0.01 of a six-decimal token) and a clearing reward with its reserve.

The rule can't change after creation, and the plain-English description is
generated from it, never typed by a person, so the words can't say something
the rule doesn't do.

| Rule | Decided by |
|---|---|
| `PythPrice` | A token that trades on Solana (its mint), priced by a Pyth feed. Three questions about the price at close: above/below a level, a move of at least ±X% from the opening price, or within a range [low, high). Decided by the median of three Pyth readings, each the feed's first update at or after close, close + 30 s and close + 60 s, verified on-chain by the Pyth receiver program. A reading whose previous update was before its time is final at once; otherwise an earlier update can replace it during that reading's own challenge window, which never restarts. The feed must be paired with the mint in the program's `PRICE_FEEDS` table. Readings with a wide confidence band are refused. Before opening, the market's witnesses must show the token trades at least $50M a day and that its price agrees with Pyth (see below). |
| `WebProof` | Public web data (JSON or page text) from 1–3 listed sources, each with its own check, read by the market's listed witnesses: n witnesses tolerating f faulty ones (n ≥ 3f + 1). A claim needs n − f signed readings on each of `sources_needed` sources (posted source by source; the challenge window starts once enough agree); f + 1 opposite readings on any listed source in the challenge window settle INVALID (see below for what each mode accepts). The creator vouches for the sources' independence; the market shows every source, its check and its on-chain record. |
| `TokenBalance` | Retired for good: anyone can send tokens into an account, so a bundle can stage a balance around the reading. Kept in the enum only so existing markets still settle. |
| `TokenSupply` | Retired for new markets: whoever controls the mint can stage the supply around the reading inside one bundle. |
| `Question` | Retired: markets decided by votes. Existing ones settle INVALID. |

Outcome tokens are Token-2022 mints owned by the market, with on-chain metadata
naming the event id. Collateral is chosen by the market's creator: any classic SPL token mint (USDC on mainnet,
a test mint on devnet). `create_market` refuses Token-2022 collateral (`UnsupportedCollateral`): its
extensions (a permanent delegate, transfer fees, transfer hooks, default-frozen accounts) could move money
out of a market's vault, deliver less than the market recorded, or block payouts. A classic mint can still
have a freeze authority, as USDC and USDT do; the issuer could then freeze a market's accounts and stop
payouts. The program allows it, and the SDK and the app say so (`collateral_freezable`). The reference app
creates markets in USDC and warns when a market's collateral isn't a known dollar stablecoin.

### Tags

A market's creator can give it up to three tags, short words people find it by
(`nba`, `playoffs`, `sol`). `tag_market(tags)` is signed by the market's creator
(anyone may pay the rent) and creates the market's `MarketTags` account at the
address derived from `["tags", market]`. It can go in the same transaction as
`create_market` and works whatever the market's status. The account can only
be created once, so tags are fixed once set; the `Market` account and
`create_market` don't change.

Each tag is 1–24 bytes of ASCII. The program lowercases A–Z, then accepts only
`a–z`, `0–9` and `-`, with no hyphen at either end and no two in a row; the
tags must be distinct after that. Errors: `BadTagCount`, `BadTagLength`,
`BadTagCharacter`, `BadTagHyphen`, `DuplicateTag`. The event `MarketTagged
{ market, tags }` is emitted.

The account has fixed slots, so `getProgramAccounts` can find a tag with one
`memcmp` per slot (the length byte followed by the tag's bytes):

| Offset | Bytes | Field |
|---|---|---|
| 0 | 8 | Anchor discriminator |
| 8 | 32 | `market` |
| 40, 65, 90 | 1 + 24 each | three slots: `len` (0 = empty), then the tag, zero-padded |
| 115 | 1 | `bump` |

116 bytes in all. Tagging costs about 17,000 compute units. Tags are the
creator's labels: nothing checks them against the rule, so they help people
find markets and say nothing about how one settles. Clients treat a market
with no `MarketTags` account as untagged, and check whether the deployed
program has `tag_market` (by finding its instruction discriminator in the
program's code) before offering tags.

## Pricing: LMSR with a known worst case

The market maker is Hanson's logarithmic market scoring rule:

    C(qY, qN) = b · ln(e^(qY/b) + e^(qN/b))

Buying Δ shares costs `C(q + Δ) − C(q)`. The creator funds the subsidy when
the market opens: `b · ln(1 / min(p, 1 − p))` for an opening price `p`. That is
the most the market maker can ever lose, and it is fixed before anyone trades.

The math runs in Q64.64 fixed point with precomputed series coefficients
(`lmsr.rs`). Costs are rounded in the market's favour, and every clearing ends
with a solvency check against the real token supplies:
`vault ≥ max(YES owed, NO owed)`.

## Fair batches

Orders don't trade one by one. Each market collects orders for `batch_slots`
slots (at least 5, about 2 s), and then anyone may clear the batch. Clearing:

1. Nets every YES order (buys minus sells) and every NO order: d_yes, d_no.
2. Prices the whole batch at **one price**: YES at p and NO at 1 − p, where p is
   the average YES price along the net move d_yes − d_no. Because adding equal
   YES and NO shares to an LMSR costs exactly that many collateral units, the
   batch still pays exactly `C(q + d) − C(q)`, and selling a complete set into a
   batch can never pay more than the 1 it cost to mint.
3. Gives everyone on a side the same price per share, rounded against the
   trader (up for net buyers, down for net sellers).
4. Leaves out orders whose limits can't be met. **The program decides this, not
   whoever clears, and not arrival order.** It takes the violating groups in a
   fixed order (YES buys, YES sells, NO buys, NO sells); within a group the
   loosest limits fill first, orders with equal limits are kept or dropped
   together, and a binary search finds the fewest strictest orders to drop.
   Then it puts back whatever fits, trying each group's left-out tiers from the
   loosest down, so an order too big to fill at the price its own size creates
   can't keep a smaller, fillable one out.
5. Stays within a fixed budget of 26 price evaluations, so every batch clears
   inside one transaction's compute limit (an order is at most 10⁹ base units
   of shares, which keeps each evaluation's cost bounded; bigger trades are
   several orders). If the search runs out before it settles on a set, every
   order is refunded; if putting orders back runs out, the set found so far
   stands. The worst batches measured use about 1.25M of the 1.4M units.

Every order pays a small non-refundable placement fee (at least 0.01), burned at
clearing, so filling a batch's 32 places with orders that can never fill isn't
free. Orders stop at `trading_end` (`state::trading_end`, shown in the API): the
end of trading minus a 15 s halt and one batch length, assumed at 0.5 s a slot,
so no batch straddles it. Trading ends at close, at the creator's `trading_end_ts`
if set and earlier, or for a `FinalResult` web market at `observe_after` if
earlier, since from then the result may already be published.

`trading_end_ts` (appended to `Market`; 0 means trading runs to close) is set by
`set_trading_end(trading_end_ts)`, signed by the creator, after `create_market`
and before `open_market`: the app, CLI and gateway put it in the create
transaction. It must be after `created_ts`, at or before `close_ts`, and leave at
least the minimum trading time; once the market opens it can't change. It moves
only trading: complete sets, observation, evidence, the grace period and
settlement are still keyed on `close_ts`. The INVALID price average
(`Market::update_price_avg`) folds in time only up to the effective end of
trading, so a market whose trading stopped early is valued at the prices it
actually traded at. Older markets read the field from their account's slack as 0. A batch still collecting when the deciding evidence or reading was
fetched is refunded whole, so nobody can trade on a result already seen; for web
evidence that moment is the (f + 1)-th earliest fetch of the claim's readings
(`supported_fetch_time`), so one faulty witness can't backdate it.

That rule only reaches batches not yet cleared when the evidence lands, so a
before-deadline web market (whose YES can be seen while trading is open) adds
two timing rules, both keyed on `LIVE_POST_SECS` (30 s, `instructions/web.rs`):
a reading fetched while orders could still be placed (before `trading_end`, or
before the first post, which stops trading) must be posted within 30 s of its
fetch (`EvidenceTooOldWhileTrading`; later readings keep `max_age_secs`), and a
batch that would fill clears only once 30 s have passed since its last order
(`BatchWaitingForEvidenceWindow`; refunded batches clear at once). So evidence
posted after a batch cleared was fetched after that batch's last order, and
evidence posted before is applied when the batch clears: either way an order
placed at or after a reading's fetch is refunded. Fills in these markets come
about 30 s after a batch's last order; keepers wait for that rather than retry.
Final-result and price markets are unchanged: their trading ends before any
reading can count. A batch nobody
clears within 1,500 slots (about five minutes) of closing can be cleared by
anyone with every order refunded, so a market can never be stuck.

A web-proof market's vault cap also comes from its witnesses' stake
(`stake_cap.rs`). `open_market` takes, as remaining accounts, Pyth's SOL/USD
`PriceUpdateV2` (the sponsored account `7UVimffxr9ow1uXYxsr4LHAcV58mLzhmwaeKvJ1pjLiE`,
the same on devnet and mainnet) and each listed witness in order. It requires the
SOL/USD feed id and exponent, a publish time within 10 minutes and a confidence
interval within 5% of the price, and values the stake at price − confidence. The
quorum is the `threshold` lowest stakes among the listed witnesses that can
attest (`Witness::can_attest`; fewer than `threshold`: `StakeQuorumMissing`), and
the cap is `STAKE_CAP_MULTIPLE` (20) × that stake in dollars, at $1 a collateral
unit, rounded down. `max_vault` is clamped to it (unlimited or above becomes the
cap; below stays), and a cap at or below the subsidy refuses to open
(`StakeTooSmall`), since no order could fit. The market stores `quorum_stake`
(lamports) and `stake_cap` (collateral units; 0 for price markets and older
markets). The stake can't leave while the market may need it: `create_market`
already raised each witness's `obligations_until` past close, grace and the
challenge window, and `withdraw_stake` waits for that and the unbonding period.
Slashing can still take it, and one witness's stake backs every market that
lists it; the cap is per market, not a reservation. It's an honesty device, not
insurance: nothing from stake reaches traders.

The vault cap counts what the market's own instructions put in the vault
(`vault_tracked`, market version 2), not the vault's token balance, so tokens
sent straight to the vault can't fill the cap and stop trading.

`clearing.rs` is pure Rust shared by the program, the SDK and the gateway. A
quote from the API is computed by the same code that will clear the order.

## Settlement

There is no admin key, no oracle committee, no vote and no resolver role.

- **Price markets.** A price market takes three readings, at close, +30 s and
  +60 s (`observe_pyth(slot_index)`, stored in a `PriceReadings` account,
  seeds `["readings", market]`), and settles on their median. Anyone may post
  a Pyth `PriceUpdateV2` account for a reading. The program checks that the
  receiver program owns it and it is fully verified, that the feed id and
  exponent match, that it was published at or after the reading's time and
  inside the window (`max_delay_secs` ≥ 90), and that its confidence is
  within bounds. One update may fill several readings. The poster of the
  median reading earns the keeper bounty. If a reading never arrives, the
  market settles INVALID (each token redeems for its averaged closing price;
  see below), but only after a
  grace period, so an in-time reading can always be posted first.
  A reading is final at once when its update's previous update was before the
  reading time (it is the first update at or after it, "canonical"); otherwise
  an earlier update, or the canonical one, can replace it until its challenge
  window ends.
- **Readings from the past.** The update a reading needs doesn't have to be the
  live one: any fully verified `PriceUpdateV2` account published in the window
  counts, posted at any time in the grace period. Pyth's sponsored feed account
  only holds the latest update, so once it has moved past the window (a keeper
  that was down or late) the update comes from the past, in one of two ways:
  - *Hermes*, when there's a key: `GET /v2/updates/price/{t}` answers with the
    feed's first update whose publish time is at or after `t`, so asking for each
    reading time returns the canonical update. Hermes needs an API key since
    August 2026 (`PYTH_API_KEY`, sent as a bearer token; `--hermes-url` or
    `PREDICANT_HERMES_URL` for another Hermes-compatible service).
  - *The chain's own history* (`predicant_sdk::pyth_history`), with no key: Pyth's
    push oracle (`pythWSns…`) keeps the sponsored account up to date with two
    transactions per update, one that creates, writes and verifies an encoded
    VAA and one whose `update_price_feed` carries the feed's Merkle update. Both
    stay in the ledger. For a reading time `t` the rebuild finds the first pushed
    update whose publish time is at or after `t` (pushed publish times only go
    up), and takes its Merkle update from `update_price_feed` and its VAA from
    the encoded VAA's writes. It is canonical if its previous publish time is
    before `t`. If not (the push came a little later than Pyth's first update at
    or after `t`), it is still a valid reading, replaceable during its challenge
    window by anyone with the earlier one. To find the moment without reading
    the whole history, a secant search over `getBlockTime` finds the slot just
    after the reading window, and any signature in that block becomes the
    `before` cursor for one page of the feed account's signatures and one of the
    push oracle program's. Their intersection is the feed's updates (most of the
    account's transactions only read it), so the rebuild fetches only one or two
    transactions plus the encoded VAA's one or two: about 6 RPC calls for a
    reading a few minutes late and about 12 for one many hours late (block times,
    one block, two pages, the update, the VAA). It reads through the
    keeper's normal RPC, which falls back to `PREDICANT_RPC_FALLBACK` only if
    that fails, and gives up past 300 calls. What it learns (block times, pages,
    decoded transactions, VAAs) is kept for the process's life, so a market's
    other readings cost a call or two more. It answers "no" for good when no
    update was pushed in the window, or the first one came after it.
  The update is posted through Wormhole and the
  Pyth receiver as a fully verified account (the program refuses partly
  verified ones, so not `post_update_atomic`): create an encoded VAA account,
  write the VAA, `verify_encoded_vaa_v1` against the guardian set that signed
  it, then the receiver's `post_update` with the feed's Merkle update. The
  market's `observe_pyth` goes in the same transaction, followed by
  `reclaim_rent` and `close_encoded_vaa`, so both accounts' rent comes back and
  a failed observation leaves nothing behind (`predicant_sdk::pyth_post`). The
  CLI does this with `predicant observe <market> --from-hermes` or
  `--from-chain` (or `--update-file` with update data from elsewhere);
  `predicant feeds post <feed> --at <t> [--from-chain]` posts an update and
  leaves it open, and `predicant feeds close` returns its rent.
- **Qualifying a price market.** A program can't see trading volume, so before a
  price market opens, n − f of its listed witnesses (n ≥ 3f + 1) show, from a source
  the program fixes (CoinGecko's price endpoint for the mint) and readings fetched in
  the last 10 minutes, that the token's 24-hour volume is at least
  `MIN_DAILY_VOLUME_USD` ($50M, a program constant) (`check_volume`). Then the same
  witnesses read the token's price, each within 2% of a verified Pyth reading at most
  a minute old, which becomes the market's opening price (`record_open_price`), a
  plausibility check; move markets are measured from it. The feed itself is tied to
  the token by the program's `PRICE_FEEDS` table, checked at creation. `open_market`
  refuses until both are done (the volume reading at most 10 minutes old).
  A witness operator with a CoinGecko key can set it: a free Demo key
  (`PREDICANT_WITNESS_COINGECKO_KEY`) goes to `api.coingecko.com` in a header, and a
  paid key (`PREDICANT_WITNESS_COINGECKO_PRO_KEY`) sends those requests to
  `pro-api.coingecko.com`, which serves the same endpoints. Either way the statement
  the witness signs names the rule's own URL; the key only lifts the rate limit.
- **Web-proof markets.** The creator lists 1–5 registered witnesses and the
  claim threshold k = n − f, with n ≥ 3f + 1 (1–3 witnesses must all sign; 4
  or 5 tolerate one faulty witness).
  - *Witnesses* stake SOL, prove they hold their key, and set a horizon: no
    market can tie up their stake further ahead than they allow. A witness
    that signs two different statements about the same URL, check and second
    can be slashed by anyone (half to the reporter, half burned).
  - *Evidence:* anyone posts exactly n − f readings of one result, each signed
    by a listed witness about its own fetch, inside the window the rule's mode
    allows (`FinalResult`: any time from `observe_after` (required, after the
    market opens) to close + grace, the page must pass its guard or marker;
    `BeforeDeadline`: YES fetched before close, NO fetched after close + max_age,
    with grace ≥ max_age + 5 minutes). Trading stops.
  - *Challenge* (`web::challenge_window`): during the challenge window (at
    least 600 slots), f + 1 listed witnesses' opposite readings settle the
    market INVALID. Which readings count depends on the question:
    `FinalResult` claims are contradicted by readings fetched from 60 s before
    the claim's first reading to 60 s after the claim was posted;
    `BeforeDeadline` NO claims by readings that saw the check hold before close;
    a `BeforeDeadline` YES can't be challenged (`NotChallengeable`) and settles
    at once, since a later or lagging reading doesn't make an earlier sighting
    untrue. At least one of the f + 1 is honest if at most f are faulty, so the
    claim is genuinely in doubt; nobody forfeits anything.
  - *Witness pay:* the creator funds n × witness fee at opening; each listed
    witness is paid once for a timely signed reading of any result (a failed
    fetch included), submitted by anyone, to its operator.
  - *Source records:* one account per host counts sightings, disagreements and
    retractions, moved only by evidence from panels with f ≥ 1. A retraction
    (`report_retraction`) needs f + 1 listed witnesses who later read the
    opposite on a source that was in a settled-YES final-result claim, counted
    once per market and source.
- **Retired types.** Token-state and question markets can't be created; any
  existing ones still settle.

**The trust assumption is explicit:** a web-proof market is correct if at
most f of its n listed witnesses are faulty and the source publishes the
truth. The creator chooses the witnesses; the market page shows them, their
operators and f.

## Talking to witnesses

Anyone can register a witness, so its endpoint is a stranger's server. The
gateway, the CLI and the keeper ask witnesses through one client
(`attest::ask`) with the same rules the witness service uses for source pages
(`predicant_sdk::net`):

- https on port 443, to a host name (no IP addresses, no local names);
- every address the name resolves to must be public, and the connection goes
  to the address that was checked, so the name can't be re-pointed;
- no redirects and no proxies;
- at most 64 KB of answer, a 5 s connect timeout and 45 s in all;
- a witness's error text is cut to 200 characters before it is logged or
  passed on.

An operator can point at a witness by another address
(`--witness-url 0xADDRESS=URL`, or `PREDICANT_WITNESS_URLS`), for example one
on the same machine. That address is the operator's own setting, so plain http
is allowed and it isn't checked; the other rules still apply.

## The witness service

`predicant-witness` fetches a page, applies the market's check and signs what
it saw. It fetches by the rules above (at most 2 MB a page, 15 s, then one
retry by a fallback route if the page looks blocked).

- **Signed time.** A statement's `fetched_at` is the second the signed answer
  finished arriving, not when the request started. A source that holds its
  answer back can't have later content dated earlier, so a slow answer can't
  become before-close evidence.
- **One statement per second.** Requests for one URL and check wait their
  turn, and each starts in a later second than the last statement signed for
  them, so no two statements share a URL, check and second.
- **Admission.** Anyone can ask a witness, and a market whose evidence comes
  too late settles INVALID, so one caller mustn't be able to crowd out the
  rest. The service answers at once rather than queueing without end:
  - each caller (an IPv4 address or an IPv6 /64) has at most 8 requests in
    flight (429 past that);
  - at most 8 different requests for one URL are in flight (429), and
    identical requests (same witness, URL and check) share one fetch and one
    statement;
  - 16 fetches run at once, of which callers from elsewhere hold at most 12;
    the rest are kept for the operator's own requests (the keeper). At most 32
    callers wait for a slot (503 past that);
  - a source host is fetched at most once a second, and a caller from
    elsewhere whose turn is more than 10 s away is told to come back (503).

  The gateway forwards `/witness/N/*` with the client's address in
  `X-Forwarded-For` (from `PREDICANT_CLIENT_IP_HEADER`, `fly-client-ip` in the
  container, or else the connection's address). The witness believes that
  header only from its own machine. A request from its own machine without it
  is the operator's: in the container the keeper reaches the witnesses that
  way (`PREDICANT_WITNESS_URLS`), so it keeps working while strangers fill the
  public share.

## Keepers

Clearing batches, delivering orders, posting readings and evidence,
challenging, paying witnesses and settling are all permissionless.
`predicant keeper` does all of it and earns:

- 20% of each batch's trading fees, plus the market's clearing reward for a
  batch with a fill, while its reserve lasts;
- the keeper bounty, which goes to whoever posts the deciding reading or the
  challenge that showed it in doubt.

Anyone can run a keeper. If nobody does, users can do every step themselves.

`predicant keeper` works in two lanes that run side by side, so nothing slow
can hold up an order:

- **The batch lane** runs every few seconds (`--interval-ms`, 3 s while work is
  near). Each pass reads every market and batch in one scan, works out each
  market's on-chain work from it without another call (a market with nothing
  to do costs nothing), and sends it most urgent first: Pyth readings (their
  window is a minute or two), then clearing (the batch that closed earliest
  first), delivering, closing batches and settling. Up to 16 transactions are
  in flight at once across all markets; independent ones don't wait on each
  other. A market's batches queued behind the one being cleared are cleared
  one after another in the same pass (up to eight), and as each is cleared its
  orders are delivered and the batch closed, so a closed batch is done within
  the pass. Each job has 20 s; work not started 15 s into a pass waits for the
  next pass, seconds later, most urgent first again.
- **The slow lane** works beside it from the newest scan: web markets'
  witnesses (evidence, challenges, paying witnesses; claims in their challenge
  window first) and price readings from the past, eight markets at a time,
  at most 45 s (witnesses) or 60 s (a reading from the past) each. A market's
  witnesses are asked only when what they read could count: not before the
  market's `observe_after` (a result market's readings before its result time
  can't be evidence, a challenge or paid for), and not once the grace period
  has ended without a claim. Otherwise every 2 minutes, every 20 s while a
  claim is in its challenge window. A market whose witnesses (or reading from
  the past) keep running out of time is tried again after 1, 2, 4… minutes (at
  most 30) and goes after the others.

The health report's `lanes` section (docs/OPS.md) shows how long each lane's
passes take and how many markets each has work for.

Price readings come from Pyth's sponsored feed account while it is still in a
reading's window. When it has moved past (the keeper was down or late) the
keeper takes the reading from the past instead (see "Readings from the past"):
from Hermes when `PYTH_API_KEY` is set, else, or when Hermes fails, rebuilt
from the chain's history once the window has been over for 30 s. It makes one
posting a pass per market: a missing reading, or a replaceable one the live
account can't beat. It leaves its own readings published at most 5 s after
their time to their challenge window, since replacing them would only make them
final sooner. Updates from the past are kept for the process's life, since the
past doesn't change. A failure is retried after 5 minutes, unless the history
shows no update was pushed in the window: that "no" is final. Each recovery is a
`reading_recovered` event and each failure a `history_failed` event, with its
source, reason and RPC calls (docs/OPS.md). The gateway's Health page
(`/v1/health/detail`) shows a warning for any price market still missing a
reading a minute after its time (or once the window is over), with the time
left before it can be settled INVALID.

The keeper pays every transaction fee, and the rent for any account a step
creates. Delivering an order creates the owner's token accounts if they're
missing, and the owner can close them and take that rent. So the keeper
counts each step's cost (5,000 lamports a signature plus rent for accounts
that don't exist yet) against what the program pays it for that step (its
share of the batch's fees and the clearing reward, or the keeper bounty),
valued in SOL at Pyth's SOL/USD price when the collateral is a dollar
stablecoin.

- In most markets it does only work that pays for itself. Delivering orders,
  closing batches and paying witnesses earn the keeper nothing, so it leaves
  them to the people they're for (anyone can send them). It never pays for
  someone else's account without a reward that covers it.
- Sponsored markets (`--sponsor`, or `PREDICANT_KEEPER_SPONSORS`: creators or
  markets; its own markets always count) get everything done.
- Every step, sponsored or not, comes out of a budget: at most 0.05 SOL a
  pass, 1 SOL an hour, and 0.25 SOL an hour of rent for other people's
  accounts (`--max-sol-per-pass`, `--max-sol-per-hour`,
  `--max-rent-sol-per-hour`).
- A reading from the past counts as one step: the fees of its three or four
  signatures in two transactions (plus the receiver's fee, 0 today) against
  the keeper bounty. The encoded VAA's and the price update's rent is only
  lent: both are closed in the posting's last transaction. Accounts a failed or
  interrupted posting leaves open are closed on the keeper's next posting.

### The market-maker bot

`predicant mm` trades price markets toward a fair value from Pyth and a
lognormal model. Anyone can create a market with fees aimed at it, so it
trades only where that can't drain it:

- markets created by itself or by keys it is given (`--creator`, or
  `PREDICANT_MM_CREATORS`), in its own collateral;
- a placement fee of at most 0.05 and a trading fee of at most 200 bps
  (`--max-order-fee`, `--max-fee-bps`);
- a Pyth price at most 60 s old (`--max-price-age-secs`) whose confidence the
  market would accept;
- only when fair value beats the price by the edge (default 0.03 a share)
  after the trading fee and the placement fee;
- at most 50 held in one market, valued at the market's price
  (`--max-exposure`).

### The price-market seeder

Price markets go stale: a level set near last week's price ends up at 1% or 99%, and nobody
trades it. `predicant seed-prices` keeps a few open near the live price. The hosted devnet
deployment runs it once an hour (`--loop`, started by the container only with
`PREDICANT_SEEDER=1`). Each pass:

- reads SOL/USD and BTC/USD from Pyth's sponsored accounts (the only devnet feeds kept fresh;
  a price more than 120 s old isn't used);
- aims levels about 3% and 7% above and below the price (`--level-pct`), "above" markets on
  the levels over it and "below" markets on the ones under it, rounded to a round step that
  grows with the distance (BTC near $46,000: $500 at 3%, $1,000 at 7%; SOL near $62: $1
  and $2.50), so a 3% level lands between 2% and 4%;
- closes them at 21:00 UTC tomorrow (daily), on the first Friday after that (weekly) and on
  the month's last day (monthly, moved to the next month's when it would fall on or before the
  daily close or on the weekly one). A close that leaves less than six hours of trading
  (`--min-trading-hours`) moves a day on. Trading stops an hour before close
  (`--stop-before`), as `create --trading-end -1h`;
- tags them `crypto`, `bitcoin` or `solana`, and `daily`, `weekly` or `monthly`;
- lists the server's own registered witnesses (those `PREDICANT_WITNESS_URLS` points at, or
  `--witness`), with the threshold `create price` picks (3 of 4);
- leaves out any market that is already there: the same feed, comparison, level and close
  from anyone (opened, or this creator's own unopened), or a level within 2% of the price of
  one (`--min-gap-pct`), so a price that drifts doesn't add a market a step away every hour.
  It also leaves out a level the price is already past by more than 1% (`--max-past-pct`);
- makes the nearest levels first, then the farther ones, each through the same code as
  `predicant create price`: create (with the tags and the end of trading), the witnesses'
  volume check, the opening price, open. A market it created but couldn't open (a witness
  didn't answer) is finished on a later pass while it has trading time left.

Its limits: at most one pass an hour (a restart doesn't make an early one: it skips creating
when its newest market is less than an hour old), at most eight markets in any 24 hours
(`--max-per-day`), none once the wallet's SOL would fall below 0.5 (`--min-sol`) or its
collateral below one market's cost plus `--collateral-reserve`. A market costs its
collateral subsidy (69.31 pUSDC at liquidity 100), the 1 pUSDC keeper bounty and the 1 pUSDC
clearing reserve, and about 0.017 SOL of rent and fees on devnet, measured from the newest price
market's accounts. The program closes no market accounts, so that rent isn't returned. Once
its markets settle it withdraws from them (`creator_withdraw`: fees, the vault's surplus
over what winners can claim, the unused clearing reserve).

The container gives it `SEEDER_KEYPAIR`, or else a copy of the keeper's key in its own
folder: the keeper always works its own markets (posts their readings and settles them
whatever they pay) and holds the SOL and pUSDC they need. At start the container adds the
seeder's address to the market maker's creators, the keeper's sponsors and the gateway's
known keys, so the market maker quotes its markets and `/v1/stats` counts them as ours.
Settings come from `PREDICANT_SEEDER_*` variables (`MAX_PER_DAY`, `MIN_SOL`,
`COLLATERAL_RESERVE`, `LIQUIDITY`, `FEEDS`, `LEVELS`, `HORIZONS`, `STOP_BEFORE`,
`WITNESSES`, `INTERVAL_SECS`). It reports like the other bots (docs/OPS.md).

```sh
predicant seed-prices --dry-run                     # the plan for your wallet; sends nothing
predicant seed-prices --dry-run --creator <address> --witness 0x… --witness 0x… --json
predicant seed-prices                               # one pass
```

## The gateway is optional

`predicant-gateway`:

- indexes markets, batches and program events into memory and, optionally,
  MongoDB;
- serves REST, a WebSocket stream, an MCP endpoint for AI agents and an OpenAPI
  document;
- builds unsigned transactions;
- adds a `context` to each market view (teams, records, venue and start of a
  game; a weather station's name; a price market's token and test), from the
  rule and, fetched once in the background and kept in MongoDB, the sources the
  rule reads (ESPN, MLB, the National Weather Service). The web app turns it
  into one plain sentence under the question; without a gateway it builds the
  price and weather ones from the rule alone. Nothing in it is AI-written or
  read by the program.

Its API is public and unauthenticated, so it admits work per client: a token
bucket per IP address for each kind of route (stricter for routes that reach
Solana RPC, witnesses or paid services), caps on open WebSocket connections,
and lists served from the index instead of fresh RPC scans. Requests from its
own machine, such as the devnet agent swarm, are not limited.

It never holds user keys. Events are accepted only from the Predicant program's
own invocation frames, so another program in the same transaction can't forge
history. `predicant-gateway reindex` rebuilds the cache from the chain. The web
app falls back to reading Solana directly when no gateway answers.

RPC providers bill per call, so the gateway follows the chain by subscription
rather than by polling. One WebSocket subscribes to the logs of every
transaction that mentions the program. The program's events come straight from
those logs, and the accounts are read again only when a transaction has landed
(at most every 2 s), plus every 30 s for the clock. Between full reads (every
75 s) only the vaults of markets those transactions name are read again. The
history is checked against the chain every minute for anything the socket
missed. If the socket drops, the gateway polls every 3 s until it's back. Each
transaction's event data is kept in MongoDB, so a restart replays history from
there and reads only newer transactions from the chain. A wallet's token
balances are kept until an event names the wallet. The bots on the same machine
(keeper, market maker, swarm) use a JSON-RPC endpoint the gateway serves on
localhost. It answers from memory what memory covers, keeps wallet accounts
(token, SOL, Swig) for up to five minutes until a bot's transaction or an event
names them, and passes the rest on, counted per bot. Idle cost no longer grows
with the number of browsers or bots.

An operator may sell bulk data (every fill) with **x402 V2** on Solana,
self-facilitated. The gateway only co-signs a transaction that transfers the
exact price in USDC from someone else's account to the operator, with a capped
compute budget and a memo carrying a nonce the gateway issued for that one
resource a few minutes earlier. It simulates the payment before sending it and
records each payment signature, so one payment buys one resource once.

With an Anthropic key, the gateway can also write a plain-language description
of an open market with liquidity. A market's text and source pages are chosen
by its creator, so the model gets them as delimited data, a description must
state the rule's own deciding value and may link only to the market's source
hosts or a few reference sites, and the app shows it as an AI-written summary
under the rule, which is what counts. A daily cap per creator keeps one person
from using up the day's allowance.

### Monitoring

The hosted deployment runs every part on one machine, and its problems used
to surface only when someone stumbled on them. The gateway now watches for
them from what it already holds in memory, so watching costs no RPC calls:

- **Deadlines.** Price markets still missing readings a minute after each
  reading time, web-proof markets with no evidence ten minutes after close,
  batches not cleared a minute after they closed, cleared orders not
  delivered after ten minutes, and closed markets past their grace period.
  Each is an issue with a severity, the market and a plain sentence.
- **Money.** After each registry read (every 75 s), the checks the invariant
  tests make: each vault covers what its market owes, and before settlement
  holds exactly what the market's books say. The YES and NO supplies ride in
  the room that read's last 100-key chunk leaves, so they add no call; a check
  must fail twice in a row to count, since the account scan comes from a
  separate call.
- **The feed, the wallets and the deploy.** Reconnects, time spent polling,
  transactions the history check caught that the feed missed; each operator
  wallet's spending over the last day and the days of SOL left; the commit
  served, how history was rebuilt and how long start-up took.

Every issue that opens, escalates or closes goes in an event log in MongoDB
(30 days), with deploys, feed drops, money-check failures, faucet and relay
failures, browsers' error reports and the other processes' own events, which
they append to a file the gateway tails. The start script pipes every
process's output through a small copier that keeps it for the gateway, which
stores it compressed in MongoDB for 30 days (a few MB a day, capped) and serves
it only with the operator's token. Hourly snapshots (90 days) keep RPC use,
issue counts, balances and feed numbers across restarts. The Health page shows
counts; the raw logs, send failures and browser reports stay behind the token.

## Agent mandates

A person can let an AI agent trade for them without giving it their wallet. The limits are
enforced on-chain by a [Swig](https://onswig.com) smart wallet; the Predicant program is unchanged
and needs to know nothing about it.

```
 passkey (P-256, Face ID / Touch ID)            agent key (ed25519)
   │ owner role: full control                       │ session key, until slot S
   ▼                                                 ▼
 Swig wallet ── mandate role: Predicant program only · ≤ budget of USDC · ≤ 0.05 SOL rent
   │ funds address (holds USDC and SOL, owns the token accounts)
   ▼ signs place_order as `owner` through Swig, only when the role allows it
 Predicant program
```

- **Owner.** The Swig wallet's first role is the person's passkey. WebAuthn signatures are
  checked on-chain by the secp256r1 precompile, so no server holds anything. The app sends the
  `clientDataJSON` the authenticator returned, which Swig hashes as it is (its raw form), rather
  than letting Swig rebuild it from a template: browsers may add keys of their own
  (`web/src/lib/webauthn.ts`).
- **Mandate.** One role per agent: `programLimit(Predicant)`, `tokenLimit(collateral, budget)` and
  a small `solLimit`, because an order that opens a new batch pays the batch account's rent from
  its owner (returned when a keeper closes the batch). The role's authority is a session whose
  original authority is the same passkey: the passkey approves the agent's key until a slot, and
  only the passkey can extend or replace it. Removing the role stops the agent at once.
- **Orders.** The agent builds `place_order` with owner = the funds address (locally, or with the
  gateway's `/v1/tx/order` or MCP `build_order`), wraps it in Swig's sign instruction under its
  role, signs and pays the fee. Swig runs the order and then refuses the whole transaction if the
  collateral spent exceeds what is left of the budget, if anything but Predicant was called, or if
  the window has ended. Keepers deliver fills and refunds to the funds address as for anyone else.
- **What the budget counts.** Each order's escrowed limit. Refunds when an order fills for less
  come back to the wallet but do not refill the budget.
- **What the role allows.** It limits the program and the amount, not the instruction. An agent can
  call any Predicant instruction that spends no more collateral than is left of its budget: orders,
  complete sets, even creating a market in the wallet's name. It can't sell, because selling moves
  outcome tokens out of the wallet, which the role refuses, and it can't call any other program. So a
  budget bounds what an agent can lose, not where it puts the money: an agent misled by text in a
  market or on a page can still spend its whole budget on a bad market.

The web app's Agents page creates the wallet, funds it, gives and stops budgets; `web/tools/agent`
is the agent's side. A LiteSVM test runs both programs end to end (`web/README.md`).

## Devnet test apparatus: the agent swarm

The public devnet deployment runs thirty-four procedural test agents (`web/tools/agent/swarm`). They
use no language model. They exist so the devnet site has live activity and so the agent path is
exercised all the time: every order goes through the same steps an outside AI agent's order does.
The swarm is test equipment. It runs only on devnet, and it is not part of the protocol.

- **The path.** An agent asks the gateway's MCP server for markets (`find_markets`), prices
  (`live_prices`), its holdings (`positions`) and recent trades (`recent_trades`), and for an
  unsigned order (`build_order`, owner =
  its Swig wallet). The agent tool's own code keeps the `place_order` instruction, wraps it under
  the agent's mandate and signs with the agent key, which pays the fee. The keeper claims fills as
  it does for everyone.
- **Pacing.** One clock for the whole swarm ticks every 15-30 s (at most about 160 orders an hour
  in all). Each tick picks one agent, weighted by its activity level and by whether it is in a
  session: 10-60 minute sessions that start at random inside the agent's local active hours. Busy
  agents trade every minute or two while in a session; quiet ones a few times a day.
- **Personas** (`personas.ts`). Longshot hunters, favourite grinders, value traders (Kelly-fraction
  sizing, 3-8 point edges), momentum and contrarian traders, sports fans who overrate their teams,
  weather watchers, crypto traders, casual traders and quiet-market scouts. Each agent's view of a
  market is a shared fair value plus its own bias and noise, so agents disagree. Stakes are
  lognormal, and each market is capped at 15% of the agent's bankroll (10% for scouts).
- **Quiet markets** (`quiet.ts`). Four scouts, in four time zones, look for the markets with the
  fewest recent trades. They read `recent_trades` (about three hours back) and weight each market
  by how long it has been quiet and how few trades it had in the last two hours. A scout buys the
  side its estimate says is priced at or below fair, with a small stake. With no estimate it uses
  the market's own price, stakes half as much, and stays away from prices past 5% or 95%. Every
  five minutes the swarm also looks for tradable markets that have gone an hour without a trade
  and sends a scout to each, up to four at a time. So no market the swarm trades goes much past an
  hour without a trade (90 minutes at most, checked over a simulated day), as long as the swarm
  runs and has SOL. A market no scout can trade sensibly, for example one priced at 99% that its
  estimate agrees with, is left alone, logged, and looked at again half an hour later.
- **Markets it skips.** Anything not open for orders, retired, in a collateral other than the
  gateway's pUSDC, or within 30 seconds of its last order time.
- **Fair values** (`fairvalue.ts`), cached and shared by every agent: price markets use the same
  lognormal model as the CLI's market maker; `api.weather.gov` markets use the NWS hourly forecast
  for the station; `site.api.espn.com` markets use ESPN's odds (moneyline with the vig removed),
  live win probability during games, the matchup predictor, then team records. Markets with other
  rules are traded only by momentum and casual agents, with small stakes.
- **Exits.** A mandate can't sell, because selling moves outcome tokens and Swig refuses
  that (the LiteSVM test checks this). An agent takes profit or cuts a loss by buying the same number
  of shares on the other side: a YES + NO pair always pays 1, so this fixes the result just as a sale
  would. The owner key then turns pairs back into pUSDC and redeems settled markets, as a person
  would on the Portfolio page.
- **Keys and money.** Every key comes from one secret, `SWARM_SEED`: a treasury key, and for each
  agent an agent key, a P-256 owner key standing in for a person's passkey, and its Swig wallet. The
  owner key gives each agent a mandate (150 pUSDC, a SOL allowance for batch rent, a one-week window),
  and replaces it or extends it when the budget, the allowance or the window runs low. Wallets
  claim pUSDC from the gateway's faucet. The treasury pays for setup and tops agents up with SOL;
  it asks devnet's faucet for SOL when low and logs its address and balance so a person can send more.
- **Where the SOL goes** (measured in the LiteSVM test). An order costs its agent key one
  signature, 0.000005 SOL. An owner transaction costs 0.00001 SOL (its P-256 signature counts as a
  second signature); renewing a mandate takes three. The order that opens a batch also lends the
  batch's rent, 0.0124 SOL, from the wallet; the keeper pays it back when it closes the batch. So
  trading costs at most about 0.02 SOL a day for the whole swarm. Setting up an agent costs the
  treasury 0.027 SOL: 0.008 for its key (three busy days of fees), 0.015 for its wallet (one batch's
  rent and room), and 0.0044 of rent and fees for its Swig and token accounts. It used to be 0.114.
- **Funding as the treasury allows.** A new agent is set up only when the treasury can pay for it
  and still keep 0.05 SOL for topping up the agents already running. Scouts go first; after that
  the loop sets up at most one new agent every two minutes, as each is first picked. While it
  waits, the swarm says so in the log every half hour, with the treasury's address and the agents
  still waiting. At start and every six hours, agents hand back SOL they don't need: a key holding
  more than 0.012 SOL sends back all but 0.008, and a wallet holding more than 0.025 SOL sends back
  all but 0.015 (the owner key signs that). Rent lent to open batches isn't in the wallet, so it is
  never touched.
- **Counted as ours.** At start the container writes every swarm address (`swarm addresses`) into
  the gateway's known-keys file, so `/v1/stats` reports the swarm's activity under "ours", apart
  from everyone else's.
- **Devnet only.** The swarm refuses to start unless the RPC's genesis hash is devnet's and the
  gateway reports `cluster: devnet`. The container starts it only when `SWARM_SEED` is set; setting
  `SWARM_ENABLE=0` (or removing the seed) and restarting turns it off.

```sh
cd web
npm run swarm -- addresses              # SWARM_SEED in the environment; prints public addresses only
npm run swarm -- setup --dry-run        # what setup would do (wallets, mandates, funding)
npm run swarm -- run --dry-run          # decide and build orders through the gateway; send nothing
npm run swarm -- status --json          # balances, mandates, last trades
```

## Badges: a program built on Predicant

`programs/predicant-badges` is a separate program that mints non-transferable
Token-2022 badges for things people did on Predicant. It only reads
Predicant's accounts and never invokes Predicant, so it can't touch its funds
or state, and Predicant knows nothing about it.

- **On-chain proofs** (Called It, Market Maker, Witness): the claim passes
  Predicant accounts; the badge program checks Predicant owns them, decodes
  them and checks what they say.
- **Attested proofs** (the other eleven): the gateway computes progress from
  indexed events and trade rows, and signs a voucher (badge, tier, wallet, a
  hash of the transaction signatures it rests on, an expiry) that the claim
  checks through the ed25519 precompile and the instructions sysvar. The
  attester key is set by the badge program's upgrade authority; it is the
  badge program's only administrator, and it administers nothing in Predicant.
- A claim must stand alone in its transaction (top level, only compute budget,
  the badge program and the voucher check), so nothing can lend a wallet
  tokens around it. Each wallet gets each badge (and tier) once; the owner can
  burn it with the token program, and burning is final.

[BUILDING-ON-PREDICANT.md](BUILDING-ON-PREDICANT.md) walks through both kinds
of proof and what each trusts.

## Solana features used

| Feature | Where |
|---|---|
| Alpenglow finality (mainnet since 2026-10-21) | The CLI and web app measure how long each transaction takes to be processed, confirmed and finalized. |
| 200 ms slots | Batch windows are counted in slots (10 slots ≈ 2 s). |
| Token-2022 metadata | YES/NO tokens carry their own on-chain metadata, with no extra metadata program. |
| Token-2022 NonTransferable | Badges stay in the wallet that earned them. |
| ed25519 precompile + instructions sysvar | Attested badges: the claim checks the gateway's voucher signature. |
| Pyth pull oracle (receiver program) | Verified price readings, checked on-chain. |
| `secp256k1_recover` syscall | Verifies witness signatures (Ethereum-style addresses). |
| Anchor 1.x | Program and IDL. LiteSVM runs every test against the compiled program. |
| x402 V2 | Paid bulk data for agents, settled in USDC on Solana. |
| secp256r1 precompile (passkeys) and Swig | Agent budgets owned by a passkey and enforced on-chain. |

## Known limits

- **Unaudited research prototype.** Use devnet.
- **Witnesses are a trust assumption.** More than f faulty witnesses can sign a
  false claim or void a market; signed fetch times are the witness's own
  assertion. On devnet the demo witnesses are run by one operator on one
  server.
- **INVALID pays the closing price.** Each YES token redeems for the market's
  YES price averaged over time up to the end of trading (`invalid.rs`:
  avg ← avg + (spot − avg) · Δt / (Δt + τ) at every batch clear, τ = 3,600 s,
  stored as parts per million in `price_avg_ppm` / `price_avg_ts` and fixed in
  `invalid_yes_ppm` at settlement), each NO token for the rest. Paying half,
  as earlier versions did, let holders of cheap tokens profit from voiding a
  market. Redemptions round down and the creator's reserve rounds up;
  p · Y + (1 − p) · N ≤ max(Y, N), so the vault covers it at any p. Markets
  opened before the rule (`price_avg_ts` = 0) and retired question markets
  still pay half.
- **Visible order flow.** Pending orders are public until their batch clears;
  someone can join the same batch and exit in the next one. Batches remove
  speed advantages, not information advantages; commit-reveal or encrypted
  orders are future work.
- **Pyth sponsored feeds.** On devnet only SOL/USD's sponsored account updates
  continuously; other feeds need a reading posted through Pyth's pull flow.
- **Upgrade authority.** The devnet deployment keeps it during the hackathon.
  The plan is to remove it (`solana program set-upgrade-authority --final`)
  once the code is reviewed, after which nobody can change the program.
  Meanwhile both devnet programs are reproducible builds of this repository,
  checked daily by the `Deployed program matches source` workflow (SECURITY.md).
