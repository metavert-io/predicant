/**
 * Batch clearing and quotes. Port of programs/predicant/src/clearing.rs and
 * crates/predicant-sdk/src/quote.rs, bit for bit: integer amounts and the
 * LMSR's Q64.64 fixed point in BigInt (see lmsr.ts). Used to show a quote and
 * to suggest a limit; the program computes the real fill when the batch clears.
 */
import { SIDE } from "./constants";
import { exactState, FX_ONE, fxToNumber, LmsrState, netPriceYesFx, priceYesFx } from "./lmsr";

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
  dYes: bigint;
  dNo: bigint;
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
const min = (a: bigint, b: bigint) => (a < b ? a : b);

/**
 * clearing::side_price: a side's per-share price on the 1e-12 grid from the
 * batch's one price `pFx` (I80F48 bits), rounded in the market's favour: up
 * when the side buys on net (or nets out), down when it sells on net.
 */
export function sidePrice(net: bigint, pFx: bigint): GroupPrice {
  const p = pFx < 0n ? 0n : pFx > FX_ONE ? FX_ONE : pFx;
  const scaled = p * E12; // I80F48 bits of p × 1e12 (exact: 1e12 is an integer)
  const num = net < 0n ? scaled >> 48n : (scaled + FX_ONE - 1n) >> 48n;
  return { num, den: E12 };
}

/** The most a buy may escrow for `shares` (place_order's BadLimit cap: shares + shares/50 + 1). */
export function maxBuyLimit(shares: bigint): bigint {
  return shares + shares / 50n + 1n;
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

const U64_MAX = (1n << 64n) - 1n;

/**
 * Price every included order (clearing::evaluate): one batch price p from the
 * net YES move, YES at p and NO at 1 − p. Returns the clearing and the bitmask
 * of included orders whose limit is not met; null where the program's
 * arithmetic would overflow.
 */
function evaluate(state: LmsrState, orders: PendingOrder[], mask: number, feeBps: number): { clearing: Clearing; violators: number } | null {
  let dYes = 0n;
  let dNo = 0n;
  orders.forEach((o, i) => {
    if (leftOut(mask, i)) return;
    const s = o.isBuy ? o.shares : -o.shares;
    if (o.side === SIDE.yes) dYes += s;
    else dNo += s;
  });
  const p = netPriceYesFx(exactState(state), dYes - dNo);
  const pYes = sidePrice(dYes, p);
  const pNo = sidePrice(dNo, FX_ONE - p);
  let violators = 0;
  let overflow = false;
  const fills: Fill[] = orders.map((o, i) => {
    if (leftOut(mask, i)) return { state: "excluded", amount: 0n, fee: 0n };
    const gp = o.side === SIDE.yes ? pYes : pNo;
    const amount = o.isBuy ? ceilDiv(o.shares * gp.num, gp.den) : (o.shares * gp.num) / gp.den;
    const f = fee(amount, gp, feeBps);
    if (amount > U64_MAX || f > U64_MAX) overflow = true;
    if (o.isBuy ? amount + f > o.limit : amount < f + o.limit) violators |= 1 << i;
    return { state: "filled", amount, fee: f };
  });
  if (overflow) return null;
  return { clearing: { fills, dYes, dNo, priceYes: pYes, priceNo: pNo }, violators: violators >>> 0 };
}

/** Per-share limit of `a` is stricter than `b`'s (buy: lower; sell: higher). */
function stricter(a: PendingOrder, b: PendingOrder): boolean {
  const lhs = a.limit * b.shares;
  const rhs = b.limit * a.shares;
  return a.isBuy ? lhs < rhs : lhs > rhs;
}

const lowestBit = (v: number) => 31 - Math.clz32(v & -v);

/**
 * clearing::violators: the included orders whose limit is not met, with the
 * same prices and rounding as `evaluate` but nothing built.
 */
function violators(state: LmsrState, orders: PendingOrder[], mask: number, feeBps: number): number {
  let dYes = 0n;
  let dNo = 0n;
  orders.forEach((o, i) => {
    if (leftOut(mask, i)) return;
    const s = o.isBuy ? o.shares : -o.shares;
    if (o.side === SIDE.yes) dYes += s;
    else dNo += s;
  });
  const p = netPriceYesFx(exactState(state), dYes - dNo);
  const pYes = sidePrice(dYes, p);
  const pNo = sidePrice(dNo, FX_ONE - p);
  let v = 0;
  orders.forEach((o, i) => {
    if (leftOut(mask, i)) return;
    const gp = o.side === SIDE.yes ? pYes : pNo;
    const amount = o.isBuy ? ceilDiv(o.shares * gp.num, gp.den) : (o.shares * gp.num) / gp.den;
    const f = fee(amount, gp, feeBps);
    if (o.isBuy ? amount + f > o.limit : amount < f + o.limit) v |= 1 << i;
  });
  return v >>> 0;
}

/** Clear with a given exclusion mask, as the program would (throws on an unmet limit or a bad exclusion). */
export function clear(state: LmsrState, orders: PendingOrder[], mask: number, feeBps: number): Clearing {
  const r = evaluate(state, orders, mask, feeBps);
  if (!r) throw new RangeError("overflow");
  const { clearing, violators: v } = r;
  if (v !== 0) throw new LimitNotMet(lowestBit(v));
  // An order may be left out only if it is among the strictest of its group,
  // or if it doesn't fit: putting it back would break a limit.
  orders.forEach((x, e) => {
    if (!leftOut(mask, e)) return;
    const blocks = orders.some((o, i) => !leftOut(mask, i) && o.side === x.side && o.isBuy === x.isBuy && stricter(o, x));
    if (blocks && violators(state, orders, (mask & ~(1 << e)) >>> 0, feeBps) === 0) throw new BadExclusion(e);
  });
  return clearing;
}

/** clearing::MAX_EVALUATIONS: most price evaluations one clearing may use. */
export const MAX_EVALUATIONS = 26;

/** clearing::MAX_ORDER_SHARES: largest order, in shares' base units. */
export const MAX_ORDER_SHARES = 1_000_000_000n;

/** Groups in the fixed order find_mask visits them: YES buys, YES sells, NO buys, NO sells. */
const GROUPS: Array<[number, boolean]> = [
  [SIDE.yes, true],
  [SIDE.yes, false],
  [SIDE.no, true],
  [SIDE.no, false],
];

const groupOf = (o: PendingOrder) => {
  const g = GROUPS.findIndex(([sd, buy]) => o.side === sd && o.isBuy === buy);
  return g < 0 ? 4 : g;
};

/** clearing::Search — the orders sorted once: by group, loosest limit first, equal limits in index order. */
class Search {
  readonly sorted: number[] = [];
  budget = MAX_EVALUATIONS;
  constructor(
    readonly state: LmsrState,
    readonly orders: PendingOrder[],
    readonly feeBps: number,
  ) {
    const after = (a: PendingOrder, b: PendingOrder) => {
      const ga = groupOf(a);
      const gb = groupOf(b);
      return ga > gb || (ga === gb && stricter(a, b));
    };
    for (let i = 0; i < orders.length; i++) {
      this.sorted.push(i);
      let j = this.sorted.length - 1;
      while (j > 0 && after(orders[this.sorted[j - 1]], orders[this.sorted[j]])) {
        [this.sorted[j - 1], this.sorted[j]] = [this.sorted[j], this.sorted[j - 1]];
        j--;
      }
    }
  }
  spend(): boolean {
    if (this.budget === 0) return false;
    this.budget--;
    return true;
  }
  violators(mask: number): number {
    return violators(this.state, this.orders, mask, this.feeBps);
  }
  group(mask: number, sd: number, buy: boolean, wantLeftOut: boolean): number[] {
    return this.sorted.filter((i) => this.orders[i].side === sd && this.orders[i].isBuy === buy && leftOut(mask, i) === wantLeftOut);
  }
  leftOutTiers(mask: number, sd: number, buy: boolean): number[] {
    const members = this.group(mask, sd, buy, true);
    const tiers: number[] = [];
    members.forEach((j, k) => {
      if (k === 0 || stricter(this.orders[j], this.orders[members[k - 1]])) tiers.push(0);
      tiers[tiers.length - 1] = (tiers[tiers.length - 1] | (1 << j)) >>> 0;
    });
    return tiers;
  }
  /** The orders of one tier split into parts of equal size, smallest first (identical orders stay together). */
  tierParts(tier: number): number[] {
    const parts: number[] = [];
    const sizes: bigint[] = [];
    for (const i of this.sorted) {
      if ((tier & (1 << i)) === 0) continue;
      const shares = this.orders[i].shares;
      const k = sizes.indexOf(shares);
      if (k >= 0) {
        parts[k] = (parts[k] | (1 << i)) >>> 0;
      } else {
        let j = sizes.length;
        sizes.push(shares);
        parts.push((1 << i) >>> 0);
        while (j > 0 && sizes[j - 1] > sizes[j]) {
          [sizes[j - 1], sizes[j]] = [sizes[j], sizes[j - 1]];
          [parts[j - 1], parts[j]] = [parts[j], parts[j - 1]];
          j--;
        }
      }
    }
    return parts;
  }
  /** null once the budget is spent, else whether every limit is met. */
  fits(mask: number): boolean | null {
    if (!this.spend()) return null;
    return this.violators(mask >>> 0) === 0;
  }
}

/**
 * clearing::readmit: after trimming, put back what now fits. Each group's
 * left-out tiers are tried loosest first; a tier that doesn't fit is passed
 * over, so an order that can never fill can't keep a fillable one out. Then
 * the loosest tiers of two groups together. Repeats while anything goes back,
 * within the evaluation budget.
 */
function readmit(x: Search, mask: number): number {
  for (;;) {
    let progressed = false;
    for (const [sd, buy] of GROUPS) {
      tiers: for (const t of x.leftOutTiers(mask, sd, buy)) {
        const r = x.fits((mask & ~t) >>> 0);
        if (r === null) return mask;
        if (r) {
          mask = (mask & ~t) >>> 0;
          progressed = true;
          break;
        }
        // A tier that doesn't fit whole may fit in part: smallest orders first.
        const parts = x.tierParts(t);
        if (parts.length > 1) {
          for (const part of parts) {
            const rp = x.fits((mask & ~part) >>> 0);
            if (rp === null) return mask;
            if (rp) {
              mask = (mask & ~part) >>> 0;
              progressed = true;
              break tiers;
            }
            break;
          }
        }
      }
    }
    if (!progressed) {
      const l: number[] = [];
      for (const [sd, buy] of GROUPS) {
        const first = x.leftOutTiers(mask, sd, buy)[0];
        if (first !== undefined) l.push(first);
      }
      pairs: for (let i = 0; i < l.length; i++) {
        for (let j = i + 1; j < l.length; j++) {
          const r = x.fits((mask & ~(l[i] | l[j])) >>> 0);
          if (r === null) return mask;
          if (r) {
            mask = (mask & ~(l[i] | l[j])) >>> 0;
            progressed = true;
            break pairs;
          }
        }
      }
    }
    if (!progressed) return mask;
  }
}

/**
 * Which orders cannot fill (clearing::find_mask; the program runs it itself
 * at clearing). Within a group (side, buy/sell) everyone pays one price, so
 * the loosest limits normally fill. The first group in a fixed order with an
 * unmet limit is cut by binary search, only where the per-share limit changes,
 * so arrival order never decides. Repeat until every remaining limit is met,
 * then put back what fits (readmit). At most MAX_EVALUATIONS evaluations;
 * past that every order is left out.
 */
export function findMask(state: LmsrState, orders: PendingOrder[], feeBps: number): { mask: number; clearing: Clearing } {
  if (orders.length > MAX_ORDERS) throw new Error("a batch holds at most 32 orders");
  const all = orders.length >= 32 ? 0xffffffff : (1 << orders.length) - 1;
  const x = new Search(state, orders, feeBps);
  const bit = (j: number) => (1 << j) >>> 0;
  let mask = 0;
  let settled: number | null = null;
  // The best set seen that meets every limit (fewest left out, first found).
  let best: number | null = null;
  const popcount = (m: number) => {
    let c = 0;
    for (let v = m >>> 0; v; v &= v - 1) c++;
    return c;
  };
  for (let round = 0; round < 16; round++) {
    if (!x.spend()) break;
    const v = x.violators(mask);
    if (v === 0) {
      settled = readmit(x, mask);
      break;
    }
    const [gSide, gBuy] = GROUPS.find(([sd, buy]) => orders.some((o, j) => (v & bit(j)) !== 0 && o.side === sd && o.isBuy === buy))!;
    const members = x.group(mask, gSide, gBuy, false);
    // A cut may only fall where the limit changes.
    const cuts = members.map((_, i) => i).filter((i) => i === 0 || stricter(orders[members[i]], orders[members[i - 1]]));
    const dropMask = (keep: number) => members.slice(keep).reduce((m, j) => (m | bit(j)) >>> 0, 0);
    let lo = 0;
    let hi = cuts.length - 1;
    while (lo < hi) {
      const mid = Math.floor((lo + hi + 1) / 2);
      let ok = false;
      if (x.spend()) {
        const probe = (mask | dropMask(cuts[mid])) >>> 0;
        const e = x.violators(probe);
        if (e === 0 && (best === null || popcount(probe) < popcount(best))) best = probe;
        ok = members.slice(0, cuts[mid]).every((j) => (e & bit(j)) === 0);
      }
      if (ok) lo = mid;
      else hi = mid - 1;
    }
    mask = (mask | dropMask(cuts[lo])) >>> 0;
  }
  if (settled !== null) {
    const r = evaluate(state, orders, settled, feeBps);
    if (r && r.violators === 0) return { mask: settled >>> 0, clearing: r.clearing };
  }
  if (best !== null) {
    const r = evaluate(state, orders, best, feeBps);
    if (r && r.violators === 0) return { mask: best >>> 0, clearing: r.clearing };
  }
  return { mask: all >>> 0, clearing: evaluate(state, orders, all, feeBps)!.clearing };
}

/** The marginal YES price after a batch moves the state by (dYes, dNo). */
export function priceYesAfter(state: LmsrState, dYes: bigint, dNo: bigint): number {
  const s = exactState(state);
  return fxToNumber(priceYesFx({ qYes: s.qYes + dYes, qNo: s.qNo + dNo, b: s.b }));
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
  /**
   * Buy: most to pay, fees included (amount + fee + slippage, capped at
   * shares + shares/50 + 1). Sell: least to receive after fees, less slippage.
   */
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
  if (shares > MAX_ORDER_SHARES) return null; // larger than one order may be; split it
  const isBuy = action === "buy";
  const sideNum = side === "yes" ? SIDE.yes : SIDE.no;
  const orders = [...pending, { side: sideNum, isBuy, shares, limit: isBuy ? (1n << 62n) : 0n }];
  const { mask, clearing } = findMask(state, orders, feeBps);
  const me = orders.length - 1;
  if ((mask & (1 << me)) !== 0) return null;
  const f = clearing.fills[me];
  const slip = BigInt(slippageBps);
  // A buy's limit never exceeds what the program accepts (shares + shares/50 + 1).
  const suggestedLimit = isBuy
    ? min(f.amount + f.fee + ((f.amount + f.fee) * slip) / 10_000n, maxBuyLimit(shares))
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
    priceYesAfter: priceYesAfter(state, clearing.dYes, clearing.dNo),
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
  return best ? { ...best, suggestedLimit: min(budget, maxBuyLimit(best.shares)) } : null;
}
