/**
 * Passkeys (WebAuthn, P-256) as the owner of an agent wallet. Browser only.
 *
 * The passkey's user handle is the Swig id, so signing in with the passkey on
 * any device it syncs to finds the wallet again: findSwigPda(userHandle).
 * A local copy of the id, credential and public key only saves a prompt.
 */
import type { SigningFn } from "@swig-wallet/classic";
import { config } from "./config";
import { bytesToHex, hexToBytes } from "./eventspec";
import { p256FromSpki } from "./mandate";
import { swigSigningResult } from "./webauthn";

export interface PasskeyOwner {
  /** Swig id (32 bytes, hex): the config address is findSwigPda(id). */
  swigId: string;
  /** WebAuthn credential id, base64url. */
  credentialId: string;
  /** Compressed P-256 public key (33 bytes, hex). */
  publicKey: string;
}

const STORE = `predicant.agent-owner.${config.cluster}`;

export function b64url(bytes: Uint8Array): string {
  let s = "";
  for (const b of bytes) s += String.fromCharCode(b);
  return btoa(s).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
}

export function fromB64url(s: string): Uint8Array {
  const b = atob(s.replace(/-/g, "+").replace(/_/g, "/") + "===".slice((s.length + 3) % 4));
  return Uint8Array.from(b, (c) => c.charCodeAt(0));
}

export function loadOwner(): PasskeyOwner | null {
  try {
    const raw = localStorage.getItem(STORE);
    const v = raw ? (JSON.parse(raw) as PasskeyOwner) : null;
    return v && v.swigId && v.credentialId && v.publicKey ? v : null;
  } catch {
    return null;
  }
}

export function saveOwner(o: PasskeyOwner | null): void {
  try {
    if (o) localStorage.setItem(STORE, JSON.stringify(o));
    else localStorage.removeItem(STORE);
  } catch {
    /* storage blocked: the passkey can still find the wallet */
  }
}

/** Why passkeys cannot work on this page, in plain words, or null when they can. */
export function passkeyProblem(): string | null {
  if (typeof window === "undefined" || !window.PublicKeyCredential || !navigator.credentials) return "This browser cannot use passkeys. Try a current Safari, Chrome, Edge or Firefox.";
  if (!window.isSecureContext) return "Passkeys need a secure page (https, or localhost).";
  const host = location.hostname;
  if (/^\d+\.\d+\.\d+\.\d+$/.test(host) || host.includes(":")) return `Passkeys need a named site, not an IP address. Open this page at localhost${location.port ? `:${location.port}` : ""} instead.`;
  return null;
}

export const rpId = () => location.hostname;

/** Make a passkey for a new wallet. Its user handle is the Swig id. */
export async function createPasskey(swigId: Uint8Array): Promise<PasskeyOwner> {
  const cred = (await navigator.credentials.create({
    publicKey: {
      challenge: crypto.getRandomValues(new Uint8Array(32)),
      rp: { id: rpId(), name: "Predicant" },
      user: { id: new Uint8Array(swigId), name: `Predicant agent wallet ${bytesToHex(swigId).slice(0, 6)}`, displayName: "Predicant agent wallet" },
      pubKeyCredParams: [{ type: "public-key", alg: -7 }], // ES256: P-256, what Swig verifies
      authenticatorSelection: { residentKey: "required", userVerification: "required" },
      attestation: "none",
      timeout: 120_000,
    },
  })) as PublicKeyCredential | null;
  if (!cred) throw new Error("No passkey was made.");
  const res = cred.response as AuthenticatorAttestationResponse;
  const spki = res.getPublicKey?.();
  if (!spki) throw new Error("This browser did not share the passkey's public key. Try a current Safari, Chrome, Edge or Firefox.");
  if (res.getPublicKeyAlgorithm?.() !== undefined && res.getPublicKeyAlgorithm() !== -7) throw new Error("That passkey is not a P-256 key, which the wallet needs.");
  return { swigId: bytesToHex(swigId), credentialId: b64url(new Uint8Array(cred.rawId)), publicKey: bytesToHex(p256FromSpki(new Uint8Array(spki))) };
}

/** Sign in with any passkey for this site: returns the Swig id it holds and its credential id. */
export async function findPasskey(): Promise<{ swigId: string; credentialId: string }> {
  const cred = (await navigator.credentials.get({
    publicKey: { challenge: crypto.getRandomValues(new Uint8Array(32)), rpId: rpId(), userVerification: "required", timeout: 120_000 },
  })) as PublicKeyCredential | null;
  const handle = cred && (cred.response as AuthenticatorAssertionResponse).userHandle;
  if (!cred || !handle || handle.byteLength !== 32) throw new Error("That passkey does not belong to a Predicant agent wallet.");
  return { swigId: bytesToHex(new Uint8Array(handle)), credentialId: b64url(new Uint8Array(cred.rawId)) };
}

/**
 * Swig's signing function for this passkey: one Face ID / Touch ID prompt per call.
 *
 * The SDK's own getSecp256r1WebAuthnSigningFn makes the Swig program rebuild
 * clientDataJSON from a template, which fails whenever the browser adds a key
 * (Chrome sometimes adds `other_keys_can_be_added_here` on purpose). This one
 * sends the clientDataJSON the authenticator returned, which Swig hashes as it
 * is (see webauthn.ts).
 */
export function passkeySigner(o: PasskeyOwner): SigningFn {
  return async (message: Uint8Array) => {
    const challenge = message.slice();
    const cred = (await navigator.credentials.get({
      publicKey: {
        challenge,
        rpId: rpId(),
        allowCredentials: [{ type: "public-key", id: new Uint8Array(fromB64url(o.credentialId)) }],
        userVerification: "required",
        timeout: 120_000,
      },
    })) as PublicKeyCredential | null;
    const res = cred?.response as AuthenticatorAssertionResponse | undefined;
    if (!res?.signature || !res.clientDataJSON || !res.authenticatorData) throw new Error("The passkey did not sign. Try again.");
    return swigSigningResult(challenge, {
      authenticatorData: new Uint8Array(res.authenticatorData),
      clientDataJSON: new Uint8Array(res.clientDataJSON),
      signature: new Uint8Array(res.signature),
    });
  };
}

export const ownerPublicKey = (o: PasskeyOwner) => hexToBytes(o.publicKey);
export const ownerSwigId = (o: PasskeyOwner) => hexToBytes(o.swigId);
