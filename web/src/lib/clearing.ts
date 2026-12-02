/**
 * Batch clearing and quotes. Port of programs/predicant/src/clearing.rs and
 * crates/predicant-sdk/src/quote.rs: integer amounts in BigInt, the LMSR cost
 * in floating point. Used to show a quote and to suggest a limit; the program
 * computes the real fill when the batch clears.
 */
import { SIDE } from "./constants";
import { LmsrState, priceYes, shifted, split } from "./lmsr";

export const E12 = 1_000_000_000_000n;
/** A batch holds at most this many orders (state::MAX_ORDERS). */
export const MAX_ORDERS = 32;

/** The smallest order the program accepts: one whole share (10^decimals base units). */
export function minShares(decimals: number): bigint {
  return 10n ** BigInt(decimals);
}

export interface PendingOrder {
  side: number; // SIDE.yes | SIDE.no
  isBuy: boolean;
  shares: bigint;
  /** Buy: most collateral to spend, fee included. Sell: least to receive after fee. */
  limit: bigint;
}

export interface GroupPrice {
  num: bigint;
  den: bigint;
}

export interface Fill {
  state: "filled" | "excluded";
  amount: bigint;
  fee: bigint;
}

export interface Clearing {
  fills: Fill[];
  dYes: number;
  dNo: number;
  priceYes: GroupPrice;
  priceNo: GroupPrice;
}

export class LimitNotMet extends Error {
  constructor(readonly index: number) {
    super(`limit not met for order ${index}`);
  }
}
export class BadExclusion extends Error {
  constructor(readonly index: number) {
    super(`order ${index} may not be left out`);
  }
}

const ceilDiv = (a: bigint, b: bigint) => (a + b - 1n) / b;

function fromFloat(p: number): GroupPrice {
  const clamped = Math.min(Math.max(p, 0), 1);
  return { num: BigInt(Math.ceil(clamped * 1e12)), den: E12 };
}

/**
 * Price per share on a 1e-12 grid from the unrounded group cost: p = cost / net,
 * rounded up when the group buys on net and down when it sells on net. A group
 * whose net is zero takes the mid price.
 */
export function groupPrice(net: number, groupCost: number, midPrice: number): GroupPrice {
  if (net === 0) return fromFloat(midPrice);
  const p = Math.min(Math.max(groupCost / net, 0), 1);
  const scaled = p * 1e12;
  return { num: BigInt(net > 0 ? Math.ceil(scaled) : Math.floor(scaled)), den: E12 };
}

/** Price per share scaled by 1e12, rounded up (as Batch.price_*_e12). */
export function e12(p: GroupPrice): bigint {
  if (p.den === 0n) return 0n;
  return ceilDiv(p.num * E12, p.den);
}

export function toFloat(p: GroupPrice): number {
  return p.den === 0n ? 0 : Number((p.num * 1_000_000_000_000n) / p.den) / 1e12;
}

/**
 * The trading fee on one fill (clearing::fee): rate × shares × p × (1 − p),
 * computed from the fill's cost `amount` (= shares × p) as
 * ceil(amount × (den − num) × rate / (den × 10_000)). Largest at 50/50, and the
 * same for YES at p as for NO at 1 − p.
 */
export function fee(amount: bigint, p: GroupPrice, rateBps: number): bigint {
  if (rateBps === 0 || amount === 0n) return 0n;
  const oneMinus = p.den - p.num;
  if (oneMinus < 0n) throw new RangeError("price above 1");
  return ceilDiv(amount * oneMinus * BigInt(rateBps), p.den * 10_000n);
}

/** Fee per whole share at price p for a rate, in collateral (for display): rate × p × (1 − p). */
export function feePerShare(p: number, rateBps: number): number {
  return (rateBps / 10_000) * p * (1 - p);
}

const leftOut = (mask: number, i: number) => i < 32 && (mask & (1 << i)) !== 0;

/** Price every included order; returns the clearing and the bitmask of included orders whose limit is not met. */
function evaluate(state: LmsrState, orders: PendingOrder[], mask: number, feeBps: number): { clearing: Clearing; violators: number } {
  let dYes = 0;
  let dNo = 0;
  orders.forEach((o, i) => {
    if (leftOut(mask, i)) return;
    const s = o.isBuy ? Number(o.shares) : -Number(o.shares);
    if (o.side === SIDE.yes) dYes += s;
    else dNo += s;
  });
  const sp = split(state, dYes, dNo);
  const pYes = groupPrice(dYes, sp.yes, sp.midPriceYes);
  const pNo = groupPrice(dNo, sp.no, 1 - sp.midPriceYes);
  let violators = 0;
  const fills: Fill[] = orders.map((o, i) => {
    if (leftOut(mask, i)) return { state: "excluded", amount: 0n, fee: 0n };
    const p = o.side === SIDE.yes ? pYes : pNo;
    if (o.isBuy) {
      const amount = ceilDiv(o.shares * p.num, p.den);
      const f = fee(amount, p, feeBps);
      if (amount + f > o.limit) violators |= 1 << i;
      return { state: "filled", amount, fee: f };
    }
    const amount = (o.shares * p.num) / p.den;
    const f = fee(amount, p, feeBps);
    if (amount < f + o.limit) violators |= 1 << i;
    return { state: "filled", amount, fee: f };
  });
  return { clearing: { fills, dYes, dNo, priceYes: pYes, priceNo: pNo }, violators: violators >>> 0 };
}

/** Per-share limit of `a` is stricter than `b`'s (buy: lower; sell: higher). */
function stricter(a: PendingOrder, b: PendingOrder): boolean {
  const lhs = a.limit * b.shares;
  const rhs = b.limit * a.shares;
  return a.isBuy ? lhs < rhs : lhs > rhs;
}

const lowestBit = (v: number) => 31 - Math.clz32(v & -v);

/** Clear with a given exclusion mask, as the program would (throws on an unmet limit or a bad exclusion). */
export function clear(state: LmsrState, orders: PendingOrder[], mask: number, feeBps: number): Clearing {
  const { clearing, violators } = evaluate(state, orders, mask, feeBps);
  if (violators !== 0) throw new LimitNotMet(lowestBit(violators));
  orders.forEach((x, e) => {
    if (!leftOut(mask, e)) return;
    orders.forEach((o, i) => {
      if (leftOut(mask, i) || o.side !== x.side || o.isBuy !== x.isBuy) return;
      if (stricter(o, x)) throw new BadExclusion(e);
    });
  });
  return clearing;
}

/**
 * Which orders cannot fill (the program runs this itself at clearing). Within
 * a group (side, buy/sell) the loosest limits fill; when a group has an unmet
 * limit, binary search finds the fewest strictest orders to leave out of it.
 * Repeat until every remaining limit is met.
 */
export function findMask(state: LmsrState, orders: PendingOrder[], feeBps: number): { mask: number; clearing: Clearing } {
  if (orders.length > MAX_ORDERS) throw new Error("a batch holds at most 32 orders");
  const all = orders.length >= 32 ? 0xffffffff : (1 << orders.length) - 1;
  let mask = 0;
  for (let round = 0; round < 16; round++) {
    const { clearing, violators } = evaluate(state, orders, mask, feeBps);
    if (violators === 0) return { mask: mask >>> 0, clearing };
    const g = orders[lowestBit(violators)];
    const members = orders
      .map((_, j) => j)
      .filter((j) => !leftOut(mask, j) && orders[j].side === g.side && orders[j].isBuy === g.isBuy);
    // Loosest first, strictest last (stable on ties).
    members.sort((a, b) => (stricter(orders[a], orders[b]) ? 1 : stricter(orders[b], orders[a]) ? -1 : 0));
    const dropMask = (keep: number) => members.slice(keep).reduce((m, j) => m | (1 << j), 0);
    const groupOk = (keep: number) => {
      const { violators: v } = evaluate(state, orders, mask | dropMask(keep), feeBps);
      return members.slice(0, keep).every((j) => (v & (1 << j)) === 0);
    };
    let lo = 0;
    let hi = members.length - 1;
    while (lo < hi) {
      const mid = Math.floor((lo + hi + 1) / 2);
      if (groupOk(mid)) lo = mid;
      else hi = mid - 1;
    }
    mask |= dropMask(lo);
  }
  return { mask: all >>> 0, clearing: evaluate(state, orders, all, feeBps).clearing };
}

export interface LocalQuote {
  side: "yes" | "no";
  action: "buy" | "sell";
  shares: bigint;
  /** Collateral paid (buy) or received before fee (sell). */
  amount: bigint;
  fee: bigint;
  avgPrice: number;
  priceYesAfter: number;
  /** Other pending orders in the open batch that the quote includes. */
  batchOrders: number;
  /** Buy: most to pay (amount + fee + slippage). Sell: least to receive after fee, less slippage. */
  suggestedLimit: bigint;
}

/** Quote an order as if added to the open batch (pass [] when no batch is open). Null when it would not fill or the batch is full. */
export function quote(
  state: LmsrState,
  pending: PendingOrder[],
  feeBps: number,
  side: "yes" | "no",
  action: "buy" | "sell",
  shares: bigint,
  slippageBps: number,
): LocalQuote | null {
  if (shares <= 0n) return null;
  if (pending.length >= MAX_ORDERS) return null;
  const isBuy = action === "buy";
  const sideNum = side === "yes" ? SIDE.yes : SIDE.no;
  const orders = [...pending, { side: sideNum, isBuy, shares, limit: isBuy ? (1n << 62n) : 0n }];
  const { mask, clearing } = findMask(state, orders, feeBps);
  const me = orders.length - 1;
  if ((mask & (1 << me)) !== 0) return null;
  const f = clearing.fills[me];
  const slip = BigInt(slippageBps);
  const suggestedLimit = isBuy
    ? f.amount + f.fee + ((f.amount + f.fee) * slip) / 10_000n
    : (() => {
        const net = f.amount > f.fee ? f.amount - f.fee : 0n;
        const d = (net * slip) / 10_000n;
        return net > d ? net - d : 0n;
      })();
  return {
    side,
    action,
    shares,
    amount: f.amount,
    fee: f.fee,
    avgPrice: Number(f.amount) / Number(shares),
    priceYesAfter: priceYes(shifted(state, clearing.dYes, clearing.dNo)),
    batchOrders: pending.length,
    suggestedLimit,
  };
}

/**
 * Most shares a buyer gets for `budget` (fee included) while leaving
 * `slippageBps` of headroom for other orders in the batch, by bisection (as
 * quote::shares_for_budget). The returned limit is the full budget.
 */
export function sharesForBudget(
  state: LmsrState,
  pending: PendingOrder[],
  feeBps: number,
  side: "yes" | "no",
  budget: bigint,
  slippageBps: number,
): LocalQuote | null {
  const target = (budget * 10_000n) / BigInt(10_000 + slippageBps);
  const fits = (n: bigint) => {
    const q = quote(state, pending, feeBps, side, "buy", n, 0);
    return q && q.amount + q.fee <= target ? q : null;
  };
  let hi = target > 0n ? target : 1n;
  for (let i = 0; i < 40 && fits(hi); i++) hi *= 2n;
  let lo = 0n;
  let best: LocalQuote | null = null;
  for (let i = 0; i < 64 && lo < hi; i++) {
    const mid = lo + (hi - lo + 1n) / 2n;
    const q = fits(mid);
    if (q) {
      lo = mid;
      best = q;
    } else hi = mid - 1n;
  }
  return best ? { ...best, suggestedLimit: budget } : null;
}
