/**
 * Borsh encoding of the program's EventSpec, and the event id
 * sha256(borsh(EventSpec)). Matches programs/predicant/src/state.rs:
 *
 *   EventSpec { version: u8, rule: Rule, close_ts: i64 }
 *   Rule (borsh enum: u8 variant index, then fields)
 *     0 PythPrice    { feed_id: [u8;32], cmp: Cmp, threshold: i64, expo: i32, max_conf_bps: u16, max_delay_secs: u32 }
 *     1 TokenSupply  { mint: Pubkey, cmp: Cmp, threshold: u64 }
 *     2 TokenBalance { account: Pubkey, cmp: Cmp, threshold: u64 }
 *     3 Question     { text: String, source: String, proposal_bond: u64 }
 *   Cmp: Gte = 0, Gt = 1, Lte = 2, Lt = 3
 *   String: u32 little-endian byte length, then UTF-8 bytes
 */
import { sha256 } from "@noble/hashes/sha2";
import { PublicKey } from "@solana/web3.js";

export type Cmp = "gte" | "gt" | "lte" | "lt";
export const CMP_INDEX: Record<Cmp, number> = { gte: 0, gt: 1, lte: 2, lt: 3 };
export const CMP_BY_INDEX: Cmp[] = ["gte", "gt", "lte", "lt"];

export type RuleSpec =
  | { kind: "pyth_price"; feedId: string; cmp: Cmp; threshold: bigint; expo: number; maxConfBps: number; maxDelaySecs: number }
  | { kind: "token_supply"; mint: string; cmp: Cmp; threshold: bigint }
  | { kind: "token_balance"; account: string; cmp: Cmp; threshold: bigint }
  | { kind: "question"; text: string; source: string; proposalBond: bigint };

export interface EventSpec {
  version: 1;
  rule: RuleSpec;
  closeTs: number;
}

class Writer {
  private parts: number[] = [];
  u8(v: number) {
    this.parts.push(v & 0xff);
  }
  bytes(b: Uint8Array) {
    for (const x of b) this.parts.push(x);
  }
  int(v: bigint, bytes: number, signed: boolean) {
    const bits = BigInt(bytes * 8);
    const min = signed ? -(1n << (bits - 1n)) : 0n;
    const max = signed ? (1n << (bits - 1n)) - 1n : (1n << bits) - 1n;
    if (v < min || v > max) throw new RangeError(`value ${v} does not fit in ${signed ? "i" : "u"}${bytes * 8}`);
    let x = v < 0n ? (1n << bits) + v : v;
    for (let i = 0; i < bytes; i++) {
      this.parts.push(Number(x & 0xffn));
      x >>= 8n;
    }
  }
  string(s: string) {
    const b = new TextEncoder().encode(s);
    this.int(BigInt(b.length), 4, false);
    this.bytes(b);
  }
  done(): Uint8Array {
    return Uint8Array.from(this.parts);
  }
}

export function hexToBytes(hex: string): Uint8Array {
  const h = hex.startsWith("0x") ? hex.slice(2) : hex;
  if (h.length % 2 !== 0 || /[^0-9a-f]/i.test(h)) throw new Error("not hex");
  const out = new Uint8Array(h.length / 2);
  for (let i = 0; i < out.length; i++) out[i] = parseInt(h.slice(i * 2, i * 2 + 2), 16);
  return out;
}

export function bytesToHex(b: Uint8Array): string {
  return Array.from(b, (x) => x.toString(16).padStart(2, "0")).join("");
}

export function encodeRule(w: Writer, r: RuleSpec): void {
  switch (r.kind) {
    case "pyth_price": {
      const id = hexToBytes(r.feedId);
      if (id.length !== 32) throw new Error("feed id must be 32 bytes");
      w.u8(0);
      w.bytes(id);
      w.u8(CMP_INDEX[r.cmp]);
      w.int(r.threshold, 8, true);
      w.int(BigInt(r.expo), 4, true);
      w.int(BigInt(r.maxConfBps), 2, false);
      w.int(BigInt(r.maxDelaySecs), 4, false);
      return;
    }
    case "token_supply":
      w.u8(1);
      w.bytes(new PublicKey(r.mint).toBytes());
      w.u8(CMP_INDEX[r.cmp]);
      w.int(r.threshold, 8, false);
      return;
    case "token_balance":
      w.u8(2);
      w.bytes(new PublicKey(r.account).toBytes());
      w.u8(CMP_INDEX[r.cmp]);
      w.int(r.threshold, 8, false);
      return;
    case "question":
      w.u8(3);
      w.string(r.text);
      w.string(r.source);
      w.int(r.proposalBond, 8, false);
      return;
  }
}

export function encodeEventSpec(spec: EventSpec): Uint8Array {
  const w = new Writer();
  w.u8(spec.version);
  encodeRule(w, spec.rule);
  w.int(BigInt(spec.closeTs), 8, true);
  return w.done();
}

export function eventId(spec: EventSpec): Uint8Array {
  return sha256(encodeEventSpec(spec));
}

export function eventIdHex(spec: EventSpec): string {
  return bytesToHex(eventId(spec));
}

/** Byte length of a UTF-8 string (the program limits question text to 280 bytes, source to 96). */
export function utf8Length(s: string): number {
  return new TextEncoder().encode(s).length;
}

/** Vote commitment for question markets: sha256(choice || salt || voter). */
export function voteCommitment(choice: number, salt: Uint8Array, voter: PublicKey): Uint8Array {
  const buf = new Uint8Array(65);
  buf[0] = choice;
  buf.set(salt, 1);
  buf.set(voter.toBytes(), 33);
  return sha256(buf);
}
