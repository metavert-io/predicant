/**
 * What an agent does with one market, given its persona, the shared fair
 * value, recent price moves and what it holds. Pure: no network, so the
 * rules can be tested on fixed inputs.
 *
 * Opinion = shared fair value + persona bias + the agent's own noise (fixed
 * per agent and market, plus a little drift each look), so agents disagree.
 *
 * Exits. A mandate lets an agent buy only (selling moves outcome tokens, which
 * Swig refuses). An agent closes a position by buying the same number of
 * shares of the other side: YES + NO pairs always pay exactly 1 pUSDC, so
 * this locks in the gain or loss just as a sale would. The owner key later
 * turns the pairs back into pUSDC (see wallets.ts).
 */
import type { Category, FairValue } from "./fairvalue";
import type { Persona } from "./personas";
import { clamp, lognormal, normal, Rng, rngFrom } from "./rng";

export type Side = "yes" | "no";

export interface MarketSnap {
  address: string;
  title: string;
  category: Category;
  /** Current YES price, 0..1. */
  priceYes: number;
  /** Placement fee per order (pUSDC). */
  orderFee: number;
}

export interface Holding {
  /** Shares held (whole shares, not base units). */
  yes: number;
  no: number;
  /** What the agent paid per share of its net side, when it remembers. */
  entry?: { side: Side; price: number };
}

export interface AgentView {
  persona: Persona;
  /** Shared fair value (null when the market's rule has no model). */
  fair: FairValue | null;
  /** Change in the YES price over the last ~20 minutes (null when not known yet). */
  move: number | null;
  /** Spendable pUSDC in the wallet (and left in the mandate). */
  cash: number;
  /** Cash plus held positions at current prices. */
  bankroll: number;
  /** pUSDC already in this market at current prices. */
  exposure: number;
}

export type Decision =
  | { kind: "buy"; side: Side; budget: number; opinion: number; reason: string }
  | { kind: "exit"; side: Side; shares: number; opinion: number; reason: string }
  | { kind: "pass"; reason: string };

/** Smallest order worth placing beyond the placement fee (pUSDC). */
export const MIN_ORDER = 0.25;
/** pUSDC kept back for exits and fees. */
export const CASH_RESERVE = 0.5;
/**
 * What an order can cost beyond shares × price: the limit allows 3% slippage
 * (orders.ts), and the trading fee is at most 7% × p(1−p), under 1.75%. The
 * mandate counts the limit, so an exit sized without this could ask for a few
 * cents more than the budget left, fail, and be chosen again every turn.
 */
export const ORDER_COST_MARGIN = 1.05;
/** Scouts buy a side priced inside this band (with an estimate), or this narrower one (without). */
export const SCOUT_BAND: [number, number] = [0.03, 0.97];
export const SCOUT_BAND_UNKNOWN: [number, number] = [0.05, 0.95];

const priceOf = (side: Side, pYes: number) => (side === "yes" ? pYes : 1 - pYes);
const other = (s: Side): Side => (s === "yes" ? "no" : "yes");

/** The agent's chance for YES. `seed` fixes the stable part of its noise. */
export function opinion(v: AgentView, m: MarketSnap, seed: string, r: Rng): number {
  const p = v.persona;
  const base = v.fair?.p ?? m.priceYes;
  let bias = 0;
  if (p.favourites?.length && v.fair?.teams) {
    const b = p.teamBias ?? 0.07;
    if (p.favourites.includes(v.fair.teams.yes)) bias += b;
    if (v.fair.teams.other && p.favourites.includes(v.fair.teams.other)) bias -= b;
  }
  // Longshot hunters overrate cheap sides; grinders trust favourites a little more.
  if (p.archetype === "longshot") bias += m.priceYes < 0.5 ? 0.03 : -0.03;
  if (p.archetype === "grinder") bias += m.priceYes >= 0.5 ? 0.02 : -0.02;
  // Crypto degens lean into recent moves.
  if (p.archetype === "crypto" && v.move !== null) bias += 0.5 * v.move;
  const stable = normal(rngFrom(`${seed}|${p.name}|${m.address}`)) * p.noise;
  const drift = normal(r) * p.noise * 0.3;
  return clamp(base + bias + stable + drift, 0.02, 0.98);
}

/** A stake in pUSDC, never a round number. */
export function stakeOf(p: Persona, r: Rng): number {
  const x = lognormal(r, p.stake.median, p.stake.sigma);
  const cents = Math.round(x * 100);
  return cents % 100 === 0 || cents % 25 === 0 ? x + 0.0137 : x;
}

/**
 * The least budget (placement fee included) that buys one whole share of a side
 * priced `price`: the program's smallest order. The gateway answers "no fill
 * possible at that size" below it (its quote keeps 3% for slippage, and the
 * price moves a little with the order and with others in the batch), so a
 * smaller budget only fails.
 */
export function minBuyBudget(price: number, orderFee: number): number {
  const oneShare = (Math.min(Math.max(price, 0), 0.98) + 0.02) * ORDER_COST_MARGIN;
  return orderFee + Math.max(MIN_ORDER, oneShare);
}

/**
 * Fit a wanted stake inside cash, the reserve and the per-market cap, for a side
 * priced `price`. A stake too small for one share is raised to one share when the
 * cash and the cap allow it. Returns 0 when not even that fits.
 */
export function fitBudget(want: number, v: AgentView, m: MarketSnap, price: number): number {
  const room = Math.min(v.persona.maxExposure * v.bankroll - v.exposure, v.cash - CASH_RESERVE);
  const need = minBuyBudget(price, m.orderFee);
  if (room < need) return 0;
  const b = Math.max(Math.min(want, room), need);
  return Math.ceil(b * 1e6) / 1e6;
}

/** Close a held position? Checked before anything new. */
export function exitDecision(v: AgentView, m: MarketSnap, h: Holding, q: number): Decision | null {
  const net = h.yes - h.no;
  if (Math.abs(net) < 1) return null;
  const side: Side = net > 0 ? "yes" : "no";
  const shares = Math.abs(net);
  const now = priceOf(side, m.priceYes);
  const entry = h.entry?.side === side ? h.entry.price : now;
  const p = v.persona;
  const qSide = priceOf(side, q);
  // Paying for the other side must be affordable; otherwise close what can be closed.
  const cost = shares * (1 - now) * ORDER_COST_MARGIN + m.orderFee;
  const affordable = cost <= v.cash ? shares : Math.floor((v.cash - m.orderFee) / (Math.max(0.01, 1 - now) * ORDER_COST_MARGIN));
  if (affordable < 1) return null;
  const out = (reason: string): Decision => ({ kind: "exit", side: other(side), shares: affordable, opinion: q, reason });
  if (now - entry >= p.takeProfit || (p.takeProfitMultiple && now >= entry * p.takeProfitMultiple && now - entry >= 0.05)) {
    return out(`take profit: ${side.toUpperCase()} ${(entry * 100).toFixed(1)}% -> ${(now * 100).toFixed(1)}%`);
  }
  if (entry - now >= p.stopLoss) return out(`cut loss: ${side.toUpperCase()} ${(entry * 100).toFixed(1)}% -> ${(now * 100).toFixed(1)}%`);
  // Traders who buy on an edge leave when their own estimate turns against them.
  if (p.edge > 0 && v.fair && qSide < now - p.edge) return out(`estimate ${(qSide * 100).toFixed(1)}% now below price ${(now * 100).toFixed(1)}%`);
  return null;
}

/** A new position in this market? */
export function entryDecision(v: AgentView, m: MarketSnap, q: number, r: Rng): Decision {
  const p = v.persona;
  const known = v.fair !== null;
  if (!known && p.archetype !== "momentum" && p.archetype !== "casual" && p.archetype !== "scout") return { kind: "pass", reason: "no estimate for this market" };
  const small = known ? 1 : 0.5;
  const buy = (side: Side, want: number, reason: string): Decision => {
    const budget = fitBudget(want * small, v, m, priceOf(side, m.priceYes));
    return budget > 0 ? { kind: "buy", side, budget, opinion: q, reason } : { kind: "pass", reason: "no room: cash, reserve or per-market cap" };
  };
  const pct = (x: number) => `${(x * 100).toFixed(1)}%`;
  switch (p.archetype) {
    case "longshot":
    case "grinder": {
      const [lo, hi] = p.band!;
      const side = (["yes", "no"] as Side[]).find((s) => priceOf(s, m.priceYes) >= lo && priceOf(s, m.priceYes) <= hi);
      if (!side) return { kind: "pass", reason: `no side priced ${pct(lo)}-${pct(hi)}` };
      const ps = priceOf(side, m.priceYes);
      const qs = priceOf(side, q);
      const slack = p.archetype === "longshot" ? 0.01 : 0;
      if (qs < ps - slack) return { kind: "pass", reason: `${side.toUpperCase()} at ${pct(ps)} but estimate ${pct(qs)}` };
      return buy(side, stakeOf(p, r), `${p.archetype === "longshot" ? "longshot" : "favourite"} ${side.toUpperCase()} at ${pct(ps)}, estimate ${pct(qs)}`);
    }
    case "momentum":
    case "contrarian": {
      if (v.move === null || Math.abs(v.move) < (p.moveTrigger ?? 0.03)) return { kind: "pass", reason: "no move worth following" };
      const up: Side = v.move > 0 ? "yes" : "no";
      const side = p.archetype === "momentum" ? up : other(up);
      const ps = priceOf(side, m.priceYes);
      if (ps > 0.92 || ps < 0.04) return { kind: "pass", reason: "price at an extreme" };
      if (known && priceOf(side, q) < ps - 0.05) return { kind: "pass", reason: "estimate disagrees" };
      return buy(side, stakeOf(p, r), `${p.archetype === "momentum" ? "follow" : "fade"} a ${(v.move * 100).toFixed(1)}-point move: ${side.toUpperCase()} at ${pct(ps)}`);
    }
    case "scout": {
      // The side its estimate says is priced at or below fair (one side always is). Without an
      // estimate the market's own price is the best guess, so either side is fair: then only
      // away from the extremes, and at half the stake (above).
      const side: Side = q >= m.priceYes ? "yes" : "no";
      const ps = priceOf(side, m.priceYes);
      const qs = priceOf(side, q);
      const [lo, hi] = known ? SCOUT_BAND : SCOUT_BAND_UNKNOWN;
      if (ps < lo || ps > hi) return { kind: "pass", reason: `price at an extreme (${side.toUpperCase()} ${pct(ps)})` };
      // A bigger gap, a somewhat bigger stake (at most double; still small).
      const want = stakeOf(p, r) * clamp(1 + 10 * (qs - ps), 1, 2);
      return buy(side, want, `quiet market: ${side.toUpperCase()} at ${pct(ps)}, estimate ${pct(qs)}`);
    }
    case "casual": {
      if (r.next() < 0.35) return { kind: "pass", reason: "not feeling it" };
      const side: Side = q >= m.priceYes ? "yes" : "no";
      return buy(side, stakeOf(p, r), `hunch: ${side.toUpperCase()} at ${pct(priceOf(side, m.priceYes))}`);
    }
    default: {
      // value, sports_fan, weather, crypto: trade when the estimate beats the price by the edge.
      const side: Side = q >= m.priceYes ? "yes" : "no";
      const ps = priceOf(side, m.priceYes);
      const qs = priceOf(side, q);
      const gap = qs - ps;
      if (gap < p.edge) return { kind: "pass", reason: `edge ${(gap * 100).toFixed(1)} pts inside ${(p.edge * 100).toFixed(1)}` };
      if (ps > 0.97 || ps < 0.02) return { kind: "pass", reason: "price at an extreme" };
      // Kelly for a binary contract bought at ps with win chance qs: f = (qs - ps) / (1 - ps).
      const want = p.kelly ? Math.max(p.kelly * (gap / (1 - ps)) * v.bankroll, 0) * Math.exp(0.15 * normal(r)) : stakeOf(p, r);
      return buy(side, want, `estimate ${pct(qs)} vs price ${pct(ps)} for ${side.toUpperCase()}`);
    }
  }
}

/** How much an agent wants markets of this kind (0 = never). */
export function affinity(p: Persona, c: Category): number {
  return p.categories[c] ?? 0;
}
