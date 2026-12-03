/**
 * Asking witnesses for signed readings from the browser (the same exchange as
 * crates/predicant-sdk/src/attest.rs): POST {endpoint}/attest with the URL and
 * check, then rebuild the statement and recover who signed it. Nothing a
 * witness says about itself is trusted: a reading counts only when its
 * signature recovers to the address it was asked as.
 */
import { hexToBytes, MAX_EXTRACTED_BYTES, statementDigest, STATEMENT_VERSION } from "./eventspec";
import type { PriceReading } from "./price";
import type { CheckJson, WitnessView } from "./types";
import { recoverAddress } from "./webproof";

export interface Gathered {
  readings: PriceReading[];
  /** Witnesses that couldn't be asked or didn't answer, with why. */
  errors: Array<{ witness: string; error: string }>;
}

/** Ask one witness (at its base URL) to fetch `url` and apply `check`; checks the signature against `address`. */
export async function askWitness(endpoint: string, address: string, url: string, check: CheckJson, timeoutMs = 45_000): Promise<PriceReading> {
  const ctl = new AbortController();
  const timer = setTimeout(() => ctl.abort(), timeoutMs);
  let res: Response;
  try {
    res = await fetch(`${endpoint.replace(/\/+$/, "")}/attest`, {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ url, check }),
      signal: ctl.signal,
    });
  } catch (e) {
    throw new Error(ctl.signal.aborted ? "no answer in time" : `couldn't reach it (${e instanceof Error ? e.message : String(e)})`);
  } finally {
    clearTimeout(timer);
  }
  const body = (await res.json().catch(() => null)) as Record<string, unknown> | null;
  if (!res.ok || !body) throw new Error(String((body?.error as string | undefined) ?? `HTTP ${res.status}`));
  const st = (body.statement ?? {}) as Record<string, unknown>;
  if (Number(st.version) !== STATEMENT_VERSION) throw new Error(`statement version ${String(st.version)}`);
  const extracted = String(st.extracted ?? "");
  if (new TextEncoder().encode(extracted).length > MAX_EXTRACTED_BYTES) throw new Error("extracted value too long");
  const reading: PriceReading = {
    witness: address,
    result: Number(st.result),
    extracted,
    fetchedAt: Number(st.fetched_at),
    httpStatus: Number(st.http_status),
    contentSha256: String(st.content_sha256 ?? ""),
    signature: String(body.signature ?? "").replace(/^0x/i, ""),
    reason: String(body.reason ?? ""),
  };
  if (!Number.isSafeInteger(reading.fetchedAt) || !Number.isInteger(reading.httpStatus) || !/^[0-9a-f]{64}$/i.test(reading.contentSha256)) throw new Error("malformed statement");
  if (!/^[0-9a-f]{130}$/i.test(reading.signature)) throw new Error("bad signature");
  const digest = statementDigest({ url, check, fetchedAt: reading.fetchedAt, httpStatus: reading.httpStatus, contentSha256: reading.contentSha256, extracted, result: reading.result });
  const signer = recoverAddress(digest, hexToBytes(reading.signature));
  if (!signer) throw new Error("signature doesn't verify");
  if (signer.toLowerCase() !== address.toLowerCase()) throw new Error(`answered as a different witness ${signer}`);
  return reading;
}

/** Ask every listed witness at its registered endpoint, in parallel. */
export async function gather(listed: string[], registry: WitnessView[], url: string, check: CheckJson): Promise<Gathered> {
  const out: Gathered = { readings: [], errors: [] };
  const asks: Array<Promise<void>> = [];
  for (const address of listed) {
    const w = registry.find((x) => x.address.toLowerCase() === address.toLowerCase());
    if (!w) {
      out.errors.push({ witness: address, error: "not registered" });
      continue;
    }
    if (w.slashed || !w.endpoint) {
      out.errors.push({ witness: address, error: "slashed or withdrawn" });
      continue;
    }
    asks.push(
      askWitness(w.endpoint, address, url, check).then(
        (r) => void out.readings.push(r),
        (e) => void out.errors.push({ witness: address, error: e instanceof Error ? e.message : String(e) }),
      ),
    );
  }
  await Promise.all(asks);
  // Keep the listing order (the program reads signers in sighting order; any order works).
  out.readings.sort((a, b) => listed.indexOf(a.witness) - listed.indexOf(b.witness));
  return out;
}

/** The witnesses' answers in words, for an error message. */
export function gatheredLines(g: Gathered): string {
  const names = ["unknown", "holds", "does not hold", "unreadable", "fetch failed"];
  return [
    ...g.readings.map((r) => `${r.witness.slice(0, 10)}…: ${names[r.result] ?? "?"} ${r.extracted}${r.reason ? ` (${r.reason})` : ""}`),
    ...g.errors.map((e) => `${e.witness.slice(0, 10)}…: ${e.error}`),
  ].join("; ");
}
