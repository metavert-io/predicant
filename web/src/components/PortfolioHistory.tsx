/**
 * The portfolio's history: the record, gain over time, every market traded
 * (sortable, filterable, with each fill), how buys at each price did, and other
 * income. All from GET /v1/history/{owner} (the gateway's records).
 */
import { ArrowSquareOut, CaretDown, CaretRight, CaretUp, CaretUpDown, DownloadSimple } from "@phosphor-icons/react";
import { Fragment, ReactNode, useEffect, useId, useMemo, useRef, useState, createContext, useContext } from "react";
import { Link } from "react-router";
import { explorerUrl } from "../lib/config";
import { useData } from "../lib/data";
import { cents, shares, signedPct, signedUsd, usd } from "../lib/format";
import { ChartRange, countByResult, filterHistory, gainSeries, HistoryFilter, historyCsv, nextSort, Sort, SortDir, sortRows } from "../lib/history";
import type { HistoryFill, HistoryMarket, WalletHistoryView } from "../lib/types";
import { Seg } from "../pages/Markets";
import { Skeleton, Stat } from "./bits";
import { pollVisible } from "../lib/visible";

export const pnlColor = (n: number) => (n > 0 ? "var(--yes)" : n < 0 ? "var(--no)" : "var(--soft)");

const dayFmt = (ts: number) => new Date(ts * 1000).toLocaleDateString(undefined, { day: "numeric", month: "short", timeZone: "UTC" });
const dateFmt = (ts: number) => new Date(ts * 1000).toLocaleDateString(undefined, { day: "numeric", month: "short", year: "numeric" });
const timeFmt = (ts: number) => new Date(ts * 1000).toLocaleString(undefined, { day: "numeric", month: "short", hour: "2-digit", minute: "2-digit" });

/**
 * The wallet's history, reloaded every `refreshMs` (a minute by default) and when
 * `bump` changes. undefined while loading; null without a gateway. It reads the
 * gateway's records only (no RPC), so a shorter interval costs no credits.
 */
export function useWalletHistory(owner: string | null, bump: number, refreshMs = 60_000): { data: WalletHistoryView | null | undefined; error: string | null } {
  const { walletHistory, epoch } = useData();
  const [state, setState] = useState<{ owner: string | null; data: WalletHistoryView | null | undefined; error: string | null }>({ owner: null, data: undefined, error: null });
  useEffect(() => {
    if (!owner) return;
    if (!walletHistory) {
      setState({ owner, data: null, error: null });
      return;
    }
    let live = true;
    const load = () =>
      walletHistory(owner)
        .then((data) => {
          if (live) setState({ owner, data, error: null });
        })
        .catch((e) => {
          if (live) setState((s) => ({ owner, data: s.owner === owner ? s.data : undefined, error: e instanceof Error ? e.message : String(e) }));
        });
    void load();
    const stopPoll = pollVisible(load, refreshMs);
    return () => {
      live = false;
      stopPoll();
    };
  }, [owner, walletHistory, epoch, bump, refreshMs]);
  return state.owner === owner ? { data: state.data, error: state.error } : { data: undefined, error: null };
}

/** A sortable column header: a button inside the th, with aria-sort on the th. */
export function SortTh<K extends string>({ k, sort, onSort, natural = "desc", align = "left", className = "", children }: { k: K; sort: Sort<K>; onSort: (s: Sort<K>) => void; natural?: SortDir; align?: "left" | "right"; className?: string; children: ReactNode }) {
  const on = sort.key === k;
  const Icon = !on ? CaretUpDown : sort.dir === "asc" ? CaretUp : CaretDown;
  return (
    <th className={`py-3 font-medium ${className}`} aria-sort={on ? (sort.dir === "asc" ? "ascending" : "descending") : "none"} style={{ textAlign: align }}>
      <button
        type="button"
        className={`inline-flex items-center gap-1 rounded-sm transition-colors hover:text-ink ${on ? "text-ink" : ""} ${align === "right" ? "flex-row-reverse" : ""}`}
        onClick={() => onSort(nextSort(sort, k, natural))}
      >
        {children}
        <Icon size={12} weight="bold" aria-hidden style={{ opacity: on ? 1 : 0.45 }} />
      </button>
    </th>
  );
}

// ---------------------------------------------------------------- the record

export function RecordSection({ h }: { h: WalletHistoryView }) {
  const r = h.record;
  const s = h.summary;
  return (
    <section className="mt-12" aria-labelledby="record">
      <h2 id="record" className="text-[28px]">
        Your record
      </h2>
      {r.markets === 0 ? (
        <p className="card mt-4 p-6 text-soft">Nothing traded yet. Your results show here once you've bought or sold.</p>
      ) : (
        <>
          <div className="card mt-4 grid grid-cols-2 gap-6 p-6 md:grid-cols-4">
            <Stat label="Markets settled" value={String(r.settled)} sub={`${r.won} won · ${r.lost} lost${r.even ? ` · ${r.even} even` : ""}`} />
            <Stat label="Win rate" value={r.win_rate === null ? "–" : `${Math.round(r.win_rate * 100)}%`} sub={r.win_rate === null ? "Nothing settled yet" : "Of markets that settled with a gain or loss"} />
            <Stat label="Realized gain or loss" value={<span style={{ color: pnlColor(s.realized) }}>{signedUsd(s.realized)}</span>} sub={r.avg_settled_pnl === null ? "From settled markets" : `${signedUsd(r.avg_settled_pnl)} a market on average`} />
            <Stat label="Fees paid" value={usd(s.fees)} sub="Trading and placement fees" />
            <BestWorst label="Best market" m={r.best} />
            <BestWorst label="Worst market" m={r.worst} />
            <Stat label="Open positions, if sold at today's prices" value={<span style={{ color: pnlColor(s.open_pnl) }}>{signedUsd(s.open_pnl)}</span>} sub="Not settled yet" />
            <Stat label="Markets traded" value={String(r.markets)} sub={`${h.markets.reduce((a, m) => a + m.orders, 0)} orders`} />
          </div>
          <GainChart h={h} />
        </>
      )}
    </section>
  );
}

function BestWorst({ label, m }: { label: string; m: WalletHistoryView["record"]["best"] }) {
  return (
    <div className="min-w-0">
      <p className="label">{label}</p>
      {m ? (
        <>
          <p className="num mt-1 text-[18px]" style={{ color: pnlColor(m.pnl) }}>
            {signedUsd(m.pnl)}
          </p>
          <Link className="link mt-0.5 line-clamp-2 text-[13px] text-muted" to={`/m/${m.market}`}>
            {m.title ?? m.market}
          </Link>
        </>
      ) : (
        <p className="num mt-1 text-[18px] text-muted">–</p>
      )}
    </div>
  );
}

// ---------------------------------------------------------------- gain over time

/** Nice round tick step for a dollar range (in base units). */
function tickStep(span: number): number {
  const raw = span / 4;
  const p = 10 ** Math.floor(Math.log10(Math.max(raw, 1)));
  const m = raw / p;
  return (m <= 1 ? 1 : m <= 2 ? 2 : m <= 5 ? 5 : 10) * p;
}

export function GainChart({ h }: { h: WalletHistoryView }) {
  const [range, setRange] = useState<ChartRange>("all");
  const [hover, setHover] = useState<number | null>(null);
  const [W, setW] = useState(960);
  const ref = useRef<HTMLDivElement>(null);
  const gid = useId().replace(/:/g, "");
  useEffect(() => {
    const el = ref.current;
    if (!el) return;
    const ro = new ResizeObserver(([e]) => setW(Math.max(280, Math.round(e.contentRect.width))));
    ro.observe(el);
    return () => ro.disconnect();
  }, []);
  const pts = useMemo(() => gainSeries(h.daily, range, h.now || Date.now() / 1000), [h.daily, h.now, range]);
  const H = W < 520 ? 200 : 240;
  const padL = 64;
  const padR = 16;
  const padT = 16;
  const padB = 28;
  const n = pts.length;
  const vals = pts.map((p) => p.cumulative);
  let lo = Math.min(0, ...vals);
  let hi = Math.max(0, ...vals);
  if (hi - lo < 1_000_000) {
    hi += 500_000;
    lo -= hi === 500_000 ? 0 : 500_000;
  }
  const step = tickStep(hi - lo);
  lo = Math.floor(lo / step) * step;
  hi = Math.ceil(hi / step) * step;
  const ticks: number[] = [];
  for (let t = lo; t <= hi + 1; t += step) ticks.push(t);
  const t0 = pts[0]?.day ?? 0;
  const t1 = pts[n - 1]?.day ?? 1;
  const x = (d: number) => padL + (t1 === t0 ? 0 : ((d - t0) / (t1 - t0)) * (W - padL - padR));
  const y = (v: number) => padT + ((hi - v) / (hi - lo)) * (H - padT - padB);
  // A step line: the total changes on the day a market settles and holds until the next.
  let path = "";
  pts.forEach((p, i) => {
    path += i === 0 ? `M${x(p.day).toFixed(1)},${y(p.cumulative).toFixed(1)}` : ` H${x(p.day).toFixed(1)} V${y(p.cumulative).toFixed(1)}`;
  });
  const area = n > 1 ? `${path} V${y(0).toFixed(1)} H${x(t0).toFixed(1)} Z` : "";
  const at = hover ?? n - 1;
  const cur = pts[at];
  const last = vals[n - 1] ?? 0;
  const lineColor = last >= 0 ? "var(--yes)" : "var(--no)";

  return (
    <div className="card mt-4 p-5 sm:p-6">
      <div className="flex flex-wrap items-end justify-between gap-4">
        <div>
          <p className="label">Realized gain or loss over time</p>
          <p className="num mt-1 text-[24px]" style={{ color: cur ? pnlColor(cur.cumulative) : undefined }}>
            {cur ? signedUsd(cur.cumulative) : "–"}
          </p>
          <p className="mt-0.5 text-[13px] text-muted">
            {cur && hover !== null ? `${dayFmt(cur.day)}${cur.pnl ? ` · ${signedUsd(cur.pnl)} that day` : ""}` : "Counted on the day each market settled"}
          </p>
        </div>
        <Seg<ChartRange>
          label="Chart range"
          value={range}
          onChange={(r) => {
            setRange(r);
            setHover(null);
          }}
          options={[
            ["7d", "7 days"],
            ["30d", "30 days"],
            ["all", "All"],
          ]}
        />
      </div>
      <div ref={ref} className="mt-4 min-w-0">
        {n < 2 ? (
          <p className="py-10 text-center text-soft">No market has settled{range === "all" ? " yet" : " in this range"}.</p>
        ) : (
          <svg
            viewBox={`0 0 ${W} ${H}`}
            className="block w-full"
            style={{ height: "auto", aspectRatio: `${W} / ${H}` }}
            role="img"
            aria-label={`Realized gain or loss from ${dayFmt(t0)} to ${dayFmt(t1)}: ${signedUsd(last)}`}
            onMouseLeave={() => setHover(null)}
            onMouseMove={(e) => {
              const r = e.currentTarget.getBoundingClientRect();
              const px = ((e.clientX - r.left) / r.width) * W;
              const d = t0 + ((px - padL) / (W - padL - padR)) * (t1 - t0);
              // The last point at or before the pointer: the total as it stood then.
              let i = 0;
              for (let k = 0; k < n; k++) if (pts[k].day <= d) i = k;
              setHover(i);
            }}
          >
            <defs>
              <linearGradient id={`g${gid}`} x1="0" x2="0" y1="0" y2="1">
                <stop offset="0" stopColor={lineColor} stopOpacity="0.16" />
                <stop offset="1" stopColor={lineColor} stopOpacity="0" />
              </linearGradient>
            </defs>
            {ticks.map((t) => (
              <g key={t}>
                <line x1={padL} x2={W - padR} y1={y(t)} y2={y(t)} stroke={t === 0 ? "rgb(255 255 255 / 0.22)" : "rgb(255 255 255 / 0.07)"} strokeDasharray={t === 0 ? "0" : "2 4"} />
                <text x={padL - 8} y={y(t) + 4} textAnchor="end" fontSize="12" fill="var(--p-muted)" fontFamily="var(--font-mono)">
                  {signedUsd(t).replace(".00", "")}
                </text>
              </g>
            ))}
            {area && <path d={area} fill={`url(#g${gid})`} />}
            <path d={path} fill="none" stroke={lineColor} strokeWidth="2" strokeLinejoin="round" vectorEffect="non-scaling-stroke" />
            {cur && (
              <>
                <line x1={x(cur.day)} x2={x(cur.day)} y1={padT} y2={H - padB} stroke="rgb(255 255 255 / 0.18)" opacity={hover === null ? 0 : 1} />
                <circle cx={x(cur.day)} cy={y(cur.cumulative)} r="4.5" fill={lineColor} stroke="var(--p-bg)" strokeWidth="2" />
              </>
            )}
            <text x={padL} y={H - 6} fontSize="12" fill="var(--p-muted)">
              {dayFmt(t0)}
            </text>
            <text x={W - padR} y={H - 6} fontSize="12" fill="var(--p-muted)" textAnchor="end">
              today
            </text>
          </svg>
        )}
      </div>
    </div>
  );
}

// ---------------------------------------------------------------- every market

type HistKey = "market" | "side" | "cost" | "back" | "pnl" | "when";
const PAGE = 20;

function fillWords(f: HistoryFill): string {
  const side = (f.side ?? "").toUpperCase();
  switch (f.kind) {
    case "buy":
      return `Bought ${shares(f.shares ?? 0)} ${side}${f.price ? ` at ${cents(f.price)}` : ""}`;
    case "sell":
      return `Sold ${shares(f.shares ?? 0)} ${side}${f.price ? ` at ${cents(f.price)}` : ""}`;
    case "refund":
      return `${f.action === "sell" ? "Sell" : "Buy"} of ${shares(f.shares ?? 0)} ${side} left out of batch #${f.batch_id}: refunded`;
    case "placed":
      return `${f.action === "sell" ? "Selling" : "Buying"} ${shares(f.shares ?? 0)} ${side}: waiting for batch #${f.batch_id}`;
    case "sets_in":
      return `Minted ${shares(f.shares ?? 0)} YES + NO sets`;
    case "sets_out":
      return `Turned in ${shares(f.shares ?? 0)} YES + NO sets`;
    case "redeem":
      return `Redeemed ${shares((f.yes ?? 0) + (f.no ?? 0))} shares`;
  }
}

function fillMoney(f: HistoryFill): string {
  const amt = f.amount ?? 0;
  const fee = (f.fee ?? 0) + (f.placement_fee ?? 0);
  switch (f.kind) {
    case "buy":
      return `−${usd(amt + fee)}${fee ? ` (fees ${usd(fee)})` : ""}`;
    case "sell":
      return `+${usd(Math.max(0, amt - (f.fee ?? 0)))}${fee ? ` (fees ${usd(fee)})` : ""}`;
    case "refund":
    case "placed":
      return f.placement_fee ? `−${usd(f.placement_fee)} placement fee` : "";
    case "sets_in":
      return `−${usd(amt)}`;
    case "sets_out":
    case "redeem":
      return `+${usd(amt)}`;
  }
}

function Fills({ r }: { r: HistoryMarket }) {
  return (
    <>
      <ol className="grid gap-2">
        {r.fills.map((f, i) => (
          <li key={`${f.signature}-${i}`} className="grid grid-cols-[1fr_auto] items-baseline gap-x-4 gap-y-0.5 text-[14px] sm:grid-cols-[150px_1fr_auto_auto]">
            <span className="num col-span-2 text-[13px] text-muted sm:col-span-1">{f.ts ? timeFmt(f.ts) : `slot ${f.slot}`}</span>
            <span>{fillWords(f)}</span>
            <span className="num text-right text-soft">{fillMoney(f)}</span>
            {f.signature && !f.signature.startsWith("demo") ? (
              <a className="link hidden items-center gap-1 text-[13px] sm:inline-flex" href={explorerUrl("tx", f.signature)} target="_blank" rel="noreferrer">
                Explorer <ArrowSquareOut size={12} aria-hidden />
              </a>
            ) : (
              <span className="hidden sm:inline" />
            )}
          </li>
        ))}
      </ol>
      <p className="mt-3 text-[13px] text-muted">
        {r.orders} order{r.orders === 1 ? "" : "s"} · fees {usd(r.fees)}
        {r.held.yes + r.held.no > 0 ? ` · holding ${r.held.yes ? `${shares(r.held.yes)} YES` : ""}${r.held.yes && r.held.no ? " and " : ""}${r.held.no ? `${shares(r.held.no)} NO` : ""}` : ""}
      </p>
    </>
  );
}

const HIST_SORTS: Array<[string, string, HistKey, SortDir]> = [
  ["when-desc", "Settled, newest first", "when", "desc"],
  ["when-asc", "Settled, oldest first", "when", "asc"],
  ["pnl-desc", "Biggest gain first", "pnl", "desc"],
  ["pnl-asc", "Biggest loss first", "pnl", "asc"],
  ["cost-desc", "Most spent first", "cost", "desc"],
  ["market-asc", "Market, A to Z", "market", "asc"],
];

function sideText(r: HistoryMarket): ReactNode {
  const part = (s: "yes" | "no") => (
    <span style={{ color: s === "yes" ? "var(--yes)" : "var(--no)" }}>
      {s.toUpperCase()}
      {r.avg_price[s] !== null && <span className="text-muted"> at {cents(r.avg_price[s]!)}</span>}
    </span>
  );
  if (r.side === "both")
    return (
      <>
        {part("yes")}
        <br />
        {part("no")}
      </>
    );
  if (r.side === "yes" || r.side === "no") return part(r.side);
  return <span className="text-muted">Sets only</span>;
}

function whenText(r: HistoryMarket): string {
  if (r.status === "settled") return `Settled ${r.outcome === "invalid" ? "INVALID" : (r.outcome ?? "").toUpperCase()}${r.settled_ts ? ` · ${dateFmt(r.settled_ts)}` : ""}`;
  return `${r.close_ts > Date.now() / 1000 ? "Closes" : "Closed"} ${dateFmt(r.close_ts)}`;
}

export function HistorySection({ h }: { h: WalletHistoryView }) {
  const fresh = useContext(FreshContext);
  const [filter, setFilter] = useState<HistoryFilter>("all");
  const [sort, setSort] = useState<Sort<HistKey>>({ key: "when", dir: "desc" });
  const [open, setOpen] = useState<string | null>(null);
  const [all, setAll] = useState(false);
  const counts = useMemo(() => countByResult(h.markets), [h.markets]);
  const rows = useMemo(() => {
    const value = (r: HistoryMarket): number | string | null => {
      switch (sort.key) {
        case "market":
          return r.title;
        case "side":
          return r.avg_price.yes ?? r.avg_price.no;
        case "cost":
          return r.cost;
        case "back":
          return r.received + r.value;
        case "pnl":
          return r.pnl;
        case "when":
          return r.settled_ts ?? r.last_ts ?? r.close_ts;
      }
    };
    return sortRows(filterHistory(h.markets, filter), value, sort.dir);
  }, [h.markets, filter, sort]);
  const shown = all ? rows : rows.slice(0, PAGE);

  const download = () => {
    const blob = new Blob([historyCsv(rows)], { type: "text/csv;charset=utf-8" });
    const url = URL.createObjectURL(blob);
    const a = document.createElement("a");
    a.href = url;
    a.download = `predicant-history-${h.owner.slice(0, 6)}-${new Date().toISOString().slice(0, 10)}.csv`;
    a.click();
    setTimeout(() => URL.revokeObjectURL(url), 1_000);
  };

  if (h.markets.length === 0) return null;
  return (
    <section className="mt-12" aria-labelledby="history">
      <div className="flex flex-wrap items-end justify-between gap-4">
        <div>
          <h2 id="history" className="text-[28px]">
            History
          </h2>
          <p className="mt-2 text-soft">Every market you've traded, including ones you've already redeemed.</p>
        </div>
        <div className="flex flex-wrap items-center gap-3">
          <Seg<HistoryFilter>
            label="Show"
            value={filter}
            onChange={(f) => {
              setFilter(f);
              setAll(false);
            }}
            options={[
              ["all", `All ${counts.all}`],
              ["won", `Won ${counts.won}`],
              ["lost", `Lost ${counts.lost}`],
              ["open", `Open ${counts.open}`],
            ]}
          />
          <button type="button" className="btn btn--secondary btn--sm" onClick={download} disabled={rows.length === 0}>
            <DownloadSimple size={16} aria-hidden /> CSV
          </button>
        </div>
      </div>
      <label className="mt-4 flex items-center gap-2 sm:hidden">
        <span className="shrink-0 text-[14px] font-medium text-soft">Sort by</span>
        <select
          className="input h-11 flex-1"
          value={HIST_SORTS.find(([, , k, d]) => k === sort.key && d === sort.dir)?.[0] ?? ""}
          onChange={(e) => {
            const o = HIST_SORTS.find(([v]) => v === e.target.value);
            if (o) setSort({ key: o[2], dir: o[3] });
          }}
        >
          {!HIST_SORTS.some(([, , k, d]) => k === sort.key && d === sort.dir) && <option value="">Custom</option>}
          {HIST_SORTS.map(([v, l]) => (
            <option key={v} value={v}>
              {l}
            </option>
          ))}
        </select>
      </label>
      <ul className="mt-3 grid gap-3 sm:hidden">
        {shown.length === 0 && <li className="card p-5 text-soft">Nothing here.</li>}
        {shown.map((r) => {
          const isOpen = open === r.market;
          const id = `fills-m-${r.market}`;
          return (
            <li key={r.market} className="card p-4">
              <div className="flex items-start justify-between gap-3">
                <span className="min-w-0">
                  <Link className="link text-[15px]" to={`/m/${r.market}`}>
                    {r.title}
                  </Link>
                  {fresh.has(r.market) && <span className="new-pill" data-testid="new-result">New</span>}
                </span>
                <span className="num shrink-0 text-right text-[15px]" style={{ color: pnlColor(r.pnl) }}>
                  {signedUsd(r.pnl)}
                  {r.pnl_pct !== null && <span className="block text-[12px]">{signedPct(r.pnl_pct)}</span>}
                </span>
              </div>
              <p className="mt-2 text-[13px] text-soft">{whenText(r)}</p>
              <div className="mt-2 flex items-center justify-between gap-3">
                <p className="num text-[13px]">
                  {sideText(r)}
                  <span className="text-muted">
                    {" "}
                    · spent {usd(r.cost)} · back {usd(r.received + r.value)}
                  </span>
                </p>
                <button type="button" className="inline-flex h-8 w-8 shrink-0 items-center justify-center rounded-md text-muted transition-colors hover:text-ink" aria-expanded={isOpen} aria-controls={id} aria-label={`${isOpen ? "Hide" : "Show"} trades in ${r.title}`} onClick={() => setOpen(isOpen ? null : r.market)}>
                  {isOpen ? <CaretDown size={16} aria-hidden /> : <CaretRight size={16} aria-hidden />}
                </button>
              </div>
              {isOpen && (
                <div id={id} className="mt-3 border-t border-line pt-3">
                  <Fills r={r} />
                </div>
              )}
            </li>
          );
        })}
      </ul>
      <div className="card relative mt-4 hidden overflow-x-auto sm:block">
        <table className="w-full min-w-[760px] text-left text-[15px]">
          <thead>
            <tr className="text-[13px] text-muted">
              <SortTh k="market" sort={sort} onSort={setSort} natural="asc" className="px-5">
                Market
              </SortTh>
              <SortTh k="side" sort={sort} onSort={setSort} className="px-3">
                Bought
              </SortTh>
              <SortTh k="cost" sort={sort} onSort={setSort} align="right" className="px-3">
                Spent
              </SortTh>
              <SortTh k="back" sort={sort} onSort={setSort} align="right" className="px-3">
                Back and held
              </SortTh>
              <SortTh k="pnl" sort={sort} onSort={setSort} align="right" className="px-3">
                Result
              </SortTh>
              <SortTh k="when" sort={sort} onSort={setSort} className="px-3">
                Settled
              </SortTh>
              <th className="w-12 px-3 py-3">
                <span className="sr-only">Details</span>
              </th>
            </tr>
          </thead>
          <tbody>
            {shown.length === 0 && (
              <tr className="border-t border-line">
                <td colSpan={7} className="px-5 py-6 text-soft">
                  Nothing here.
                </td>
              </tr>
            )}
            {shown.map((r) => {
              const isOpen = open === r.market;
              const id = `fills-${r.market}`;
              return (
                <Fragment key={r.market}>
                  <tr className="border-t border-line">
                    <td className="max-w-[360px] px-5 py-3.5">
                      <Link className="link" to={`/m/${r.market}`}>
                        {r.title}
                      </Link>
                      {fresh.has(r.market) && <span className="new-pill" data-testid="new-result">New</span>}
                    </td>
                    <td className="num px-3 py-3.5 text-[14px]">{sideText(r)}</td>
                    <td className="num px-3 py-3.5 text-right">{usd(r.cost)}</td>
                    <td className="num px-3 py-3.5 text-right">
                      {usd(r.received + r.value)}
                      {r.value > 0 && <p className="text-[12px] text-muted">{usd(r.value)} held</p>}
                    </td>
                    <td className="num px-3 py-3.5 text-right" style={{ color: pnlColor(r.pnl) }}>
                      {signedUsd(r.pnl)}
                      {r.pnl_pct !== null && <p className="text-[12px]">{signedPct(r.pnl_pct)}</p>}
                    </td>
                    <td className="px-3 py-3.5 text-[14px] text-soft">
                      {r.result === "open" ? <span className="text-muted">Open · </span> : null}
                      {whenText(r)}
                    </td>
                    <td className="px-3 py-3.5 text-right">
                      <button type="button" className="inline-flex h-8 w-8 items-center justify-center rounded-md text-muted transition-colors hover:text-ink" aria-expanded={isOpen} aria-controls={id} aria-label={`${isOpen ? "Hide" : "Show"} trades in ${r.title}`} onClick={() => setOpen(isOpen ? null : r.market)}>
                        {isOpen ? <CaretDown size={16} aria-hidden /> : <CaretRight size={16} aria-hidden />}
                      </button>
                    </td>
                  </tr>
                  {isOpen && (
                    <tr id={id} className="border-t border-line" style={{ background: "rgb(255 255 255 / 0.02)" }}>
                      <td colSpan={7} className="px-5 py-4">
                        <Fills r={r} />
                      </td>
                    </tr>
                  )}
                </Fragment>
              );
            })}
          </tbody>
        </table>
      </div>
      {rows.length > PAGE && (
        <button type="button" className="btn btn--secondary btn--sm mt-4" onClick={() => setAll((a) => !a)}>
          {all ? "Show fewer" : `Show all ${rows.length}`}
        </button>
      )}
    </section>
  );
}

// ---------------------------------------------------------------- calibration

export function CalibrationSection({ h }: { h: WalletHistoryView }) {
  const c = h.calibration;
  const used = c.buckets.filter((b) => b.orders > 0);
  const edge = c.won_rate !== null && c.avg_price !== null ? c.won_rate - c.avg_price : null;
  return (
    <section className="mt-12" aria-labelledby="calibration">
      <h2 id="calibration" className="text-[28px]">
        How your buys did
      </h2>
      <p className="mt-2 max-w-[68ch] text-soft">
        A price is the market's estimate of the odds: shares bought at 30¢ should win about 30% of the time. If the sides you buy win more often than the price you paid, you're beating the
        market.
      </p>
      {used.length === 0 ? (
        <p className="card mt-4 p-6 text-soft">Nothing you bought has settled YES or NO yet.</p>
      ) : (
        <div className="card mt-4 p-5 sm:p-6">
          {edge !== null && (
            <p className="text-[15px]">
              Across {shares(c.shares)} shares you paid <span className="num">{cents(c.avg_price!)}</span> on average and your side won{" "}
              <span className="num">{Math.round(c.won_rate! * 100)}%</span> of the time:{" "}
              <span className="num" style={{ color: pnlColor(edge) }}>
                {edge >= 0 ? "+" : "−"}
                {cents(Math.abs(edge))}
              </span>{" "}
              a share before fees.
            </p>
          )}
          <ul className="mt-5 grid gap-4">
            {used.map((b) => (
              <li key={b.from} className="grid grid-cols-[72px_1fr] items-center gap-x-4 gap-y-1 sm:grid-cols-[88px_1fr_260px]">
                <span className="num text-[14px] text-soft">
                  {Math.round(b.from * 100)}–{Math.round(b.to * 100)}¢
                </span>
                <div className="relative h-3 rounded-full" style={{ background: "color-mix(in oklab, var(--p-ink) 9%, var(--p-bg))" }} role="img" aria-label={`Paid ${cents(b.avg_price ?? 0)} on average, won ${Math.round((b.won_rate ?? 0) * 100)}%`}>
                  <span className="absolute inset-y-0 left-0 rounded-full" style={{ width: `${(b.won_rate ?? 0) * 100}%`, background: "var(--p-accent)" }} />
                  <span className="absolute -inset-y-1 w-[2px] rounded-full" style={{ left: `calc(${(b.avg_price ?? 0) * 100}% - 1px)`, background: "var(--p-ink)" }} title="Price paid" />
                </div>
                <span className="col-start-2 text-[13px] text-muted sm:col-start-auto">
                  won <span className="num text-ink">{Math.round((b.won_rate ?? 0) * 100)}%</span> · paid <span className="num">{cents(b.avg_price ?? 0)}</span> · {b.orders} order{b.orders === 1 ? "" : "s"}
                </span>
              </li>
            ))}
          </ul>
          <p className="mt-5 flex flex-wrap items-center gap-x-5 gap-y-1 text-[13px] text-muted">
            <span className="inline-flex items-center gap-2">
              <span className="inline-block h-2.5 w-5 rounded-full" style={{ background: "var(--p-accent)" }} /> How often your side won
            </span>
            <span className="inline-flex items-center gap-2">
              <span className="inline-block h-3.5 w-[2px] rounded-full" style={{ background: "var(--p-ink)" }} /> Average price you paid
            </span>
            <span>Weighted by shares. INVALID markets are left out.</span>
          </p>
        </div>
      )}
    </section>
  );
}

// ---------------------------------------------------------------- other income

export function IncomeSection({ h }: { h: WalletHistoryView }) {
  const i = h.income;
  const tiles: Array<[string, ReactNode, string]> = [];
  if (i.settle_bounties.count) tiles.push(["Settlement bounties", usd(i.settle_bounties.amount), `For settling ${i.settle_bounties.count} market${i.settle_bounties.count === 1 ? "" : "s"}`]);
  if (i.keeper_rewards.count) tiles.push(["Keeper rewards", usd(i.keeper_rewards.amount), `For clearing ${i.keeper_rewards.count} batch${i.keeper_rewards.count === 1 ? "" : "es"}`]);
  if (i.witness_pay.count) tiles.push(["Witness pay", usd(i.witness_pay.amount), `${i.witness_pay.count} payment${i.witness_pay.count === 1 ? "" : "s"}`]);
  if (i.slash_rewards_lamports.count) tiles.push(["Slash rewards", `${(i.slash_rewards_lamports.amount / 1e9).toFixed(4)} SOL`, "For reporting a witness"]);
  if (i.creator.markets)
    tiles.push(["Fees your markets earned", usd(i.creator.fees_earned), `${i.creator.markets} market${i.creator.markets === 1 ? "" : "s"} created · ${usd(i.creator.subsidy)} subsidy put in`]);
  if (!tiles.length) return null;
  return (
    <section className="mt-12" aria-labelledby="income">
      <h2 id="income" className="text-[28px]">
        Other income
      </h2>
      <p className="mt-2 max-w-[68ch] text-soft">Paid for work that keeps markets running, apart from your trades. Fees go to the market's creator; withdraw them from the market page.</p>
      <div className="card mt-4 grid grid-cols-2 gap-6 p-6 md:grid-cols-3 xl:grid-cols-5">
        {tiles.map(([label, value, sub]) => (
          <Stat key={label} label={label} value={value} sub={sub} />
        ))}
      </div>
    </section>
  );
}

/** Everything below the positions table, or a note when there's no gateway. */
/** Results this visit is the first to show (the Portfolio badge counted them), marked "New". */
const FreshContext = createContext<ReadonlySet<string>>(new Set());

/** The record, history, calibration and income, from the page's read of the wallet history (useWalletHistory). */
export function PortfolioHistory({ history, fresh }: { history: { data: WalletHistoryView | null | undefined; error: string | null }; fresh?: ReadonlySet<string> }) {
  const { data, error } = history;
  if (data === null)
    return (
      <p className="card mt-12 p-6 text-soft" role="status">
        Your record and history come from the gateway's records, and this app is reading Solana directly right now.
      </p>
    );
  if (data === undefined)
    return error ? (
      <p className="card mt-12 p-6 text-soft" role="status">
        Your history couldn't be loaded: {error}
      </p>
    ) : (
      <Skeleton className="mt-12 h-[320px]" />
    );
  return (
    <FreshContext.Provider value={fresh ?? new Set()}>
      <RecordSection h={data} />
      <HistorySection h={data} />
      {data.markets.length > 0 && <CalibrationSection h={data} />}
      <IncomeSection h={data} />
    </FreshContext.Provider>
  );
}
