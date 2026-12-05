/**
 * The WebAuthn payload a passkey's approval carries to the Swig program.
 *
 * Swig verifies a passkey signature in one of two forms (R1AuthenticationKind in
 * swig-wallet's state/src/authority/secp256r1.rs):
 *
 *   1  WebAuthn: the program rebuilds clientDataJSON from a fixed template
 *      (type, challenge, origin, crossOrigin, in the order the client names) and
 *      hashes that. The SDK's getSecp256r1WebAuthnSigningFn sends this form.
 *      Any other key the browser put in clientDataJSON is dropped, so the
 *      rebuilt hash no longer matches what the authenticator signed. Chrome adds
 *      `other_keys_can_be_added_here` to some responses on purpose, so about one
 *      approval in five failed with Swig error 3026 (invalid message hash).
 *   2  WebAuthnRawClientDataJson: the program hashes the clientDataJSON bytes it
 *      is given, after checking that its top-level `challenge` is the message
 *      hash (base64url, no padding) and its `type` is "webauthn.get".
 *
 * We send form 2, so whatever clientDataJSON the authenticator returned is
 * exactly what is verified. Pure functions: no browser APIs, tested in Node.
 */
import { p256 } from "@noble/curves/p256";
import { sha256 } from "@noble/hashes/sha2";

/** R1AuthenticationKind::WebAuthnRawClientDataJson. */
export const R1_WEBAUTHN_RAW_CLIENT_DATA_JSON = 2;
/** Swig refuses authenticator data of this many bytes or more (WEBAUTHN_AUTHENTICATOR_DATA_MAX_SIZE). */
export const AUTHENTICATOR_DATA_LIMIT = 196;
/** Longest clientDataJSON Swig accepts (WEBAUTHN_CLIENT_DATA_JSON_MAX_SIZE). */
export const CLIENT_DATA_JSON_MAX = 1024;

export function base64urlNoPad(bytes: Uint8Array): string {
  let s = "";
  for (const b of bytes) s += String.fromCharCode(b);
  return btoa(s).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
}

const isSpace = (b: number) => b === 0x20 || b === 0x09 || b === 0x0a || b === 0x0c || b === 0x0d;
const QUOTE = 0x22;
const BACKSLASH = 0x5c;

/**
 * A top-level string field of clientDataJSON, read the way the Swig program reads
 * it (extract_top_level_string_field), or null where the program would refuse:
 * no such field, a value that is not a string, or a backslash in a key or value.
 * Mirrors it byte for byte so a payload the chain would refuse is caught here.
 */
export function topLevelString(json: Uint8Array, field: string): string | null {
  const name = new TextEncoder().encode(field);
  let i = 0;
  while (i < json.length && isSpace(json[i])) i++;
  if (i >= json.length || json[i] !== 0x7b) return null;
  let depth = 0;
  let cursor = i;
  while (cursor < json.length) {
    const byte = json[cursor];
    if (byte === 0x7b) {
      depth++;
      cursor++;
      continue;
    }
    if (byte === 0x7d) {
      if (depth === 0) return null;
      depth--;
      cursor++;
      continue;
    }
    if (depth === 1 && byte === QUOTE) {
      const keyStart = cursor + 1;
      let keyEnd = keyStart;
      while (keyEnd < json.length) {
        if (json[keyEnd] === QUOTE) break;
        if (json[keyEnd] === BACKSLASH) return null;
        keyEnd++;
      }
      if (keyEnd >= json.length) return null;
      cursor = keyEnd + 1;
      while (cursor < json.length && isSpace(json[cursor])) cursor++;
      if (cursor >= json.length || json[cursor] !== 0x3a) return null;
      cursor++;
      while (cursor < json.length && isSpace(json[cursor])) cursor++;
      if (cursor >= json.length) return null;
      const key = json.subarray(keyStart, keyEnd);
      if (key.length === name.length && key.every((b, k) => b === name[k])) {
        if (json[cursor] !== QUOTE) return null;
        const valueStart = cursor + 1;
        for (let end = valueStart; end < json.length; end++) {
          if (json[end] === QUOTE) return new TextDecoder().decode(json.subarray(valueStart, end));
          if (json[end] === BACKSLASH) return null;
        }
        return null;
      }
      if (json[cursor] === QUOTE) {
        cursor++;
        while (cursor < json.length) {
          const b = json[cursor];
          if (b === QUOTE) {
            cursor++;
            break;
          }
          if (b === BACKSLASH) return null;
          cursor++;
        }
        continue;
      }
      continue;
    }
    cursor++;
  }
  return null;
}

/** Throws, in plain words, when Swig would refuse this clientDataJSON for this challenge. */
export function checkClientData(clientDataJSON: Uint8Array, challenge: Uint8Array): void {
  if (clientDataJSON.length === 0 || clientDataJSON.length > CLIENT_DATA_JSON_MAX) throw new Error("The passkey's response is longer than the wallet accepts. Try again.");
  if (topLevelString(clientDataJSON, "type") !== "webauthn.get") throw new Error("The passkey's response is not a sign-in assertion the wallet can check. Try again.");
  if (topLevelString(clientDataJSON, "challenge") !== base64urlNoPad(challenge)) throw new Error("The passkey signed something other than this request. Try again.");
}

/**
 * Swig's authority-payload suffix for form 2:
 * [u16 kind = 2][u16 authData length][authData][u16 clientDataJSON length][clientDataJSON], little-endian.
 */
export function rawClientDataPrefix(authenticatorData: Uint8Array, clientDataJSON: Uint8Array): Uint8Array {
  if (authenticatorData.length >= AUTHENTICATOR_DATA_LIMIT) throw new Error("The passkey's authenticator data is longer than the wallet accepts.");
  if (clientDataJSON.length === 0 || clientDataJSON.length > CLIENT_DATA_JSON_MAX) throw new Error("The passkey's response is longer than the wallet accepts. Try again.");
  const out = new Uint8Array(2 + 2 + authenticatorData.length + 2 + clientDataJSON.length);
  const view = new DataView(out.buffer);
  view.setUint16(0, R1_WEBAUTHN_RAW_CLIENT_DATA_JSON, true);
  view.setUint16(2, authenticatorData.length, true);
  out.set(authenticatorData, 4);
  view.setUint16(4 + authenticatorData.length, clientDataJSON.length, true);
  out.set(clientDataJSON, 6 + authenticatorData.length);
  return out;
}

/** What a WebAuthn authenticator signs, and what the secp256r1 precompile must verify: authData || SHA-256(clientDataJSON). */
export function webauthnSignedMessage(authenticatorData: Uint8Array, clientDataJSON: Uint8Array): Uint8Array {
  const out = new Uint8Array(authenticatorData.length + 32);
  out.set(authenticatorData, 0);
  out.set(sha256(clientDataJSON), authenticatorData.length);
  return out;
}

/** A DER P-256 signature as the 64-byte low-S form the secp256r1 precompile accepts. */
export function derToLowSCompact(der: Uint8Array): Uint8Array {
  return p256.Signature.fromDER(der).normalizeS().toCompactRawBytes();
}

/** An assertion's bytes, as navigator.credentials.get returns them. */
export interface Assertion {
  authenticatorData: Uint8Array;
  clientDataJSON: Uint8Array;
  signature: Uint8Array;
}

/** Swig's SigningResult for a passkey assertion over `challenge`, in form 2. */
export function swigSigningResult(challenge: Uint8Array, a: Assertion): { signature: Uint8Array; prefix: Uint8Array; message: Uint8Array } {
  checkClientData(a.clientDataJSON, challenge);
  return {
    signature: derToLowSCompact(a.signature),
    prefix: rawClientDataPrefix(a.authenticatorData, a.clientDataJSON),
    message: webauthnSignedMessage(a.authenticatorData, a.clientDataJSON),
  };
}
