/**
 * Each agent's wallet, set up and kept going the way a person would on the
 * Agents page, with a software P-256 key standing in for their passkey:
 *
 *   - a Swig wallet owned by the owner key, with a small SOL deposit and a pUSDC account;
 *   - a mandate role (Predicant only, a pUSDC budget, a SOL allowance for batch rent)
 *     and the agent's key approved on it for a week;
 *   - when the budget or SOL allowance runs low, the owner stops the mandate and gives
 *     a new one (the page's "Stop agent" then "Give an agent a budget"); when the
 *     window nears its end, the owner extends it;
 *   - pUSDC from the gateway's faucet (100 an hour per wallet);
 *   - SOL for fees from the swarm's treasury key.
 *
 * The owner key also does what a person does on the Portfolio page: turns YES + NO
 * pairs back into pUSDC and redeems settled markets. Agents can only buy.
 */
import { ComputeBudgetProgram, Keypair, LAMPORTS_PER_SOL, PublicKey, SystemProgram, Transaction, TransactionInstruction } from "@solana/web3.js";
import { getSignInstructions, getSigningFnForSecp256r1PrivateKey, Swig } from "@swig-wallet/classic";
import { TOKEN_PROGRAM } from "../../../src/lib/constants";
import {
  addMandateIxs,
  approveAgentIxs,
  createWalletIxs,
  MandateView,
  newestRoleId,
  OWNER_COMPUTE_UNITS,
  OWNER_ROLE_ID,
  predicantOnly,
  readMandates,
  revokeIxs,
  roleForAgent,
  slotsFor,
} from "../../../src/lib/mandate";
import { ata } from "../../../src/lib/pda";
import type { MarketView } from "../../../src/lib/types";
import type { ChainIO } from "./io";
import type { AgentKeys } from "./keys";

const SOL = BigInt(LAMPORTS_PER_SOL);
const PUSDC = 1_000_000n;

/**
 * Rent of one batch account (0.0124 SOL, measured in swarm.litesvm.test.ts).
 * The order that opens a batch pays it from the wallet; the keeper's
 * close_batch pays it back to the wallet once every order in the batch is
 * claimed. It is a loan, not a cost.
 */
export const BATCH_RENT = 12_430_760n;
/** Fee per signature (the swarm sets no priority fee). */
export const SIGNATURE_FEE = 5_000n;
/** Least balance an account with no data may hold (rent exemption). */
export const RENT_EXEMPT_EMPTY = 890_880n;

export const POLICY = {
  /** Budget given with each mandate (pUSDC base units). */
  budget: 150n * PUSDC,
  /** Give a new mandate when less than this budget is left. */
  renewBelow: 15n * PUSDC,
  /**
   * SOL the mandate may spend. Each order that opens a batch pays the batch
   * account's rent from the wallet; it comes back when a keeper closes the
   * batch, but Swig still counts it, so the allowance is far larger than the
   * SOL the wallet ever holds. It is a limit, not money.
   */
  solAllowance: 1n * SOL,
  /** Give a new mandate when less SOL allowance than this is left (~3 batch rents). */
  solRenewBelow: 50_000_000n,
  /** Approve the agent's key for a week at a time... */
  windowSecs: 7 * 86_400,
  /** ...and extend it when less than this is left. */
  extendWhenLeftSecs: 12 * 3_600,
  /** Longest window the owner key may approve at once (as on the Agents page). */
  maxWindowSecs: 90 * 86_400,
  /**
   * The agent key's SOL. It pays every fee: 5,000 lamports an order, 10,000 an
   * owner transaction (the owner's P-256 signature counts as a second
   * signature). The busiest agent is picked about 360 times a day at the
   * swarm's pace (at most 0.0018 SOL of order fees), so the target covers three
   * such days plus owner chores and the key's rent exemption (swarm.test.ts
   * checks this against a simulated week). Topped up to the target when below
   * the floor (about a day's worth).
   */
  agentSolFloor: 3_000_000n,
  agentSolTarget: 8_000_000n,
  /** Hand back what the agent key holds above target + this. */
  agentReturnAbove: 4_000_000n,
  /**
   * The wallet's SOL: one batch's rent (lent while the batch is open), the
   * wallet's own rent exemption and a little room. A new wallet gets the target;
   * it is topped up to the target when below the floor.
   */
  walletSolFloor: BATCH_RENT + RENT_EXEMPT_EMPTY + 500_000n,
  walletSolTarget: 15_000_000n,
  /** Hand back what the wallet holds above target + this (rent that came back after a top-up). */
  walletReturnAbove: 10_000_000n,
  /** Claim from the faucet when the wallet holds less pUSDC than this. */
  faucetBelow: 25n * PUSDC,
};
export type Policy = typeof POLICY;

export type MandateAction = "create" | "approve" | "replace" | "extend" | "none";

/**
 * What the owner should do about this agent's mandate now. `view` is the
 * agent's mandate (or a role whose agent key was never approved), null when
 * there is none.
 */
export function mandateDecision(view: MandateView | null, slot: bigint, secsPerSlot: number, policy: Policy = POLICY): { action: MandateAction; reason: string } {
  if (!view) return { action: "create", reason: "no mandate yet" };
  if (!view.agent) return { action: "approve", reason: "the mandate's agent key was never approved" };
  if (!view.usesPredicant) return { action: "replace", reason: "the mandate does not allow Predicant" };
  if (view.remaining < policy.renewBelow) return { action: "replace", reason: `budget low (${Number(view.remaining) / 1e6} pUSDC left)` };
  if (view.solRemaining < policy.solRenewBelow) return { action: "replace", reason: `SOL allowance low (${Number(view.solRemaining) / 1e9} SOL left)` };
  const left = view.expirySlot > slot ? Number(view.expirySlot - slot) * secsPerSlot : 0;
  if (left < policy.extendWhenLeftSecs) return { action: "extend", reason: left > 0 ? `window ends in ${(left / 3600).toFixed(1)} h` : "window ended" };
  return { action: "none", reason: "ok" };
}

/** The agent's mandate on this wallet, or a role still waiting for its agent key. */
export function mandateOf(swig: Swig, agent: PublicKey, mint: PublicKey): MandateView | null {
  const all = readMandates(swig, mint);
  const role = roleForAgent(swig, agent);
  if (role) return all.find((m) => m.roleId === role.id) ?? null;
  return all.filter((m) => !m.agent).sort((a, b) => b.roleId - a.roleId)[0] ?? null;
}

export interface WalletCtx {
  io: ChainIO;
  treasury: Keypair;
  mint: PublicKey;
  dryRun: boolean;
  log: (line: string) => void;
  policy?: Policy;
}

const ownerBudget = () => ComputeBudgetProgram.setComputeUnitLimit({ units: OWNER_COMPUTE_UNITS });

function ownerSig(k: AgentKeys, payer: PublicKey, slot: bigint) {
  return { payer, signingFn: getSigningFnForSecp256r1PrivateKey(k.owner.secret), currentSlot: slot };
}

async function sendOwner(ctx: WalletCtx, ixs: TransactionInstruction[], label: string, payer: Keypair) {
  const tx = new Transaction({ feePayer: payer.publicKey }).add(ownerBudget(), ...ixs);
  const r = await ctx.io.submit(tx, [payer], ctx.dryRun);
  ctx.log(`${label}${r.signature ? ` ${r.signature}` : " (dry run)"}`);
}

/**
 * Bring the agent's mandate up to date (create, approve, renew or extend).
 * The owner's transactions are paid by `payer` (the agent key once it has SOL,
 * the treasury during setup); the payer gains no control.
 */
export async function ensureMandate(ctx: WalletCtx, k: AgentKeys, name: string, payer: Keypair): Promise<MandateAction> {
  const policy = ctx.policy ?? POLICY;
  const swig = await ctx.io.swig(k.config);
  if (!swig && ctx.dryRun) {
    ctx.log(`${name}: would give a mandate of ${Number(policy.budget) / 1e6} pUSDC once the wallet exists (dry run)`);
    return "create";
  }
  if (!swig) throw new Error(`${name}: wallet not created yet (run swarm setup)`);
  const [slot, secs] = await Promise.all([ctx.io.slot(), ctx.io.slotSeconds()]);
  const view = mandateOf(swig, k.agent.publicKey, ctx.mint);
  const d = mandateDecision(view, slot, secs, policy);
  if (d.action === "none") return d.action;
  const window = slotsFor(policy.windowSecs, secs);
  const sig = () => ownerSig(k, payer.publicKey, slot);
  if (d.action === "extend" || d.action === "approve") {
    await sendOwner(ctx, await approveAgentIxs(swig, view!.roleId, k.agent.publicKey, window, sig()), `${name}: ${d.action === "extend" ? "extend" : "approve"} the agent key for ${policy.windowSecs / 86_400} days (${d.reason})`, payer);
    return d.action;
  }
  let current: Swig = swig;
  if (d.action === "replace") {
    await sendOwner(ctx, await revokeIxs(current, view!.roleId, sig()), `${name}: stop the old mandate (${d.reason})`, payer);
    if (ctx.dryRun) return d.action;
    current = (await ctx.io.swig(k.config))!;
  }
  await sendOwner(ctx, await addMandateIxs(current, { ...sig(), ownerPublicKey: k.owner.publicKey, mint: ctx.mint, budget: policy.budget, maxDurationSlots: slotsFor(policy.maxWindowSecs, secs), solAllowance: policy.solAllowance }),
    `${name}: give a mandate of ${Number(policy.budget) / 1e6} pUSDC`,
    payer,
  );
  if (ctx.dryRun) return d.action;
  const fresh = (await ctx.io.swig(k.config))!;
  await sendOwner(ctx, await approveAgentIxs(fresh, newestRoleId(fresh), k.agent.publicKey, window, ownerSig(k, payer.publicKey, await ctx.io.slot())), `${name}: approve the agent key for ${policy.windowSecs / 86_400} days`, payer);
  return d.action;
}

/** Create the wallet if it does not exist (the treasury pays the rent and the wallet's SOL target). */
export async function ensureWallet(ctx: WalletCtx, k: AgentKeys, name: string): Promise<boolean> {
  if (await ctx.io.swig(k.config)) return false;
  const policy = ctx.policy ?? POLICY;
  const made = await createWalletIxs({ payer: ctx.treasury.publicKey, id: k.swigId, ownerPublicKey: k.owner.publicKey, mint: ctx.mint, solDeposit: policy.walletSolTarget });
  if (!made.configAddress.equals(k.config) || !made.walletAddress.equals(k.wallet)) throw new Error(`${name}: derived wallet addresses do not match`);
  if (ctx.dryRun) {
    ctx.log(`${name}: would create wallet ${k.wallet.toBase58()} (dry run)`);
    return true;
  }
  const r = await ctx.io.submit(new Transaction({ feePayer: ctx.treasury.publicKey }).add(ownerBudget(), ...made.ixs), [ctx.treasury]);
  ctx.log(`${name}: create wallet ${k.wallet.toBase58()} ${r.signature}`);
  return true;
}

/** Top up SOL from the treasury: the agent key and the wallet each to its target, when below its floor. */
export async function ensureSol(ctx: WalletCtx, k: AgentKeys, name: string, walletToo = true): Promise<void> {
  const policy = ctx.policy ?? POLICY;
  const ixs: TransactionInstruction[] = [];
  const agentSol = await ctx.io.lamports(k.agent.publicKey);
  if (agentSol < policy.agentSolFloor) ixs.push(SystemProgram.transfer({ fromPubkey: ctx.treasury.publicKey, toPubkey: k.agent.publicKey, lamports: policy.agentSolTarget - agentSol }));
  if (walletToo && (await ctx.io.swig(k.config))) {
    const walletSol = await ctx.io.lamports(k.wallet);
    if (walletSol < policy.walletSolFloor) ixs.push(SystemProgram.transfer({ fromPubkey: ctx.treasury.publicKey, toPubkey: k.wallet, lamports: policy.walletSolTarget - walletSol }));
  }
  if (!ixs.length) return;
  if (ctx.dryRun) {
    ctx.log(`${name}: would top up SOL from the treasury (dry run)`);
    return;
  }
  const r = await ctx.io.submit(new Transaction({ feePayer: ctx.treasury.publicKey }).add(...ixs), [ctx.treasury]);
  ctx.log(`${name}: SOL top-up from the treasury ${r.signature}`);
}

const sol = (l: bigint) => (Number(l) / LAMPORTS_PER_SOL).toFixed(4);

/**
 * Hand SOL the agent no longer needs back to the treasury: whatever the wallet
 * holds above its target (plus a margin) and whatever the agent key holds above
 * its target (plus a margin). Each keeps its target, which covers its fees and
 * the next batch's rent. Rent lent to open batches is in the batch accounts, not
 * here, so it is never touched; it comes back to the wallet when the batch
 * closes, and a later pass returns it if it is then surplus. The wallet's SOL
 * moves under the owner role (as "Withdraw" would on the Agents page); the agent
 * key sends its own. Returns the lamports handed back.
 */
export async function returnExcessSol(ctx: WalletCtx, k: AgentKeys, name: string): Promise<bigint> {
  const policy = ctx.policy ?? POLICY;
  const to = ctx.treasury.publicKey;
  let back = 0n;
  const swig = await ctx.io.swig(k.config);
  if (swig) {
    const walletSol = await ctx.io.lamports(k.wallet);
    if (walletSol > policy.walletSolTarget + policy.walletReturnAbove) {
      const amount = walletSol - policy.walletSolTarget;
      const agentSol = await ctx.io.lamports(k.agent.publicKey);
      // The agent key pays the fee when it can spare it; the treasury otherwise.
      const payer = agentSol >= policy.agentSolFloor ? k.agent : ctx.treasury;
      const what = `hand back ${sol(amount)} SOL from its wallet to the treasury (keeps ${sol(policy.walletSolTarget)})`;
      if (ctx.dryRun) ctx.log(`${name}: would ${what} (dry run)`);
      else {
        const inner = SystemProgram.transfer({ fromPubkey: k.wallet, toPubkey: to, lamports: amount });
        const ixs = await getSignInstructions(swig, OWNER_ROLE_ID, [inner], false, ownerSig(k, payer.publicKey, await ctx.io.slot()));
        await sendOwner(ctx, ixs, `${name}: ${what}`, payer);
        back += amount;
      }
    }
  }
  const agentSol = await ctx.io.lamports(k.agent.publicKey);
  if (agentSol > policy.agentSolTarget + policy.agentReturnAbove) {
    // The key pays this transfer's fee too and ends at its target.
    const amount = agentSol - policy.agentSolTarget - SIGNATURE_FEE;
    const what = `hand back ${sol(amount)} SOL from its key to the treasury (keeps ${sol(policy.agentSolTarget)})`;
    if (ctx.dryRun) ctx.log(`${name}: would ${what} (dry run)`);
    else {
      const r = await ctx.io.submit(new Transaction({ feePayer: k.agent.publicKey }).add(SystemProgram.transfer({ fromPubkey: k.agent.publicKey, toPubkey: to, lamports: amount })), [k.agent]);
      ctx.log(`${name}: ${what} ${r.signature}`);
      back += amount;
    }
  }
  return back;
}

/**
 * Rent the treasury pays once per new agent besides the SOL it hands over: the
 * Swig account with its owner role, the wallet's pUSDC account, the mandate
 * role and session, the little rent Swig leaves at the wallet address, and the
 * setup fees: 0.0044 SOL measured in swarm.litesvm.test.ts, rounded up.
 */
export const SETUP_RENT = 5_000_000n;

/** What setting up one new agent costs the treasury, in lamports. */
export const setupCost = (policy: Policy = POLICY) => policy.agentSolTarget + policy.walletSolTarget + SETUP_RENT;

export const walletUsdc = (io: ChainIO, k: AgentKeys, mint: PublicKey) => io.tokens(ata(k.wallet, mint, TOKEN_PROGRAM));

/** Claim 100 pUSDC from the gateway's faucet for the wallet when it is low and a claim is allowed. Returns the next claim time (unix secs) or null. */
export async function ensurePusdc(ctx: WalletCtx, k: AgentKeys, name: string, gatewayUrl: string, userAgent: string, nextClaimAt: number | null): Promise<number | null> {
  const policy = ctx.policy ?? POLICY;
  const now = Date.now() / 1000;
  if (nextClaimAt && now < nextClaimAt) return nextClaimAt;
  if ((await walletUsdc(ctx.io, k, ctx.mint)) >= policy.faucetBelow) return nextClaimAt;
  if (ctx.dryRun) {
    ctx.log(`${name}: would claim pUSDC from the faucet (dry run)`);
    return nextClaimAt;
  }
  const r = await fetch(`${gatewayUrl}/v1/faucet`, { method: "POST", headers: { "content-type": "application/json", "user-agent": userAgent }, body: JSON.stringify({ owner: k.wallet.toBase58() }) });
  if (r.status === 429) {
    const s = (await fetch(`${gatewayUrl}/v1/faucet/${k.wallet.toBase58()}`).then((x) => x.json()).catch(() => null)) as { next_claim_at?: number } | null;
    return s?.next_claim_at ?? now + 600;
  }
  if (!r.ok) {
    ctx.log(`${name}: faucet refused: HTTP ${r.status} ${(await r.text()).slice(0, 120)}`);
    return now + 600;
  }
  const j = (await r.json()) as { signature?: string; next_claim_at?: number };
  ctx.log(`${name}: claimed 100 pUSDC from the faucet ${j.signature ?? ""}`);
  return j.next_claim_at ?? now + 3600;
}

/**
 * The owner's housekeeping for one market: turn YES + NO pairs back into pUSDC
 * (while trading) or redeem a settled market. Signed by the owner role; the
 * agent key pays the fee. Returns what it did, or null.
 */
export async function ownerTidy(ctx: WalletCtx, k: AgentKeys, name: string, market: MarketView, yes: bigint, no: bigint): Promise<string | null> {
  const owner = k.wallet.toBase58();
  let inner: TransactionInstruction[];
  let what: string;
  if (market.status === "settled") {
    if (yes === 0n && no === 0n) return null;
    [inner] = await ctx.io.chain.instructions({ type: "redeem", owner, market, yes, no });
    what = `redeem ${market.title.slice(0, 40)}`;
  } else if (market.status === "trading") {
    const pairs = yes < no ? yes : no;
    if (pairs < 1_000_000n) return null;
    [inner] = await ctx.io.chain.instructions({ type: "sets", owner, market, amount: pairs, mint: false });
    what = `turn ${Number(pairs) / 1e6} pairs back into pUSDC in ${market.title.slice(0, 40)}`;
  } else return null;
  const swig = await ctx.io.swig(k.config);
  if (!swig) return null;
  // The collateral account exists already; only the Predicant instruction goes through the owner role.
  const ixs = await getSignInstructions(swig, OWNER_ROLE_ID, predicantOnly(inner), false, ownerSig(k, k.agent.publicKey, await ctx.io.slot()));
  await sendOwner(ctx, ixs, `${name}: ${what}`, k.agent);
  return what;
}
