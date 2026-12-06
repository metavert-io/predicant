/** Small pieces the Health page's sections share: panels, plain "nothing wrong" lines, a bar chart, count bars. */
import { CheckCircle, Info, Warning, WarningOctagon } from "@phosphor-icons/react";
import { ReactNode, useState } from "react";
import { Link } from "react-router";
import { ago, Level } from "../../lib/health";
import { dayKey, fmtDate, fmtDateTime, fmtTime } from "../../lib/time";
import { Rel } from "../../lib/timezone";

/** Times in the viewer's zone (lib/time.ts): "21:00 UTC", "Dec 5, 21:00 UTC", "Dec 5". */
export const clock = (ts: number, zone: string) => fmtTime(ts, zone);
export const dayClock = (ts: number, zone: string) => fmtDateTime(ts, zone);
export const day = (ts: number, zone: string) => fmtDate(ts, zone);
/** The clock time on the same day as `now`, else the day and time. */
export const when = (ts: number, now: number, zone: string) => (dayKey(ts, zone) === dayKey(now, zone) ? clock(ts, zone) : dayClock(ts, zone));
export const n = (v: number) => v.toLocaleString("en-US");

/** "3 min ago", or "never" for no time at all. */
export function since(now: number, ts: number | null | undefined, never = "never"): string {
  return ts ? `${ago(now - ts)} ago` : never;
}

/** since() with the absolute time (and UTC) as its hover title. */
export function Since({ now, ts, never = "never" }: { now: number; ts: number | null | undefined; never?: string }) {
  if (!ts) return <>{never}</>;
  return <Rel ts={ts}>{since(now, ts, never)}</Rel>;
}

/** One card in a section: a heading, an optional plain line under it, then its content. */
export function Panel({ title, note, children, id, aside }: { title: string; note?: ReactNode; children: ReactNode; id: string; aside?: ReactNode }) {
  return (
    <section className="card p-5 sm:p-6" aria-labelledby={id}>
      <div className="flex flex-wrap items-baseline justify-between gap-x-4 gap-y-2">
        <h3 id={id} className="text-[20px]">
          {title}
        </h3>
        {aside}
      </div>
      {note && <p className="mt-1.5 max-w-[72ch] text-[14px] leading-relaxed text-muted">{note}</p>}
      <div className="mt-4">{children}</div>
    </section>
  );
}

/** The empty state: says plainly that nothing is wrong. */
export function Ok({ children }: { children: ReactNode }) {
  return (
    <p className="flex items-start gap-2.5 text-[15px] text-soft">
      <CheckCircle size={18} weight="fill" className="mt-[3px] shrink-0 text-yes" aria-hidden />
      <span>{children}</span>
    </p>
  );
}

/** A section the gateway (or a bot) doesn't report yet: not a problem, just not there. */
export function NotReported({ children }: { children: ReactNode }) {
  return (
    <p className="flex items-start gap-2.5 text-[15px] text-muted">
      <Info size={18} className="mt-[3px] shrink-0" aria-hidden />
      <span>{children}</span>
    </p>
  );
}

export function LevelIcon({ level, size = 18 }: { level: Level | "error" | "warn" | "info"; size?: number }) {
  if (level === "critical" || level === "error") return <WarningOctagon size={size} weight="fill" className="mt-[3px] shrink-0 text-no" aria-label={level === "critical" ? "Critical" : "Error"} />;
  if (level === "warning" || level === "warn") return <Warning size={size} weight="fill" className="mt-[3px] shrink-0 text-accent" aria-label="Warning" />;
  return <Info size={size} className="mt-[3px] shrink-0 text-muted" aria-label="Info" />;
}

export function MarketLink({ address, title, children }: { address: string; title?: string; children?: ReactNode }) {
  return (
    <Link className="link" to={`/m/${address}`}>
      {children ?? (title || "The market")}
    </Link>
  );
}

/** Rows of label and number with a thin bar for the share of the largest: one series, so one colour. */
export function CountBars({ rows, empty, label }: { rows: Array<[string, number]>; empty: ReactNode; label: string }) {
  const shown = rows.filter(([, v]) => v > 0).sort((a, b) => b[1] - a[1]);
  if (shown.length === 0) return <Ok>{empty}</Ok>;
  const max = Math.max(...shown.map(([, v]) => v));
  return (
    <ul className="grid gap-2.5" aria-label={label}>
      {shown.map(([k, v]) => (
        <li key={k} className="grid grid-cols-[minmax(0,1fr)_auto] items-baseline gap-x-4 gap-y-1">
          <span className="text-[15px] text-soft">{k}</span>
          <span className="num text-[14px]">{n(v)}</span>
          <span className="col-span-2 block h-1.5 overflow-hidden rounded-full bg-raised" aria-hidden>
            <span className="block h-full rounded-full bg-accent" style={{ width: `${Math.max(2, (v / max) * 100)}%` }} />
          </span>
        </li>
      ))}
    </ul>
  );
}

/** A table that scrolls sideways on a phone instead of widening the page. */
export function Table({ caption, head, children, min = 560, left = [0] }: { caption: string; head: ReactNode[]; children: ReactNode; min?: number; /** Columns whose cells are text, aligned left (numbers align right). */ left?: number[] }) {
  return (
    <div className="-mx-1 overflow-x-auto px-1">
      <table className="w-full text-[15px]" style={{ minWidth: min }}>
        <caption className="sr-only">{caption}</caption>
        <thead>
          <tr className="text-[13px] text-muted">
            {head.map((h, i) => (
              <th key={i} className={`pb-2 font-medium ${i === head.length - 1 ? "" : "pr-4"} ${left.includes(i) ? "text-left" : "text-right"}`}>
                {h}
              </th>
            ))}
          </tr>
        </thead>
        <tbody>{children}</tbody>
      </table>
    </div>
  );
}

export const td = "num py-2.5 pr-4 text-right align-top";
export const tdLast = "num py-2.5 text-right align-top";

/** Stat tiles in a row: a label, a number, a plain line. */
export function Stats({ children }: { children: ReactNode }) {
  return <div className="grid grid-cols-2 gap-5 lg:grid-cols-4">{children}</div>;
}

/**
 * One series of bars on a shared baseline, a readout on hover; the numbers are also in a table
 * next to it. A slot with no data (null) is left blank, never drawn as zero.
 */
export function BarChart({
  bars,
  label,
  caption,
  readout,
  ticks,
  height = 140,
}: {
  bars: Array<{ ts: number; value: number | null }>;
  label: string;
  caption: string;
  readout: (b: { ts: number; value: number | null }) => string;
  ticks: Array<{ at: number; text: string }>;
  height?: number;
}) {
  const [hover, setHover] = useState<number | null>(null);
  const max = Math.max(1, ...bars.map((b) => b.value ?? 0));
  const W = 720;
  const H = height;
  const step = W / Math.max(1, bars.length);
  const shown = hover == null ? null : bars[hover];
  return (
    <figure aria-label={label}>
      <div className="mb-2 flex flex-wrap items-baseline justify-between gap-x-3 gap-y-1 text-[13px] text-muted">
        <span>{caption}</span>
        <span className="num text-soft" aria-live="polite">
          {shown ? readout(shown) : `peak ${max.toLocaleString("en-US")}`}
        </span>
      </div>
      {/* Fixed height whatever the width; the axis labels are HTML so they keep the page's text size. */}
      <svg viewBox={`0 0 ${W} ${H}`} preserveAspectRatio="none" className="block w-full" style={{ height: H }} role="img" aria-label={label} onMouseLeave={() => setHover(null)}>
        <line x1={0} x2={W} y1={H} y2={H} stroke="var(--line-strong)" strokeWidth={1} vectorEffect="non-scaling-stroke" />
        <line x1={0} x2={W} y1={4} y2={4} stroke="var(--line)" strokeWidth={1} strokeDasharray="2 4" vectorEffect="non-scaling-stroke" />
        {bars.map((b, i) => {
          const h = !b.value ? 0 : Math.max(2, (b.value / max) * (H - 6));
          return (
            <g key={b.ts} onMouseEnter={() => setHover(i)}>
              {/* The hit area is the whole column, wider and taller than the mark. */}
              <rect x={i * step} y={0} width={step} height={H} fill="transparent" />
              {h > 0 && <rect x={i * step + 0.5} y={H - h} width={Math.max(1, step - 1)} height={h} rx={1} fill={hover === i ? "var(--color-ink)" : "var(--color-accent)"} />}
            </g>
          );
        })}
      </svg>
      <div className="relative mt-1.5 h-[18px] text-[12px] text-muted" aria-hidden>
        {ticks.map((t, i) => (
          <span
            key={t.at}
            className="absolute top-0 whitespace-nowrap"
            style={i === 0 ? { left: 0 } : i === ticks.length - 1 ? { right: 0 } : { left: `${((t.at + 0.5) / bars.length) * 100}%`, transform: "translateX(-50%)" }}
          >
            {t.text}
          </span>
        ))}
      </div>
    </figure>
  );
}
