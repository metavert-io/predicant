/**
 * The European Central Bank's euro reference rates for the exchange-rate
 * template: the currencies offered, the days the ECB publishes (TARGET
 * business days), when a day's rate appears, and reading its data API. The
 * ECB's API allows requests from any site (Access-Control-Allow-Origin: *),
 * so the browser asks it directly for the latest rate.
 */

/** [code, symbol written before the amount or "", plural name, singular name] (render::ECB_CURRENCIES). */
export const ECB_CURRENCIES: ReadonlyArray<readonly [string, string, string, string]> = [
  ["USD", "$", "US dollars", "US dollar"],
  ["GBP", "£", "British pounds", "British pound"],
  ["JPY", "¥", "Japanese yen", "Japanese yen"],
  ["CHF", "", "Swiss francs", "Swiss franc"],
  ["CNY", "", "Chinese yuan", "Chinese yuan"],
  ["INR", "", "Indian rupees", "Indian rupee"],
  ["AUD", "", "Australian dollars", "Australian dollar"],
  ["CAD", "", "Canadian dollars", "Canadian dollar"],
  ["BRL", "", "Brazilian reais", "Brazilian real"],
  ["KRW", "", "South Korean won", "South Korean won"],
  ["MXN", "", "Mexican pesos", "Mexican peso"],
  ["ZAR", "", "South African rand", "South African rand"],
  ["SGD", "", "Singapore dollars", "Singapore dollar"],
  ["TRY", "", "Turkish lira", "Turkish lira"],
];

export const currencyOf = (code: string) => ECB_CURRENCIES.find((c) => c[0] === code) ?? null;

const thousands = (n: bigint) => n.toString().replace(/\B(?=(\d{3})+(?!\d))/g, ",");

/**
 * A rate in fixed point with 4 decimals as the headline writes it: four
 * decimals below 10 ("1.0900"), at least two above ("175.00", "1,523.4567")
 * (render::fx_number).
 */
export function fxNumber(value: bigint): string {
  const neg = value < 0n;
  const a = neg ? -value : value;
  const whole = a / 10_000n;
  let f = (a % 10_000n).toString().padStart(4, "0");
  if (whole >= 10n) while (f.length > 2 && f.endsWith("0")) f = f.slice(0, -1);
  return `${neg ? "-" : ""}${thousands(whole)}.${f}`;
}

/** "$1.0900", "¥175.00", "101.00 Indian rupees", "1.2345 XYZ" (render::fx_amount). */
export function fxAmount(currency: string, value: bigint): string {
  const n = fxNumber(value);
  const c = currencyOf(currency);
  if (!c) return `${n} ${currency}`;
  return c[1] ? `${c[1]}${n}` : `${n} ${c[2]}`;
}

const DAYS = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
const MONTHS = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];

/** A YYYY-MM-DD that names a real calendar day. */
export function validDate(date: string): boolean {
  const m = /^(\d{4})-(\d{2})-(\d{2})$/.exec(date);
  if (!m) return false;
  const d = new Date(Date.UTC(Number(m[1]), Number(m[2]) - 1, Number(m[3])));
  return d.toISOString().slice(0, 10) === date;
}

/** "2026-12-15" → "Tue 15 Dec" (render::weekday_day_month); null for anything else. */
export function weekdayDayMonth(date: string): string | null {
  if (!validDate(date)) return null;
  const d = new Date(`${date}T12:00:00Z`);
  return `${DAYS[d.getUTCDay()]} ${d.getUTCDate()} ${MONTHS[d.getUTCMonth()]}`;
}

const ymd = (y: number, m: number, d: number) => `${y}-${String(m).padStart(2, "0")}-${String(d).padStart(2, "0")}`;

/** Easter Sunday of a year in the Gregorian calendar (the anonymous algorithm), as YYYY-MM-DD. */
export function easterSunday(y: number): string {
  const a = y % 19;
  const b = Math.floor(y / 100);
  const c = y % 100;
  const d = Math.floor(b / 4);
  const e = b % 4;
  const f = Math.floor((b + 8) / 25);
  const g = Math.floor((b - f + 1) / 3);
  const h = (19 * a + b - d - g + 15) % 30;
  const i = Math.floor(c / 4);
  const k = c % 4;
  const l = (32 + 2 * e + 2 * i - h - k) % 7;
  const m = Math.floor((a + 11 * h + 22 * l) / 451);
  const month = Math.floor((h + l - 7 * m + 114) / 31);
  const day = ((h + l - 7 * m + 114) % 31) + 1;
  return ymd(y, month, day);
}

const addDays = (date: string, n: number) => new Date(Date.parse(`${date}T12:00:00Z`) + n * 86_400_000).toISOString().slice(0, 10);

/** TARGET closing days of a year besides weekends, name by date. */
export function targetHolidays(y: number): Map<string, string> {
  const easter = easterSunday(y);
  return new Map([
    [ymd(y, 1, 1), "New Year's Day"],
    [addDays(easter, -2), "Good Friday"],
    [addDays(easter, 1), "Easter Monday"],
    [ymd(y, 5, 1), "Labour Day"],
    [ymd(y, 12, 25), "Christmas Day"],
    [ymd(y, 12, 26), "St Stephen's Day"],
  ]);
}

/** Why the ECB publishes no reference rate for this day (a weekend or TARGET holiday), or null for a business day. */
export function noRateReason(date: string): string | null {
  if (!validDate(date)) return "not a date";
  const w = new Date(`${date}T12:00:00Z`).getUTCDay();
  if (w === 0) return "a Sunday";
  if (w === 6) return "a Saturday";
  const h = targetHolidays(Number(date.slice(0, 4))).get(date);
  return h ? `${h}, when the ECB publishes no rates` : null;
}

/** The first TARGET business day strictly after `date`. */
export function nextTargetDay(date: string): string {
  let d = addDays(date, 1);
  while (noRateReason(d)) d = addDays(d, 1);
  return d;
}

/** The last Sunday of a month, as a day of the month. */
function lastSunday(y: number, m: number): number {
  const last = new Date(Date.UTC(y, m, 0));
  return last.getUTCDate() - last.getUTCDay();
}

/**
 * When a day's rate can appear, as unix seconds: 16:00 in Frankfurt, which the
 * ECB publishes "around": 15:00 UTC in winter, 14:00 UTC while Central European
 * Summer Time runs (last Sunday of March to last Sunday of October). The
 * market's trading closes here and readings count from here.
 */
export function ecbCloseTs(date: string): number {
  const y = Number(date.slice(0, 4));
  const summer = date >= ymd(y, 3, lastSunday(y, 3)) && date < ymd(y, 10, lastSunday(y, 10));
  return Math.floor(Date.parse(`${date}T${summer ? "14" : "15"}:00:00Z`) / 1000);
}

/** The next `n` TARGET business days whose close is at least an hour after `nowSecs`. */
export function upcomingTargetDays(nowSecs: number, n: number): string[] {
  const out: string[] = [];
  let d = new Date((nowSecs - 86_400) * 1000).toISOString().slice(0, 10);
  while (out.length < n) {
    d = nextTargetDay(d);
    if (ecbCloseTs(d) >= nowSecs + 3_600) out.push(d);
  }
  return out;
}

export const ecbSeries = (cur: string) => `https://data-api.ecb.europa.eu/service/data/EXR/D.${cur}.EUR.SP00.A`;

/** The latest published rate of a currency against the euro. */
export const ecbLatestUrl = (cur: string) => `${ecbSeries(cur)}?lastNObservations=1&format=jsondata`;

type Json = Record<string, unknown>;
const obj = (v: unknown): Json => (v && typeof v === "object" ? (v as Json) : {});
const arr = (v: unknown): unknown[] => (Array.isArray(v) ? v : []);

/** The last observation in an ECB SDMX-JSON answer (one series): its day and rate. */
export function parseEcbLatest(json: unknown): { date: string; rate: number } | null {
  const days = arr(obj(arr(obj(obj(obj(json).structure).dimensions).observation)[0]).values);
  const obs = obj(obj(obj(arr(obj(json).dataSets)[0]).series)["0:0:0:0:0"]).observations;
  const keys = Object.keys(obj(obs))
    .map(Number)
    .filter(Number.isInteger)
    .sort((a, b) => a - b);
  const k = keys[keys.length - 1];
  if (k === undefined) return null;
  const rate = arr(obj(obs)[String(k)])[0];
  const date = obj(days[k]).id;
  return typeof rate === "number" && typeof date === "string" && validDate(date) ? { date, rate } : null;
}

/** A round step about half a percent of the rate (1, 2 or 5 × a power of ten). */
export function rateStep(rate: number): number {
  const target = rate * 0.005;
  const p = 10 ** Math.floor(Math.log10(target));
  const best = [1, 2, 5, 10].map((m) => m * p).reduce((x, y) => (Math.abs(Math.log(y / target)) < Math.abs(Math.log(x / target)) ? y : x));
  // At most 4 decimals: the template's precision.
  return Math.max(best, 0.0001);
}

/** Round levels around the latest rate: the two steps below it and the two above, as 4-decimal text. */
export function rateLevels(rate: number): string[] {
  const step = rateStep(rate);
  const base = Math.floor(rate / step + 1e-9);
  return [-1, 0, 1, 2].map((i) => ((base + i) * step).toFixed(4));
}
