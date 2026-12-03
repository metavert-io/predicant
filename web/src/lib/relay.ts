/**
 * The gateway's transaction relay: a fresh blockhash (GET /v1/blockhash), send
 * a signed transaction (POST /v1/tx/send) and read signature statuses (POST
 * /v1/tx/status), through the gateway's own RPC connection, so the browser
 * isn't rate-limited by the public RPC. send.ts decides when to fall back to
 * the RPC directly; this file only says what went wrong.
 */

/** One signature's status, as Solana's getSignatureStatuses gives it. */
export interface RelayStatus {
  slot?: number;
  confirmations?: number | null;
  err: unknown;
  confirmationStatus: "processed" | "confirmed" | "finalized" | null;
}

/**
 * Why the relay didn't do it:
 * - missing: an older gateway without the endpoint (404/405); use the RPC.
 * - unreachable: no answer, a timeout, busy (429) or a server error; use the RPC.
 * - declined: 422, it won't carry this transaction (a program outside its allow-list,
 *   lookup tables); send this one through the RPC.
 * - refused: 400, the transaction itself is wrong (unsigned, too large); no fallback.
 * - rejected: 502 with a message, the RPC rejected it (e.g. simulation failed); no fallback.
 */
export type RelayFailure = "missing" | "unreachable" | "declined" | "refused" | "rejected";

export class RelayError extends Error {
  constructor(
    message: string,
    readonly kind: RelayFailure,
    readonly status = 0,
  ) {
    super(message);
    this.name = "RelayError";
  }
  /** The RPC may do it instead. */
  get fallsBack(): boolean {
    return this.kind === "missing" || this.kind === "unreachable" || this.kind === "declined";
  }
}

export interface Relay {
  /** False for a while after the gateway showed it has no relay (404), so nobody keeps asking. */
  available(): boolean;
  blockhash(): Promise<{ blockhash: string; lastValidBlockHeight: number }>;
  /** The transaction in wire format; returns its signature. */
  send(wire: Uint8Array): Promise<string>;
  statuses(signatures: string[]): Promise<Array<RelayStatus | null>>;
}

/** How long a 404 keeps the relay switched off (a gateway can be upgraded in place). */
export const MISSING_FOR_MS = 10 * 60_000;
/** Most signatures /v1/tx/status takes at once. */
export const STATUS_MAX = 32;

function base64(bytes: Uint8Array): string {
  let s = "";
  for (let i = 0; i < bytes.length; i += 0x8000) s += String.fromCharCode(...bytes.subarray(i, i + 0x8000));
  return btoa(s);
}

type ConfirmationName = RelayStatus["confirmationStatus"];

/** A status in either spelling (Solana's camelCase, or snake_case). */
export function normalizeStatus(x: unknown): RelayStatus | null {
  if (!x || typeof x !== "object") return null;
  const o = x as Record<string, unknown>;
  const level = (o.confirmationStatus ?? o.confirmation_status ?? null) as ConfirmationName;
  return {
    slot: typeof o.slot === "number" ? o.slot : undefined,
    confirmations: (o.confirmations as number | null | undefined) ?? null,
    err: o.err ?? null,
    confirmationStatus: level === "processed" || level === "confirmed" || level === "finalized" ? level : null,
  };
}

export function gatewayRelay(base: string, fetchFn: typeof fetch = (...a) => fetch(...a), now: () => number = Date.now): Relay {
  let missingUntil = 0;

  async function call<T>(path: string, init: RequestInit, timeoutMs: number): Promise<T> {
    const ctrl = new AbortController();
    const timer = setTimeout(() => ctrl.abort(), timeoutMs);
    let res: Response;
    try {
      res = await fetchFn(`${base}${path}`, { ...init, signal: ctrl.signal, headers: { "content-type": "application/json", ...(init.headers ?? {}) } });
    } catch {
      throw new RelayError("The gateway did not answer.", "unreachable");
    } finally {
      clearTimeout(timer);
    }
    const text = await res.text().catch(() => "");
    let body: unknown;
    try {
      body = text ? JSON.parse(text) : undefined;
    } catch {
      body = undefined;
    }
    if (res.ok) return body as T;
    const said = (body as { error?: unknown } | undefined)?.error;
    const msg = typeof said === "string" && said.trim() ? said.trim() : `HTTP ${res.status}`;
    if (res.status === 404 || res.status === 405) {
      missingUntil = now() + MISSING_FOR_MS;
      throw new RelayError(msg, "missing", res.status);
    }
    if (res.status === 422) throw new RelayError(msg, "declined", res.status);
    if (res.status === 400) throw new RelayError(msg, "refused", res.status);
    // The relay's own 502 carries the RPC's message; a proxy's 502 (gateway down) doesn't.
    if (res.status === 502 && typeof said === "string") throw new RelayError(msg, "rejected", res.status);
    throw new RelayError(msg, "unreachable", res.status);
  }

  return {
    available: () => now() >= missingUntil,
    async blockhash() {
      const r = await call<{ blockhash?: string; last_valid_block_height?: number }>("/v1/blockhash", {}, 5000);
      if (!r?.blockhash || typeof r.last_valid_block_height !== "number") throw new RelayError("The gateway sent no blockhash.", "unreachable");
      return { blockhash: r.blockhash, lastValidBlockHeight: r.last_valid_block_height };
    },
    async send(wire) {
      const r = await call<{ signature?: string }>("/v1/tx/send", { method: "POST", body: JSON.stringify({ transaction: base64(wire) }) }, 30_000);
      if (!r?.signature) throw new RelayError("The gateway sent no signature.", "unreachable");
      return r.signature;
    },
    async statuses(signatures) {
      const out: Array<RelayStatus | null> = [];
      for (let i = 0; i < signatures.length; i += STATUS_MAX) {
        const part = signatures.slice(i, i + STATUS_MAX);
        const r = await call<{ statuses?: unknown[] }>("/v1/tx/status", { method: "POST", body: JSON.stringify({ signatures: part }) }, 5000);
        if (!Array.isArray(r?.statuses)) throw new RelayError("The gateway sent no statuses.", "unreachable");
        out.push(...part.map((_, j) => normalizeStatus(r.statuses![j])));
      }
      return out;
    },
  };
}
