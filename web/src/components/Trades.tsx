import { ArrowsOut, X } from "@phosphor-icons/react";
import { useCallback, useEffect, useId, useRef, useState } from "react";
import { Link } from "react-router";
import { CASH } from "../lib/cash";
import { useData } from "../lib/data";
import { cents, relative, shares, shortAddr, usd } from "../lib/format";
import { useTimes } from "../lib/timezone";
import { KIND_LABEL } from "../lib/render";
import { matches, mergeTrades, newIds, shortList, SHORT_TRADES, TradeFilter, tradeOf, tradeTitle } from "../lib/trades";
import type { MarketView, TradeSummary, TradeView } from "../lib/types";
import { ExplorerLink, Hint } from "./bits";
import { Modal } from "./Dialog";
import { pollVisible } from "../lib/visible";

export interface TradeFeed {
  /** Rows matching the filter, newest first. */
  rows: TradeView[];
  summary: TradeSummary | null;
  /** "none": this source has no trade records (no gateway). */
  state: "loading" | "ready" | "error" | "none";
  error: string | null;
  /** Ids that arrived live (they animate in). */
  fresh: Set<string>;
  /** New orders held back while paused. */
  waiting: number;
  more: boolean;
  loadMore(): void;
  loadingMore: boolean;
}

/**
 * Recent trades from the active source, kept live from the stream. While
 * `paused`, live rows are held back and applied on resume.
 */
export function useTradeFeed({ market, kind, limit = 50, paused = false, summaryEveryMs = 15_000 }: TradeFilter & { limit?: number; paused?: boolean; summaryEveryMs?: number }): TradeFeed {
  const { trades, onStream, epoch } = useData();
  const [all, setAll] = useState<TradeView[]>([]);
  const [summary, setSummary] = useState<TradeSummary | null>(null);
  const [state, setState] = useState<TradeFeed["state"]>(trades ? "loading" : "none");
  const [error, setError] = useState<string | null>(null);
  const [next, setNext] = useState<string | null>(null);
  const [loadingMore, setLoadingMore] = useState(false);
  const [fresh, setFresh] = useState<Set<string>>(() => new Set());
  const [waiting, setWaiting] = useState(0);
  const held = useRef<TradeView[]>([]);
  const pausedRef = useRef(paused);
  pausedRef.current = paused;
  const allRef = useRef(all);
  allRef.current = all;

  // First page, and the counters every so often (one row is enough for them).
  useEffect(() => {
    setAll([]);
    setNext(null);
    setFresh(new Set());
    held.current = [];
    setWaiting(0);
    if (!trades) {
      setState("none");
      setSummary(null);
      return;
    }
    let alive = true;
    setState("loading");
    trades({ market, limit })
      .then((p) => {
        if (!alive) return;
        setAll((f) => mergeTrades(f, p.trades));
        setNext(p.next);
        setSummary(p.summary);
        setState("ready");
        setError(null);
      })
      .catch((e: unknown) => {
        if (!alive) return;
        setState("error");
        setError(e instanceof Error ? e.message : String(e));
      });
    const stopPoll = pollVisible(() => {
      trades({ market, limit: 1 })
        .then((p) => alive && setSummary(p.summary))
        .catch(() => {
          /* keep the last counters */
        });
    }, summaryEveryMs);
    return () => {
      alive = false;
      stopPoll();
    };
  }, [trades, market, limit, epoch, summaryEveryMs]);

  // Live rows.
  useEffect(() => {
    if (!trades) return;
    return onStream((m) => {
      const t = tradeOf(m);
      if (!t || (market && t.market !== market)) return;
      if (pausedRef.current) {
        held.current.push(t);
        setWaiting(newIds(allRef.current, held.current).size);
        return;
      }
      if (!allRef.current.some((x) => x.id === t.id)) setFresh((s) => new Set(s).add(t.id));
      setAll((f) => mergeTrades(f, [t]));
    });
  }, [trades, onStream, market]);

  // Resume: apply what was held back.
  useEffect(() => {
    if (paused || !held.current.length) return;
    const batch = held.current;
    held.current = [];
    setWaiting(0);
    const ids = newIds(allRef.current, batch);
    setFresh((s) => new Set([...s, ...ids]));
    setAll((f) => mergeTrades(f, batch));
  }, [paused]);

  const loadMore = useCallback(() => {
    if (!trades || !next || loadingMore) return;
    setLoadingMore(true);
    trades({ market, limit, before: next })
      .then((p) => {
        setAll((f) => mergeTrades(f, p.trades, f.length + p.trades.length));
        setNext(p.next);
      })
      .catch((e: unknown) => setError(e instanceof Error ? e.message : String(e)))
      .finally(() => setLoadingMore(false));
  }, [trades, next, loadingMore, market, limit]);

  const rows = all.filter((t) => matches(t, { market, kind }));
  return { rows, summary, state, error, fresh, waiting, more: next !== null, loadMore, loadingMore };
}

/** Re-render every `ms` so relative times stay current. */
export function useNow(ms = 5000): number {
  const [now, setNow] = useState(() => Date.now() / 1000);
  useEffect(() => {
    const t = setInterval(() => setNow(Date.now() / 1000), ms);
    return () => clearInterval(t);
  }, [ms]);
  return now;
}

function StatusCell({ t }: { t: TradeView }) {
  // Keyed by status so a change flashes once.
  const [text, color] =
    t.status === "filled" ? ["Filled", "var(--p-ink)"] : t.status === "refunded" ? ["Refunded", "var(--p-muted)"] : [`In batch #${t.batch_id}`, "var(--soft)"];
  return (
    <span key={t.status} className={`inline-flex items-center gap-1.5 whitespace-nowrap rounded-sm px-1${t.status === "placed" ? "" : " flash"}`} style={{ color }}>
      {t.status === "placed" && <span className="h-1.5 w-1.5 rounded-full" style={{ background: "var(--p-accent)" }} aria-hidden />}
      {text}
    </span>
  );
}

/** The trades table shared by the Live page and a market's Recent trades. */
export function TradeTable({
  rows,
  fresh,
  showMarket = true,
  markets,
}: {
  rows: TradeView[];
  fresh: Set<string>;
  showMarket?: boolean;
  /** Known markets by address: their rows show the market's headline. */
  markets?: ReadonlyMap<string, MarketView>;
}) {
  const now = useNow();
  const times = useTimes();
  return (
    <div className="overflow-x-auto">
      <table className={`w-full text-left text-[15px] ${showMarket ? "min-w-[760px]" : "min-w-[560px]"}`}>
        <thead>
          <tr className="text-[13px] text-muted">
            <th className="px-5 py-3 font-medium">When</th>
            {showMarket && <th className="px-3 py-3 font-medium">Market</th>}
            <th className="px-3 py-3 font-medium">Trader</th>
            <th className="px-3 py-3 font-medium">Order</th>
            <th className="px-3 py-3 font-medium">Price</th>
            <th className="px-3 py-3 font-medium">Amount ({CASH})</th>
            <th className="px-5 py-3 text-right font-medium">Status</th>
          </tr>
        </thead>
        <tbody>
          {rows.map((t) => {
            const name = showMarket ? tradeTitle(t, markets, times.zone) : null;
            return (
              <tr key={t.id} className={`border-t border-line${fresh.has(t.id) ? " row-in" : ""}`}>
                <td className="whitespace-nowrap px-5 py-3 text-soft" title={t.ts ? times.abs(t.ts) : undefined}>
                  {when(t, now)}
                </td>
                {showMarket && (
                  <td className="max-w-[340px] px-3 py-3">
                    <TradeMarket t={t} name={name} />
                  </td>
                )}
                <td className="whitespace-nowrap px-3 py-3 text-[14px]">
                  <ExplorerLink id={t.trader} />
                </td>
                <td className="whitespace-nowrap px-3 py-3">
                  <span className="text-soft">{t.action === "buy" ? "Buy" : "Sell"}</span> <span className="num">{shares(t.shares)}</span>{" "}
                  <span style={{ color: t.side === "yes" ? "var(--yes)" : "var(--no)" }}>{t.side.toUpperCase()}</span>
                </td>
                <td className="num px-3 py-3">{t.price !== null ? cents(t.price) : <span className="text-muted">–</span>}</td>
                <td className="num px-3 py-3">{t.amount ? usd(t.amount) : <span className="text-muted">–</span>}</td>
                <td className="px-5 py-3 text-right text-[14px]">
                  <StatusCell t={t} />
                </td>
              </tr>
            );
          })}
        </tbody>
      </table>
    </div>
  );
}

function when(t: TradeView, now: number): string {
  return t.ts ? (now - t.ts < 5 ? "just now" : relative(t.ts, now)) : "–";
}

/**
 * Trades as stacked rows, for narrow screens (no sideways scrolling). With
 * `markets` (the Live feed), each row starts with its market's headline.
 */
function TradeRows({ rows, fresh, markets }: { rows: TradeView[]; fresh: Set<string>; markets?: ReadonlyMap<string, MarketView> }) {
  const now = useNow();
  const times = useTimes();
  return (
    <ul>
      {rows.map((t) => (
        <li key={t.id} className={`border-t border-line px-5 py-3${fresh.has(t.id) ? " row-in" : ""}`}>
          {markets && <TradeMarket t={t} name={tradeTitle(t, markets, times.zone)} className="mb-1.5" />}
          <div className="flex items-baseline justify-between gap-3 text-[15px]">
            <span className="min-w-0">
              <span className="text-soft">{t.action === "buy" ? "Buy" : "Sell"}</span> <span className="num">{shares(t.shares)}</span>{" "}
              <span style={{ color: t.side === "yes" ? "var(--yes)" : "var(--no)" }}>{t.side.toUpperCase()}</span>
              {t.price !== null && (
                <>
                  {" "}
                  <span className="text-muted">at</span> <span className="num">{cents(t.price)}</span>
                </>
              )}
            </span>
            <span className="num shrink-0">{t.amount ? usd(t.amount) : <span className="text-muted">–</span>}</span>
          </div>
          <div className="mt-1 flex items-center justify-between gap-3 text-[13px]">
            <span className="flex min-w-0 items-center gap-2 text-soft">
              <span className="whitespace-nowrap" title={t.ts ? times.abs(t.ts) : undefined}>
                {when(t, now)}
              </span>
              <span className="text-muted" aria-hidden>
                ·
              </span>
              <ExplorerLink id={t.trader} />
            </span>
            <StatusCell t={t} />
          </div>
        </li>
      ))}
    </ul>
  );
}

/** A trade's market: its headline (or address) as a link, and its kind. */
function TradeMarket({ t, name, className = "" }: { t: TradeView; name: string | null; className?: string }) {
  return (
    <div className={`min-w-0 ${className}`}>
      <Link className="link line-clamp-1" to={`/m/${t.market}`} title={name ?? t.market}>
        {name ?? shortAddr(t.market)}
      </Link>
      {t.kind && <p className="mt-0.5 text-[12px] text-muted">{KIND_LABEL[t.kind]}</p>}
    </div>
  );
}

/** Every market's trades (the Live page): the table on wide screens, stacked rows below 1024px. */
export function FeedTrades({ rows, fresh, markets }: { rows: TradeView[]; fresh: Set<string>; markets: ReadonlyMap<string, MarketView> }) {
  return (
    <>
      <div className="max-lg:hidden">
        <TradeTable rows={rows} fresh={fresh} markets={markets} />
      </div>
      <div className="lg:hidden" data-testid="trade-rows">
        <TradeRows rows={rows} fresh={fresh} markets={markets} />
      </div>
    </>
  );
}

/** One market's trades: the table from 640px up, stacked rows below. */
function MarketTrades({ rows, fresh }: { rows: TradeView[]; fresh: Set<string> }) {
  return (
    <>
      <div className="max-sm:hidden">
        <TradeTable rows={rows} fresh={fresh} showMarket={false} />
      </div>
      <div className="sm:hidden">
        <TradeRows rows={rows} fresh={fresh} />
      </div>
    </>
  );
}

/**
 * A market page's recent trades, live: the newest few, and "See all" for a
 * modal with every trade loaded (and older pages on request). Both read the
 * same feed, so the modal keeps updating while it's open.
 */
export function RecentTrades({ market, title }: { market: string; title?: string }) {
  const feed = useTradeFeed({ market, limit: 50 });
  const [all, setAll] = useState(false);
  const closeRef = useRef<HTMLButtonElement>(null);
  const headId = useId();
  const { shown, restLabel } = shortList(feed.rows, SHORT_TRADES, feed.more);
  const total = `${feed.rows.length.toLocaleString("en-US")}${feed.more ? "+" : ""}`;
  return (
    <section className="card min-w-0" aria-labelledby="recent-trades">
      <div className="flex flex-wrap items-center justify-between gap-3 px-5 pt-5 sm:px-6 sm:pt-6">
        <h2 id="recent-trades" className="flex items-center gap-2 text-[24px]">
          Recent trades
          <Hint>
            Every order in this market as it's placed. When its batch clears it shows filled, at the batch's price for its side, or refunded if it was left out. Amounts are in {CASH}.
          </Hint>
        </h2>
        {feed.state === "ready" && (
          <Link to="/live" className="flex items-center gap-1.5 text-[13px] text-soft no-underline hover:text-ink">
            <span className="live-dot" aria-hidden /> All markets live
          </Link>
        )}
      </div>
      <div className="mt-3">
        {feed.state === "none" ? (
          <p className="px-5 pb-6 text-[15px] text-soft sm:px-6">The trade feed comes from a Predicant gateway. This page is reading Solana directly, so it shows the recent batches below instead.</p>
        ) : feed.state === "loading" ? (
          <div className="mx-5 mb-6 h-[120px] skel sm:mx-6" aria-hidden />
        ) : feed.state === "error" && !feed.rows.length ? (
          <p className="px-5 pb-6 text-[15px] text-soft sm:px-6">Trades couldn't load: {feed.error}</p>
        ) : feed.rows.length === 0 ? (
          <p className="px-5 pb-6 text-[15px] text-soft sm:px-6">No trades yet. The first order placed here shows up at once.</p>
        ) : (
          <>
            <MarketTrades rows={shown} fresh={feed.fresh} />
            {restLabel ? (
              <div className="flex items-center justify-between gap-3 border-t border-line px-5 py-3 sm:px-6">
                <span className="text-[14px] text-muted" data-testid="trades-rest">
                  {restLabel}
                </span>
                <button type="button" className="btn btn--secondary btn--sm max-sm:h-11" aria-haspopup="dialog" onClick={() => setAll(true)}>
                  <ArrowsOut size={16} aria-hidden /> See all trades
                </button>
              </div>
            ) : (
              <div className="pb-2" />
            )}
          </>
        )}
      </div>

      <Modal
        open={all}
        onClose={() => setAll(false)}
        labelledBy={headId}
        initialFocus={closeRef}
        className="flex max-h-[calc(100dvh-2rem)] max-w-[880px] flex-col overflow-hidden sm:max-h-[min(780px,calc(100dvh-4rem))]"
      >
        <div className="flex items-start justify-between gap-4 border-b border-line py-4 pl-5 pr-3 sm:pl-6">
          <div className="min-w-0">
            <h2 id={headId} className="flex items-center gap-2.5 text-[22px]">
              All trades
              {feed.state === "ready" && <span className="live-dot" aria-hidden />}
            </h2>
            {title && <p className="mt-1 line-clamp-2 text-[14px] leading-snug text-soft">{title}</p>}
            <p className="mt-1 text-[13px] text-muted">
              <span className="num">{total}</span> {feed.rows.length === 1 && !feed.more ? "trade" : "trades"}, newest first. New orders appear as they're placed.
            </p>
          </div>
          <button ref={closeRef} type="button" aria-label="Close" className="grid h-11 w-11 shrink-0 place-items-center rounded-md text-muted transition-colors hover:text-ink" onClick={() => setAll(false)}>
            <X size={20} aria-hidden />
          </button>
        </div>
        <div className="min-h-0 flex-1 overflow-y-auto overscroll-contain" tabIndex={0} aria-label="Trades, scrollable" data-testid="all-trades">
          <MarketTrades rows={feed.rows} fresh={feed.fresh} />
          {feed.more && (
            <div className="flex justify-center border-t border-line p-4">
              <button type="button" className="btn btn--secondary btn--sm" disabled={feed.loadingMore} onClick={feed.loadMore}>
                {feed.loadingMore ? "Loading…" : "Load older trades"}
              </button>
            </div>
          )}
          {feed.error && feed.rows.length > 0 && <p className="border-t border-line px-5 py-3 text-[14px] text-soft sm:px-6">Older trades couldn't load: {feed.error}</p>}
        </div>
      </Modal>
    </section>
  );
}
