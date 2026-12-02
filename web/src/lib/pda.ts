/** Every Predicant address, derived locally (same seeds as crates/predicant-sdk/src/pda.rs). */
import { PublicKey } from "@solana/web3.js";
import { ATA_PROGRAM, PROGRAM_ID, TOKEN_2022_PROGRAM } from "./constants";

const enc = (s: string) => new TextEncoder().encode(s);

function find(seeds: Uint8Array[]): PublicKey {
  return PublicKey.findProgramAddressSync(seeds, PROGRAM_ID)[0];
}

function u64le(n: bigint | number): Uint8Array {
  const out = new Uint8Array(8);
  let x = BigInt(n);
  for (let i = 0; i < 8; i++) {
    out[i] = Number(x & 0xffn);
    x >>= 8n;
  }
  return out;
}

export function marketPda(eventId: Uint8Array, creator: PublicKey): PublicKey {
  return find([enc("market"), eventId, creator.toBytes()]);
}

const byMarket = (seed: string) => (market: PublicKey) => find([enc(seed), market.toBytes()]);

export const yesMintPda = byMarket("yes");
export const noMintPda = byMarket("no");
export const vaultPda = byMarket("vault");
export const feeVaultPda = byMarket("fees");
export const escrowPda = byMarket("escrow");
export const escrowYesPda = byMarket("escrow_yes");
export const escrowNoPda = byMarket("escrow_no");

export function batchPda(market: PublicKey, id: bigint | number): PublicKey {
  return find([enc("batch"), market.toBytes(), u64le(id)]);
}

export function bondPda(market: PublicKey, round: number): PublicKey {
  return find([enc("bond"), market.toBytes(), Uint8Array.of(round)]);
}

export function votePda(market: PublicKey, voter: PublicKey): PublicKey {
  return find([enc("vote"), market.toBytes(), voter.toBytes()]);
}

export function ata(owner: PublicKey, mint: PublicKey, tokenProgram: PublicKey): PublicKey {
  return PublicKey.findProgramAddressSync([owner.toBytes(), tokenProgram.toBytes(), mint.toBytes()], ATA_PROGRAM)[0];
}

/** An owner's YES or NO token account (outcome tokens are Token-2022). */
export function outcomeAta(owner: PublicKey, outcomeMint: PublicKey): PublicKey {
  return ata(owner, outcomeMint, TOKEN_2022_PROGRAM);
}
