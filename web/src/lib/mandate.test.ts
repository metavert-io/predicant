import { p256 } from "@noble/curves/p256";
import { Keypair, PublicKey } from "@solana/web3.js";
import { describe, expect, it } from "vitest";
import { PROGRAM_ID, TOKEN_PROGRAM } from "./constants";
import { compressP256, mandateActions, nextFriday, p256FromSpki, SOL_ALLOWANCE, slotsFor, SWIG_ERRORS, SWIG_PROGRAM_ID, swigRefusal } from "./mandate";

// The fixed DER header of a P-256 SubjectPublicKeyInfo (what WebAuthn's getPublicKey() returns).
const SPKI_HEADER = Uint8Array.from([0x30, 0x59, 0x30, 0x13, 0x06, 0x07, 0x2a, 0x86, 0x48, 0xce, 0x3d, 0x02, 0x01, 0x06, 0x08, 0x2a, 0x86, 0x48, 0xce, 0x3d, 0x03, 0x01, 0x07, 0x03, 0x42, 0x00]);

describe("passkey public keys", () => {
  it("compresses a P-256 point the way @noble/curves does", () => {
    for (let i = 0; i < 20; i++) {
      const secret = p256.utils.randomPrivateKey();
      expect(compressP256(p256.getPublicKey(secret, false))).toEqual(p256.getPublicKey(secret, true));
    }
  });

  it("reads the key out of a SubjectPublicKeyInfo", () => {
    const secret = p256.utils.randomPrivateKey();
    const spki = new Uint8Array([...SPKI_HEADER, ...p256.getPublicKey(secret, false)]);
    expect(spki.length).toBe(91);
    expect(p256FromSpki(spki)).toEqual(p256.getPublicKey(secret, true));
  });

  it("refuses anything that is not an uncompressed point", () => {
    expect(() => compressP256(new Uint8Array(33))).toThrow();
    expect(() => p256FromSpki(new Uint8Array(10))).toThrow();
  });
});

describe("mandate permissions", () => {
  const mint = Keypair.generate().publicKey;

  it("allows Predicant only, the budget in the collateral mint and the SOL allowance", () => {
    const a = mandateActions({ mint, budget: 50_000_000n });
    expect(a.isRoot()).toBe(false);
    expect(a.canManageAuthority()).toBe(false);
    expect(a.canUseProgram(PROGRAM_ID)).toBe(true);
    expect(a.canUseProgram(TOKEN_PROGRAM)).toBe(false);
    expect(a.tokenSpendLimit(mint)).toBe(50_000_000n);
    expect(a.canSpendToken(mint, 50_000_001n)).toBe(false);
    expect(a.canSpendToken(Keypair.generate().publicKey)).toBe(false);
    expect(a.solSpendLimit()).toBe(SOL_ALLOWANCE);
  });
});

describe("plain words for Swig refusals", () => {
  const log = (code: number) => `Program ${SWIG_PROGRAM_ID.toBase58()} failed: custom program error: 0x${code.toString(16)}`;
  it("names the three refusals a mandate can hit", () => {
    expect(swigRefusal(log(SWIG_ERRORS.overBudget))).toMatch(/budget/);
    expect(swigRefusal(log(SWIG_ERRORS.programNotAllowed))).toMatch(/only use Predicant/);
    expect(swigRefusal(log(SWIG_ERRORS.expired))).toMatch(/time window/);
    expect(swigRefusal(`{"InstructionError":[1,{"Custom":${SWIG_ERRORS.overBudget}}]}`)).toMatch(/budget/);
  });
  it("leaves other errors alone", () => {
    expect(swigRefusal("Program 11111111111111111111111111111111 failed: custom program error: 0x1")).toBeNull();
    expect(swigRefusal(log(0x1))).toBeNull();
  });
});

describe("time windows", () => {
  it("finds the coming Friday at 17:00", () => {
    const wed = new Date(2026, 11, 2, 10, 0); // Wed 2 Dec 2026
    const f = nextFriday(wed);
    expect([f.getDay(), f.getDate(), f.getHours()]).toEqual([5, 4, 17]);
    const friLate = new Date(2026, 11, 4, 18, 0);
    expect(nextFriday(friLate).getDate()).toBe(11);
    const friEarly = new Date(2026, 11, 4, 9, 0);
    expect(nextFriday(friEarly).getDate()).toBe(4);
  });
  it("turns seconds into slots at the measured rate", () => {
    expect(slotsFor(3600, 0.4)).toBe(9000n);
    expect(slotsFor(3600, 0.2)).toBe(18000n);
    expect(slotsFor(0, 0.4)).toBe(1n);
  });
  it("uses a fixed program id", () => {
    expect(new PublicKey(SWIG_PROGRAM_ID).toBase58()).toBe("swigypWHEksbC64pWKwah1WTeh9JXwx8H1rJHLdbQMB");
  });
});
