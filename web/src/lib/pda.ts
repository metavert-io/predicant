/** Every Predicant address, derived locally (same seeds as crates/predicant-sdk/src/pda.rs). */
import { sha256 } from "@noble/hashes/sha2";
import { PublicKey } from "@solana/web3.js";
import { addressBytes } from "./eventspec";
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

/** A web-proof market's evidence record. */
export const webProofPda = byMarket("webproof");
export const priceReadingsPda = byMarket("readings");

/** A registered witness, by its 20-byte (Ethereum-style) address. */
export function witnessPda(address: string | Uint8Array): PublicKey {
  return find([enc("witness"), typeof address === "string" ? addressBytes(address) : address]);
}

/** Marks a listed witness as paid for a market: ["receipt", "witness-pay", market, address]. */
export function witnessPayReceiptPda(market: PublicKey, address: string): PublicKey {
  return find([enc("receipt"), enc("witness-pay"), market.toBytes(), addressBytes(address)]);
}

/** sha256 of a host, lowercased: what a web source's record is keyed by. */
export function hostHash(host: string): Uint8Array {
  return sha256(enc(host.toLowerCase()));
}

/** A web source's public observation record, one per host. */
export function sourcePda(host: string): PublicKey {
  return find([enc("source"), hostHash(host)]);
}

export function ata(owner: PublicKey, mint: PublicKey, tokenProgram: PublicKey): PublicKey {
  return PublicKey.findProgramAddressSync([owner.toBytes(), tokenProgram.toBytes(), mint.toBytes()], ATA_PROGRAM)[0];
}

/** An owner's YES or NO token account (outcome tokens are Token-2022). */
export function outcomeAta(owner: PublicKey, outcomeMint: PublicKey): PublicKey {
  return ata(owner, outcomeMint, TOKEN_2022_PROGRAM);
}
