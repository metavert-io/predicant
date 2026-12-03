import { useCallback, useEffect, useRef, useState } from "react";
import { Link } from "react-router";
import { CASH } from "../lib/cash";
import { useData } from "../lib/data";
import { cents, relative, shares, shortAddr, usd, utcDate } from "../lib/format";
import { KIND_LABEL } from "../lib/render";
import { matches, mergeTrades, newIds, TradeFilter, tradeOf } from "../lib/trades";
import type { TradeSummary, TradeView } from "../lib/types";
import { ExplorerLink, Hint } from "./bits";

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
    const t = setInterval(() => {
      trades({ market, limit: 1 })
        .then((p) => alive && setSummary(p.summary))
        .catch(() => {
          /* keep the last counters */
        });
    }, summaryEveryMs);
    return () => {
      alive = false;
      clearInterval(t);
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
export function TradeTable({ rows, fresh, showMarket = true }: { rows: TradeView[]; fresh: Set<string>; showMarket?: boolean }) {
  const now = useNow();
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
            <th className="px-3 py-3 font-medium">Amount</th>
            <th className="px-5 py-3 text-right font-medium">Status</th>
          </tr>
        </thead>
        <tbody>
          {rows.map((t) => (
            <tr key={t.id} className={`border-t border-line${fresh.has(t.id) ? " row-in" : ""}`}>
              <td className="whitespace-nowrap px-5 py-3 text-soft" title={t.ts ? utcDate(t.ts) : undefined}>
                {t.ts ? (now - t.ts < 5 ? "just now" : relative(t.ts, now)) : "–"}
              </td>
              {showMarket && (
                <td className="max-w-[340px] px-3 py-3">
                  <Link className="link line-clamp-1" to={`/m/${t.market}`} title={t.title ?? t.market}>
                    {t.title ?? shortAddr(t.market)}
                  </Link>
                  {t.kind && <p className="mt-0.5 text-[12px] text-muted">{KIND_LABEL[t.kind]}</p>}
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
          ))}
        </tbody>
      </table>
    </div>
  );
}

/** A market page's last trades, live. */
export function RecentTrades({ market }: { market: string }) {
  const feed = useTradeFeed({ market, limit: 25 });
  const rows = feed.rows.slice(0, 25);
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
      <div className="mt-3 pb-2">
        {feed.state === "none" ? (
          <p className="px-5 pb-4 text-[15px] text-soft sm:px-6">The trade feed comes from a Predicant gateway. This page is reading Solana directly, so it shows the recent batches below instead.</p>
        ) : feed.state === "loading" ? (
          <div className="mx-5 mb-4 h-[120px] skel sm:mx-6" aria-hidden />
        ) : feed.state === "error" && !rows.length ? (
          <p className="px-5 pb-4 text-[15px] text-soft sm:px-6">Trades couldn't load: {feed.error}</p>
        ) : rows.length === 0 ? (
          <p className="px-5 pb-4 text-[15px] text-soft sm:px-6">No trades yet. The first order placed here shows up at once.</p>
        ) : (
          <TradeTable rows={rows} fresh={feed.fresh} showMarket={false} />
        )}
      </div>
    </section>
  );
}
