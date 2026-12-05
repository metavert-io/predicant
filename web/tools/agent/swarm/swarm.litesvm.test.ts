/**
 * One swarm agent end to end against the real Predicant and Swig programs in
 * LiteSVM: the swarm's own wallet code sets up its wallet and mandate (the
 * owner is the derived P-256 key), the agent places an order through the
 * mandate exactly as `swarm run` does (an MCP-style unsigned order, wrapped by
 * the agent tool's code), the owner renews and extends the mandate, and turns
 * YES + NO pairs back into pUSDC. It also pins down why exits are hedges: Swig
 * refuses an agent's sell, because a sell moves outcome tokens.
 *
 * Skipped when the program files are missing (see litesvm-harness.ts).
 */
import { ComputeBudgetProgram, LAMPORTS_PER_SOL, PublicKey, Transaction } from "@solana/web3.js";
import { getSignInstructions, getSigningFnForSecp256r1PrivateKey } from "@swig-wallet/classic";
import { describe, expect, it } from "vitest";
import { FEEDS, TOKEN_PROGRAM } from "../../../src/lib/constants";
import { OWNER_COMPUTE_UNITS, OWNER_ROLE_ID, SWIG_ERRORS, transferCheckedIx, wrapForAgent } from "../../../src/lib/mandate";
import * as pda from "../../../src/lib/pda";
import type { MarketView } from "../../../src/lib/types";
import { Harness, programsReady, USDC } from "../litesvm-harness";
import { DEVNET_GENESIS, type ChainIO } from "./io";
import { agentKeys, treasuryKey } from "./keys";
import type { McpClient } from "./mcp";
import { classify } from "./ops";
import { placeOrder } from "./orders";
import { PERSONAS } from "./personas";
import { rngFrom } from "./rng";
import { Swarm } from "./swarm";
import { BATCH_RENT, RENT_EXEMPT_EMPTY, ensureMandate, ensureSol, ensureWallet, mandateOf, ownerTidy, POLICY, returnExcessSol, SETUP_RENT, setupCost, SIGNATURE_FEE, WalletCtx } from "./wallets";

const SEED = "litesvm-swarm-test-seed-0123456789";
const FEE = 10_000;

/** ChainIO over LiteSVM. */
function svmIO(h: Harness): ChainIO {
  return {
    chain: h.chain(),
    genesisHash: async () => DEVNET_GENESIS,
    slot: async () => h.slot(),
    slotSeconds: async () => 0.4,
    swig: async (k) => (h.data(k) ? h.swig(k) : null),
    lamports: async (k) => h.lamports(k),
    tokens: async (a) => h.tokens(a),
    many: async (keys) => keys.map((k) => (h.data(k) ? { lamports: h.lamports(k), data: h.data(k)! } : null)),
    submit: async (tx, signers) => {
      tx.recentBlockhash = h.svm.latestBlockhash();
      tx.feePayer ??= signers[0].publicKey;
      tx.sign(...signers);
      const fail = h.sendSigned(tx);
      if (fail) throw new Error(fail.meta().logs().join("\n"));
      return { signature: `svm-${Math.random().toString(36).slice(2, 8)}`, simulated: false };
    },
    airdrop: async (to, lamports) => {
      h.airdrop(to, lamports);
      return "svm-airdrop";
    },
  };
}

/**
 * Stands in for the gateway's MCP build_order: an unsigned transaction for
 * owner = the wallet, with the compute budget and idempotent token-account
 * creation the gateway adds (the agent tool keeps only the order).
 */
function fakeMcp(h: Harness, market: MarketView): McpClient & { calls: string[] } {
  const calls: string[] = [];
  return {
    calls,
    async call<T>(tool: string, a: Record<string, unknown> = {}): Promise<T> {
      calls.push(tool);
      if (tool !== "build_order") throw new Error(`unexpected tool ${tool}`);
      const owner = new PublicKey(String(a.owner));
      // At a price near 0.5 with b = 100, shares cost a little over half their number.
      const limit = a.shares !== undefined ? Number(a.shares) : Number(a.budget) - FEE;
      const shares = a.shares !== undefined ? Number(a.shares) : Math.floor(limit * 1.6);
      const [[ix]] = await h.chain().instructions({ type: "order", owner: owner.toBase58(), market, batchId: 0, side: a.side as "yes" | "no", action: "buy", shares: BigInt(shares), limit: BigInt(limit), slippageBps: 300 });
      const tx = new Transaction({ feePayer: owner, recentBlockhash: h.svm.latestBlockhash() }).add(ComputeBudgetProgram.setComputeUnitLimit({ units: 1_000_000 }), ix);
      const transaction = tx.serialize({ requireAllSignatures: false, verifySignatures: false }).toString("base64");
      return { transaction, limit, order_fee: FEE, max_spend: limit + FEE, batch_id: 0, quote: { shares, amount: limit, fee: 0, avg_price: limit / shares, price_yes_after: 0.5 } } as T;
    },
  };
}

describe.skipIf(!programsReady)("a swarm agent in LiteSVM (Predicant + Swig programs)", () => {
  it("sets up its wallet and mandate, trades through the mandate, renews it, and its owner merges pairs", async () => {
    const h = new Harness();
    const { mint, market } = await h.priceMarket();
    const io = svmIO(h);
    const treasury = treasuryKey(SEED);
    h.airdrop(treasury.publicKey, 10 * LAMPORTS_PER_SOL);
    const k = await agentKeys(SEED, 0);
    const lines: string[] = [];
    const ctx: WalletCtx = { io, treasury, mint, dryRun: false, log: (l) => lines.push(l) };

    // Setup, twice: the second pass changes nothing.
    await ensureSol(ctx, k, "a0", false);
    expect(h.lamports(k.agent.publicKey)).toBe(POLICY.agentSolTarget);
    expect(await ensureWallet(ctx, k, "a0")).toBe(true);
    expect(await ensureWallet(ctx, k, "a0")).toBe(false);
    expect(await ensureMandate(ctx, k, "a0", treasury)).toBe("create");
    expect(await ensureMandate(ctx, k, "a0", treasury)).toBe("none");
    await ensureSol(ctx, k, "a0");
    let m = mandateOf(h.swig(k.config), k.agent.publicKey, mint)!;
    expect(m.agent).toBe(k.agent.publicKey.toBase58());
    expect(m.remaining).toBe(POLICY.budget);
    expect(m.solRemaining).toBe(POLICY.solAllowance);
    expect(lines.join("\n")).not.toMatch(/secret/i);

    // pUSDC for the wallet (the gateway's faucet in real life).
    const walletUsdc = pda.ata(k.wallet, mint, TOKEN_PROGRAM);
    h.ok([transferCheckedIx(h.payer.publicKey, k.wallet, mint, 50n * USDC, 6)], [h.payer]);

    // A buy through the mandate, built the way `swarm run` builds it.
    const mcp = fakeMcp(h, market);
    const r = await placeOrder(io, mcp, k, mint, { market: market.address, side: "yes", budget: 3_210_000n });
    expect(r.signature).toBeTruthy();
    expect(r.maxSpend).toBe(3_210_000n);
    expect(mcp.calls).toEqual(["build_order"]);
    expect(h.tokens(walletUsdc)).toBe(50n * USDC - 3_210_000n);
    m = mandateOf(h.swig(k.config), k.agent.publicKey, mint)!;
    expect(m.remaining).toBe(POLICY.budget - 3_210_000n);

    // The owner puts 10 YES + NO pairs in the wallet (as if the agent had bought one side and closed it with the other).
    const owner = () => ({ payer: k.agent.publicKey, signingFn: getSigningFnForSecp256r1PrivateKey(k.owner.secret), currentSlot: h.slot() });
    // Minting creates the wallet's YES and NO accounts, paid from its SOL (the batch's rent is out now).
    h.airdrop(k.wallet, 10_000_000);
    const [[mintSets]] = await h.chain().instructions({ type: "sets", owner: k.wallet.toBase58(), market, amount: 10n * USDC, mint: true });
    h.ok([ComputeBudgetProgram.setComputeUnitLimit({ units: OWNER_COMPUTE_UNITS }), ...(await getSignInstructions(h.swig(k.config), OWNER_ROLE_ID, [mintSets], false, owner()))], [k.agent]);
    const yesAta = pda.outcomeAta(k.wallet, new PublicKey(market.yes_mint));
    expect(h.tokens(yesAta)).toBe(10n * USDC);

    // An agent may not sell: Predicant accepts the order, Swig refuses the outcome tokens leaving the wallet.
    const [[sell]] = await h.chain().instructions({ type: "order", owner: k.wallet.toBase58(), market, batchId: 0, side: "yes", action: "sell", shares: 2n * USDC, limit: 1n, slippageBps: 300 });
    const refused = h.send([ComputeBudgetProgram.setComputeUnitLimit({ units: 600_000 }), ...(await wrapForAgent(h.swig(k.config), k.agent.publicKey, [sell]))], [k.agent]);
    expect(refused).not.toBeNull();
    expect(refused!.meta().logs().join("\n")).toContain(`custom program error: 0x${SWIG_ERRORS.programNotAllowed.toString(16)}`);

    // So an agent closes a position by buying the other side; the owner then turns pairs back into pUSDC.
    const before = h.tokens(walletUsdc);
    const what = await ownerTidy(ctx, k, "a0", { ...market, status: "trading", title: "test market" } as MarketView, 10n * USDC, 10n * USDC);
    expect(what).toMatch(/pairs back into pUSDC/);
    expect(h.tokens(yesAta)).toBe(0n);
    expect(h.tokens(walletUsdc)).toBe(before + 10n * USDC);

    // Budget low: the owner stops the mandate and gives a new one; the agent trades on.
    const tight = { ...POLICY, renewBelow: POLICY.budget };
    expect(await ensureMandate({ ...ctx, policy: tight }, k, "a0", k.agent)).toBe("replace");
    m = mandateOf(h.swig(k.config), k.agent.publicKey, mint)!;
    expect(m.remaining).toBe(POLICY.budget);
    expect(h.swig(k.config).roles.length).toBe(2); // the owner and one mandate
    await placeOrder(io, mcp, k, mint, { market: market.address, side: "no", shares: 2n * USDC });
    // Window ending: the owner extends it.
    const late = { ...POLICY, extendWhenLeftSecs: 30 * 86_400 };
    const expiry = m.expirySlot;
    h.warp(100n);
    expect(await ensureMandate({ ...ctx, policy: late }, k, "a0", k.agent)).toBe("extend");
    expect(mandateOf(h.swig(k.config), k.agent.publicKey, mint)!.expirySlot).toBeGreaterThan(expiry);
  });

  it("an order past what the wallet holds (the mandate allows more) is fitted or refused, not sent to fail", async () => {
    const h = new Harness();
    const { mint, market } = await h.priceMarket();
    const io = svmIO(h);
    const treasury = treasuryKey(SEED);
    h.airdrop(treasury.publicKey, 10 * LAMPORTS_PER_SOL);
    const k = await agentKeys(SEED, 0);
    const ctx: WalletCtx = { io, treasury, mint, dryRun: false, log: () => {} };
    await ensureSol(ctx, k, "a0", false);
    await ensureWallet(ctx, k, "a0");
    await ensureMandate(ctx, k, "a0", treasury);
    // A 150 pUSDC mandate over a wallet holding 5.
    const walletUsdc = pda.ata(k.wallet, mint, TOKEN_PROGRAM);
    h.ok([transferCheckedIx(h.payer.publicKey, k.wallet, mint, 5n * USDC, 6)], [h.payer]);
    expect(mandateOf(h.swig(k.config), k.agent.publicKey, mint)!.remaining).toBe(POLICY.budget);
    const mcp = fakeMcp(h, market);
    // What the live swarm did: the mandate's check passes, and the token program refuses (0x1) in the send.
    await expect(placeOrder(io, mcp, k, mint, { market: market.address, side: "no", shares: 8n * USDC })).rejects.toThrow(/custom program error: 0x1\b/);
    // Told what the wallet holds, an exit by shares asks again for the whole shares that fit.
    const r = await placeOrder(io, mcp, k, mint, { market: market.address, side: "no", shares: 8n * USDC, walletHeld: h.tokens(walletUsdc) });
    expect(r.signature).toBeTruthy();
    expect(r.shares).toBe(4n * USDC);
    expect(r.maxSpend).toBeLessThanOrEqual(5n * USDC);
    // A buy by budget past the wallet is refused before anything is sent, in words the health page classifies.
    const held = h.tokens(walletUsdc);
    const err = await placeOrder(io, mcp, k, mint, { market: market.address, side: "yes", budget: 3n * USDC, walletHeld: held }).catch((e: Error) => e);
    expect(err).toBeInstanceOf(Error);
    expect((err as Error).message).toMatch(/wallet holds only 0\.99 pUSDC/);
    expect(classify((err as Error).message)).toBe("insufficient_funds");
    expect(h.tokens(walletUsdc)).toBe(held);
  });

  it("what SOL goes where: setup, an order, owner chores, and handing surplus back to the treasury", async () => {
    const h = new Harness();
    const { mint, market } = await h.priceMarket();
    const io = svmIO(h);
    const treasury = treasuryKey(SEED);
    h.airdrop(treasury.publicKey, 10 * LAMPORTS_PER_SOL);
    const k = await agentKeys(SEED, 0);
    const lines: string[] = [];
    const ctx: WalletCtx = { io, treasury, mint, dryRun: false, log: (l) => lines.push(l) };
    const t = () => h.lamports(treasury.publicKey);
    const agent = () => h.lamports(k.agent.publicKey);
    const wallet = () => h.lamports(k.wallet);

    // Setup, as `swarm setup` and `swarm run` do it.
    const t0 = t();
    await ensureSol(ctx, k, "a0", false);
    await ensureWallet(ctx, k, "a0");
    await ensureSol(ctx, k, "a0");
    await ensureMandate(ctx, k, "a0", treasury);
    const setup = t0 - t();
    expect(agent()).toBe(POLICY.agentSolTarget);
    // Swig's create leaves a little rent of its own at the wallet address.
    expect(wallet() - POLICY.walletSolTarget).toBeGreaterThanOrEqual(0n);
    expect(wallet() - POLICY.walletSolTarget).toBeLessThan(RENT_EXEMPT_EMPTY);
    const rent = setup - POLICY.agentSolTarget - POLICY.walletSolTarget;
    // SETUP_RENT is an upper bound on the rest (Swig account and roles, pUSDC account, fees), not far above it.
    expect(rent).toBeLessThanOrEqual(SETUP_RENT);
    expect(rent).toBeGreaterThan(SETUP_RENT - 1_000_000n);
    expect(setup).toBeLessThanOrEqual(setupCost());
    // Far less than the 0.114 SOL an agent cost before (0.05 for its key, 0.06 for its wallet, the same rent).
    expect(Number(setup) / LAMPORTS_PER_SOL).toBeLessThan(0.04);

    // An order that opens a batch: the agent key pays one signature, the wallet lends the batch's rent.
    h.ok([transferCheckedIx(h.payer.publicKey, k.wallet, mint, 50n * USDC, 6)], [h.payer]);
    const mcp = fakeMcp(h, market);
    let [a0, w0] = [agent(), wallet()];
    await placeOrder(io, mcp, k, mint, { market: market.address, side: "yes", budget: 2_000_000n });
    expect(a0 - agent()).toBe(SIGNATURE_FEE);
    expect(w0 - wallet()).toBe(BATCH_RENT);
    // A second order in the same batch: only the fee.
    [a0, w0] = [agent(), wallet()];
    await placeOrder(io, mcp, k, mint, { market: market.address, side: "no", budget: 1_500_000n });
    expect(a0 - agent()).toBe(SIGNATURE_FEE);
    expect(wallet()).toBe(w0);
    // Below its floor with the rent out: the next upkeep tops the wallet up to its target.
    expect(wallet()).toBeLessThan(POLICY.walletSolFloor);
    await ensureSol(ctx, k, "a0");
    expect(wallet()).toBe(POLICY.walletSolTarget);

    // Owner chores the agent key pays for: renewing the mandate (stop + new + approve) costs fees only.
    a0 = agent();
    expect(await ensureMandate({ ...ctx, policy: { ...POLICY, renewBelow: POLICY.budget } }, k, "a0", k.agent)).toBe("replace");
    const renew = a0 - agent();
    expect(renew).toBeLessThanOrEqual(3n * 2n * SIGNATURE_FEE + 2_000_000n);

    // The batch's rent comes back later (the keeper's close_batch): simulate it, plus an agent key
    // funded under the old policy (0.05 SOL). Both hand their surplus back and keep their targets.
    h.airdrop(k.wallet, Number(BATCH_RENT));
    h.airdrop(k.agent.publicKey, Number(50_000_000n - agent()));
    const before = t();
    const back = await returnExcessSol(ctx, k, "a0");
    expect(agent()).toBe(POLICY.agentSolTarget);
    expect(wallet()).toBe(POLICY.walletSolTarget);
    expect(t() - before).toBe(back);
    expect(back).toBeGreaterThan(50_000_000n - POLICY.agentSolTarget - 50_000n + BATCH_RENT - 1n);
    expect(lines.join("\n")).toMatch(/a0: hand back 0\.0124 SOL from its wallet to the treasury \(keeps 0\.0150\)/);
    expect(lines.join("\n")).toMatch(/a0: hand back 0\.0420 SOL from its key to the treasury \(keeps 0\.0080\)/);
    // Nothing above the margins: nothing moves.
    expect(await returnExcessSol(ctx, k, "a0")).toBe(0n);
    // The agent still trades afterwards.
    await placeOrder(io, mcp, k, mint, { market: market.address, side: "yes", budget: 1_000_000n });
  });

  it("the swarm loop: a value trader sees a mispriced market over MCP and buys through its mandate", async () => {
    const h = new Harness();
    const { mint, market } = await h.priceMarket();
    const io = svmIO(h);
    const treasury = treasuryKey(SEED);
    h.airdrop(treasury.publicKey, 10 * LAMPORTS_PER_SOL);
    const k = await agentKeys(SEED, 0);
    const ctx: WalletCtx = { io, treasury, mint, dryRun: false, log: () => {} };
    await ensureSol(ctx, k, "a0", false);
    await ensureWallet(ctx, k, "a0");
    await ensureMandate(ctx, k, "a0", treasury);
    h.ok([transferCheckedIx(h.payer.publicKey, k.wallet, mint, 60n * USDC, 6)], [h.payer]);

    // The market as find_markets lists it: SOL/USD at or above 80 at close, priced 50%, while SOL is at 100.
    const now = Math.floor(Date.now() / 1000);
    const listed = {
      ...market,
      title: "SOL/USD >= 80.00 in an hour",
      status: "trading",
      opened: true,
      rule_kind: "pyth_price",
      rule: { kind: "pyth_price", feed_id: FEEDS[0].feedIdHex, feed_symbol: "SOL/USD", expo: -8, test: { type: "level", cmp: "gte", level: "8000000000" } },
      close_ts: now + 3600,
      trading_end: now + 3500,
      price_yes: 0.5,
    } as unknown as MarketView;
    const orders = fakeMcp(h, market);
    const calls: string[] = [];
    const mcp: McpClient = {
      async call<T>(tool: string, a: Record<string, unknown> = {}): Promise<T> {
        calls.push(tool);
        if (tool === "find_markets") return { markets: [listed] } as T;
        if (tool === "live_prices") return { feeds: [{ symbol: "SOL/USD", feed_id: FEEDS[0].feedIdHex, price_raw: 10_000_000_000, expo: -8 }] } as T;
        if (tool === "positions") return { usdc: Number(h.tokens(pda.ata(k.wallet, mint, TOKEN_PROGRAM))), positions: [] } as T;
        return orders.call<T>(tool, a);
      },
    };
    const value = { ...PERSONAS.find((p) => p.name === "value-ada")!, noise: 0 };
    const logs: string[] = [];
    const swarm = await Swarm.create({ seed: SEED, personas: [value], io, mcp, gatewayUrl: "http://gateway.invalid", mint, rng: rngFrom("loop"), log: (l) => logs.push(l) });
    const rec = await swarm.act(0);
    expect(rec).toMatchObject({ agent: "value-ada", kind: "buy", side: "yes" });
    expect(rec!.signature).toBeTruthy();
    expect(calls).toEqual(expect.arrayContaining(["find_markets", "live_prices", "positions", "build_order"]));
    // Kelly-sized, inside the 15% per-market cap of a ~60 pUSDC bankroll.
    expect(rec!.spend).toBeGreaterThan(0.26);
    expect(rec!.spend).toBeLessThanOrEqual(0.15 * 60 + 0.011);
    expect(h.tokens(pda.ata(k.wallet, mint, TOKEN_PROGRAM))).toBe(60n * USDC - BigInt(Math.round(rec!.spend * 1e6)));
    // The same market again right away: the agent waits for its order to clear first.
    expect(await swarm.act(0)).toBeNull();
    expect(logs.join("\n")).toMatch(/value-ada: buy YES/);
    // Status reads every account in one batch.
    const st = (await swarm.status()) as { treasury: { sol: number }; agents: { walletExists: boolean; pusdc: number; agentSol: number; mandate: { approved: boolean; budgetLeft: number } | null; lastTrades: unknown[] }[] };
    expect(st.treasury.sol).toBeGreaterThan(9);
    expect(st.agents[0]).toMatchObject({ walletExists: true, mandate: { approved: true } });
    expect(st.agents[0].pusdc).toBeCloseTo(60 - rec!.spend, 5);
    expect(st.agents[0].mandate!.budgetLeft).toBeCloseTo(150 - rec!.spend, 5);
    expect(st.agents[0].lastTrades).toHaveLength(1);
  });
});
