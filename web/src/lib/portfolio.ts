/**
 * A wallet's orders that haven't reached it yet: still in an open batch
 * ("pending"), or cleared and waiting for delivery ("unclaimed"). Pure
 * functions, so the rules are tested on their own.
 *
 * Gateways differ: an older one sends `unclaimed` as flat `{market, batch_id,
 * index, state}` rows and no `pending`. normalizePortfolio turns any answer
 * into the current shape without throwing, and the market page fills the gaps
 * from the batches it already has.
 */
import type { BatchView, OrderStateName, OrderView, PendingOrderEntry, PortfolioView, PositionView, UnclaimedOrder } from "./types";

type Loose = Record<string, unknown>;
const isObj = (v: unknown): v is Loose => typeof v === "object" && v !== null;
const num = (v: unknown): number | null => (typeof v === "number" && Number.isFinite(v) ? v : null);
const str = (v: unknown): string | null => (typeof v === "string" && v ? v : null);

function orderOf(v: unknown): OrderView | undefined {
  if (!isObj(v)) return undefined;
  if ((v.side !== "yes" && v.side !== "no") || (v.action !== "buy" && v.action !== "sell") || num(v.index) === null || num(v.shares) === null) return undefined;
  return v as unknown as OrderView;
}

const STATES: OrderStateName[] = ["pending", "filled", "excluded", "claimed"];

/** Any portfolio answer, old or new, in the current shape. Never throws on a well-formed envelope. */
export function normalizePortfolio(raw: { slot?: unknown; positions?: unknown; usdc?: unknown; unclaimed?: unknown; pending?: unknown }): PortfolioView {
  const unclaimed: UnclaimedOrder[] = [];
  for (const u of Array.isArray(raw.unclaimed) ? raw.unclaimed : []) {
    if (!isObj(u)) continue;
    const market = str(u.market);
    const batch_id = num(u.batch_id);
    if (!market || batch_id === null) continue;
    const order = orderOf(u.order);
    const state = STATES.includes(u.state as OrderStateName) ? (u.state as OrderStateName) : order?.state;
    unclaimed.push({ market, title: str(u.title) ?? market, batch_id, order, price: num(u.price), index: order?.index ?? num(u.index) ?? undefined, state });
  }
  const pending: PendingOrderEntry[] = [];
  for (const p of Array.isArray(raw.pending) ? raw.pending : []) {
    if (!isObj(p)) continue;
    const market = str(p.market);
    const batch_id = num(p.batch_id);
    const order = orderOf(p.order);
    if (!market || batch_id === null || !order) continue;
    pending.push({ market, title: str(p.title) ?? market, batch_id, close_slot: num(p.close_slot) ?? 0, order });
  }
  return {
    slot: num(raw.slot) ?? 0,
    positions: Array.isArray(raw.positions) ? (raw.positions as PositionView[]) : [],
    usdc: num(raw.usdc) ?? 0,
    unclaimed,
    pending,
  };
}

/** This owner's orders in a market's batches: pending ones in open batches, undelivered ones in cleared batches. */
export function ordersInBatches(owner: string, market: string, title: string, batches: BatchView[]): { pending: PendingOrderEntry[]; unclaimed: UnclaimedOrder[] } {
  const pending: PendingOrderEntry[] = [];
  const unclaimed: UnclaimedOrder[] = [];
  for (const b of batches) {
    if (b.market !== market) continue;
    for (const o of b.orders) {
      if (o.owner !== owner) continue;
      if (b.status === "open" && o.state === "pending") pending.push({ market, title, batch_id: b.id, close_slot: b.close_slot, order: o });
      else if (b.status === "cleared" && (o.state === "filled" || o.state === "excluded"))
        unclaimed.push({ market, title, batch_id: b.id, order: o, price: o.side === "yes" ? b.price_yes : b.price_no, index: o.index, state: o.state });
    }
  }
  return { pending, unclaimed };
}

/** An order the page just placed, shown until a source reports it. */
export interface PlacedOrder {
  market: string;
  owner: string;
  batch_id: number;
  side: "yes" | "no";
  action: "buy" | "sell";
  shares: number;
  limit: number;
  /** When it was placed (ms). */
  at: number;
}

/** How long a placed order is shown on its own before the page gives up waiting for a source to report it. */
export const OPTIMISTIC_MS = 120_000;

const key = (batch: number, index: number) => `${batch}:${index}`;

function same(p: PlacedOrder, batch: number, o: OrderView): boolean {
  return p.batch_id === batch && p.owner === o.owner && p.side === o.side && p.action === o.action && p.shares === o.shares;
}

/**
 * What the market page shows for this owner and market: pending orders and
 * cleared-but-undelivered ones, from the portfolio and the market's batches
 * (deduplicated by batch and index), unclaimed rows missing their order filled
 * in from the batch, and orders just placed that no source has reported yet.
 * Each placed order is matched to at most one reported order.
 */
export function myOrders(args: {
  owner: string;
  market: string;
  title: string;
  batches: BatchView[];
  portfolio: Pick<PortfolioView, "pending" | "unclaimed"> | null;
  placed: PlacedOrder[];
  now: number;
}): { pending: Array<PendingOrderEntry & { optimistic?: boolean }>; unclaimed: UnclaimedOrder[]; stillPlaced: PlacedOrder[] } {
  const { owner, market, title, batches, portfolio, placed, now } = args;
  const fromBatches = ordersInBatches(owner, market, title, batches);
  const seen = new Set<string>();
  // Pending: the batches are the freshest view of an open batch; then the portfolio's.
  const pending: Array<PendingOrderEntry & { optimistic?: boolean }> = [];
  const cleared = new Set(fromBatches.unclaimed.map((u) => key(u.batch_id, u.order!.index)));
  for (const p of [...fromBatches.pending, ...(portfolio?.pending ?? []).filter((p) => p.market === market && p.order)]) {
    const k = key(p.batch_id, p.order.index);
    if (seen.has(k) || cleared.has(k)) continue;
    seen.add(k);
    pending.push(p);
  }
  // Unclaimed: the portfolio's (it knows what was delivered), filled in from the batches.
  const unclaimed: UnclaimedOrder[] = [];
  const done = new Set<string>();
  const batchOrder = (batch: number, index: number) => batches.find((b) => b.id === batch && b.market === market)?.orders.find((o) => o.index === index);
  for (const u of (portfolio?.unclaimed ?? []).filter((u) => u.market === market)) {
    const index = u.order?.index ?? u.index;
    if (index === undefined) continue;
    const k = key(u.batch_id, index);
    if (done.has(k)) continue;
    done.add(k);
    const order = u.order ?? batchOrder(u.batch_id, index);
    if (order?.state === "claimed") continue;
    const b = batches.find((x) => x.id === u.batch_id && x.market === market);
    const price = u.price ?? (order && b ? (order.side === "yes" ? b.price_yes : b.price_no) : null);
    unclaimed.push({ ...u, order, price, index, state: order?.state ?? u.state });
  }
  // Without a portfolio yet, what the batches show.
  if (!portfolio) for (const u of fromBatches.unclaimed) if (!done.has(key(u.batch_id, u.order!.index))) unclaimed.push(u);

  // Orders just placed: dropped once matched by a reported order (pending, cleared or delivered) or too old.
  const reported: Array<[number, OrderView]> = [
    ...pending.map((p) => [p.batch_id, p.order] as [number, OrderView]),
    ...batches.filter((b) => b.market === market).flatMap((b) => b.orders.map((o) => [b.id, o] as [number, OrderView])),
    ...unclaimed.filter((u) => u.order).map((u) => [u.batch_id, u.order!] as [number, OrderView]),
  ];
  const used = new Set<string>();
  const stillPlaced: PlacedOrder[] = [];
  for (const p of placed) {
    if (p.market !== market || p.owner !== owner || now - p.at > OPTIMISTIC_MS) continue;
    const hit = reported.find(([b, o]) => !used.has(key(b, o.index)) && same(p, b, o));
    if (hit) {
      used.add(key(hit[0], hit[1].index));
      continue;
    }
    stillPlaced.push(p);
    const open = batches.find((b) => b.id === p.batch_id && b.market === market);
    pending.push({
      market,
      title,
      batch_id: p.batch_id,
      close_slot: open?.close_slot ?? 0,
      order: { index: -1, owner, side: p.side, action: p.action, shares: p.shares, limit: p.limit, state: "pending", amount: 0, fee: 0 },
      optimistic: true,
    });
  }
  return { pending, unclaimed, stillPlaced };
}
