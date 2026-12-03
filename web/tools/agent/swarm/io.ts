/**
 * The chain as the swarm sees it: read balances and Swig wallets, send
 * transactions. One implementation talks to Solana RPC; the LiteSVM test
 * supplies another, so the same code paths run against the real programs.
 */
import { Connection, Keypair, PublicKey, Transaction } from "@solana/web3.js";
import { fetchNullableSwig, Swig } from "@swig-wallet/classic";
import { ChainSource } from "../../../src/lib/chain";
import { measureSlotSeconds, swigRefusal } from "../../../src/lib/mandate";
import { countingFetch, isLocalUrl } from "./health";

/** Devnet's genesis hash: the swarm refuses to run anywhere else. */
export const DEVNET_GENESIS = "EtWTRABZaYq6iMfeYKouRu166VU2xqa1wcaWoxPkrZBG";

/** Why the swarm must not run here, or null on devnet (both the RPC's genesis hash and the gateway's cluster must say so). */
export function devnetRefusal(genesisHash: string | null, gatewayCluster: string | null): string | null {
  if (genesisHash !== DEVNET_GENESIS) return `The RPC is not Solana devnet (genesis hash ${genesisHash ?? "unknown"}). The swarm is a devnet test apparatus and runs nowhere else.`;
  if (gatewayCluster !== "devnet") return `The gateway reports cluster "${gatewayCluster ?? "unknown"}", not devnet. The swarm runs only against a devnet gateway.`;
  return null;
}

/** SWARM_ENABLE=0 (or false/off/no) turns the swarm off. */
export function swarmDisabled(env: Record<string, string | undefined>): boolean {
  const v = (env.SWARM_ENABLE ?? "").trim().toLowerCase();
  return v === "0" || v === "false" || v === "off" || v === "no";
}

export interface SendResult {
  signature: string | null;
  simulated: boolean;
  units?: number;
}

export interface ChainIO {
  chain: ChainSource;
  genesisHash(): Promise<string>;
  slot(): Promise<bigint>;
  slotSeconds(): Promise<number>;
  swig(config: PublicKey): Promise<Swig | null>;
  lamports(k: PublicKey): Promise<bigint>;
  /** Token amount of an SPL token account (0 when it does not exist). */
  tokens(account: PublicKey): Promise<bigint>;
  /** Several accounts at once (null where missing): a few RPC calls instead of one per account. */
  many(keys: PublicKey[]): Promise<({ lamports: bigint; data: Uint8Array } | null)[]>;
  /** Set the blockhash, sign (first signer pays), send and confirm, or only simulate when dryRun. */
  submit(tx: Transaction, signers: Keypair[], dryRun?: boolean): Promise<SendResult>;
  /** Ask the cluster's faucet for SOL (devnet airdrop); returns the signature. */
  airdrop(to: PublicKey, lamports: number): Promise<string>;
}

/** How long a balance or wallet read is reused within the swarm (see RpcIO.reads). */
const READ_TTL_MS = 15_000;

export class RpcIO implements ChainIO {
  readonly connection: Connection;
  readonly chain: ChainSource;
  private slotSecs: { at: number; v: number } | null = null;
  /**
   * Reads of balances and wallet accounts, kept for READ_TTL_MS and dropped on
   * every send: one tick asks for the same account several times, and each ask
   * is a billed RPC call. A send is the swarm's own change, so after one the
   * next read goes to the chain.
   */
  private reads = new Map<string, { at: number; v: Promise<unknown> }>();
  private memo<T>(key: string, ttlMs: number, read: () => Promise<T>): Promise<T> {
    const hit = this.reads.get(key);
    if (hit && Date.now() - hit.at < ttlMs) return hit.v as Promise<T>;
    const v = read();
    this.reads.set(key, { at: Date.now(), v });
    // A failed read is not kept.
    v.catch(() => this.reads.get(key)?.v === v && this.reads.delete(key));
    return v;
  }
  /** `wsUrl`: where confirmations subscribe (needed when `rpcUrl` is the gateway's localhost endpoint, which has no WebSocket). */
  constructor(rpcUrl: string, wsUrl?: string) {
    // Counted for the health page (RPC plans bill per call).
    this.connection = new Connection(rpcUrl, { commitment: "confirmed", fetch: countingFetch(fetch, isLocalUrl(rpcUrl)), wsEndpoint: wsUrl });
    this.chain = new ChainSource(this.connection);
  }
  genesisHash() {
    return this.connection.getGenesisHash();
  }
  async slot() {
    // Slots tick every ~0.4 s; a second-old slot is fine for mandate windows and order batches.
    return BigInt(await this.memo("slot", 1_000, () => this.connection.getSlot("confirmed")));
  }
  async slotSeconds() {
    if (!this.slotSecs || Date.now() - this.slotSecs.at > 3_600_000) this.slotSecs = { at: Date.now(), v: await measureSlotSeconds(this.connection) };
    return this.slotSecs.v;
  }
  swig(config: PublicKey) {
    return this.memo(`swig:${config.toBase58()}`, READ_TTL_MS, () => fetchNullableSwig(this.connection, config));
  }
  async lamports(k: PublicKey) {
    return BigInt(await this.memo(`sol:${k.toBase58()}`, READ_TTL_MS, () => this.connection.getBalance(k, "confirmed")));
  }
  async tokens(account: PublicKey) {
    const info = await this.memo(`acct:${account.toBase58()}`, READ_TTL_MS, () => this.connection.getAccountInfo(account, "confirmed"));
    return info && info.data.length >= 72 ? Buffer.from(info.data).readBigUInt64LE(64) : 0n;
  }
  async many(keys: PublicKey[]) {
    const out: ({ lamports: bigint; data: Uint8Array } | null)[] = [];
    for (let i = 0; i < keys.length; i += 100) {
      const infos = await this.connection.getMultipleAccountsInfo(keys.slice(i, i + 100), "confirmed");
      out.push(...infos.map((a) => (a ? { lamports: BigInt(a.lamports), data: Uint8Array.from(a.data) } : null)));
    }
    return out;
  }
  async submit(tx: Transaction, signers: Keypair[], dryRun = false): Promise<SendResult> {
    if (!dryRun) this.reads.clear();
    const { blockhash, lastValidBlockHeight } = await this.connection.getLatestBlockhash("confirmed");
    tx.recentBlockhash = blockhash;
    tx.lastValidBlockHeight = lastValidBlockHeight;
    tx.feePayer ??= signers[0].publicKey;
    tx.sign(...signers);
    if (dryRun) {
      const sim = await this.connection.simulateTransaction(tx);
      const logs = sim.value.logs ?? [];
      if (sim.value.err) throw new Error(swigRefusal(logs.join("\n")) ?? `simulation failed: ${JSON.stringify(sim.value.err)} ${logs.slice(-3).join(" | ")}`);
      return { signature: null, simulated: true, units: sim.value.unitsConsumed };
    }
    try {
      const signature = await this.connection.sendRawTransaction(tx.serialize(), { preflightCommitment: "confirmed", maxRetries: 5 });
      const res = await this.connection.confirmTransaction({ signature, blockhash, lastValidBlockHeight }, "confirmed");
      if (res.value.err) throw new Error(JSON.stringify(res.value.err));
      this.reads.clear();
      return { signature, simulated: false };
    } catch (e) {
      const logs = (e as { logs?: string[] }).logs?.join("\n") ?? "";
      const msg = e instanceof Error ? e.message : String(e);
      throw new Error(swigRefusal(`${msg}\n${logs}`) ?? `${msg.split("\n")[0].slice(0, 300)}${logs ? ` | ${logs.split("\n").slice(-2).join(" | ")}` : ""}`);
    }
  }
  airdrop(to: PublicKey, lamports: number) {
    return this.connection.requestAirdrop(to, lamports);
  }
}
