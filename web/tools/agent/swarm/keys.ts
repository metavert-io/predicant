/**
 * Every swarm key comes from one secret, SWARM_SEED, so the same seed always
 * gives the same treasury, agent keys, owner keys and Swig wallets, and
 * nothing else needs storing. HKDF-SHA256 (RFC 5869) with a fixed salt and a
 * label per key:
 *
 *   treasury          ed25519 seed (pays setup and tops agents up with SOL)
 *   agent/<i>         ed25519 seed (the agent's key: signs and pays for its orders)
 *   owner/<i>         48 bytes reduced to a P-256 scalar (stands in for a person's passkey)
 *   swig-id/<i>       32 bytes, the Swig wallet's id (so its addresses are known before it exists)
 *
 * Never print a secret: only public keys and addresses leave this module.
 */
import { Keypair, PublicKey } from "@solana/web3.js";
import { mapHashToField } from "@noble/curves/abstract/modular";
import { p256 } from "@noble/curves/p256";
import { hkdf } from "@noble/hashes/hkdf";
import { sha256 } from "@noble/hashes/sha2";
import { compressP256, configAddressFor, predictedWalletAddress } from "../../../src/lib/mandate";

const SALT = new TextEncoder().encode("predicant-devnet-swarm-v1");

/** The shortest seed accepted (characters). A seed is a secret: long and random. */
export const MIN_SEED_LENGTH = 16;

export function checkSeed(seed: string | undefined): string {
  if (!seed) throw new Error("SWARM_SEED is not set. The swarm derives every key from it.");
  if (seed.length < MIN_SEED_LENGTH) throw new Error(`SWARM_SEED is too short (at least ${MIN_SEED_LENGTH} characters; use something like \`openssl rand -hex 32\`).`);
  return seed;
}

export function derive(seed: string, label: string, length = 32): Uint8Array {
  return hkdf(sha256, new TextEncoder().encode(seed), SALT, new TextEncoder().encode(label), length);
}

export const treasuryKey = (seed: string) => Keypair.fromSeed(derive(seed, "treasury"));
export const agentKey = (seed: string, i: number) => Keypair.fromSeed(derive(seed, `agent/${i}`));
export const swigId = (seed: string, i: number) => derive(seed, `swig-id/${i}`);

/** The owner's P-256 secret (a valid scalar, uniformly distributed) and its compressed public key. */
export function ownerKey(seed: string, i: number): { secret: Uint8Array; publicKey: Uint8Array } {
  const secret = mapHashToField(derive(seed, `owner/${i}`, 48), p256.CURVE.n);
  return { secret, publicKey: compressP256(p256.getPublicKey(secret, false)) };
}

export interface AgentKeys {
  index: number;
  agent: Keypair;
  owner: { secret: Uint8Array; publicKey: Uint8Array };
  swigId: Uint8Array;
  /** The Swig config account (holds the roles). */
  config: PublicKey;
  /** The Swig wallet address (holds pUSDC and SOL, places orders as `owner`). */
  wallet: PublicKey;
}

export async function agentKeys(seed: string, i: number): Promise<AgentKeys> {
  const id = swigId(seed, i);
  const config = configAddressFor(id);
  return { index: i, agent: agentKey(seed, i), owner: ownerKey(seed, i), swigId: id, config, wallet: await predictedWalletAddress(config) };
}

/**
 * The public addresses that make up the swarm, one per line with a label, in
 * the format the gateway's PREDICANT_KNOWN_KEYS_FILE reads (`#` starts a comment).
 */
export async function addressLines(seed: string, names: string[]): Promise<string[]> {
  const lines = [`${treasuryKey(seed).publicKey.toBase58()}  # swarm treasury`];
  for (let i = 0; i < names.length; i++) {
    const k = await agentKeys(seed, i);
    lines.push(`${k.agent.publicKey.toBase58()}  # swarm ${names[i]} agent key`);
    lines.push(`${k.wallet.toBase58()}  # swarm ${names[i]} wallet`);
    lines.push(`${k.config.toBase58()}  # swarm ${names[i]} wallet config`);
  }
  return lines;
}
