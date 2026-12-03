import { describe, expect, it } from "vitest";
import { myOrders, normalizePortfolio, OPTIMISTIC_MS, ordersInBatches, PlacedOrder } from "./portfolio";
import type { BatchView, OrderView } from "./types";

const ME = "Me1111111111111111111111111111111111111111";
const M = "Mkt111111111111111111111111111111111111111";

function order(index: number, over: Partial<OrderView> = {}): OrderView {
  return { index, owner: ME, side: "yes", action: "buy", shares: 3_400_000, limit: 2_000_000, state: "pending", amount: 0, fee: 0, ...over };
}

function batch(id: number, status: "open" | "cleared", orders: OrderView[], over: Partial<BatchView> = {}): BatchView {
  return { address: `B${id}`, market: M, id, status, open_slot: 100, close_slot: 120, cleared_slot: status === "cleared" ? 125 : 0, price_yes: status === "cleared" ? 0.6 : null, price_no: status === "cleared" ? 0.4 : null, orders, ...over };
}

describe("normalizePortfolio", () => {
  it("accepts an older gateway's flat unclaimed rows and no pending", () => {
    const p = normalizePortfolio({ slot: 9, positions: [], usdc: 5, unclaimed: [{ market: M, batch_id: 94, index: 2, state: "filled" }] });
    expect(p.pending).toEqual([]);
    expect(p.unclaimed).toEqual([{ market: M, title: M, batch_id: 94, order: undefined, price: null, index: 2, state: "filled" }]);
  });

  it("keeps the current shape as it is", () => {
    const o = order(1, { state: "filled", amount: 2_040_000 });
    const p = normalizePortfolio({
      slot: 9,
      positions: [],
      usdc: 5,
      unclaimed: [{ market: M, title: "Rain?", batch_id: 94, order: o, price: 0.6 }],
      pending: [{ market: M, title: "Rain?", batch_id: 95, close_slot: 140, order: order(0) }],
    });
    expect(p.unclaimed[0]).toMatchObject({ title: "Rain?", order: o, price: 0.6, index: 1, state: "filled" });
    expect(p.pending).toEqual([{ market: M, title: "Rain?", batch_id: 95, close_slot: 140, order: order(0) }]);
  });

  it("drops rows it can't use instead of throwing", () => {
    const p = normalizePortfolio({ unclaimed: [null, 3, { market: M }, { batch_id: 1 }], pending: [{ market: M, batch_id: 1 }, { market: M, batch_id: 2, order: { side: "maybe" } }] });
    expect(p).toEqual({ slot: 0, positions: [], usdc: 0, unclaimed: [], pending: [] });
  });
});

describe("ordersInBatches", () => {
  it("splits this owner's orders into pending and undelivered", () => {
    const bs = [batch(95, "open", [order(0), order(1, { owner: "Other" })]), batch(94, "cleared", [order(0, { state: "filled" }), order(1, { state: "claimed" }), order(2, { state: "excluded" })])];
    const r = ordersInBatches(ME, M, "Rain?", bs);
    expect(r.pending.map((p) => [p.batch_id, p.order.index, p.close_slot])).toEqual([[95, 0, 120]]);
    expect(r.unclaimed.map((u) => [u.batch_id, u.index, u.state, u.price])).toEqual([
      [94, 0, "filled", 0.6],
      [94, 2, "excluded", 0.6],
    ]);
  });
});

describe("myOrders on a market page", () => {
  const base = { owner: ME, market: M, title: "Rain?", now: 1_000_000 };
  const placed = (over: Partial<PlacedOrder> = {}): PlacedOrder => ({ market: M, owner: ME, batch_id: 95, side: "yes", action: "buy", shares: 3_400_000, limit: 2_000_000, at: 1_000_000 - 500, ...over });

  it("shows an order just placed before any source reports it", () => {
    const r = myOrders({ ...base, batches: [], portfolio: null, placed: [placed()] });
    expect(r.pending).toHaveLength(1);
    expect(r.pending[0]).toMatchObject({ batch_id: 95, optimistic: true, order: { side: "yes", action: "buy", shares: 3_400_000, limit: 2_000_000 } });
    expect(r.stillPlaced).toHaveLength(1);
  });

  it("lets the reported order replace the placed one", () => {
    const r = myOrders({ ...base, batches: [batch(95, "open", [order(3)])], portfolio: null, placed: [placed()] });
    expect(r.pending.map((p) => [p.order.index, !!p.optimistic])).toEqual([[3, false]]);
    expect(r.stillPlaced).toEqual([]);
  });

  it("matches a placed order to one reported order only", () => {
    const r = myOrders({ ...base, batches: [batch(95, "open", [order(3)])], portfolio: null, placed: [placed(), placed({ at: 1_000_000 - 100 })] });
    expect(r.pending.map((p) => !!p.optimistic)).toEqual([false, true]);
  });

  it("drops a placed order once its batch cleared or after a while", () => {
    const cleared = myOrders({ ...base, batches: [batch(95, "cleared", [order(3, { state: "filled" })])], portfolio: null, placed: [placed()] });
    expect(cleared.pending).toEqual([]);
    expect(cleared.unclaimed.map((u) => u.state)).toEqual(["filled"]);
    const old = myOrders({ ...base, batches: [], portfolio: null, placed: [placed({ at: base.now - OPTIMISTIC_MS - 1 })] });
    expect(old.pending).toEqual([]);
  });

  it("joins the portfolio's pending with the batches' without doubles", () => {
    const pend = { market: M, title: "Rain?", batch_id: 95, close_slot: 120, order: order(3) };
    const r = myOrders({ ...base, batches: [batch(95, "open", [order(3)])], portfolio: { pending: [pend], unclaimed: [] }, placed: [] });
    expect(r.pending).toHaveLength(1);
  });

  it("fills an older gateway's flat unclaimed row in from the batch", () => {
    const flat = normalizePortfolio({ unclaimed: [{ market: M, batch_id: 94, index: 0, state: "filled" }] });
    const r = myOrders({ ...base, batches: [batch(94, "cleared", [order(0, { state: "filled", shares: 3_380_000 })])], portfolio: flat, placed: [] });
    expect(r.unclaimed).toHaveLength(1);
    expect(r.unclaimed[0]).toMatchObject({ batch_id: 94, price: 0.6, order: { shares: 3_380_000, side: "yes" } });
  });

  it("keeps a flat row it can't fill in, without its order", () => {
    const flat = normalizePortfolio({ unclaimed: [{ market: M, batch_id: 80, index: 1, state: "filled" }] });
    const r = myOrders({ ...base, batches: [], portfolio: flat, placed: [] });
    expect(r.unclaimed).toEqual([expect.objectContaining({ batch_id: 80, order: undefined, state: "filled" })]);
  });

  it("leaves out orders that were delivered meanwhile, and other markets", () => {
    const pf = normalizePortfolio({ unclaimed: [{ market: M, batch_id: 94, index: 0, state: "filled" }, { market: "Other", batch_id: 1, index: 0, state: "filled" }] });
    const r = myOrders({ ...base, batches: [batch(94, "cleared", [order(0, { state: "claimed" })])], portfolio: pf, placed: [placed({ market: "Other" })] });
    expect(r.unclaimed).toEqual([]);
    expect(r.pending).toEqual([]);
  });
});
