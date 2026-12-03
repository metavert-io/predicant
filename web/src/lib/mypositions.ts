/**
 * The connected wallet's position in each market, for the market cards and the
 * market page. It comes from the gateway's wallet history (GET /v1/history),
 * which reads the gateway's own records and costs no RPC call, so the market list
 * can refresh it often. Shares and money are base units (1 share = 1 CASH at
 * settlement, both 6 decimals).
 */
import type { HistoryMarket, HistoryResult, WalletHistoryView } from "./types";

export interface MyPosition {
  market: string;
  yes: number;
  no: number;
  /** Average price paid per share, fees included (null when none were bought). */
  avg: { yes: number | null; no: number | null };
  /** Spent and received so far in this market. */
  cost: number;
  received: number;
  result: HistoryResult;
  status: string;
  outcome: HistoryMarket["outcome"];
  /** What the gateway counted the position worth at its last price (settled: what it pays). */
  value: number;
  pnl: number;
}

export function holds(p: Pick<MyPosition, "yes" | "no"> | null | undefined): boolean {
  return !!p && (p.yes > 0 || p.no > 0);
}

/** Every market this wallet traded, by address. */
export function positionsByMarket(h: WalletHistoryView | null | undefined): Map<string, MyPosition> {
  const out = new Map<string, MyPosition>();
  for (const r of h?.markets ?? []) {
    out.set(r.market, {
      market: r.market,
      yes: r.held.yes,
      no: r.held.no,
      avg: r.avg_price,
      cost: r.cost,
      received: r.received,
      result: r.result,
      status: r.status,
      outcome: r.outcome,
      value: r.value,
      pnl: r.pnl,
    });
  }
  return out;
}

/** Worth at a YES price p: each YES share is worth p, each NO share 1 − p. */
export function worthAt(p: Pick<MyPosition, "yes" | "no">, priceYes: number): number {
  return Math.round(p.yes * priceYes + p.no * (1 - priceYes));
}

/** Gain so far if the position were worth `value` now: value plus what came back, less what was spent. */
export function gainAt(p: Pick<MyPosition, "cost" | "received">, value: number): { pnl: number; pct: number | null } {
  const pnl = value + p.received - p.cost;
  return { pnl, pct: p.cost > 0 ? pnl / p.cost : null };
}

/** What the shares held pay if YES or NO wins (1 CASH a share), and the gain on each. */
export function ifWins(p: Pick<MyPosition, "yes" | "no" | "cost" | "received">): { yes: { pays: number; pnl: number }; no: { pays: number; pnl: number } } {
  return {
    yes: { pays: p.yes, pnl: p.yes + p.received - p.cost },
    no: { pays: p.no, pnl: p.no + p.received - p.cost },
  };
}

/** Whether a market belongs under "Your markets": anything held, or anything traded once it has a result. */
export function isMine(p: MyPosition | undefined): boolean {
  return !!p && (holds(p) || p.result !== "open");
}
