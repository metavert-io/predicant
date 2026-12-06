import { describe, expect, it } from "vitest";
import { anyInFlight, EVIDENCE_WAIT_SECS, LAND_MS, onTheWay, progressOf, Seen, SLOW_MS, TrackedOrder, waitsForEvidence, withReported } from "./tradeprogress";
import type { BatchView, MarketView, OrderView, TradeView } from "./types";

const ME = "Me1111111111111111111111111111111111111111";
const M = "Mkt1111111111111111111111111111111111111111";
const U = 1_000_000;

const tracked = (over: Partial<TrackedOrder> = {}): TrackedOrder => ({
  id: "t1",
  market: M,
  owner: ME,
  batchId: 7,
  side: "yes",
  action: "buy",
  shares: 50 * U,
  limit: 30 * U,
  placedAt: 0,
  baseline: { yes: 10 * U, no: 0 },
  ...over,
});

const order = (over: Partial<OrderView> = {}): OrderView => ({ index: 0, owner: ME, side: "yes", action: "buy", shares: 50 * U, limit: 30 * U, state: "pending", amount: 0, fee: 0, ...over });

const batch = (status: BatchView["status"], orders: OrderView[], over: Partial<BatchView> = {}): BatchView => ({
  address: "B",
  market: M,
  id: 7,
  status,
  open_slot: 100,
  close_slot: 110,
  cleared_slot: status === "cleared" ? 112 : 0,
  price_yes: status === "cleared" ? 0.4 : null,
  price_no: status === "cleared" ? 0.6 : null,
  orders,
  ...over,
});

function run(batches: BatchView[], opts: { holdings?: { yes: number; no: number } | null; slot?: number; now?: number; seen?: Record<string, Seen>; t?: TrackedOrder } = {}) {
  const seen = opts.seen ?? {};
  const [p] = progressOf({ tracked: [opts.t ?? tracked()], batches, holdings: opts.holdings === undefined ? { yes: 10 * U, no: 0 } : opts.holdings, slot: opts.slot ?? 105, now: opts.now ?? 1000, seen });
  return { p, seen };
}

describe("trade progress", () => {
  it("walks a buy from sent to done as the data arrives", () => {
    const seen: Record<string, Seen> = {};
    expect(run([], { seen }).p.stage).toBe("sent");
    const p1 = run([batch("open", [order()])], { seen, slot: 105 }).p;
    expect(p1.stage).toBe("collecting");
    expect(p1.closeSlot).toBe(110);
    expect(run([batch("open", [order()])], { seen, slot: 111 }).p.stage).toBe("clearing");
    const p3 = run([batch("cleared", [order({ state: "filled", amount: 20 * U, fee: 200_000 })])], { seen }).p;
    expect([p3.stage, p3.result, p3.price]).toEqual(["delivering", "filled", 0.4]);
    // Delivered, but the wallet still shows the old 10 YES: landing.
    expect(run([batch("cleared", [order({ state: "claimed", amount: 20 * U })])], { seen, now: 2000 }).p.stage).toBe("landing");
    // The wallet now shows 60 YES: done.
    expect(run([batch("cleared", [order({ state: "claimed", amount: 20 * U })])], { seen, now: 2500, holdings: { yes: 60 * U, no: 0 } }).p.stage).toBe("done");
  });

  it("calls it done a few seconds after delivery when the wallet can't show it (a sell's money)", () => {
    const seen: Record<string, Seen> = {};
    const t = tracked({ action: "sell", shares: 5 * U });
    const o = order({ action: "sell", shares: 5 * U, state: "claimed", amount: 2 * U });
    expect(run([batch("cleared", [o])], { seen, t, now: 1000 }).p.stage).toBe("landing");
    expect(run([batch("cleared", [o])], { seen, t, now: 1000 + LAND_MS }).p.stage).toBe("done");
  });

  it("says plainly when an order was left out", () => {
    const { p } = run([batch("cleared", [order({ state: "excluded" })])]);
    expect([p.stage, p.result, p.price]).toEqual(["delivering", "refund", null]);
    expect(onTheWay([p]).buying.yes).toBe(0);
  });

  it("never steps back when a lagging source reloads", () => {
    const seen: Record<string, Seen> = {};
    run([batch("cleared", [order({ state: "filled", amount: 20 * U })])], { seen });
    expect(run([batch("open", [order()])], { seen, slot: 105 }).p.stage).toBe("delivering");
  });

  it("keeps what it saw when the batch is closed after delivery", () => {
    const seen: Record<string, Seen> = {};
    const t = tracked({ action: "sell", shares: 5 * U });
    const o = order({ action: "sell", shares: 5 * U, state: "claimed", amount: 2 * U, fee: 20_000 });
    run([batch("cleared", [o])], { seen, t, now: 1000 });
    // The keeper closed the batch account: it is in no source any more.
    const gone = run([], { seen, t, now: 1500 }).p;
    expect([gone.stage, gone.result, gone.price, gone.order?.amount]).toEqual(["landing", "filled", 0.4, 2 * U]);
    expect(run([], { seen, t, now: 1500 + LAND_MS }).p.stage).toBe("done");
  });

  it("asks the trade records when the batch closed before the page saw it clear", () => {
    const seen: Record<string, Seen> = {};
    const t = tracked({ action: "sell", shares: 5 * U });
    run([batch("open", [order({ action: "sell", shares: 5 * U })])], { seen, t, slot: 111 });
    // Missing, and nothing says how it ended: no step forward, no result.
    const waiting = run([], { seen, t, slot: 120 }).p;
    expect([waiting.stage, waiting.result]).toEqual(["clearing", null]);
    const trade = { id: `${M}:7:0`, market: M, title: null, kind: null, batch_id: 7, index: 0, trader: t.owner, side: "yes", action: "sell", shares: 5 * U, price: 0.4, amount: 2 * U, fee: 20_000, status: "filled", slot: 100, ts: null, signature: "" } as unknown as TradeView;
    const [p] = progressOf({ tracked: [t], batches: [], holdings: null, slot: 120, now: 2000, seen, trades: [trade] });
    expect([p.stage, p.result, p.price]).toEqual(["landing", "filled", 0.4]);
  });

  it("flags a slow delivery so the page can offer Claim now", () => {
    const seen: Record<string, Seen> = {};
    const b = [batch("cleared", [order({ state: "filled", amount: 20 * U })])];
    expect(run(b, { seen, now: 1000 }).p.slow).toBe(false);
    expect(run(b, { seen, now: 1000 + SLOW_MS + 1 }).p.slow).toBe(true);
  });

  it("gives a before-deadline batch its 30-second evidence wait before calling clearing slow", () => {
    const b = [batch("open", [order()])];
    const clearing = (now: number, clearWaitMs: number, seen: Record<string, Seen>) =>
      progressOf({ tracked: [tracked()], batches: b, holdings: null, slot: 111, now, seen, clearWaitMs })[0];
    const plain: Record<string, Seen> = {};
    expect(clearing(1000, 0, plain).stage).toBe("clearing");
    expect(clearing(1000 + SLOW_MS + 1, 0, plain).slow).toBe(true);
    const waits: Record<string, Seen> = {};
    const wait = EVIDENCE_WAIT_SECS * 1000;
    clearing(1000, wait, waits);
    expect(clearing(1000 + SLOW_MS + 1, wait, waits).slow).toBe(false);
    expect(clearing(1000 + SLOW_MS + wait + 1, wait, waits).slow).toBe(true);
  });

  it("knows which markets wait for evidence before filling", () => {
    const m = (rule_kind: string, mode?: string) => ({ rule_kind, rule: mode ? { mode } : {} }) as unknown as MarketView;
    expect(waitsForEvidence(m("web_proof", "before_deadline"))).toBe(true);
    expect(waitsForEvidence(m("web_proof", "final_result"))).toBe(false);
    expect(waitsForEvidence(m("pyth_price"))).toBe(false);
  });

  it("matches two identical orders in one batch to two different entries", () => {
    const a = tracked({ id: "a" });
    const c = tracked({ id: "c" });
    const b = batch("cleared", [order({ index: 0, state: "claimed", amount: 20 * U }), order({ index: 1, state: "filled", amount: 20 * U })]);
    const ps = progressOf({ tracked: [a, c], batches: [b], holdings: null, slot: 120, now: 0, seen: {} });
    expect(ps.map((p) => p.order?.index).sort()).toEqual([0, 1]);
  });

  it("finds an order the portfolio reports before the market's batches do", () => {
    const merged = withReported(M, [], { pending: [{ market: M, batch_id: 7, close_slot: 110, order: order({ index: 2 }) }], unclaimed: [] });
    expect(run(merged, { slot: 105 }).p.stage).toBe("collecting");
    const cleared = withReported(M, [], { pending: [], unclaimed: [{ market: M, batch_id: 7, order: order({ state: "filled", amount: 20 * U }), price: 0.4 }] });
    expect(run(cleared).p.result).toBe("filled");
    // A batch the page already has wins over the portfolio's copy.
    const both = withReported(M, [batch("cleared", [order({ state: "claimed", amount: 20 * U })])], { pending: [{ market: M, batch_id: 7, close_slot: 110, order: order() }] });
    expect(both).toHaveLength(1);
  });

  it("counts what is on the way and stops once it lands", () => {
    const seen: Record<string, Seen> = {};
    const { p } = run([batch("open", [order()])], { seen });
    expect(onTheWay([p])).toEqual({ buying: { yes: 50 * U, no: 0 }, selling: { yes: 0, no: 0 } });
    expect(anyInFlight([p])).toBe(true);
    const done = run([batch("cleared", [order({ state: "claimed", amount: 20 * U })])], { seen, holdings: { yes: 60 * U, no: 0 } }).p;
    expect(onTheWay([done]).buying.yes).toBe(0);
    expect(anyInFlight([done])).toBe(false);
  });
});
