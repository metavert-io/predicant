// @vitest-environment happy-dom
import { describe, expect, it } from "vitest";
import { gainAt, holds, ifWins, isMine, loadSeen, lostResults, newlySettled, portfolioUpdates, positionsByMarket, saveSeen, worthAt } from "./mypositions";
import type { HistoryMarket, WalletHistoryView } from "./types";

const U = 1_000_000;

function row(o: Partial<HistoryMarket> & { market: string }): HistoryMarket {
  return {
    title: o.market,
    status: "trading",
    outcome: null,
    settled_ts: null,
    close_ts: 0,
    first_ts: null,
    last_ts: null,
    result: "open",
    side: "yes",
    held: { yes: 0, no: 0 },
    bought: { yes: 0, no: 0 },
    avg_price: { yes: null, no: null },
    orders: 1,
    fees: 0,
    cost: 0,
    received: 0,
    value: 0,
    pnl: 0,
    pnl_pct: null,
    fills: [],
    ...o,
  };
}

describe("the wallet's positions by market", () => {
  it("maps each traded market's history row to a position", () => {
    const h = { markets: [row({ market: "A", held: { yes: 120 * U, no: 0 }, avg_price: { yes: 0.42, no: null }, cost: 50.4 * U })] } as unknown as WalletHistoryView;
    const m = positionsByMarket(h);
    expect(m.get("A")).toMatchObject({ yes: 120 * U, no: 0, avg: { yes: 0.42, no: null }, cost: 50.4 * U, result: "open" });
    expect(positionsByMarket(null).size).toBe(0);
  });

  it("values shares at the YES price and counts the gain against what was spent", () => {
    const p = { yes: 120 * U, no: 0, cost: 50.4 * U, received: 0 };
    const v = worthAt(p, 0.55);
    expect(v).toBe(66 * U);
    const g = gainAt(p, v);
    expect(g.pnl).toBe(15.6 * U);
    expect(g.pct).toBeCloseTo(15.6 / 50.4, 6);
    // NO shares are worth 1 − p each; money already back counts toward the gain.
    expect(worthAt({ yes: 0, no: 10 * U }, 0.3)).toBe(7 * U);
    expect(gainAt({ cost: 10 * U, received: 4 * U }, 7 * U).pnl).toBe(1 * U);
    expect(gainAt({ cost: 0, received: 0 }, 0).pct).toBeNull();
  });

  it("says what each outcome pays and gains", () => {
    const w = ifWins({ yes: 120 * U, no: 30 * U, cost: 60 * U, received: 5 * U });
    expect(w.yes).toEqual({ pays: 120 * U, pnl: 65 * U });
    expect(w.no).toEqual({ pays: 30 * U, pnl: -25 * U });
  });

  it("tells which markets are the wallet's", () => {
    const base = { market: "A", title: "A", avg: { yes: null, no: null }, cost: 0, received: 0, status: "trading", outcome: null, value: 0, pnl: 0 } as const;
    expect(isMine({ ...base, yes: 1, no: 0, result: "open" })).toBe(true);
    // Sold out of an open market: not shown as yours any more.
    expect(isMine({ ...base, yes: 0, no: 0, result: "open" })).toBe(false);
    // Traded a market that settled: yours, with its result.
    expect(isMine({ ...base, yes: 0, no: 0, result: "lost" })).toBe(true);
    expect(isMine(undefined)).toBe(false);
    expect(holds({ yes: 0, no: 2 })).toBe(true);
  });
});

describe("the Portfolio badge", () => {
  const p = (market: string, o: Partial<import("./mypositions").MyPosition>) => ({ market, title: market, yes: 0, no: 0, avg: { yes: null, no: null }, cost: 10 * U, received: 0, result: "open" as const, status: "trading", outcome: null, value: 0, pnl: 0, ...o });
  const map = (...xs: ReturnType<typeof p>[]) => new Map(xs.map((x) => [x.market, x]));
  const won = p("won", { status: "settled", outcome: "yes", result: "won", yes: 40 * U, value: 40 * U });
  const invalid = p("inv", { status: "settled", outcome: "invalid", result: "lost", yes: 10 * U, no: 2 * U, value: 7 * U });
  const lost = p("lost", { status: "settled", outcome: "no", result: "lost", yes: 30 * U, value: 0 });
  const redeemed = p("redeemed", { status: "settled", outcome: "yes", result: "won" });
  const soldOut = p("sold", { status: "settled", outcome: "no", result: "lost" });
  const open = p("open", { yes: 5 * U });

  it("counts what's left to redeem until it's redeemed, and losses until they're seen", () => {
    const all = map(won, invalid, lost, redeemed, soldOut, open);
    const u = portfolioUpdates(all, new Set());
    expect(u.redeem.map((x) => x.market)).toEqual(["won", "inv"]);
    expect(u.redeemTotal).toBe(47 * U);
    expect(u.results.map((x) => x.market)).toEqual(["lost"]);
    expect(u.count).toBe(3);
    // Seeing results clears the loss, never what's still to redeem.
    const after = portfolioUpdates(all, new Set(["lost", "won", "inv"]));
    expect(after.results).toEqual([]);
    expect(after.redeem.map((x) => x.market)).toEqual(["won", "inv"]);
    expect(after.count).toBe(2);
    // Nothing held at settlement (sold out, or redeemed already) is never counted.
    expect(lostResults(all)).toEqual(["lost"]);
  });

  it("notices markets that settle between two reads, and only those", () => {
    const before = map(p("won", { yes: 40 * U }), p("lost", { yes: 30 * U }), lost.market === "lost" ? p("old", { status: "settled", yes: 1 * U }) : open, p("sold", {}));
    const after = map(won, lost, p("old", { status: "settled", yes: 1 * U }), soldOut);
    expect(newlySettled(before, after).map((x) => x.market)).toEqual(["won", "lost"]);
    // A market seen for the first time (not in the earlier read) gives no notice.
    expect(newlySettled(new Map(), after)).toEqual([]);
  });

  it("remembers seen results per wallet on this device", () => {
    expect(loadSeen("w1")).toBeNull();
    saveSeen("w1", new Set(["a", "b"]));
    expect([...loadSeen("w1")!]).toEqual(["a", "b"]);
    expect(loadSeen("w2")).toBeNull();
  });
});
