import { describe, expect, it } from "vitest";
import { mockSource } from "./mock";
import { headline } from "./render";
import { compareTrades, matches, mergeTrades, newIds, pageOf, shortList, summarize, tradeOf, tradeTitle } from "./trades";
import type { StreamMessage, TradeView } from "./types";

function row(id: string, slot: number, over: Partial<TradeView> = {}): TradeView {
  const [market, batch, index] = id.split(":");
  return {
    id,
    market,
    title: `Market ${market}`,
    kind: "pyth_price",
    batch_id: Number(batch),
    index: Number(index),
    trader: "alice",
    side: "yes",
    action: "buy",
    shares: 2_000_000,
    price: null,
    amount: null,
    fee: null,
    status: "placed",
    slot,
    ts: 1000 + slot,
    signature: `sig-${id}`,
    updated_slot: slot,
    ...over,
  };
}

const msg = (t: TradeView): StreamMessage => ({ type: "trade", market: t.market, slot: t.updated_slot, ts: t.ts, trade: t });

describe("trade feed merge", () => {
  it("adds placed rows newest first", () => {
    let feed: TradeView[] = [];
    feed = mergeTrades(feed, [row("A:1:0", 10)]);
    feed = mergeTrades(feed, [row("A:1:1", 12)]);
    feed = mergeTrades(feed, [row("B:4:0", 11)]);
    expect(feed.map((t) => t.id)).toEqual(["A:1:1", "B:4:0", "A:1:0"]);
  });

  it("replaces placed with filled, then with the delivered amount and fee", () => {
    let feed = mergeTrades([], [row("A:1:0", 10)]);
    feed = mergeTrades(feed, [row("A:1:0", 10, { status: "filled", price: 0.6, amount: 1_200_000, updated_slot: 20 })]);
    expect(feed).toHaveLength(1);
    expect(feed[0]).toMatchObject({ status: "filled", price: 0.6, amount: 1_200_000, fee: null });
    feed = mergeTrades(feed, [row("A:1:0", 10, { status: "filled", price: 0.6, amount: 1_200_001, fee: 12_000, updated_slot: 30 })]);
    expect(feed[0]).toMatchObject({ amount: 1_200_001, fee: 12_000 });
  });

  it("turns placed into refunded", () => {
    let feed = mergeTrades([], [row("A:2:0", 10)]);
    feed = mergeTrades(feed, [row("A:2:0", 10, { status: "refunded", amount: 0, fee: 0, updated_slot: 15 })]);
    expect(feed[0].status).toBe("refunded");
  });

  it("never sends a settled row back to placed (late page or replayed message)", () => {
    let feed = mergeTrades([], [row("A:1:0", 10, { status: "filled", price: 0.6, amount: 1, updated_slot: 20 })]);
    const same = mergeTrades(feed, [row("A:1:0", 10)]);
    expect(same).toBe(feed);
    expect(feed[0].status).toBe("filled");
    // An older settled version doesn't replace a newer one either.
    feed = mergeTrades(feed, [row("A:1:0", 10, { status: "filled", price: 0.6, amount: 9, updated_slot: 15 })]);
    expect(feed[0].amount).toBe(1);
  });

  it("dedupes: the same message twice changes nothing", () => {
    const t = row("A:1:0", 10);
    const feed = mergeTrades([], [t]);
    expect(mergeTrades(feed, [{ ...t }])).toBe(feed);
    expect(mergeTrades(feed, [])).toBe(feed);
  });

  it("merges a fetched page with rows already streamed", () => {
    const streamed = mergeTrades([], [row("A:3:0", 30, { status: "filled", price: 0.5, amount: 1, updated_slot: 31 })]);
    const page = [row("A:3:0", 30), row("A:2:0", 20), row("A:1:0", 10)];
    const feed = mergeTrades(streamed, page);
    expect(feed.map((t) => t.id)).toEqual(["A:3:0", "A:2:0", "A:1:0"]);
    expect(feed[0].status).toBe("filled");
  });

  it("keeps the title when an update arrives without one", () => {
    let feed = mergeTrades([], [row("A:1:0", 10)]);
    feed = mergeTrades(feed, [row("A:1:0", 10, { status: "filled", price: 0.5, amount: 1, title: null, kind: null, updated_slot: 12 })]);
    expect(feed[0].title).toBe("Market A");
    expect(feed[0].kind).toBe("pyth_price");
  });

  it("caps the feed, dropping the oldest", () => {
    const rows = Array.from({ length: 10 }, (_, i) => row(`A:${i}:0`, i));
    const feed = mergeTrades([], rows, 4);
    expect(feed.map((t) => t.slot)).toEqual([9, 8, 7, 6]);
  });

  it("orders ties in a slot by id, stably", () => {
    const a = row("A:1:0", 5);
    const b = row("A:1:1", 5);
    expect([a, b].sort(compareTrades).map((t) => t.id)).toEqual(["A:1:1", "A:1:0"]);
  });
});

describe("stream messages and filters", () => {
  it("reads trade messages and ignores the rest", () => {
    const t = row("A:1:0", 10);
    expect(tradeOf(msg(t))).toEqual(t);
    expect(tradeOf({ type: "order_placed", market: "A", slot: 1 })).toBeNull();
    expect(tradeOf({ type: "trade", market: "A", slot: 1 })).toBeNull();
  });

  it("filters by market and kind", () => {
    const t = row("A:1:0", 10, { kind: "web_proof" });
    expect(matches(t, {})).toBe(true);
    expect(matches(t, { market: "A", kind: "web_proof" })).toBe(true);
    expect(matches(t, { market: "B" })).toBe(false);
    expect(matches(t, { kind: "pyth_price" })).toBe(false);
  });

  it("counts only ids not yet in the feed as new", () => {
    const feed = [row("A:1:0", 10)];
    const ids = newIds(feed, [row("A:1:0", 10, { status: "filled" }), row("A:1:1", 11), row("A:1:1", 11)]);
    expect([...ids]).toEqual(["A:1:1"]);
  });
});

describe("pages and counters", () => {
  const now = 100_000;
  const rows = [
    row("A:1:0", 1, { ts: now - 90_000, trader: "old", status: "filled", amount: 5 }),
    row("A:2:0", 2, { ts: now - 7200, trader: "alice", status: "filled", amount: 100 }),
    row("A:2:1", 3, { ts: now - 600, trader: "bob", status: "filled", amount: 200 }),
    row("B:1:0", 4, { ts: now - 60, trader: "carol" }),
    row("B:2:0", 5, { ts: now - 30, trader: "dan", status: "refunded", amount: 0 }),
  ];

  it("summarizes the last hour and day like the gateway", () => {
    expect(summarize(rows, now)).toEqual({ trades_1h: 2, volume_24h: 300, traders_24h: 4 });
    expect(summarize(rows, now, "B")).toEqual({ trades_1h: 1, volume_24h: 0, traders_24h: 2 });
  });

  it("pages newest first with a cursor", () => {
    const p1 = pageOf(rows, { limit: 2 }, now, 9);
    expect(p1.trades.map((t) => t.id)).toEqual(["B:2:0", "B:1:0"]);
    expect(p1.next).toBe("B:1:0");
    const p2 = pageOf(rows, { limit: 2, before: p1.next! }, now, 9);
    expect(p2.trades.map((t) => t.id)).toEqual(["A:2:1", "A:2:0"]);
    const p3 = pageOf(rows, { limit: 2, before: p2.next! }, now, 9);
    expect(p3.trades.map((t) => t.id)).toEqual(["A:1:0"]);
    expect(p3.next).toBeNull();
    expect(pageOf(rows, { market: "B" }, now, 9).trades).toHaveLength(2);
    expect(() => pageOf(rows, { before: "nope" }, now, 9)).toThrow();
  });
});

describe("a market's short trade list", () => {
  const feed = (n: number) => mergeTrades([], Array.from({ length: n }, (_, i) => row(`A:${i}:0`, 100 + i)));

  it("shows the newest five and counts the rest", () => {
    const { shown, rest, restLabel } = shortList(feed(25));
    expect(shown.map((t) => t.id)).toEqual(["A:24:0", "A:23:0", "A:22:0", "A:21:0", "A:20:0"]);
    expect(rest).toBe(20);
    expect(restLabel).toBe("20 more");
  });

  it("says 20+ when the source has older pages", () => {
    expect(shortList(feed(25), 5, true).restLabel).toBe("20+ more");
  });

  it("has nothing more to show at five or fewer", () => {
    expect(shortList(feed(5))).toMatchObject({ rest: 0, restLabel: null });
    expect(shortList(feed(3)).shown).toHaveLength(3);
    expect(shortList(feed(0))).toMatchObject({ shown: [], rest: 0, restLabel: null });
  });

  it("still offers older pages when all loaded rows fit", () => {
    expect(shortList(feed(4), 5, true).restLabel).toBe("Older trades");
  });

  it("a new trade pushes the oldest shown one into the count", () => {
    const before = shortList(feed(7));
    const after = shortList(mergeTrades(feed(7), [row("A:99:0", 500)]));
    expect(after.shown[0].id).toBe("A:99:0");
    expect(after.shown).toHaveLength(5);
    expect(after.rest).toBe(before.rest + 1);
  });
});

describe("a trade row's market name", () => {
  it("is the market's headline when the market is known, else the title the source sent", async () => {
    const { markets } = await mockSource().listMarkets({});
    const m = markets[0];
    const known = new Map([[m.address, m]]);
    const machine = 'site.api.espn.com — /header/competitions/0/competitors[/team/abbreviation="BOS"]/winner = true';
    expect(tradeTitle({ market: m.address, title: machine }, known)).toBe(headline(m));
    expect(tradeTitle({ market: "Other", title: "Will it rain?" }, known)).toBe("Will it rain?");
    expect(tradeTitle({ market: "Other", title: null })).toBeNull();
  });

  it("is already readable in the demo source, like the new gateway's titles", async () => {
    const { markets } = await mockSource().listMarkets({});
    for (const m of markets) expect(m.title).toBe(headline(m));
  });
});
