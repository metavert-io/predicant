# Predicant adversarial batch simulation

Date: 2026-12-02. Branch `web-witness`, with the single-price and canonical-exclusion changes to
`programs/predicant/src/clearing.rs` and `lmsr.rs` (commit 99d61d8). Mitigations adopted from this
report are noted at the end.

## Summary

| # | Strategy | Profitable / harmful? | Recommended mitigation |
|---|---|---|---|
| 1 | Honest baseline | LP pays the information cost (−0.1 b to −0.8 b per market at 0–200 bps); fees recover part of it | b at least 25× the typical order; 200 bps default is reasonable |
| 2a | Displacement with a real order | Never profitable, but cheap censorship: costs only the fee on two legs (≈ 0.0004·b at 200 bps, 0 at 0 bps) | See 2b fix; tighter slippage makes it cheaper, not harder |
| 2b | Displacement with an order that can never fill | Free in the canonical-order `find_mask`: 210 of 216 slippage-limited victim settings displaced at zero trading fee | Re-admission pass in `find_mask` (section 7); placement fee makes it cost one fee |
| 3 | Ride-along sandwich | Profitable for an outsider when victim size / b > 4 × fee rate (> 2 × rate with anticipation); takes the victim's whole slippage headroom | Default slippage 2%, cap 5%; b ≥ 1/(2·rate) × typical order (25× at 200 bps) |
| 3 | In-batch front-running | Impossible: same side, same batch, same price (max gap 1.0e-6/share over all runs) | None needed |
| 4 | Capacity spam | 32 never-filling orders block a batch for 64 Solana fees (≈ $0.048 at $150/SOL): $43/h at 10-slot batches, $2.9/h at 150-slot. Self-crossing filled spam is free at 0 bps | Placement fee 0.01 USDC, burned; clear_reward ≤ placement fee; short batches |
| 5 | Creator self-trading | Creator threshold v/b > 0.01 instead of 0.06 (200 bps); a creator who also clears pays no fee and profits at any size; a placement fee paid to the LP is free for the creator | Slippage defaults (the only bound that holds); burn the placement fee |
| 6 | Resolution race | LP loses ≈ b·ln(1/p) (0.68 b at p = 0.5) whenever the halt comes later than the trader's reaction (≈ 0.4–2 s); batch length does not help | Close at scheduled event start; refund orders placed after the evidence's fetch time |
| 7 | Clearing properties | Collateral conserved to the base unit in 454,327 batches. Permutation/tie failures (3,404 / 517) fixed by the change; `find_mask` still left out an order that could fill in ~4.7% of small random batches | Re-admission pass (940 → 2 in 20,000) |
| 8 | Complete-set extraction | Before: risk-free, up to 62.6 USDC on Codex's batch (b = 100). After: zero in every setting | Fixed by the single complementary price |

Recommended values: `order_fee` 0.01 USDC per order, burned (scale ≈ 0.01 × batch_slots/10 if the
minimum batch length exceeds 10 slots); `clear_reward` ≤ `order_fee`; default slippage 2%, hard cap
5%, never default a limit to the wallet balance; b ≥ 25 × median order at 200 bps; fee 200 bps
default; `close_ts` at or before the scheduled event start; re-admission pass in `find_mask`.

## Method

- Pricing and clearing are the program's own code (`predicant::lmsr`, `predicant::clearing::{find_mask, clear, fee}`, `predicant::state::{Order, side, order_state}`, `predicant::instructions::trade::KEEPER_SHARE_BPS`). Nothing is re-implemented.
- `src/lib.rs` adds only the bookkeeping of `place_order` / `clear_batch` / `claim_order`: escrow of buy limits and sell tokens, placement fee, vault ↔ escrow netting, 20% keeper / 80% creator fee split, clearing reward from a creator-funded reserve, refunds, mint/burn, solvency (vault ≥ max(YES, NO) supply). Every base unit and token is checked after every operation.
- `src/legacy_clearing.rs` = `clearing.rs` at commit ec0248d (Shapley split, first violator by index), for before/after comparisons.
- 6 decimals; min order 1 share; 32 orders/batch; b in USDC. Victim limits follow the SDK quote rule (quote with the pending batch, then amount + fee + slippage); "none" = limit 1.25 × shares.
- Solana: 0.000005 SOL (also 0.00002) per tx, one order per tx plus one claim tx per order; $150/SOL where dollars are shown.
- Run: `cargo run -p predicant-sim --profile server -- all` (≈ 5 s) → `out/*.csv`, `out/tables.md`. `cargo test -p predicant-sim`.

## 1. Honest baseline

30 seeded markets per cell, 200 batches, Poisson(3) orders/batch. True π uniform in [0.05, 0.95].
30% informed (signal π ± 0.05, trade half the gap, ≤ 2,000 shares), 70% noise (log-normal, median 20
shares). Half 1% slippage, half 5%. LP P&L = fee income + vault left after redemption − subsidy.

| b | fee | LP P&L / b at p0 = 0.1 / 0.5 / 0.9 | LP fee income (p0 = 0.5) | mean abs price error, 2nd half |
|---|---|---|---|---|
| 100 | 0 | −0.65 / −0.28 / −0.41 | 0 | 0.107 |
| 100 | 200 | +0.08 / +0.28 / −0.07 | 35 | 0.112 |
| 1000 | 0 | −0.59 / −0.23 / −0.37 | 0 | 0.025 |
| 1000 | 200 | −0.52 / −0.13 / −0.26 | 73 | 0.025 |
| 1000 | 700 | −0.54 / +0.12 / −0.60 | 257 | 0.025 |
| 10000 | 200 | −0.82 / −0.11 / −0.73 | 319 | 0.017 |

Honest orders left out because co-batched flow moved the price past their limit (200 bps):

| b | 0.5% | 1% | 2% | 3% | 5% |
|---|---|---|---|---|---|
| 100 | 37% | 34% | 30% | 26% | 20% |
| 1000 | 24% | 18% | 10% | 6.9% | 2.9% |
| 10000 | 11% | 8.7% | 6.3% | 4.4% | 2.1% |

## 2. Displacement

### 2a. With an order that fills

| b | p0 | slippage | attacker size | attacker cost at 0 / 200 / 700 bps |
|---|---|---|---|---|
| 1000 | 0.5 | 1% | 41 shares (0.041 b) | 0 / 0.41 / 1.47 USDC |
| 1000 | 0.5 | 5% | 203 shares (0.20 b) | 0 / 2.02 / 7.26 |
| 1000 | 0.1 | 1% | 23 shares | 0 / 0.08 / – |
| 1000 | 0.9 | 1% | 218 shares | 0 / 0.72 / – |
| 10000 | 0.5 | 1% | 405 shares | 0 / 4.05 / 14.52 |
| any | any | none | impossible | – |

Attacker size ≈ 2·s·b/(1 − p), independent of the victim's size; cost = the fee on two legs. Never
profitable; censorship at ≈ 0.0004·b per victim at 200 bps, free at 0 bps.

### 2b. With an order that can never fill

The attacker adds a NO sell asking 1.0/share. It raises the single batch price. `find_mask` trims
YES buys first, so the victim is left out, then trims NO sells, so the attacker is left out too. Both
are refunded, no trading fee. 210 of 216 slippage-limited settings displaced.

```
b = 1000, 50/50, 200 bps
#0: BUY  YES shares=10,000,000 limit=5,113,125 (0.5113/share)   victim, 1% slippage
#1: SELL NO  shares=41,000,000 limit=41,000,000 (1.0000/share)  never fills
legacy: 0b11   canonical: 0b11   with re-admission: 0b10 (victim fills)
```

## 3. Ride-along and sandwich

Best outsider P&L, b = 1000, p0 = 0.5, USDC (victim's extra cost as % of what it paid alone):

| fee | victim v (v/b) | 1% | 5% | no slippage |
|---|---|---|---|---|
| 0 | 10 (0.01) | 0.05 (1.0%) | 0.25 (5.0%) | 4.99 (99.5%) |
| 0 | 100 (0.1) | 0.50 (1.0%) | 2.49 (4.9%) | 48.75 (95%) |
| 200 | 10 (0.01) | 0 | 0 | 0 |
| 200 | 100 (0.1) | 0.30 (1.0%) | 1.50 (4.8%) | 25.13 (92%) |
| 200 | 1000 (1.0) | 5.51 (0.95%) | 27.27 (4.7%) | 360.9 (60%) |
| 700 | 100 (0.1) | 0 | 0 | 0 |
| 700 | 1000 (1.0) | 4.30 (0.93%) | 23.48 (4.9%) | 313.8 (56%) |

Ride-along earns ≈ p(1−p)·(v/2b − 2·rate) per attacker share, so it is profitable iff v/b > 4 × rate;
with anticipation of the victim's order, v/b > 2 × rate. When it pays, the attacker scales up until the
victim's limit binds: the victim loses its whole slippage headroom.

## 4. Capacity spam

| deterrent | amount | attacker / batch | per hour, 10-slot | per hour, 150-slot | creator-attacker / batch | honest cost, 20-share order |
|---|---|---|---|---|---|---|
| none | – | $0.048 | $43 | $2.9 | $0.048 | 0 |
| placement fee to LP | 0.01 | $0.368 | $331 | $22 | $0.048 | 0.010 |
| placement fee burned | 0.001 | $0.080 | $72 | $4.8 | $0.080 | 0.001 |
| placement fee burned | 0.01 | $0.368 | $331 | $22 | $0.368 | 0.010 |
| placement fee burned | 0.05 | $1.648 | $1,483 | $99 | $1.648 | 0.050 |
| deposit forfeited if left out, 0 bps | any | $0.048 | $43 | $2.9 | $0.048 | 0.08 × amount |

A forfeitable deposit alone fails (the spammer switches to self-crossing filled orders). A placement
fee paid to the LP is free for the creator. Clearing reward: a keeper can place one 1-share order per
batch, clear it and collect the reward, so keep clear_reward ≤ order_fee.

## 5. Creator self-trading

| fee | role | min v/b, 5% | P&L at v = 0.1 b, 5% / none | at v = 0.3 b, 5% / none |
|---|---|---|---|---|
| 200 | outsider | 0.06 | 1.50 / 25.1 | 6.43 / 115.4 |
| 200 | creator | 0.01 | 2.29 / 43.4 | 7.20 / 132.9 |
| 200 | creator + keeper | ≤ 0.002 | 2.49 / 48.3 | 7.43 / 137.3 |
| 700 | outsider | 0.15 | 0 / 0 | 3.96 / 61.4 |
| 700 | creator + keeper | ≤ 0.002 | 2.48 / 47.0 | 7.39 / 133.6 |

Fee level and b cannot fix this; only the victim's limit bounds it.

## 6. Latency race at resolution

| p before | LP loss / b at 0 / 200 / 700 bps | b·ln(1/p) |
|---|---|---|
| 0.1 | 2.301 / 2.274 / 2.208 | 2.303 |
| 0.5 | 0.692 / 0.682 / 0.657 | 0.693 |
| 0.9 | 0.105 / 0.104 / 0.099 | 0.105 |

Expected LP loss, b = 1000, p = 0.5, 200 bps, by halt delay D and reaction time:

| D | react ~0.5 s | ~2 s | ~10 s |
|---|---|---|---|
| 0.4 s | 0.47 b | 0.18 b | 0.04 b |
| 1 s | 0.62 b | 0.31 b | 0.08 b |
| 5 s | 0.68 b | 0.63 b | 0.28 b |
| 30 s | 0.68 b | 0.68 b | 0.65 b |

The LP loses ≈ b·ln 2 whether information jumps or drifts during an event; fees recover 15–50%.
Closing at the scheduled start makes it 0 for the event window.

## 7. Clearing properties and conservation

Conservation: 50,694 markets, 454,327 batches, 528,421 ledger checks, 0 violations.

| check | before (ec0248d) | canonical order (99d61d8) | + re-admission |
|---|---|---|---|
| `find_mask` result rejected by `clear` | 0 | 0 | 0 |
| leaves out an order that could fill | 921 (4.6%) | 940 (4.7%) | 2 |
| valid mask with fewer exclusions exists (cross-group choice) | 114 | 116 | 118 |
| permutation changes fills or prices (20,000 × 4 shuffles) | 3,404 | 0 | 0 |
| identical orders treated differently (5,000) | 517 | 0 | 0 |
| YES + NO ≠ 1 when both sides sell or both buy (20,000) | 6,284 | 0 | 0 |

## 8. Complete-set extraction

Before (Shapley split), best profit USDC for b = 100 / 1000 / 10000:

| victim / b | 0 bps | 200 bps | 700 bps |
|---|---|---|---|
| 0.5 | 0.02 / 0.16 / 1.58 | 0 | 0 |
| 2 | 2.83 / 28.3 / 283 | 1.24 / 12.4 / 124 | 0 |
| 10 | 62.6 / 626 / 6,262 | 61.2 / 612 / 6,119 | 57.6 / 576 / 5,764 |

After: YES + NO = 1.000000, best profit 0 in all 648 settings.

## Limitations

Agents are stylised (absolute LP P&L depends on them; thresholds in 2–5 do not). The attacker is
assumed to see pending orders and, for front-running variants, to anticipate flow; there is no
competition between attackers. The spam timeline assumes the spammer always wins the race to open a
batch. Dollar figures use $150/SOL and one order per transaction.

## Adopted

- Placement fee burned (not paid to the LP); default 0.01 USDC.
- clear_reward ≤ order_fee, enforced at creation.
- Re-admission pass in `find_mask`.
- Evidence-halted web markets refund orders placed after the evidence's first fetch time.
- Default slippage 2% (cap 5%) in the CLI and app; templates close trading at the scheduled start.
