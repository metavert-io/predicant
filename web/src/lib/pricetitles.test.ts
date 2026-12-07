import { describe, expect, it } from "vitest";
import { feedPrice, headline, marketTitle } from "./render";
import { displayDecimals, moveLevel, movePercent, priceForPeople, pythRuleView, roundTo } from "./price";
import { priceSteps } from "./pickers";
import { fmtWhen } from "./format";
import { FEEDS } from "./constants";
import type { MarketView, PriceTestJson } from "./types";

const BTC = FEEDS.find((f) => f.symbol === "BTC/USD")!;
const SOL = FEEDS.find((f) => f.symbol === "SOL/USD")!;
const NOW = { now: Date.UTC(2026, 11, 6) / 1000 };

/** A price market as the gateway serves it (rule view, close and the opening fields). */
const market = (feed: typeof BTC, test: PriceTestJson, closeTs: number, open?: { price: string; ts: number }) => ({
  rule_kind: "pyth_price" as const,
  rule: pythRuleView({ feed_id: feed.feedIdHex, expo: -8, mint: feed.mint, test, max_conf_bps: 100, max_delay_secs: 120, witnesses: [], threshold: 3 }) as unknown as MarketView["rule"],
  close_ts: closeTs,
  ...(open ? { open_price: open.price, open_publish_time: open.ts } : { open_price: "0", open_publish_time: 0 }),
});

describe("price market questions", () => {
  // Devnet's GG12fDDhrNgFjXNUscgR276WjPSue1hYciDsmoedCogj and 78KmYsnnMNy6TNERoWpBNa1JBtr7h2Q4W6dKwvBqsoKa, as served on 2026-12-06.
  const gg12 = market(BTC, { type: "move", bps: -300 }, 1_796_590_800, { price: "5937936538639", ts: 1_796_224_123 });
  const k78 = market(BTC, { type: "move", bps: 200 }, 1_796_562_000, { price: "5861990259999", ts: 1_796_220_000 });

  it("reads a move as the dollar level once trading has opened, rounded the safe way", () => {
    expect(headline(gg12, NOW)).toBe("Will BTC/USD be $57,597.98 or lower at 21:00 UTC, Sun 6 Dec?");
    expect(headline(k78, NOW)).toBe("Will BTC/USD be $59,792.31 or higher at 13:00 UTC, Sun 6 Dec?");
    // The API title (render::market_title) names the same level.
    expect(marketTitle(gg12.rule_kind, gg12.rule, gg12.close_ts, gg12)).toBe("BTC/USD ≤ 57597.98 (open − 3.00%) at 2026-12-06 21:00:00 UTC");
    expect(marketTitle(k78.rule_kind, k78.rule, k78.close_ts, k78)).toBe("BTC/USD ≥ 59792.31 (open + 2.00%) at 2026-12-06 13:00:00 UTC");
  });

  it("before trading opens, says the move from the price then", () => {
    const sol = market(SOL, { type: "move", bps: 500 }, 1_796_677_200);
    expect(headline(sol, NOW)).toBe("Will SOL/USD be at least 5% above its price when trading opens, at 21:00 UTC, Mon 7 Dec?");
    expect(headline(market(SOL, { type: "move", bps: -250 }, 1_796_677_200), NOW)).toBe("Will SOL/USD be at least 2.5% below its price when trading opens, at 21:00 UTC, Mon 7 Dec?");
    expect(marketTitle(sol.rule_kind, sol.rule, sol.close_ts, sol)).toBe("SOL/USD ≥ open + 5.00% at 2026-12-07 21:00:00 UTC");
  });

  it("shows levels and ranges to the cent at most", () => {
    expect(headline(market(BTC, { type: "level", cmp: "lt", level: "5800000000000" }, 1_796_752_800), NOW)).toBe("Will BTC/USD be below $58,000 at 18:00 UTC, Tue 8 Dec?");
    expect(headline(market(SOL, { type: "level", cmp: "gte", level: "7050000000" }, 1_796_752_800), NOW)).toBe("Will SOL/USD be $70.50 or higher at 18:00 UTC, Tue 8 Dec?");
    // A level with more decimals than cents is rounded so the words stay exactly right at cents.
    expect(headline(market(SOL, { type: "level", cmp: "gte", level: "7236595163" }, 1_796_752_800), NOW)).toBe("Will SOL/USD be $72.37 or higher at 18:00 UTC, Tue 8 Dec?");
    expect(headline(market(SOL, { type: "level", cmp: "lt", level: "7236595163" }, 1_796_752_800), NOW)).toBe("Will SOL/USD be below $72.37 at 18:00 UTC, Tue 8 Dec?");
    expect(headline(market(SOL, { type: "level", cmp: "lte", level: "7236595163" }, 1_796_752_800), NOW)).toBe("Will SOL/USD be $72.36 or lower at 18:00 UTC, Tue 8 Dec?");
    expect(headline(market(SOL, { type: "level", cmp: "gt", level: "7236595163" }, 1_796_752_800), NOW)).toBe("Will SOL/USD be above $72.36 at 18:00 UTC, Tue 8 Dec?");
    expect(headline(market(SOL, { type: "range", low: "6900000000", high: "7200000000" }, 1_796_752_800), NOW)).toBe("Will SOL/USD be at least $69 and below $72 at 18:00 UTC, Tue 8 Dec?");
    // Another year is written out.
    expect(headline(market(SOL, { type: "level", cmp: "gte", level: "7000000000" }, 1_799_355_600), NOW)).toBe("Will SOL/USD be $70 or higher at 21:00 UTC, Thu 7 Jan 2027?");
  });
});

describe("prices for people", () => {
  it("rounds to cents from $1, four significant digits below, and the way it is told", () => {
    expect(priceForPeople("59379.36538639", "USD")).toBe("$59,379.37");
    expect(priceForPeople("58000.00", "USD")).toBe("$58,000");
    expect(priceForPeople("70.50", "USD")).toBe("$70.50");
    expect(priceForPeople("0.001234567", "USD")).toBe("$0.001235");
    expect(priceForPeople("0.5", "USD")).toBe("$0.50");
    expect(priceForPeople("72.361", "USD", "up")).toBe("$72.37");
    expect(priceForPeople("72.369", "USD", "down")).toBe("$72.36");
    expect(priceForPeople("0.05", "ETH")).toBe("0.05 ETH");
    expect(priceForPeople("1234.5", null)).toBe("1,234.50");
  });

  it("finds the level a move compares with exactly, as the program does", () => {
    // YES iff price·10⁴ ≤ open·(10⁴ − 300): 57,597.98442… → 57,597.98 or lower is exactly right at cents.
    expect(moveLevel(5_937_936_538_639n, -8, -300)).toBe("57597.98");
    expect(moveLevel(10_000_000_000n, -8, 500)).toBe("105.00");
    expect(moveLevel(12_345n, -8, -100)).toBe("0.0001222");
    expect([displayDecimals(5n, 0, 8), displayDecimals(5n, 1, 8), displayDecimals(5n, 4, 8), displayDecimals(5n, 12, 8)]).toEqual([2, 4, 7, 8]);
    expect([roundTo(-15n, 1, 0, "up"), roundTo(-15n, 1, 0, "down"), roundTo(-15n, 1, 0, "nearest")]).toEqual([-1n, -2n, -2n]);
    expect([movePercent(300), movePercent(-250), movePercent(1), movePercent(10_000)]).toEqual(["3", "2.5", "0.01", "100"]);
  });

  it("offers round levels around the live price", () => {
    expect(priceSteps(70.82)).toEqual(["68", "69", "70", "71", "72", "73"]);
    expect(priceSteps(59_379.37)).toEqual(["57000", "58000", "59000", "60000", "61000", "62000"]);
    expect(priceSteps(146.37)).toEqual(["142", "144", "146", "148", "150", "152"]);
    expect(priceSteps(0.0012345)).toEqual(["0.00118", "0.00120", "0.00122", "0.00124", "0.00126", "0.00128"]);
    expect(priceSteps(0)).toEqual([]);
  });

  it("writes times in UTC with the zone, or in a zone given", () => {
    expect(fmtWhen(1_796_590_800, NOW)).toBe("21:00 UTC, Sun 6 Dec");
    expect(fmtWhen(1_796_590_800, { ...NOW, timeZone: "America/New_York" })).toBe("4:00 PM EST, Sun 6 Dec");
  });
});

describe("a feed's recorded prices on a market page", () => {
  const rule = (feed: typeof BTC) => market(feed, { type: "move", bps: 200 }, 0).rule;
  it("groups thousands and keeps cents (the exact value stays in the title)", () => {
    // Devnet's 78KmYsnn…: the settling median and the opening price, as the chain recorded them.
    expect(feedPrice(rule(BTC), "46273.70692015")).toBe("$46,273.71");
    expect(feedPrice(rule(BTC), "58619.90259999")).toBe("$58,619.90");
    expect(feedPrice(rule(SOL), "61.66814347")).toBe("$61.67");
  });
});
