/**
 * Every time the app shows goes through here, in the time zone the viewer picked
 * (the header's "Times" setting; UTC unless they choose otherwise). Each one
 * says its zone: "21:00 UTC" in UTC (24-hour), "4:00 PM EST" or "9:30 PM GMT+5:30"
 * elsewhere. The functions are pure: the zone (an IANA name) is always passed in.
 *
 * Strings stored on-chain or written by the gateway (rule text, titles) keep
 * their own UTC format (webproof.ts fmtTimeUtc); this module is for what the
 * app composes on screen.
 */

export const UTC = "UTC";

/** The cookie that keeps the choice: "UTC" or an IANA zone name. */
export const TZ_COOKIE = "predicant_tz";

const fmtCache = new Map<string, Intl.DateTimeFormat>();

function dtf(locale: string, o: Intl.DateTimeFormatOptions): Intl.DateTimeFormat {
  const key = `${locale}|${JSON.stringify(o)}`;
  let f = fmtCache.get(key);
  if (!f) {
    f = new Intl.DateTimeFormat(locale, o);
    fmtCache.set(key, f);
  }
  return f;
}

/** Old names some browsers still list (ICU keeps them as canonical), and the names people know. */
const RENAMED: Record<string, string> = {
  "Asia/Calcutta": "Asia/Kolkata",
  "Asia/Saigon": "Asia/Ho_Chi_Minh",
  "Asia/Katmandu": "Asia/Kathmandu",
  "Asia/Rangoon": "Asia/Yangon",
  "Europe/Kiev": "Europe/Kyiv",
  "America/Godthab": "America/Nuuk",
  "Atlantic/Faeroe": "Atlantic/Faroe",
  "Pacific/Truk": "Pacific/Chuuk",
  "Pacific/Ponape": "Pacific/Pohnpei",
  "Pacific/Enderbury": "Pacific/Kanton",
};

function renamed(z: string): string {
  const now = RENAMED[z];
  if (!now) return z;
  try {
    new Intl.DateTimeFormat("en-US", { timeZone: now });
    return now;
  } catch {
    return z;
  }
}

/**
 * A zone name in its canonical spelling ("utc" → "UTC", "Etc/UTC" → "UTC"), or
 * null when it isn't a zone this browser knows.
 */
export function normalizeZone(z: unknown): string | null {
  if (typeof z !== "string" || z.length === 0 || z.length > 64 || !/^[A-Za-z0-9_+\-/]+$/.test(z)) return null;
  try {
    const resolved = new Intl.DateTimeFormat("en-US", { timeZone: z }).resolvedOptions().timeZone;
    if (resolved === UTC || resolved === "Etc/UTC" || resolved === "Etc/GMT") return UTC;
    // The browser's spelling when only the case differs; otherwise the name as given
    // (ICU calls Asia/Kolkata "Asia/Calcutta", but the zone list uses the new name).
    return renamed(resolved.toLowerCase() === z.toLowerCase() ? resolved : z);
  } catch {
    return null;
  }
}

/** The browser's own zone, or null when it can't tell (or says only UTC). */
export function detectZone(): string | null {
  try {
    const z = normalizeZone(Intl.DateTimeFormat().resolvedOptions().timeZone);
    return z && z !== UTC ? z : null;
  } catch {
    return null;
  }
}

/** Every zone the browser knows, UTC first. */
export function allZones(): string[] {
  let list: string[] = [];
  try {
    list = (Intl as unknown as { supportedValuesOf?: (k: string) => string[] }).supportedValuesOf?.("timeZone") ?? [];
  } catch {
    list = [];
  }
  return [UTC, ...[...new Set(list.map(renamed))].filter((z) => z !== UTC).sort()];
}

/**
 * The zone's short name at that moment: "UTC", "EST", "CET", or the offset
 * ("GMT+5:30") where there's no common abbreviation.
 */
export function zoneName(ts: number, zone: string): string {
  if (zone === UTC) return UTC;
  const part = (locale: string) =>
    dtf(locale, { timeZone: zone, timeZoneName: "short" })
      .formatToParts(new Date(ts * 1000))
      .find((p) => p.type === "timeZoneName")?.value ?? "";
  const us = part("en-US");
  if (/^GMT[+-]/.test(us)) {
    // en-US names only American zones; en-GB adds Europe's (CET, EET).
    const gb = part("en-GB");
    if (/^[A-Z]{2,5}$/.test(gb) && gb !== "GMT" && gb !== "UTC") return gb;
  }
  return us || offsetName(ts, zone);
}

/** "GMT+5:30" from the zone's offset at that moment. */
function offsetName(ts: number, zone: string): string {
  const p = parts(ts, zone);
  const asUtc = Date.UTC(p.year, p.month - 1, p.day, p.hour, p.minute, p.second);
  const mins = Math.round((asUtc - Math.floor(ts) * 1000) / 60_000);
  if (mins === 0) return "GMT";
  const a = Math.abs(mins);
  return `GMT${mins > 0 ? "+" : "-"}${Math.floor(a / 60)}${a % 60 ? `:${String(a % 60).padStart(2, "0")}` : ""}`;
}

interface Parts {
  year: number;
  month: number;
  day: number;
  hour: number;
  minute: number;
  second: number;
}

/** The wall-clock fields of a moment in a zone. */
function parts(ts: number, zone: string): Parts {
  const f = dtf("en-US", { timeZone: zone, year: "numeric", month: "numeric", day: "numeric", hour: "numeric", minute: "numeric", second: "numeric", hourCycle: "h23" });
  const out: Record<string, number> = {};
  for (const p of f.formatToParts(new Date(ts * 1000))) if (p.type !== "literal") out[p.type] = Number(p.value);
  return { year: out.year, month: out.month, day: out.day, hour: out.hour % 24, minute: out.minute, second: out.second };
}

const WEEKDAY = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
const MONTH = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];

export interface TimeOptions {
  /** Unix seconds: the year is left out when it's this one (in the zone). Default: now. */
  now?: number;
  /** "auto" (default): the year only when it isn't this year's; "always". */
  year?: "auto" | "always";
  /** Lead with the weekday ("Sat 5 Dec"). */
  weekday?: boolean;
  /** Seconds too ("21:00:05 UTC"). */
  seconds?: boolean;
}

const nowSecs = () => Date.now() / 1000;

/** The clock time with its zone: "21:00 UTC", "4:00 PM EST". */
export function fmtTime(ts: number, zone: string, o: TimeOptions = {}): string {
  const p = parts(ts, zone);
  const mm = String(p.minute).padStart(2, "0");
  const ss = o.seconds ? `:${String(p.second).padStart(2, "0")}` : "";
  if (zone === UTC) return `${String(p.hour).padStart(2, "0")}:${mm}${ss} UTC`;
  const h12 = p.hour % 12 === 0 ? 12 : p.hour % 12;
  return `${h12}:${mm}${ss} ${p.hour < 12 ? "AM" : "PM"} ${zoneName(ts, zone)}`;
}

/** The calendar day in the zone: "5 Dec", "Sat 5 Dec", "1 Jan 2027" (no zone: a day, not a time). */
export function fmtDate(ts: number, zone: string, o: TimeOptions = {}): string {
  const p = parts(ts, zone);
  const thisYear = parts(o.now ?? nowSecs(), zone).year;
  const year = o.year === "always" || p.year !== thisYear ? ` ${p.year}` : "";
  const wd = o.weekday ? `${WEEKDAY[new Date(Date.UTC(p.year, p.month - 1, p.day)).getUTCDay()]} ` : "";
  return `${wd}${p.day} ${MONTH[p.month - 1]}${year}`;
}

/** Time with its zone, then the day: "21:00 UTC, 5 Dec", "4:00 PM EST, Sat 5 Dec", "8:30 PM EST, 1 Jan 2027". */
export function fmtDateTime(ts: number, zone: string, o: TimeOptions = {}): string {
  return `${fmtTime(ts, zone, o)}, ${fmtDate(ts, zone, o)}`;
}

/** The same moment in UTC, for a hover title on a time shown in another zone (undefined in UTC). */
export function utcTitle(ts: number, zone: string, o: TimeOptions = {}): string | undefined {
  return zone === UTC ? undefined : fmtDateTime(ts, UTC, { weekday: true, year: "always", ...o });
}

/** A full absolute time for the hover title of a relative one ("in 3 h"): the zone's, then UTC's. */
export function absTitle(ts: number, zone: string, o: TimeOptions = {}): string {
  const here = fmtDateTime(ts, zone, { weekday: true, year: "always", ...o });
  const utc = utcTitle(ts, zone, o);
  return utc ? `${here} (${utc})` : here;
}

/** The calendar day of a moment in the zone, as YYYY-MM-DD. */
export function dayKey(ts: number, zone: string): string {
  const p = parts(ts, zone);
  return `${p.year}-${String(p.month).padStart(2, "0")}-${String(p.day).padStart(2, "0")}`;
}

/** `n` calendar days from a YYYY-MM-DD day, as YYYY-MM-DD. */
export function nextDays(from: string, n: number): string[] {
  const start = Date.parse(`${from}T12:00:00Z`);
  return Array.from({ length: n }, (_, i) => new Date(start + i * 86_400_000).toISOString().slice(0, 10));
}

/** A YYYY-MM-DD day as "Mon 7" (a calendar day: no zone). */
export function dayChip(day: string): string {
  const d = new Date(`${day}T12:00:00Z`);
  return `${WEEKDAY[d.getUTCDay()]} ${d.getUTCDate()}`;
}

/** A YYYY-MM-DD day as "Fri 26 Feb 2027" (a calendar day: no zone). */
export function dayLong(day: string): string {
  const d = new Date(`${day}T12:00:00Z`);
  return `${WEEKDAY[d.getUTCDay()]} ${d.getUTCDate()} ${MONTH[d.getUTCMonth()]} ${d.getUTCFullYear()}`;
}

/** A moment as a datetime-local input value ("2026-12-05T16:00") in the zone. */
export function toZonedInput(ts: number, zone: string): string {
  if (!Number.isFinite(ts)) return "";
  const p = parts(ts, zone);
  const two = (v: number) => String(v).padStart(2, "0");
  return `${p.year}-${two(p.month)}-${two(p.day)}T${two(p.hour)}:${two(p.minute)}`;
}

/**
 * A datetime-local value read as a wall-clock time in the zone, as unix seconds
 * (NaN when empty or malformed). A time skipped by a clock change lands just after it.
 */
export function fromZonedInput(v: string, zone: string): number {
  const m = /^(\d{4})-(\d{2})-(\d{2})T(\d{2}):(\d{2})(?::(\d{2}))?$/.exec(v.trim());
  if (!m) return NaN;
  const [y, mo, d, h, mi, s] = m.slice(1).map((x) => Number(x ?? 0));
  const wall = Date.UTC(y, mo - 1, d, h, mi, s || 0) / 1000;
  if (!Number.isFinite(wall)) return NaN;
  // The zone's offset at a moment; try it at the guess and at the corrected time.
  const offset = (t: number) => {
    const p = parts(t, zone);
    return Date.UTC(p.year, p.month - 1, p.day, p.hour, p.minute, p.second) / 1000 - Math.floor(t);
  };
  const t1 = wall - offset(wall);
  const t2 = wall - offset(t1);
  const want = toZonedInput(wall, UTC);
  const fits = [t1, t2].filter((t) => toZonedInput(t, zone) === want);
  // A time that happens twice (clocks back): the first. One that never happens (clocks forward): the later reading.
  return fits.length ? Math.min(...fits) : Math.max(t1, t2);
}

/** The zone's label for the header and form labels: "UTC", "EST", "GMT+5:30". */
export function zoneLabel(zone: string, now = nowSecs()): string {
  return zoneName(now, zone);
}

// ---------------------------------------------------------------- the cookie

/** The zone saved in the cookie header string, checked; UTC when missing or not a zone. */
export function readTzCookie(cookie: string | null | undefined): string {
  for (const c of (cookie ?? "").split(";")) {
    const i = c.indexOf("=");
    if (i < 0 || c.slice(0, i).trim() !== TZ_COOKIE) continue;
    let v = c.slice(i + 1).trim();
    try {
      v = decodeURIComponent(v);
    } catch {
      return UTC;
    }
    return normalizeZone(v) ?? UTC;
  }
  return UTC;
}

/** The Set-Cookie value that keeps a zone for a year. */
export function tzCookie(zone: string, secure: boolean): string {
  const z = normalizeZone(zone) ?? UTC;
  return `${TZ_COOKIE}=${encodeURIComponent(z)}; path=/; max-age=31536000; SameSite=Lax${secure ? "; Secure" : ""}`;
}
