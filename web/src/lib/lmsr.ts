/**
 * LMSR price math in floating point, for display and for suggesting limits.
 * Port of programs/predicant/src/lmsr.rs (which runs in I80F48 fixed point);
 * the program enforces the real numbers.
 *
 *   C(qY, qN) = max(qY, qN) + b · ln(1 + e^(-|qY - qN| / b))
 */

export interface LmsrState {
  /** Share quantities in base units, including the virtual opening offset. */
  qYes: number;
  qNo: number;
  b: number;
}

export function shifted(s: LmsrState, dYes: number, dNo: number): LmsrState {
  return { qYes: s.qYes + dYes, qNo: s.qNo + dNo, b: s.b };
}

export function cost(s: LmsrState): number {
  const hi = Math.max(s.qYes, s.qNo);
  return hi + s.b * Math.log1p(Math.exp(-Math.abs(s.qYes - s.qNo) / s.b));
}

export function priceYes(s: LmsrState): number {
  const d = s.qYes - s.qNo;
  const e = Math.exp(-Math.abs(d) / s.b);
  return d >= 0 ? 1 / (1 + e) : e / (1 + e);
}

/** The most the market maker can lose: b · ln(1 / min(p, 1 − p)). */
export function worstCaseLoss(b: number, p: number): number {
  return b * Math.log(1 / Math.min(p, 1 - p));
}

/**
 * Virtual offsets that open the market at YES price `bps / 10000`, and the
 * subsidy the creator deposits (ceil of the worst-case loss, plus 2 units).
 */
export function opening(b: number, bps: number): { qYes: number; qNo: number; subsidy: number } {
  const p = bps / 10_000;
  let qYes = 0;
  let qNo = 0;
  if (bps > 5000) qYes = Math.floor(b * Math.log(p / (1 - p)));
  else if (bps < 5000) qNo = Math.floor(b * Math.log((1 - p) / p));
  const subsidy = Math.ceil(worstCaseLoss(b, p)) + 2;
  return { qYes, qNo, subsidy };
}

/** Rebuild an equivalent LMSR state from the YES price alone (prices depend only on qY − qN). */
export function stateFromPrice(b: number, p: number): LmsrState {
  const clamped = Math.min(Math.max(p, 1e-12), 1 - 1e-12);
  return { qYes: b * Math.log(clamped / (1 - clamped)), qNo: 0, b };
}

export interface Split {
  /** What the YES group pays the market (negative: the market pays them). */
  yes: number;
  no: number;
  priceYesAfter: number;
  midPriceYes: number;
}

/** Shapley split of a batch that moves YES by dYes and NO by dNo shares. */
export function split(s: LmsrState, dYes: number, dNo: number): Split {
  const c0 = cost(s);
  const total = cost(shifted(s, dYes, dNo)) - c0;
  const yesFirst = cost(shifted(s, dYes, 0)) - c0;
  const yesSecond = cost(shifted(s, dYes, dNo)) - cost(shifted(s, 0, dNo));
  const yes = (yesFirst + yesSecond) / 2;
  return {
    yes,
    no: total - yes,
    priceYesAfter: priceYes(shifted(s, dYes, dNo)),
    // Rust divides i128 by 2, truncating toward zero.
    midPriceYes: priceYes(shifted(s, Math.trunc(dYes / 2), Math.trunc(dNo / 2))),
  };
}

// ---------------------------------------------------------------- exact Q64.64 core
//
// A bit-for-bit port of lmsr.rs's fast path (cost_q64, price_yes_q64) and of
// net_price_yes, in BigInt. Batch clearing prices with these, so a quote and
// the program agree to the base unit. Values are Rust's u128 / i128 / I80F48
// bit patterns held in BigInt (no wrapping: every product fits in 128 bits).

export interface ExactState {
  qYes: bigint;
  qNo: bigint;
  b: bigint;
}

export function exactState(s: LmsrState): ExactState {
  return { qYes: BigInt(Math.round(s.qYes)), qNo: BigInt(Math.round(s.qNo)), b: BigInt(Math.round(s.b)) };
}

const ONE_Q64 = 1n << 64n;
/** 2^64 / n! */
const INV_FACT = [
  18446744073709551616n, 18446744073709551616n, 9223372036854775808n, 3074457345618258602n, 768614336404564650n, 153722867280912930n, 25620477880152155n,
  3660068268593165n, 457508533574145n, 50834281508238n, 5083428150823n, 462129831893n, 38510819324n, 2962370717n, 211597908n, 14106527n, 881657n, 51862n, 2881n,
];
/** 2^64 / (2k + 1) */
const INV_ODD = [
  18446744073709551616n, 6148914691236517205n, 3689348814741910323n, 2635249153387078802n, 2049638230412172401n, 1676976733973595601n, 1418980313362273201n,
  1229782938247303441n, 1085102592571150095n, 970881267037344821n, 878416384462359600n, 802032351030850070n, 737869762948382064n, 683212743470724133n,
  636094623231363848n, 595056260442243600n, 558992244657865200n, 527049830677415760n, 498560650640798692n, 472993437787424400n, 449920587163647600n,
  428994048225803525n,
];
const LN2_Q64 = 12786308645202655659n;

function expNegQ64(x: bigint): bigint {
  if (x >= 44n * ONE_Q64) return 0n;
  let r = x;
  let k = 0n;
  while (r >= LN2_Q64) {
    r -= LN2_Q64;
    k += 1n;
  }
  let pos = ONE_Q64;
  let neg = 0n;
  let power = ONE_Q64;
  for (let n = 1; n < INV_FACT.length; n++) {
    power = (power * r) >> 64n;
    if (power === 0n) break;
    const term = (power * INV_FACT[n]) >> 64n;
    if (n % 2 === 1) neg += term;
    else pos += term;
  }
  return (pos - neg) >> k;
}

function ln1pQ64(y: bigint): bigint {
  if (y === 0n) return 0n;
  const z = (y << 63n) / (ONE_Q64 + (y >> 1n));
  const z2 = (z * z) >> 64n;
  let power = z;
  let sum = 0n;
  for (const inv of INV_ODD) {
    sum += (power * inv) >> 64n;
    power = (power * z2) >> 64n;
    if (power === 0n) break;
  }
  return sum << 1n;
}

function ratioQ64(d: bigint, b: bigint): bigint {
  if (d >= 44n * b) return 44n * ONE_Q64;
  return (d << 64n) / b;
}

const abs = (x: bigint) => (x < 0n ? -x : x);

/** lmsr::cost_q64: C(q) in base units, Q64.64, signed. */
export function costQ64(s: ExactState): bigint {
  const hi = s.qYes > s.qNo ? s.qYes : s.qNo;
  const tail = ln1pQ64(expNegQ64(ratioQ64(abs(s.qYes - s.qNo), s.b)));
  return (hi << 64n) + s.b * tail;
}

/** lmsr::price_yes_q64: the marginal YES price in Q64.64. */
export function priceYesQ64(s: ExactState): bigint {
  const d = s.qYes - s.qNo;
  if (d === 0n) return ONE_Q64 / 2n;
  const e = expNegQ64(ratioQ64(abs(d), s.b));
  const small = (e << 63n) / ((ONE_Q64 + e) >> 1n);
  return d > 0n ? ONE_Q64 - small : small;
}

/** I80F48 bits of 1.0. */
export const FX_ONE = 1n << 48n;
/** lmsr::q64_to_fx, as I80F48 bits (an arithmetic shift, as on i128). */
const q64ToFx = (q: bigint) => q >> 16n;
/** I80F48 bits → number (display only). */
export const fxToNumber = (bits: bigint) => Number(bits) / 2 ** 48;

/** lmsr::price_yes as I80F48 bits. */
export function priceYesFx(s: ExactState): bigint {
  return q64ToFx(priceYesQ64(s));
}

/**
 * lmsr::net_price_yes, as I80F48 bits: the batch's one YES price. The
 * marginal price when YES and NO net out (d_net = 0), else the average price
 * of moving YES by d_net: (C(q_yes + d_net, q_no) − C(q)) / d_net, clamped to
 * [0, 1]. Fixed-point division truncates toward zero, as here.
 */
export function netPriceYesFx(s: ExactState, dNet: bigint): bigint {
  if (dNet === 0n) return priceYesFx(s);
  const c = costQ64({ qYes: s.qYes + dNet, qNo: s.qNo, b: s.b }) - costQ64(s);
  const p = q64ToFx(c) / dNet;
  return p < 0n ? 0n : p > FX_ONE ? FX_ONE : p;
}
