/**
 * The order: check the unsigned transaction from `build_order`, sign it with the
 * agent's own key, send it through the gateway's relay and wait for it.
 *
 * Anyone can run a gateway, so the agent signs only what it asked for: one
 * Predicant place_order for the market, side and owner it requested, spending at
 * most its budget, plus Compute Budget and Associated Token Account instructions.
 */
import { Keypair, PublicKey, Transaction } from "@solana/web3.js";
import { readFileSync } from "node:fs";

export const PREDICANT_PROGRAM = "9eStGuv98oXBk3oLQv3SAJ5JacNh5ET5NVLAWtWUBhjy";
const COMPUTE_BUDGET = "ComputeBudget111111111111111111111111111111";
const ASSOCIATED_TOKEN = "ATokenGPvbdGVxr1b2hvZbsiqW5xWH25efTNsLJA8knL";
/** place_order's Anchor discriminator: sha256("global:place_order")[..8]. */
const PLACE_ORDER = Buffer.from([51, 194, 155, 175, 109, 130, 96, 106]);

export interface Expected {
  owner: string;
  market: string;
  side: "yes" | "no";
  /** The most the order's limit may be (budget less the placement fee). */
  maxLimit: number;
}

export interface CheckedOrder {
  shares: bigint;
  limit: bigint;
  feePayer: string;
}

/** Refuses anything but the order the agent asked for. Throws with the reason. */
export function checkOrder(base64: string, want: Expected): CheckedOrder {
  const tx = Transaction.from(Buffer.from(base64, "base64"));
  const orders = [];
  for (const ix of tx.instructions) {
    const program = ix.programId.toBase58();
    if (program === PREDICANT_PROGRAM) orders.push(ix);
    else if (program !== COMPUTE_BUDGET && program !== ASSOCIATED_TOKEN) throw new Error(`unexpected program ${program} in the transaction; not signing`);
  }
  if (orders.length !== 1) throw new Error(`expected one Predicant instruction, got ${orders.length}; not signing`);
  const ix = orders[0];
  const d = Buffer.from(ix.data);
  // data = discriminator ‖ batch_id u64 ‖ side u8 (1 yes, 2 no) ‖ is_buy u8 ‖ shares u64 ‖ limit u64
  if (d.length < 34 || !d.subarray(0, 8).equals(PLACE_ORDER)) throw new Error("the Predicant instruction is not place_order; not signing");
  const owner = ix.keys[0]?.pubkey.toBase58();
  const market = ix.keys[1]?.pubkey.toBase58();
  const side = d[16] === 1 ? "yes" : d[16] === 2 ? "no" : "?";
  const isBuy = d[17] === 1;
  const shares = d.readBigUInt64LE(18);
  const limit = d.readBigUInt64LE(26);
  if (owner !== want.owner) throw new Error(`the order is for owner ${owner}, not ${want.owner}; not signing`);
  if (market !== want.market) throw new Error(`the order is for market ${market}, not ${want.market}; not signing`);
  if (side !== want.side || !isBuy) throw new Error(`the order is not a buy of ${want.side.toUpperCase()}; not signing`);
  if (limit > BigInt(want.maxLimit)) throw new Error(`the order could spend ${limit}, more than ${want.maxLimit}; not signing`);
  const feePayer = tx.feePayer?.toBase58() ?? "";
  return { shares, limit, feePayer };
}

/** A Solana CLI keypair file (JSON array of 64 numbers). */
export function loadKeypair(path: string): Keypair {
  const arr = JSON.parse(readFileSync(path, "utf8")) as number[];
  if (!Array.isArray(arr) || arr.length !== 64) throw new Error(`${path} is not a Solana keypair file (a JSON array of 64 numbers)`);
  return Keypair.fromSecretKey(Uint8Array.from(arr));
}

/** Sign the unsigned transaction with the agent's key (which must be its fee payer). */
export function signOrder(base64: string, key: Keypair): string {
  const tx = Transaction.from(Buffer.from(base64, "base64"));
  if (!tx.feePayer?.equals(key.publicKey)) throw new Error(`the fee payer is ${tx.feePayer?.toBase58()}, not this agent's key`);
  tx.sign(key);
  return tx.serialize().toString("base64");
}

/** Send through the gateway's relay (POST /v1/tx/send) and wait until confirmed. */
export async function submit(gateway: string, signed: string, timeoutMs = 60_000): Promise<string> {
  const r = await fetch(`${gateway}/v1/tx/send`, { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify({ transaction: signed }) });
  const sent = (await r.json().catch(() => ({}))) as { signature?: string; error?: string };
  if (!r.ok || !sent.signature) throw new Error(`the relay refused the transaction (HTTP ${r.status}): ${String(sent.error ?? "").slice(0, 200)}`);
  const until = Date.now() + timeoutMs;
  while (Date.now() < until) {
    await new Promise((res) => setTimeout(res, 1500));
    const s = await fetch(`${gateway}/v1/tx/status`, { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify({ signatures: [sent.signature] }) });
    const st = ((await s.json().catch(() => ({}))) as { statuses?: ({ err?: unknown; confirmationStatus?: string } | null)[] }).statuses?.[0];
    if (st?.err) throw new Error(`the transaction failed on chain: ${JSON.stringify(st.err)}`);
    if (st?.confirmationStatus === "confirmed" || st?.confirmationStatus === "finalized") return sent.signature;
  }
  throw new Error(`not confirmed within ${timeoutMs / 1000} s: ${sent.signature}`);
}

export function isAddress(s: string): boolean {
  try {
    return new PublicKey(s).toBase58() === s;
  } catch {
    return false;
  }
}
