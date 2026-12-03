// The swarm's health report, in the same shape as the Rust processes' (predicant-sdk's
// health module): its RPC calls by method, minute by minute for a day, refusals, and its
// last finished or failed tick. With PREDICANT_HEALTH_DIR set, it's written to
// <dir>/swarm.json every minute for the gateway's /v1/health/detail.
import { mkdirSync, renameSync, writeFileSync } from "node:fs";
import { join } from "node:path";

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
  lastErr = { ts: now(), why: why.slice(0, 300) };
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
  };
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
