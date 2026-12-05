/**
 * What the wallet did to our transactions: an init script wraps every Wallet Standard wallet the
 * page registers, so each `solana:signTransaction` call records the bytes the app handed the
 * wallet and the bytes the wallet gave back (window.__predicantWalletTx). decodeTx/diffTx then
 * show which instructions the wallet added or changed (Compute Budget limits and prices,
 * Lighthouse guards and anything else).
 */
import { PublicKey, VersionedTransaction } from "@solana/web3.js";

/** Runs in the page before any of its scripts. Must be self-contained. */
export function walletCaptureScript(): void {
  if (!/^https?:$/.test(location.protocol)) return;
  type Bytes = Uint8Array;
  const w = window as unknown as { __predicantWalletTx: Array<Record<string, unknown>> };
  w.__predicantWalletTx = [];
  const b64 = (u: Bytes) => {
    let s = "";
    for (let i = 0; i < u.length; i++) s += String.fromCharCode(u[i]);
    return btoa(s);
  };
  const wrapped = new WeakMap<object, object>();
  function wrapWallet(wallet: Record<string, unknown>): object {
    if (wrapped.has(wallet)) return wrapped.get(wallet)!;
    const proxy = new Proxy(wallet, {
      get(target, prop) {
        const v = Reflect.get(target, prop, target);
        if (prop !== "features" || !v || typeof v !== "object") return typeof v === "function" ? v.bind(target) : v;
        const features = { ...(v as Record<string, Record<string, unknown>>) };
        for (const [key, method] of [
          ["solana:signTransaction", "signTransaction"],
          ["solana:signAndSendTransaction", "signAndSendTransaction"],
        ] as const) {
          const f = features[key];
          if (!f || typeof f[method] !== "function") continue;
          const orig = f[method] as (...inputs: Array<{ transaction: Bytes }>) => Promise<Array<Record<string, unknown>>>;
          features[key] = {
            ...f,
            [method]: async (...inputs: Array<{ transaction: Bytes }>) => {
              const rec: Record<string, unknown> = { wallet: String(target.name), method, at: Date.now(), before: inputs.map((i) => b64(i.transaction)) };
              w.__predicantWalletTx.push(rec);
              try {
                const out = await orig(...inputs);
                rec.after = out.map((o) => (o.signedTransaction instanceof Uint8Array ? b64(o.signedTransaction) : null));
                rec.signatures = out.map((o) => (o.signature instanceof Uint8Array ? b64(o.signature) : null));
                return out;
              } catch (e) {
                rec.error = String((e as Error)?.message ?? e);
                throw e;
              }
            },
          };
        }
        return features;
      },
    });
    wrapped.set(wallet, proxy);
    return proxy;
  }
  const wrapApi = (api: { register: (...ws: object[]) => unknown }) => ({ ...api, register: (...ws: object[]) => api.register(...ws.map((x) => wrapWallet(x as Record<string, unknown>))) });
  // Wallets announce themselves with "wallet-standard:register-wallet" (detail: a callback taking the
  // app's API) and answer the app's "wallet-standard:app-ready" (detail: the API) the same way.
  const addEventListener = window.addEventListener.bind(window);
  window.addEventListener = ((type: string, listener: EventListenerOrEventListenerObject, opts?: boolean | AddEventListenerOptions) => {
    if (type === "wallet-standard:register-wallet" && typeof listener === "function") {
      const inner = listener as (e: Event) => void;
      return addEventListener(type, ((e: CustomEvent) => {
        const cb = e.detail as (api: { register: (...ws: object[]) => unknown }) => unknown;
        inner({ ...e, type: e.type, detail: (api: { register: (...ws: object[]) => unknown }) => cb(wrapApi(api)) } as unknown as Event);
      }) as EventListener, opts);
    }
    return addEventListener(type, listener, opts);
  }) as typeof window.addEventListener;
  const dispatchEvent = window.dispatchEvent.bind(window);
  window.dispatchEvent = (e: Event) => {
    if (e.type === "wallet-standard:app-ready") {
      const api = (e as CustomEvent).detail as { register: (...ws: object[]) => unknown };
      const ev = new CustomEvent(e.type, { detail: wrapApi(api), bubbles: e.bubbles, cancelable: e.cancelable });
      return dispatchEvent(ev);
    }
    return dispatchEvent(e);
  };
}

export interface DecodedIx {
  program: string;
  /** A name for well-known programs and Compute Budget instructions with their values. */
  what: string;
  accounts: string[];
  data: string;
}

const COMPUTE_BUDGET = "ComputeBudget111111111111111111111111111111";
const KNOWN: Record<string, string> = {
  [COMPUTE_BUDGET]: "ComputeBudget",
  "11111111111111111111111111111111": "System",
  TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA: "Token",
  TokenzQdBNbLqP5VEhdkAS6EPFLC1PHnBqCXEpPxuEb: "Token-2022",
  ATokenGPvbdGVxr1b2hvZbsiqW5xWH25efTNsLJA8knL: "AssociatedToken",
  L2TExMFKdjpN9kozasaurPirfHy9P8sbXoAN1qA3S95: "Lighthouse",
  MemoSq4gqABAXKb96qnH8TysNcWxMyWCqXgDLGmfcHr: "Memo",
  Memo1UhkJRfHyvLMcVucJwxXeuD728EqVDDwQDxFMNo: "Memo (v1)",
  "9eStGuv98oXBk3oLQv3SAJ5JacNh5ET5NVLAWtWUBhjy": "Predicant",
  Cq5reR36nhGtJf1NX2DiUQhszozDLDNsmeoMerP9mdAq: "Predicant badges",
  Ed25519SigVerify111111111111111111111111111: "Ed25519",
};

function computeBudget(data: Buffer): string {
  const tag = data[0];
  if (tag === 2 && data.length >= 5) return `SetComputeUnitLimit ${data.readUInt32LE(1)}`;
  if (tag === 3 && data.length >= 9) return `SetComputeUnitPrice ${data.readBigUInt64LE(1)} micro-lamports`;
  if (tag === 4 && data.length >= 5) return `SetLoadedAccountsDataSizeLimit ${data.readUInt32LE(1)} bytes`;
  if (tag === 1 && data.length >= 5) return `RequestHeapFrame ${data.readUInt32LE(1)}`;
  return `ComputeBudget tag ${tag}`;
}

export interface DecodedTx {
  version: "legacy" | number;
  feePayer: string;
  instructions: DecodedIx[];
  /** Address lookup tables the message uses (their accounts are not resolved here). */
  lookupTables: string[];
  signed: boolean[];
}

export function decodeTx(b64: string): DecodedTx {
  const tx = VersionedTransaction.deserialize(Buffer.from(b64, "base64"));
  const m = tx.message;
  const keys = m.staticAccountKeys.map((k: PublicKey) => k.toBase58());
  const key = (i: number) => keys[i] ?? `lookup#${i - keys.length}`;
  return {
    version: m.version,
    feePayer: keys[0],
    lookupTables: m.addressTableLookups.map((l) => l.accountKey.toBase58()),
    signed: tx.signatures.map((s) => s.some((b) => b !== 0)),
    instructions: m.compiledInstructions.map((ix) => {
      const program = key(ix.programIdIndex);
      const data = Buffer.from(ix.data);
      const name = KNOWN[program] ?? "unknown program";
      return {
        program,
        what: program === COMPUTE_BUDGET ? computeBudget(data) : name,
        accounts: ix.accountKeyIndexes.map(key),
        data: data.toString("hex"),
      };
    }),
  };
}

const same = (a: DecodedIx, b: DecodedIx) => a.program === b.program && a.data === b.data && a.accounts.join() === b.accounts.join();

/** Instructions in `after` that aren't in `before` (added), ones in `before` that are gone, and ones changed in place. */
export function diffTx(before: DecodedTx, after: DecodedTx): { added: DecodedIx[]; removed: DecodedIx[]; changed: Array<{ before: DecodedIx; after: DecodedIx }> } {
  const left = [...before.instructions];
  const added: DecodedIx[] = [];
  for (const ix of after.instructions) {
    const i = left.findIndex((b) => same(b, ix));
    if (i >= 0) left.splice(i, 1);
    else added.push(ix);
  }
  // An added instruction for the same program (and, for Compute Budget, the same tag) as a removed one is a change.
  const changed: Array<{ before: DecodedIx; after: DecodedIx }> = [];
  for (let i = added.length - 1; i >= 0; i--) {
    const j = left.findIndex((b) => b.program === added[i].program && (b.program !== COMPUTE_BUDGET || b.data.slice(0, 2) === added[i].data.slice(0, 2)));
    if (j >= 0) {
      changed.unshift({ before: left[j], after: added[i] });
      left.splice(j, 1);
      added.splice(i, 1);
    }
  }
  return { added, removed: left, changed };
}
