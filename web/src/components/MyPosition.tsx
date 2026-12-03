/**
 * The connected wallet's position where markets are shown: a strip on each market
 * card, a note on each settled row, and a banner at the top of the market page.
 */
import { CircleNotch, Wallet } from "@phosphor-icons/react";
import { createContext, ReactNode, useCallback, useContext, useEffect, useMemo, useRef, useState } from "react";
import { useData, useLoad } from "../lib/data";
import { useDialog } from "./Dialog";
import { cents, shares, signedPct, signedUsd, usd } from "../lib/format";
import { CASH } from "../lib/cash";
import { gainAt, holds, ifWins, loadSeen, lostResults, MyPosition, newlySettled, portfolioUpdates, positionsByMarket, saveSeen, worthAt, type PortfolioUpdates } from "../lib/mypositions";
import type { MarketView, PortfolioView } from "../lib/types";
import { useActor } from "../lib/wallet";
import { pnlColor, useWalletHistory } from "./PortfolioHistory";

interface MyPositionsState {
  /** From the wallet's history (cost, average price): undefined while loading, null with no wallet or gateway. */
  byMarket: Map<string, MyPosition> | null | undefined;
  /** What the Portfolio badge counts (from the history, or the on-chain positions without a gateway). */
  updates: PortfolioUpdates | null;
  /** Read again now (after a trade, a redemption). */
  refresh(): void;
  /** Mark the settled results that pay nothing as seen; returns the ones that were new. */
  markResultsSeen(): string[];
}

const MyPositionsContext = createContext<MyPositionsState>({ byMarket: null, updates: null, refresh: () => {}, markResultsSeen: () => [] });

/** The positions as the Portfolio badge needs them, from the on-chain positions (no gateway: no cost figures). */
function fromPortfolio(view: PortfolioView): Map<string, MyPosition> {
  return new Map(
    view.positions.map((p) => [
      p.market,
      {
        market: p.market,
        title: p.title,
        yes: p.yes,
        no: p.no,
        avg: { yes: null, no: null },
        cost: 0,
        received: 0,
        result: p.status !== "settled" ? "open" : p.redeemable > 0 ? "won" : "lost",
        status: p.status,
        outcome: p.status === "settled" && p.outcome !== "none" ? p.outcome : null,
        value: p.status === "settled" ? p.redeemable : 0,
        pnl: 0,
        estimated: true,
      } satisfies MyPosition,
    ]),
  );
}

/**
 * The connected wallet's positions, read once for the whole app: the market
 * cards, the market page, the Portfolio badge and the settlement notices. With a
 * gateway it reads /v1/history (its own records, no RPC) every 20 s, and again a
 * moment after the stream reports a settlement in a market the wallet holds;
 * without one, the on-chain positions once a minute.
 */
export function MyPositionsProvider({ children }: { children: ReactNode }) {
  const actor = useActor();
  const owner = actor.address ?? null;
  const { walletHistory, onStream } = useData();
  const { toast } = useDialog();
  const [bump, setBump] = useState(0);
  const history = useWalletHistory(owner, bump, 20_000);
  const fallback = useLoad(owner && !walletHistory ? (s) => s.portfolio(owner) : null, [owner, !walletHistory], { refreshMs: 60_000 });

  const byMarket = useMemo(() => (owner ? (history.data === undefined ? undefined : history.data === null ? null : positionsByMarket(history.data)) : null), [owner, history.data]);
  const positions = useMemo(() => byMarket ?? (fallback.data ? fromPortfolio(fallback.data) : null), [byMarket, fallback.data]);

  // Results seen on this device. The first time a wallet is seen, what has already settled counts as seen.
  const [seen, setSeen] = useState<{ owner: string; set: Set<string> } | null>(null);
  useEffect(() => {
    if (!owner || !positions) return;
    if (seen?.owner === owner) return;
    const stored = loadSeen(owner);
    const set = stored ?? new Set(lostResults(positions));
    if (!stored) saveSeen(owner, set);
    setSeen({ owner, set });
  }, [owner, positions, seen]);
  const seenSet = seen?.owner === owner ? seen.set : null;
  const updates = useMemo(() => (positions && seenSet ? portfolioUpdates(positions, seenSet) : null), [positions, seenSet]);

  // A settlement in a market this wallet holds: read again once the gateway has recorded it.
  const held = useRef(new Set<string>());
  held.current = new Set([...(positions?.values() ?? [])].filter((p) => holds(p) && p.status !== "settled").map((p) => p.market));
  useEffect(
    () =>
      onStream((m) => {
        if (m.type !== "settled" || !held.current.has(m.market)) return;
        setTimeout(() => setBump((b) => b + 1), 1_500);
      }),
    [onStream],
  );

  // A notice when a market the wallet holds settles while the app is open.
  const before = useRef<{ owner: string; map: Map<string, MyPosition> } | null>(null);
  useEffect(() => {
    if (!owner || !positions) return;
    const prev = before.current;
    before.current = { owner, map: positions };
    if (!prev || prev.owner !== owner) return;
    for (const p of newlySettled(prev.map, positions)) toast(settledNotice(p));
  }, [owner, positions, toast]);

  const refresh = useCallback(() => {
    setBump((b) => b + 1);
    fallback.reload();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [fallback.reload]);
  const markResultsSeen = useCallback(() => {
    if (!owner || !positions || !seenSet) return [];
    const fresh = lostResults(positions).filter((k) => !seenSet.has(k));
    if (fresh.length) {
      const next = new Set([...seenSet, ...fresh]);
      saveSeen(owner, next);
      setSeen({ owner, set: next });
    }
    return fresh;
  }, [owner, positions, seenSet]);

  const value = useMemo(() => ({ byMarket, updates, refresh, markResultsSeen }), [byMarket, updates, refresh, markResultsSeen]);
  return <MyPositionsContext.Provider value={value}>{children}</MyPositionsContext.Provider>;
}

/** The connected wallet's positions by market (cost figures included): undefined while loading, null with no wallet or gateway. */
export function useMyPositions(): Map<string, MyPosition> | null | undefined {
  return useContext(MyPositionsContext).byMarket;
}

export function usePortfolioUpdates(): Pick<MyPositionsState, "updates" | "refresh" | "markResultsSeen"> {
  const { updates, refresh, markResultsSeen } = useContext(MyPositionsContext);
  return { updates, refresh, markResultsSeen };
}

/** The settlement notice: what the market settled as, and what it means for this wallet. */
function settledNotice(p: MyPosition): { title: string; body: ReactNode; tone: "ok" | "info"; ms: number } {
  const outcome = p.outcome === "invalid" ? "INVALID" : (p.outcome ?? "").toUpperCase();
  const pays = holds(p) ? p.value : 0;
  const line = pays > 0 ? `${p.outcome === "invalid" ? "Your shares pay back" : "You won"} ${usd(pays)} ${CASH}.` : p.estimated ? "Your shares there pay nothing." : `Your shares there pay nothing (${signedUsd(p.pnl)} in all).`;
  return {
    title: `Settled ${outcome}: ${p.title}`,
    tone: pays > 0 ? "ok" : "info",
    ms: 15_000,
    body: (
      <span>
        {line}{" "}
        {/* Toasts render outside the router: a plain hash link. */}
        <a className="link" href="#/portfolio">
          {pays > 0 ? "Redeem in your portfolio" : "See your portfolio"}
        </a>
      </span>
    ),
  };
}

/** "120 YES", "120 YES · 30 NO". */
function SharesText({ p }: { p: Pick<MyPosition, "yes" | "no"> }) {
  const parts = [];
  if (p.yes > 0)
    parts.push(
      <span key="y" style={{ color: "var(--yes)" }}>
        {shares(p.yes)} YES
      </span>,
    );
  if (p.no > 0)
    parts.push(
      <span key="n" style={{ color: "var(--no)" }}>
        {shares(p.no)} NO
      </span>,
    );
  return (
    <>
      {parts.map((x, i) => (
        <span key={i}>
          {i > 0 && <span className="text-muted"> · </span>}
          {x}
        </span>
      ))}
    </>
  );
}

/** "avg 42¢" for the side(s) held. */
function avgText(p: MyPosition): string | null {
  const a = [p.yes > 0 && p.avg.yes !== null ? `${p.yes > 0 && p.no > 0 ? "YES " : ""}${cents(p.avg.yes)}` : null, p.no > 0 && p.avg.no !== null ? `${p.yes > 0 && p.no > 0 ? "NO " : ""}${cents(p.avg.no)}` : null].filter(Boolean);
  return a.length ? `avg ${a.join(", ")}` : null;
}

/** The strip on a market card: what this wallet holds there and how it's doing. */
export function CardPosition({ m, p }: { m: MarketView; p: MyPosition }) {
  const settled = m.status === "settled";
  const held = holds(p);
  if (!held && !settled) return null;
  if (settled) {
    // A settled market: what it paid, or what's still to redeem.
    const toRedeem = held ? p.value : 0;
    return (
      <div className="mine-strip" data-testid="card-position">
        <span className="label flex items-center gap-1.5">
          <Wallet size={13} aria-hidden /> You
        </span>
        <span className="num text-[14px]" style={{ color: toRedeem > 0 ? "var(--p-accent)" : pnlColor(p.pnl) }}>
          {toRedeem > 0 ? `${usd(toRedeem)} ${CASH} to redeem` : `${p.result === "won" ? "Won" : p.result === "lost" ? "Lost" : "Even"} ${signedUsd(p.pnl)}`}
        </span>
      </div>
    );
  }
  const value = worthAt(p, m.price_yes);
  const g = gainAt(p, value);
  const avg = avgText(p);
  return (
    <div className="mine-strip" data-testid="card-position">
      <div className="min-w-0">
        <p className="label flex items-center gap-1.5">
          <Wallet size={13} aria-hidden /> Your position
        </p>
        <p className="num mt-1 truncate text-[15px]">
          <SharesText p={p} />
          {avg && <span className="text-muted"> · {avg}</span>}
        </p>
      </div>
      <div className="shrink-0 text-right">
        <p className="num text-[15px]">{usd(value)}</p>
        <p className="num mt-0.5 text-[13px]" style={{ color: pnlColor(g.pnl) }} title="Worth now plus what came back, less what was spent">
          {signedUsd(g.pnl)}
          {g.pct !== null && ` (${signedPct(g.pct)})`}
        </p>
      </div>
    </div>
  );
}

/** A settled row's note: still to redeem, or how it went. */
export function SettledMine({ p }: { p: MyPosition }) {
  const toRedeem = holds(p) ? p.value : 0;
  return (
    <span className="num shrink-0 whitespace-nowrap text-[13px]" style={{ color: toRedeem > 0 ? "var(--p-accent)" : pnlColor(p.pnl) }} data-testid="settled-position">
      {toRedeem > 0 ? `You: ${usd(toRedeem)} to redeem` : `You: ${signedUsd(p.pnl)}`}
    </span>
  );
}

/**
 * The market page's banner: shares held (read from chain when the page has them),
 * average price, worth now, gain so far, and what each outcome would pay.
 */
export function PositionBanner({ m, held, hist, coming, pendingOrders }: {
  m: MarketView;
  /** Shares in the wallet now, from chain (null before they're read). */
  held: { yes: number; no: number } | null;
  /** This market in the wallet's history (cost, average price), when there's a gateway. */
  hist: MyPosition | undefined;
  /** Orders on their way into or out of the wallet, as words ("+10 YES on the way"). */
  coming: string | null;
  pendingOrders: number;
}) {
  const settled = m.status === "settled";
  const shares_ = held ?? (hist ? { yes: hist.yes, no: hist.no } : null);
  const has = holds(shares_);
  if (!has && !coming && pendingOrders === 0 && !(settled && hist)) return null;
  // Cost figures from the history are only right for the shares it counted; a transfer in or out breaks that.
  const costKnown = !!hist && (!held || (held.yes === hist.yes && held.no === hist.no));
  const avg = hist && has ? avgText({ ...hist, ...shares_! }) : null;
  return (
    <section className="card mine-banner mt-6 p-5 sm:p-6" aria-label="Your position" data-testid="position">
      <div className="flex flex-wrap items-start justify-between gap-x-8 gap-y-4">
        <div className="min-w-0">
          <p className="label flex items-center gap-1.5">
            <Wallet size={14} aria-hidden /> Your position
          </p>
          <p className="num mt-1.5 text-[26px] leading-tight">{has ? <SharesText p={shares_!} /> : <span className="text-soft">{settled ? "Nothing left to redeem" : "No shares yet"}</span>}</p>
          {(avg || (costKnown && hist!.cost > 0)) && (
            <p className="mt-1 text-[14px] text-muted">
              {[avg, costKnown && hist!.cost > 0 ? `${usd(hist!.cost)} ${CASH} spent` : null, costKnown && hist!.received > 0 ? `${usd(hist!.received)} back` : null].filter(Boolean).join(" · ")}
            </p>
          )}
        </div>
        {settled ? <SettledFigures m={m} has={has} shares_={shares_} hist={hist} costKnown={costKnown} /> : has && <OpenFigures m={m} shares_={shares_!} hist={costKnown ? hist : undefined} />}
      </div>
      {(coming || pendingOrders > 0) && (
        <p className="mt-4 flex items-center gap-1.5 text-[14px]" style={{ color: "var(--p-accent)" }} role="status">
          <CircleNotch size={14} className="shrink-0 animate-spin" aria-hidden />
          <span>{[coming, pendingOrders > 0 ? `${pendingOrders} order${pendingOrders === 1 ? "" : "s"} waiting for the batch to clear` : null].filter(Boolean).join("; ")}</span>
        </p>
      )}
    </section>
  );
}

function Fig({ label, children, sub }: { label: string; children: React.ReactNode; sub?: React.ReactNode }) {
  return (
    <div className="min-w-[112px]">
      <p className="label">{label}</p>
      <p className="num mt-1 text-[18px]">{children}</p>
      {sub && <p className="num mt-0.5 text-[13px]">{sub}</p>}
    </div>
  );
}

function OpenFigures({ m, shares_, hist }: { m: MarketView; shares_: { yes: number; no: number }; hist: MyPosition | undefined }) {
  const value = worthAt(shares_, m.price_yes);
  const g = hist ? gainAt(hist, value) : null;
  const w = hist ? ifWins({ ...hist, ...shares_ }) : { yes: { pays: shares_.yes, pnl: null }, no: { pays: shares_.no, pnl: null } };
  return (
    <div className="flex flex-wrap gap-x-8 gap-y-4">
      <Fig label="Worth now" sub={<span className="text-muted">at {cents(m.price_yes)} YES</span>}>
        {usd(value)}
      </Fig>
      {g && (
        <Fig label="Gain so far" sub={g.pct !== null ? <span style={{ color: pnlColor(g.pnl) }}>{signedPct(g.pct)}</span> : undefined}>
          <span style={{ color: pnlColor(g.pnl) }}>{signedUsd(g.pnl)}</span>
        </Fig>
      )}
      <Fig label="If YES wins" sub={w.yes.pnl !== null ? <span style={{ color: pnlColor(w.yes.pnl) }}>{signedUsd(w.yes.pnl)}</span> : undefined}>
        {usd(w.yes.pays)}
      </Fig>
      <Fig label="If NO wins" sub={w.no.pnl !== null ? <span style={{ color: pnlColor(w.no.pnl) }}>{signedUsd(w.no.pnl)}</span> : undefined}>
        {usd(w.no.pays)}
      </Fig>
    </div>
  );
}

function SettledFigures({ m, has, shares_, hist, costKnown }: { m: MarketView; has: boolean; shares_: { yes: number; no: number } | null; hist: MyPosition | undefined; costKnown: boolean }) {
  const outcome = m.outcome === "invalid" ? "INVALID" : m.outcome.toUpperCase();
  // What the shares still held pay out; the gateway's figure when it counted the same shares.
  const pays = has ? (costKnown && hist ? hist.value : m.outcome === "yes" ? shares_!.yes : m.outcome === "no" ? shares_!.no : null) : 0;
  return (
    <div className="flex flex-wrap gap-x-8 gap-y-4">
      <Fig label="Result">{outcome}</Fig>
      {has && pays !== null && (
        <Fig label="To redeem">
          <span style={{ color: pays > 0 ? "var(--p-accent)" : undefined }}>{usd(pays)}</span>
        </Fig>
      )}
      {hist && costKnown && (
        <Fig label={hist.result === "open" ? "Gain" : hist.result === "won" ? "You won" : hist.result === "lost" ? "You lost" : "Even"}>
          <span style={{ color: pnlColor(hist.pnl) }}>{signedUsd(hist.pnl)}</span>
        </Fig>
      )}
    </div>
  );
}
