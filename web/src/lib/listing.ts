/**
 * Which markets the app's lists leave out. Every page that lists markets (the
 * Markets page and its counts and featured market, the Live feed, the Witnesses
 * page, agent budgets) reads through `hideUnlisted`, so they all agree. A hidden
 * market still opens by its address, and the Portfolio still shows a wallet's own
 * positions in it (it asks with `includeHidden`), so nobody loses track of money.
 *
 * Left out:
 * - retired kinds (lib/retired.ts);
 * - test markets: the operator marked them through the gateway (the live
 *   end-to-end check creates a real market every run and marks it). Only a
 *   gateway knows the mark; reading Solana directly the app has no marks and
 *   lists them, which is acceptable: nothing on chain says "test";
 * - INVALID results from the pre-launch testing period (INVALID_CUTOFF_TS).
 */
import { RETIRED_KINDS } from "./retired";
import type { DataSource } from "./source";
import type { MarketFilter, MarketView } from "./types";

/**
 * Markets that closed before this time (2026-12-07 08:00 UTC) and settled
 * INVALID are left out of lists: they come from the testing period before
 * launch, when markets were created to exercise settlement and many ended
 * INVALID. A market that closed earlier
 * but hasn't settled yet stays listed until it settles INVALID; YES and NO
 * results stay listed whatever their date.
 */
export const INVALID_CUTOFF_TS = Date.UTC(2026, 11, 7, 8, 0, 0) / 1000;

export type HiddenReason = "retired" | "test" | "old_invalid";

/** Why lists leave this market out, or null when they show it. */
export function hiddenReason(m: Pick<MarketView, "rule_kind" | "test" | "status" | "outcome" | "close_ts">): HiddenReason | null {
  if (RETIRED_KINDS.has(m.rule_kind)) return "retired";
  if (m.test === true) return "test";
  if (m.status === "settled" && m.outcome === "invalid" && m.close_ts < INVALID_CUTOFF_TS) return "old_invalid";
  return null;
}

/** Whether lists show this market. */
export function isListed(m: Pick<MarketView, "rule_kind" | "test" | "status" | "outcome" | "close_ts">): boolean {
  return hiddenReason(m) === null;
}

/** The same source, with unlisted markets left out of `listMarkets` unless the filter asks for them (`includeHidden`). */
export function hideUnlisted<T extends DataSource>(src: T): T {
  return new Proxy(src, {
    get(target, prop) {
      if (prop === "listMarkets") {
        return async (...args: Parameters<DataSource["listMarkets"]>) => {
          const [filter] = args;
          const { includeHidden, ...rest } = filter ?? {};
          const r = await target.listMarkets(rest);
          return includeHidden ? r : { ...r, markets: r.markets.filter(isListed) };
        };
      }
      const v = Reflect.get(target, prop, target);
      return typeof v === "function" ? v.bind(target) : v;
    },
  });
}

/** The Portfolio's read: every market, so a wallet's own positions show whatever lists leave out. */
export const OWN_POSITIONS: MarketFilter = { includeHidden: true };

/**
 * Trade rows a feed across markets shows: not those of markets lists leave out.
 * `hidden` holds the addresses of such markets the page knows of; a row from a
 * test market says so itself (the gateway marks it).
 */
export function feedRows<T extends { market: string; test?: boolean }>(rows: T[], hidden: ReadonlySet<string>): T[] {
  return rows.filter((t) => !t.test && !hidden.has(t.market));
}
