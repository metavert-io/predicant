/** Where a new order goes and what it clears against. Shared by the order ticket and the agent tool. */
import type { PendingOrder } from "./clearing";
import { SIDE } from "./constants";
import { LmsrState, stateFromPrice } from "./lmsr";
import type { BatchView, MarketView } from "./types";

export function lmsrState(m: MarketView): LmsrState {
  if (m.q_yes !== undefined && m.q_no !== undefined) return { qYes: Number(m.q_yes), qNo: Number(m.q_no), b: m.b };
  return stateFromPrice(m.b, m.price_yes);
}

/** Pending orders of the batch that is still collecting (what a new order would clear with). */
export function pendingOrders(m: MarketView, batches: BatchView[], slot: number): { batchId: number; joining: boolean; orders: PendingOrder[] } {
  const open = m.open_batch && slot < m.open_batch.close_slot ? batches.find((b) => b.id === m.open_batch!.id && b.status === "open") : undefined;
  if (open) {
    return {
      batchId: open.id,
      joining: true,
      orders: open.orders.filter((o) => o.state === "pending").map((o) => ({ side: o.side === "yes" ? SIDE.yes : SIDE.no, isBuy: o.action === "buy", shares: BigInt(o.shares), limit: BigInt(o.limit) })),
    };
  }
  return { batchId: m.next_batch_id, joining: false, orders: [] };
}
