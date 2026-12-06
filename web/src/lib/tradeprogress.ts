/**
 * Where an order this page placed has got to, from the data the page already
 * has (the market's batches and the wallet's holdings), so the trade panel can
 * say what is happening between "sent" and "the shares are in your wallet":
 *
 *   sent        the transaction confirmed; no source shows the order yet
 *   collecting  in an open batch, waiting for it to close (a countdown)
 *   clearing    the batch closed; a keeper clears it in the next few slots
 *   delivering  cleared (filled or left out); a keeper sends the shares or the refund
 *   landing     delivered; waiting for the wallet's balances to show it
 *   done        the wallet shows it (or long enough has passed since delivery)
 *
 * Pure functions: the component keeps when each stage was first seen.
 */
import type { BatchView, MarketView, OrderView, TradeView } from "./types";

/**
 * The program's LIVE_POST_SECS: in a before-deadline web market a batch that
 * fills clears only this long after its last order, so evidence of the result
 * fetched before then still refunds it.
 */
export const EVIDENCE_WAIT_SECS = 30;

/** Whether `m`'s batches fill about EVIDENCE_WAIT_SECS after their last order. */
export function waitsForEvidence(m: MarketView): boolean {
  return m.rule_kind === "web_proof" && (m.rule as { mode?: string }).mode === "before_deadline";
}

export interface TrackedOrder {
  id: string;
  market: string;
  owner: string;
  batchId: number;
  side: "yes" | "no";
  action: "buy" | "sell";
  shares: number;
  limit: number;
  /** When it was placed (ms). */
  placedAt: number;
  /** The wallet's shares in this market when it was placed (null when unknown). */
  baseline: { yes: number; no: number } | null;
}

export type Stage = "sent" | "collecting" | "clearing" | "delivering" | "landing" | "done";

/**
 * When each stage was first seen (ms), per tracked order, and the last batch
 * and order the page saw for it: a batch's account is closed once every order
 * in it is delivered, so it can vanish before the page has seen it cleared.
 */
export type Seen = Partial<Record<Stage, number>> & { last?: { batch: BatchView; order: OrderView } };

export interface Progress {
  t: TrackedOrder;
  stage: Stage;
  batch: BatchView | null;
  order: OrderView | null;
  /** Once the batch cleared: filled, or left out (everything comes back). */
  result: "filled" | "refund" | null;
  /** Per share, once filled: what a buy paid (fee excluded) or a sell got. */
  price: number | null;
  /** The slot the batch closes at, while it is collecting. */
  closeSlot: number | null;
  /** Taking longer than it normally does. */
  slow: boolean;
}

/** Past this, a stage that normally takes seconds is called slow. */
export const SLOW_MS = 20_000;
/** "sent" waits longer: a source can take a while to show a new order. */
export const SLOW_SENT_MS = 45_000;
/** After delivery, how long to wait for the wallet's balances before calling it done anyway. */
export const LAND_MS = 8_000;
/** How long a finished order stays on screen. */
export const DONE_MS = 10_000;

const k = (batch: number, index: number) => `${batch}:${index}`;

function matches(t: TrackedOrder, o: OrderView): boolean {
  return o.owner === t.owner && o.side === t.side && o.action === t.action && o.shares === t.shares;
}

/** The wallet shows the delivery: a filled buy's shares, or a left-out sell's shares back. */
export function landed(t: TrackedOrder, o: OrderView | null, holdings: { yes: number; no: number } | null): boolean {
  if (!o || !holdings || !t.baseline) return false;
  const now = holdings[t.side];
  const before = t.baseline[t.side];
  const filled = o.amount > 0 || o.state === "filled";
  if (t.action === "buy" && filled) return now >= before + o.shares - 1;
  if (t.action === "sell" && !filled) return now >= before - 1;
  return false;
}

/**
 * Each tracked order's stage. `seen` is updated in place with the first time each
 * stage was seen; stages only move forward, so a stale reload can't step one back.
 * `trades` (the gateway's records, when it has them) tell how an order ended
 * when its batch was closed before the page saw it cleared.
 */
export function progressOf(args: {
  tracked: TrackedOrder[];
  batches: BatchView[];
  holdings: { yes: number; no: number } | null;
  slot: number;
  now: number;
  seen: Record<string, Seen>;
  trades?: TradeView[] | null;
  /** Extra time clearing normally takes in this market (see `waitsForEvidence`). */
  clearWaitMs?: number;
}): Progress[] {
  const { tracked, batches, holdings, slot, now, seen, trades, clearWaitMs = 0 } = args;
  const used = new Set<string>();
  const order: Stage[] = ["sent", "collecting", "clearing", "delivering", "landing", "done"];
  return tracked.map((t) => {
    const s = (seen[t.id] ??= {});
    let b = batches.find((x) => x.id === t.batchId && x.market === t.market) ?? null;
    // The newest matching order in the batch not already taken by another tracked order.
    let o = b ? ([...b.orders].reverse().find((x) => matches(t, x) && !used.has(k(b!.id, x.index))) ?? null) : null;
    // Seen before, gone now: the batch was closed, which needs every order in it delivered.
    let gone = false;
    if (b && o) s.last = { batch: b, order: o };
    else if (!b && s.last) {
      // Only once it is known to have cleared: a batch can also be missing
      // from one reload while the sources catch up with each other.
      const last = s.last.order.state === "pending" ? settledFrom(t, s.last.order, trades) : s.last.order;
      if (last) {
        b = s.last.batch;
        o = last;
        gone = true;
      }
    }
    if (b && o) used.add(k(b.id, o.index));

    let stage: Stage = "sent";
    if (gone) stage = "landing";
    else if (b && o) {
      // A close slot of 0 means it isn't known yet: still collecting as far as anyone can tell.
      if (b.status === "open") stage = b.close_slot === 0 || slot < b.close_slot ? "collecting" : "clearing";
      else if (o.state === "pending") stage = "clearing";
      else if (o.state === "filled" || o.state === "excluded") stage = "delivering";
      else stage = "landing";
    }
    // Never step back (a reload from a lagging source).
    const furthest = order.reduce((a, st, i) => (s[st] !== undefined ? i : a), 0);
    if (order.indexOf(stage) < furthest) stage = order[furthest];
    if (stage === "landing" && (landed(t, o, holdings) || (s.landing !== undefined && now - s.landing >= LAND_MS))) stage = "done";
    for (const st of order.slice(0, order.indexOf(stage) + 1)) s[st] ??= now;

    const filled = o ? o.state === "filled" || (o.state === "claimed" && o.amount > 0) : false;
    const cleared = (gone || b?.status === "cleared") && !!o && o.state !== "pending";
    const result = cleared ? (filled ? "filled" : "refund") : null;
    const price = result === "filled" && o && o.shares > 0 ? o.amount / o.shares : null;
    const since = s[stage] ?? now;
    const slow =
      stage === "sent" ? now - t.placedAt > SLOW_SENT_MS : stage === "clearing" ? now - since > SLOW_MS + clearWaitMs : stage === "delivering" ? now - since > SLOW_MS : false;
    return { t, stage, batch: b, order: o, result, price, closeSlot: b && b.status === "open" ? b.close_slot : null, slow };
  });
}

/** How a closed batch's order ended, from the gateway's trade records (null when they don't say). */
function settledFrom(t: TrackedOrder, o: OrderView, trades: TradeView[] | null | undefined): OrderView | null {
  const tr = trades?.find(
    (x) => x.market === t.market && x.batch_id === t.batchId && x.index === o.index && x.trader === t.owner && x.status !== "placed",
  );
  if (!tr || (tr.status === "filled" && tr.amount === null)) return null;
  return tr.status === "filled" ? { ...o, state: "claimed", amount: tr.amount ?? 0, fee: tr.fee ?? 0 } : { ...o, state: "claimed", amount: 0, fee: 0 };
}

/**
 * The market's batches plus what the wallet's portfolio reports about batches the
 * page doesn't have yet (a gateway can show a new order there first).
 */
export function withReported(
  market: string,
  batches: BatchView[],
  portfolio: { pending?: Array<{ market: string; batch_id: number; close_slot: number; order: OrderView }>; unclaimed?: Array<{ market: string; batch_id: number; order?: OrderView; price: number | null }> } | null,
): BatchView[] {
  const out = [...batches];
  const known = new Set(batches.filter((b) => b.market === market).map((b) => b.id));
  const add = (id: number, status: BatchView["status"], close: number, o: OrderView, price: number | null) => {
    let b = out.find((x) => !known.has(x.id) && x.id === id && x.market === market);
    if (!b) {
      b = { address: "", market, id, status, open_slot: 0, close_slot: close, cleared_slot: 0, price_yes: o.side === "yes" ? price : null, price_no: o.side === "no" ? price : null, orders: [] };
      out.push(b);
    }
    b.orders.push(o);
  };
  for (const p of portfolio?.pending ?? []) if (p.market === market && !known.has(p.batch_id)) add(p.batch_id, "open", p.close_slot, p.order, null);
  for (const u of portfolio?.unclaimed ?? []) if (u.market === market && u.order && !known.has(u.batch_id)) add(u.batch_id, "cleared", 0, u.order, u.price);
  return out;
}

/** Shares on their way to the wallet (filled or still possible buys) and shares tied up in sells, for the position card. */
export function onTheWay(ps: Progress[]): { buying: { yes: number; no: number }; selling: { yes: number; no: number } } {
  const buying = { yes: 0, no: 0 };
  const selling = { yes: 0, no: 0 };
  for (const p of ps) {
    if (p.stage === "done" || p.stage === "landing" || p.result === "refund") continue;
    if (p.t.action === "buy") buying[p.t.side] += p.t.shares;
    else selling[p.t.side] += p.t.shares;
  }
  return { buying, selling };
}

/** True while any tracked order hasn't reached the wallet yet. */
export function anyInFlight(ps: Progress[]): boolean {
  return ps.some((p) => p.stage !== "done");
}
