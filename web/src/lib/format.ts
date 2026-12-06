import { SLOT_MS } from "./constants";

/** Collateral base units → dollars-style string ("1,234.50"). */
export function usd(base: number | bigint, decimals = 6, digits = 2): string {
  const n = Number(base) / 10 ** decimals;
  return n.toLocaleString("en-US", { minimumFractionDigits: digits, maximumFractionDigits: digits });
}

/** Compact amount for tables: 12.3k, 1.2M. */
export function usdCompact(base: number, decimals = 6): string {
  const n = base / 10 ** decimals;
  if (n >= 1_000_000) return `${(n / 1_000_000).toFixed(1)}M`;
  if (n >= 10_000) return `${(n / 1000).toFixed(1)}k`;
  return n.toLocaleString("en-US", { maximumFractionDigits: n < 100 ? 2 : 0 });
}

export function shares(base: number | bigint, decimals = 6): string {
  const n = Number(base) / 10 ** decimals;
  return n.toLocaleString("en-US", { maximumFractionDigits: 2 });
}

/** 0.6234 → "62%" (or "62.3%" with digits = 1). */
export function pct(p: number, digits = 0): string {
  return `${(p * 100).toFixed(digits)}%`;
}

/** Price per share in cents: 0.623 → "62.3¢". */
export function cents(p: number): string {
  return `${(p * 100).toFixed(1)}¢`;
}

export function shortAddr(a: string): string {
  return a.length > 10 ? `${a.slice(0, 4)}…${a.slice(-4)}` : a;
}

export function utcDate(ts: number): string {
  const d = new Date(ts * 1000);
  return d.toLocaleString("en-GB", {
    timeZone: "UTC",
    day: "numeric",
    month: "short",
    year: "numeric",
    hour: "2-digit",
    minute: "2-digit",
  }) + " UTC";
}

export interface WhenOptions {
  /** IANA time zone. Default: UTC. */
  timeZone?: string;
  /** Unix seconds, for leaving out this year. Default: now. */
  now?: number;
}

/**
 * A market's moment with its zone written: "21:00 UTC, Sun 6 Dec" (the year too
 * when it isn't this year's: "21:00 UTC, Wed 6 Jan 2027"). Market questions and the
 * lines under them all take their times from here, so a site-wide time zone only
 * has to change the default.
 */
export function fmtWhen(ts: number, o: WhenOptions = {}): string {
  const timeZone = o.timeZone ?? "UTC";
  const fmt = new Intl.DateTimeFormat("en-US", { timeZone, weekday: "short", day: "numeric", month: "short", year: "numeric", hour: "2-digit", minute: "2-digit", hourCycle: "h23", timeZoneName: "short" });
  const part = (parts: Intl.DateTimeFormatPart[], t: Intl.DateTimeFormatPartTypes) => parts.find((p) => p.type === t)?.value ?? "";
  const p = fmt.formatToParts(new Date(ts * 1000));
  const year = part(p, "year");
  const nowYear = part(fmt.formatToParts(new Date((o.now ?? Date.now() / 1000) * 1000)), "year");
  return `${part(p, "hour")}:${part(p, "minute")} ${part(p, "timeZoneName")}, ${part(p, "weekday")} ${part(p, "day")} ${part(p, "month")}${year !== nowYear ? ` ${year}` : ""}`;
}

export function localDate(ts: number): string {
  return new Date(ts * 1000).toLocaleString(undefined, {
    weekday: "short",
    day: "numeric",
    month: "short",
    hour: "2-digit",
    minute: "2-digit",
  });
}

/** Under an hour: "12 min 05 s", "45 s" (whole seconds, rounded up so it never reads 0 early). */
export function countdown(secs: number): string {
  const t = Math.max(0, Math.ceil(secs));
  const m = Math.floor(t / 60);
  const s = t % 60;
  return m ? `${m} min ${String(s).padStart(2, "0")} s` : `${s} s`;
}

/** "in 3 days", "in 4 h 10 min", "2 h ago". */
export function relative(ts: number, now = Date.now() / 1000): string {
  const d = ts - now;
  const a = Math.abs(d);
  let s: string;
  if (a < 60) s = `${Math.round(a)} s`;
  else if (a < 3600) s = `${Math.round(a / 60)} min`;
  else if (a < 86_400) {
    const h = Math.floor(a / 3600);
    const m = Math.round((a % 3600) / 60);
    s = m ? `${h} h ${m} min` : `${h} h`;
  } else {
    const days = Math.round(a / 86_400);
    s = `${days} day${days === 1 ? "" : "s"}`;
  }
  return d >= 0 ? `in ${s}` : `${s} ago`;
}

export function slotsToSeconds(slots: number): number {
  return (slots * SLOT_MS) / 1000;
}

export function duration(seconds: number): string {
  if (seconds < 1) return `${Math.round(seconds * 1000)} ms`;
  if (seconds < 90) return `${seconds.toFixed(seconds < 10 ? 1 : 0)} s`;
  if (seconds < 5400) return `${Math.round(seconds / 60)} min`;
  return `${(seconds / 3600).toFixed(1)} h`;
}

export function ms(n: number): string {
  return n < 1000 ? `${Math.round(n)} ms` : `${(n / 1000).toFixed(2)} s`;
}

/** Parse "12.5" into base units (bigint) with `decimals`; null when not a positive number. */
export function parseAmount(text: string, decimals = 6): bigint | null {
  const t = text.replace(/,/g, "").trim();
  if (!/^\d*(\.\d*)?$/.test(t) || t === "" || t === ".") return null;
  const [whole, frac = ""] = t.split(".");
  const f = (frac + "0".repeat(decimals)).slice(0, decimals);
  const v = BigInt(whole || "0") * 10n ** BigInt(decimals) + BigInt(f || "0");
  return v;
}

/** A scaled integer with exponent: (8000000000, -8) → "80.00". Same as render::fmt_scaled. */
export function fmtScaled(v: number | bigint, expo: number): string {
  const big = BigInt(v);
  // As the Rust: exponents past ±30, and whole numbers past i128, print as `<v>e<expo>`.
  if (expo < -30 || expo > 30) return `${big}e${expo}`;
  if (expo >= 0) {
    const whole = big * 10n ** BigInt(expo);
    const I128_MAX = (1n << 127n) - 1n;
    return whole > I128_MAX || whole < -I128_MAX - 1n ? `${big}e${expo}` : whole.toString();
  }
  const d = -expo;
  const base = 10n ** BigInt(d);
  const neg = big < 0n;
  const a = neg ? -big : big;
  let s = `${neg ? "-" : ""}${a / base}.${(a % base).toString().padStart(d, "0")}`;
  while (s.endsWith("0") && s.length - s.indexOf(".") - 1 > 2) s = s.slice(0, -1);
  return s;
}

/** Lamports as SOL: two to four decimal places. */
export function solAmount(lamports: number): string {
  return (lamports / 1e9).toLocaleString("en-US", { minimumFractionDigits: 2, maximumFractionDigits: 4 });
}

/** A signed collateral amount: "+4.20" / "−1.05" (a real minus sign). */
export function signedUsd(base: number, decimals = 6): string {
  const t = usd(Math.abs(base), decimals);
  return base > 0 ? `+${t}` : base < 0 ? `−${t}` : t;
}

/** A signed ratio as a percentage: "+8.8%" / "−2.1%". */
export function signedPct(r: number): string {
  const t = `${(Math.abs(r) * 100).toLocaleString("en-US", { maximumFractionDigits: 1 })}%`;
  return r > 0 ? `+${t}` : r < 0 ? `−${t}` : t;
}
