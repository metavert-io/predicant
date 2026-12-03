import { describe, expect, it } from "vitest";
import { countByResult, filterHistory, gainSeries, historyCsv, nextSort, settlesKey, sortRows } from "./history";
import type { HistoryMarket } from "./types";

const DAY = 86_400;

function row(over: Partial<HistoryMarket>): HistoryMarket {
  return {
    market: "M",
    title: "Will it rain?",
    status: "settled",
    outcome: "yes",
    settled_ts: 1000 * DAY,
    close_ts: 999 * DAY,
    first_ts: 990 * DAY,
    last_ts: 995 * DAY,
    result: "won",
    side: "yes",
    held: { yes: 0, no: 0 },
    bought: { yes: 10_000_000, no: 0 },
    avg_price: { yes: 0.4, no: null },
    orders: 1,
    fees: 41_000,
    cost: 4_041_000,
    received: 10_000_000,
    value: 0,
    pnl: 5_959_000,
    pnl_pct: 1.4746,
    fills: [],
    ...over,
  };
}

describe("sorting", () => {
  it("flips the same column and starts a new one in its natural direction", () => {
    expect(nextSort({ key: "pnl", dir: "desc" }, "pnl")).toEqual({ key: "pnl", dir: "asc" });
    expect(nextSort({ key: "pnl", dir: "asc" }, "settles", "asc")).toEqual({ key: "settles", dir: "asc" });
  });

  it("keeps missing values last both ways and ties in order", () => {
    const rows = [{ k: "a", v: 2 }, { k: "b", v: null }, { k: "c", v: 1 }, { k: "d", v: 2 }];
    expect(sortRows(rows, (r) => r.v, "asc").map((r) => r.k)).toEqual(["c", "a", "d", "b"]);
    expect(sortRows(rows, (r) => r.v, "desc").map((r) => r.k)).toEqual(["a", "d", "c", "b"]);
    expect(sortRows([{ t: "b" }, { t: "A" }], (r) => r.t, "asc").map((r) => r.t)).toEqual(["A", "b"]);
  });

  it("puts the soonest-settling open market first and settled ones after", () => {
    const ps = [
      { id: "settled", status: "settled", close_ts: 10, settled_ts: 20 },
      { id: "later", status: "trading", close_ts: 500 },
      { id: "soon", status: "trading", close_ts: 100 },
    ];
    expect(sortRows(ps, settlesKey, "asc").map((p) => p.id)).toEqual(["soon", "later", "settled"]);
  });
});

describe("history table", () => {
  const rows = [row({ market: "A" }), row({ market: "B", result: "lost", pnl: -100 }), row({ market: "C", result: "open", status: "trading", outcome: null, settled_ts: null })];

  it("filters and counts by result", () => {
    expect(filterHistory(rows, "lost").map((r) => r.market)).toEqual(["B"]);
    expect(filterHistory(rows, "all")).toHaveLength(3);
    expect(countByResult(rows)).toEqual({ all: 3, won: 1, lost: 1, even: 0, open: 1 });
  });

  it("exports CSV in dollars, quoting titles and defusing formulas", () => {
    const csv = historyCsv([row({ title: 'Will "BOS", win?' }), row({ title: "=HYPERLINK(1)", pnl: -100, pnl_pct: null, settled_ts: null })]);
    const [head, a, b] = csv.trim().split("\n");
    expect(head.split(",")).toContain("gain_or_loss");
    expect(a).toContain('"Will ""BOS"", win?"');
    expect(a).toContain(",4.041000,10.000000,0.000000,5.959000,147.46,0.041000,1,");
    expect(a.endsWith(",1972-09-27")).toBe(true);
    expect(b).toContain(",'=HYPERLINK(1),");
    expect(b).toContain(",-0.000100,,");
  });
});

describe("gain chart", () => {
  const daily = [
    { day: 100 * DAY, pnl: 5, cumulative: 5 },
    { day: 120 * DAY, pnl: -2, cumulative: 3 },
    { day: 128 * DAY, pnl: 4, cumulative: 7 },
  ];

  it("starts all-time at zero the day before and carries to today", () => {
    const s = gainSeries(daily, "all", 130 * DAY + 50);
    expect(s[0]).toEqual({ day: 99 * DAY, cumulative: 0, pnl: 0 });
    expect(s.map((p) => p.cumulative)).toEqual([0, 5, 3, 7, 7]);
    expect(s[s.length - 1].day).toBe(130 * DAY);
  });

  it("starts a shorter range where the line already stood", () => {
    const s = gainSeries(daily, "7d", 130 * DAY);
    expect(s.map((p) => [p.day / DAY, p.cumulative])).toEqual([
      [123, 3],
      [128, 7],
      [130, 7],
    ]);
  });

  it("is empty with nothing settled", () => {
    expect(gainSeries([], "all", 0)).toEqual([]);
  });
});
