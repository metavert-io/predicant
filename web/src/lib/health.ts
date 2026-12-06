// GET /v1/health/detail: the hosted deployment's health (crates/predicant-gateway/src/health.rs;
// docs/API.md "Monitoring", docs/OPS.md for each process's `ops`). An older gateway leaves the
// newer sections out, so `normalize` fills what the page needs and every newer section is optional.

/** "info": a note, nothing to act on (a live-test market's late deadline, the free fallback RPC refusing calls). */
export type Level = "critical" | "warning" | "info";

export interface Issue {
  level: Level;
  area: string;
  /** What kind of problem (snake_case); missing from older gateways. */
  kind?: string;
  text: string;
  market?: string | null;
  /** Stable while the problem lasts. */
  id?: string;
}

export interface Window {
  calls: number;
  credits: number;
  /** Calls the paid provider refused. */
  limited: number;
  /** Calls the free fallback endpoint refused (counted apart; missing from older gateways). */
  fallback_limited?: number;
}

export interface ProcessRpc {
  name: string;
  last_hour: Window;
  last_24h: Window;
  by_method: { method: string; calls: number; credits: number }[];
}

export interface ProcessStatus {
  name: string;
  pubkey: string | null;
  started_ts: number;
  updated_ts: number;
  reporting: boolean;
  last_ok_ts: number | null;
  last_error_ts: number | null;
  last_error: string | null;
  /** The process's own `ops` object (docs/OPS.md), verbatim; null or missing when it writes none. */
  ops?: unknown;
}

/** One of the deadline watchdog's findings. */
export interface Finding {
  kind: string;
  level: Level;
  market: string;
  title: string;
  text: string;
  detail?: Record<string, unknown> | null;
}

export interface Deadlines {
  checked_ts: number;
  price_readings: Finding[];
  web_evidence: Finding[];
  batches_overdue: Finding[];
  undelivered: Finding[];
  unsettled: Finding[];
}

export interface Overdue {
  address: string;
  title: string;
  close_ts: number;
  late_secs: number;
  invalid_possible: boolean;
}

export interface MissingReading {
  address: string;
  title: string;
  close_ts: number | null;
  /** Which readings are missing: 0 = at close, 1 = +30 s, 2 = +60 s. */
  missing: number[];
  /** From then on anyone can settle the market INVALID. */
  invalid_from: number | null;
  /** Created by a live end-to-end test's wallet: shown as a note. */
  test_market?: boolean;
}

export interface Feed {
  live: boolean;
  live_since_ts: number | null;
  connects: number;
  reconnects: number;
  drops_last_hour: number;
  drops_last_24h: number;
  last_message_age_secs: number | null;
  polling_secs: number;
  down_for_secs: number | null;
  history_checks: number;
  missed_last_hour: number;
  missed_last_24h: number;
  missed_total: number;
}

export interface Runway {
  burn_sol_per_day: number | null;
  days_left: number | null;
  measured_hours: number;
  topped_up_sol: number;
}

export interface WalletRow {
  label: string;
  address: string;
  sol: number | null;
  low_sol: number;
  runway: Runway | null;
}

export interface MoneyFailure {
  market: string;
  title: string;
  check: string;
  level: Level;
  expected: string;
  found: string;
  text: string;
}

export interface MoneyChecks {
  checked_ts: number | null;
  registry_pass: number;
  markets_checked: number;
  markets_unchecked: number;
  checks_total: number;
  pending: number;
  failures: MoneyFailure[];
}

export interface Deploy {
  commit: string | null;
  version: string | null;
  started_ts: number | null;
  uptime_secs: number | null;
  history: string | null;
  replayed_transactions: number | null;
  startup_secs: number | null;
}

export interface ClientErrors {
  last_hour: number;
  last_24h: number;
  by_action: { action: string; phase: string; count: number }[];
  by_error: { error: string; count: number }[];
}

export interface EventCounts {
  last_hour: Record<string, number>;
  last_24h: Record<string, number>;
  by_kind_24h: Record<string, number>;
  not_stored_over_cap: number;
}

export interface LogCounts {
  processes: { name: string; lines_last_hour: number; warn_last_hour: number; error_last_hour: number; lines_24h: number; warn_24h: number; error_24h: number }[];
  stored_bytes_today: number;
  daily_cap_bytes: number;
  keep_days: number | null;
}

export interface HealthDetail {
  now: number;
  ok: boolean;
  issues: Issue[];
  rpc: {
    plan: { name: string | null; credits_month: number } | null;
    last_hour: Window;
    last_24h: Window;
    measured_secs: number;
    projected_month_credits: number;
    series: { ts: number; credits: number }[];
    by_process: ProcessRpc[];
    pricing: string;
  };
  processes: ProcessStatus[];
  chain: { slot: number; indexed_slot: number; lag_slots: number; chain_ts: number };
  markets: { overdue: Overdue[]; missing_readings: MissingReading[] | null };
  wallets: WalletRow[];
  reports_configured: boolean;
  // Newer gateways only: null when absent.
  deadlines: Deadlines | null;
  feed: Feed | null;
  money_checks: MoneyChecks | null;
  deploy: Deploy | null;
  client_errors: ClientErrors | null;
  events: EventCounts | null;
  logs: LogCounts | null;
  snapshots: { kept_in_memory: number; last_hour: number | null; stored: boolean } | null;
}

// ---------------------------------------------------------------- reading untrusted JSON safely

type Obj = Record<string, unknown>;
export const isObj = (v: unknown): v is Obj => typeof v === "object" && v !== null && !Array.isArray(v);
const obj = (v: unknown): Obj => (isObj(v) ? v : {});
const arr = (v: unknown): unknown[] => (Array.isArray(v) ? v : []);
export const num = (v: unknown, d = 0): number => (typeof v === "number" && Number.isFinite(v) ? v : d);
export const numOr = (v: unknown): number | null => (typeof v === "number" && Number.isFinite(v) ? v : null);
export const str = (v: unknown, d = ""): string => (typeof v === "string" ? v : d);
const strOr = (v: unknown): string | null => (typeof v === "string" && v ? v : null);
const level = (v: unknown): Level => (v === "critical" ? "critical" : v === "info" ? "info" : "warning");
const counts = (v: unknown): Record<string, number> => Object.fromEntries(Object.entries(obj(v)).filter(([, n]) => typeof n === "number")) as Record<string, number>;

const windowOf = (v: unknown): Window => {
  const o = obj(v);
  return { calls: num(o.calls), credits: num(o.credits), limited: num(o.limited), fallback_limited: num(o.fallback_limited) };
};

const finding = (v: unknown): Finding => {
  const o = obj(v);
  return { kind: str(o.kind), level: level(o.level), market: str(o.market), title: str(o.title), text: str(o.text), detail: isObj(o.detail) ? o.detail : null };
};

/** The detail answer in the shape the page reads, whatever the gateway's age: missing parts become empty or null. */
export function normalize(raw: unknown): HealthDetail {
  const d = obj(raw);
  const rpc = obj(d.rpc);
  const plan = obj(rpc.plan);
  const chain = obj(d.chain);
  const markets = obj(d.markets);
  const dl = isObj(d.deadlines) ? d.deadlines : null;
  const feed = isObj(d.feed) ? d.feed : null;
  const money = isObj(d.money_checks) ? d.money_checks : null;
  const deploy = isObj(d.deploy) ? d.deploy : null;
  const ce = isObj(d.client_errors) ? d.client_errors : null;
  const ev = isObj(d.events) ? d.events : null;
  const logs = isObj(d.logs) ? d.logs : null;
  const snaps = isObj(d.snapshots) ? d.snapshots : null;
  const now = num(d.now, Math.floor(Date.now() / 1000));
  return {
    now,
    ok: d.ok !== false,
    issues: arr(d.issues)
      .filter(isObj)
      .map((i) => ({ level: level(i.level), area: str(i.area), kind: strOr(i.kind) ?? undefined, text: str(i.text), market: strOr(i.market), id: strOr(i.id) ?? undefined })),
    rpc: {
      plan: isObj(rpc.plan) && num(plan.credits_month) > 0 ? { name: strOr(plan.name), credits_month: num(plan.credits_month) } : null,
      last_hour: windowOf(rpc.last_hour),
      last_24h: windowOf(rpc.last_24h),
      measured_secs: num(rpc.measured_secs),
      projected_month_credits: num(rpc.projected_month_credits),
      series: arr(rpc.series)
        .filter(isObj)
        .map((p) => ({ ts: num(p.ts), credits: num(p.credits) })),
      by_process: arr(rpc.by_process)
        .filter(isObj)
        .map((p) => ({
          name: str(p.name, "?"),
          last_hour: windowOf(p.last_hour),
          last_24h: windowOf(p.last_24h),
          by_method: arr(p.by_method)
            .filter(isObj)
            .map((m) => ({ method: str(m.method), calls: num(m.calls), credits: num(m.credits) })),
        })),
      pricing: str(rpc.pricing),
    },
    processes: arr(d.processes)
      .filter(isObj)
      .map((p) => ({
        name: str(p.name, "?"),
        pubkey: strOr(p.pubkey),
        started_ts: num(p.started_ts, now),
        updated_ts: num(p.updated_ts, now),
        reporting: p.reporting !== false,
        last_ok_ts: numOr(p.last_ok_ts),
        last_error_ts: numOr(p.last_error_ts),
        last_error: strOr(p.last_error),
        ops: isObj(p.ops) ? p.ops : null,
      })),
    chain: { slot: num(chain.slot), indexed_slot: num(chain.indexed_slot), lag_slots: num(chain.lag_slots), chain_ts: num(chain.chain_ts) },
    markets: {
      overdue: arr(markets.overdue)
        .filter(isObj)
        .map((m) => ({ address: str(m.address), title: str(m.title), close_ts: num(m.close_ts), late_secs: num(m.late_secs), invalid_possible: m.invalid_possible === true })),
      missing_readings: Array.isArray(markets.missing_readings)
        ? markets.missing_readings.filter(isObj).map((m) => ({
            address: str(m.address),
            title: str(m.title),
            close_ts: numOr(m.close_ts),
            missing: Array.isArray(m.missing) ? m.missing.filter((x): x is number => typeof x === "number") : typeof m.missing === "number" ? [m.missing] : [],
            invalid_from: numOr(m.invalid_from),
            test_market: m.test_market === true,
          }))
        : null,
    },
    wallets: arr(d.wallets)
      .filter(isObj)
      .map((w) => {
        const r = isObj(w.runway) ? w.runway : null;
        return {
          label: str(w.label, "wallet"),
          address: str(w.address),
          sol: numOr(w.sol),
          low_sol: num(w.low_sol),
          runway: r ? { burn_sol_per_day: numOr(r.burn_sol_per_day), days_left: numOr(r.days_left), measured_hours: num(r.measured_hours), topped_up_sol: num(r.topped_up_sol) } : null,
        };
      }),
    reports_configured: d.reports_configured === true,
    deadlines: dl
      ? {
          checked_ts: num(dl.checked_ts, now),
          price_readings: arr(dl.price_readings).map(finding),
          web_evidence: arr(dl.web_evidence).map(finding),
          batches_overdue: arr(dl.batches_overdue).map(finding),
          undelivered: arr(dl.undelivered).map(finding),
          unsettled: arr(dl.unsettled).map(finding),
        }
      : null,
    feed: feed
      ? {
          live: feed.live === true,
          live_since_ts: numOr(feed.live_since_ts),
          connects: num(feed.connects),
          reconnects: num(feed.reconnects),
          drops_last_hour: num(feed.drops_last_hour),
          drops_last_24h: num(feed.drops_last_24h),
          last_message_age_secs: numOr(feed.last_message_age_secs),
          polling_secs: num(feed.polling_secs),
          down_for_secs: numOr(feed.down_for_secs),
          history_checks: num(feed.history_checks),
          missed_last_hour: num(feed.missed_last_hour),
          missed_last_24h: num(feed.missed_last_24h),
          missed_total: num(feed.missed_total),
        }
      : null,
    money_checks: money
      ? {
          checked_ts: numOr(money.checked_ts) || null,
          registry_pass: num(money.registry_pass),
          markets_checked: num(money.markets_checked),
          markets_unchecked: num(money.markets_unchecked),
          checks_total: num(money.checks_total),
          pending: num(money.pending),
          failures: arr(money.failures)
            .filter(isObj)
            .map((f) => ({ market: str(f.market), title: str(f.title), check: str(f.check), level: level(f.level), expected: str(f.expected), found: str(f.found), text: str(f.text) })),
        }
      : null,
    deploy: deploy
      ? {
          commit: strOr(deploy.commit),
          version: strOr(deploy.version),
          started_ts: numOr(deploy.started_ts),
          uptime_secs: numOr(deploy.uptime_secs),
          history: strOr(deploy.history),
          replayed_transactions: numOr(deploy.replayed_transactions),
          startup_secs: numOr(deploy.startup_secs),
        }
      : null,
    client_errors: ce
      ? {
          last_hour: num(ce.last_hour),
          last_24h: num(ce.last_24h),
          by_action: arr(ce.by_action)
            .filter(isObj)
            .map((a) => ({ action: str(a.action, "other"), phase: str(a.phase, "send"), count: num(a.count) })),
          by_error: arr(ce.by_error)
            .filter(isObj)
            .map((e) => ({ error: str(e.error), count: num(e.count) })),
        }
      : null,
    events: ev ? { last_hour: counts(ev.last_hour), last_24h: counts(ev.last_24h), by_kind_24h: counts(ev.by_kind_24h), not_stored_over_cap: num(ev.not_stored_over_cap) } : null,
    logs: logs
      ? {
          processes: arr(logs.processes)
            .filter(isObj)
            .map((p) => ({
              name: str(p.name, "?"),
              lines_last_hour: num(p.lines_last_hour),
              warn_last_hour: num(p.warn_last_hour),
              error_last_hour: num(p.error_last_hour),
              lines_24h: num(p.lines_24h),
              warn_24h: num(p.warn_24h),
              error_24h: num(p.error_24h),
            })),
          stored_bytes_today: num(logs.stored_bytes_today),
          daily_cap_bytes: num(logs.daily_cap_bytes),
          keep_days: numOr(logs.keep_days),
        }
      : null,
    snapshots: snaps ? { kept_in_memory: num(snaps.kept_in_memory), last_hour: numOr(snaps.last_hour), stored: snaps.stored === true } : null,
  };
}

// ---------------------------------------------------------------- history and events

export interface HistoryHour {
  hour: number;
  credits: number;
  calls: number;
  by_process: Record<string, { calls: number; credits: number }>;
  critical: number;
  warning: number;
}

/** GET /v1/health/history: one row per stored hour, oldest first. */
export function normalizeHistory(raw: unknown): { range: string; now: number; stored: boolean; hours: HistoryHour[] } {
  const d = obj(raw);
  return {
    range: str(d.range, "24h"),
    now: num(d.now, Math.floor(Date.now() / 1000)),
    stored: d.stored === true,
    hours: arr(d.snapshots)
      .filter(isObj)
      .map((s) => {
        const rpc = obj(s.rpc);
        const issues = obj(s.issues);
        const by: Record<string, { calls: number; credits: number }> = {};
        for (const [name, p] of Object.entries(obj(rpc.by_process))) by[name] = { calls: num(obj(p).calls), credits: num(obj(p).credits) };
        return { hour: num(s.hour), credits: num(rpc.credits), calls: num(rpc.calls), by_process: by, critical: num(issues.critical), warning: num(issues.warning) };
      })
      .filter((h) => h.hour > 0)
      .sort((a, b) => a.hour - b.hour),
  };
}

export interface OpsEvent {
  ts: number;
  kind: string;
  level: "info" | "warn" | "error";
  msg: string;
  market: string | null;
  /** The market's title, from gateways that send it. */
  market_title: string | null;
  source: string;
}

/** GET /v1/ops/events: newest first. */
export function normalizeEvents(raw: unknown): OpsEvent[] {
  return arr(obj(raw).events)
    .filter(isObj)
    .map((e) => ({
      ts: num(e.ts),
      kind: str(e.kind, "event"),
      level: e.level === "error" ? ("error" as const) : e.level === "warn" ? ("warn" as const) : ("info" as const),
      msg: str(e.msg),
      market: strOr(e.market),
      market_title: strOr(e.market_title),
      source: str(e.source),
    }));
}

// ---------------------------------------------------------------- the processes' `ops` objects

export interface OpsFailure {
  cause: string;
  hour: number;
  day: number;
  last_ts: number | null;
  example: string;
  action: string | null;
  market: string | null;
}

export interface OpsStuck {
  key: string;
  cause: string;
  streak: number;
  since: number | null;
  last_ts: number | null;
  example: string;
  market: string | null;
  action: string | null;
}

/** A group of hourly counts (`sent`, `failed`, `refused`...) summed over the hours the process kept (the last day). */
export function sumGroup(ops: unknown, group: string): Record<string, number> {
  const out: Record<string, number> = {};
  for (const h of arr(obj(ops).hours)) {
    for (const [k, n] of Object.entries(obj(obj(h)[group]))) if (typeof n === "number") out[k] = (out[k] ?? 0) + n;
  }
  return out;
}

/** Failures by cause, the most in the last day first. */
export function failuresOf(ops: unknown): OpsFailure[] {
  return Object.entries(obj(obj(ops).failures))
    .map(([cause, f]) => {
      const o = obj(f);
      return { cause, hour: num(o.hour), day: num(o.day), last_ts: numOr(o.last_ts), example: str(o.example), action: strOr(o.action), market: strOr(o.market) };
    })
    .sort((a, b) => b.day - a.day || b.hour - a.hour);
}

/** Things failing the same way three times or more in a row, longest streak first. */
export function stuckOf(ops: unknown): OpsStuck[] {
  return arr(obj(ops).stuck)
    .filter(isObj)
    .map((s) => ({ key: str(s.key), cause: str(s.cause), streak: num(s.streak), since: numOr(s.since), last_ts: numOr(s.last_ts), example: str(s.example), market: strOr(s.market), action: strOr(s.action) }))
    .sort((a, b) => b.streak - a.streak);
}

export const lastOkOf = (ops: unknown): Record<string, number> => counts(obj(ops).last_ok);
/** A process's own section of its `ops` (keeper `witnesses`, witness `sources`, swarm `agents`...). */
export const section = (ops: unknown, name: string): Obj => obj(obj(ops)[name]);
export const sectionList = (ops: unknown, name: string): Obj[] => arr(obj(ops)[name]).filter(isObj);

export interface Agent {
  name: string;
  last_trade_ts: number | null;
  last_failure: { ts: number | null; cause: string; msg: string; market: string | null } | null;
  streak: number;
  stuck: boolean;
  since: number | null;
}

/** The swarm's agents: stuck ones first, then the longest failure streak, then by name. */
export function agentsOf(ops: unknown): Agent[] {
  return Object.entries(section(ops, "agents"))
    .map(([name, a]) => {
      const o = obj(a);
      const f = isObj(o.last_failure) ? o.last_failure : null;
      return {
        name,
        last_trade_ts: numOr(o.last_trade_ts),
        last_failure: f ? { ts: numOr(f.ts), cause: str(f.cause), msg: str(f.msg), market: strOr(f.market) } : null,
        streak: num(o.streak),
        stuck: o.stuck === true,
        since: numOr(o.since),
      };
    })
    .sort((a, b) => Number(b.stuck) - Number(a.stuck) || b.streak - a.streak || a.name.localeCompare(b.name));
}

// ---------------------------------------------------------------- where each issue belongs

export type Tab = "markets" | "bots" | "witnesses" | "chain" | "rpc" | "wallets" | "faucet" | "events";

/** The section of the page an issue belongs to, by its kind (newer gateways) or its area (older ones). */
export function tabOf(i: Pick<Issue, "kind" | "area">): Tab {
  const k = i.kind ?? "";
  if (/^(price_|web_|batch_|orders_|market_|money_)/.test(k)) return "markets";
  if (k.startsWith("process_")) return "bots";
  if (k.startsWith("rpc_")) return "rpc";
  if (k.startsWith("wallet_")) return "wallets";
  if (k.startsWith("feed_") || k === "index_lag" || k === "logs_over_cap") return "chain";
  if (k === "client_errors") return "events";
  if (k.startsWith("witness_") || k.startsWith("source_")) return "witnesses";
  switch (i.area) {
    case "markets":
    case "batches":
    case "money":
      return "markets";
    case "rpc":
      return "rpc";
    case "wallets":
      return "wallets";
    case "chain":
    case "feed":
    case "logs":
      return "chain";
    case "web":
      return "events";
    case "witnesses":
      return "witnesses";
    default:
      return "bots";
  }
}

const RANK: Record<Level, number> = { critical: 0, warning: 1, info: 2 };

/** Critical first, then warnings, then notes; within a level, the order the gateway gave. */
export function sortIssues(issues: Issue[]): Issue[] {
  return issues
    .map((i, n) => [i, n] as const)
    .sort((a, b) => RANK[a[0].level] - RANK[b[0].level] || a[1] - b[1])
    .map(([i]) => i);
}

// ---------------------------------------------------------------- words

/** "42 s", "7 min", "3.2 h", "2 days". */
export function ago(secs: number): string {
  const s = Math.max(0, Math.round(secs));
  if (s < 90) return `${s} s`;
  if (s < 5400) return `${Math.round(s / 60)} min`;
  if (s < 172_800) return `${(s / 3600).toFixed(1)} h`;
  return `${Math.round(s / 86_400)} days`;
}

/** 1234 -> "1,234"; 2_500_000 -> "2.5M"; 48_000 -> "48k". */
export function count(n: number): string {
  if (n >= 1_000_000) return `${(n / 1_000_000).toFixed(n >= 10_000_000 ? 0 : 1)}M`;
  if (n >= 100_000) return `${Math.round(n / 1000)}k`;
  return n.toLocaleString("en-US");
}

/** The 24 hours before `now` in 10-minute buckets (missing ones are 0), oldest first. */
export function buckets(series: { ts: number; credits: number }[], now: number): { ts: number; credits: number }[] {
  const end = now - (now % 600);
  const by = new Map(series.map((p) => [p.ts, p.credits]));
  const out: { ts: number; credits: number }[] = [];
  for (let ts = end - 143 * 600; ts <= end; ts += 600) out.push({ ts, credits: by.get(ts) ?? 0 });
  return out;
}

/**
 * History hours on a fixed grid ending at the current hour: hourly for a day or a week, daily
 * for 30 days. A slot with no snapshot is null (left blank on the chart, never drawn as zero).
 */
export function historySlots(hours: HistoryHour[], range: "24h" | "7d" | "30d", now: number): { ts: number; secs: number; credits: number | null }[] {
  const secs = range === "30d" ? 86_400 : 3600;
  const n = range === "24h" ? 24 : range === "7d" ? 168 : 30;
  const end = now - (now % secs);
  const out: { ts: number; secs: number; credits: number | null }[] = [];
  for (let i = n - 1; i >= 0; i--) out.push({ ts: end - i * secs, secs, credits: null });
  const first = out[0].ts;
  for (const h of hours) {
    const i = Math.floor((h.hour - first) / secs);
    if (i < 0 || i >= out.length) continue;
    out[i].credits = (out[i].credits ?? 0) + h.credits;
  }
  return out;
}

/** Plain names for the reporting processes. */
export const PROCESS_NAMES: Record<string, string> = {
  gateway: "Gateway index",
  keeper: "Keeper",
  "market-maker": "Market maker",
  seeder: "Price-market seeder",
  witness: "Witness",
  swarm: "Agent swarm",
  warp: "WARP route",
};

export const processName = (name: string): string => PROCESS_NAMES[name] ?? name.charAt(0).toUpperCase() + name.slice(1).replace(/[-_]/g, " ");

/** The bots' actions (docs/OPS.md, `hours` groups). */
const ACTION_NAMES: Record<string, string> = {
  clear: "Clear batches",
  deliver: "Deliver orders",
  close_batch: "Close batches",
  reading: "Post price readings",
  settle: "Settle markets",
  observe: "Read on-chain values",
  web_evidence: "Post web evidence",
  challenge: "Challenge claims",
  pay_witness: "Pay witnesses",
  read_market: "Read a market",
  ask_witnesses: "Ask witnesses",
  pass: "A whole pass",
  order: "Place orders",
  upkeep: "Wallet chores",
  tidy: "Tidy up",
  tick: "A whole round",
  create_market: "Create markets",
  open_market: "Open markets",
  tag_market: "Tag markets",
  claim: "Deliver orders",
  redeem: "Redeem",
  sets: "Pairs",
  faucet: "Faucet",
  badge: "Badges",
  evidence: "Post evidence",
  mandate: "Agent budgets",
  withdraw: "Withdraw",
  other: "Other",
};

/** Why the keeper wouldn't send, why the market maker passed a market over, why a witness refused. */
const REASON_NAMES: Record<string, string> = {
  unprofitable: "Not worth the fee",
  pays_others_rent: "Would pay someone else's rent",
  over_budget: "Over its SOL budget",
  creator_not_listed: "Creator not on its list",
  other_collateral: "Another collateral",
  order_fee_too_high: "Order fee too high",
  trading_fee_too_high: "Trading fee too high",
  price_too_old: "Price too old",
  closing: "Closing soon",
  no_price: "No price yet",
  price_uncertain: "Price too uncertain",
  own_order_pending: "Its own order still pending",
  no_edge: "No edge",
  fees_eat_edge: "Fees eat the edge",
  exposure_cap: "At its exposure cap",
  busy: "Busy",
  host_busy: "Source busy",
  clock: "Clock check",
  refused_url: "Page not allowed",
  check_failed: "Check failed",
  too_many_from_caller: "Too many from one caller",
  too_many_for_url: "Too many for one page",
  holds: "Holds",
  does_not_hold: "Does not hold",
  malformed: "Unreadable",
  fetch_failed: "Fetch failed",
  direct: "Direct",
  fallback: "Fallback route",
  chain: "On-chain work",
  web: "Witnesses",
  helped: "Traded a quiet market",
  left_alone: "Left a quiet market alone",
  exists: "Already there",
  near_existing: "One close to it exists",
  lopsided: "Price already past the level",
  daily_limit: "Daily limit reached",
  recent_pass: "Made some less than an hour ago",
  low_sol: "At its SOL floor",
  low_collateral: "Collateral running low",
  stale_price: "Price feed stale",
};

/** Common failure causes (docs/OPS.md, Causes). Program error names stay as they are. */
const CAUSE_NAMES: Record<string, string> = {
  blockhash_not_found: "Blockhash not found",
  blockhash_expired: "Blockhash expired",
  insufficient_funds: "Not enough funds",
  insufficient_funds_for_rent: "Not enough for rent",
  fee_payer_empty: "Fee payer has no SOL",
  rate_limited: "RPC rate limit",
  not_confirmed: "Not confirmed in time",
  already_processed: "Already processed",
  tx_too_large: "Transaction too large",
  node_unhealthy: "RPC node unhealthy",
  simulation_failed: "Simulation failed",
  timeout: "Timed out",
  transport: "Network error",
  rpc_decode: "Unreadable RPC answer",
  sign: "Signing failed",
  tx_failed: "Failed on chain",
  other: "Other",
  mandate_budget: "Budget used up",
  mandate_expired: "Budget expired",
  mandate_not_approved: "Budget not approved",
  mandate_program: "Budget program error",
  no_mandate: "No budget",
  no_wallet: "No wallet",
  order_too_small: "Order too small",
  budget_below_fee: "Budget below the fee",
  no_fill: "No fill",
  gateway: "Gateway tools failed",
};

const sentence = (k: string) => {
  const s = k.replace(/_/g, " ");
  return s.charAt(0).toUpperCase() + s.slice(1);
};
export const actionName = (k: string): string => ACTION_NAMES[k] ?? sentence(k);
export const reasonName = (k: string): string => REASON_NAMES[k] ?? sentence(k);
/** A cause in words; a program error name (CamelCase) is kept as the program spells it. */
export const causeName = (k: string): string => CAUSE_NAMES[k] ?? (/^[A-Z][A-Za-z0-9]+$/.test(k) ? k : /^rpc_error_/.test(k) ? `RPC error ${k.slice(10)}` : sentence(k));
export const eventKindName = (k: string): string => sentence(k);

/** "abcd…wxyz" */
export const short = (a: string): string => (a.length > 12 ? `${a.slice(0, 4)}…${a.slice(-4)}` : a);
