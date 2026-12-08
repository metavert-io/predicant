/**
 * The "Start here" checklist: what a first-time visitor can try, in order, and
 * which of it this wallet has already done. Steps tick from what the app
 * already reads (the wallet, its balances, its positions, its badges, the
 * markets it created); a step once done stays done in this browser, so
 * spending the faucet's money doesn't untick "get test money".
 *
 * Also the five-minute markets: SOL/USD price markets tagged `fast` that open
 * every few minutes and settle minutes after they close, so a visitor can
 * watch the program settle one during a single visit.
 */
import { isTrading } from "./marketlist";
import type { MarketView } from "./types";

export const FAST_TAG = "fast";

export const isFast = (m: Pick<MarketView, "tags">): boolean => (m.tags ?? []).includes(FAST_TAG);

/** A closed five-minute market counts as "settling now" for this long; one stuck longer (a missed reading) is no longer shown as such. */
export const SETTLING_FOR = 20 * 60;

export interface FastMarkets {
  /** The one to trade now: the fast market trading with the most time left. */
  trading: MarketView | null;
  /** Closed and waiting for its readings or its challenge window. */
  settling: MarketView[];
  /** The most recent one that settled YES or NO. */
  last: MarketView | null;
}

export function fastMarkets(list: readonly MarketView[] | null | undefined, now: number): FastMarkets {
  const fast = (list ?? []).filter(isFast);
  const trading = fast.filter((m) => isTrading(m, now)).sort((a, b) => b.close_ts - a.close_ts)[0] ?? null;
  const settling = fast.filter((m) => m.status !== "settled" && !isTrading(m, now) && m.opened !== false && m.close_ts <= now + 60 && m.close_ts > now - SETTLING_FOR).sort((a, b) => a.close_ts - b.close_ts);
  const last = fast.filter((m) => m.status === "settled" && (m.outcome === "yes" || m.outcome === "no")).sort((a, b) => b.close_ts - a.close_ts)[0] ?? null;
  return { trading, settling, last };
}

/** "4 min 05 s", "50 s"; "" once the time has passed. */
export function countdown(secs: number): string {
  if (secs <= 0) return "";
  const m = Math.floor(secs / 60);
  const s = Math.floor(secs % 60);
  return m > 0 ? `${m} min ${String(s).padStart(2, "0")} s` : `${s} s`;
}

export type StepId = "connect" | "fund" | "trade" | "settle" | "badge" | "create";
export type ExtraId = "agent" | "build";

export interface Step {
  id: StepId;
  title: string;
  /** One line under the title. */
  body: string;
  /** Where its link goes (the caller swaps in the current five-minute market for "trade"). */
  to: string;
  action: string;
}

export const STEPS: Step[] = [
  { id: "connect", title: "Connect a wallet", body: "Any Solana wallet works. You can browse everything without one; trading needs one.", to: "/", action: "Connect wallet" },
  { id: "fund", title: "Get test SOL and pUSDC", body: "Free devnet money from the faucet. Nothing here costs real money.", to: "/faucet", action: "Open the faucet" },
  { id: "trade", title: "Take a position in the five-minute market", body: "YES or NO on SOL's price a few minutes from now.", to: `/?tag=${FAST_TAG}`, action: "Open the market" },
  { id: "settle", title: "Watch the program settle it", body: "A few minutes after close the program settles it from Pyth's signed prices. Then redeem on your Portfolio.", to: "/portfolio", action: "Open your Portfolio" },
  { id: "badge", title: "Mint your first badge", body: "Your first filled order earns one. Badges are minted from what you did on-chain.", to: "/rewards", action: "Open Rewards" },
  { id: "create", title: "Create your own market", body: "A price, a game, the weather or a web page: you write the rule, the program enforces it.", to: "/create", action: "Create a market" },
];

export const EXTRAS: Array<{ id: ExtraId; title: string; to: string }> = [
  { id: "agent", title: "Give an agent a budget it can't exceed", to: "/agents" },
  { id: "build", title: "Connect an agent or your own code (MCP, API, CLI)", to: "/build" },
];

/** What the app knows about this visitor right now. */
export interface Facts {
  address: string | null;
  /** Lamports and pUSDC base units; null until read. */
  sol: number | null;
  cash: number | null;
  /** Markets this wallet has traded: [has a position or spent money, the market has settled]. */
  positions: ReadonlyArray<{ traded: boolean; settled: boolean }> | null;
  badgesOwned: number;
  createdMarket: boolean;
}

export type Done = Record<StepId, boolean>;

/** Which steps the facts show as done (before what the browser remembers). */
export function stepsFromFacts(f: Facts): Done {
  const connected = !!f.address;
  const traded = connected && (f.positions ?? []).some((p) => p.traded);
  return {
    connect: connected,
    fund: connected && (f.sol ?? 0) > 0 && (f.cash ?? 0) > 0,
    trade: traded,
    settle: connected && (f.positions ?? []).some((p) => p.traded && p.settled),
    badge: connected && f.badgesOwned > 0,
    create: connected && f.createdMarket,
  };
}

const KEY = (owner: string) => `predicant.onboarding.${owner}`;
const VISITED_KEY = "predicant.onboarding.visited";
const OPENED_KEY = "predicant.onboarding.opened";

type Store = Pick<Storage, "getItem" | "setItem">;
const store = (): Store | null => {
  try {
    return typeof localStorage === "undefined" ? null : localStorage;
  } catch {
    return null;
  }
};

function readList(key: string, s: Store | null = store()): string[] {
  try {
    const v = JSON.parse(s?.getItem(key) ?? "[]");
    return Array.isArray(v) ? v.filter((x) => typeof x === "string") : [];
  } catch {
    return [];
  }
}

function writeList(key: string, list: string[], s: Store | null = store()): void {
  try {
    s?.setItem(key, JSON.stringify(list));
  } catch {
    /* storage blocked: the step shows again next visit */
  }
}

/**
 * The facts' answer joined with what this browser remembers for the wallet, and
 * remembered again. "connect" is never remembered: it is true only while a
 * wallet is connected. With no wallet nothing is done.
 */
export function mergeDone(owner: string | null, now: Done, s: Store | null = store()): Done {
  if (!owner) return { connect: false, fund: false, trade: false, settle: false, badge: false, create: false };
  const kept = new Set(readList(KEY(owner), s));
  const out = { ...now };
  for (const st of STEPS) if (st.id !== "connect" && kept.has(st.id)) out[st.id] = true;
  const next = STEPS.filter((st) => st.id !== "connect" && out[st.id]).map((st) => st.id);
  if (next.length !== kept.size) writeList(KEY(owner), next, s);
  return out;
}

export const doneCount = (d: Done): number => STEPS.filter((s) => d[s.id]).length;

/** The first step not done yet (null when all are). */
export const nextStep = (d: Done): Step | null => STEPS.find((s) => !d[s.id]) ?? null;

export function visitedExtras(s: Store | null = store()): Set<string> {
  return new Set(readList(VISITED_KEY, s));
}

/** A page was opened: tick the extra whose page it is. */
export function markVisited(pathname: string, s: Store | null = store()): void {
  const e = EXTRAS.find((x) => x.to === pathname);
  if (!e) return;
  const v = visitedExtras(s);
  if (v.has(e.id)) return;
  writeList(VISITED_KEY, [...v, e.id], s);
}

/** Whether the visitor has ever opened the checklist in this browser (until then its button draws the eye). */
export function everOpened(s: Store | null = store()): boolean {
  return s?.getItem(OPENED_KEY) === "1";
}

export function markOpened(s: Store | null = store()): void {
  try {
    s?.setItem(OPENED_KEY, "1");
  } catch {
    /* storage blocked */
  }
}

const SESSION_KEY = "predicant.onboarding.shownThisSession";
const session = (): Store | null => {
  try {
    return typeof sessionStorage === "undefined" ? null : sessionStorage;
  } catch {
    return null;
  }
};

/**
 * Whether the checklist should open by itself now: once per browser session
 * (a new tab or window starts again), on the home page, on a screen with room
 * for it, while there are steps left. `shown` is this session's memory.
 */
export function shouldAutoOpen(o: { pathname: string; allDone: boolean; width: number }, s: Store | null = session()): boolean {
  if (o.pathname !== "/" || o.allDone || o.width < 640) return false;
  return s?.getItem(SESSION_KEY) !== "1";
}

export function markAutoOpened(s: Store | null = session()): void {
  try {
    s?.setItem(SESSION_KEY, "1");
  } catch {
    /* storage blocked: it opens again on the next load */
  }
}

/** After a wallet connects, steps tick as its balances and positions load: that isn't progress made just now. */
export const SETTLE_MS = 5_000;

/**
 * Whether a change in the number of steps done is the visitor finishing one
 * just now (the checklist then opens on the next step): same wallet, more
 * steps than before, steps still left, and not while the wallet's facts load.
 */
export function steppedForward(prev: { owner: string | null; count: number; since: number }, now: { owner: string | null; count: number; at: number; width: number }): boolean {
  if (!now.owner || now.owner !== prev.owner) return false;
  if (now.count <= prev.count || now.count >= STEPS.length) return false;
  if (now.at - prev.since < SETTLE_MS) return false;
  return now.width >= 640;
}

/** Ask the header's checklist to open (from the home page, the welcome dialog, the faucet page). */
export const OPEN_EVENT = "predicant:start-here";
export function openChecklist(): void {
  if (typeof window !== "undefined") window.dispatchEvent(new Event(OPEN_EVENT));
}
