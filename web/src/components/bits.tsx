import { ArrowSquareOut, Info } from "@phosphor-icons/react";
import { ReactNode, useEffect, useId, useMemo, useRef, useState } from "react";
import { explorerUrl } from "../lib/config";
import { marketTradingEnd } from "../lib/constants";
import { useSlot } from "../lib/data";
import { countdown, duration, relative, shortAddr, slotsToSeconds } from "../lib/format";
import { useTimes } from "../lib/timezone";
import type { HistoryPoint, MarketView } from "../lib/types";

export function StatusBadge({ m }: { m: MarketView }) {
  // Orders have stopped: at close, or earlier when the creator set an end of trading.
  const closed = marketTradingEnd(m) <= Date.now() / 1000;
  const [text, color] =
    m.status === "never_opened" || (closed && m.opened === false && m.status === "trading")
      ? ["Never opened", "var(--p-muted)"]
      : m.status === "settled"
      ? [m.outcome === "invalid" ? "Settled: invalid" : `Settled: ${m.outcome.toUpperCase()}`, m.outcome === "yes" ? "var(--yes)" : m.outcome === "no" ? "var(--no)" : "var(--p-accent)"]
      : m.rule_kind === "question"
        ? [closed ? "Retired: settles INVALID" : "Retired question", "var(--p-accent)"]
        : m.status === "observed"
          ? [m.rule_kind === "web_proof" ? (m.evidence?.challenged ? "Evidence challenged" : "Evidence posted") : "Reading posted", "var(--p-accent)"]
          : closed
            ? ["Closed, awaiting result", "var(--p-accent)"]
            : m.opened === false
              ? ["Opening: checks in progress", "var(--p-accent)"]
              : ["Trading", "var(--yes)"];
  return (
    <span className="inline-flex items-center gap-1.5 text-[13px] font-medium" style={{ color }}>
      <span className="h-1.5 w-1.5 rounded-full" style={{ background: color }} aria-hidden />
      {text}
    </span>
  );
}

/** A slot deadline as a countdown in seconds (slots in the title). */
export function SlotCountdown({ until, done = "now" }: { until: number; done?: string }) {
  const slot = useSlot(200);
  if (!slot) return <span className="num">…</span>;
  const left = until - slot;
  if (left <= 0) return <span className="num">{done}</span>;
  return (
    <span className="num" title={`${left} slots`}>
      {duration(slotsToSeconds(left))}
    </span>
  );
}

export function ExplorerLink({ id, kind = "address", children }: { id: string; kind?: "address" | "tx"; children?: ReactNode }) {
  return (
    <a className="link inline-flex items-center gap-1" href={explorerUrl(kind, id)} target="_blank" rel="noreferrer">
      {children ?? <span className="num">{shortAddr(id)}</span>}
      <ArrowSquareOut size={13} aria-hidden />
    </a>
  );
}

export function YesNoBar({ p, height = 6 }: { p: number; height?: number }) {
  return (
    <div className="flex w-full overflow-hidden rounded-full" style={{ height }} aria-hidden>
      <div style={{ width: `${p * 100}%`, background: "var(--yes)" }} />
      <div style={{ width: `${(1 - p) * 100}%`, background: "color-mix(in oklab, var(--no) 70%, var(--p-bg))" }} />
    </div>
  );
}

export function Hint({ children }: { children: ReactNode }) {
  const [open, setOpen] = useState(false);
  const id = useId();
  return (
    <span className="relative inline-flex align-middle">
      <button type="button" aria-label="What this means" aria-describedby={open ? id : undefined} className="grid h-6 w-6 place-items-center text-muted hover:text-ink" onClick={() => setOpen((o) => !o)} onBlur={() => setOpen(false)}>
        <Info size={15} />
      </button>
      {open && (
        <span id={id} role="tooltip" className="card absolute bottom-7 left-1/2 z-20 w-64 -translate-x-1/2 p-3 text-[14px] leading-snug text-soft shadow-xl" style={{ background: "var(--raised)" }}>
          {children}
        </span>
      )}
    </span>
  );
}

export function Stat({ label, value, sub }: { label: string; value: ReactNode; sub?: ReactNode }) {
  return (
    <div>
      <p className="label">{label}</p>
      <p className="num mt-1 text-[18px]">{value}</p>
      {sub && <p className="mt-0.5 text-[13px] text-muted">{sub}</p>}
    </div>
  );
}

/** Under an hour to go, the time left counts down in minutes and seconds. */
const COUNTDOWN_SECS = 3600;

/** The moment the line counts toward: an early end of trading while it's ahead, else the close. */
function closesAt(m: Pick<MarketView, "trading_end_ts" | "close_ts">, now: number): { at: number; early: boolean } {
  const early = !!m.trading_end_ts && m.trading_end_ts < m.close_ts && m.trading_end_ts > now;
  return { at: early ? m.trading_end_ts! : m.close_ts, early };
}

export function closesLine(m: Pick<MarketView, "trading_end_ts" | "close_ts">, now = Date.now() / 1000): string {
  // A market whose creator stops trading early says so until then.
  const { at, early } = closesAt(m, now);
  const left = at - now;
  const when = left > 0 && left <= COUNTDOWN_SECS ? `in ${countdown(left)}` : relative(at, now);
  if (early) return `Trading stops ${when}`;
  return left > 0 ? `Closes ${when}` : `Closed ${when}`;
}

/** closesLine, ticking each second during the last hour (and quiet otherwise). */
export function ClosesLine({ m }: { m: Pick<MarketView, "trading_end_ts" | "close_ts"> }) {
  const [now, setNow] = useState(() => Date.now() / 1000);
  const times = useTimes();
  const { at } = closesAt(m, now);
  const left = at - now;
  const ticking = left > 0 && left <= COUNTDOWN_SECS;
  useEffect(() => {
    // Each second in the last hour; otherwise wake when the hour starts (or each minute, for the relative text).
    const ms = ticking ? 1000 - (Date.now() % 1000) + 5 : Math.max(1000, Math.min(60_000, (left - COUNTDOWN_SECS) * 1000 + 50));
    const t = setTimeout(() => setNow(Date.now() / 1000), ms);
    return () => clearTimeout(t);
  }, [now, ticking, left]);
  return (
    <span style={ticking ? { fontVariantNumeric: "tabular-nums" } : undefined} title={times.abs(at)}>
      {closesLine(m, now)}
    </span>
  );
}

/**
 * The YES market price over time (one point per cleared batch). It is a
 * price, not a probability (INVALID pays tokens their averaged closing price,
 * or 0.50 in markets opened before that rule). A single series, so
 * no legend; the last value is labelled at the end of the line.
 */
export function PriceChart({ points, current, height = 220 }: { points: HistoryPoint[]; current: number; height?: number }) {
  const [hover, setHover] = useState<number | null>(null);
  const [W, setW] = useState(720);
  const ref = useRef<HTMLElement>(null);
  useEffect(() => {
    const el = ref.current;
    if (!el) return;
    const ro = new ResizeObserver(([e]) => setW(Math.max(240, Math.round(e.contentRect.width))));
    ro.observe(el);
    return () => ro.disconnect();
  }, []);
  const series = useMemo(() => {
    const pts = points.map((p) => p.price_yes);
    if (!pts.length || Math.abs(pts[pts.length - 1] - current) > 1e-9) pts.push(current);
    return pts;
  }, [points, current]);
  const H = W < 480 ? Math.round(height * 0.8) : height;
  const padL = 40;
  const padR = 56;
  const padT = 12;
  const padB = 24;
  const n = series.length;
  // Fit the scale to the data (at least 20 points tall) so small moves are visible; labels keep it honest.
  let lo = Math.max(0, Math.floor((Math.min(...series) - 0.04) * 20) / 20);
  let hi = Math.min(1, Math.ceil((Math.max(...series) + 0.04) * 20) / 20);
  if (hi - lo < 0.2) {
    const mid = (hi + lo) / 2;
    lo = Math.max(0, mid - 0.1);
    hi = Math.min(1, lo + 0.2);
    lo = Math.max(0, hi - 0.2);
  }
  const step = hi - lo > 0.5 ? 0.25 : hi - lo > 0.3 ? 0.1 : 0.05;
  const grid: number[] = [];
  for (let g = Math.ceil(lo / step - 1e-9) * step; g <= hi + 1e-9; g += step) grid.push(Math.round(g * 1000) / 1000);
  const x = (i: number) => padL + (n <= 1 ? 0 : (i / (n - 1)) * (W - padL - padR));
  const y = (p: number) => padT + ((hi - p) / (hi - lo)) * (H - padT - padB);
  const yBase = y(lo);
  const path = series.map((p, i) => `${i ? "L" : "M"}${x(i).toFixed(1)},${y(p).toFixed(1)}`).join(" ");
  const area = n > 1 ? `${path} L${x(n - 1).toFixed(1)},${yBase} L${x(0).toFixed(1)},${yBase} Z` : "";
  const last = series[n - 1] ?? current;
  const first = series[0] ?? current;
  const at = hover ?? n - 1;
  const gid = useId().replace(/:/g, "");
  const times = useTimes();
  // Hovering a cleared batch names its time (the last point may be the live price, which has none).
  const hoverTs = hover !== null && hover < points.length ? points[hover].ts : null;

  return (
    <figure className="m-0 w-full min-w-0" ref={ref}>
      <svg
        viewBox={`0 0 ${W} ${H}`}
        className="block w-full"
        style={{ height: "auto", aspectRatio: `${W} / ${H}` }}
        role="img"
        aria-label={`YES market price over the last ${n} batches, from ${(first * 100).toFixed(1)}¢ to ${(last * 100).toFixed(1)}¢`}
        onMouseLeave={() => setHover(null)}
        onMouseMove={(e) => {
          const r = e.currentTarget.getBoundingClientRect();
          const px = ((e.clientX - r.left) / r.width) * W;
          const i = Math.round(((px - padL) / (W - padL - padR)) * (n - 1));
          setHover(Math.max(0, Math.min(n - 1, i)));
        }}
      >
        <defs>
          <linearGradient id={`g${gid}`} x1="0" x2="0" y1="0" y2="1">
            <stop offset="0" stopColor="var(--p-accent)" stopOpacity="0.22" />
            <stop offset="1" stopColor="var(--p-accent)" stopOpacity="0" />
          </linearGradient>
        </defs>
        {grid.map((g) => (
          <g key={g}>
            <line x1={padL} x2={W - padR} y1={y(g)} y2={y(g)} stroke="rgb(255 255 255 / 0.08)" strokeDasharray={g === 0.5 ? "0" : "2 4"} />
            <text x={padL - 8} y={y(g) + 4} textAnchor="end" fontSize="12" fill="var(--p-muted)" fontFamily="var(--font-mono)">
              {Math.round(g * 100)}¢
            </text>
          </g>
        ))}
        {area && <path d={area} fill={`url(#g${gid})`} />}
        <path d={path} fill="none" stroke="var(--p-accent)" strokeWidth="2" strokeLinejoin="round" strokeLinecap="round" vectorEffect="non-scaling-stroke" />
        {n > 0 && (
          <>
            <line x1={x(at)} x2={x(at)} y1={padT} y2={yBase} stroke="rgb(255 255 255 / 0.18)" opacity={hover === null ? 0 : 1} />
            <circle cx={x(at)} cy={y(series[at])} r="4.5" fill="var(--p-accent)" stroke="var(--p-bg)" strokeWidth="2" />
            <text x={Math.min(x(at) + 10, W - padR + 8)} y={y(series[at]) + 4} fontSize="13" fill="var(--p-ink)" fontFamily="var(--font-mono)">
              {(series[at] * 100).toFixed(1)}¢
            </text>
          </>
        )}
        <text x={padL} y={H - 4} fontSize="12" fill="var(--p-muted)">
          {hoverTs ? `Batch cleared ${times.dateTime(hoverTs)}` : n > 1 ? `${n - 1} batches ago` : ""}
        </text>
        <text x={W - padR} y={H - 4} fontSize="12" fill="var(--p-muted)" textAnchor="end">
          now
        </text>
      </svg>
    </figure>
  );
}

/** Tiny line for market cards. */
export function Sparkline({ points, current }: { points: number[]; current: number }) {
  const s = [...points, current];
  const W = 120;
  const H = 36;
  if (s.length < 2) return <svg width={W} height={H} aria-hidden />;
  const lo = Math.min(...s);
  const hi = Math.max(...s);
  const span = Math.max(hi - lo, 0.04);
  const d = s.map((p, i) => `${i ? "L" : "M"}${((i / (s.length - 1)) * W).toFixed(1)},${(H - 3 - ((p - lo) / span) * (H - 6)).toFixed(1)}`).join(" ");
  const up = s[s.length - 1] >= s[0];
  return (
    <svg width={W} height={H} viewBox={`0 0 ${W} ${H}`} aria-hidden>
      <path d={d} fill="none" stroke={up ? "var(--yes)" : "var(--no)"} strokeWidth="1.6" strokeLinejoin="round" />
    </svg>
  );
}

export function Skeleton({ className = "" }: { className?: string }) {
  return <div className={`skel ${className}`} aria-hidden />;
}

export function ErrorNote({ error, onRetry }: { error: string; onRetry?: () => void }) {
  return (
    <div className="card flex flex-wrap items-center justify-between gap-3 p-5" role="alert">
      <p className="text-soft">{error}</p>
      {onRetry && (
        <button type="button" className="btn btn--secondary btn--sm" onClick={onRetry}>
          Try again
        </button>
      )}
    </div>
  );
}
