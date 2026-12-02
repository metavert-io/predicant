/**
 * Batch clearing and quotes. Port of programs/predicant/src/clearing.rs and
 * crates/predicant-sdk/src/quote.rs: integer amounts in BigInt, the LMSR cost
 * in floating point. Used to show a quote and to suggest a limit; the program
 * computes the real fill when the batch clears.
 */
import { SIDE } from "./constants";
import { LmsrState, priceYes, shifted, split } from "./lmsr";

export const E12 = 1_000_000_000_000n;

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

const absBig = (x: bigint) => (x < 0n ? -x : x);
const ceilDiv = (a: bigint, b: bigint) => (a + b - 1n) / b;

function fromFloat(p: number): GroupPrice {
  const clamped = Math.min(Math.max(p, 0), 1);
  return { num: BigInt(Math.ceil(clamped * 1e12)), den: E12 };
}

export function groupPrice(net: number, groupCost: number, midPrice: number): GroupPrice {
  if (net === 0) return fromFloat(midPrice);
  const paid = Math.ceil(groupCost);
  if (paid !== 0 && paid > 0 !== net > 0) return { num: 0n, den: 1n };
  return { num: absBig(BigInt(paid)), den: absBig(BigInt(net)) };
}

/** Price per share scaled by 1e12, rounded up (as Batch.price_*_e12). */
export function e12(p: GroupPrice): bigint {
  if (p.den === 0n) return 0n;
  return ceilDiv(p.num * E12, p.den);
}

export function toFloat(p: GroupPrice): number {
  return p.den === 0n ? 0 : Number((p.num * 1_000_000_000_000n) / p.den) / 1e12;
}

export function clear(state: LmsrState, orders: PendingOrder[], mask: number, feeBps: number): Clearing {
  const leftOut = (i: number) => i < 32 && (mask & (1 << i)) !== 0;
  const fee = BigInt(feeBps);
  let dYes = 0;
  let dNo = 0;
  orders.forEach((o, i) => {
    if (leftOut(i)) return;
    const s = o.isBuy ? Number(o.shares) : -Number(o.shares);
    if (o.side === SIDE.yes) dYes += s;
    else dNo += s;
  });
  const sp = split(state, dYes, dNo);
  const pYes = groupPrice(dYes, sp.yes, sp.midPriceYes);
  const pNo = groupPrice(dNo, sp.no, 1 - sp.midPriceYes);

  const fills: Fill[] = orders.map((o, i) => {
    if (leftOut(i)) return { state: "excluded", amount: 0n, fee: 0n };
    const p = o.side === SIDE.yes ? pYes : pNo;
    if (o.isBuy) {
      const amount = ceilDiv(o.shares * p.num, p.den);
      const f = ceilDiv(amount * fee, 10_000n);
      if (amount + f > o.limit) throw new LimitNotMet(i);
      return { state: "filled", amount, fee: f };
    }
    const amount = (o.shares * p.num) / p.den;
    const f = ceilDiv(amount * fee, 10_000n);
    if (amount < f + o.limit) throw new LimitNotMet(i);
    return { state: "filled", amount, fee: f };
  });

  // Only the strictest-limit orders of a group may be left out.
  orders.forEach((x, e) => {
    if (!leftOut(e)) return;
    orders.forEach((o, i) => {
      if (leftOut(i) || o.side !== x.side || o.isBuy !== x.isBuy) return;
      const lhs = x.limit * o.shares;
      const rhs = o.limit * x.shares;
      const ok = x.isBuy ? lhs <= rhs : lhs >= rhs;
      if (!ok) throw new BadExclusion(e);
    });
  });
  return { fills, dYes, dNo, priceYes: pYes, priceNo: pNo };
}

/** The smallest set of strictest-limit orders to leave out so the batch clears (what keepers do). */
export function findMask(state: LmsrState, orders: PendingOrder[], feeBps: number): { mask: number; clearing: Clearing } {
  let mask = 0;
  for (let guard = 0; guard <= orders.length + 1; guard++) {
    try {
      return { mask, clearing: clear(state, orders, mask, feeBps) };
    } catch (err) {
      if (!(err instanceof LimitNotMet)) break;
      const g = orders[err.index];
      let worst = err.index;
      orders.forEach((o, j) => {
        if ((mask & (1 << j)) !== 0 || o.side !== g.side || o.isBuy !== g.isBuy) return;
        const w = orders[worst];
        const stricter = g.isBuy ? o.limit * w.shares < w.limit * o.shares : o.limit * w.shares > w.limit * o.shares;
        if (stricter) worst = j;
      });
      mask |= 1 << worst;
    }
  }
  const all = orders.length >= 32 ? 0xffffffff : (1 << orders.length) - 1;
  return { mask: all, clearing: clear(state, orders, all, feeBps) };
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

/** Quote an order as if added to the open batch (pass [] when no batch is open). */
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

/** Most shares a buyer gets for `budget` (fee included), by bisection, as the SDK does. */
export function sharesForBudget(
  state: LmsrState,
  pending: PendingOrder[],
  feeBps: number,
  side: "yes" | "no",
  budget: bigint,
  slippageBps: number,
): LocalQuote | null {
  let lo = 0n;
  let hi = budget * 100n > 0n ? budget * 100n : 1n;
  let best: LocalQuote | null = null;
  for (let i = 0; i < 64 && lo < hi; i++) {
    const mid = lo + (hi - lo + 1n) / 2n;
    const q = quote(state, pending, feeBps, side, "buy", mid, 0);
    if (q && q.amount + q.fee <= budget) {
      lo = mid;
      best = q;
    } else hi = mid - 1n;
  }
  if (!best) return null;
  // Re-quote the best size with the slippage allowance for its limit.
  return quote(state, pending, feeBps, side, "buy", best.shares, slippageBps);
}
