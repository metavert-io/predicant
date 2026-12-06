/**
 * The live trade feed: rows from GET /v1/trades merged with `trade` messages
 * from /v1/stream. Pure functions, so the merge rules are tested on their own.
 *
 * A row is one order. It arrives as "placed" and is replaced when its batch
 * clears ("filled" or "refunded") and again when it is delivered (exact amount
 * and fee). Messages can arrive twice or out of order (a page fetched while the
 * stream runs); a settled row is never sent back to "placed".
 */
import { headline } from "./render";
import type { MarketView, RuleKind, StreamMessage, TradeSummary, TradeView, TradesPage, TradesQuery } from "./types";

/** Most rows a feed keeps in memory. */
export const FEED_MAX = 500;

const RANK: Record<TradeView["status"], number> = { placed: 0, filled: 1, refunded: 1 };

/** Newest first: by the slot the order was placed in, then by id (stable). */
export function compareTrades(a: TradeView, b: TradeView): number {
  return b.slot - a.slot || (a.id < b.id ? 1 : a.id > b.id ? -1 : 0);
}

/** Whether `next` should replace `prev` (same id). */
export function isNewer(next: TradeView, prev: TradeView): boolean {
  const r = RANK[next.status] - RANK[prev.status];
  if (r !== 0) return r > 0;
  return next.updated_slot >= prev.updated_slot;
}

/**
 * Merge rows into a feed (newest first), keeping the newest version of each id
 * and at most `max` rows. Returns the same array when nothing changed.
 */
export function mergeTrades(feed: TradeView[], incoming: TradeView[], max = FEED_MAX): TradeView[] {
  if (!incoming.length) return feed;
  const byId = new Map(feed.map((t) => [t.id, t]));
  let changed = false;
  for (const t of incoming) {
    const prev = byId.get(t.id);
    if (!prev || (isNewer(t, prev) && !sameRow(t, prev))) {
      byId.set(t.id, prev ? { ...prev, ...t, title: t.title ?? prev.title, kind: t.kind ?? prev.kind } : t);
      changed = true;
    }
  }
  if (!changed) return feed;
  return [...byId.values()].sort(compareTrades).slice(0, max);
}

function sameRow(a: TradeView, b: TradeView): boolean {
  return a.status === b.status && a.amount === b.amount && a.fee === b.fee && a.price === b.price && a.updated_slot === b.updated_slot;
}

/** The trade row a stream message carries, if it is a `trade` message. */
export function tradeOf(m: StreamMessage): TradeView | null {
  if (m.type !== "trade") return null;
  const t = m.trade as TradeView | undefined;
  return t && typeof t.id === "string" ? t : null;
}

export interface TradeFilter {
  market?: string;
  kind?: RuleKind | "";
}

export function matches(t: TradeView, f: TradeFilter): boolean {
  if (f.market && t.market !== f.market) return false;
  if (f.kind && t.kind !== f.kind) return false;
  return true;
}

/** Ids in `incoming` that `feed` doesn't have yet (what "N new" counts while paused). */
export function newIds(feed: TradeView[], incoming: TradeView[]): Set<string> {
  const have = new Set(feed.map((t) => t.id));
  return new Set(incoming.filter((t) => !have.has(t.id)).map((t) => t.id));
}

/** The gateway's counters, computed the same way (demo data and tests). */
export function summarize(rows: TradeView[], now: number, market?: string): TradeSummary {
  const traders = new Set<string>();
  let trades_1h = 0;
  let volume_24h = 0;
  for (const t of rows) {
    if (t.ts == null || t.ts < now - 86_400 || (market && t.market !== market)) continue;
    traders.add(t.trader);
    if (t.status === "filled") volume_24h += t.amount ?? 0;
    if (t.ts >= now - 3600 && t.status !== "refunded") trades_1h += 1;
  }
  return { trades_1h, volume_24h, traders_24h: traders.size };
}

/** One page of rows the way GET /v1/trades answers (demo data). */
export function pageOf(rows: TradeView[], q: TradesQuery, now: number, slot: number): TradesPage {
  const sorted = [...rows].sort(compareTrades).filter((t) => !q.market || t.market === q.market);
  let start = 0;
  if (q.before) {
    const i = sorted.findIndex((t) => t.id === q.before);
    if (i < 0) throw new Error(`unknown cursor ${q.before}`);
    start = i + 1;
  }
  const limit = Math.min(200, Math.max(1, q.limit ?? 50));
  const trades = sorted.slice(start, start + limit);
  const next = start + limit < sorted.length ? trades[trades.length - 1]?.id ?? null : null;
  return { slot, now, trades, next, summary: summarize(rows, now, q.market) };
}

/** How many trades a market page lists before "See all". */
export const SHORT_TRADES = 5;

/**
 * A market page's short list: the newest `n` rows (the feed is newest first)
 * and how many more the full list holds. `older` says the source has pages
 * beyond the rows loaded, so the count reads "20+ more".
 */
export function shortList<T>(rows: T[], n = SHORT_TRADES, older = false): { shown: T[]; rest: number; restLabel: string | null } {
  const shown = rows.slice(0, n);
  const rest = rows.length - shown.length;
  const restLabel = rest > 0 ? `${rest.toLocaleString("en-US")}${older ? "+" : ""} more` : older && shown.length > 0 ? "Older trades" : null;
  return { shown, rest, restLabel };
}

/**
 * What a trade row calls its market: the headline when the market is known
 * (the same question its page asks), else the title the source sent, as is,
 * else null (the caller shows the address).
 */
export function tradeTitle(t: Pick<TradeView, "market" | "title">, markets?: ReadonlyMap<string, MarketView>, zone?: string): string | null {
  const m = markets?.get(t.market);
  return m ? headline(m, { timeZone: zone }) : t.title;
}
