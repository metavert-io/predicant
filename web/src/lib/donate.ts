/** The footer's Donate window: a plain SOL transfer to the project's wallet. Pure parts, tested on their own. */
import { PublicKey, SystemProgram, Transaction } from "@solana/web3.js";
import { parseAmount } from "./format";

/** The quick amounts, in SOL. */
export const QUICK_SOL = ["0.5", "1", "5"] as const;

/** Lamports kept back for the network fee when checking the balance. */
export const FEE_ROOM = 10_000n;

/** SOL typed in the field, in lamports (9 decimals); null when it isn't a positive amount. */
export function solToLamports(text: string): bigint | null {
  const t = text.trim();
  if ((t.split(".")[1]?.length ?? 0) > 9) return null;
  const v = parseAmount(t, 9);
  return v !== null && v > 0n ? v : null;
}

/** Why this donation can't go yet, in plain words; null when it can. */
export function donationProblem(text: string, balance: number | null): string | null {
  const lamports = solToLamports(text);
  if (lamports === null) return text.trim() ? "Enter an amount in SOL, like 0.5." : "Enter an amount.";
  if (balance !== null && lamports + FEE_ROOM > BigInt(balance)) return "That's more than this wallet holds, with the network fee.";
  return null;
}

/** One SystemProgram transfer from the donor to the project. The wallet pays the fee; the blockhash is set when it's sent. */
export function donationTx(from: string, to: string, lamports: bigint): Transaction {
  const tx = new Transaction({ feePayer: new PublicKey(from) });
  tx.add(SystemProgram.transfer({ fromPubkey: new PublicKey(from), toPubkey: new PublicKey(to), lamports }));
  return tx;
}
