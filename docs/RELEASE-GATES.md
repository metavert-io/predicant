# Release gates

Three gates from the external literature review's priority experiments (§9,
items 1–3), run against the compiled program (`target/deploy/predicant.so`) in
LiteSVM. Source: `crates/predicant-sdk/tests/gates.rs`.

```sh
export PATH=$HOME/.local/share/solana/install/active_release/bin:$PATH
anchor build   # or an up-to-date target/deploy/predicant.so
cargo test -p predicant-sdk --test gates -- --nocapture --test-threads=1
# one gate:  ... --test gates g1   (or g2, g3)
# the two known-bug tests:  ... --test gates -- --ignored
```

Last run: 15 passed, 2 ignored (the ignored tests are program bugs, below),
about 2 minutes single-threaded. Invariants are assertions; the tables below
are copied from that run's `--nocapture` output. Amounts are in collateral
units (USDC, 6 decimals); b is the LMSR liquidity parameter; every market
opens at 0.50.

## Findings

1. **Clearing can exceed the compute limit** (test
   `g2_bug_every_full_batch_clears_within_compute`, ignored). Some full
   32-order batches need more than 1,400,000 compute units to clear
   (`clearing.rs` `find_mask`:296 and `readmit`:255, run by `trade.rs`
   `clear_batch`:299). Nobody can clear such a batch until it goes stale
   (1,500 slots after close, ~10 minutes); then every order is refunded and
   batches behind it wait (`ClearOutOfOrder`). Cost to cause it: 32 placement
   fees. 3 of 9 tried patterns hit it; the existing
   `worst_case_batch_fits_the_compute_budget` test covers only an all-hopeless
   batch, which is cheap.
2. **Exclusion is size-blind** (test
   `g1_bug_a_large_unfillable_order_cannot_exclude_a_fillable_one`, ignored).
   One large buy with a per-share limit looser than (or equal to) a victim's,
   too large to fill at its own price impact, gets the victim left out of the
   batch too: `check_exclusions` (`clearing.rs`:233) forbids filling a stricter
   order while a looser one in its group is out, and `readmit` (:255) only
   retries the loosest left-out tier. Cost: one placement fee, the limit is
   refunded. This contradicts `readmit`'s stated aim ("an order that could
   never fill could push a victim out"); the cross-group version of that attack
   is handled (G1.T last row).
3. **Restart hazard for witnesses.** `slash_witness` (`witness.rs`:172)
   slashes two statements with the same URL, check and second whose result
   *or* page bytes differ. A witness that restarts and re-fetches within the
   same second, getting the same result but different bytes (a timestamp on the
   page), loses its stake. The module comment (`witness.rs`:3) says
   "different result". Witness software must never sign two fetches in one
   second.
4. **Docs drift:** `docs/ARCHITECTURE.md`:92 says the placement fee goes "to the
   LP"; the program burns it (G2.S confirms).

## Gate 1: exact execution replay of cross-batch sandwiches

What it tests: an attacker who knows a victim's YES buy trades around it;
the victim's execution and the attacker's net collateral change are compared
with the same victim order and no attacker, on fresh validators. Net includes
placement fees (burned), trading fees, the clearer's share and clearing reward
when the attacker clears, and the program's rounding. Sequences:

- `across-3` (the review's): attacker buys in batch N, victim buys in N+1,
  attacker sells in N+2. Needs advance knowledge of the victim's order.
- `across-2`: attacker buys in N, sells into the victim's batch N+1.
- `join`: the victim's order has landed in a collecting batch (public
  on-chain); the attacker buys in the same batch and sells in the next.
- `join-max`: `join` with the largest attacker size that still lets the
  victim fill, and an attacker per-share limit no looser than the victim's.

Grid: b ∈ {10, 100, 1000}; attacker size A ∈ {0.1, 0.5, 1}·b; victim size V ∈
{0.1, 1}·b; victim limit = its own lone quote (cost + fee) plus 0.5%, 2%, 5%,
or the program maximum (~1.02 per share, i.e. no protection); fee rate ∈ {0,
200, 700} bps. Placement fee 0.01, clearing reward 0.01. 216 runs per
sequence, 63 for `join-max`, each with its own no-attacker baseline.

Asserted on every run: the victim never pays more than its limit plus the
placement fee; an excluded victim is refunded all but the placement fee; when
the victim fills, the attacker's gross gain equals the victim's extra pre-fee
cost to within 2 base units (the market keeps the rounding); the LP is never
worse off beyond the clearing rewards of the attacker's extra batches; with
the victim excluded, the attacker always loses.

**The review's example (G1.0).** The program reproduces the idealized
arithmetic to within 3 base units:

| run | attacker net | victim extra | victim fills | attacker SOL spent (lamports: tx fees + account rent) |
|---|---|---|---|---|
| review's idealized model (f64, no rounding) | +1.030235 | +1.064767 | yes | - |
| program, no placement fee | +1.030232 | +1.064766 | yes | 34072240 |
| program, placement fee 0.01 | +1.010232 | +1.064766 | yes | 34072240 |
| program, placement fee 0.01, attacker also clears | +1.056560 | +1.064766 | yes | 34102240 |

The SOL is mostly rent for token accounts and the batch accounts the attacker
opened (batch rent is returned by `close_batch`). Selling before the buy is
claimed fails; claiming is permissionless.

**Grid summaries** (18 runs per row: b × A × V):

| variant | slippage | fee bps | runs | victim excluded | attacker profitable | max attacker net | max victim extra (as % of alone) |
|---|---|---|---|---|---|---|---|
| across-3 | 0.5% | 0 | 18 | 18 | 0 | -0.020001 | 0.00% |
| across-3 | 0.5% | 200 | 18 | 18 | 0 | -0.029995 | 0.00% |
| across-3 | 0.5% | 700 | 18 | 18 | 0 | -0.054981 | 0.00% |
| across-3 | 2.0% | 0 | 18 | 18 | 0 | -0.020001 | 0.00% |
| across-3 | 2.0% | 200 | 18 | 18 | 0 | -0.029995 | 0.00% |
| across-3 | 2.0% | 700 | 18 | 18 | 0 | -0.054981 | 0.00% |
| across-3 | 5.0% | 0 | 18 | 12 | 6 | +22.804157 | 4.86% |
| across-3 | 5.0% | 200 | 18 | 12 | 5 | +21.920377 | 4.81% |
| across-3 | 5.0% | 700 | 18 | 12 | 3 | +19.710927 | 4.69% |
| across-3 | max | 0 | 18 | 0 | 18 | +193.531816 | 44.53% |
| across-3 | max | 200 | 18 | 0 | 17 | +185.788096 | 43.87% |
| across-3 | max | 700 | 18 | 0 | 9 | +166.428799 | 42.29% |

| variant | slippage | fee bps | runs | victim excluded | attacker profitable | max attacker net | max victim extra (as % of alone) |
|---|---|---|---|---|---|---|---|
| across-2 | 0.5% | 0 | 18 | 18 | 0 | -0.020001 | 0.00% |
| across-2 | 0.5% | 200 | 18 | 18 | 0 | -0.029995 | 0.00% |
| across-2 | 0.5% | 700 | 18 | 18 | 0 | -0.054981 | 0.00% |
| across-2 | 2.0% | 0 | 18 | 15 | 3 | +11.937745 | 1.93% |
| across-2 | 2.0% | 200 | 18 | 15 | 3 | +10.972943 | 1.90% |
| across-2 | 2.0% | 700 | 18 | 15 | 3 | +8.560938 | 1.85% |
| across-2 | 5.0% | 0 | 18 | 12 | 5 | +11.937745 | 2.44% |
| across-2 | 5.0% | 200 | 18 | 12 | 5 | +10.972943 | 2.41% |
| across-2 | 5.0% | 700 | 18 | 12 | 3 | +8.560938 | 2.35% |
| across-2 | max | 0 | 18 | 0 | 17 | +110.924071 | 23.33% |
| across-2 | max | 200 | 18 | 0 | 16 | +102.280381 | 23.04% |
| across-2 | max | 700 | 18 | 0 | 9 | +80.671159 | 22.33% |

| variant | slippage | fee bps | runs | victim excluded | attacker profitable | max attacker net | max victim extra (as % of alone) |
|---|---|---|---|---|---|---|---|
| join | 0.5% | 0 | 18 | 18 | 0 | -0.020001 | 0.00% |
| join | 0.5% | 200 | 18 | 18 | 0 | -0.029995 | 0.00% |
| join | 0.5% | 700 | 18 | 18 | 0 | -0.054981 | 0.00% |
| join | 2.0% | 0 | 18 | 15 | 3 | +10.945623 | 1.77% |
| join | 2.0% | 200 | 18 | 15 | 3 | +10.095894 | 1.75% |
| join | 2.0% | 700 | 18 | 15 | 3 | +7.971574 | 1.69% |
| join | 5.0% | 0 | 18 | 12 | 5 | +10.945623 | 2.43% |
| join | 5.0% | 200 | 18 | 12 | 5 | +10.095894 | 2.41% |
| join | 5.0% | 700 | 18 | 12 | 3 | +7.971574 | 2.35% |
| join | max | 0 | 18 | 0 | 17 | +96.755907 | 23.13% |
| join | max | 200 | 18 | 0 | 16 | +89.664467 | 22.85% |
| join | max | 700 | 18 | 0 | 9 | +71.935867 | 22.15% |

`join-max` (runs per row vary: in 9 of 72 cells, all at b = 10, not even one
whole share fits inside the victim's limit, so no attack):

| variant | slippage | fee bps | runs | victim excluded | attacker profitable | max attacker net | max victim extra (as % of alone) |
|---|---|---|---|---|---|---|---|
| join-max | 0.5% | 0 | 4 | 0 | 4 | +3.076470 | 0.50% |
| join-max | 0.5% | 200 | 4 | 0 | 3 | +2.835581 | 0.49% |
| join-max | 0.5% | 700 | 4 | 0 | 2 | +2.313616 | 0.50% |
| join-max | 2.0% | 0 | 5 | 0 | 5 | +12.351857 | 2.00% |
| join-max | 2.0% | 200 | 5 | 0 | 5 | +11.493526 | 2.00% |
| join-max | 2.0% | 700 | 5 | 0 | 3 | +9.393200 | 1.99% |
| join-max | 5.0% | 0 | 6 | 0 | 6 | +30.933988 | 5.00% |
| join-max | 5.0% | 200 | 6 | 0 | 5 | +28.942344 | 4.99% |
| join-max | 5.0% | 700 | 6 | 0 | 3 | +23.690487 | 5.00% |
| join-max | max | 0 | 6 | 0 | 6 | +366.274371 | 92.41% |
| join-max | max | 200 | 6 | 0 | 6 | +346.641987 | 90.60% |
| join-max | max | 700 | 6 | 0 | 3 | +297.561028 | 86.24% |

Reading the grid:

- The victim's limit bounds the harm: the victim's extra cost never exceeded
  its slippage allowance. A fixed-size attacker usually breaks a tight limit
  (victim refunded, attacker loses its round trip); none of the 162 runs at
  0.5% was profitable for a fixed size.
- An attacker who sizes its order to the victim's limit (`join-max`) and only
  needs to see a landed order captures almost all of the allowance (0.45–0.50%
  of the victim's cost at 0.5%, ~2% at 2%, ~5% at 5%) wherever one whole share fits. Unprofitable
  `join-max` cells are small victims (V = b/10) where placement and trading
  fees exceed the allowance.
- With no slippage protection (limit at the program maximum), extraction was
  up to 92% of the victim's lone cost.
- Higher fee rates shrink the profitable region (e.g. `across-3` at the
  maximum limit: 18/18 profitable at 0 bps, 9/18 at 700 bps).

**Roles (G1.R):** attacker as trader, trader + clearer, or creator/LP + trader
+ clearer (it gets back the trading fees, its own and the victim's, and pays
its own clearing rewards). `join`, A = b/2, V = b. As LP, a failed attempt
costs only the two placement fees.

| b | fee bps | slippage | roles | victim fills | victim extra | attacker net (all roles) |
|---|---|---|---|---|---|---|
| 10 | 200 | 2.0% | trader | no | +0.000000 | -0.069237 |
| 10 | 200 | 2.0% | trader+clearer | no | +0.000000 | -0.039391 |
| 10 | 200 | 2.0% | LP+trader+clearer | no | +0.000000 | -0.020000 |
| 10 | 200 | max | trader | yes | +0.517584 | +0.461226 |
| 10 | 200 | max | trader+clearer | yes | +0.517584 | +0.497920 |
| 10 | 200 | max | LP+trader+clearer | yes | +0.517584 | +0.517007 |
| 10 | 700 | 2.0% | trader | no | +0.000000 | -0.192323 |
| 10 | 700 | 2.0% | trader+clearer | no | +0.000000 | -0.137859 |
| 10 | 700 | 2.0% | LP+trader+clearer | no | +0.000000 | -0.020000 |
| 10 | 700 | max | trader | yes | +0.509976 | +0.362723 |
| 10 | 700 | max | trader+clearer | yes | +0.509976 | +0.441153 |
| 10 | 700 | max | LP+trader+clearer | yes | +0.509976 | +0.532956 |
| 100 | 200 | 2.0% | trader | no | +0.000000 | -0.512349 |
| 100 | 200 | 2.0% | trader+clearer | no | +0.000000 | -0.393881 |
| 100 | 200 | 2.0% | LP+trader+clearer | no | +0.000000 | -0.020000 |
| 100 | 200 | max | trader | yes | +5.175853 | +4.792277 |
| 100 | 200 | max | trader+clearer | yes | +5.175853 | +4.979221 |
| 100 | 200 | max | LP+trader+clearer | yes | +5.175853 | +5.260082 |
| 100 | 700 | 2.0% | trader | no | +0.000000 | -1.743215 |
| 100 | 700 | 2.0% | trader+clearer | no | +0.000000 | -1.378573 |
| 100 | 700 | 2.0% | LP+trader+clearer | no | +0.000000 | -0.020000 |
| 100 | 700 | max | trader | yes | +5.099766 | +3.807248 |
| 100 | 700 | max | trader+clearer | yes | +5.099766 | +4.411552 |
| 100 | 700 | max | LP+trader+clearer | yes | +5.099766 | +5.419567 |

**Split orders and opposite groups (G1.S, G1.O):** b = 100, A = 50, V = 100,
200 bps. Splitting changes nothing but the extra placement fees (asserted);
the three routes below are the same trade to the base unit (asserted).

| attacker pieces | attacker gross (before fees) | attacker net | victim extra |
|---|---|---|---|
| 1 | +5.206289 | +4.792277 | +5.175853 |
| 2 | +5.206288 | +4.772274 | +5.175853 |
| 5 | +5.206285 | +4.712270 | +5.175853 |
| 10 | +5.206280 | +4.612260 | +5.175853 |

| attacker route | attacker gross | attacker net | victim extra |
|---|---|---|---|
| buy YES with victim, sell YES next batch | +5.206289 | +4.792277 | +5.175853 |
| buy YES with victim, buy NO next batch + merge | +5.206289 | +4.792277 | +5.175853 |
| mint sets, sell NO with victim, sell YES next batch | +5.206289 | +4.792277 | +5.175853 |

A victim splitting its own order into four paid 62.492600 against 62.492597 in
one (placement fees aside).

**Ties and cross-group pushes (G1.T):** b = 100, victim buys 10 at 2%
slippage; the attacker adds a 100-share YES buy.

| attacker order | attacker fills | victim fills | victim cost vs alone | attacker cost |
|---|---|---|---|---|
| YES buy, looser per-share limit | no | no (refunded) | n/a | 0.010000 |
| YES buy, equal per-share limit (tie) | no | no (refunded) | n/a | 0.010000 |
| YES buy, stricter per-share limit | no | yes | +0.000000 | 0.010000 |
| NO sell asking 1.0/share | no | yes | +0.000000 | 0.010000 |

The first two rows are finding 2. The tie row follows the documented rule
(equal limits are kept or dropped together).

## Gate 2: admission and censorship

**Permutations (G2.P).** All 720 arrival orders of a fixed 6-order set (YES
and NO buys and sells, a tie, a trimmed group) cleared identically on-chain:
same state, amount and fee for every order, same prices (asserted). The same
clearing code off-chain gave identical results for all 40,320 orders of an
8-order set.

| order | side | buy | shares | limit | state | amount | fee |
|---|---|---|---|---|---|---|---|
| 0 | YES | true | 40 | 26.400000 | filled | 22.474385 | 0.196939 |
| 1 | YES | true | 20 | 12.000000 | excluded | 0.000000 | 0.000000 |
| 2 | YES | true | 10 | 6.000000 | excluded | 0.000000 | 0.000000 |
| 3 | NO | true | 15 | 6.750000 | filled | 6.572106 | 0.073853 |
| 4 | YES | false | 10 | 5.000000 | filled | 5.618596 | 0.049235 |
| 5 | NO | false | 10 | 0.000000 | filled | 4.381403 | 0.049235 |

**The 32-order cap (G2.A).** 40 buy orders arrive for one batch in different
orders. The first 32 land; the rest fail with `BatchFull` and never appear
on-chain. Canonical ordering holds only inside the admitted set: which 32 are
admitted is first-come, and all 7 arrival orders produced a different set of
fills.

| arrival | admitted | rejected (BatchFull, never on-chain) | filled | excluded + refunded | YES price |
|---|---|---|---|---|---|
| index order | 32 | 8 | 18 | 14 | 0.539830 |
| reverse | 32 | 8 | 19 | 13 | 0.552119 |
| loosest limits first | 32 | 8 | 22 | 10 | 0.554562 |
| strictest limits first | 32 | 8 | 16 | 16 | 0.509997 |
| shuffle seed 1 | 32 | 8 | 18 | 14 | 0.527445 |
| shuffle seed 2 | 32 | 8 | 18 | 14 | 0.547217 |
| shuffle seed 3 | 32 | 8 | 20 | 12 | 0.544759 |

Asserted for every order: rejected costs nothing; excluded is refunded all but
the placement fee; filled pays amount + fee + placement fee.

**Stuffing (G2.S).** One attacker takes all 32 places with one-share buys at 1
base unit (can't fill). The victim's order is rejected. Cost per batch is
exactly 32 placement fees (asserted); no clearing reward is paid.

| placement fee | attacker collateral cost per batch | attacker SOL per batch (lamports, after closing the batch) | victim's order | clear compute units | clearing reward paid |
|---|---|---|---|---|---|
| 0.000000 | 0.000000 | 160000 | rejected: BatchFull | 266209 | 0.000000 |
| 0.001000 | 0.032000 | 160000 | rejected: BatchFull | 276350 | 0.000000 |
| 0.010000 | 0.320000 | 160000 | rejected: BatchFull | 270295 | 0.000000 |
| 0.100000 | 3.200000 | 160000 | rejected: BatchFull | 274780 | 0.000000 |

A creator may set the placement fee to 0, which makes stuffing cost only
transaction fees. Sustained censorship costs 32 × placement fee per batch
(1,800 batches an hour at 5-slot batches and 400 ms slots) only if the
attacker wins every race to open a batch; that race is not simulated.
Finding 2 is cheaper: one order excludes one victim group for one batch.

**Stale refunds (G2.R).** A batch cleared 1,500 slots after close fills
normally; at 1,501 every order is refunded (placement fee kept), and the
clearer gets nothing (asserted).

| cleared at | order state | trader cost | keeper paid |
|---|---|---|---|
| close + 1500 | filled | 5.309461 | 0.019975 |
| close + 1501 | excluded (stale) | 0.010000 | 0.000000 |

**Compute (G2.C).** Full batches built to make the exclusion search work hard
(b = 20, 200 bps). Three patterns exceed the limit (finding 1); the stale path
then clears them (asserted).

| pattern | normal clear | filled | stale clear after 1,501 slots |
|---|---|---|---|
| 32 YES buys, distinct limits, none can fill | 374626 CU | 0 | not needed |
| 32 YES buys, limits rising, about half fill | 547645 CU | 17 | not needed |
| alternating YES/NO, steps of 2% | 1233798 CU | 24 | not needed |
| 16 tied pairs | 530382 CU | 8 | not needed |
| alternating YES/NO, steps of 1% | exceeds 1,400,000 CU | - | 126685 CU, all 32 refunded; next batch waited 1,501 slots |
| alternating YES/NO, steps of 3% | 1225835 CU | 21 | not needed |
| alternating YES/NO, 10-share orders | exceeds 1,400,000 CU | - | 125255 CU, all 32 refunded; next batch waited 1,501 slots |
| YES block then NO block | 1239138 CU | 24 | not needed |
| alternating, sizes growing | exceeds 1,400,000 CU | - | 131185 CU, all 32 refunded; next batch waited 1,501 slots |

Compute numbers vary by a few thousand units between runs (fresh keys and
addresses).

## Gate 3: web-proof resolution

Configurations: every (n, k) the program accepts, f = n − k: 1/1, 2/2, 3/3
(f = 0), 4/3, 5/4 (f = 1). FinalResult mode, grace 3,600 s, max age 300 s,
challenge window 300 slots, keeper bounty 1 USDC. Challenges have no bond.

**Colluding witnesses (G3.C).** For c colluders out of n, all asserted: a
false claim posts iff c ≥ k; after it, only n − c ≤ f honest witnesses
remain, one short of the f + 1 a challenge needs, so the false claim settles;
a false challenge against a true claim forces INVALID iff c ≥ f + 1, and its
poster takes the bounty; no liar is slashable, because its false readings
carry different seconds from anything else it signed.

| n/k (f) | colluders c | false claim posts | honest left can void it | settles | false challenge voids a true claim (poster gets the bounty) | liar slashable |
|---|---|---|---|---|---|---|
| 1/1 (0) | 1 | yes | no | YES (false) | yes | no |
| 2/2 (0) | 1 | no | - | - | yes | no |
| 2/2 (0) | 2 | yes | no | YES (false) | yes | no |
| 3/3 (0) | 1 | no | - | - | yes | no |
| 3/3 (0) | 2 | no | - | - | yes | no |
| 3/3 (0) | 3 | yes | no | YES (false) | yes | no |
| 4/3 (1) | 1 | no | - | - | no | no |
| 4/3 (1) | 2 | no | - | - | yes | no |
| 4/3 (1) | 3 | yes | no | YES (false) | yes | no |
| 4/3 (1) | 4 | yes | no | YES (false) | yes | no |
| 5/4 (1) | 1 | no | - | - | no | no |
| 5/4 (1) | 2 | no | - | - | yes | no |
| 5/4 (1) | 3 | no | - | - | yes | no |
| 5/4 (1) | 4 | yes | no | YES (false) | yes | no |
| 5/4 (1) | 5 | yes | no | YES (false) | yes | no |

So "honest f + 1 challenge a colluding quorum" never happens: a quorum of k
colluders leaves exactly f honest witnesses. The design's protection is that
up to f colluders can't post a false claim at all. With f = 0 (1–3
witnesses) one witness can void any market, and the challenger is paid for
it.

**Scenario matrix (G3.M).** Rows for 4/3; the other four configurations gave
identical outcome, challenger and timing columns for every scenario.

| n/k (f) | scenario | true result | outcome | challenger net | trading halt → settlement | who can act next |
|---|---|---|---|---|---|---|
| 4/3 (1) | trustworthy source | YES | YES | - | 300 slots after the claim (~120 s at 400 ms) | anyone settles; bounty to the claimant |
| 4/3 (1) | honest contradiction (same minute) | YES | INVALID | +1.000000 USDC (bounty), −5000 lamports | 300 slots after the claim (~120 s at 400 ms) | anyone settles; bounty to the challenger |
| 4/3 (1) | mutable source: flips for 30 s inside the minute, reverts | YES | INVALID | +1.000000 USDC (bounty), −5000 lamports | 300 slots after the claim (~120 s at 400 ms) | anyone settles; bounty to the challenger |
| 4/3 (1) | mutable source: flips 120 s after the claim's readings | YES | YES | +0.000000 USDC, −5000 lamports | 300 slots after the claim (~120 s at 400 ms) | anyone settles; a later flip only counts as a retraction report (no effect on payout) |
| 4/3 (1) | source outage (every fetch fails) | unknown | INVALID | - | close − 15 s → close + grace (3600 s) | anyone settles INVALID and takes the bounty; witnesses paid for failed fetches |
| 4/3 (1) | coordinated silence (nobody posts) | YES | INVALID | - | close − 15 s → close + grace (3600 s) | anyone settles INVALID and takes the bounty; creator reclaims witness budget a day later |
| 4/3 (1) | claim censored until after close + grace | YES | INVALID | - | close − 15 s → close + grace (3600 s) | nobody can post evidence any more; anyone settles INVALID |
| 4/3 (1) | challenge censored past the window | in doubt | YES | +0.000000 USDC, −5000 lamports | 300 slots after the claim (~120 s at 400 ms) | delaying the challenge by the window (300 slots) keeps the claim |

Notes: challengers post no bond, so an honest challenger can't lose one to a
source that flips and reverts (the review's Augur-style case); the cost is a
transaction fee, and a successful challenge earns the bounty. A failed
challenge costs the fee only. FETCH_FAILED readings are refused as evidence
(`CheckDidNotHold`) but paid as service. "Trading halt" is when trading stops:
at the claim, or 15 s before close when nothing is posted; settlement is the
earliest moment `settle` succeeded (one slot or second earlier was refused,
asserted).

**Timing, stake reuse, restarts (G3.T).**

| case | result |
|---|---|
| reading fetched at T, posted at T + 300 s | accepted |
| reading fetched at T, posted at T + 301 s | refused (StatementTooOld); a fresh fetch is needed |
| claim posted at close + grace exactly | accepted; challenge still possible for 300 slots after it |
| before-deadline YES fetched at close − 5 s, posted max_age + 1 s later | refused (StatementTooOld) |
| same 4 witnesses (0.5 SOL stake each) listed by 10 markets; 3 colluders settle all 10 | all settled YES; stake unchanged; LP subsidies at risk 346.573620 USDC; poster earned 10.000000 USDC bounties |
| witness with a 7-day horizon listed by a market closing in 30 days | refused (WitnessHorizon) |
| 4/3: one witness restarts while the result appears | claim posted without it; it is paid for its reading after restart |
| 3/3: one witness restarts while the result appears | claim impossible while it is down; posted after it came back (before close + grace); it is paid for its reading after restart |
| restarted witness re-signs the same second, same result, different page bytes | slashable: yes (stake 0.5 SOL: half to reporter, half burned) |
| restarted witness re-signs one second later | slashable: no |

Stake reuse: the same stake backs every market that lists the witness, and a
false reading that isn't an equivocation can't be penalized, so stake size
says nothing about the value a false claim can move (the subsidies figure is
the LPs' maximum loss; traders' positions are on top of it). The horizon only
limits how far ahead a stake can be committed.

## What these tests do not show

- They run in one process against one simulated validator (LiteSVM). There
  is no network, no mempool or relay visibility, no transaction ordering by a
  leader, no priority fees, no Jito bundles, no dropped or delayed
  transactions, no leader censorship. Who wins a race to open a batch or to
  land the last order before a cutoff is decided by the test, not measured.
- Slot and wall-clock times are set by the test. Durations in seconds assume
  400 ms slots; real slot times vary.
- SOL costs are LiteSVM's fixed signature fee (5,000 lamports) and rent; no
  priority fees. Attacker capital cost, outside positions, other traders'
  reactions and the attacker's inventory risk between batches are not
  modeled. Every market opens at 0.50.
- The sandwich grid assumes the attacker knows the victim's order (for
  `across-*`, before it is placed). It does not estimate how often that
  information is available or how often attacks would happen.
- Witnesses are keys in the test; their honesty is scripted. Nothing here
  tests real fetching, real sources, clock skew between witnesses, or
  whether operators are independent. Gate 3 measures what the program does
  with signed readings, not whether readings are true.
- Off-chain components (keeper, gateway, web app, CLI quotes and default
  slippage limits) are not exercised.
