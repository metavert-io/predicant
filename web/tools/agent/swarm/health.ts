// The swarm's health report, in the same shape as the Rust processes' (predicant-sdk's
// health module): its RPC calls by method, minute by minute for a day, refusals, and its
// last finished or failed tick. With PREDICANT_HEALTH_DIR set, it's written to
// <dir>/swarm.json every minute for the gateway's /v1/health/detail. Its `ops` object
// (docs/OPS.md) says what the agents did and what went wrong; `event()` appends the
// things worth a record to <dir>/swarm.events.jsonl, which the gateway takes into its
// event log.
import { appendFileSync, chmodSync, existsSync, mkdirSync, renameSync, statSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { Agents, Causes, Hourly, scrub } from "./ops";

interface Minute {
  ts: number;
  calls: Record<string, number>;
  limited: number;
}

const KEEP_MINUTES = 24 * 60;
const minutes: Minute[] = [];
const started = Math.floor(Date.now() / 1000);
let lastOk: number | null = null;
let lastErr: { ts: number; why: string } | null = null;

const now = () => Math.floor(Date.now() / 1000);

function bucket(): Minute {
  const t = now();
  const ts = t - (t % 60);
  let m = minutes[minutes.length - 1];
  if (!m || m.ts !== ts) {
    m = { ts, calls: {}, limited: 0 };
    minutes.push(m);
    while (minutes.length > KEEP_MINUTES || minutes[0].ts <= ts - KEEP_MINUTES * 60) minutes.shift();
  }
  return m;
}

export function recordCall(method: string): void {
  const m = bucket();
  m.calls[method] = (m.calls[method] ?? 0) + 1;
}

export function recordLimited(): void {
  bucket().limited += 1;
}

export function tickOk(): void {
  lastOk = now();
}

export function tickFailed(why: string): void {
  lastErr = { ts: now(), why: scrub(why) };
}

/** The `ops` object's shape version (docs/OPS.md), the same as the Rust processes'. */
export const OPS_VERSION = 1;

/** What the swarm did and what went wrong, by hour, by cause and by agent. */
export const ops = {
  hours: new Hourly(),
  lastOk: {} as Record<string, number>,
  failures: new Causes(),
  agents: new Agents(),
};

/** Count one `key` in `group` this hour (sent, failed, skipped...). */
export function count(group: string, key: string, at = now()): void {
  ops.hours.add(group, key, at);
}

/** `action` went through: counted under `sent`, and its last success is now. */
export function done(action: string, at = now()): void {
  ops.hours.add("sent", action, at);
  ops.lastOk[action] = at;
}

/** `action` failed with `cause`: counted under `failed` and grouped by cause with the message (scrubbed) as its example. */
export function failed(action: string, cause: string, market: string | null, msg: string, at = now()): void {
  ops.hours.add("failed", action, at);
  ops.failures.record(cause, action, market, msg, at);
}

export function opsJson(at = now()) {
  return {
    v: OPS_VERSION,
    hours: ops.hours.json(),
    last_ok: ops.lastOk,
    failures: ops.failures.json(at),
    stuck: Object.entries(ops.agents.json())
      .filter(([, a]) => (a as { stuck: boolean }).stuck)
      .map(([key, a]) => {
        const x = a as { streak: number; since: number | null; last_failure: { ts: number; cause: string; msg: string; market: string | null } | null };
        return { key, cause: x.last_failure?.cause ?? null, streak: x.streak, since: x.since, last_ts: x.last_failure?.ts ?? null, example: x.last_failure?.msg ?? null, market: x.last_failure?.market ?? null, action: "order" };
      })
      .sort((a, b) => b.streak - a.streak),
    agents: ops.agents.json(),
  };
}

export function report(name: string) {
  return {
    name,
    pubkey: null,
    started_ts: started,
    updated_ts: now(),
    last_ok_ts: lastOk,
    last_error_ts: lastErr?.ts ?? null,
    last_error: lastErr?.why ?? null,
    rpc: minutes.filter((m) => Object.keys(m.calls).length > 0 || m.limited > 0),
    ops: opsJson(),
  };
}

// ------------------------------------------------------------------ events

export type Level = "info" | "warn" | "error";

/** The same event (kind, market and message, numbers aside) is written at most once in this many seconds. */
export const EVENT_REPEAT_SECS = 600;
/** An events file past this size is moved to `<name>.events.jsonl.1`. */
export const MAX_EVENTS_BYTES = 4 << 20;
const RECENT_KEYS = 512;

let eventsTo: { dir: string; name: string } | null = null;
const recent = new Map<string, { at: number; held: number }>();

/** The JSON line for an event, or null if the same one was written lately (exported for tests). */
export function eventLine(at: number, kind: string, level: Level, msg: string, market?: string | null, data?: Record<string, unknown> | null): string | null {
  const key = `${kind}|${market ?? ""}|${msg}`.replace(/[0-9]/g, "").slice(0, 400);
  const prev = recent.get(key);
  if (prev && at - prev.at < EVENT_REPEAT_SECS) {
    prev.held += 1;
    return null;
  }
  recent.set(key, { at, held: 0 });
  if (recent.size > RECENT_KEYS) {
    for (const [k, v] of recent) if (at - v.at >= EVENT_REPEAT_SECS) recent.delete(k);
    if (recent.size > RECENT_KEYS) recent.clear();
  }
  const d = prev?.held ? { ...(data ?? {}), repeats: prev.held } : data;
  const v: Record<string, unknown> = { ts: at, kind: kind.slice(0, 64), level, msg: scrub(msg) };
  if (market) v.market = market.slice(0, 64);
  if (d && Object.keys(d).length) v.data = d;
  return JSON.stringify(v);
}

/** Append a line to <dir>/<name>.events.jsonl (created mode 666 so the gateway, another user, can truncate it). */
export function appendEvent(dir: string, name: string, line: string): void {
  const path = join(dir, `${name}.events.jsonl`);
  let existed = existsSync(path);
  if (existed && statSync(path).size > MAX_EVENTS_BYTES) {
    renameSync(path, join(dir, `${name}.events.jsonl.1`));
    existed = false;
  }
  appendFileSync(path, `${line}\n`);
  if (!existed) chmodSync(path, 0o666);
}

/**
 * Record an event worth keeping (an order failure, a stuck agent, the treasury
 * running low): one JSON line in $PREDICANT_HEALTH_DIR/swarm.events.jsonl. Does
 * nothing before startWriter; repeats within EVENT_REPEAT_SECS are held back and counted.
 */
export function event(kind: string, level: Level, msg: string, market?: string | null, data?: Record<string, unknown> | null): void {
  if (!eventsTo) return;
  const line = eventLine(now(), kind, level, msg, market, data);
  if (!line) return;
  try {
    appendEvent(eventsTo.dir, eventsTo.name, line);
  } catch (e) {
    console.error(`event not written: ${e instanceof Error ? e.message : String(e)}`);
  }
}

/** A fetch for web3.js's Connection that counts each JSON-RPC call (and each 429). */
/** Whether an RPC address is on this machine (the gateway's localhost endpoint). */
export function isLocalUrl(url: string): boolean {
  return /^[a-z]+:\/\/(127\.0\.0\.1|localhost|\[::1\])([:/]|$)/i.test(url);
}

/** An RPC address's WebSocket address: https → wss, http → ws. */
export function wsUrlOf(url: string): string {
  return url.replace(/^https:/i, "wss:").replace(/^http:/i, "ws:");
}

/**
 * fetch() that counts each JSON-RPC call. Calls to the gateway's localhost
 * endpoint (`local`) are counted as `local:<method>`, which costs nothing here:
 * the gateway answers them from memory or counts what it passes on.
 */
export function countingFetch(inner: typeof fetch = fetch, local = false): typeof fetch {
  return (async (input: Parameters<typeof fetch>[0], init?: Parameters<typeof fetch>[1]) => {
    try {
      const body = typeof init?.body === "string" ? (JSON.parse(init.body) as unknown) : null;
      const calls = Array.isArray(body) ? body : body ? [body] : [];
      for (const c of calls) {
        const m = typeof (c as { method?: unknown }).method === "string" ? (c as { method: string }).method : "?";
        recordCall(local ? `local:${m}` : m);
      }
    } catch {
      recordCall("?");
    }
    const res = await inner(input, init);
    if (res.status === 429) recordLimited();
    return res;
  }) as typeof fetch;
}

/** Writes the report now and every minute, when PREDICANT_HEALTH_DIR is set. */
export function startWriter(name: string, dir = process.env.PREDICANT_HEALTH_DIR): void {
  if (!dir || name.includes("/") || name.includes("..")) return;
  eventsTo = { dir, name };
  const write = () => {
    try {
      mkdirSync(dir, { recursive: true });
      const tmp = join(dir, `.${name}.json.tmp`);
      writeFileSync(tmp, JSON.stringify(report(name)));
      renameSync(tmp, join(dir, `${name}.json`));
    } catch (e) {
      console.error(`health report not written: ${e instanceof Error ? e.message : String(e)}`);
    }
  };
  write();
  setInterval(write, 60_000).unref();
}
