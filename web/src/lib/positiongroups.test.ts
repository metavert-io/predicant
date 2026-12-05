import { describe, expect, it } from "vitest";
import { awaitingResult, expectedSettleTs, groupPositions, pastKind } from "./positiongroups";
import type { HistoryFill, HistoryMarket, MarketView, PositionView } from "./types";

const U = 1_000_000;
const NOW = 1_800_000_000;
const H = 3600;

function market(address: string, o: Partial<MarketView> = {}): MarketView {
  return {
    address,
    title: address,
    rule_kind: "token_supply",
    rule: {},
    close_ts: NOW + 10 * H,
    status: "trading",
    outcome: "none",
    price_yes: 0.5,
    batch_slots: 10,
    ...o,
  } as MarketView;
}

function pos(market: string, o: Partial<PositionView> = {}): PositionView {
  return { market, title: market, yes: 10 * U, no: 0, status: "trading", outcome: "none", redeemable: 0, ...o };
}

function hist(market: string, o: Partial<HistoryMarket> = {}): HistoryMarket {
  return {
    market,
    title: market,
    status: "settled",
    outcome: "yes",
    settled_ts: NOW - 5 * H,
    close_ts: NOW - 6 * H,
    first_ts: null,
    last_ts: null,
    result: "won",
    side: "yes",
    held: { yes: 0, no: 0 },
    bought: { yes: 10 * U, no: 0 },
    avg_price: { yes: 0.4, no: null },
    orders: 1,
    fees: 0,
    cost: 4 * U,
    received: 10 * U,
    value: 0,
    pnl: 6 * U,
    pnl_pct: 1.5,
    fills: [],
    ...o,
  };
}

const redeemFill = (amount: number): HistoryFill => ({ kind: "redeem", amount, ts: NOW, slot: 1, signature: "s" });

describe("expectedSettleTs", () => {
  it("is the close for price, token and deadline web markets", () => {
    expect(expectedSettleTs(market("a", { rule_kind: "pyth_price" }))).toBe(NOW + 10 * H);
    expect(expectedSettleTs(market("b"))).toBe(NOW + 10 * H);
    expect(expectedSettleTs(market("c", { rule_kind: "web_proof", rule: { mode: "before_deadline", observe_after: NOW + 20 * H } }))).toBe(NOW + 10 * H);
  });
  it("is when evidence starts to count for final-record web markets, even after close", () => {
    expect(expectedSettleTs(market("d", { rule_kind: "web_proof", rule: { mode: "final_result", observe_after: NOW + 12 * H } }))).toBe(NOW + 12 * H);
    expect(expectedSettleTs(market("e", { rule_kind: "web_proof", rule: { mode: "final_result", observe_after: 0 } }))).toBe(NOW + 10 * H);
  });
});

describe("awaitingResult", () => {
  it("is true once a result is posted or trading is over", () => {
    expect(awaitingResult(market("a"), NOW)).toBe(false);
    expect(awaitingResult(market("b", { status: "observed" }), NOW)).toBe(true);
    expect(awaitingResult(market("c", { close_ts: NOW - H }), NOW)).toBe(true);
    expect(awaitingResult(market("d", { trading_end: NOW - 1, close_ts: NOW + H }), NOW)).toBe(true);
  });
});

describe("groupPositions", () => {
  it("puts what can be redeemed first (oldest settlement first), then awaiting-result before trading, each soonest first", () => {
    const markets = new Map(
      [
        market("t-late", { close_ts: NOW + 30 * H }),
        market("t-soon", { close_ts: NOW + 2 * H }),
        market("aw-closed", { close_ts: NOW - 2 * H }),
        market("aw-posted", { status: "proposed", close_ts: NOW - 4 * H }),
        market("web-final", { rule_kind: "web_proof", close_ts: NOW + H, rule: { mode: "final_result", observe_after: NOW + 40 * H } }),
        market("r-new", { status: "settled", outcome: "yes", close_ts: NOW - 2 * H }),
        market("r-old", { status: "settled", outcome: "invalid", close_ts: NOW - 50 * H }),
      ].map((m) => [m.address, m]),
    );
    const positions = [
      pos("t-late"),
      pos("web-final"),
      pos("r-new", { status: "settled", outcome: "yes", redeemable: 10 * U }),
      pos("aw-closed"),
      pos("t-soon"),
      pos("r-old", { status: "settled", outcome: "invalid", yes: 4 * U, no: 4 * U, redeemable: 4 * U }),
      pos("aw-posted"),
    ];
    const history = [hist("r-new", { settled_ts: NOW - H }), hist("r-old", { settled_ts: NOW - 48 * H, outcome: "invalid" })];
    const g = groupPositions({ positions, markets, history, now: NOW });
    expect(g.redeem.map((r) => r.position.market)).toEqual(["r-old", "r-new"]);
    expect(g.redeem[0].at).toBe(NOW - 48 * H);
    expect(g.open.map((r) => [r.position.market, r.group])).toEqual([
      ["aw-posted", "awaiting"],
      ["aw-closed", "awaiting"],
      ["t-soon", "trading"],
      ["t-late", "trading"],
      ["web-final", "trading"],
    ]);
    expect(g.past).toEqual([]);
  });

  it("breaks ties by title", () => {
    const markets = new Map(["b", "a", "c"].map((k) => [k, market(k, { title: k })]));
    const g = groupPositions({ positions: [pos("b"), pos("c"), pos("a")], markets, history: null, now: NOW, titleOf: (k) => `Market ${k}` });
    expect(g.open.map((r) => r.title)).toEqual(["Market a", "Market b", "Market c"]);
  });

  it("puts finished markets in Past, newest settlement first: redeemed, lost with shares still held, lost, sold", () => {
    const markets = new Map([market("lost-held", { status: "settled", outcome: "no" })].map((m) => [m.address, m]));
    const positions = [pos("lost-held", { status: "settled", outcome: "no", yes: 25 * U, redeemable: 0 })];
    const history = [
      hist("redeemed", { settled_ts: NOW - 10 * H, fills: [redeemFill(10 * U)] }),
      hist("lost-held", { outcome: "no", settled_ts: NOW - 2 * H, held: { yes: 25 * U, no: 0 }, received: 0, pnl: -4 * U, result: "lost" }),
      hist("lost", { outcome: "no", settled_ts: NOW - 30 * H, received: 0, pnl: -4 * U, result: "lost" }),
      hist("sold", { outcome: "no", settled_ts: NOW - 20 * H, received: 5 * U, pnl: U, fills: [{ kind: "sell", amount: 5 * U, ts: NOW, slot: 1, signature: "x" }] }),
      hist("still-open", { status: "trading", outcome: null, settled_ts: null }),
    ];
    const g = groupPositions({ positions, markets, history, now: NOW });
    expect(g.redeem).toEqual([]);
    expect(g.open).toEqual([]);
    expect(g.past.map((r) => [r.market, r.kind])).toEqual([
      ["lost-held", "lost"],
      ["redeemed", "redeemed"],
      ["sold", "sold"],
      ["lost", "lost"],
    ]);
    const held = g.past[0];
    expect(held).toMatchObject({ outcome: "no", cost: 4 * U, received: 0, pnl: -4 * U, settled_ts: NOW - 2 * H, held: { yes: 25 * U, no: 0 } });
  });

  it("keeps a market with something left to redeem out of Past, even after an earlier redemption", () => {
    const markets = new Map([market("m", { status: "settled", outcome: "yes" })].map((m) => [m.address, m]));
    const g = groupPositions({
      positions: [pos("m", { status: "settled", outcome: "yes", redeemable: 3 * U, yes: 3 * U })],
      markets,
      history: [hist("m", { fills: [redeemFill(7 * U)], held: { yes: 3 * U, no: 0 } })],
      now: NOW,
    });
    expect(g.redeem.map((r) => r.position.market)).toEqual(["m"]);
    expect(g.past).toEqual([]);
  });

  it("without a gateway: Past has the losing shares still held, with money from pnl when there is any, dated by close", () => {
    const markets = new Map([market("m", { status: "settled", outcome: "yes", close_ts: NOW - 3 * H })].map((m) => [m.address, m]));
    const g = groupPositions({
      positions: [pos("m", { status: "settled", outcome: "yes", yes: 0, no: 8 * U, redeemable: 0 })],
      markets,
      history: null,
      now: NOW,
    });
    expect(g.past).toEqual([
      { market: "m", title: "m", outcome: "yes", kind: "lost", cost: null, received: null, pnl: null, settled_ts: null, close_ts: NOW - 3 * H, held: { yes: 0, no: 8 * U } },
    ]);
  });
});

describe("pastKind", () => {
  it("tells redeemed from lost and sold", () => {
    expect(pastKind(hist("a", { fills: [redeemFill(5)] }), undefined)).toBe("redeemed");
    expect(pastKind(hist("a", { fills: [redeemFill(0)] }), undefined)).toBe("lost");
    expect(pastKind(hist("a", { fills: [redeemFill(5)] }), { yes: 2, no: 0 })).toBe("redeemed");
    expect(pastKind(hist("a", { held: { yes: 2, no: 0 }, fills: [{ kind: "sell", amount: 3, ts: 0, slot: 0, signature: "" }] }), undefined)).toBe("lost");
    expect(pastKind(hist("a", { fills: [{ kind: "sets_out", amount: 3, ts: 0, slot: 0, signature: "" }] }), undefined)).toBe("sold");
    expect(pastKind(hist("a"), undefined)).toBe("lost");
    expect(pastKind(undefined, { yes: 0, no: 1 })).toBe("lost");
  });
});
