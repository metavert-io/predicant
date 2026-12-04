/**
 * A Wallet Standard wallet for the live end-to-end tests, registered in the page
 * before the app loads (addInitScript), so the app's wallet adapter finds it the
 * way it finds Phantom or Solflare: no app code knows it exists.
 *
 * The page never sees a secret key. The wallet object in the page holds only the
 * public key; every signature is made here, in the test process, through a
 * Playwright binding (page.exposeBinding). The run wallet's key stays in Node;
 * the treasury key is never anywhere near the browser.
 *
 * Features: standard:connect, standard:disconnect, standard:events,
 * solana:signTransaction, solana:signAndSendTransaction and solana:signMessage.
 * Every request is recorded in `requests`, so a test can assert what was signed.
 */
import type { Page } from "@playwright/test";
import { ed25519 } from "@noble/curves/ed25519";
import { Connection, Keypair } from "@solana/web3.js";

export const TEST_WALLET_NAME = "Predicant E2E";

export interface SignRequest {
  kind: "connect" | "disconnect" | "signTransaction" | "signAndSendTransaction" | "signMessage";
  at: number;
  /** For transactions: the number of signatures the message needs and how many keys it names. */
  signers?: number;
  bytes?: number;
}

export interface TestWallet {
  keypair: Keypair;
  address: string;
  requests: SignRequest[];
  /** Answer "rejected" to the next requests (to test a declined prompt). */
  reject: boolean;
}

/** Read a compact-u16 (Solana's shortvec) at `at`; returns [value, bytes used]. */
function shortvec(b: Uint8Array, at: number): [number, number] {
  let v = 0;
  for (let i = 0; i < 3; i++) {
    const x = b[at + i];
    v |= (x & 0x7f) << (7 * i);
    if ((x & 0x80) === 0) return [v, i + 1];
  }
  throw new Error("bad shortvec");
}

/**
 * Sign a serialized transaction (legacy or v0) in place with `kp`, keeping any
 * signatures already there. Throws when the key isn't one of its signers.
 */
export function signWire(wire: Uint8Array, kp: Keypair): { signed: Uint8Array; signers: number } {
  const out = Uint8Array.from(wire);
  const [nSigs, l1] = shortvec(out, 0);
  const msgAt = l1 + nSigs * 64;
  const msg = out.subarray(msgAt);
  let p = msg[0] & 0x80 ? 1 : 0;
  const required = msg[p];
  p += 3;
  const [nKeys, l2] = shortvec(msg, p);
  p += l2;
  const me = kp.publicKey.toBytes();
  let index = -1;
  for (let i = 0; i < Math.min(required, nKeys); i++) {
    const k = msg.subarray(p + 32 * i, p + 32 * i + 32);
    if (k.every((x, j) => x === me[j])) index = i;
  }
  if (index < 0 || index >= nSigs) throw new Error("The test wallet is not a signer of this transaction.");
  const sig = ed25519.sign(msg, kp.secretKey.subarray(0, 32));
  out.set(sig, l1 + 64 * index);
  return { signed: out, signers: required };
}

const b64 = (u: Uint8Array) => Buffer.from(u).toString("base64");
const unb64 = (s: string) => new Uint8Array(Buffer.from(s, "base64"));

/**
 * Register the test wallet in `page` (call before the first goto). With
 * `autoConnect`, the app's adapter reconnects to it on load as it would to a
 * wallet the visitor chose before (localStorage "walletName").
 */
export async function installTestWallet(page: Page, keypair: Keypair, opts: { rpcUrl: string; autoConnect?: boolean }): Promise<TestWallet> {
  const w: TestWallet = { keypair, address: keypair.publicKey.toBase58(), requests: [], reject: false };
  let connection: Connection | null = null;
  await page.exposeBinding("__predicantE2eWallet", async (_src, req: { kind: SignRequest["kind"]; data?: string[] }) => {
    const rec: SignRequest = { kind: req.kind, at: Date.now() };
    w.requests.push(rec);
    if (w.reject && req.kind !== "disconnect") return { error: "User rejected the request." };
    switch (req.kind) {
      case "connect":
      case "disconnect":
        return { ok: true };
      case "signMessage":
        return { data: (req.data ?? []).map((m) => b64(ed25519.sign(unb64(m), keypair.secretKey.subarray(0, 32)))) };
      case "signTransaction":
      case "signAndSendTransaction": {
        const signed = (req.data ?? []).map((t) => {
          const s = signWire(unb64(t), keypair);
          rec.signers = s.signers;
          rec.bytes = s.signed.length;
          return s.signed;
        });
        if (req.kind === "signTransaction") return { data: signed.map(b64) };
        connection ??= new Connection(opts.rpcUrl, "confirmed");
        const sigs: string[] = [];
        for (const s of signed) {
          await connection.sendRawTransaction(s, { skipPreflight: false, preflightCommitment: "confirmed" });
          sigs.push(b64(s.subarray(1, 65)));
        }
        return { data: sigs };
      }
    }
  });
  if (opts.autoConnect) {
    await page.addInitScript((name) => {
      try {
        localStorage.setItem("walletName", JSON.stringify(name));
      } catch {
        /* storage off */
      }
    }, TEST_WALLET_NAME);
  }
  await page.addInitScript(registerInPage, { name: TEST_WALLET_NAME, address: w.address, publicKey: Array.from(keypair.publicKey.toBytes()) });
  return w;
}

/**
 * Runs in the page. Plain JavaScript only (it is serialized into the init script):
 * a Wallet Standard wallet whose signing goes through the binding above.
 */
function registerInPage(cfg: { name: string; address: string; publicKey: number[] }) {
  type Bridge = (req: { kind: string; data?: string[] }) => Promise<{ error?: string; data?: string[] }>;
  const call = async (kind: string, data?: string[]) => {
    const bridge = (window as unknown as { __predicantE2eWallet: Bridge }).__predicantE2eWallet;
    const res = await bridge({ kind, data });
    if (res.error) {
      const e = new Error(res.error);
      (e as Error & { code: number }).code = 4001;
      throw e;
    }
    return res.data ?? [];
  };
  const toB64 = (u: Uint8Array) => {
    let s = "";
    for (let i = 0; i < u.length; i += 0x8000) s += String.fromCharCode(...u.subarray(i, i + 0x8000));
    return btoa(s);
  };
  const fromB64 = (s: string) => Uint8Array.from(atob(s), (c) => c.charCodeAt(0));
  const chains = ["solana:devnet"] as const;
  const features = ["solana:signTransaction", "solana:signAndSendTransaction", "solana:signMessage"] as const;
  const account = Object.freeze({ address: cfg.address, publicKey: new Uint8Array(cfg.publicKey), chains, features, label: "E2E run wallet" });
  let connected = false;
  const listeners = new Set<(p: { accounts: readonly unknown[] }) => void>();
  const emit = () => listeners.forEach((l) => l({ accounts: connected ? [account] : [] }));
  const icon =
    "data:image/svg+xml;base64," +
    btoa('<svg xmlns="http://www.w3.org/2000/svg" width="32" height="32"><rect width="32" height="32" rx="6" fill="#e8b04b"/><text x="16" y="21" font-size="12" text-anchor="middle" font-family="monospace">E2E</text></svg>');
  const wallet = {
    version: "1.0.0" as const,
    name: cfg.name,
    icon,
    chains,
    get accounts() {
      return connected ? [account] : [];
    },
    features: {
      "standard:connect": {
        version: "1.0.0",
        connect: async () => {
          await call("connect");
          connected = true;
          emit();
          return { accounts: [account] };
        },
      },
      "standard:disconnect": {
        version: "1.0.0",
        disconnect: async () => {
          await call("disconnect");
          connected = false;
          emit();
        },
      },
      "standard:events": {
        version: "1.0.0",
        on: (event: string, listener: (p: { accounts: readonly unknown[] }) => void) => {
          if (event !== "change") return () => undefined;
          listeners.add(listener);
          return () => listeners.delete(listener);
        },
      },
      "solana:signTransaction": {
        version: "1.0.0",
        supportedTransactionVersions: ["legacy", 0],
        signTransaction: async (...inputs: Array<{ transaction: Uint8Array }>) =>
          (await call("signTransaction", inputs.map((i) => toB64(i.transaction)))).map((t) => ({ signedTransaction: fromB64(t) })),
      },
      "solana:signAndSendTransaction": {
        version: "1.0.0",
        supportedTransactionVersions: ["legacy", 0],
        signAndSendTransaction: async (...inputs: Array<{ transaction: Uint8Array }>) =>
          (await call("signAndSendTransaction", inputs.map((i) => toB64(i.transaction)))).map((s) => ({ signature: fromB64(s) })),
      },
      "solana:signMessage": {
        version: "1.0.0",
        signMessage: async (...inputs: Array<{ message: Uint8Array }>) => {
          const sigs = await call("signMessage", inputs.map((i) => toB64(i.message)));
          return inputs.map((i, n) => ({ signedMessage: i.message, signature: fromB64(sigs[n]) }));
        },
      },
    },
  };
  // The Wallet Standard's registration handshake (@wallet-standard/wallet registerWallet).
  const register = (api: { register(w: unknown): unknown }) => api.register(wallet);
  try {
    const ev = new CustomEvent("wallet-standard:register-wallet", { detail: register });
    window.dispatchEvent(ev);
  } catch {
    /* no app yet */
  }
  window.addEventListener("wallet-standard:app-ready", (e) => register((e as CustomEvent).detail));
}
