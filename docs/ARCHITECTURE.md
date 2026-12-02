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
          │  settlement · bonds · votes      │
          └───────┬───────────────┬─────────┘
                  │               │
         Pyth receiver       SPL Token programs
       (verified prices)   (collateral, YES/NO tokens)
```

## Markets

A market is created from two things:

- **The event** (`EventSpec`): a rule and a close time. Its SHA-256 hash is the
  **event id**. Two markets on the same event share an id, whoever created them,
  so clients and other venues can tell they are the same question.
- **Parameters** chosen by the creator: liquidity `b`, opening price, fee,
  batch length, challenge window, keeper bounty and, for questions in words,
  a cap on the vault.

The rule can't change after creation, and the plain-English description is
generated from it, never typed by a person, so the words can't say something
the rule doesn't do.

| Rule | Decided by |
|---|---|
| `PythPrice` | The first Pyth reading published at or after close, verified on-chain by the Pyth receiver program. An earlier reading can replace a later one during the challenge window. Readings with a wide confidence band are refused. |
| `TokenBalance` | The balance of a named SPL token account, read on-chain at or after close. |
| `TokenSupply` | The supply of a named SPL mint, read on-chain at or after close. |
| `Question` | Words. A bonded proposal stands unless disputed; each dispute doubles the bond; after two disputes a staked commit–reveal vote decides (INVALID is a choice). |

Outcome tokens are Token-2022 mints owned by the market, with on-chain metadata
naming the event id. Collateral is any classic SPL token mint (USDC on mainnet,
a test mint on devnet).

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
slots (2 s at 10 slots), and then anyone may clear the batch. Clearing:

1. Nets every YES order (buys minus sells) and every NO order.
2. Splits the batch's LMSR cost between the YES group and the NO group by
   their **Shapley values**. The YES group pays the average of what it would
   pay going first and going second. Because LMSR cost depends only on the
   start and end states, the two shares add up exactly to the batch's cost.
3. Gives everyone in a group the same price per share. Buyers pay
   `ceil(shares · p)` and sellers receive `floor(shares · p)`, so the market
   always collects at least what the curve charges.
4. Leaves out orders whose limits can't be met. **The program decides this, not
   whoever clears.** Within a group, the loosest limits always fill first, so a
   binary search finds the fewest strictest orders to drop.

Arriving first, last or faster gives no advantage, and nobody can reorder,
sandwich or censor orders inside a batch. A full batch of 32 orders that all
fail clears in about 645k compute units, under half of Solana's limit.

`clearing.rs` is pure Rust shared by the program, the SDK and the gateway. A
quote from the API is computed by the same code that will clear the order.

## Settlement

There is no admin key, no oracle committee and no resolver role.

- **Price markets.** Anyone may post a Pyth `PriceUpdateV2` account. The
  program checks:
  - the receiver program owns it and it is fully verified;
  - the feed id and exponent match the rule;
  - it was published after close and inside the window;
  - its confidence is within bounds.
  An earlier valid reading replaces a later one while the challenge window is
  open. The poster of the deciding reading earns the creator's keeper bounty.
  If no reading arrives, the market settles INVALID (every token redeems for
  half), but only after a grace period, so an in-time reading can always be
  posted first.
- **On-chain-state markets.** The first reading after close is final. The
  observation must be the only non-compute-budget instruction in its
  transaction and must be top-level (checked through the instructions sysvar and
  stack height), so the observer can't move the value and read it in one
  transaction. A closed account reads as zero. These markets suit accounts the
  observer doesn't control, such as escrow or fundraising accounts; anyone
  able to move the balance between transactions can still influence the result.
- **Questions.** Proposal, doubling disputes, then a staked commit–reveal vote.
  Losing bonds and stakes pay the winners. On a tie, or when nobody bonded the
  result, everything is returned. A Question market's vault is capped at 25×
  its proposal bond, so the value at stake stays within what disputes can
  defend.

## Keepers

Clearing batches, delivering orders, posting readings, settling and paying out
bonds and votes are all permissionless. `predicant keeper` does all of it and
earns:

- 20% of each batch's fees;
- the keeper bounty, which goes to whoever posts the deciding reading.

Anyone can run a keeper. If nobody does, users can do every step themselves.

## The gateway is optional

`predicant-gateway`:

- indexes markets, batches and program events into memory and, optionally,
  MongoDB;
- serves REST, a WebSocket stream, an MCP endpoint for AI agents and an OpenAPI
  document;
- builds unsigned transactions.

It never holds user keys. Events are accepted only from the Predicant program's
own invocation frames, so another program in the same transaction can't forge
history. `predicant-gateway reindex` rebuilds the cache from the chain. The web
app falls back to reading Solana directly when no gateway answers.

An operator may sell bulk data (every fill) with **x402 V2** on Solana,
self-facilitated. The gateway only co-signs a transaction that transfers the
exact price in USDC from someone else's account to the operator, with a capped
compute budget.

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
  checked on-chain by the secp256r1 precompile, so no server holds anything.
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
  come back to the wallet but do not refill the budget. Agents can buy only: selling moves outcome
  tokens, which the role does not allow.

The web app's Agents page creates the wallet, funds it, gives and stops budgets; `web/tools/agent`
is the agent's side. A LiteSVM test runs both programs end to end (`web/README.md`).

## Solana features used

| Feature | Where |
|---|---|
| Alpenglow finality (mainnet since 2026-10-21) | The CLI and web app measure how long each transaction takes to be processed, confirmed and finalized. |
| 200 ms slots | Batch windows are counted in slots (10 slots ≈ 2 s). |
| Token-2022 metadata | YES/NO tokens carry their own on-chain metadata, with no extra metadata program. |
| Pyth pull oracle (receiver program) | Verified price readings, checked on-chain. |
| Instructions sysvar and stack height | On-chain-state observations must be alone in their transaction. |
| Anchor 1.x | Program and IDL. LiteSVM runs every test against the compiled program. |
| x402 V2 | Paid bulk data for agents, settled in USDC on Solana. |
| secp256r1 precompile (passkeys) and Swig | Agent budgets owned by a passkey and enforced on-chain. |

## Known limits

- **Unaudited.** This is a hackathon build. Use devnet.
- **Pyth sponsored feeds.** On devnet only SOL/USD's sponsored account updates
  continuously; other feeds need a reading posted through Pyth's pull flow.
- **Question markets** rely on bonded participants and voters showing up. The
  vault cap bounds what can be at stake.
- **Upgrade authority.** The devnet deployment keeps it during the hackathon.
  The plan is to remove it (`solana program set-upgrade-authority --final`)
  once the code is reviewed, after which nobody can change the program.
