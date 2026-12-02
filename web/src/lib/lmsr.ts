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
