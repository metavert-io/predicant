/**
 * Plain-language warnings about a market's design: a port of the SDK's
 * `warnings::market_warnings` (crates/predicant-sdk/src/warnings.rs), so every
 * source (gateway, chain, demo) shows the same warnings. warning-vectors.json
 * is written by the Rust tests and checked against this port in warnings.test.ts.
 *
 * Warnings never change what the program does. The reference app uses them for
 * its market-selection policy (docs/MARKET-POLICY.md): markets with a serious
 * warning are listed only under "Show all".
 */
import { FEEDS } from "./constants";
import type { CheckJson, MarketView, WitnessView } from "./types";

export type Severity = "info" | "caution" | "serious";

export interface WarningView {
  code: string;
  severity: Severity;
  text: string;
}

export const SHORT_CHALLENGE_SLOTS = 3_000;
export const SHORT_GRACE_SECS = 3_600;
export const WIDE_CONF_BPS = 100;
export const LATE_READING_SECS = 300;
export const SHORT_TEXT_CHARS = 4;
export const HIGH_FEE_BPS = 500;
export const THIN_LIQUIDITY_UNITS = 10;

/** price::MIN_DAILY_VOLUME_USD */
export const MIN_DAILY_VOLUME_USD = 50_000_000;
/**
 * Dollar stablecoins this app knows (warnings::STABLECOINS): USDC and USDT on
 * mainnet, Circle's devnet USDC, and Predicant's devnet test USDC.
 */
export const STABLECOINS = [
  "EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v",
  "Es9vMFrzaCERmJfrF4H2FYD4KCoNkY11McCe8BenwNYB",
  "4zMMC9srt5Ri5X14GAgXhaHii3GnPAEERYPJgZJDncDU",
  "RD11Y2hL8rJNQVz4FcY7vcvJu2WPQQ4Q7hiJixJHKcv",
];
const DEFAULT_PUBKEY = "11111111111111111111111111111111";

const RANK: Record<Severity, number> = { serious: 0, caution: 1, info: 2 };

/** 3600 → "1 hour", 90 → "90 seconds" (render::fmt_duration). */
function fmtDuration(secs: number): string {
  const plural = (n: number, unit: string) => `${n} ${unit}${n === 1 ? "" : "s"}`;
  if (secs % 86_400 === 0 && secs >= 86_400) return plural(secs / 86_400, "day");
  if (secs % 3_600 === 0 && secs >= 3_600) return plural(secs / 3_600, "hour");
  if (secs % 60 === 0 && secs >= 60) return plural(secs / 60, "minute");
  return plural(secs, "second");
}

/** The host of a witness's endpoint URL, lowercased ("" when there is none). */
export function endpointHost(endpoint: string): string {
  const i = endpoint.indexOf("://");
  const rest = i >= 0 ? endpoint.slice(i + 3) : endpoint;
  const authority = rest.split(/[/?#]/)[0] ?? "";
  const afterAt = authority.split("@").pop() ?? "";
  return (afterAt.split(":")[0] ?? "").toLowerCase();
}

const same = (a: string, b: string) => a.toLowerCase() === b.toLowerCase();

/** Sizes of the groups of listed witnesses sharing an operator or an endpoint server (transitively). */
function controllerGroups(listed: string[], records: WitnessView[]): number[] {
  const found = listed.map((a) => records.find((w) => same(w.address, a))).filter((w): w is WitnessView => !!w);
  const parent = found.map((_, i) => i);
  const root = (x: number): number => {
    while (parent[x] !== x) {
      parent[x] = parent[parent[x]];
      x = parent[x];
    }
    return x;
  };
  for (let a = 0; a < found.length; a++) {
    for (let b = a + 1; b < found.length; b++) {
      const ha = endpointHost(found[a].endpoint);
      const sameServer = ha !== "" && ha === endpointHost(found[b].endpoint);
      if (found[a].operator === found[b].operator || sameServer) {
        const ra = root(a);
        const rb = root(b);
        if (ra !== rb) parent[rb] = ra;
      }
    }
  }
  const sizes = new Map<number, number>();
  found.forEach((_, i) => sizes.set(root(i), (sizes.get(root(i)) ?? 0) + 1));
  return [...sizes.values()];
}

export interface WarningContext {
  /** Registry records (null: not loaded, so the checks that need them are skipped). */
  witnesses?: WitnessView[] | null;
  /** Price of 1 SOL in whole collateral units (USD for a dollar stablecoin). */
  solPrice?: number | null;
}

/** Warnings for a market, most serious first. */
export function marketWarnings(m: MarketView, ctx: WarningContext = {}): WarningView[] {
  const out: WarningView[] = [];
  const add = (code: string, severity: Severity, text: string) => out.push({ code, severity, text });
  const r = m.rule;
  const records = ctx.witnesses ?? null;

  if (m.rule_kind === "question") {
    add("retired_question", "serious", "This kind of market is retired. Nothing decides it: after it closes it settles INVALID and every token pays half.");
  } else if (m.rule_kind === "token_balance") {
    add("controllable_outcome", "serious", "Whoever owns the watched account can move tokens in or out just before the reading, so they can choose the outcome.");
  } else if (m.rule_kind === "token_supply") {
    add("controllable_outcome", "serious", "Whoever controls this token can mint or burn it just before the reading, so they can choose the outcome.");
  } else if (m.rule_kind === "web_proof") {
    // A view without `sources` (older gateway) has one source: its url and check.
    const sources = (r.sources as Array<{ check: CheckJson }> | undefined)?.length ? (r.sources as Array<{ check: CheckJson }>) : r.check ? [{ check: r.check as CheckJson }] : [];
    if (sources.length === 1) {
      add(
        "single_source",
        "info",
        "It reads one source. If that source publishes something wrong, the witnesses will report it faithfully; a market that lists more sources can catch it.",
      );
    } else if (Number(r.sources_needed ?? sources.length) === 1) {
      add(
        "any_one_source",
        "info",
        `Any one of its ${sources.length} sources can show the result (another stands in if one is down); a listed source showing the opposite voids it.`,
      );
    }
    const listed = (r.witnesses as string[] | undefined) ?? [];
    const n = listed.length;
    const k = Number(r.threshold ?? 0);
    const f = Math.max(n - k, 0);
    if (n === 1) {
      add("single_witness", "serious", "One witness decides this market alone. If it is wrong, offline or dishonest, nothing can stop it.");
    } else if (f === 0) {
      add(
        "no_fault_tolerance",
        "serious",
        `All ${n} listed witnesses have to sign, so there is no room for a faulty one: any single witness can stall the market or void it (INVALID: nobody wins).`,
      );
    }
    if (records) {
      if (n > 1) {
        const biggest = Math.max(0, ...controllerGroups(listed, records));
        if (biggest >= k) {
          add("one_controller_decides", "serious", `${biggest} of the ${n} witnesses share one operator or one server, enough to settle this market on their own.`);
        } else if (f > 0 && biggest > f) {
          add(
            "one_controller_can_void",
            "caution",
            `${biggest} of the ${n} witnesses share one operator or one server. That is enough to void the market (INVALID: nobody wins) or stall it, though not to choose the outcome.`,
          );
        }
      }
      const rec = (a: string) => records.find((w) => same(w.address, a));
      const byCreator = listed.filter((a) => rec(a)?.operator === m.creator).length;
      if (byCreator > 0) {
        const serious = byCreator >= k;
        add(
          "creator_runs_witness",
          serious ? "serious" : "caution",
          `The market's creator runs ${byCreator} of its ${n} witnesses.${serious ? " That is enough to settle it on their own." : " A creator who also trades has a reason to sign a convenient result."}`,
        );
      }
      const slashed = listed.filter((a) => rec(a)?.slashed).length;
      if (slashed > 0) {
        add(
          "witness_slashed",
          "serious",
          `${slashed === 1 ? "A listed witness was" : `${slashed} listed witnesses were`} caught signing contradictory readings. Those readings no longer count, which leaves fewer witnesses to settle the market.`,
        );
      }
      const missing = listed.filter((a) => !rec(a)).length;
      if (missing > 0) {
        add(
          "witness_unregistered",
          "caution",
          `${missing === 1 ? "A listed witness is" : `${missing} listed witnesses are`} no longer registered, so fewer witnesses can sign for this market.`,
        );
      }
      if (ctx.solPrice != null) {
        const stakes = listed.map((a) => rec(a)?.stake ?? 0).sort((x, y) => x - y);
        const needed = stakes.slice(0, k).reduce((s, x) => s + x, 0);
        const stakeValue = (needed / 1e9) * ctx.solPrice;
        const exposure = Math.max(m.vault_balance ?? 0, m.subsidy) / Math.pow(10, m.collateral_decimals);
        if (stakeValue < exposure) {
          add(
            "small_witness_stake",
            "caution",
            "The witnesses needed to settle this market have staked less than the market holds. Stake is only lost for signing contradictory readings, so treat it as a small deterrent, not insurance.",
          );
        }
      }
    }
    // The first source that is read for words, if any (warnings::market_warnings).
    const check = sources.map((x) => x.check).find((c) => c?.type === "text_contains");
    const finalResult = r.mode === "final_result";
    const fromCreation = Number(r.observe_after ?? 0) === 0;
    if (check?.type === "text_contains") {
      add(
        "text_check",
        "caution",
        "It is decided by looking for words on a web page. Wording and layout change more often than data feeds, so a real result can be missed or misread.",
      );
      if ([...check.text].length < SHORT_TEXT_CHARS) {
        add("short_match_text", "caution", `The text it looks for ("${check.text}") is very short, so it could appear on the page by accident.`);
      }
      if (finalResult && fromCreation) {
        add(
          "no_observe_after",
          "caution",
          `Readings count from the moment the market opened, so it relies on "${check.marker}" appearing on the page only once the result is final.`,
        );
      }
    } else if (finalResult && fromCreation) {
      add(
        "no_observe_after",
        "info",
        'Readings count from the moment the market opened; it relies on the page\'s own "final" flag to tell a finished result from an unfinished one.',
      );
    }
    if (r.mode === "before_deadline") {
      add(
        "before_deadline",
        "caution",
        "It settles YES if the page shows the result at any moment before close, even briefly. A page that is edited, wrong for a while or changed back can still settle it YES, and a YES claim can't be challenged.",
      );
    }
    if (m.challenge_slots < SHORT_CHALLENGE_SLOTS) {
      const minutes = Math.floor(m.challenge_slots / 300);
      add(
        "short_challenge_window",
        "caution",
        `After evidence is posted there ${minutes === 0 ? "is less than a minute" : `are only about ${minutes} ${minutes === 1 ? "minute" : "minutes"}`} to contradict it, so witnesses who disagree have to act fast.`,
      );
    }
    const grace = Number(r.grace_secs ?? 0);
    if (grace < SHORT_GRACE_SECS) {
      add("short_grace", "info", `If the page can't be read for ${fmtDuration(grace)} after close, the market settles INVALID and nobody wins.`);
    }
  } else if (m.rule_kind === "pyth_price") {
    const panel = (r.witnesses as string[] | undefined) ?? [];
    const pn = panel.length;
    if (pn > 0 && Math.max(pn - Number(r.threshold ?? 0), 0) === 0) {
      add(
        "volume_check_no_tolerance",
        "caution",
        `The check that this token trades at least $${MIN_DAILY_VOLUME_USD / 1_000_000}M a day relied on ${pn === 1 ? "one witness" : `all ${pn} witnesses`} with no room for a faulty one.`,
      );
    }
    const feedId = String(r.feed_id ?? "").toLowerCase();
    if (!FEEDS.some((x) => x.feedIdHex === feedId)) {
      add(
        "unknown_feed",
        "caution",
        "It uses a price feed this app doesn't recognise. Check what it tracks and how widely that asset trades before relying on it.",
      );
    }
    const conf = Number(r.max_conf_bps ?? 0);
    if (conf > WIDE_CONF_BPS) {
      add(
        "wide_confidence",
        "caution",
        `It accepts a price reading whose uncertainty is as wide as ${Math.floor(conf / 100)}.${String(conf % 100).padStart(2, "0")}% of the price, so a fuzzy reading can decide a close call.`,
      );
    }
    const delay = Number(r.max_delay_secs ?? 0);
    if (delay > LATE_READING_SECS) {
      add("late_reading_allowed", "caution", `The deciding price can be one published up to ${fmtDuration(delay)} after close, not the price at the close itself.`);
    }
    add("price_single_moment", "info", "It is decided by one price reading at close. Heavy trading in the underlying asset around that moment can move it.");
  }

  if (m.collateral_mint && m.collateral_mint !== DEFAULT_PUBKEY && !STABLECOINS.includes(m.collateral_mint)) {
    add("collateral_not_stablecoin", "caution", "It is settled in a token this app doesn't know as a dollar stablecoin, so payouts can gain or lose value on their own.");
  }
  if (m.collateral_freezable === true) add("collateral_freezable", "info", FREEZABLE_TEXT);
  if (m.fee_bps >= HIGH_FEE_BPS) add("high_fee", "info", "Trading fees in this market are on the high side.");
  if (m.b < THIN_LIQUIDITY_UNITS * Math.pow(10, m.collateral_decimals)) add("thin_liquidity", "info", "Liquidity is thin, so even small orders move the price a lot.");

  return out.map((w, i) => [w, i] as const).sort((a, b) => RANK[a[0].severity] - RANK[b[0].severity] || a[1] - b[1]).map(([w]) => w);
}

/** The most serious level among the warnings (null when there are none). */
export function worst(ws: WarningView[]): Severity | null {
  if (ws.some((w) => w.severity === "serious")) return "serious";
  if (ws.some((w) => w.severity === "caution")) return "caution";
  return ws.length ? "info" : null;
}

/** The listing policy: a market with a serious warning is listed only under "Show all". */
export function listedByDefault(ws: WarningView[]): boolean {
  return worst(ws) !== "serious";
}

/** Text of the collateral_freezable warning (warnings::FREEZABLE_TEXT). */
export const FREEZABLE_TEXT =
  "The token this market is settled in has an issuer who can freeze accounts holding it. If they froze this market's accounts, payouts would stop until they unfroze them.";

/**
 * Whether a token mint account has a freeze authority: the COption tag at
 * bytes 46..50 of the classic SPL Token layout (Token-2022 shares the first
 * 82 bytes). Null when the data is missing or too short to be a mint.
 */
export function mintFreezeAuthority(data: Uint8Array | null | undefined): boolean | null {
  if (!data || data.length < 82) return null;
  return (data[46] | (data[47] << 8) | (data[48] << 16) | (data[49] << 24)) === 1;
}

/** SOL/USD from a feeds list, if present. */
export function solPriceFrom(feeds: Array<{ symbol: string; price: number }> | null | undefined): number | null {
  return feeds?.find((f) => f.symbol === "SOL/USD")?.price ?? null;
}
