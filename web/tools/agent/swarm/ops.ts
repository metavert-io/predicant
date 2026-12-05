// What the swarm does and what goes wrong, for the health report's `ops` object
// (docs/OPS.md), in the same shape as the Rust processes' (predicant-sdk's ops and
// health modules): counts per hour, failures grouped by cause, and per agent its
// last trade, last failure and failure streak, "stuck" after the same failure three
// times in a row. Everything is bounded; every message kept is scrubbed (URLs cut to
// their host: an RPC URL carries its key) and capped.
import idl from "../../../src/idl/predicant.json";

/** The most characters of any message kept. */
export const MAX_TEXT = 300;
/** The most causes or keys a map holds; past it the one seen longest ago makes room. */
export const MAX_KEYS = 32;
/** Hours of counts kept (one day). */
export const KEEP_HOURS = 24;
/** Failures in a row (with the same cause) that make an agent "stuck". */
export const STUCK_AFTER = 3;

// ------------------------------------------------------------------ scrubbing

const clip = (s: string, n = MAX_TEXT) => {
  const chars = [...s.replace(/[\u0000-\u001f\u007f]/g, " ")];
  return chars.length > n ? `${chars.slice(0, n).join("")}…` : chars.join("");
};

/** `msg` with every URL cut to its scheme and host, `api-key=`/`token=`-style values hidden, and at most MAX_TEXT characters. */
export function scrub(msg: string): string {
  const noUrls = msg.replace(/\b(https?|wss?):\/\/([^\s"'()<>\[\],]*)/gi, (_m, scheme: string, rest: string) => {
    const afterAuth = rest.includes("@") ? rest.slice(rest.lastIndexOf("@") + 1) : rest;
    const host = afterAuth.split(/[/?#]/)[0];
    return `${scheme}://${host}${host.length < afterAuth.length ? "/…" : ""}`;
  });
  const noSecrets = noUrls.replace(/(^|[^a-z0-9])(api-key=|api_key=|apikey=|token=|secret=|password=|key=)[^&\s"',)]*/gi, "$1$2***");
  return clip(noSecrets);
}

// ------------------------------------------------------------------ causes

const PROGRAM_ERRORS = new Map<number, string>(((idl as { errors?: { code: number; name: string }[] }).errors ?? []).map((e) => [e.code, e.name]));
const ANCHOR_ERRORS: Record<number, string> = {
  100: "InstructionMissing",
  101: "InstructionFallbackNotFound",
  102: "InstructionDidNotDeserialize",
  2000: "ConstraintMut",
  2001: "ConstraintHasOne",
  2002: "ConstraintSigner",
  2003: "ConstraintRaw",
  2004: "ConstraintOwner",
  2006: "ConstraintSeeds",
  2012: "ConstraintAddress",
  2014: "ConstraintTokenMint",
  2015: "ConstraintTokenOwner",
  3001: "AccountDiscriminatorNotFound",
  3002: "AccountDiscriminatorMismatch",
  3003: "AccountDidNotDeserialize",
  3007: "AccountOwnedByWrongProgram",
  3010: "AccountNotSigner",
  3012: "AccountNotInitialized",
  3014: "AccountNotAssociatedTokenAccount",
};

/** The name of custom program error `code` (Predicant's, from the IDL, or Anchor's commonest), or null. */
export function programErrorName(code: number): string | null {
  return PROGRAM_ERRORS.get(code) ?? ANCHOR_ERRORS[code] ?? null;
}

/**
 * A failure's cause, as a short key: the swarm's own refusals (mandate_budget,
 * mandate_expired...), the program's error name for a custom program error, or one
 * of the common causes shared with the Rust bots (blockhash_not_found,
 * insufficient_funds, rate_limited, simulation_failed...), else "other".
 */
export function classify(msg: string): string {
  // The swarm's own checks and Swig's refusals (see checkMandate and swigRefusal).
  if (/of the budget is left|would go over what is left of the agent's budget/i.test(msg)) return "mandate_budget";
  if (/time window has ended/i.test(msg)) return "mandate_expired";
  if (/has not approved this agent's key/i.test(msg)) return "mandate_not_approved";
  if (/does not allow Predicant markets|may only use Predicant markets/i.test(msg)) return "mandate_program";
  if (/no mandate on its wallet/i.test(msg)) return "no_mandate";
  if (/wallet does not exist/i.test(msg)) return "no_wallet";
  if (/less than one share/i.test(msg)) return "order_too_small";
  if (/doesn't cover the market's placement fee/i.test(msg)) return "budget_below_fee";
  // The swarm's own words, or the gateway's build_order refusing the size.
  if (/No fill (is )?possible/i.test(msg)) return "no_fill";
  if (/the wallet holds only .* pUSDC/i.test(msg)) return "insufficient_funds";
  const named = /Error Code: (\w+)/.exec(msg);
  if (named) return named[1];
  const custom = /custom program error: 0x([0-9a-f]+)/i.exec(msg) ?? /"Custom":(\d+)/.exec(msg);
  if (custom) {
    const code = custom[0].includes("0x") ? parseInt(custom[1], 16) : Number(custom[1]);
    return programErrorName(code) ?? (code === 1 ? "insufficient_funds" : `custom_error_${code}`);
  }
  const t = msg.toLowerCase();
  const has = (s: string) => t.includes(s);
  if (has("blockhash not found") || has("blockhashnotfound")) return "blockhash_not_found";
  if (has("block height exceeded") || has("transactionexpired")) return "blockhash_expired";
  if (has("insufficientfundsforrent") || has("insufficient funds for rent")) return "insufficient_funds_for_rent";
  if (has("insufficient funds") || has("insufficient lamports") || has("insufficientfunds")) return "insufficient_funds";
  if (has("no record of a prior credit") || has("accountnotfound")) return "fee_payer_empty";
  if (has("rate limit") || has("http 429") || has("status 429") || has("error 429") || has("too many requests")) return "rate_limited";
  if (has("not confirmed in time") || has("was not confirmed")) return "not_confirmed";
  if (has("already been processed") || has("alreadyprocessed")) return "already_processed";
  if (has("too large")) return "tx_too_large";
  if (has("node is behind") || has("-32005") || has("unhealthy")) return "node_unhealthy";
  if (has("simulation failed")) return "simulation_failed";
  if (/^mcp \w+: http \d+/.test(t) || has("mcp ")) return "gateway";
  if (has("timed out") || has("timeout") || has("aborted")) return "timeout";
  if (has("fetch failed") || has("econnrefused") || has("econnreset") || has("socket") || has("network")) return "transport";
  return "other";
}

// ------------------------------------------------------------------ windows

/** A count over the last hour (by minute) and the last day (by hour). Times in unix seconds. */
export class Rolling {
  private minutes: [number, number][] = [];
  private hours: [number, number][] = [];
  add(now: number, n = 1): void {
    const m = now - (now % 60);
    const h = now - (now % 3600);
    const lm = this.minutes.at(-1);
    if (lm && lm[0] === m) lm[1] += n;
    else this.minutes.push([m, n]);
    const lh = this.hours.at(-1);
    if (lh && lh[0] === h) lh[1] += n;
    else this.hours.push([h, n]);
    while (this.minutes.length > 60 || (this.minutes.length && this.minutes[0][0] <= now - 3600)) this.minutes.shift();
    while (this.hours.length > KEEP_HOURS || (this.hours.length && this.hours[0][0] <= now - 86_400)) this.hours.shift();
  }
  hour(now: number): number {
    return this.minutes.filter(([t]) => t > now - 3600).reduce((s, [, c]) => s + c, 0);
  }
  day(now: number): number {
    return this.hours.filter(([t]) => t > now - 86_400).reduce((s, [, c]) => s + c, 0);
  }
  get size(): number {
    return this.minutes.length + this.hours.length;
  }
}

const key64 = (s: string) => [...s].slice(0, 64).join("");

function makeRoom<V>(map: Map<string, V>, lastSeen: (v: V) => number): void {
  while (map.size >= MAX_KEYS) {
    let oldest: string | null = null;
    let at = Infinity;
    for (const [k, v] of map) if (lastSeen(v) < at) [oldest, at] = [k, lastSeen(v)];
    if (oldest === null) break;
    map.delete(oldest);
  }
}

interface Cause {
  count: Rolling;
  lastTs: number;
  example: string;
  action: string;
  market: string | null;
}

/** Failures grouped by cause: counts for the last hour and day and the last example of each. */
export class Causes {
  readonly map = new Map<string, Cause>();
  record(cause: string, action: string, market: string | null, example: string, now: number): void {
    const k = key64(cause);
    if (!this.map.has(k)) makeRoom(this.map, (c) => c.lastTs);
    const c = this.map.get(k) ?? { count: new Rolling(), lastTs: 0, example: "", action: "", market: null };
    c.count.add(now);
    Object.assign(c, { lastTs: now, example: scrub(example), action: key64(action), market: market ? key64(market) : null });
    this.map.set(k, c);
  }
  json(now: number): Record<string, unknown> {
    const out: Record<string, unknown> = {};
    for (const [k, c] of this.map) {
      const day = c.count.day(now);
      if (day === 0) continue;
      out[k] = { hour: c.count.hour(now), day, last_ts: c.lastTs, example: c.example, action: c.action, market: c.market };
    }
    return out;
  }
}

/** Counts per hour by group and key (at most MAX_KEYS keys a group), for the last day. */
export class Hourly {
  readonly rows: { ts: number; groups: Record<string, Record<string, number>> }[] = [];
  add(group: string, key: string, now: number): void {
    const h = now - (now % 3600);
    if (this.rows.at(-1)?.ts !== h) {
      this.rows.push({ ts: h, groups: {} });
      while (this.rows.length > KEEP_HOURS || this.rows[0].ts <= h - KEEP_HOURS * 3600) this.rows.shift();
    }
    const groups = this.rows.at(-1)!.groups;
    if (!(group in groups) && Object.keys(groups).length >= MAX_KEYS) return;
    const g = (groups[key64(group)] ??= {});
    const k = key64(key);
    if (!(k in g) && Object.keys(g).length >= MAX_KEYS) g.other = (g.other ?? 0) + 1;
    else g[k] = (g[k] ?? 0) + 1;
  }
  json(): Record<string, unknown>[] {
    return this.rows.map((r) => ({ ts: r.ts, ...r.groups }));
  }
}

// ------------------------------------------------------------------ agents

export interface AgentRecord {
  lastTradeTs: number | null;
  lastFailure: { ts: number; cause: string; msg: string; market: string | null } | null;
  /** Failures in a row with the same cause (0 after a trade). */
  streak: number;
  /** When the current streak began. */
  since: number | null;
}

/** What happened to an agent's order, for the caller to report: whether it just became stuck or just recovered. */
export interface Change {
  streak: number;
  becameStuck: boolean;
  recovered: boolean;
}

/** Per agent: last trade, last failure, and the streak of the same failure ("stuck" from STUCK_AFTER on). Keyed by persona name (a fixed set). */
export class Agents {
  readonly map = new Map<string, AgentRecord>();
  private get(name: string): AgentRecord {
    let a = this.map.get(name);
    if (!a) {
      a = { lastTradeTs: null, lastFailure: null, streak: 0, since: null };
      // The swarm has a fixed set of agents; the cap only guards against misuse.
      if (this.map.size < 4 * MAX_KEYS) this.map.set(name, a);
    }
    return a;
  }
  traded(name: string, now: number): Change {
    const a = this.get(name);
    const recovered = a.streak >= STUCK_AFTER;
    Object.assign(a, { lastTradeTs: now, streak: 0, since: null });
    return { streak: 0, becameStuck: false, recovered };
  }
  failed(name: string, cause: string, msg: string, market: string | null, now: number): Change {
    const a = this.get(name);
    if (a.lastFailure && a.streak > 0 && a.lastFailure.cause === cause) a.streak += 1;
    else Object.assign(a, { streak: 1, since: now });
    a.lastFailure = { ts: now, cause: key64(cause), msg: scrub(msg), market: market ? key64(market) : null };
    return { streak: a.streak, becameStuck: a.streak === STUCK_AFTER, recovered: false };
  }
  stuck(name: string): boolean {
    return (this.map.get(name)?.streak ?? 0) >= STUCK_AFTER;
  }
  json(): Record<string, unknown> {
    const out: Record<string, unknown> = {};
    for (const [name, a] of this.map) {
      out[name] = {
        last_trade_ts: a.lastTradeTs,
        last_failure: a.lastFailure,
        streak: a.streak,
        stuck: a.streak >= STUCK_AFTER,
        since: a.streak > 0 ? a.since : null,
      };
    }
    return out;
  }
}
