import { describe, expect, it } from "vitest";
import { DEFAULT_SORT, isTrading, marketSections, neverOpened, outcomeLabel, parseSort, shownStatus, SORTS, sortMarkets } from "./marketlist";
import vectors from "./rust-vectors.json";
import type { MarketStatus, MarketView } from "./types";

const NOW = 1_800_000_000;

function mk(address: string, f: Partial<MarketView>): MarketView {
  return { address, status: "trading", outcome: "none", close_ts: NOW + 3600, created_ts: NOW - 3600, volume: 0, b: 0, trades: 0, batch_slots: 10, rule: {}, ...f } as MarketView;
}

const a = mk("A", { close_ts: NOW + 7200, created_ts: NOW - 100, volume: 50, b: 300, trades: 9 });
const b = mk("B", { close_ts: NOW + 600, created_ts: NOW - 900, volume: 900, b: 100, trades: 2 });
const c = mk("C", { close_ts: NOW + 86_400, created_ts: NOW - 50, volume: 10, b: 800, trades: 40 });
const ids = (l: MarketView[]) => l.map((m) => m.address).join("");

describe("market sorting", () => {
  it("defaults to closing soonest and reads the URL value", () => {
    expect(DEFAULT_SORT).toBe("closing");
    expect(SORTS[0][0]).toBe("closing");
    expect(parseSort(null)).toBe("closing");
    expect(parseSort("volume")).toBe("volume");
    expect(parseSort("nonsense")).toBe("closing");
  });

  it("orders by each key", () => {
    expect(ids(sortMarkets([a, b, c], "closing"))).toBe("BAC");
    expect(ids(sortMarkets([a, b, c], "newest"))).toBe("CAB");
    expect(ids(sortMarkets([a, b, c], "volume"))).toBe("BAC");
    expect(ids(sortMarkets([a, b, c], "depth"))).toBe("CAB");
    expect(ids(sortMarkets([a, b, c], "trades"))).toBe("CAB");
  });

  it("breaks ties newest first, then by address, and never mutates the input", () => {
    const x = mk("X", { volume: 5, created_ts: NOW - 10 });
    const y = mk("Y", { volume: 5, created_ts: NOW - 20 });
    const z = mk("W", { volume: 5, created_ts: NOW - 20 });
    const list = [y, z, x];
    expect(ids(sortMarkets(list, "volume"))).toBe("XWY");
    expect(ids(list)).toBe("YWX");
  });
});

describe("market sections", () => {
  const closed = mk("D", { close_ts: NOW - 60, volume: 999 });
  const observed = mk("E", { status: "observed", close_ts: NOW - 30 });
  const s1 = mk("F", { status: "settled", outcome: "yes", close_ts: NOW - 86_400 });
  const s2 = mk("G", { status: "settled", outcome: "invalid", close_ts: NOW - 3600 });
  const s3 = mk("H", { status: "settled", outcome: "no", close_ts: NOW - 10 * 86_400 });

  it("splits trading, awaiting a result and settled", () => {
    const s = marketSections([s1, a, closed, b, s2, observed, c, s3], "closing", NOW);
    expect(ids(s.trading)).toBe("BAC");
    expect(ids(s.awaiting)).toBe("DE");
    // Settled: latest close first, whatever the sort.
    expect(ids(s.settled)).toBe("GFH");
    expect(ids(marketSections([s1, s2, s3], "volume", NOW).settled)).toBe("GFH");
  });

  it("applies the sort inside the open groups", () => {
    const s = marketSections([a, b, c, closed, observed], "volume", NOW);
    expect(ids(s.trading)).toBe("BAC");
    expect(ids(s.awaiting)).toBe("DE");
  });

  it("names outcomes", () => {
    expect([s1, s3, s2, a].map(outcomeLabel)).toEqual(["YES", "NO", "INVALID", "–"]);
  });
});

describe("still trading", () => {
  it("stops at the creator's end of trading, not at close", () => {
    // Close in two hours, trading stops in one: orders stop 15 s and one batch (5 s) before that.
    const m = mk("T", { close_ts: NOW + 7200, trading_end_ts: NOW + 3600 });
    expect(isTrading(m, NOW + 3600 - 21)).toBe(true);
    expect(isTrading(m, NOW + 3600 - 20)).toBe(false);
    expect(isTrading(mk("U", { close_ts: NOW + 7200 }), NOW + 3600)).toBe(true);
  });
});

describe("markets that never opened", () => {
  it("show the status the SDK gives them (shared vectors)", () => {
    expect(vectors.market_status.length).toBeGreaterThan(0);
    for (const x of vectors.market_status) {
      expect(shownStatus(x.status as MarketStatus, x.opened, x.trading_end, x.now), JSON.stringify(x)).toBe(x.shown);
    }
  });

  it("are left out of every section, whether the view says so or only its times do", () => {
    const gone = mk("N", { status: "never_opened", opened: false, close_ts: NOW - 600 });
    const stale = mk("S", { opened: false, close_ts: NOW - 600 });
    const opening = mk("O", { opened: false, close_ts: NOW + 3600 });
    const live = mk("L", { opened: true, close_ts: NOW - 600 });
    expect(neverOpened(gone, NOW)).toBe(true);
    expect(neverOpened(stale, NOW)).toBe(true);
    expect(neverOpened(opening, NOW)).toBe(false);
    expect(isTrading(gone, NOW)).toBe(false);
    const s = marketSections([gone, stale, opening, live], "closing", NOW);
    expect(ids(s.trading)).toBe("O");
    expect(ids(s.awaiting)).toBe("L");
    expect(ids(s.settled)).toBe("");
  });
});
