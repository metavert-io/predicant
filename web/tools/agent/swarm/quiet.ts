/**
 * Quiet markets: how recently each market traded, as the swarm sees it through
 * the gateway's `recent_trades` tool, and the rules built on that. Scouts
 * prefer the markets with the fewest recent trades, and the swarm sends a
 * scout to any tradable market that has gone an hour without one. Pure: no
 * network, so the rules can be tested on fixed inputs.
 */
import type { MarketView } from "../../../src/lib/types";

/** A row of `recent_trades` (only the fields used here). */
export interface TradeRow {
  market: string;
  /** Unix seconds (chain clock); null while unknown. */
  ts: number | null;
  /** placed, filled or refunded. */
  status: string;
}

export interface Activity {
  /** The rows cover trades since this time (unix seconds); 0 when they are the gateway's whole book. */
  since: number;
  /** Each market's latest trade (unix seconds). */
  last: Map<string, number>;
  /** Trades per market in the last RECENT_SECS. */
  recent: Map<string, number>;
}

/** "Recent" for counting trades. */
export const RECENT_SECS = 2 * 3600;
/** The swarm reads `recent_trades` back at least this far (when the book goes back that far). */
export const LOOKBACK_SECS = 3 * 3600;
/** The swarm sends a scout to a tradable market that has gone this long without a trade... */
export const RESCUE_AFTER_SECS = 60 * 60;
/** ...so none goes longer than this while the swarm runs and is funded (the rescue check runs every few minutes). */
export const QUIET_LIMIT_SECS = 90 * 60;

/** Activity from `recent_trades` rows. Refunded orders (left out of their batch) are not trades. */
export function activityFrom(rows: TradeRow[], nowSecs: number, complete: boolean): Activity {
  const a: Activity = { since: complete ? 0 : nowSecs, last: new Map(), recent: new Map() };
  for (const t of rows) {
    if (t.ts === null || t.ts === undefined) continue;
    if (!complete) a.since = Math.min(a.since, t.ts);
    if (t.status === "refunded") continue;
    noteTrade(a, t.market, t.ts, nowSecs);
  }
  return a;
}

/** Count a trade (the swarm's own, before the gateway has indexed it, or a row). */
export function noteTrade(a: Activity, market: string, ts: number, nowSecs: number): void {
  if ((a.last.get(market) ?? -Infinity) < ts) a.last.set(market, ts);
  if (ts >= nowSecs - RECENT_SECS) a.recent.set(market, (a.recent.get(market) ?? 0) + 1);
}

/**
 * Seconds since the market last traded. A market with no trade in the rows has
 * been quiet at least since the rows begin, or since it was created if later.
 */
export function quietSecs(m: MarketView, a: Activity, nowSecs: number): number {
  const from = a.last.get(m.address) ?? Math.max(a.since, m.created_ts ?? 0);
  return Math.max(0, nowSecs - from);
}

/**
 * How much a scout wants this market: the fewer recent trades and the longer
 * since the last one, the more. A market with no recent trade that has been
 * quiet for an hour weighs 5; one with three trades in the last two hours
 * weighs about 1/16 of what it would with none.
 */
export function quietWeight(m: MarketView, a: Activity, nowSecs: number): number {
  const n = a.recent.get(m.address) ?? 0;
  const minutes = Math.min(quietSecs(m, a, nowSecs), 6 * 3600) / 60;
  return (1 + minutes / 15) / (1 + n) ** 2;
}

/** Markets (already filtered to tradable ones) quiet for at least `afterSecs`, the quietest first. */
export function starving(markets: MarketView[], a: Activity, nowSecs: number, afterSecs = RESCUE_AFTER_SECS): MarketView[] {
  return markets
    .map((m) => ({ m, q: quietSecs(m, a, nowSecs) }))
    .filter((x) => x.q >= afterSecs)
    .sort((x, y) => y.q - x.q)
    .map((x) => x.m);
}
