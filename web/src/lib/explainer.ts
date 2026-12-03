/**
 * The gateway's AI description of a market is written from text the market's
 * creator chose, so the app labels it and links only to the market's own
 * source hosts or a few reference sites (the gateway filters the same way).
 */
import type { MarketView } from "./types";
import { urlHost } from "./webproof";

export const EXPLAINER_LABEL = "AI-written summary; the rule above is what counts";

/** Reference sites a description may link to besides the market's sources. */
export const REFERENCE_HOSTS = ["pyth.network", "www.pyth.network", "docs.pyth.network", "solana.com", "docs.solana.com", "en.wikipedia.org", "www.coingecko.com", "docs.coingecko.com"];

/** Hosts a description of `m` may link to. */
export function explainerHosts(m: Pick<MarketView, "rule">): Set<string> {
  const r = m.rule as { url?: unknown; sources?: Array<{ url?: unknown }>; volume_sources?: unknown[] };
  const urls = [r.url, ...(Array.isArray(r.sources) ? r.sources.map((s) => s?.url) : []), ...(Array.isArray(r.volume_sources) ? r.volume_sources : [])];
  const hosts = urls.map((u) => (typeof u === "string" ? urlHost(u) : null)).filter((h): h is string => h !== null);
  return new Set([...REFERENCE_HOSTS, ...hosts]);
}

/** The description's sources that may be shown as links, each with its host. */
export function explainerLinks(m: Pick<MarketView, "rule">, sources: Array<{ url: string; title?: string }>): Array<{ url: string; title?: string; host: string }> {
  const allowed = explainerHosts(m);
  return sources.flatMap((s) => {
    const host = typeof s.url === "string" ? urlHost(s.url) : null;
    return host && allowed.has(host) ? [{ ...s, host }] : [];
  });
}
