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
import { Connection, PublicKey, SystemProgram, TransactionInstruction } from "@solana/web3.js";
import {
  Actions,
  createSecp256r1AuthorityInfo,
  createSecp256r1SessionAuthorityInfo,
  findSwigPda,
  findSwigSystemAddressPdaRaw,
  getAddAuthorityInstructions,
  getCreateSessionInstructions,
  getCreateSwigInstruction,
  getRemoveAuthorityInstructions,
  getSignInstructions,
  getSwigWalletAddress,
  Swig,
  type Role,
  type SigningFn,
} from "@swig-wallet/classic";
import { ATA_PROGRAM, PROGRAM_ID, SYSTEM_PROGRAM, TOKEN_PROGRAM } from "./constants";
import { ata } from "./pda";
import { dayKey, fromZonedInput, nextDays } from "./time";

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

// ------------------------------------------------------------------ owner actions
//
// Each takes the owner's SigningFn (a passkey in the browser, a P-256 key in
// tests) and returns instructions for one transaction the payer signs. The
// payer is any wallet that pays the network fee; it gains no control.

/** Compute for Swig's P-256 signature check (Swig's guidance for passkey owners). */
export const OWNER_COMPUTE_UNITS = 600_000;

/** Create an associated token account if it is missing (payer pays the rent). */
export function ensureAtaIx(payer: PublicKey, owner: PublicKey, mint: PublicKey, tokenProgram: PublicKey = TOKEN_PROGRAM): TransactionInstruction {
  return new TransactionInstruction({
    programId: ATA_PROGRAM,
    keys: [
      { pubkey: payer, isSigner: true, isWritable: true },
      { pubkey: ata(owner, mint, tokenProgram), isSigner: false, isWritable: true },
      { pubkey: owner, isSigner: false, isWritable: false },
      { pubkey: mint, isSigner: false, isWritable: false },
      { pubkey: SYSTEM_PROGRAM, isSigner: false, isWritable: false },
      { pubkey: tokenProgram, isSigner: false, isWritable: false },
    ],
    data: Buffer.from([1]),
  });
}

/** SPL TransferChecked between two owners' associated accounts. */
export function transferCheckedIx(from: PublicKey, to: PublicKey, mint: PublicKey, amount: bigint, decimals: number, tokenProgram: PublicKey = TOKEN_PROGRAM): TransactionInstruction {
  const data = Buffer.alloc(10);
  data[0] = 12;
  data.writeBigUInt64LE(amount, 1);
  data[9] = decimals;
  return new TransactionInstruction({
    programId: tokenProgram,
    keys: [
      { pubkey: ata(from, mint, tokenProgram), isSigner: false, isWritable: true },
      { pubkey: mint, isSigner: false, isWritable: false },
      { pubkey: ata(to, mint, tokenProgram), isSigner: false, isWritable: true },
      { pubkey: from, isSigner: true, isWritable: false },
    ],
    data,
  });
}

/**
 * A new wallet owned by a P-256 key, with its collateral account and a small
 * SOL deposit, in one transaction. No owner signature is needed to create it.
 */
export async function createWalletIxs(args: { payer: PublicKey; id: Uint8Array; ownerPublicKey: Uint8Array; mint: PublicKey; solDeposit?: bigint }) {
  const configAddress = configAddressFor(args.id);
  const walletAddress = await predictedWalletAddress(configAddress);
  const ixs = [
    await getCreateSwigInstruction({ payer: args.payer, id: args.id, actions: Actions.set().all().get(), authorityInfo: createSecp256r1AuthorityInfo(args.ownerPublicKey) }),
    SystemProgram.transfer({ fromPubkey: args.payer, toPubkey: walletAddress, lamports: args.solDeposit ?? SOL_DEPOSIT }),
    ensureAtaIx(args.payer, walletAddress, args.mint),
  ];
  return { ixs, configAddress, walletAddress };
}

interface OwnerSig {
  payer: PublicKey;
  signingFn: SigningFn;
  currentSlot: bigint;
}

/** Add a mandate role (owner approves once). The agent's key is approved next, with approveAgentIxs. */
export async function addMandateIxs(swig: Swig, args: OwnerSig & { ownerPublicKey: Uint8Array; mint: PublicKey; budget: bigint; maxDurationSlots: bigint; solAllowance?: bigint }) {
  return getAddAuthorityInstructions(swig, OWNER_ROLE_ID, createSecp256r1SessionAuthorityInfo(args.ownerPublicKey, args.maxDurationSlots), mandateActions({ mint: args.mint, budget: args.budget, solAllowance: args.solAllowance }), {
    payer: args.payer,
    signingFn: args.signingFn,
    currentSlot: args.currentSlot,
  });
}

/** Approve (or extend, or replace) the agent's key on a mandate role for `durationSlots`. */
export async function approveAgentIxs(swig: Swig, roleId: number, agent: PublicKey, durationSlots: bigint, args: OwnerSig) {
  return getCreateSessionInstructions(swig, roleId, agent, durationSlots, { payer: args.payer, signingFn: args.signingFn, currentSlot: args.currentSlot });
}

/** Remove a mandate role: the agent can do nothing more. */
export async function revokeIxs(swig: Swig, roleId: number, args: OwnerSig) {
  const ixs = await getRemoveAuthorityInstructions(swig, OWNER_ROLE_ID, roleId, { payer: args.payer, signingFn: args.signingFn, currentSlot: args.currentSlot });
  const ownerType = Number(swig.findRoleById(OWNER_ROLE_ID)?.authority.type);
  return SECP256R1_TYPES.includes(ownerType) ? signedRemovePayloadLen(ixs) : ixs;
}

/** Swig's AuthorityType values for P-256 owners: Secp256r1 and Secp256r1Session. */
const SECP256R1_TYPES = [5, 6];

/** Swig's RemoveAuthorityV1 instruction discriminator (u16, little-endian). */
const REMOVE_AUTHORITY_V1 = 2;
/**
 * The authority-payload length @swig-wallet 3.0.0 puts in the message a P-256
 * owner signs for RemoveAuthorityV1 (its SECP256R1_AUTHORITY_PAYLOAD_SIZE: slot,
 * counter, sysvar index, reserved).
 */
export const SIGNED_REMOVE_PAYLOAD_LEN = 17;

/**
 * Make RemoveAuthorityV1 carry the payload length its owner signed.
 *
 * The Swig program authenticates a removal over the instruction's first 16 bytes
 * (discriminator, authority_payload_len, padding, acting and removed role ids)
 * and reads the authority payload as everything after them; it never uses the
 * length field otherwise. The SDK signs with the length fixed at 17 but writes
 * the real length into the instruction. A raw P-256 signature has no WebAuthn
 * suffix, so the two agree; a passkey's payload is 17 plus the WebAuthn bytes,
 * so the signed message and the instruction differ and every passkey removal
 * failed with Swig error 3026 (invalid message hash). The real length can't be
 * signed instead: it depends on the clientDataJSON the passkey returns.
 */
export function signedRemovePayloadLen(ixs: TransactionInstruction[]): TransactionInstruction[] {
  for (const ix of ixs) {
    if (!ix.programId.equals(SWIG_PROGRAM_ID) || ix.data.length < 16 || ix.data.readUInt16LE(0) !== REMOVE_AUTHORITY_V1) continue;
    if (ix.data.readUInt16LE(2) < SIGNED_REMOVE_PAYLOAD_LEN) continue;
    const data = Buffer.from(ix.data);
    data.writeUInt16LE(SIGNED_REMOVE_PAYLOAD_LEN, 2);
    ix.data = data;
  }
  return ixs;
}

/** Move collateral from the agent wallet back to `to` (the owner role signs). */
export async function withdrawIxs(swig: Swig, args: OwnerSig & { to: PublicKey; mint: PublicKey; amount: bigint; decimals: number }) {
  const wallet = await walletAddressOf(swig);
  const inner = [transferCheckedIx(wallet, args.to, args.mint, args.amount, args.decimals)];
  return [
    ensureAtaIx(args.payer, args.to, args.mint),
    ...(await getSignInstructions(swig, OWNER_ROLE_ID, inner, false, { payer: args.payer, signingFn: args.signingFn, currentSlot: args.currentSlot })),
  ];
}

/** The newest role on a Swig (the one an add-authority just created). */
export function newestRoleId(swig: Swig): number {
  return Math.max(...swig.roles.map((r) => r.id));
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

/**
 * The coming Friday at 17:00 (next week's when it is already past Friday 17:00),
 * in `zone` (an IANA name), or in the browser's own zone when none is given.
 */
export function nextFriday(now = new Date(), zone?: string): Date {
  if (zone) {
    const today = dayKey(now.getTime() / 1000, zone);
    const weekday = new Date(`${today}T12:00:00Z`).getUTCDay();
    let add = (5 - weekday + 7) % 7;
    const at = (days: number) => fromZonedInput(`${nextDays(today, days + 1)[days]}T17:00`, zone);
    if (add === 0 && now.getTime() / 1000 >= at(0)) add = 7;
    return new Date(at(add) * 1000);
  }
  const d = new Date(now);
  d.setHours(17, 0, 0, 0);
  let add = (5 - d.getDay() + 7) % 7;
  if (add === 0 && now >= d) add = 7;
  d.setDate(d.getDate() + add);
  return d;
}
