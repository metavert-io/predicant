/**
 * A per-run devnet wallet, funded from the e2e test treasury, and a sweep that returns what is
 * left. TEMPORARY: a private copy with the same signature as web/e2e-live/fund.ts (Tier 1), to
 * be replaced by an import from there once that lands on main.
 *
 * - SOL comes from the treasury (PREDICANT_E2E_TREASURY, default
 *   ~/.config/predicant/devnet/e2e-treasury.json). Devnet only: the RPC's genesis hash is checked.
 * - pUSDC comes from the treasury's own pUSDC account. When it runs short, the treasury claims
 *   from the live faucet (POST /v1/faucet: 100 pUSDC, one claim per wallet an hour and three per
 *   IP address an hour), so a run normally makes no faucet claim at all.
 * - sweep() sends the pUSDC back to the treasury, burns every other token (shares, badges: none
 *   has value), closes the token accounts for their rent and sends all the SOL back.
 *
 * No secret key is ever printed or written anywhere.
 */
import { Connection, Keypair, LAMPORTS_PER_SOL, PublicKey, SystemProgram, Transaction, TransactionInstruction, sendAndConfirmTransaction } from "@solana/web3.js";
import { readFileSync } from "node:fs";
import { homedir } from "node:os";
import { join } from "node:path";

export const DEVNET_GENESIS = "EtWTRABZaYq6iMfeYKouRu166VU2xqa1wcaWoxPkrZBG";
const TOKEN_PROGRAM = new PublicKey("TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA");
const TOKEN_2022_PROGRAM = new PublicKey("TokenzQdBNbLqP5VEhdkAS6EPFLC1PHnBqCXEpPxuEb");
const ATA_PROGRAM = new PublicKey("ATokenGPvbdGVxr1b2hvZbsiqW5xWH25efTNsLJA8knL");

export const RPC_URL = process.env.PREDICANT_E2E_RPC ?? "https://api.devnet.solana.com";
export const SITE_URL = (process.env.PREDICANT_E2E_SITE ?? "https://predicant.metavert.io").replace(/\/+$/, "");
/** The most SOL one run wallet may take from the treasury. */
const MAX_SOL = 0.1;

let conn: Connection | null = null;
export function connection(): Connection {
  conn ??= new Connection(RPC_URL, "confirmed");
  return conn;
}

function treasury(): Keypair {
  const path = process.env.PREDICANT_E2E_TREASURY ?? join(homedir(), ".config", "predicant", "devnet", "e2e-treasury.json");
  return Keypair.fromSecretKey(Uint8Array.from(JSON.parse(readFileSync(path, "utf8"))));
}

async function assertDevnet(): Promise<void> {
  const genesis = await connection().getGenesisHash();
  if (genesis !== DEVNET_GENESIS) throw new Error(`refusing to fund: ${RPC_URL} is not devnet`);
}

const u64 = (n: bigint) => {
  const b = Buffer.alloc(8);
  b.writeBigUInt64LE(n);
  return b;
};

/** The site's collateral (pUSDC) mint, as its gateway reports it. */
export async function collateralMint(): Promise<PublicKey> {
  const health = (await (await fetch(`${SITE_URL}/v1/health`)).json()) as { collateral_mint: string };
  return new PublicKey(health.collateral_mint);
}

/** The associated token account of `owner` for `mint` (classic token program). */
function ata(owner: PublicKey, mint: PublicKey): PublicKey {
  return PublicKey.findProgramAddressSync([owner.toBuffer(), TOKEN_PROGRAM.toBuffer(), mint.toBuffer()], ATA_PROGRAM)[0];
}

/** Create `owner`'s token account for `mint` if it's missing, paid by `payer`. */
function createAtaIdempotent(payer: PublicKey, owner: PublicKey, mint: PublicKey): TransactionInstruction {
  return new TransactionInstruction({
    programId: ATA_PROGRAM,
    keys: [
      { pubkey: payer, isSigner: true, isWritable: true },
      { pubkey: ata(owner, mint), isSigner: false, isWritable: true },
      { pubkey: owner, isSigner: false, isWritable: false },
      { pubkey: mint, isSigner: false, isWritable: false },
      { pubkey: SystemProgram.programId, isSigner: false, isWritable: false },
      { pubkey: TOKEN_PROGRAM, isSigner: false, isWritable: false },
    ],
    data: Buffer.from([1]),
  });
}

/** SPL Transfer (tag 3). */
function tokenTransfer(from: PublicKey, to: PublicKey, owner: PublicKey, amount: bigint): TransactionInstruction {
  return new TransactionInstruction({
    programId: TOKEN_PROGRAM,
    keys: [
      { pubkey: from, isSigner: false, isWritable: true },
      { pubkey: to, isSigner: false, isWritable: true },
      { pubkey: owner, isSigner: true, isWritable: false },
    ],
    data: Buffer.concat([Buffer.from([3]), u64(amount)]),
  });
}

/** SPL Burn (tag 8). */
function tokenBurn(programId: PublicKey, account: PublicKey, mint: PublicKey, owner: PublicKey, amount: bigint): TransactionInstruction {
  return new TransactionInstruction({
    programId,
    keys: [
      { pubkey: account, isSigner: false, isWritable: true },
      { pubkey: mint, isSigner: false, isWritable: true },
      { pubkey: owner, isSigner: true, isWritable: false },
    ],
    data: Buffer.concat([Buffer.from([8]), u64(amount)]),
  });
}

/** SPL CloseAccount (tag 9): the rent goes to `owner`. */
function tokenClose(programId: PublicKey, account: PublicKey, owner: PublicKey): TransactionInstruction {
  return new TransactionInstruction({
    programId,
    keys: [
      { pubkey: account, isSigner: false, isWritable: true },
      { pubkey: owner, isSigner: false, isWritable: true },
      { pubkey: owner, isSigner: true, isWritable: false },
    ],
    data: Buffer.from([9]),
  });
}

async function tokenBalance(account: PublicKey): Promise<bigint> {
  const r = await connection().getTokenAccountBalance(account).catch(() => null);
  return r ? BigInt(r.value.amount) : 0n;
}

/**
 * A fresh keypair with `sol` SOL and `pusdc` pUSDC from the treasury, both in one transaction.
 * On any failure the new wallet is swept back before the error is thrown.
 */
export async function newRunWallet({ sol, pusdc }: { sol: number; pusdc: number }): Promise<Keypair> {
  if (!(sol > 0 && sol <= MAX_SOL)) throw new Error(`sol must be in (0, ${MAX_SOL}]`);
  if (!(pusdc >= 0 && pusdc <= 100)) throw new Error("pusdc must be in [0, 100]");
  await assertDevnet();
  const from = treasury();
  const kp = Keypair.generate();
  try {
    const tx = new Transaction().add(SystemProgram.transfer({ fromPubkey: from.publicKey, toPubkey: kp.publicKey, lamports: Math.round(sol * LAMPORTS_PER_SOL) }));
    if (pusdc > 0) {
      const mint = await collateralMint();
      const stock = ata(from.publicKey, mint);
      const want = BigInt(Math.round(pusdc * 1e6));
      if ((await tokenBalance(stock)) < want) {
        await claimFaucet(from.publicKey);
        for (let i = 0; i < 40 && (await tokenBalance(stock)) < want; i++) await new Promise((r) => setTimeout(r, 1500));
        if ((await tokenBalance(stock)) < want) throw new Error("the faucet's pUSDC did not reach the treasury");
      }
      tx.add(createAtaIdempotent(from.publicKey, kp.publicKey, mint), tokenTransfer(stock, ata(kp.publicKey, mint), from.publicKey, want));
    }
    await sendAndConfirmTransaction(connection(), tx, [from], { commitment: "confirmed" });
    return kp;
  } catch (e) {
    await sweep(kp).catch(() => undefined);
    throw e;
  }
}

/** One faucet claim (100 pUSDC) for `owner`. Throws with the faucet's own words when it refuses. */
async function claimFaucet(owner: PublicKey): Promise<void> {
  const res = await fetch(`${SITE_URL}/v1/faucet`, { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify({ owner: owner.toBase58() }) });
  if (!res.ok) throw new Error(`faucet refused (HTTP ${res.status}): ${(await res.text()).slice(0, 200)}`);
}

/**
 * Return what is left: pUSDC back to the treasury's stock, every other token burned (test shares
 * and badges have no value), the token accounts closed for their rent, then all SOL back to the
 * treasury. Best effort per account; returns the lamports sent back.
 */
export async function sweep(kp: Keypair): Promise<number> {
  const c = connection();
  const to = treasury().publicKey;
  const cash = await collateralMint().catch(() => null);
  for (const programId of [TOKEN_PROGRAM, TOKEN_2022_PROGRAM]) {
    const accounts = await c.getParsedTokenAccountsByOwner(kp.publicKey, { programId });
    for (const a of accounts.value) {
      const info = a.account.data.parsed.info as { mint: string; tokenAmount: { amount: string } };
      const mint = new PublicKey(info.mint);
      const amount = BigInt(info.tokenAmount.amount);
      const tx = new Transaction();
      if (amount > 0n && cash && mint.equals(cash) && programId.equals(TOKEN_PROGRAM)) {
        tx.add(createAtaIdempotent(kp.publicKey, to, mint), tokenTransfer(a.pubkey, ata(to, mint), kp.publicKey, amount));
      } else if (amount > 0n) {
        tx.add(tokenBurn(programId, a.pubkey, mint, kp.publicKey, amount));
      }
      tx.add(tokenClose(programId, a.pubkey, kp.publicKey));
      await sendAndConfirmTransaction(c, tx, [kp], { commitment: "confirmed" }).catch((e) => console.warn(`sweep: could not close a token account: ${String(e).split("\n")[0]}`));
    }
  }
  const bal = await c.getBalance(kp.publicKey, "confirmed");
  const fee = 5_000;
  if (bal <= fee) return 0;
  const tx = new Transaction().add(SystemProgram.transfer({ fromPubkey: kp.publicKey, toPubkey: to, lamports: bal - fee }));
  await sendAndConfirmTransaction(c, tx, [kp], { commitment: "confirmed" });
  return bal - fee;
}
