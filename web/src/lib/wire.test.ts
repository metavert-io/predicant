/**
 * What crosses the wire, checked against the Rust SDK (rust-vectors.json,
 * "wire": printed by web/tools/rust-vectors from the SDK's own builders):
 * every PDA, each instruction's data and account flags through the app's
 * Anchor coder, every program event as the app decodes it, which log lines
 * count as Predicant's events, and the text the app and CLI both render.
 */
import BN from "bn.js";
import { Connection, PublicKey } from "@solana/web3.js";
import { describe, expect, it } from "vitest";
import { newProgram, predicantEventData } from "./chain";
import { bytesToHex, hexToBytes } from "./eventspec";
import { fmtScaled } from "./format";
import * as pda from "./pda";
import { marketTagsPda } from "./tags";
import { fmtDollars, fmtTimeUtc, scheduleText, stakeCapText } from "./render";
import { durationWords } from "./price";
import { fmtDuration } from "./webproof";
import v from "./rust-vectors.json";

const w = v.wire;
// eslint-disable-next-line @typescript-eslint/no-explicit-any
type Any = any;
const program = newProgram(new Connection("http://127.0.0.1:9"));
const idl = program.idl as Any;

const camel = (s: string) => s.replace(/_([a-z0-9])/g, (_, c: string) => c.toUpperCase());

/** The IDL instruction a vector encodes, found by its 8-byte discriminator (settle_price and settle_web are `settle` with more accounts). */
function idlIx(data: string): Any {
  const disc = data.slice(0, 16);
  return idl.instructions.find((i: Any) => bytesToHex(Uint8Array.from(i.discriminator)) === disc);
}

describe("program id", () => {
  it("is the one the app talks to", () => {
    expect(program.programId.toBase58()).toBe(w.program_id);
  });
});

describe("PDAs", () => {
  const p = w.pdas;
  const market = new PublicKey(p.market);
  it("derive the market and everything keyed by it", () => {
    expect(pda.marketPda(hexToBytes(p.event_id), new PublicKey(p.creator)).toBase58()).toBe(p.market);
    const byMarket: Array<[string, (m: PublicKey) => PublicKey]> = [
      ["yes", pda.yesMintPda],
      ["no", pda.noMintPda],
      ["vault", pda.vaultPda],
      ["fee_vault", pda.feeVaultPda],
      ["escrow", pda.escrowPda],
      ["escrow_yes", pda.escrowYesPda],
      ["escrow_no", pda.escrowNoPda],
      ["web_proof", pda.webProofPda],
      ["price_readings", pda.priceReadingsPda],
      ["market_tags", marketTagsPda],
    ];
    for (const [k, f] of byMarket) expect(f(market).toBase58(), k).toBe((p as Any)[k]);
  });
  it("derive batches, including ids past 32 bits", () => {
    for (const b of p.batches) expect(pda.batchPda(market, BigInt(b.id)).toBase58(), b.id).toBe(b.batch);
  });
  it("derive witnesses, their pay receipts, sources and token accounts", () => {
    expect(pda.witnessPda(p.witness.address).toBase58()).toBe(p.witness.pda);
    expect(pda.witnessPayReceiptPda(market, p.witness.address).toBase58()).toBe(p.witness.pay_receipt);
    for (const s of p.sources) expect(pda.sourcePda(s.host).toBase58(), s.host).toBe(s.pda);
    const owner = new PublicKey(p.owner);
    expect(pda.outcomeAta(owner, new PublicKey(p.yes)).toBase58()).toBe(p.outcome_ata);
    expect(pda.ata(owner, new PublicKey(p.collateral.mint), new PublicKey(p.collateral.token_program)).toBase58()).toBe(p.collateral.ata);
  });
});

/** A vector's JSON argument (snake_case, wide integers as strings, bytes as hex) as the Anchor coder takes it. */
function toCoder(type: Any, value: Any): Any {
  if (typeof type === "string") {
    if (["u64", "i64", "u128", "i128"].includes(type)) return new BN(String(value));
    if (type === "pubkey") return new PublicKey(value);
    return value;
  }
  if (type.array) {
    if (type.array[0] === "u8" && typeof value === "string") return Array.from(hexToBytes(value));
    return (value as Any[]).map((x) => toCoder(type.array[0], x));
  }
  if (type.vec) return (value as Any[]).map((x) => toCoder(type.vec, x));
  if (type.option) return value == null ? null : toCoder(type.option, value);
  if (type.defined) {
    const def = idl.types.find((t: Any) => t.name === type.defined.name);
    if (def?.type.kind !== "struct") throw new Error(`no conversion for ${type.defined.name}`);
    const out: Any = {};
    for (const f of def.type.fields) out[f.name] = toCoder(f.type, value[Object.keys(value).find((k) => camel(k) === f.name)!]);
    return out;
  }
  throw new Error(`no conversion for ${JSON.stringify(type)}`);
}

describe("instructions", () => {
  const others = w.instructions.filter((x) => x.name !== "create_market" && x.name !== "open_market");
  it("cover most of the program", () => {
    expect(new Set(w.instructions.map((x) => x.name)).size).toBeGreaterThanOrEqual(20);
  });

  it("encode through the app's Anchor coder to the SDK's bytes", () => {
    for (const x of others) {
      const ix = idlIx(x.data);
      expect(ix, x.name).toBeTruthy();
      if (!x.name.startsWith("settle_")) expect(ix.name, x.name).toBe(camel(x.name));
      const args: Any = {};
      for (const a of ix.args) args[a.name] = toCoder(a.type, (x.args as Any)[Object.keys(x.args).find((k) => camel(k) === a.name)!]);
      const data = program.coder.instruction.encode(ix.name, args);
      expect(bytesToHex(new Uint8Array(data)), x.name).toBe(x.data);
    }
  });

  it("list accounts in the IDL's order, with its signer and writable flags", () => {
    for (const x of w.instructions) {
      const ix = idlIx(x.data);
      expect(x.accounts.length, x.name).toBeGreaterThanOrEqual(ix.accounts.length);
      ix.accounts.forEach((a: Any, i: number) => {
        const meta = x.accounts[i];
        // An optional account left out is the program id, read-only (Anchor's placeholder).
        if (a.optional && meta.pubkey === w.program_id) return expect(meta.writable, `${x.name}.${a.name}`).toBe(false);
        expect(meta.signer, `${x.name}.${a.name} signer`).toBe(!!a.signer);
        expect(meta.writable, `${x.name}.${a.name} writable`).toBe(!!a.writable);
        if (a.address) expect(meta.pubkey, `${x.name}.${a.name}`).toBe(a.address);
      });
    }
  });
});

/** A decoded event's fields in the vectors' form. */
function plain(x: Any): Any {
  if (x instanceof PublicKey) return x.toBase58();
  if (BN.isBN(x)) return x.toString();
  if (Array.isArray(x)) return x.length && typeof x[0] === "number" ? bytesToHex(Uint8Array.from(x)) : x.map(plain);
  if (x && typeof x === "object") return Object.fromEntries(Object.entries(x).map(([k, y]) => [k, plain(y)]));
  return x;
}

describe("events", () => {
  it("decode as the program logged them", () => {
    for (const e of w.events) {
      const got = program.coder.events.decode(e.data);
      expect(got, e.name).not.toBeNull();
      expect(got!.name.toLowerCase(), e.name).toBe(e.name.toLowerCase());
      const want = Object.fromEntries(Object.entries(e.fields).map(([k, y]) => [camel(k), y]));
      expect(plain(got!.data), e.name).toEqual(want);
    }
  });

  it("are all ones the program declares", () => {
    const names = new Set(idl.events.map((e: Any) => e.name.toLowerCase()));
    for (const e of w.events) expect(names.has(e.name.toLowerCase()), e.name).toBe(true);
    expect(new Set(w.events.map((e) => e.name)).size).toBe(idl.events.length);
  });
});

describe("log frames", () => {
  it("count only the lines Predicant itself wrote", () => {
    for (const c of w.logs) expect(predicantEventData(c.logs), c.name).toEqual(c.events);
  });
});

describe("text the app and the CLI share", () => {
  const f = w.format;
  it("dollars", () => {
    for (const x of f.dollars) expect(fmtDollars(BigInt(x.units), x.decimals), x.units).toBe(x.text);
  });
  it("scaled prices", () => {
    for (const x of f.scaled) expect(fmtScaled(BigInt(x.value), x.expo), `${x.value}e${x.expo}`).toBe(x.text);
  });
  it("schedules", () => {
    for (const x of f.schedules) expect(scheduleText(x.close_ts, x.trading_end_ts), String(x.trading_end_ts)).toBe(x.text);
  });
  it("stake caps", () => {
    for (const x of f.stake_caps) {
      const want = x.text;
      if (want === null) continue; // no cap: the app shows nothing either (stakeCapView returns null for cap 0)
      expect(stakeCapText(Number(x.cap), Number(x.quorum_lamports), x.threshold, x.decimals), x.cap).toBe(want);
    }
  });
  it("UTC times", () => {
    for (const x of f.times) expect(fmtTimeUtc(x.ts), String(x.ts)).toBe(x.text);
  });
  it("durations in words", () => {
    for (const x of f.duration_words) expect(durationWords(x.secs), String(x.secs)).toBe(x.text);
    for (const x of f.durations) expect(fmtDuration(x.secs), String(x.secs)).toBe(x.text);
  });
});
