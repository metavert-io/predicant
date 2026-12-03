/**
 * Portfolio helpers: sorting the positions and history tables, filtering the
 * history, its CSV export and the gain chart's range. Pure, so they're tested.
 */
import type { HistoryMarket, HistoryResult, WalletHistoryView } from "./types";

export type SortDir = "asc" | "desc";
export interface Sort<K extends string> {
  key: K;
  dir: SortDir;
}

/** Click a column: a new column starts in its natural direction; the same one flips. */
export function nextSort<K extends string>(cur: Sort<K>, key: K, natural: SortDir = "desc"): Sort<K> {
  if (cur.key !== key) return { key, dir: natural };
  return { key, dir: cur.dir === "asc" ? "desc" : "asc" };
}

/**
 * Sort rows by a numeric or text value. Missing values (null/undefined) always
 * go last, whichever way the column is sorted; ties keep their order.
 */
export function sortRows<T>(rows: readonly T[], value: (r: T) => number | string | null | undefined, dir: SortDir): T[] {
  const sign = dir === "asc" ? 1 : -1;
  return rows
    .map((r, i) => ({ r, i, v: value(r) }))
    .sort((a, b) => {
      const an = a.v === null || a.v === undefined;
      const bn = b.v === null || b.v === undefined;
      if (an || bn) return an === bn ? a.i - b.i : an ? 1 : -1;
      const c = typeof a.v === "string" || typeof b.v === "string" ? String(a.v).localeCompare(String(b.v)) : (a.v as number) - (b.v as number);
      return c * sign || a.i - b.i;
    })
    .map((x) => x.r);
}

/**
 * When a position settles, for sorting: unsettled markets by their close (the
 * soonest first in ascending order), settled ones after every open one.
 */
export function settlesKey(p: { status: string; close_ts?: number | null; settled_ts?: number | null }): number | null {
  if (p.status === "settled") return 1e12 + (p.settled_ts ?? p.close_ts ?? 0);
  return p.close_ts ?? null;
}

export type HistoryFilter = "all" | HistoryResult;

export function filterHistory(rows: readonly HistoryMarket[], f: HistoryFilter): HistoryMarket[] {
  return f === "all" ? [...rows] : rows.filter((r) => r.result === f);
}

export function countByResult(rows: readonly HistoryMarket[]): Record<HistoryFilter, number> {
  const c: Record<HistoryFilter, number> = { all: rows.length, won: 0, lost: 0, even: 0, open: 0 };
  for (const r of rows) c[r.result] += 1;
  return c;
}

const csvCell = (v: unknown): string => {
  if (v === null || v === undefined) return "";
  const s = String(v);
  // Quote anything with a separator, quote or line break; a leading = + - @ can't start a spreadsheet formula.
  const safe = /^[=+\-@]/.test(s) && !/^-?\d/.test(s) ? `'${s}` : s;
  return /[",\n\r]/.test(safe) ? `"${safe.replace(/"/g, '""')}"` : safe;
};

const money = (base: number | null | undefined, decimals = 6) => (base === null || base === undefined ? "" : (base / 10 ** decimals).toFixed(decimals));
const isoDay = (ts: number | null | undefined) => (ts ? new Date(ts * 1000).toISOString().slice(0, 10) : "");

/** The history table as CSV (amounts in dollars, dates in UTC). */
export function historyCsv(rows: readonly HistoryMarket[]): string {
  const head = ["market", "title", "status", "outcome", "result", "side", "avg_price_yes", "avg_price_no", "spent", "got_back", "holding_now", "gain_or_loss", "gain_or_loss_pct", "fees", "orders", "first_trade_utc", "settled_utc"];
  const lines = [head.join(",")];
  for (const r of rows) {
    lines.push(
      [
        r.market,
        r.title,
        r.status,
        r.outcome ?? "",
        r.result,
        r.side,
        r.avg_price.yes?.toFixed(4) ?? "",
        r.avg_price.no?.toFixed(4) ?? "",
        money(r.cost),
        money(r.received),
        money(r.value),
        money(r.pnl),
        r.pnl_pct === null ? "" : (r.pnl_pct * 100).toFixed(2),
        money(r.fees),
        r.orders,
        isoDay(r.first_ts),
        isoDay(r.settled_ts),
      ]
        .map(csvCell)
        .join(","),
    );
  }
  return lines.join("\n") + "\n";
}

export type ChartRange = "7d" | "30d" | "all";
const DAY = 86_400;

/**
 * The cumulative realized gain for the chart: points within the range, starting
 * from where the line stood just before it (so the line doesn't restart at zero),
 * and carried flat to today.
 */
export function gainSeries(daily: WalletHistoryView["daily"], range: ChartRange, now: number): Array<{ day: number; cumulative: number; pnl: number }> {
  if (!daily.length) return [];
  const today = Math.floor(now / DAY) * DAY;
  const from = range === "all" ? daily[0].day - DAY : today - (range === "7d" ? 7 : 30) * DAY;
  const before = [...daily].reverse().find((d) => d.day <= from);
  const start = { day: from, cumulative: before?.cumulative ?? 0, pnl: 0 };
  const inside = daily.filter((d) => d.day > from);
  const pts = [start, ...inside];
  const last = pts[pts.length - 1];
  if (last.day < today) pts.push({ day: today, cumulative: last.cumulative, pnl: 0 });
  return pts;
}
