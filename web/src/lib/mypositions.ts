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
  title: string;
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
  /** Read from the on-chain positions (no gateway): no cost, average or gain figures. */
  estimated?: boolean;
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
      title: r.title,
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

/**
 * What the Portfolio badge counts: settled markets where this wallet still holds
 * shares. Those that pay something stay until redeemed; those that pay nothing
 * (lost) count only until seen (a visit to the Portfolio page). One per market.
 */
export interface PortfolioUpdates {
  redeem: MyPosition[];
  /** What redeeming all of them pays, base units. */
  redeemTotal: number;
  /** Results not seen yet that pay nothing. */
  results: MyPosition[];
  count: number;
}

export function portfolioUpdates(byMarket: ReadonlyMap<string, MyPosition> | null | undefined, seen: ReadonlySet<string>): PortfolioUpdates {
  const redeem: MyPosition[] = [];
  const results: MyPosition[] = [];
  for (const p of byMarket?.values() ?? []) {
    if (p.status !== "settled" || !holds(p)) continue;
    if (p.value > 0) redeem.push(p);
    else if (!seen.has(p.market)) results.push(p);
  }
  return { redeem, redeemTotal: redeem.reduce((a, p) => a + p.value, 0), results, count: redeem.length + results.length };
}

/** Settled results that pay nothing: the ones a visit marks seen. */
export function lostResults(byMarket: ReadonlyMap<string, MyPosition> | null | undefined): string[] {
  return [...(byMarket?.values() ?? [])].filter((p) => p.status === "settled" && holds(p) && p.value <= 0).map((p) => p.market);
}

/** Markets that went from open to settled between two reads, where the wallet held shares. */
export function newlySettled(before: ReadonlyMap<string, MyPosition>, after: ReadonlyMap<string, MyPosition>): MyPosition[] {
  const out: MyPosition[] = [];
  for (const p of after.values()) {
    const was = before.get(p.market);
    if (p.status === "settled" && was && was.status !== "settled" && (holds(p) || holds(was))) out.push(p);
  }
  return out;
}

const SEEN_KEY = (owner: string) => `predicant.seenResults.${owner}`;

/** The settled results this wallet has seen, on this device (null before the first time). */
export function loadSeen(owner: string): Set<string> | null {
  try {
    const raw = localStorage.getItem(SEEN_KEY(owner));
    return raw === null ? null : new Set(JSON.parse(raw) as string[]);
  } catch {
    return null;
  }
}

export function saveSeen(owner: string, seen: ReadonlySet<string>): void {
  try {
    localStorage.setItem(SEEN_KEY(owner), JSON.stringify([...seen]));
  } catch {
    /* storage blocked: the badge then counts until the page is reloaded */
  }
}
