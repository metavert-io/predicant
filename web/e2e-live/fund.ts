/**
 * Funding for the live end-to-end tests (web/e2e-live, and the real-extension
 * tests that import this file).
 *
 *   newRunWallet({ sol, pusdc })  a fresh wallet for this run, with SOL from the
 *                                 test treasury and pUSDC (the treasury's reserve,
 *                                 or one claim through the gateway's faucet)
 *   sweep(kp)                     the run wallet's pUSDC back to the treasury's
 *                                 reserve, its other token accounts burned and
 *                                 closed, and its SOL (rent included) back to the treasury
 *
 * Run wallets are not random: each is derived from the treasury key (HKDF-SHA256,
 * label "<lane>/<index>"), and the public keys of every index are listed in
 * web/e2e-live/known-keys.txt, which the deployment adds to the gateway's known
 * keys, so /v1/stats counts them as "ours". A run takes an index with no
 * transaction history yet, so every run starts with a fresh wallet (one that
 * can still earn badges) and none of them counts as an outside user. A killed
 * run loses nothing: `npm run e2e:live:sweep` finds and sweeps leftovers.
 *
 * Devnet only: refuses to start unless the gateway's /v1/health and the RPC's
 * genesis hash both say devnet. Never logs a secret key; only addresses.
 *
 * Env:
 *   PREDICANT_E2E_TREASURY  path of the treasury keypair file (a JSON byte array);
 *                           default ~/.config/predicant/devnet/e2e-treasury.json
 *   PREDICANT_E2E_URL       the deployment (web app + gateway); default https://predicant.metavert.io
 *   PREDICANT_E2E_RPC       Solana RPC for the helpers' few direct calls; default devnet's
 *                           public endpoint (not the deployment's billed RPC)
 */
import { readFileSync } from "node:fs";
import { homedir } from "node:os";
import { join } from "node:path";
import { hkdf } from "@noble/hashes/hkdf";
import { sha256 } from "@noble/hashes/sha2";
import { Connection, Keypair, LAMPORTS_PER_SOL, PublicKey, SystemProgram, Transaction, TransactionInstruction } from "@solana/web3.js";

export const DEVNET_GENESIS = "EtWTRABZaYq6iMfeYKouRu166VU2xqa1wcaWoxPkrZBG";
const TOKEN_PROGRAM = new PublicKey("TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA");
const TOKEN_2022_PROGRAM = new PublicKey("TokenzQdBNbLqP5VEhdkAS6EPFLC1PHnBqCXEpPxuEb");
const ATA_PROGRAM = new PublicKey("ATokenGPvbdGVxr1b2hvZbsiqW5xWH25efTNsLJA8knL");
/** Rent of a classic token account (165 bytes). */
const ATA_RENT = 2_039_280;

/** Run wallets per lane. Raise it (and regenerate known-keys.txt) when a lane fills up. */
export const POOL_SIZE = 1024;
/** Lanes keep concurrent suites apart: "live" for web/e2e-live, "wallets" for the real-extension tests. */
export const LANES = ["live", "wallets"] as const;
export type Lane = (typeof LANES)[number];
const SALT = new TextEncoder().encode("predicant-e2e-run-wallet-v1");

export const baseUrl = (): string => (process.env.PREDICANT_E2E_URL ?? "https://predicant.metavert.io").replace(/\/+$/, "");
export const rpcUrl = (): string => process.env.PREDICANT_E2E_RPC ?? "https://api.devnet.solana.com";
export const treasuryPath = (): string => process.env.PREDICANT_E2E_TREASURY ?? join(homedir(), ".config/predicant/devnet/e2e-treasury.json");

/** Every RPC call the helpers make in this process, by method (reported at the end of a run). */
export const rpcCalls: Record<string, number> = {};
const countingFetch: typeof fetch = async (input, init) => {
  try {
    const body = JSON.parse(String(init?.body ?? "{}"));
    for (const r of Array.isArray(body) ? body : [body]) rpcCalls[r.method] = (rpcCalls[r.method] ?? 0) + 1;
  } catch {
    /* not JSON */
  }
  return fetch(input, init);
};

/**
 * The treasury's own account of what this process sent out and got back
 * (lamports: transfers, fees, token-account rent), so a run's cost doesn't depend
 * on the treasury's balance, which other suites may be using at the same time.
 */
export const ledger = { out: 0, in: 0 };

let conn: Connection | null = null;
export function connection(): Connection {
  conn ??= new Connection(rpcUrl(), { commitment: "confirmed", fetch: countingFetch, disableRetryOnRateLimit: true });
  return conn;
}

/** Retry a call refused with 429 (the public endpoint's per-connection limit), backing off. */
export async function retry<T>(fn: () => Promise<T>, tries = 5): Promise<T> {
  for (let i = 0; ; i++) {
    try {
      return await fn();
    } catch (e) {
      if (i + 1 >= tries || !/429|Too Many Requests|rate limit/i.test(String(e))) throw e;
      await new Promise((r) => setTimeout(r, 1_500 * 2 ** i));
    }
  }
}

/** The treasury keypair (devnet only). Its secret never leaves this process. */
export function loadTreasury(): Keypair {
  const path = treasuryPath();
  let bytes: number[];
  try {
    bytes = JSON.parse(readFileSync(path, "utf8"));
  } catch {
    throw new Error(`No e2e treasury keypair at ${path} (set PREDICANT_E2E_TREASURY).`);
  }
  return Keypair.fromSecretKey(Uint8Array.from(bytes));
}

/** The run wallet at `index` of `lane`: the same treasury always gives the same keys. */
export function runWalletAt(treasury: Keypair, lane: Lane, index: number): Keypair {
  if (!Number.isInteger(index) || index < 0 || index >= POOL_SIZE) throw new Error(`run wallet index out of range: ${index}`);
  return Keypair.fromSeed(hkdf(sha256, treasury.secretKey.subarray(0, 32), SALT, new TextEncoder().encode(`${lane}/${index}`), 32));
}

interface Health {
  cluster?: string;
  collateral_mint?: string;
  commit?: string;
}

/** Refuse anything but devnet: the gateway's /v1/health and the RPC's genesis hash must both say so. */
export async function assertDevnet(): Promise<Health> {
  const res = await fetch(`${baseUrl()}/v1/health`);
  if (!res.ok) throw new Error(`${baseUrl()}/v1/health answered ${res.status}`);
  const h = (await res.json()) as Health;
  if (h.cluster !== "devnet") throw new Error(`Refusing to run: ${baseUrl()} says cluster ${JSON.stringify(h.cluster)}, not devnet.`);
  const genesis = await retry(() => connection().getGenesisHash());
  if (genesis !== DEVNET_GENESIS) throw new Error(`Refusing to run: the RPC's genesis hash ${genesis} isn't devnet's.`);
  if (h.collateral_mint) mintCache = new PublicKey(h.collateral_mint);
  return h;
}

/** Sign with `signers` (the first pays), send through the helpers' RPC and wait for confirmation. */
export async function sendAndConfirm(tx: Transaction, signers: Keypair[]): Promise<string> {
  const c = connection();
  const { blockhash, lastValidBlockHeight } = await retry(() => c.getLatestBlockhash("confirmed"));
  tx.recentBlockhash = blockhash;
  tx.feePayer ??= signers[0].publicKey;
  tx.sign(...signers);
  const wire = tx.serialize();
  const sig = await retry(() => c.sendRawTransaction(wire, { preflightCommitment: "confirmed" }));
  await waitFor(sig, lastValidBlockHeight);
  return sig;
}

/** Poll one signature to confirmed (one call every 1.5 s; no websocket). */
async function waitFor(sig: string, lastValidBlockHeight?: number, timeoutMs = 90_000): Promise<void> {
  const c = connection();
  const end = Date.now() + timeoutMs;
  for (let n = 0; Date.now() < end; n++) {
    await new Promise((r) => setTimeout(r, n === 0 ? 1_000 : 1_500));
    // The public endpoint rate-limits by connection: a refused poll just waits for the next.
    const st = await c
      .getSignatureStatuses([sig])
      .then((r) => r.value[0])
      .catch(() => undefined);
    if (st?.err) throw new Error(`transaction ${sig} failed: ${JSON.stringify(st.err)}`);
    if (st && (st.confirmationStatus === "confirmed" || st.confirmationStatus === "finalized")) return;
    if (lastValidBlockHeight && n > 0 && n % 10 === 0 && (await c.getBlockHeight("confirmed").catch(() => 0)) > lastValidBlockHeight) {
      throw new Error(`transaction ${sig} expired before it landed`);
    }
  }
  throw new Error(`transaction ${sig} not confirmed in ${timeoutMs / 1000} s`);
}

/** A run wallet with no history yet: random indexes until one is unused. */
async function freshIndex(treasury: Keypair, lane: Lane): Promise<{ index: number; kp: Keypair }> {
  for (let tries = 0; tries < 24; tries++) {
    const index = Math.floor(Math.random() * POOL_SIZE);
    const kp = runWalletAt(treasury, lane, index);
    const used = await retry(() => connection().getSignaturesForAddress(kp.publicKey, { limit: 1 }));
    if (used.length === 0) return { index, kp };
  }
  throw new Error(`No unused run wallet found in lane ${lane}: raise POOL_SIZE and regenerate known-keys.txt.`);
}

export interface FaucetClaim {
  signature: string;
  amount: number;
  sol_sent: number;
}

/** Claim pUSDC through the gateway's faucet (POST /v1/faucet) and wait for it to land. */
export async function claimFaucet(owner: string): Promise<FaucetClaim> {
  const res = await fetch(`${baseUrl()}/v1/faucet`, { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify({ owner }) });
  const body = (await res.json().catch(() => ({}))) as FaucetClaim & { error?: string };
  if (!res.ok) throw new Error(`faucet answered ${res.status}: ${body.error ?? JSON.stringify(body)}`);
  await waitFor(body.signature);
  return body;
}

// ---- pUSDC (a classic SPL token) ----

let mintCache: PublicKey | null = null;
/** The deployment's pUSDC mint (from /v1/health). */
export async function cashMint(): Promise<PublicKey> {
  if (mintCache) return mintCache;
  const h = (await (await fetch(`${baseUrl()}/v1/health`)).json()) as Health;
  if (!h.collateral_mint) throw new Error("The gateway names no collateral mint.");
  mintCache = new PublicKey(h.collateral_mint);
  return mintCache;
}

export function cashAccount(owner: PublicKey, mint: PublicKey): PublicKey {
  return PublicKey.findProgramAddressSync([owner.toBuffer(), TOKEN_PROGRAM.toBuffer(), mint.toBuffer()], ATA_PROGRAM)[0];
}

function createAtaIdempotentIx(payer: PublicKey, owner: PublicKey, mint: PublicKey): TransactionInstruction {
  return new TransactionInstruction({
    programId: ATA_PROGRAM,
    keys: [
      { pubkey: payer, isSigner: true, isWritable: true },
      { pubkey: cashAccount(owner, mint), isSigner: false, isWritable: true },
      { pubkey: owner, isSigner: false, isWritable: false },
      { pubkey: mint, isSigner: false, isWritable: false },
      { pubkey: SystemProgram.programId, isSigner: false, isWritable: false },
      { pubkey: TOKEN_PROGRAM, isSigner: false, isWritable: false },
    ],
    data: Buffer.from([1]),
  });
}

/** Transfer (3), Burn (8) and CloseAccount (9): the same layout in Token and Token-2022. */
function amountIx(tag: 3 | 8, program: PublicKey, a: PublicKey, b: PublicKey, owner: PublicKey, amount: bigint): TransactionInstruction {
  const data = Buffer.alloc(9);
  data[0] = tag;
  data.writeBigUInt64LE(amount, 1);
  return new TransactionInstruction({
    programId: program,
    keys: [
      { pubkey: a, isSigner: false, isWritable: true },
      { pubkey: b, isSigner: false, isWritable: true },
      { pubkey: owner, isSigner: true, isWritable: false },
    ],
    data,
  });
}
function closeIx(program: PublicKey, account: PublicKey, dest: PublicKey, owner: PublicKey): TransactionInstruction {
  return new TransactionInstruction({
    programId: program,
    keys: [
      { pubkey: account, isSigner: false, isWritable: true },
      { pubkey: dest, isSigner: false, isWritable: true },
      { pubkey: owner, isSigner: true, isWritable: false },
    ],
    data: Buffer.from([9]),
  });
}

/** The treasury's pUSDC reserve (base units): what earlier runs' sweeps brought back. */
export async function treasuryCash(): Promise<bigint> {
  const mint = await cashMint();
  const r = await retry(() => connection().getTokenAccountBalance(cashAccount(loadTreasury().publicKey, mint))).catch(() => null);
  return r ? BigInt(r.value.amount) : 0n;
}

/**
 * Give `owner` `pusdc` pUSDC: from the treasury's reserve when it holds enough
 * (every sweep brings a run's pUSDC back there), otherwise one faucet claim (100
 * pUSDC; the faucet allows three claims an hour from one client address).
 */
export async function fundCash(owner: PublicKey, pusdc: number): Promise<"treasury" | "faucet"> {
  const mint = await cashMint();
  const amount = BigInt(Math.round(pusdc * 1e6));
  if ((await treasuryCash()) >= amount) {
    const treasury = loadTreasury();
    const fresh = !(await retry(() => connection().getAccountInfo(cashAccount(owner, mint))));
    ledger.out += 5_000 + (fresh ? ATA_RENT : 0);
    await sendAndConfirm(
      new Transaction().add(
        createAtaIdempotentIx(treasury.publicKey, owner, mint),
        amountIx(3, TOKEN_PROGRAM, cashAccount(treasury.publicKey, mint), cashAccount(owner, mint), treasury.publicKey, amount),
      ),
      [treasury],
    );
    return "treasury";
  }
  await claimFaucet(owner.toBase58());
  return "faucet";
}

export interface RunWallet {
  keypair: Keypair;
  address: string;
  lane: Lane;
  index: number;
  /** Lamports sent from the treasury. */
  funded: number;
  /** Where its pUSDC came from (null: none asked for). */
  cash: "treasury" | "faucet" | null;
}

/**
 * A fresh wallet for this run: `sol` SOL from the treasury, then (when `pusdc`
 * is above 0) that much pUSDC from the treasury's reserve, or one faucet claim
 * (100 pUSDC) when the reserve is short. The wallet holds SOL before any claim,
 * so the faucet never sends it the project's SOL.
 */
export async function newRunWallet(opts: { sol: number; pusdc?: number; lane?: Lane }): Promise<RunWallet> {
  await assertDevnet();
  const lane = opts.lane ?? "live";
  const treasury = loadTreasury();
  const lamports = Math.round(opts.sol * LAMPORTS_PER_SOL);
  const have = await retry(() => connection().getBalance(treasury.publicKey));
  if (have < lamports + 10_000_000) {
    throw new Error(`The e2e treasury ${treasury.publicKey.toBase58()} holds ${have / LAMPORTS_PER_SOL} SOL; a run needs ${opts.sol}. Top it up (docs/OPS.md).`);
  }
  const { index, kp } = await freshIndex(treasury, lane);
  ledger.out += lamports + 5_000;
  await sendAndConfirm(new Transaction().add(SystemProgram.transfer({ fromPubkey: treasury.publicKey, toPubkey: kp.publicKey, lamports })), [treasury]);
  const cash = opts.pusdc && opts.pusdc > 0 ? await fundCash(kp.publicKey, opts.pusdc) : null;
  return { keypair: kp, address: kp.publicKey.toBase58(), lane, index, funded: lamports, cash };
}

export interface SweepResult {
  /** Lamports sent back to the treasury in the last transfer (token-account rent comes back separately). */
  returned: number;
  /** Lamports of token-account rent returned to the treasury. */
  rentReturned: number;
  /** pUSDC (base units) returned to the treasury's reserve. */
  cash: bigint;
  closedAccounts: number;
  /** What couldn't be closed, in words. */
  left: string[];
}

/**
 * Give back everything the run wallet can: its pUSDC to the treasury's reserve,
 * every other token (outcome shares, a badge: test tokens with no value) burned,
 * every token account closed (rent to the treasury), then the SOL that's left,
 * less the fee. Accounts only the program can close (a market the run created,
 * its receipts) keep their rent. One account that won't close doesn't stop the rest.
 */
export async function sweep(kp: Keypair): Promise<SweepResult> {
  const c = connection();
  const treasury = loadTreasury().publicKey;
  const owner = kp.publicKey;
  const mint = await cashMint();
  const res: SweepResult = { returned: 0, rentReturned: 0, cash: 0n, closedAccounts: 0, left: [] };
  const groups: TransactionInstruction[][] = [];
  const rents: number[] = [];
  for (const program of [TOKEN_PROGRAM, TOKEN_2022_PROGRAM]) {
    const accts = await retry(() => c.getParsedTokenAccountsByOwner(owner, { programId: program })).catch(() => ({ value: [] }));
    for (const a of accts.value) {
      const info = (a.account.data as { parsed?: { info?: { mint: string; tokenAmount?: { amount: string } } } }).parsed?.info;
      if (!info) continue;
      const amount = BigInt(info.tokenAmount?.amount ?? "0");
      const g: TransactionInstruction[] = [];
      if (amount > 0n && program.equals(TOKEN_PROGRAM) && info.mint === mint.toBase58()) {
        g.push(createAtaIdempotentIx(owner, treasury, mint), amountIx(3, program, a.pubkey, cashAccount(treasury, mint), owner, amount));
        res.cash += amount;
      } else if (amount > 0n) {
        g.push(amountIx(8, program, a.pubkey, new PublicKey(info.mint), owner, amount));
      }
      g.push(closeIx(program, a.pubkey, treasury, owner));
      groups.push(g);
      rents.push(a.account.lamports);
    }
  }
  // Several accounts per transaction; if one transaction fails, its accounts are tried one by one.
  const send = async (gs: TransactionInstruction[][], rent: number[]) => {
    await sendAndConfirm(new Transaction().add(...gs.flat()), [kp]);
    res.closedAccounts += gs.length;
    res.rentReturned += rent.reduce((a, b) => a + b, 0);
  };
  for (let i = 0; i < groups.length; i += 4) {
    const batch = groups.slice(i, i + 4);
    try {
      await send(batch, rents.slice(i, i + 4));
    } catch {
      for (const [j, g] of batch.entries()) {
        try {
          await send([g], [rents[i + j]]);
        } catch (e) {
          const cashPart = g.some((ix) => ix.data[0] === 3);
          if (cashPart) res.cash = 0n;
          res.left.push(`a token account (${String(e).slice(0, 140)})`);
        }
      }
    }
  }
  const lamports = await retry(() => c.getBalance(owner));
  const fee = 5_000;
  if (lamports > fee) {
    await sendAndConfirm(new Transaction().add(SystemProgram.transfer({ fromPubkey: owner, toPubkey: treasury, lamports: lamports - fee })), [kp]);
    res.returned = lamports - fee;
  }
  ledger.in += res.returned + res.rentReturned;
  return res;
}
