/**
 * The Portfolio's positions in the order people act on them:
 *
 * - Open, "to redeem": settled markets where the wallet holds something that pays
 *   (the winning side, or YES/NO under INVALID's payouts), oldest settlement first;
 * - Open, the rest: markets not settled yet, those whose trading is over and are
 *   waiting for their result first, then the ones still trading, each soonest
 *   expected result first;
 * - Past: settled markets the wallet was in and is finished with (redeemed, lost,
 *   or sold before the result), newest settlement first.
 *
 * Ties go by title. Pure, so the rules are tested on their own.
 */
import { marketTradingEnd } from "./constants";
import type { HistoryMarket, MarketView, Outcome, PnlView, PositionView } from "./types";

/**
 * When a market's result is read: its close (price markets take their readings
 * at close, +30 s and +60 s; token markets read the chain at close; questions
 * and deadline web markets settle from close), or for final-record web markets
 * the time evidence starts to count (observe_after, which can fall after close).
 * A creator's early end of trading doesn't move it: readings stay at close.
 */
export function expectedSettleTs(m: Pick<MarketView, "rule_kind" | "rule" | "close_ts">): number {
  if (m.rule_kind === "web_proof") {
    const r = m.rule as { mode?: string; observe_after?: number };
    if (r?.mode === "final_result" && r.observe_after && r.observe_after > 0) return r.observe_after;
  }
  return m.close_ts;
}

/** Waiting for its result: a reading or evidence is in (any status past trading), or trading is over. */
export function awaitingResult(m: Pick<MarketView, "status" | "close_ts" | "trading_end" | "trading_end_ts" | "batch_slots" | "rule">, now: number): boolean {
  return m.status !== "trading" || marketTradingEnd(m) <= now;
}

export type OpenGroup = "redeem" | "awaiting" | "trading";

export interface OpenRow {
  position: PositionView;
  market: MarketView | undefined;
  group: OpenGroup;
  title: string;
  /** Redeem: when it settled (the close when unknown). Others: when the result is expected (null without the market). */
  at: number | null;
}

export type PastKind = "redeemed" | "lost" | "sold";

export interface PastRow {
  market: string;
  title: string;
  outcome: Exclude<Outcome, "none"> | null;
  kind: PastKind;
  /** Spent and got back in this market, base units; null when unknown (no gateway). */
  cost: number | null;
  received: number | null;
  pnl: number | null;
  /** When the market settled; null when unknown (no gateway). */
  settled_ts: number | null;
  /** The market's close, for when the settlement time is unknown. */
  close_ts: number | null;
  /** Losing shares still in the wallet (worth nothing). */
  held: { yes: number; no: number };
}

export interface PositionGroups {
  redeem: OpenRow[];
  open: OpenRow[];
  past: PastRow[];
}

const byTitle = (a: { title: string }, b: { title: string }) => a.title.localeCompare(b.title);
/** Ascending by a time, unknown times last, ties by title. */
const ascAt = (a: { at: number | null; title: string }, b: { at: number | null; title: string }) =>
  a.at === b.at ? byTitle(a, b) : a.at === null ? 1 : b.at === null ? -1 : a.at - b.at || byTitle(a, b);

/** What a finished market came to for this wallet. */
export function pastKind(h: Pick<HistoryMarket, "held" | "fills"> | undefined, p: Pick<PositionView, "yes" | "no"> | undefined): PastKind {
  // A redemption that paid: the payout was collected (any shares left pay nothing).
  if (h?.fills.some((f) => f.kind === "redeem" && (f.amount ?? 0) > 0)) return "redeemed";
  // Shares still held that pay nothing: the side lost.
  if ((p && (p.yes > 0 || p.no > 0)) || (h && (h.held.yes > 0 || h.held.no > 0))) return "lost";
  if (!h) return "lost";
  // Out before the result, by selling or turning complete sets back in.
  if (h.fills.some((f) => f.kind === "sell" || f.kind === "sets_out")) return "sold";
  return "lost";
}

const outcomeOf = (o: string | null | undefined): PastRow["outcome"] => (o === "yes" || o === "no" || o === "invalid" ? o : null);

/**
 * Sort the wallet's positions into the three groups. `history` is the gateway's
 * wallet history (null without one: then Past has only the losing shares still
 * in the wallet, without dates or money); `pnl` fills in money for those.
 */
export function groupPositions(args: {
  positions: readonly PositionView[];
  markets: ReadonlyMap<string, MarketView>;
  history: readonly HistoryMarket[] | null | undefined;
  pnl?: PnlView["markets"] | null;
  now: number;
  /** The title shown for a market (the page uses the market's headline). */
  titleOf?: (market: string, fallback: string) => string;
}): PositionGroups {
  const { positions, markets, history, pnl, now } = args;
  const titleOf = args.titleOf ?? ((_: string, t: string) => t);
  const hist = new Map((history ?? []).map((h) => [h.market, h]));
  const pnlBy = new Map((pnl ?? []).map((r) => [r.market, r]));

  const redeem: OpenRow[] = [];
  const open: OpenRow[] = [];
  const past: PastRow[] = [];
  const listed = new Set<string>();
  const pastRow = (market: string, title: string, h: HistoryMarket | undefined, p: PositionView | undefined): PastRow => {
    const m = markets.get(market);
    const r = pnlBy.get(market);
    return {
      market,
      title: titleOf(market, title),
      outcome: outcomeOf(h?.outcome ?? p?.outcome ?? m?.outcome),
      kind: pastKind(h, p),
      cost: h?.cost ?? r?.cost ?? null,
      received: h?.received ?? r?.received ?? null,
      pnl: h?.pnl ?? r?.pnl ?? null,
      settled_ts: h?.settled_ts ?? null,
      close_ts: h?.close_ts ?? m?.close_ts ?? null,
      held: { yes: p?.yes ?? h?.held.yes ?? 0, no: p?.no ?? h?.held.no ?? 0 },
    };
  };

  for (const p of positions) {
    if (p.yes <= 0 && p.no <= 0) continue;
    const m = markets.get(p.market);
    const title = titleOf(p.market, p.title);
    if (p.status === "settled") {
      const h = hist.get(p.market);
      if (p.redeemable > 0) {
        redeem.push({ position: p, market: m, group: "redeem", title, at: h?.settled_ts ?? m?.close_ts ?? h?.close_ts ?? null });
        listed.add(p.market);
      } else {
        past.push(pastRow(p.market, p.title, h, p));
        listed.add(p.market);
      }
      continue;
    }
    listed.add(p.market);
    open.push({ position: p, market: m, group: m && awaitingResult(m, now) ? "awaiting" : "trading", title, at: m ? expectedSettleTs(m) : null });
  }
  // Finished markets the wallet no longer holds anything in: from the gateway's records.
  for (const h of history ?? []) {
    if (h.status !== "settled" || listed.has(h.market)) continue;
    past.push(pastRow(h.market, h.title, h, undefined));
  }

  redeem.sort(ascAt);
  open.sort((a, b) => (a.group === b.group ? ascAt(a, b) : a.group === "awaiting" ? -1 : 1));
  past.sort((a, b) => {
    const at = (r: PastRow) => r.settled_ts ?? r.close_ts;
    const x = at(a);
    const y = at(b);
    if (x === y) return byTitle(a, b);
    if (x === null) return 1;
    if (y === null) return -1;
    return y - x || byTitle(a, b);
  });
  return { redeem, open, past };
}
