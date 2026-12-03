/**
 * Borsh encoding of the program's EventSpec and WebStatement, the event id
 * sha256(borsh(EventSpec)) and a witness statement's digest
 * keccak256("predicant-witness-statement-v2" ‖ borsh(WebStatement)), with
 * statement version 2 and `extracted` at most 64 bytes.
 * Matches programs/predicant/src/state.rs:
 *
 *   EventSpec { version: u8, rule: Rule, close_ts: i64 }
 *   Rule (borsh enum: u8 variant index, then fields)
 *     0 PythPrice    { feed_id: [u8;32], expo: i32, mint: Pubkey, test: PriceTest, max_conf_bps: u16,
 *                      max_delay_secs: u32, witnesses: Vec<[u8;20]>, threshold: u8 }
 *     1 TokenSupply  { mint: Pubkey, cmp: Cmp, threshold: u64 }
 *     2 TokenBalance { account: Pubkey, cmp: Cmp, threshold: u64 }
 *     3 Question     (retired: no new ones can be created)
 *     4 WebProof     { sources: Vec<SourceSpec { url: String, check: WebCheck }> (1-3), sources_needed: u8,
 *                      witnesses: Vec<[u8;20]>, threshold: u8, max_age_secs: u32, grace_secs: u32,
 *                      mode: WebMode, observe_after: i64 }
 *   WebCheck: 0 TextContains { text, marker: String, visible, case_insensitive: bool }
 *             1 Json { guard: Option<JsonGuard { select, value: String }>, select: JsonSelect, test: JsonTest }
 *   JsonSelect: 0 Pointer { pointer }  1 Find { array, key, key_value, field }
 *   PriceTest:  0 Level { cmp: Cmp, level: i64 }  1 Move { bps: i32 }  2 Range { low: i64, high: i64 }
 *   JsonTest:   0 Equals { value }     1 Floor { cmp: Cmp, value: i64 }
 *               2 Number { cmp: Cmp, value: i64, decimals: u8, allow_string: bool }
 *   WebMode: FinalResult = 0, BeforeDeadline = 1
 *   Cmp: Gte = 0, Gt = 1, Lte = 2, Lt = 3, Eq = 4, Ne = 5
 *   String: u32 little-endian byte length, then UTF-8 bytes; Vec: u32 length, then items
 */
import { sha256 } from "@noble/hashes/sha2";
import { keccak_256 } from "@noble/hashes/sha3";
import { PublicKey } from "@solana/web3.js";
import type { CheckJson, CmpName, PriceTestJson, SelectJson, TestJson, WebMode } from "./types";

export type Cmp = CmpName;
export const CMP_INDEX: Record<Cmp, number> = { gte: 0, gt: 1, lte: 2, lt: 3, eq: 4, ne: 5 };
export const CMP_BY_INDEX: Cmp[] = ["gte", "gt", "lte", "lt", "eq", "ne"];
export const MODE_INDEX: Record<WebMode, number> = { final_result: 0, before_deadline: 1 };

/** One public source a web market reads (state::SourceSpec): where, and what is checked there. */
export interface SourceSpec {
  url: string;
  check: CheckJson;
}

export interface WebRuleSpec {
  kind: "web_proof";
  /** 1 to 3 sources, each with its own check. */
  sources: SourceSpec[];
  /** How many listed sources must each show the claimed result: 1 = any one, sources.length = every one. */
  sourcesNeeded: number;
  /** 0x-prefixed 20-byte witness addresses. */
  witnesses: string[];
  threshold: number;
  maxAgeSecs: number;
  graceSecs: number;
  mode: WebMode;
  /** Unix seconds: readings fetched before this never count (0 = from creation). */
  observeAfter: number;
}

/** What a price market asks about the closing price (state::PriceTest); prices are integers in the feed's exponent. */
export type PriceTestSpec = { type: "level"; cmp: Cmp; level: bigint } | { type: "move"; bps: number } | { type: "range"; low: bigint; high: bigint };

export interface PythRuleSpec {
  kind: "pyth_price";
  feedId: string;
  expo: number;
  /** The token on Solana the market names (base58 mint). */
  mint: string;
  test: PriceTestSpec;
  maxConfBps: number;
  maxDelaySecs: number;
  /** 0x-prefixed witness addresses that check volume and price before opening. */
  witnesses: string[];
  threshold: number;
}

export type RuleSpec =
  | PythRuleSpec
  | { kind: "token_supply"; mint: string; cmp: Cmp; threshold: bigint }
  | { kind: "token_balance"; account: string; cmp: Cmp; threshold: bigint }
  | WebRuleSpec;

export interface EventSpec {
  version: 1;
  rule: RuleSpec;
  closeTs: number;
}

export class Writer {
  private parts: number[] = [];
  u8(v: number) {
    if (!Number.isInteger(v) || v < 0 || v > 255) throw new RangeError(`value ${v} does not fit in u8`);
    this.parts.push(v);
  }
  bool(v: boolean) {
    this.parts.push(v ? 1 : 0);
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
  const h = hex.startsWith("0x") || hex.startsWith("0X") ? hex.slice(2) : hex;
  if (h.length % 2 !== 0 || /[^0-9a-f]/i.test(h)) throw new Error("not hex");
  const out = new Uint8Array(h.length / 2);
  for (let i = 0; i < out.length; i++) out[i] = parseInt(h.slice(i * 2, i * 2 + 2), 16);
  return out;
}

export function bytesToHex(b: Uint8Array): string {
  return Array.from(b, (x) => x.toString(16).padStart(2, "0")).join("");
}

/** A witness address ("0x" + 40 hex) as its 20 bytes. */
export function addressBytes(a: string): Uint8Array {
  const b = hexToBytes(a.trim());
  if (b.length !== 20) throw new Error("a witness address is 20 bytes (40 hex characters)");
  return b;
}

function encodeSelect(w: Writer, s: SelectJson): void {
  if (s.type === "pointer") {
    w.u8(0);
    w.string(s.pointer);
    return;
  }
  w.u8(1);
  w.string(s.array);
  w.string(s.key);
  w.string(s.key_value);
  w.string(s.field);
}

function encodeTest(w: Writer, t: TestJson): void {
  if (t.type === "equals") {
    w.u8(0);
    w.string(t.value);
    return;
  }
  if (t.type === "floor") {
    w.u8(1);
    w.u8(CMP_INDEX[t.cmp]);
    w.int(BigInt(t.value), 8, true);
    return;
  }
  w.u8(2);
  w.u8(CMP_INDEX[t.cmp]);
  w.int(BigInt(t.value), 8, true);
  w.u8(t.decimals);
  w.bool(t.allow_string);
}

export function encodeCheck(w: Writer, c: CheckJson): void {
  if (c.type === "text_contains") {
    w.u8(0);
    w.string(c.text);
    w.string(c.marker);
    w.bool(c.visible);
    w.bool(c.case_insensitive);
    return;
  }
  w.u8(1);
  if (c.guard) {
    w.u8(1);
    encodeSelect(w, c.guard.select);
    w.string(c.guard.equals);
  } else w.u8(0);
  encodeSelect(w, c.select);
  encodeTest(w, c.test);
}

export function encodePriceTest(w: Writer, t: PriceTestSpec): void {
  switch (t.type) {
    case "level":
      w.u8(0);
      w.u8(CMP_INDEX[t.cmp]);
      w.int(t.level, 8, true);
      return;
    case "move":
      w.u8(1);
      w.int(BigInt(t.bps), 4, true);
      return;
    case "range":
      w.u8(2);
      w.int(t.low, 8, true);
      w.int(t.high, 8, true);
      return;
  }
}

/** A price test as the market view shows it (view::price_test_json): prices as integer text in the feed's exponent. */
export function priceTestJson(t: PriceTestSpec): PriceTestJson {
  switch (t.type) {
    case "level":
      return { type: "level", cmp: t.cmp, level: t.level.toString() };
    case "move":
      return { type: "move", bps: t.bps };
    case "range":
      return { type: "range", low: t.low.toString(), high: t.high.toString() };
  }
}

export function encodeRule(w: Writer, r: RuleSpec): void {
  switch (r.kind) {
    case "pyth_price": {
      const id = hexToBytes(r.feedId);
      if (id.length !== 32) throw new Error("feed id must be 32 bytes");
      w.u8(0);
      w.bytes(id);
      w.int(BigInt(r.expo), 4, true);
      w.bytes(new PublicKey(r.mint).toBytes());
      encodePriceTest(w, r.test);
      w.int(BigInt(r.maxConfBps), 2, false);
      w.int(BigInt(r.maxDelaySecs), 4, false);
      w.int(BigInt(r.witnesses.length), 4, false);
      for (const a of r.witnesses) w.bytes(addressBytes(a));
      w.u8(r.threshold);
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
    case "web_proof":
      w.u8(4);
      w.int(BigInt(r.sources.length), 4, false);
      for (const src of r.sources) {
        w.string(src.url);
        encodeCheck(w, src.check);
      }
      w.u8(r.sourcesNeeded);
      w.int(BigInt(r.witnesses.length), 4, false);
      for (const a of r.witnesses) w.bytes(addressBytes(a));
      w.u8(r.threshold);
      w.int(BigInt(r.maxAgeSecs), 4, false);
      w.int(BigInt(r.graceSecs), 4, false);
      w.u8(MODE_INDEX[r.mode]);
      w.int(BigInt(r.observeAfter), 8, true);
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

/** Byte length of a UTF-8 string (the program limits strings in bytes). */
export function utf8Length(s: string): number {
  return new TextEncoder().encode(s).length;
}

// ---------------------------------------------------------------- witness statements

/** What a witness signs (state::WebStatement): the exact request, what it found and when. */
export interface WebStatement {
  url: string;
  check: CheckJson;
  fetchedAt: number;
  httpStatus: number;
  /** SHA-256 of the response body, hex. */
  contentSha256: string;
  extracted: string;
  /** web_result: 1 holds, 2 does not hold, 3 malformed, 4 fetch failed. */
  result: number;
}

export const STATEMENT_DOMAIN = new TextEncoder().encode("predicant-witness-statement-v2");
/** The statement version the program rebuilds and checks. */
export const STATEMENT_VERSION = 2;
/** state::Sighting.extracted / WebStatement.extracted: at most 64 bytes. */
export const MAX_EXTRACTED_BYTES = 64;

export function encodeStatement(s: WebStatement): Uint8Array {
  const w = new Writer();
  w.u8(STATEMENT_VERSION);
  w.string(s.url);
  encodeCheck(w, s.check);
  w.int(BigInt(s.fetchedAt), 8, true);
  w.int(BigInt(s.httpStatus), 2, false);
  const h = hexToBytes(s.contentSha256);
  if (h.length !== 32) throw new Error("content_sha256 is 32 bytes");
  w.bytes(h);
  w.string(s.extracted);
  w.u8(s.result);
  return w.done();
}

/** keccak256(domain ‖ borsh(statement)): the 32 bytes a witness signs. */
export function statementDigest(s: WebStatement): Uint8Array {
  const body = encodeStatement(s);
  const buf = new Uint8Array(STATEMENT_DOMAIN.length + body.length);
  buf.set(STATEMENT_DOMAIN, 0);
  buf.set(body, STATEMENT_DOMAIN.length);
  return keccak_256(buf);
}
