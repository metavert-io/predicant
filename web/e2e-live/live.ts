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
  outcome?: string | null;
  tags?: string[];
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
