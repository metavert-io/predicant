/**
 * Browser error reports: when a send or a pre-sign simulation fails, tell the
 * gateway (POST /v1/telemetry/client, docs/API.md "Browser error reports"), so
 * failures people hit show up on the Health page.
 *
 * What goes out: the kind of action, the phase, the program's error name or a
 * short scrubbed message, the app's version and a coarse browser family. Never
 * a wallet address, a signature or anything else about the person; addresses,
 * long numbers, URLs and e-mail addresses are cut out before sending (the
 * gateway scrubs again).
 *
 * Fire and forget: nothing here awaits, throws or slows a send. Reports go only
 * while a gateway is the data source (the data provider sets it), at most a few
 * a minute, and the same failure once in five minutes.
 */
import { version } from "../../package.json";

/** The commit this build came from (VITE_COMMIT at build time), shortened; empty in local builds. */
// Outside Vite (the agent tool under tsx) there is no import.meta.env, as in config.ts.
const BUILD = String((import.meta.env as Partial<ImportMetaEnv> | undefined)?.VITE_COMMIT ?? "").slice(0, 7);
import idl from "../idl/predicant.json";

export type TelemetryAction =
  | "order"
  | "claim"
  | "redeem"
  | "sets"
  | "create_market"
  | "open_market"
  | "tag_market"
  | "faucet"
  | "badge"
  | "settle"
  | "observe"
  | "evidence"
  | "mandate"
  | "withdraw"
  | "other";
export type TelemetryPhase = "simulate" | "sign" | "send" | "confirm";
export type BrowserFamily = "chrome" | "firefox" | "safari" | "edge" | "brave" | "opera" | "samsung" | "mobile-safari" | "mobile-chrome" | "other";

/** The protocol action types (actions.ts) as the gateway names them. */
const ACTIONS: Record<string, TelemetryAction> = {
  order: "order",
  claim: "claim",
  sets: "sets",
  observe: "observe",
  settle: "settle",
  redeem: "redeem",
  redeem_many: "redeem",
  create: "create_market",
  check_volume: "open_market",
  open_price: "open_market",
  open: "open_market",
};
export function telemetryAction(type: string): TelemetryAction {
  return ACTIONS[type] ?? "other";
}

/** At most this many reports a minute, this many a page load, and one per failure in this long. */
const PER_MINUTE = 5;
const PER_PAGE = 30;
const SAME_MS = 5 * 60_000;
const MAX_ERROR = 200;

let endpoint: string | null = null;
let fetchFn: typeof fetch | null = null;
let clock: () => number = () => Date.now();
const sentAt: number[] = [];
const lastSame = new Map<string, number>();
let total = 0;

/** Where reports go: the gateway's base URL while it is the data source, null otherwise (nothing is sent). */
export function setTelemetryGateway(base: string | null): void {
  endpoint = base ? `${base.replace(/\/+$/, "")}/v1/telemetry/client` : null;
}

/** Tests: a fake fetch and clock, and a fresh throttle. */
export function resetTelemetryForTests(opts: { fetch?: typeof fetch | null; now?: () => number } = {}): void {
  fetchFn = opts.fetch ?? null;
  clock = opts.now ?? (() => Date.now());
  sentAt.length = 0;
  lastSame.clear();
  total = 0;
  endpoint = null;
}

/** A coarse browser family from the user agent; nothing finer is sent. */
export function browserFamily(ua: string, isBrave = false): BrowserFamily {
  const mobile = /Mobi|Android|iPhone|iPad|iPod/i.test(ua);
  if (/SamsungBrowser/i.test(ua)) return "samsung";
  if (/Edg(e|A|iOS)?\//.test(ua)) return "edge";
  if (/OPR\/|Opera|OPT\//.test(ua)) return "opera";
  if (isBrave) return "brave";
  if (/Firefox\/|FxiOS\//.test(ua)) return "firefox";
  if (/CriOS\//.test(ua)) return "mobile-chrome";
  if (/Chrome\/|Chromium\//.test(ua)) return mobile ? "mobile-chrome" : "chrome";
  if (/Safari\//.test(ua) && /Version\//.test(ua)) return mobile ? "mobile-safari" : "safari";
  return "other";
}

const ERROR_NAMES = new Map<number, string>(((idl as { errors?: Array<{ code: number; name: string }> }).errors ?? []).map((e) => [e.code, e.name]));

/** The program's error name in a message or its logs (Anchor's "Error Code: X", or a custom error number from the IDL). */
export function programErrorName(text: string): string | undefined {
  const anchor = /Error Code: ([A-Za-z0-9_]{1,48})/.exec(text);
  if (anchor) return anchor[1];
  const custom = /custom program error: 0x([0-9a-f]+)/i.exec(text) ?? /"Custom":\s*(\d+)/.exec(text);
  if (!custom) return undefined;
  const code = custom[0].includes("0x") ? parseInt(custom[1], 16) : Number(custom[1]);
  return ERROR_NAMES.get(code);
}

/** One line, at most 200 characters, with anything that could point at a person or a wallet replaced. */
export function scrubError(text: string): string {
  return text
    .replace(/[\u0000-\u001f\u007f]+/g, " ")
    .replace(/https?:\/\/\S+/gi, "<url>")
    .replace(/[^\s@]+@[^\s@]+\.[a-z]{2,}/gi, "<email>")
    .replace(/0x[0-9a-f]{9,}/gi, "<hex>")
    .replace(/\b[1-9A-HJ-NP-Za-km-z]{32,88}\b/g, "<key>")
    .replace(/\b\d{7,}\b/g, "<n>")
    .replace(/\s+/g, " ")
    .trim()
    .slice(0, MAX_ERROR);
}

function messageOf(err: unknown): string {
  if (err instanceof Error) return err.message;
  if (typeof err === "string") return err;
  try {
    return JSON.stringify(err) ?? String(err);
  } catch {
    return String(err);
  }
}

/** The person said no in their wallet: not a failure worth reporting. */
const DECLINED = /User rejected|rejected the request|declined the request|user denied|cancell?ed by (the )?user|^Cancelled: nothing was sent/i;

/**
 * Report a failed send or simulation. Never throws, never waits: the request
 * leaves on a later tick and its answer is ignored.
 */
export function reportClientError(r: { action: TelemetryAction; phase: TelemetryPhase; error: unknown; logs?: string[] }): void {
  try {
    if (!endpoint) return;
    const raw = `${messageOf(r.error)}${r.logs?.length ? `\n${r.logs.join("\n")}` : ""}`;
    if (DECLINED.test(raw)) return;
    const name = programErrorName(raw);
    const error = scrubError(messageOf(r.error).split("\n")[0]) || name || "unknown";
    const now = clock();
    const same = `${r.action}|${r.phase}|${name ?? error}`;
    if ((lastSame.get(same) ?? -Infinity) > now - SAME_MS) return;
    while (sentAt.length && sentAt[0] <= now - 60_000) sentAt.shift();
    if (sentAt.length >= PER_MINUTE || total >= PER_PAGE) return;
    sentAt.push(now);
    lastSame.set(same, now);
    total++;
    const nav = typeof navigator === "undefined" ? undefined : (navigator as Navigator & { brave?: unknown });
    const body = JSON.stringify({
      action: r.action,
      phase: r.phase,
      error,
      ...(name ? { error_name: name } : {}),
      // The package version plus the build's commit: an open tab keeps running the
      // build it loaded, so reports must say which one.
      app_version: BUILD ? `${version}+${BUILD}` : version,
      browser: nav ? browserFamily(nav.userAgent ?? "", !!nav.brave) : "other",
    });
    const url = endpoint;
    const send = fetchFn ?? (typeof fetch === "function" ? fetch : null);
    if (!send) return;
    setTimeout(() => {
      try {
        // text/plain keeps it a simple request (no CORS preflight); the gateway reads the body as JSON either way.
        void send(url, { method: "POST", body, keepalive: true, credentials: "omit", headers: { "content-type": "text/plain;charset=UTF-8" } }).catch(() => undefined);
      } catch {
        /* never mind */
      }
    }, 0);
  } catch {
    /* a report must never break a send */
  }
}
