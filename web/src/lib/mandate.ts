/**
 * Agent mandates: a person gives an AI agent a limited budget to trade
 * Predicant markets for them, enforced on-chain by a Swig smart wallet.
 *
 *   owner   the person's passkey (P-256, Face ID / Touch ID), role 0, full control
 *   mandate a session role whose original authority is the same passkey. The
 *           passkey approves the agent's ed25519 key as the session key until
 *           an expiry slot. The role may only call the Predicant program and may
 *           spend at most `budget` of the collateral mint (and a little SOL for
 *           refundable storage deposits, see SOL_ALLOWANCE).
 *
 * Two addresses matter: the Swig config account (findSwigPda(id), holds the
 * roles) and the Swig wallet address (getSwigWalletAddress(swig)), which holds
 * SOL and owns the token accounts. Orders are placed with owner = the wallet
 * address; the Swig program signs for it when the agent's request is allowed.
 *
 * Works in the browser and in Node (the agent tool imports it).
 */
import { Connection, PublicKey, TransactionInstruction } from "@solana/web3.js";
import {
  Actions,
  findSwigPda,
  findSwigSystemAddressPdaRaw,
  getSignInstructions,
  getSwigWalletAddress,
  Swig,
  type Role,
} from "@swig-wallet/classic";
import { PROGRAM_ID } from "./constants";

export const SWIG_PROGRAM_ID = new PublicKey("swigypWHEksbC64pWKwah1WTeh9JXwx8H1rJHLdbQMB");

/** The owner's role (the passkey that created the wallet). */
export const OWNER_ROLE_ID = 0;

/**
 * SOL an agent may spend from the wallet. Opening a new batch makes the order's
 * owner pay the batch account's rent (about 0.017 SOL), which comes back to the
 * wallet when a keeper closes the batch. Swig counts it as spending, so the
 * mandate allows a small amount; it is not a fee and is not lost.
 */
export const SOL_ALLOWANCE = 50_000_000n;

/** SOL the owner puts in the wallet when creating it, for those deposits. */
export const SOL_DEPOSIT = 60_000_000n;

/** What the agent's role may do: call Predicant only, spend at most `budget` of `mint`. */
export function mandateActions(opts: { mint: PublicKey; budget: bigint; solAllowance?: bigint; programId?: PublicKey }): Actions {
  return Actions.set()
    .programLimit({ programId: opts.programId ?? PROGRAM_ID })
    .tokenLimit({ mint: opts.mint, amount: opts.budget })
    .solLimit({ amount: opts.solAllowance ?? SOL_ALLOWANCE })
    .get();
}

export function newSwigId(): Uint8Array {
  return crypto.getRandomValues(new Uint8Array(32));
}

export function configAddressFor(id: Uint8Array): PublicKey {
  return findSwigPda(id);
}

/**
 * The wallet address of a Swig that does not exist yet (new Swigs are v2 accounts,
 * whose wallet is the "swig-wallet-address" PDA of the config account). After
 * creation, prefer walletAddressOf(swig), which reads the account version.
 */
export async function predictedWalletAddress(configAddress: PublicKey): Promise<PublicKey> {
  const [addr] = await findSwigSystemAddressPdaRaw(configAddress);
  return new PublicKey(addr.toBytes());
}

export async function walletAddressOf(swig: Swig): Promise<PublicKey> {
  return getSwigWalletAddress(swig);
}

// ------------------------------------------------------------------ passkeys

/** 33-byte compressed P-256 key from a 65-byte uncompressed point (0x04 || x || y). */
export function compressP256(uncompressed: Uint8Array): Uint8Array {
  if (uncompressed.length !== 65 || uncompressed[0] !== 4) throw new Error("Expected a 65-byte uncompressed P-256 point.");
  const out = new Uint8Array(33);
  out[0] = (uncompressed[64] & 1) === 1 ? 3 : 2;
  out.set(uncompressed.subarray(1, 33), 1);
  return out;
}

/**
 * The compressed P-256 key inside the SubjectPublicKeyInfo that WebAuthn's
 * `response.getPublicKey()` returns (an EC P-256 key is always the last 65 bytes).
 */
export function p256FromSpki(spki: Uint8Array): Uint8Array {
  if (spki.length < 65) throw new Error("That passkey did not return a P-256 public key.");
  const point = spki.subarray(spki.length - 65);
  return compressP256(point);
}

// ------------------------------------------------------------------ reading

export interface MandateView {
  roleId: number;
  /** The agent's ed25519 key (the session key), or null before a session was approved. */
  agent: string | null;
  /** Collateral the agent may still spend (base units). */
  remaining: bigint;
  /** SOL the agent may still spend on refundable deposits (lamports). */
  solRemaining: bigint;
  /** Last slot the agent may act; 0 when no session was ever approved. */
  expirySlot: bigint;
  /** Longest session the passkey may approve at once, in slots. */
  maxDuration: bigint;
  usesPredicant: boolean;
}

const ZERO_KEY = "11111111111111111111111111111111";

function sessionOf(role: Role): { agent: string | null; expirySlot: bigint; maxDuration: bigint } {
  if (!role.isSessionBased()) {
    // A plain ed25519 role (no expiry), e.g. one added by a script.
    const a = role.authority as unknown as { ed25519PublicKey?: { toBytes(): Uint8Array } };
    return { agent: a.ed25519PublicKey ? new PublicKey(a.ed25519PublicKey.toBytes()).toBase58() : null, expirySlot: 0n, maxDuration: 0n };
  }
  const key = new PublicKey(role.authority.sessionKey.toBytes()).toBase58();
  return { agent: key === ZERO_KEY ? null : key, expirySlot: role.authority.expirySlot, maxDuration: role.authority.maxDuration };
}

/** Every role except the owner's, read as a mandate. */
export function readMandates(swig: Swig, mint: PublicKey): MandateView[] {
  return swig.roles
    .filter((r) => r.id !== OWNER_ROLE_ID && !r.actions.isRoot())
    .map((r) => {
      const s = sessionOf(r);
      return {
        roleId: r.id,
        agent: s.agent,
        remaining: r.actions.tokenSpendLimit(mint) ?? 0n,
        solRemaining: r.actions.solSpendLimit() ?? 0n,
        expirySlot: s.expirySlot,
        maxDuration: s.maxDuration,
        usesPredicant: r.actions.canUseProgram(PROGRAM_ID),
      };
    });
}

/** Whether a role's session lets the agent act at `slot` (plain ed25519 roles never expire). */
export function isActive(m: MandateView, slot: bigint, sessionBased = true): boolean {
  if (!m.agent) return false;
  return !sessionBased || m.expirySlot > slot;
}

/** The role an agent key acts through: as a session key, or as a plain ed25519 authority. */
export function roleForAgent(swig: Swig, agent: PublicKey): Role | null {
  return swig.findRoleBySessionKey(agent) ?? swig.findRolesByEd25519SignerPk(agent).find((r) => r.id !== OWNER_ROLE_ID) ?? null;
}

// ------------------------------------------------------------------ acting

/**
 * Keep only the Predicant instructions of a transaction built for owner = the
 * wallet address (the gateway and the MCP `build_order` tool add a compute
 * budget and an idempotent token-account creation the mandate does not allow).
 */
export function predicantOnly(ixs: TransactionInstruction[], programId: PublicKey = PROGRAM_ID): TransactionInstruction[] {
  return ixs.filter((ix) => ix.programId.equals(programId));
}

/** Wrap instructions so the Swig wallet signs them under the agent's role. The agent signs the transaction (and pays its fee). */
export async function wrapForAgent(swig: Swig, agent: PublicKey, inner: TransactionInstruction[], payer: PublicKey = agent): Promise<TransactionInstruction[]> {
  const role = roleForAgent(swig, agent);
  if (!role) throw new Error("This agent key has no mandate on that wallet.");
  return getSignInstructions(swig, role.id, inner, false, { payer });
}

/**
 * Swig's refusals that a mandate runs into, by custom error code. Observed
 * against the Swig program in tools/agent/mandate.litesvm.test.ts.
 */
export const SWIG_ERRORS = {
  /** The role tried to call a program it is not allowed (only Predicant is). */
  programNotAllowed: 0xbbe,
  /** The spend would go over what is left of the token budget. */
  overBudget: 0xbc3,
  /** The session (the agent's time window) has ended. */
  expired: 0xbc6,
} as const;

/** One plain sentence for a Swig refusal in an error message or logs, or null when it is not one of ours. */
export function swigRefusal(text: string): string | null {
  const m = new RegExp(`${SWIG_PROGRAM_ID.toBase58()} failed: custom program error: 0x([0-9a-f]+)`, "i").exec(text) ?? /"Custom":(\d+)/.exec(text);
  if (!m) return null;
  const code = m[0].includes("0x") ? parseInt(m[1], 16) : Number(m[1]);
  if (code === SWIG_ERRORS.overBudget) return "That order would go over what is left of the agent's budget.";
  if (code === SWIG_ERRORS.programNotAllowed) return "The agent may only use Predicant markets.";
  if (code === SWIG_ERRORS.expired) return "The agent's time window has ended. The owner can extend it.";
  return null;
}

// ------------------------------------------------------------------ time

/**
 * Seconds per slot on this cluster, measured from recent performance samples.
 * Swig counts a mandate's time window in slots, so dates shown are estimates.
 */
export async function measureSlotSeconds(connection: Connection, fallback = 0.4): Promise<number> {
  try {
    const samples = await connection.getRecentPerformanceSamples(10);
    const slots = samples.reduce((s, x) => s + x.numSlots, 0);
    const secs = samples.reduce((s, x) => s + x.samplePeriodSecs, 0);
    return slots > 0 ? secs / slots : fallback;
  } catch {
    return fallback;
  }
}

/** Slots for a span of seconds at a measured slot time (seconds per slot). */
export function slotsFor(seconds: number, secondsPerSlot: number): bigint {
  return BigInt(Math.max(1, Math.ceil(seconds / Math.max(0.05, secondsPerSlot))));
}

/** The coming Friday at 17:00 local time (next week's when it is already past Friday 17:00). */
export function nextFriday(now = new Date()): Date {
  const d = new Date(now);
  d.setHours(17, 0, 0, 0);
  let add = (5 - d.getDay() + 7) % 7;
  if (add === 0 && now >= d) add = 7;
  d.setDate(d.getDate() + add);
  return d;
}
