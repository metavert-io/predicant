/**
 * Reads from the live gateway for the tests' own bookkeeping (which market to
 * trade, whether a market has settled). Cached routes only where there is a
 * choice (/v1/markets is served from the gateway's index), polled gently.
 */
import { mkdirSync, readFileSync, writeFileSync, existsSync } from "node:fs";
import { dirname, join } from "node:path";
import { baseUrl } from "./fund";
import { STATE_FILE } from "./run-state";

export interface LiveMarket {
  address: string;
  status: string;
  creator: string;
  close_ts: number;
  trading_end_ts?: number | null;
  price_yes: number;
  title: string;
  rule_kind: string;
  collateral_mint: string;
  retired?: boolean;
  opened?: boolean;
  outcome?: string | null;
  tags?: string[];
  /** Marked as a test market (the gateway's POST /v1/ops/test-markets). */
  test?: boolean;
}

export async function gw<T>(path: string, init?: RequestInit): Promise<T> {
  const res = await fetch(`${baseUrl()}${path}`, init);
  if (!res.ok) throw new Error(`${path} answered ${res.status}: ${(await res.text()).slice(0, 200)}`);
  return (await res.json()) as T;
}

export async function markets(): Promise<LiveMarket[]> {
  const d = await gw<LiveMarket[] | { markets: LiveMarket[] }>("/v1/markets");
  return Array.isArray(d) ? d : d.markets;
}

/**
 * An open market to trade in: trading for at least two more hours, in the
 * deployment's pUSDC, created by someone other than the run wallet, with a price
 * closest to 50/50 (so a small buy fills comfortably within its limit).
 */
export async function pickTradingMarket(exclude: string[] = []): Promise<LiveMarket> {
  const health = await gw<{ collateral_mint?: string }>("/v1/health");
  const now = Date.now() / 1000;
  const open = (await markets()).filter(
    (m) =>
      m.status === "trading" &&
      m.opened !== false &&
      !m.retired &&
      !exclude.includes(m.creator) &&
      (!health.collateral_mint || m.collateral_mint === health.collateral_mint) &&
      m.close_ts > now + 7_200 &&
      (!m.trading_end_ts || m.trading_end_ts > now + 7_200) &&
      m.price_yes > 0.1 &&
      m.price_yes < 0.9,
  );
  if (!open.length) throw new Error("No open market to trade in on this deployment.");
  open.sort((a, b) => Math.abs(a.price_yes - 0.5) - Math.abs(b.price_yes - 0.5));
  return open[0];
}

/** Notes shared between tests of one run (the market the run created). Addresses only. */
const NOTES = join(dirname(STATE_FILE), "notes.json");
export function note(key: string, value: string): void {
  mkdirSync(dirname(NOTES), { recursive: true });
  const all = existsSync(NOTES) ? JSON.parse(readFileSync(NOTES, "utf8")) : {};
  all[key] = value;
  writeFileSync(NOTES, JSON.stringify(all, null, 2));
}
export function noted(key: string): string | undefined {
  return existsSync(NOTES) ? JSON.parse(readFileSync(NOTES, "utf8"))[key] : undefined;
}

export interface MarkResult {
  /** The addresses marked now. */
  marked: string[];
  /** What went wrong (already reported loudly), or null. */
  failed: string | null;
}

/**
 * Mark the run's markets as test markets on the gateway (POST /v1/ops/test-markets,
 * with the operator's token from PREDICANT_OPS_TOKEN, which scripts/canary.sh passes
 * through `secret exec`), so the site's lists leave them out. Marks every market the
 * run wallet created that isn't marked yet; with `expectOne`, waits up to `waitMs`
 * for the gateway to index one. Never throws: a failure is loud (stderr, and a note
 * canary.sh prints after the run) but leaves the rest of the run alone, since the
 * market still works; it just shows in the lists until it is marked by hand.
 */
export async function markRunMarkets(creator: string, opts: { waitMs?: number; expectOne?: boolean } = {}): Promise<MarkResult> {
  const deadline = Date.now() + (opts.waitMs ?? 0);
  for (;;) {
    let todo: string[] = [];
    let why: string | null = null;
    try {
      const d = await gw<{ markets: LiveMarket[] }>("/v1/markets?limit=500");
      todo = d.markets.filter((m) => m.creator === creator && !m.test).map((m) => m.address);
    } catch (e) {
      why = `couldn't read the market list: ${firstLine(e)}`;
    }
    if (todo.length) return post(todo);
    if (Date.now() >= deadline) {
      if (why) return failed(why, []);
      if (opts.expectOne) return failed("the gateway hasn't listed the run's new market", []);
      return { marked: [], failed: null };
    }
    await new Promise((r) => setTimeout(r, 3_000));
  }
}

function firstLine(e: unknown): string {
  return (e instanceof Error ? e.message : String(e)).split("\n")[0];
}

async function post(addresses: string[]): Promise<MarkResult> {
  const token = process.env.PREDICANT_OPS_TOKEN?.trim();
  if (!token) return failed("no operator token: PREDICANT_OPS_TOKEN is empty (scripts/canary.sh passes it from the Keychain)", addresses);
  try {
    await gw("/v1/ops/test-markets", {
      method: "POST",
      headers: { "content-type": "application/json", authorization: `Bearer ${token}` },
      body: JSON.stringify({ markets: addresses, test: true }),
    });
  } catch (e) {
    // The gateway's answer never contains the token.
    return failed(firstLine(e), addresses);
  }
  console.log(`e2e-live: marked as test market(s): ${addresses.join(", ")}`);
  note("marked", [noted("marked"), ...addresses].filter(Boolean).join(" "));
  return { marked: addresses, failed: null };
}

function failed(why: string, addresses: string[]): MarkResult {
  const text = `couldn't mark the run's market as a test market (${why}); it shows in the site's lists until marked: ${addresses.join(" ") || "the markets the run wallet created"}`;
  console.error(`\ne2e-live: WARNING: ${text}\n`);
  note("unmarked", [noted("unmarked"), ...(addresses.length ? addresses : ["unknown"])].filter(Boolean).join(" "));
  return { marked: [], failed: text };
}
