# Building on Predicant

Predicant's accounts and events are public, and nothing has to be asked of it
to build on them. There are two ways to use what happened on Predicant from
another program:

1. **Read Predicant's accounts on-chain.** Your program takes Predicant
   accounts as inputs, checks Predicant owns them and decodes them. It trusts
   only the Predicant program (and, until that program's upgrade authority is
   removed, whoever holds it).
2. **Attest from events.** Something off-chain (a gateway) reads Predicant's
   history, decides what it shows and signs a short statement; your program
   checks the signature. It trusts that signer and the index behind it.

The worked example is **badges** (`programs/predicant-badges`): a separate
Anchor program that mints non-transferable Token-2022 badges for things people
did on Predicant. Three badges use the first way and eleven the second.

| | Read accounts on-chain | Attest from events |
|---|---|---|
| Badges | Called It, Market Maker, Witness | First Prediction, Regular, High Roller, Long Shot, Sure Thing, Hat Trick, Polymath, Early Bird, Contrarian, Keeper, Settler |
| What it can see | State that exists now: a settled market, a token balance, a registered witness | Anything in the history: fills, prices paid, streaks, who cleared a batch or posted evidence |
| Who is trusted | The Predicant program (and its upgrade authority until it is final) | The attester key, and the gateway's reading of the chain |
| If the trusted party lies | It can't, short of a program upgrade | It can vouch for badges nobody earned (never for anything else) |
| Cost per claim | A few extra accounts | One ed25519 instruction (about 210 bytes) |

## 1. Reading Predicant accounts from another program

The badge program depends on the `predicant` crate with its `cpi` feature
(`programs/predicant-badges/Cargo.toml`), so it has Predicant's account types
and program id without linking its entrypoint. It never invokes Predicant, so it
has no access to Predicant's funds or state.

Every proof account goes through one function
(`programs/predicant-badges/src/lib.rs`, `predicant_account`):

```rust
fn predicant_account<T: AccountDeserialize>(ai: &AccountInfo) -> Result<T> {
    require_keys_eq!(*ai.owner, PREDICANT, BadgeError::NotPredicant);
    let data = ai.try_borrow_data()?;
    T::try_deserialize(&mut &data[..]).map_err(|_| error!(BadgeError::BadProofAccount))
}
```

The owner check is what makes the data mean anything: any program can create
an account with the same bytes. The discriminator check inside
`try_deserialize` then fixes the type, so a `Witness` can't pass as a `Market`.

What each on-chain badge reads:

- **Market Maker**: a `Market` whose `creator` is the claimant, `status` is
  SETTLED and `outcome` is YES or NO (not INVALID).
- **Witness**: a `Witness` whose `operator` is the claimant, still `active()`,
  with stake left (not slashed).
- **Called It**: a settled `Market` and a token account. The token account
  must be owned by the Token-2022 program (an account another program owns
  could say anything), hold the market's winning mint, belong to the claimant
  and hold at least one whole share. Redeeming burns the shares, so Called It
  has to be claimed first.

Things to get right when reading accounts:

- **Only current state is visible.** An account shows what is true now, not
  what happened. A burned token, a closed order or a past price is gone; that
  is what attestation is for.
- **State can be borrowed for a moment.** Someone could borrow winning shares,
  claim, and give them back in the same transaction. The badge program refuses
  to run unless the claim is a top-level instruction (stack height 1) in a
  transaction holding only compute-budget instructions, its own instructions
  and the voucher check (`require_alone`). Across separate transactions,
  holding is still only holding: someone who buys winning shares after
  settlement can claim Called It. That is accepted for a badge.
- **Layouts change with upgrades.** A reader built against one version of
  `predicant::state` must be rebuilt if Predicant's account layout changes.
  The program is upgradeable on devnet; the plan is to make it final.

## 2. Attesting from events

Most of what people do on Predicant leaves no account behind: an order is
filled and claimed, a batch is cleared, a reading decides a market. The
gateway already indexes Predicant's events (accepted only from Predicant's own
invocation frames, so another program can't forge them) and its trade rows.
`crates/predicant-gateway/src/badges.rs` computes every badge's progress from
them, earliest evidence first, so any gateway replaying the same chain reaches
the same evidence.

Categories (for Polymath) come from one function, `market_categories`: a
market's on-chain tags when it has `sports`, `weather` or `crypto` among them,
otherwise its rule (a price market is crypto; a web market by its sources'
hosts: weather.gov or open-meteo is weather; espn, mlb, nhl, nba or nfl is
sports).

When a badge is earned, `POST /v1/tx/claim-badge` returns a claim transaction
with two instructions after the compute limit:

1. The **ed25519 precompile** verifying the attester's signature over the
   voucher: `"predicant-badge-voucher-v1" ‖ badge program id ‖ badge ‖ tier ‖
   wallet ‖ evidence hash ‖ expiry` (`voucher::message`). The program id stops
   a voucher being used by another deployment; the wallet stops it being used
   by anyone else; the expiry (10 minutes from the gateway, at most an hour
   accepted on-chain) limits how long a leaked voucher is good for.
2. **`claim_attested`**, which reads the instruction just before it through
   the instructions sysvar, checks it is the ed25519 program verifying exactly
   one signature whose public key is the configured attester and whose message
   is the voucher for these arguments, and mints.

The program never verifies ed25519 itself; the runtime's precompile does, and
fails the whole transaction if the signature is wrong.

The **evidence hash** commits to the transaction signatures the badge rests
on: `sha256("predicant-badge-evidence-v1" ‖ badge ‖ tier ‖ wallet ‖ each
signature + "\n")` (`voucher::evidence_hash`). The gateway returns the
signatures with the claim, the receipt stores the hash, and anyone can fetch
those transactions and check that they show what the badge says.

The attester key lives in the program's single `Config` account, created once
by `init_config` and changed only by `set_attester`, both of which require the
badge program's upgrade authority. Setting it to the default key turns
attested badges off. There is no other administrator.

What attestation trusts, and what it doesn't:

- A stolen attester key can mint any attested badge to any wallet until the
  key is rotated. It can't touch funds, Predicant, on-chain badges, or anyone's
  existing badges, and every badge it mints names its evidence hash in the
  receipt, so forged ones can be found afterwards.
- The gateway decides what counts. Someone who trades with themselves can
  inflate order counts and volume; badges are recognition, not proof of skill,
  and nothing pays out on them.

## Making the token

Each badge is its own Token-2022 mint, one per wallet, badge and tier,
addressed `["mint", badge, tier, wallet]` under the badge program:

- 0 decimals, supply 1, mint authority removed after minting;
- **NonTransferable**: the token can't be sent on (the token program refuses
  every transfer);
- **MetadataPointer** to the mint itself and **TokenMetadata** in the mint:
  name ("Predicant Regular (Silver)"), symbol PBADGE, and a uri to
  `https://predicant.metavert.io/badges/<id>.json`, with extra fields for the
  badge, tier and proof kind; the metadata update authority is removed too;
- a **receipt** account `["receipt", badge, tier, wallet]` that makes the
  badge mintable once. Burning (the token program's own burn and close, signed
  by the owner) is final.

The person pays the network fee and rent: about 0.0081 SOL for the receipt,
mint and token account; a claim uses about 122,000 compute units. Closing the
token account after a burn returns its share of the rent.

## Checking a transaction someone else built

A claim transaction comes from a gateway, so the wallet holder shouldn't have
to trust the gateway either. Both clients decode the transaction before it is
signed and refuse it unless it holds only compute-budget instructions (capped
at 1.4 M units and 100,000 micro-lamports per unit), the one ed25519 check for
an attested claim, the wallet's own badge account, and exactly one claim for
the badge and tier asked for, by and paid for by that wallet alone:

- Rust: `predicant_badges::txcheck::check_claim` (used by `predicant badges claim`);
- TypeScript: `checkClaimTx` in `web/src/lib/badges.ts` (used by the Rewards
  page), tested against tampered transactions in `badges.test.ts`.

## Trying it

```sh
predicant badges --json                       # progress, what can be minted, what is held
predicant badges claim regular --tier bronze  # checked, then signed by your wallet
predicant badges burn regular --tier bronze --yes
```

The gateway serves `GET /v1/badges/{owner}` and `POST /v1/tx/claim-badge`, and
the MCP tools `badges` and `build_claim_badge` (see [API.md](API.md)). The web
app's Rewards page (the gift box in the header) does the same.
