import { p256 } from "@noble/curves/p256";
import { sha256 } from "@noble/hashes/sha2";
import { PublicKey, TransactionInstruction } from "@solana/web3.js";
import { describe, expect, it } from "vitest";
import { SIGNED_REMOVE_PAYLOAD_LEN, signedRemovePayloadLen, SWIG_PROGRAM_ID } from "./mandate";
import {
  AUTHENTICATOR_DATA_LIMIT,
  base64urlNoPad,
  checkClientData,
  CLIENT_DATA_JSON_MAX,
  R1_WEBAUTHN_RAW_CLIENT_DATA_JSON,
  rawClientDataPrefix,
  swigSigningResult,
  topLevelString,
  webauthnSignedMessage,
} from "./webauthn";

const enc = (s: string) => new TextEncoder().encode(s);
const challenge = sha256(enc("a Swig message"));
const c = base64urlNoPad(challenge);
const origin = "https://predicant.metavert.io";
const CHROME_EXTRA = "do not compare clientDataJSON against a template. See https://goo.gl/yabPex";

describe("clientDataJSON as Swig reads it", () => {
  it("encodes base64url without padding, as the challenge appears in clientDataJSON", () => {
    expect(base64urlNoPad(challenge)).toBe(Buffer.from(challenge).toString("base64url"));
    expect(base64urlNoPad(new Uint8Array([0xfb, 0xff]))).toBe("-_8");
    expect(c).toHaveLength(43);
  });

  it("finds top-level fields whatever their order, spacing or neighbours", () => {
    const forms = [
      JSON.stringify({ type: "webauthn.get", challenge: c, origin, crossOrigin: false }),
      JSON.stringify({ type: "webauthn.get", challenge: c, origin, crossOrigin: false, other_keys_can_be_added_here: CHROME_EXTRA }),
      JSON.stringify({ origin, crossOrigin: false, challenge: c, type: "webauthn.get" }),
      `  {\n "challenge" :\t"${c}" , "topOrigin":"${origin}", "type": "webauthn.get" }`,
      JSON.stringify({ other_keys_can_be_added_here: CHROME_EXTRA, n: 3, ok: true, nothing: null, type: "webauthn.get", challenge: c }),
    ];
    for (const f of forms) {
      expect(topLevelString(enc(f), "type"), f).toBe("webauthn.get");
      expect(topLevelString(enc(f), "challenge"), f).toBe(c);
    }
  });

  it("ignores the same key inside a nested object", () => {
    const f = JSON.stringify({ tokenBinding: { status: "present", challenge: "nested" }, challenge: c, type: "webauthn.get" });
    expect(topLevelString(enc(f), "challenge")).toBe(c);
    expect(topLevelString(enc(f), "status")).toBeNull();
  });

  it("refuses what the Swig program refuses", () => {
    expect(topLevelString(enc(`{"type":"webauthn.get"}`), "challenge")).toBeNull(); // missing
    expect(topLevelString(enc(`{"challenge":42}`), "challenge")).toBeNull(); // not a string
    expect(topLevelString(enc(`{"challenge":"a\\"b"}`), "challenge")).toBeNull(); // escapes
    expect(topLevelString(enc(`{"o":"a\\/b","challenge":"${c}"}`), "challenge")).toBeNull(); // escapes before it
    expect(topLevelString(enc(`["challenge"]`), "challenge")).toBeNull(); // not an object
    expect(topLevelString(enc(`{"challenge":"${c}`), "challenge")).toBeNull(); // unterminated
  });

  it("accepts Chrome's extra key and any key order, and refuses another challenge or type", () => {
    expect(() => checkClientData(enc(JSON.stringify({ type: "webauthn.get", challenge: c, origin, crossOrigin: false, other_keys_can_be_added_here: CHROME_EXTRA })), challenge)).not.toThrow();
    expect(() => checkClientData(enc(JSON.stringify({ crossOrigin: false, origin, challenge: c, type: "webauthn.get" })), challenge)).not.toThrow();
    expect(() => checkClientData(enc(JSON.stringify({ type: "webauthn.get", challenge: base64urlNoPad(sha256(enc("other"))), origin })), challenge)).toThrow(/something other/);
    expect(() => checkClientData(enc(JSON.stringify({ type: "webauthn.create", challenge: c, origin })), challenge)).toThrow(/not a sign-in/);
    expect(() => checkClientData(enc(`{"type":"webauthn.get","challenge":"${c}","pad":"${"x".repeat(CLIENT_DATA_JSON_MAX)}"}`), challenge)).toThrow(/longer/);
  });
});

describe("Swig's raw-clientDataJSON payload", () => {
  const authData = new Uint8Array([...sha256(enc("predicant.metavert.io")), 0x05, 0, 0, 0, 7]);

  it("lays out kind, authenticator data and clientDataJSON byte for byte", () => {
    const cdj = enc(JSON.stringify({ type: "webauthn.get", challenge: c, origin, other_keys_can_be_added_here: CHROME_EXTRA }));
    const p = rawClientDataPrefix(authData, cdj);
    const v = Buffer.from(p);
    expect(v.readUInt16LE(0)).toBe(R1_WEBAUTHN_RAW_CLIENT_DATA_JSON);
    expect(v.readUInt16LE(2)).toBe(37);
    expect(p.subarray(4, 41)).toEqual(authData);
    expect(v.readUInt16LE(41)).toBe(cdj.length);
    expect(p.subarray(43)).toEqual(cdj);
    expect(p.length).toBe(43 + cdj.length);
  });

  it("refuses sizes Swig refuses", () => {
    expect(() => rawClientDataPrefix(new Uint8Array(AUTHENTICATOR_DATA_LIMIT), enc("{}"))).toThrow();
    expect(() => rawClientDataPrefix(authData, new Uint8Array(0))).toThrow();
    expect(() => rawClientDataPrefix(authData, new Uint8Array(CLIENT_DATA_JSON_MAX + 1))).toThrow();
  });

  it("returns a low-S signature over authData || SHA-256(the clientDataJSON as returned)", () => {
    const key = p256.utils.randomPrivateKey();
    for (const extra of [false, true]) {
      const cdj = enc(JSON.stringify({ type: "webauthn.get", challenge: c, origin, crossOrigin: false, ...(extra ? { other_keys_can_be_added_here: CHROME_EXTRA } : {}) }));
      const msg = webauthnSignedMessage(authData, cdj);
      expect(msg.subarray(37)).toEqual(sha256(cdj));
      const low = p256.sign(sha256(msg), key, { lowS: true });
      // Authenticators may return high-S signatures; the precompile accepts only low-S.
      const sig = new p256.Signature(low.r, p256.CURVE.n - low.s);
      expect(sig.hasHighS()).toBe(true);
      const r = swigSigningResult(challenge, { authenticatorData: authData, clientDataJSON: cdj, signature: sig.toDERRawBytes() });
      expect(r.message).toEqual(msg);
      expect(r.signature).toHaveLength(64);
      expect(p256.Signature.fromCompact(r.signature).hasHighS()).toBe(false);
      expect(p256.verify(r.signature, sha256(msg), p256.getPublicKey(key))).toBe(true);
      expect(r.prefix).toEqual(rawClientDataPrefix(authData, cdj));
    }
  });
});

describe("passkey removals", () => {
  it("make RemoveAuthorityV1 carry the payload length the owner signed, and leave other instructions alone", () => {
    const remove = Buffer.alloc(16 + 17 + 200);
    remove.writeUInt16LE(2, 0);
    remove.writeUInt16LE(17 + 200, 2);
    remove.writeUInt32LE(0, 8);
    remove.writeUInt32LE(3, 12);
    const other = Buffer.from(remove);
    other.writeUInt16LE(5, 0); // CreateSessionV1
    const elsewhere = Buffer.from(remove);
    const ixs = [
      new TransactionInstruction({ programId: SWIG_PROGRAM_ID, keys: [], data: Buffer.from(remove) }),
      new TransactionInstruction({ programId: SWIG_PROGRAM_ID, keys: [], data: Buffer.from(other) }),
      new TransactionInstruction({ programId: PublicKey.default, keys: [], data: Buffer.from(elsewhere) }),
    ];
    signedRemovePayloadLen(ixs);
    expect(ixs[0].data.readUInt16LE(2)).toBe(SIGNED_REMOVE_PAYLOAD_LEN);
    expect(ixs[0].data.subarray(4)).toEqual(remove.subarray(4));
    expect(ixs[1].data).toEqual(other);
    expect(ixs[2].data).toEqual(elsewhere);
  });
});
