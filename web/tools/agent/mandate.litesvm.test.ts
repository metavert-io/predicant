/**
 * The whole mandate flow against the real compiled programs in LiteSVM:
 * the Predicant program (target/deploy/predicant.so, from `anchor build`) and
 * the Swig program dumped from devnet:
 *
 *   solana program dump -u devnet swigypWHEksbC64pWKwah1WTeh9JXwx8H1rJHLdbQMB web/tools/agent/fixtures/swig.so
 *
 * The owner is a P-256 key (what a passkey holds) signing the same Swig
 * messages a passkey signs, without the WebAuthn wrapper. The owner and agent
 * transactions are built by the same functions the web page and the agent
 * tool use. Skipped when either program file is missing (PREDICANT_SO and
 * SWIG_SO override the paths; the harness is in litesvm-harness.ts).
 */
import { p256 } from "@noble/curves/p256";
import { ComputeBudgetProgram, Keypair, LAMPORTS_PER_SOL } from "@solana/web3.js";
import { getRemoveAuthorityInstructions, getSecp256r1WebAuthnSigningFn, getSigningFnForSecp256r1PrivateKey } from "@swig-wallet/classic";
import { FailedTransactionMetadata } from "litesvm";
import { sha256 } from "@noble/hashes/sha2";
import BN from "bn.js";
import { describe, expect, it, vi } from "vitest";
import { FEEDS, PROGRAM_ID, TOKEN_PROGRAM } from "../../src/lib/constants";
import { eventId, type EventSpec } from "../../src/lib/eventspec";
import {
  addMandateIxs,
  approveAgentIxs,
  compressP256,
  createWalletIxs,
  ensureAtaIx,
  newestRoleId,
  newSwigId,
  OWNER_COMPUTE_UNITS,
  readMandates,
  revokeIxs,
  SOL_ALLOWANCE,
  SOL_DEPOSIT,
  SWIG_ERRORS,
  SWIG_PROGRAM_ID,
  swigRefusal,
  transferCheckedIx,
  walletAddressOf,
  withdrawIxs,
  wrapForAgent,
} from "../../src/lib/mandate";
import { passkeySigner } from "../../src/lib/passkey";
import * as pda from "../../src/lib/pda";
import type { MarketView } from "../../src/lib/types";
import { agentTransaction, type Mandate } from "./lib";
import { Harness, mintData, programsReady, tokenAccountData, USDC } from "./litesvm-harness";

const ready = programsReady;
const ownerBudget = () => ComputeBudgetProgram.setComputeUnitLimit({ units: OWNER_COMPUTE_UNITS });

describe.skipIf(!ready)("agent mandate in LiteSVM (Predicant + Swig programs)", () => {
  it("an agent trades within its budget and is refused beyond it, outside Predicant, after expiry and after revocation", async () => {
    const h = new Harness();
    const chain = h.chain();

    // Test USDC and a market (SOL/USD price rule, closes in an hour).
    const mint = Keypair.generate().publicKey;
    h.put(mint, TOKEN_PROGRAM, mintData(h.payer.publicKey, 10_000n * USDC));
    h.put(pda.ata(h.payer.publicKey, mint, TOKEN_PROGRAM), TOKEN_PROGRAM, tokenAccountData(mint, h.payer.publicKey, 5_000n * USDC));
    const spec: EventSpec = {
      version: 1,
      rule: {
        kind: "pyth_price",
        feedId: FEEDS[0].feedIdHex,
        expo: -8,
        mint: FEEDS[0].mint,
        test: { type: "level", cmp: "gte", level: 8_000_000_000n },
        maxConfBps: 100,
        maxDelaySecs: 120,
        witnesses: ["0x" + "11".repeat(20), "0x" + "22".repeat(20), "0x" + "33".repeat(20), "0x" + "44".repeat(20)],
        threshold: 3,
      },
      closeTs: Math.floor(Date.now() / 1000) + 3600,
    };
    const create = await chain.instructions({
      type: "create",
      creator: h.payer.publicKey.toBase58(),
      spec,
      // The minimum placement fee and no clearing reward: the mandate arithmetic below is the order plus its fee.
      params: { b: 100n * USDC, initialPriceBps: 5000, feeBps: 100, batchSlots: 10, challengeSlots: 600, keeperBounty: 2n * USDC, maxVault: 0n, witnessFee: 0n, clearReward: 0n, clearReserve: 0n, orderFee: 10_000n },
      collateralMint: mint.toBase58(),
    });
    for (const group of create) h.ok(group, [h.payer]);
    const marketAddr = pda.marketPda(eventId(spec), h.payer.publicKey);
    const market = {
      address: marketAddr.toBase58(),
      creator: h.payer.publicKey.toBase58(),
      opened: false,
      collateral_mint: mint.toBase58(),
      collateral_program: TOKEN_PROGRAM.toBase58(),
      yes_mint: pda.yesMintPda(marketAddr).toBase58(),
      no_mint: pda.noMintPda(marketAddr).toBase58(),
    } as MarketView;
    // A price market opens only after its witnesses' volume check and a recorded
    // opening price. This test is about mandates, not those checks: write what
    // check_volume and record_open_price would have recorded, then open.
    {
      const coder = chain.program.coder.accounts;
      const raw = h.data(marketAddr)!;
      const acct = coder.decode("market", Buffer.from(raw));
      const now = new BN(Math.floor(Date.now() / 1000));
      Object.assign(acct, { volumeCheckedTs: now, openPrice: new BN(8_000_000_000), openPublishTime: now });
      const encoded = await coder.encode("market", acct);
      const data = new Uint8Array(raw.length);
      data.set(encoded);
      h.put(marketAddr, PROGRAM_ID, data);
      for (const group of await chain.instructions({ type: "open", creator: h.payer.publicKey.toBase58(), market })) h.ok(group, [h.payer]);
    }

    // The owner's passkey stand-in: a P-256 key, signing what a passkey signs.
    const ownerSecret = p256.utils.randomPrivateKey();
    const ownerPublicKey = compressP256(p256.getPublicKey(ownerSecret, false));
    const owner = () => ({ payer: h.payer.publicKey, signingFn: getSigningFnForSecp256r1PrivateKey(ownerSecret), currentSlot: h.slot() });

    // 1. Create the wallet (no owner signature), its USDC account and a SOL deposit, in one transaction.
    const id = newSwigId();
    const made = await createWalletIxs({ payer: h.payer.publicKey, id, ownerPublicKey, mint });
    h.ok(made.ixs, [h.payer]);
    const config = made.configAddress;
    const wallet = await walletAddressOf(h.swig(config));
    expect(wallet.toBase58()).toBe(made.walletAddress.toBase58());
    expect(h.lamports(wallet)).toBeGreaterThanOrEqual(SOL_DEPOSIT);
    // Fund it with 100 USDC from the payer's wallet (the "move USDC" button).
    h.ok([transferCheckedIx(h.payer.publicKey, wallet, mint, 100n * USDC, 6)], [h.payer]);
    const walletUsdc = pda.ata(wallet, mint, TOKEN_PROGRAM);
    expect(h.tokens(walletUsdc)).toBe(100n * USDC);

    // 2. The owner adds the mandate role: Predicant only, 5 USDC.
    const agent = Keypair.generate();
    h.airdrop(agent.publicKey, LAMPORTS_PER_SOL);
    h.ok([ownerBudget(), ...(await addMandateIxs(h.swig(config), { ...owner(), ownerPublicKey, mint, budget: 5n * USDC, maxDurationSlots: 100_000n }))], [h.payer]);
    const roleId = newestRoleId(h.swig(config));

    // 3. The owner approves the agent's key for 1,000 slots.
    h.ok([ownerBudget(), ...(await approveAgentIxs(h.swig(config), roleId, agent.publicKey, 1_000n, owner()))], [h.payer]);
    let [m] = readMandates(h.swig(config), mint);
    expect(m.agent).toBe(agent.publicKey.toBase58());
    expect(m.remaining).toBe(5n * USDC);
    expect(m.usesPredicant).toBe(true);
    expect(m.expirySlot).toBeGreaterThan(h.slot());

    /** The agent's transaction for a buy spending at most `spend` in all (its limit plus the
     * 0.01 placement fee, both counted against the mandate), exactly as the agent tool builds it. */
    const order = async (spend: bigint, batchId: number) => {
      const limit = spend - 10_000n;
      const [[ix]] = await chain.instructions({ type: "order", owner: wallet.toBase58(), market, batchId, side: "yes", action: "buy", shares: spend, limit, slippageBps: 100 });
      const mandate = { swig: h.swig(config), wallet, roleId, view: m } as Mandate;
      return (await agentTransaction(mandate, agent.publicKey, [ix])).instructions;
    };

    /** The transaction failed inside the Swig program with `code`, and the page has a sentence for it. */
    const refusedBySwig = (fail: FailedTransactionMetadata | null, code: number) => {
      expect(fail).not.toBeNull();
      const logs = fail!.meta().logs().join("\n");
      if (process.env.SHOW_LOGS) console.log(logs);
      expect(logs).toContain(`Program ${SWIG_PROGRAM_ID.toBase58()} failed: custom program error: 0x${code.toString(16)}`);
      expect(swigRefusal(logs)).toBeTruthy();
    };

    // Over budget: 6 USDC with 5 allowed. Predicant accepts the order, then Swig refuses the spend; nothing moves.
    const before = h.lamports(wallet);
    refusedBySwig(h.send(await order(6n * USDC, 0), [agent]), SWIG_ERRORS.overBudget);
    expect(h.tokens(walletUsdc)).toBe(100n * USDC);

    // Within budget: 4 USDC, opening batch 0. The wallet pays the batch's refundable rent.
    h.ok(await order(4n * USDC, 0), [agent]);
    expect(h.tokens(walletUsdc)).toBe(96n * USDC);
    const rent = before - h.lamports(wallet);
    expect(rent).toBeGreaterThan(0n);
    [m] = readMandates(h.swig(config), mint);
    expect(m.remaining).toBe(1n * USDC);
    expect(m.solRemaining).toBe(SOL_ALLOWANCE - rent);

    // A second order over what is left (2 > 1), joining the open batch, is refused.
    refusedBySwig(h.send(await order(2n * USDC, 0), [agent]), SWIG_ERRORS.overBudget);

    // A plain token transfer out of the wallet is refused: only Predicant is allowed.
    const thief = Keypair.generate().publicKey;
    h.ok([ensureAtaIx(h.payer.publicKey, thief, mint)], [h.payer]);
    refusedBySwig(h.send(await wrapForAgent(h.swig(config), agent.publicKey, [transferCheckedIx(wallet, thief, mint, 1n, 6)]), [agent]), SWIG_ERRORS.programNotAllowed);
    expect(h.tokens(walletUsdc)).toBe(96n * USDC);

    // After the time window ends the agent is refused, even within budget (batch 0 has closed; 1 opens next).
    h.warp(1_100n);
    refusedBySwig(h.send(await order(1n * USDC, 1), [agent]), SWIG_ERRORS.expired);

    // The owner extends the window: the same order now goes through and uses up the budget.
    h.ok([ownerBudget(), ...(await approveAgentIxs(h.swig(config), roleId, agent.publicKey, 1_000n, owner()))], [h.payer]);
    h.ok(await order(1n * USDC, 1), [agent]);
    expect(readMandates(h.swig(config), mint)[0].remaining).toBe(0n);
    expect(h.tokens(walletUsdc)).toBe(95n * USDC);

    // The owner moves USDC back to their wallet; the agent cannot.
    const ownerUsdc = pda.ata(h.payer.publicKey, mint, TOKEN_PROGRAM);
    const had = h.tokens(ownerUsdc);
    h.ok([ownerBudget(), ...(await withdrawIxs(h.swig(config), { ...owner(), to: h.payer.publicKey, mint, amount: 90n * USDC, decimals: 6 }))], [h.payer]);
    expect(h.tokens(ownerUsdc)).toBe(had + 90n * USDC);
    expect(h.tokens(walletUsdc)).toBe(5n * USDC);

    // Revoke: the role is gone and the agent tool says so before sending anything.
    h.ok([ownerBudget(), ...(await revokeIxs(h.swig(config), roleId, owner()))], [h.payer]);
    expect(readMandates(h.swig(config), mint)).toHaveLength(0);
    await expect(wrapForAgent(h.swig(config), agent.publicKey, [])).rejects.toThrow(/no mandate/);
  });

  it("accepts the owner's approval in WebAuthn form, as the page's passkey signer sends it", async () => {
    const h = new Harness();
    const mint = Keypair.generate().publicKey;
    h.put(mint, TOKEN_PROGRAM, mintData(h.payer.publicKey, 10_000n * USDC));
    const secret = p256.utils.randomPrivateKey();
    const ownerPublicKey = compressP256(p256.getPublicKey(secret, false));
    const id = newSwigId();
    const made = await createWalletIxs({ payer: h.payer.publicKey, id, ownerPublicKey, mint });
    h.ok(made.ixs, [h.payer]);

    // A software authenticator: what a browser returns from navigator.credentials.get
    // (authenticator data, client data JSON with the challenge and origin, a DER signature).
    const authenticator = (key: Uint8Array) => ({
      get: async ({ publicKey }: { publicKey: { challenge: Uint8Array; rpId: string } }) => {
        const clientData = new TextEncoder().encode(
          JSON.stringify({ type: "webauthn.get", challenge: Buffer.from(publicKey.challenge).toString("base64url"), origin: "http://localhost:4880", crossOrigin: false }),
        );
        const authData = new Uint8Array([...sha256(new TextEncoder().encode(publicKey.rpId)), 0x05, 0, 0, 0, 1]);
        const signed = sha256(new Uint8Array([...authData, ...sha256(clientData)]));
        const der = p256.sign(signed, key, { lowS: true }).toDERRawBytes();
        const buf = (b: Uint8Array) => b.slice().buffer;
        return { rawId: new ArrayBuffer(16), response: { signature: buf(der), clientDataJSON: buf(clientData), authenticatorData: buf(authData), userHandle: buf(id) } };
      },
    });
    vi.stubGlobal("location", { hostname: "localhost", port: "4880" });
    const owner = { swigId: Buffer.from(id).toString("hex"), credentialId: "AAAAAAAAAAAAAAAAAAAAAA", publicKey: Buffer.from(ownerPublicKey).toString("hex") };
    const addWith = async (key: Uint8Array) => {
      vi.stubGlobal("navigator", { credentials: authenticator(key) });
      const ixs = await addMandateIxs(h.swig(made.configAddress), {
        payer: h.payer.publicKey,
        signingFn: passkeySigner(owner),
        currentSlot: h.slot(),
        ownerPublicKey,
        mint,
        budget: 5n * USDC,
        maxDurationSlots: 100_000n,
      });
      return h.send([ownerBudget(), ...ixs], [h.payer]);
    };
    try {
      // Another passkey's signature is refused; the owner's goes through.
      expect(await addWith(p256.utils.randomPrivateKey())).not.toBeNull();
      expect(await addWith(secret)).toBeNull();
      expect(readMandates(h.swig(made.configAddress), mint)).toHaveLength(1);
    } finally {
      vi.unstubAllGlobals();
    }
  });

  it("verifies whatever clientDataJSON the passkey returned, for add, approve, withdraw and stop", async () => {
    const h = new Harness();
    const mint = Keypair.generate().publicKey;
    h.put(mint, TOKEN_PROGRAM, mintData(h.payer.publicKey, 10_000n * USDC));
    h.put(pda.ata(h.payer.publicKey, mint, TOKEN_PROGRAM), TOKEN_PROGRAM, tokenAccountData(mint, h.payer.publicKey, 5_000n * USDC));
    const secret = p256.utils.randomPrivateKey();
    const ownerPublicKey = compressP256(p256.getPublicKey(secret, false));
    const id = newSwigId();
    const made = await createWalletIxs({ payer: h.payer.publicKey, id, ownerPublicKey, mint });
    h.ok(made.ixs, [h.payer]);
    const config = made.configAddress;
    const wallet = await walletAddressOf(h.swig(config));
    h.ok([transferCheckedIx(h.payer.publicKey, wallet, mint, 100n * USDC, 6)], [h.payer]);

    // The shapes of clientDataJSON browsers return. Chrome adds the last key to some
    // responses on purpose, so that nobody compares clientDataJSON against a template.
    const origin = "https://predicant.metavert.io";
    const shapes: Record<string, (challenge: string) => string> = {
      chrome: (c) => JSON.stringify({ type: "webauthn.get", challenge: c, origin, crossOrigin: false }),
      "chrome, extra key": (c) =>
        JSON.stringify({ type: "webauthn.get", challenge: c, origin, crossOrigin: false, other_keys_can_be_added_here: "do not compare clientDataJSON against a template. See https://goo.gl/yabPex" }),
      "keys in another order": (c) => JSON.stringify({ challenge: c, origin, type: "webauthn.get" }),
      "spaces and topOrigin": (c) => `{ "type" : "webauthn.get", "challenge" : "${c}", "origin" : "${origin}", "crossOrigin" : true, "topOrigin" : "${origin}" }`,
    };
    let shape = shapes.chrome;
    vi.stubGlobal("location", { hostname: "predicant.metavert.io", port: "" });
    vi.stubGlobal("navigator", {
      credentials: {
        get: async ({ publicKey }: { publicKey: { challenge: Uint8Array; rpId: string } }) => {
          const clientData = new TextEncoder().encode(shape(Buffer.from(publicKey.challenge).toString("base64url")));
          const authData = new Uint8Array([...sha256(new TextEncoder().encode(publicKey.rpId)), 0x05, 0, 0, 0, 1]);
          const der = p256.sign(sha256(new Uint8Array([...authData, ...sha256(clientData)])), secret, { lowS: true }).toDERRawBytes();
          const buf = (b: Uint8Array) => b.slice().buffer;
          return { rawId: new ArrayBuffer(16), response: { signature: buf(der), clientDataJSON: buf(clientData), authenticatorData: buf(authData), userHandle: buf(id) } };
        },
      },
    });
    const owner = { swigId: Buffer.from(id).toString("hex"), credentialId: "AAAAAAAAAAAAAAAAAAAAAA", publicKey: Buffer.from(ownerPublicKey).toString("hex") };
    const sig = (signingFn = passkeySigner(owner)) => ({ payer: h.payer.publicKey, signingFn, currentSlot: h.slot() });
    const ownerUsdc = pda.ata(h.payer.publicKey, mint, TOKEN_PROGRAM);
    try {
      for (const [name, s] of Object.entries(shapes)) {
        shape = s;
        const agent = Keypair.generate().publicKey;
        h.ok([ownerBudget(), ...(await addMandateIxs(h.swig(config), { ...sig(), ownerPublicKey, mint, budget: 5n * USDC, maxDurationSlots: 100_000n }))], [h.payer]);
        const roleId = newestRoleId(h.swig(config));
        h.ok([ownerBudget(), ...(await approveAgentIxs(h.swig(config), roleId, agent, 1_000n, sig()))], [h.payer]);
        expect(readMandates(h.swig(config), mint).find((m) => m.roleId === roleId)?.agent, name).toBe(agent.toBase58());
        const had = h.tokens(ownerUsdc);
        h.ok([ownerBudget(), ...(await withdrawIxs(h.swig(config), { ...sig(), to: h.payer.publicKey, mint, amount: 1n * USDC, decimals: 6 }))], [h.payer]);
        expect(h.tokens(ownerUsdc), name).toBe(had + 1n * USDC);
        h.ok([ownerBudget(), ...(await revokeIxs(h.swig(config), roleId, sig()))], [h.payer]);
        expect(readMandates(h.swig(config), mint).find((m) => m.roleId === roleId), name).toBeUndefined();
      }

      // What failed before. The SDK's own signer makes Swig rebuild clientDataJSON from a
      // template, so Chrome's extra key breaks the hash (3026 = 0xbd2, invalid message hash).
      const invalidHash = `${SWIG_PROGRAM_ID.toBase58()} failed: custom program error: 0xbd2`;
      const sdkSigner = getSecp256r1WebAuthnSigningFn({ rpId: "predicant.metavert.io", allowCredentials: [], userVerification: "required" });
      shape = shapes["chrome, extra key"];
      const add = (signingFn = sdkSigner) => addMandateIxs(h.swig(config), { ...sig(signingFn), ownerPublicKey, mint, budget: 5n * USDC, maxDurationSlots: 100_000n });
      expect(h.send([ownerBudget(), ...(await add())], [h.payer])?.meta().logs().join("\n")).toContain(invalidHash);
      // And the SDK's removal signs a payload length of 17 but sends the real one, which a passkey's suffix makes longer.
      shape = shapes.chrome;
      h.ok([ownerBudget(), ...(await add(passkeySigner(owner)))], [h.payer]);
      const roleId = newestRoleId(h.swig(config));
      const unpatched = await getRemoveAuthorityInstructions(h.swig(config), 0, roleId, sig());
      expect(h.send([ownerBudget(), ...unpatched], [h.payer])?.meta().logs().join("\n")).toContain(invalidHash);
      h.ok([ownerBudget(), ...(await revokeIxs(h.swig(config), roleId, sig()))], [h.payer]);
      expect(readMandates(h.swig(config), mint)).toHaveLength(0);
    } finally {
      vi.unstubAllGlobals();
    }
  });
});
