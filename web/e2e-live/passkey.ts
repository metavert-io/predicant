/**
 * A passkey for the Agents page, through Chromium's virtual authenticator (CDP
 * WebAuthn domain): no person, no Touch ID, but the browser's real WebAuthn code
 * path, so the app's P-256 signatures go to Swig exactly as a phone's would.
 *
 * The passkey is the same in every run: its P-256 key, credential id and the
 * Swig id (its user handle) are derived from the treasury key. So the e2e agent
 * wallet is created once (the first run pays its 0.06 SOL deposit and rent) and
 * later runs give and stop budgets on it. The key goes to the browser's
 * authenticator through CDP, never to the page's JavaScript.
 */
import { createPrivateKey } from "node:crypto";
import type { Page } from "@playwright/test";
import { p256 } from "@noble/curves/p256";
import { mapHashToField } from "@noble/curves/abstract/modular";
import { hkdf } from "@noble/hashes/hkdf";
import { sha256 } from "@noble/hashes/sha2";
import { ComputeBudgetProgram, Transaction, type Keypair } from "@solana/web3.js";
import { fetchNullableSwig, getSigningFnForSecp256r1PrivateKey } from "@swig-wallet/classic";
import { configAddressFor, OWNER_COMPUTE_UNITS, OWNER_ROLE_ID, revokeIxs } from "../src/lib/mandate";
import { baseUrl, connection, retry, sendAndConfirm } from "./fund";

const SALT = new TextEncoder().encode("predicant-e2e-agent-owner-v1");
const hex = (b: Uint8Array) => Buffer.from(b).toString("hex");
const b64url = (b: Uint8Array) => Buffer.from(b).toString("base64url");

export interface AgentOwner {
  /** The P-256 secret: stays in Node (revokeLeftovers); the browser gets it only as privateKeyPkcs8B64, through CDP. */
  secret: Uint8Array;
  /** As the app stores it (lib/passkey.ts PasskeyOwner). */
  stored: { swigId: string; credentialId: string; publicKey: string };
  credentialIdB64: string;
  userHandleB64: string;
  privateKeyPkcs8B64: string;
}

export function agentOwner(treasury: Keypair): AgentOwner {
  const ikm = treasury.secretKey.subarray(0, 32);
  const d = (label: string, n = 32) => hkdf(sha256, ikm, SALT, new TextEncoder().encode(label), n);
  const secret = mapHashToField(d("p256", 48), p256.CURVE.n);
  const pub = p256.getPublicKey(secret, false);
  const swigId = d("swig-id");
  const credentialId = d("credential-id", 16);
  const jwk = { kty: "EC", crv: "P-256", d: b64url(secret), x: b64url(pub.subarray(1, 33)), y: b64url(pub.subarray(33, 65)) };
  const pkcs8 = createPrivateKey({ key: jwk, format: "jwk" }).export({ format: "der", type: "pkcs8" });
  return {
    secret,
    stored: { swigId: hex(swigId), credentialId: b64url(credentialId), publicKey: hex(p256.getPublicKey(secret, true)) },
    credentialIdB64: Buffer.from(credentialId).toString("base64"),
    userHandleB64: Buffer.from(swigId).toString("base64"),
    privateKeyPkcs8B64: Buffer.from(pkcs8).toString("base64"),
  };
}

/**
 * Give the page a virtual authenticator holding the e2e passkey, and tell the
 * app (localStorage, as after its own sign-in) which wallet that passkey owns.
 * Call before the first goto. Returns a counter of WebAuthn assertions made.
 */
export interface Passkey {
  /** WebAuthn assertions the authenticator has made. */
  assertions: () => Promise<number>;
  /** The keys of each assertion's clientDataJSON, in order (Chrome sometimes adds one; see 08-agents). */
  clientData: string[][];
}

export async function installPasskey(page: Page, owner: AgentOwner, cluster = "devnet"): Promise<Passkey> {
  const cdp = await page.context().newCDPSession(page);
  await cdp.send("WebAuthn.enable", { enableUI: false });
  const { authenticatorId } = await cdp.send("WebAuthn.addVirtualAuthenticator", {
    options: { protocol: "ctap2", transport: "internal", hasResidentKey: true, hasUserVerification: true, isUserVerified: true, automaticPresenceSimulation: true },
  });
  const rpId = new URL(baseUrl()).hostname;
  await cdp.send("WebAuthn.addCredential", {
    authenticatorId,
    credential: { credentialId: owner.credentialIdB64, isResidentCredential: true, rpId, privateKey: owner.privateKeyPkcs8B64, userHandle: owner.userHandleB64, signCount: 0 },
  });
  await page.addInitScript(
    ([key, value]) => {
      try {
        localStorage.setItem(key, value);
      } catch {
        /* storage off */
      }
    },
    [`predicant.agent-owner.${cluster}`, JSON.stringify(owner.stored)] as const,
  );
  // Record the shape of each assertion's clientDataJSON (its keys, nothing secret).
  const clientData: string[][] = [];
  await page.exposeBinding("__predicantE2eClientData", (_s, keys: string[]) => void clientData.push(keys));
  await page.addInitScript(() => {
    const get = navigator.credentials.get.bind(navigator.credentials);
    navigator.credentials.get = async (opts?: CredentialRequestOptions) => {
      const cred = (await get(opts)) as PublicKeyCredential | null;
      try {
        const json = JSON.parse(new TextDecoder().decode((cred?.response as AuthenticatorAssertionResponse).clientDataJSON));
        (window as unknown as { __predicantE2eClientData: (k: string[]) => void }).__predicantE2eClientData(Object.keys(json));
      } catch {
        /* not an assertion */
      }
      return cred;
    };
  });
  return {
    clientData,
    assertions: async () => {
      const { credentials } = await cdp.send("WebAuthn.getCredentials", { authenticatorId });
      return credentials.reduce((n, c) => n + c.signCount, 0);
    },
  };
}

/**
 * Remove every budget role on the e2e agent wallet, signed here in Node with the
 * passkey's key directly (not through WebAuthn), paid by `payer`. Cleanup only:
 * it keeps the wallet from growing when the app's own "Stop agent" fails.
 * Returns how many roles it removed.
 */
export async function revokeLeftovers(owner: AgentOwner, payer: Keypair): Promise<number> {
  const cfg = configAddressFor(Uint8Array.from(Buffer.from(owner.stored.swigId, "hex")));
  let removed = 0;
  for (let i = 0; i < 5; i++) {
    const swig = await retry(() => fetchNullableSwig(connection(), cfg));
    const role = swig?.roles.find((r) => r.id !== OWNER_ROLE_ID);
    if (!swig || !role) break;
    const slot = BigInt(await retry(() => connection().getSlot("confirmed")));
    const ixs = await revokeIxs(swig, role.id, { payer: payer.publicKey, signingFn: getSigningFnForSecp256r1PrivateKey(owner.secret), currentSlot: slot });
    await sendAndConfirm(new Transaction().add(ComputeBudgetProgram.setComputeUnitLimit({ units: OWNER_COMPUTE_UNITS }), ...ixs), [payer]);
    removed++;
  }
  return removed;
}

