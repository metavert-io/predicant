import { describe, expect, it } from "vitest";
import { countdown, doneCount, fastMarkets, markVisited, mergeDone, nextStep, stepsFromFacts, visitedExtras, type Facts } from "./onboarding";
import type { MarketView } from "./types";

const mem = () => {
  const m = new Map<string, string>();
  return { getItem: (k: string) => m.get(k) ?? null, setItem: (k: string, v: string) => void m.set(k, v) };
};
const none: Facts = { address: null, sol: null, cash: null, positions: null, badgesOwned: 0, createdMarket: false };
const W = "WaLLet1111111111111111111111111111111111111";

describe("the Start here steps", () => {
  it("does nothing for a visitor with no wallet, and starts at connecting one", () => {
    const d = stepsFromFacts(none);
    expect(doneCount(d)).toBe(0);
    expect(nextStep(d)?.id).toBe("connect");
    // Facts left over from another wallet never tick a step without a wallet.
    expect(doneCount(stepsFromFacts({ ...none, sol: 5, cash: 5, badgesOwned: 2, createdMarket: true, positions: [{ traded: true, settled: true }] }))).toBe(0);
  });

  it("ticks each step from what the wallet has done, in order", () => {
    let f: Facts = { ...none, address: W };
    expect(nextStep(stepsFromFacts(f))?.id).toBe("fund");
    f = { ...f, sol: 1_000_000, cash: 0 };
    expect(nextStep(stepsFromFacts(f))?.id).toBe("fund"); // SOL without pUSDC isn't enough to trade
    f = { ...f, cash: 100_000_000 };
    expect(nextStep(stepsFromFacts(f))?.id).toBe("trade");
    f = { ...f, positions: [{ traded: true, settled: false }] };
    expect(nextStep(stepsFromFacts(f))?.id).toBe("settle");
    f = { ...f, positions: [{ traded: true, settled: true }] };
    expect(nextStep(stepsFromFacts(f))?.id).toBe("badge");
    f = { ...f, badgesOwned: 1 };
    expect(nextStep(stepsFromFacts(f))?.id).toBe("create");
    f = { ...f, createdMarket: true };
    expect(nextStep(stepsFromFacts(f))).toBeNull();
    expect(doneCount(stepsFromFacts(f))).toBe(6);
  });

  it("remembers a finished step for the wallet, but not for another wallet or with none connected", () => {
    const s = mem();
    const funded = stepsFromFacts({ ...none, address: W, sol: 1, cash: 1 });
    expect(mergeDone(W, funded, s).fund).toBe(true);
    // The money is spent: the step stays done.
    const spent = stepsFromFacts({ ...none, address: W, sol: 1, cash: 0 });
    expect(spent.fund).toBe(false);
    expect(mergeDone(W, spent, s).fund).toBe(true);
    expect(mergeDone("Other", stepsFromFacts({ ...none, address: "Other" }), s).fund).toBe(false);
    expect(doneCount(mergeDone(null, spent, s))).toBe(0);
  });

  it("ticks an extra when its page is opened", () => {
    const s = mem();
    markVisited("/portfolio", s);
    expect(visitedExtras(s).size).toBe(0);
    markVisited("/agents", s);
    markVisited("/agents", s);
    expect([...visitedExtras(s)]).toEqual(["agent"]);
  });
});

describe("the five-minute markets", () => {
  const now = 1_000_000;
  const m = (address: string, over: Partial<MarketView>): MarketView =>
    ({ address, tags: ["fast", "sol"], status: "trading", outcome: "none", close_ts: now + 200, opened: true, batch_slots: 10, rule_kind: "pyth_price", ...over }) as MarketView;

  it("picks the one trading, the ones settling and the last result, and ignores other markets", () => {
    const list = [
      m("old", { status: "settled", outcome: "yes", close_ts: now - 2000 }),
      m("last", { status: "settled", outcome: "no", close_ts: now - 700 }),
      m("invalid", { status: "settled", outcome: "invalid", close_ts: now - 600 }),
      m("settling", { status: "observed", close_ts: now - 100 }),
      m("stuck", { status: "observed", close_ts: now - 3 * 3600 }),
      m("open", { close_ts: now + 250 }),
      m("other", { tags: ["sol"], close_ts: now + 900 }),
    ];
    const f = fastMarkets(list, now);
    expect(f.trading?.address).toBe("open");
    expect(f.settling.map((x) => x.address)).toEqual(["settling"]);
    expect(f.last?.address).toBe("last");
  });

  it("finds nothing in an empty or unloaded list", () => {
    expect(fastMarkets(null, now)).toEqual({ trading: null, settling: [], last: null });
    expect(fastMarkets([m("other", { tags: [] })], now).trading).toBeNull();
  });

  it("counts down in minutes and seconds", () => {
    expect(countdown(245)).toBe("4 min 05 s");
    expect(countdown(50)).toBe("50 s");
    expect(countdown(0)).toBe("");
  });
});

describe("opening by itself", () => {
  const mem = () => {
    const m = new Map<string, string>();
    return { getItem: (k: string) => m.get(k) ?? null, setItem: (k: string, v: string) => void m.set(k, v) };
  };
  it("once per session, on the home page, with steps left and room for it", async () => {
    const { shouldAutoOpen, markAutoOpened } = await import("./onboarding");
    const s = mem();
    const home = { pathname: "/", allDone: false, width: 1440 };
    expect(shouldAutoOpen(home, s)).toBe(true);
    expect(shouldAutoOpen({ ...home, pathname: "/faucet" }, s)).toBe(false);
    expect(shouldAutoOpen({ ...home, allDone: true }, s)).toBe(false);
    expect(shouldAutoOpen({ ...home, width: 390 }, s)).toBe(false);
    markAutoOpened(s);
    expect(shouldAutoOpen(home, s)).toBe(false);
    // A new session (a new tab or window) starts again.
    expect(shouldAutoOpen(home, mem())).toBe(true);
  });
});

describe("going on after a step", () => {
  it("opens on the next step when the same wallet finishes one, not while its facts load", async () => {
    const { steppedForward, SETTLE_MS } = await import("./onboarding");
    const prev = { owner: "A", count: 2, since: 0 };
    const now = { owner: "A", count: 3, at: SETTLE_MS + 1, width: 1440 };
    expect(steppedForward(prev, now)).toBe(true);
    // Right after connecting, steps tick from what the wallet already did.
    expect(steppedForward(prev, { ...now, at: 1000 })).toBe(false);
    // Another wallet, no progress, everything done, a phone.
    expect(steppedForward(prev, { ...now, owner: "B" })).toBe(false);
    expect(steppedForward({ ...prev, owner: null }, { ...now, owner: null })).toBe(false);
    expect(steppedForward(prev, { ...now, count: 2 })).toBe(false);
    expect(steppedForward(prev, { ...now, count: 6 })).toBe(false);
    expect(steppedForward(prev, { ...now, width: 390 })).toBe(false);
  });
});
