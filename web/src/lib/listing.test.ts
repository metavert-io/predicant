import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { feedRows, hiddenReason, hideUnlisted, INVALID_CUTOFF_TS, isListed, OWN_POSITIONS } from "./listing";
import { mockSource } from "./mock";
import { groupPositions } from "./positiongroups";
import type { MarketView, PositionView } from "./types";

const settledInvalid = (close_ts: number) => ({ rule_kind: "pyth_price" as const, status: "settled" as const, outcome: "invalid" as const, close_ts });

describe("which markets lists leave out", () => {
  it("puts the INVALID cutoff at 2026-12-07 08:00 UTC", () => {
    expect(new Date(INVALID_CUTOFF_TS * 1000).toISOString()).toBe("2026-12-07T08:00:00.000Z");
  });

  it("hides INVALID results that closed before the cutoff, not at or after it", () => {
    expect(hiddenReason(settledInvalid(INVALID_CUTOFF_TS - 1))).toBe("old_invalid");
    expect(hiddenReason(settledInvalid(INVALID_CUTOFF_TS))).toBeNull();
    expect(hiddenReason(settledInvalid(INVALID_CUTOFF_TS + 3600))).toBeNull();
  });

  it("keeps old markets that aren't settled INVALID: YES and NO results, and markets still waiting to settle", () => {
    const old = INVALID_CUTOFF_TS - 86_400;
    expect(isListed({ rule_kind: "pyth_price", status: "settled", outcome: "yes", close_ts: old })).toBe(true);
    expect(isListed({ rule_kind: "pyth_price", status: "settled", outcome: "no", close_ts: old })).toBe(true);
    expect(isListed({ rule_kind: "web_proof", status: "observed", outcome: "none", close_ts: old })).toBe(true);
    expect(isListed({ rule_kind: "web_proof", status: "trading", outcome: "none", close_ts: old })).toBe(true);
  });

  it("hides test markets only when marked, whatever their title or date", () => {
    const m = { rule_kind: "pyth_price" as const, status: "trading" as const, outcome: "none" as const, close_ts: INVALID_CUTOFF_TS + 86_400 };
    expect(hiddenReason({ ...m, test: true })).toBe("test");
    expect(hiddenReason({ ...m, test: false })).toBeNull();
    expect(hiddenReason(m)).toBeNull();
  });

  it("still hides retired kinds", () => {
    expect(hiddenReason({ rule_kind: "token_balance", status: "trading", outcome: "none", close_ts: INVALID_CUTOFF_TS + 1 })).toBe("retired");
  });
});

describe("the data source's lists", () => {
  // The demo data's dates are relative to now and the INVALID cutoff is a fixed date, so hold the
  // clock where the demo's INVALID market still closed before the cutoff.
  beforeEach(() => {
    vi.useFakeTimers({ toFake: ["Date"], now: new Date("2026-12-08T12:00:00Z") });
  });
  afterEach(() => {
    vi.useRealTimers();
  });

  it("leave out the demo's test market and old INVALID market, which still open by address", async () => {
    const raw = mockSource();
    const all = (await raw.listMarkets({})).markets;
    const test = all.find((m) => m.test);
    const oldInvalid = all.find((m) => m.outcome === "invalid" && m.status === "settled" && m.close_ts < INVALID_CUTOFF_TS);
    expect(test, "the demo data has a test market").toBeTruthy();
    expect(oldInvalid, "the demo data has an old INVALID market").toBeTruthy();

    const src = hideUnlisted(raw);
    const shown = (await src.listMarkets({})).markets.map((m) => m.address);
    expect(shown).not.toContain(test!.address);
    expect(shown).not.toContain(oldInvalid!.address);
    expect(shown.length).toBeGreaterThan(0);
    // With a filter too (the Markets page asks with one).
    expect((await src.listMarkets({ status: "", q: "SOL" })).markets.map((m) => m.address)).not.toContain(test!.address);
    expect((await src.getMarket(test!.address)).market.test).toBe(true);
    expect((await src.getMarket(oldInvalid!.address)).market.outcome).toBe("invalid");
  });

  it("give the Portfolio every market, so a wallet's own positions in hidden ones still show and redeem", async () => {
    const src = hideUnlisted(mockSource());
    const every = (await src.listMarkets(OWN_POSITIONS)).markets;
    const oldInvalid = every.find((m) => hiddenReason(m) === "old_invalid")!;
    const test = every.find((m) => hiddenReason(m) === "test")!;
    expect(oldInvalid && test).toBeTruthy();
    const byAddr = new Map<string, MarketView>(every.map((m) => [m.address, m]));
    const positions: PositionView[] = [
      { market: oldInvalid.address, title: oldInvalid.title, yes: 10_000_000, no: 0, status: "settled", outcome: "invalid", redeemable: 5_000_000 },
      { market: test.address, title: test.title, yes: 2_000_000, no: 0, status: test.status, outcome: test.outcome, redeemable: 0 },
    ];
    const groups = groupPositions({ positions, markets: byAddr, history: null, now: INVALID_CUTOFF_TS });
    expect(groups.redeem.map((r) => r.position.market)).toEqual([oldInvalid.address]);
    expect(groups.open.map((r) => r.position.market)).toContain(test.address);
  });
});

describe("feeds across markets", () => {
  it("leave out trades the gateway marks as a test market's and trades in markets lists hide", () => {
    const rows = [
      { id: "1", market: "A" },
      { id: "2", market: "B", test: true },
      { id: "3", market: "C" },
    ];
    expect(feedRows(rows, new Set(["C"])).map((r) => r.id)).toEqual(["1"]);
    expect(feedRows(rows, new Set()).map((r) => r.id)).toEqual(["1", "3"]);
  });
});
