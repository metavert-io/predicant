/**
 * How the Markets page orders and groups markets: a sort for the markets still
 * open, and a Settled section, newest first. Pure, so every source (gateway,
 * Solana, demo) gets the same order from the same fields.
 */
import { marketTradingEnd } from "./constants";
import type { MarketStatus, MarketView } from "./types";

export type SortKey = "closing" | "newest" | "volume" | "depth" | "trades";

/** The sort control's choices, default first. */
export const SORTS: Array<[SortKey, string]> = [
  ["closing", "Closing soonest"],
  ["newest", "Newest"],
  ["volume", "Most traded"],
  ["depth", "Deepest liquidity"],
  ["trades", "Most trades"],
];

export const DEFAULT_SORT: SortKey = "closing";

/** A sort from the URL (?sort=volume); anything unknown is the default. */
export function parseSort(v: string | null | undefined): SortKey {
  return SORTS.some(([k]) => k === v) ? (v as SortKey) : DEFAULT_SORT;
}

type Cmp = (a: MarketView, b: MarketView) => number;

const BY: Record<SortKey, Cmp> = {
  // Close time is when the result is read: the market's "settlement date" for a trader.
  closing: (a, b) => a.close_ts - b.close_ts,
  newest: (a, b) => b.created_ts - a.created_ts,
  volume: (a, b) => b.volume - a.volume,
  depth: (a, b) => b.b - a.b,
  trades: (a, b) => b.trades - a.trades,
};

/** Ties: newest first, then by address so the order never flickers between reloads. */
const tie: Cmp = (a, b) => b.created_ts - a.created_ts || (a.address < b.address ? -1 : a.address > b.address ? 1 : 0);

export function sortMarkets(list: MarketView[], key: SortKey): MarketView[] {
  const by = BY[key];
  return [...list].sort((a, b) => by(a, b) || tie(a, b));
}

/**
 * The status a market view shows (the SDK's `market_status_name`): the
 * program's, except that a market that never opened and is past its end of
 * trading, so `open_market` refuses it for good, is "never_opened".
 */
export function shownStatus(status: MarketStatus, opened: boolean | undefined, tradingEnd: number, now: number): MarketStatus {
  return opened === false && status === "trading" && now >= tradingEnd ? "never_opened" : status;
}

/** Never opened and now never can: nothing to trade, settle or redeem (also when the view was made before its end of trading). */
export function neverOpened(m: MarketView, now: number): boolean {
  return shownStatus(m.status, m.opened, marketTradingEnd(m), now) === "never_opened";
}

/** Still taking orders: not settled, not past its end of trading (close, or earlier when the creator set one), and not a market that never opened. */
export function isTrading(m: MarketView, now: number): boolean {
  return m.status !== "settled" && m.status !== "never_opened" && marketTradingEnd(m) > now;
}

export interface MarketSections {
  /** Taking orders, in the chosen order. */
  trading: MarketView[];
  /** Closed (or a reading/evidence posted), result not settled yet, in the chosen order. */
  awaiting: MarketView[];
  /** Settled, newest first (latest close first; the views carry no settlement time). */
  settled: MarketView[];
}

/** Markets that never opened (and now can't) are left out: nobody traded them and no result will come. */
export function marketSections(list: MarketView[], key: SortKey, now: number): MarketSections {
  const trading: MarketView[] = [];
  const awaiting: MarketView[] = [];
  const settled: MarketView[] = [];
  for (const m of list) {
    if (neverOpened(m, now)) continue;
    (m.status === "settled" ? settled : isTrading(m, now) ? trading : awaiting).push(m);
  }
  return {
    trading: sortMarkets(trading, key),
    awaiting: sortMarkets(awaiting, key),
    settled: [...settled].sort((a, b) => b.close_ts - a.close_ts || tie(a, b)),
  };
}

/** The outcome as the Settled list writes it. */
export function outcomeLabel(m: Pick<MarketView, "outcome">): "YES" | "NO" | "INVALID" | "–" {
  return m.outcome === "yes" ? "YES" : m.outcome === "no" ? "NO" : m.outcome === "invalid" ? "INVALID" : "–";
}
