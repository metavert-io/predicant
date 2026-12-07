/**
 * A deliberately simple, transparent strategy for price markets.
 *
 * Estimate: the chance the closing Pyth price passes the market's test, from the
 * live Pyth price with a lognormal model (no drift) and a fixed annual volatility
 * per feed. The same model the repository's market-maker bot and devnet test
 * agents use. It is a stub to show the plumbing, not a trading edge.
 *
 * Decision: buy the side whose price, after every fee, is at least `minEdge`
 * below the estimate, spending at most `maxStake`. Nothing else.
 */
import { fromExpo, type MarketFacts } from "./market.ts";

/** Annualised volatility by feed (same table as web/tools/agent/swarm/fairvalue.ts). */
export const FEED_VOL: Record<string, number> = { "BTC/USD": 0.5, "ETH/USD": 0.6, "SOL/USD": 0.65 };
export const DEFAULT_VOL = 0.6;

export interface LiveFeed {
  symbol: string;
  feed_id: string;
  price_raw: number;
  expo: number;
  publish_time: number;
}

/** Standard normal CDF (Abramowitz and Stegun 7.1.26). */
export function phi(x: number): number {
  const t = 1 / (1 + 0.3275911 * Math.abs(x) / Math.SQRT2);
  const y = 1 - ((((1.061405429 * t - 1.453152027) * t + 1.421413741) * t - 0.284496736) * t + 0.254829592) * t * Math.exp(-(x * x) / 2);
  return x >= 0 ? 0.5 * (1 + y) : 0.5 * (1 - y);
}

export interface Estimate {
  p: number;
  spot: number;
  vol: number;
  basis: string;
}

/** The agent's own chance of YES for a price market, or null when it has none. */
export function estimate(f: MarketFacts, feeds: LiveFeed[], nowSecs: number, maxFeedAgeSecs = 300): Estimate | null {
  if (f.rule_kind !== "pyth_price" || !f.rule.test) return null;
  const feed = feeds.find((x) => x.feed_id === f.rule.feed_id);
  if (!feed || !(feed.price_raw > 0)) return null;
  if (nowSecs - feed.publish_time > maxFeedAgeSecs) return null; // a stale price is no estimate
  const spot = fromExpo(feed.price_raw, feed.expo);
  const expo = Number(f.rule.expo ?? feed.expo);
  const vol = FEED_VOL[feed.symbol] ?? DEFAULT_VOL;
  const tau = Math.max(60, f.close_ts - nowSecs) / (365 * 86_400);
  const sd = vol * Math.sqrt(tau);
  const above = (k: number) => (k <= 0 ? 1 : phi((Math.log(spot / k) - 0.5 * sd * sd) / sd));
  const t = f.rule.test;
  let p: number;
  if (t.type === "level") {
    const k = fromExpo(t.level ?? "0", expo);
    if (!(k > 0)) return null;
    p = t.cmp === "gte" || t.cmp === "gt" ? above(k) : t.cmp === "lte" || t.cmp === "lt" ? 1 - above(k) : NaN;
  } else if (t.type === "range") {
    p = above(fromExpo(t.low ?? "0", expo)) - above(fromExpo(t.high ?? "0", expo));
  } else if (t.type === "move") {
    if (f.open_price === null || !(f.open_price > 0)) return null;
    const k = fromExpo(f.open_price, expo) * (1 + Number(t.bps) / 10_000);
    p = Number(t.bps) >= 0 ? above(k) : 1 - above(k);
  } else return null;
  if (!Number.isFinite(p)) return null;
  p = Math.min(0.99, Math.max(0.01, p));
  return { p, spot, vol, basis: `lognormal from ${feed.symbol} ${spot.toFixed(2)} (Pyth), ${Math.round(vol * 100)}% annual volatility` };
}

export interface Limits {
  /** Most to spend on one market, placement fee included (base units). */
  maxStake: number;
  /** Least edge, in probability points, after every fee. */
  minEdge: number;
}

/** Which side looks cheap against the estimate, before fees (null: neither by enough). */
export function preferredSide(p: number, priceYes: number, minEdge: number): "yes" | "no" | null {
  if (p - priceYes >= minEdge) return "yes";
  if (priceYes - p >= minEdge) return "no";
  return null;
}

export interface Quote {
  shares: number;
  amount: number;
  fee: number;
  avg_price: number;
}

/** What one share really costs, trading fee and placement fee included (0..1). */
export function allInPrice(q: Quote, orderFee: number): number {
  return q.shares > 0 ? (q.amount + q.fee + orderFee) / q.shares : Infinity;
}

/** The edge left after fees on a quote for `side`. */
export function edgeAfterFees(p: number, side: "yes" | "no", q: Quote, orderFee: number): number {
  return (side === "yes" ? p : 1 - p) - allInPrice(q, orderFee);
}
