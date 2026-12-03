/**
 * The claim check the Rewards page runs before the wallet signs a
 * gateway-built claim: honest claims pass, tampered ones are refused.
 * PDA vectors were printed by predicant_badges::client (Rust).
 */
import {
  ComputeBudgetProgram,
  Keypair,
  PublicKey,
  SystemProgram,
  SYSVAR_INSTRUCTIONS_PUBKEY,
  Transaction,
  TransactionInstruction,
  TransactionMessage,
  VersionedTransaction,
} from "@solana/web3.js";
import { Buffer } from "buffer";
import type { BadgeItem } from "./badges";
import { describe, expect, it } from "vitest";
import idl from "../idl/predicant_badges.json";
import {
  allSlots,
  askText,
  badgeMint,
  badgeReceipt,
  badgeTokenAccount,
  BADGES_PROGRAM,
  CATALOG,
  checkClaimTx,
  closestBadge,
  rewardsOrder,
  CLAIM_ATTESTED,
  CLAIM_ONCHAIN,
  demoBadges,
  ED25519_PROGRAM,
} from "./badges";
import { ATA_PROGRAM, SYSTEM_PROGRAM, TOKEN_2022_PROGRAM } from "./constants";

const OWNER = new PublicKey("9xQeWvG816bUx9EPjHmaT23yvVM2ZWbrrpZb9PusVFin");
const OTHER = Keypair.generate().publicKey;
const BLOCKHASH = "EETubP5AKHgjPAhzPAFcb8BAY1hMH639CWCFTqi3hq1k";

function claimIx(opts: { badge: number; tier: number; attested?: boolean; claimant?: PublicKey; mintFor?: PublicKey }): TransactionInstruction {
  const owner = opts.claimant ?? OWNER;
  const mintOwner = opts.mintFor ?? owner;
  const disc = opts.attested ? CLAIM_ATTESTED : CLAIM_ONCHAIN;
  const data = Buffer.alloc(opts.attested ? 8 + 2 + 32 + 8 : 10);
  Buffer.from(disc).copy(data, 0);
  data[8] = opts.badge;
  data[9] = opts.tier;
  return new TransactionInstruction({
    programId: BADGES_PROGRAM,
    keys: [
      { pubkey: owner, isSigner: owner.equals(OWNER), isWritable: true },
      { pubkey: badgeReceipt(opts.badge, opts.tier, mintOwner), isSigner: false, isWritable: true },
      { pubkey: badgeMint(opts.badge, opts.tier, mintOwner), isSigner: false, isWritable: true },
      { pubkey: badgeTokenAccount(opts.badge, opts.tier, mintOwner), isSigner: false, isWritable: true },
      { pubkey: SYSVAR_INSTRUCTIONS_PUBKEY, isSigner: false, isWritable: false },
      { pubkey: TOKEN_2022_PROGRAM, isSigner: false, isWritable: false },
      { pubkey: ATA_PROGRAM, isSigner: false, isWritable: false },
      { pubkey: SYSTEM_PROGRAM, isSigner: false, isWritable: false },
    ],
    data,
  });
}

const ed25519Ix = () => new TransactionInstruction({ programId: ED25519_PROGRAM, keys: [], data: Buffer.alloc(112 + 98) });

function wire(ixs: TransactionInstruction[], payer = OWNER): string {
  const tx = new Transaction({ feePayer: payer, recentBlockhash: BLOCKHASH }).add(...ixs);
  return tx.serialize({ requireAllSignatures: false, verifySignatures: false }).toString("base64");
}

/** What the gateway builds: a compute limit, the voucher check (attested only), then the claim. */
const honestOnchain = () => [ComputeBudgetProgram.setComputeUnitLimit({ units: 300_000 }), claimIx({ badge: 1, tier: 0 })];
const honestAttested = () => [ComputeBudgetProgram.setComputeUnitLimit({ units: 300_000 }), ed25519Ix(), claimIx({ badge: 5, tier: 2, attested: true })];

describe("badge addresses match the Rust client", () => {
  it.each([
    [1, 0, "2Mu93ra7JZAB618wJ8URJkkNhB7p6CUAQ7bknmztvQML", "B4Kgxij2LTN9bn8Wm2VcnaRKQgcYwi4vdN9v6GYGKbCy", "C6G8Wb6kZEPMyvBTEayfPdMYeYi6ExzsBrE5x46GVryV"],
    [5, 2, "2SED1yTHpyUrp7GRwNmFAkyHzXnacWzoSVen5QML8uP1", "2Le6mfZcsfkxUb4P15hCNXDUjjvkZyTUBQFMXguNVJVA", "Gyh2576A71o5q8JKgCHumPQhf7s5zXBXnaBFLn8amTjp"],
    [6, 3, "7akc9Bpd9FnPbsi8kYtLuixDoBHJRj7zNxsRARjgzguv", "65j85diZQtFdpU9HUuDHuH7NzcvoFPuuCaMPcTKV9RFS", "HrtwafUU1gknpQefdUtuqbgr1L45e9yPbeb5x1Ddmzg9"],
  ])("badge %i tier %i", (badge, tier, mint, receipt, ata) => {
    expect(badgeMint(badge, tier, OWNER).toBase58()).toBe(mint);
    expect(badgeReceipt(badge, tier, OWNER).toBase58()).toBe(receipt);
    expect(badgeTokenAccount(badge, tier, OWNER).toBase58()).toBe(ata);
  });

  it("uses the IDL's program id and claim discriminators", () => {
    expect(idl.address).toBe(BADGES_PROGRAM.toBase58());
    const disc = (name: string) => idl.instructions.find((i) => i.name === name)!.discriminator;
    expect(disc("claim_onchain")).toEqual(CLAIM_ONCHAIN);
    expect(disc("claim_attested")).toEqual(CLAIM_ATTESTED);
    expect(CATALOG.map((c) => c.id)).toEqual([1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14]);
    expect(allSlots()).toHaveLength(18);
  });
});

describe("checkClaimTx", () => {
  it("accepts an honest on-chain claim and an honest attested claim", () => {
    const tx = checkClaimTx(wire(honestOnchain()), OWNER.toBase58(), 1, 0);
    expect(tx.feePayer?.equals(OWNER)).toBe(true);
    expect(() => checkClaimTx(wire(honestAttested()), OWNER.toBase58(), 5, 2)).not.toThrow();
  });

  it("accepts a priority fee within the cap and the wallet's own badge account", () => {
    const ata = new TransactionInstruction({
      programId: ATA_PROGRAM,
      keys: [
        { pubkey: OWNER, isSigner: true, isWritable: true },
        { pubkey: badgeTokenAccount(1, 0, OWNER), isSigner: false, isWritable: true },
        { pubkey: OWNER, isSigner: false, isWritable: false },
        { pubkey: badgeMint(1, 0, OWNER), isSigner: false, isWritable: false },
        { pubkey: SYSTEM_PROGRAM, isSigner: false, isWritable: false },
        { pubkey: TOKEN_2022_PROGRAM, isSigner: false, isWritable: false },
      ],
      data: Buffer.from([1]),
    });
    const ixs = [ComputeBudgetProgram.setComputeUnitPrice({ microLamports: 50_000 }), ...honestOnchain(), ata];
    expect(() => checkClaimTx(wire(ixs), OWNER.toBase58(), 1, 0)).not.toThrow();
  });

  const refused: Array<[string, () => string, RegExp, number?, number?]> = [
    ["a transfer slipped in", () => wire([...honestOnchain(), SystemProgram.transfer({ fromPubkey: OWNER, toPubkey: OTHER, lamports: 1_000_000_000 })]), /unexpected program/],
    ["someone else paying", () => wire(honestOnchain(), OTHER), /fee payer/],
    ["a different badge than the one clicked", () => wire([ComputeBudgetProgram.setComputeUnitLimit({ units: 300_000 }), claimIx({ badge: 2, tier: 0 })]), /different badge/],
    ["a different tier than the one clicked", () => wire([ComputeBudgetProgram.setComputeUnitLimit({ units: 300_000 }), ed25519Ix(), claimIx({ badge: 5, tier: 3, attested: true })]), /different badge/, 5, 2],
    ["a claim for another wallet", () => wire([ComputeBudgetProgram.setComputeUnitLimit({ units: 300_000 }), claimIx({ badge: 1, tier: 0, claimant: OTHER })]), /different wallet/],
    ["another wallet's badge account", () => wire([ComputeBudgetProgram.setComputeUnitLimit({ units: 300_000 }), claimIx({ badge: 1, tier: 0, mintFor: OTHER })]), /different badge account/],
    ["a priority fee over the cap", () => wire([ComputeBudgetProgram.setComputeUnitPrice({ microLamports: 5_000_000 }), ...honestOnchain()]), /priority fee/],
    ["a compute limit over the cap", () => wire([ComputeBudgetProgram.setComputeUnitLimit({ units: 2_000_000 }), claimIx({ badge: 1, tier: 0 })]), /compute limit/],
    ["a heap request", () => wire([ComputeBudgetProgram.requestHeapFrame({ bytes: 256 * 1024 }), ...honestOnchain()]), /compute-budget/],
    ["a signature check on an on-chain claim", () => wire([ed25519Ix(), ...honestOnchain()]), /signature check/],
    ["two signature checks", () => wire([ed25519Ix(), ...honestAttested()]), /signature check/, 5, 2],
    ["an attested claim without its voucher check", () => wire([claimIx({ badge: 5, tier: 2, attested: true })]), /voucher/, 5, 2],
    ["two claims", () => wire([...honestOnchain(), claimIx({ badge: 1, tier: 0 })]), /exactly one claim/],
    ["no claim at all", () => wire([ComputeBudgetProgram.setComputeUnitLimit({ units: 300_000 })]), /exactly one claim/],
    [
      "a badge-program instruction that isn't a claim",
      () => {
        const ix = claimIx({ badge: 1, tier: 0 });
        ix.data = Buffer.from(ix.data);
        ix.data.fill(7, 0, 8);
        return wire([ix]);
      },
      /isn't a claim/,
    ],
    [
      "a token-account instruction for someone else",
      () =>
        wire([
          ...honestOnchain(),
          new TransactionInstruction({
            programId: ATA_PROGRAM,
            keys: [
              { pubkey: OWNER, isSigner: true, isWritable: true },
              { pubkey: OTHER, isSigner: false, isWritable: true },
              { pubkey: OTHER, isSigner: false, isWritable: false },
              { pubkey: badgeMint(1, 0, OWNER), isSigner: false, isWritable: false },
            ],
            data: Buffer.from([1]),
          }),
        ]),
      /token-account/,
    ],
    [
      "a second signer",
      () => {
        const ix = claimIx({ badge: 1, tier: 0 });
        ix.keys.push({ pubkey: OTHER, isSigner: true, isWritable: false });
        return wire([ix]);
      },
      /signer/,
    ],
    [
      "a versioned transaction",
      () => {
        const msg = new TransactionMessage({ payerKey: OWNER, recentBlockhash: BLOCKHASH, instructions: honestOnchain() }).compileToV0Message();
        return Buffer.from(new VersionedTransaction(msg).serialize()).toString("base64");
      },
      /unexpected kind/,
    ],
    ["bytes that aren't a transaction", () => Buffer.from("not a transaction").toString("base64"), /couldn't be read|unexpected/],
  ];

  it.each(refused)("refuses %s", (_name, build, message, badge = 1, tier = 0) => {
    expect(() => checkClaimTx(build(), OWNER.toBase58(), badge, tier)).toThrow(message);
  });

  it("refuses an honest claim when the person clicked a different badge", () => {
    expect(() => checkClaimTx(wire(honestOnchain()), OWNER.toBase58(), 2, 0)).toThrow(/different badge/);
    expect(() => checkClaimTx(wire(honestOnchain()), OTHER.toBase58(), 1, 0)).toThrow(/fee payer/);
  });
});

describe("demo badges", () => {
  it("has something to mint, something in progress and the counts add up", () => {
    const v = demoBadges(OWNER.toBase58(), new Set(["called-it"]), new Set());
    expect(v.badges).toHaveLength(18);
    expect(v.owned).toBe(1);
    expect(v.claimable).toBeGreaterThan(0);
    const regular = v.badges.find((b) => b.slug === "regular" && b.tier === "bronze")!;
    expect(regular.state).toBe("locked");
    expect(regular.progress.text).toBe("7 / 10 orders");
    expect(askText({ ...regular, tier: "silver" })).toBe("Have 50 orders filled.");
    expect(askText(v.badges.find((b) => b.slug === "high-roller" && b.tier === "gold")!)).toBe("Trade $10,000 in filled orders.");
    expect(askText(v.badges.find((b) => b.slug === "keeper")!)).toBe("Clear a batch of orders.");
  });
});

describe("closest badge and the Rewards order", () => {
  const item = (slug: string, state: BadgeItem["state"], current: number, target: number): BadgeItem =>
    ({ id: 0, slug, name: slug, tier: null, proof: "attested", description: "", image: "", metadata: "", progress: { current, target, unit: "", text: `${current} / ${target}` }, eligible: false, state, mint: "", token_account: "", receipt: "", evidence: [] }) as BadgeItem;
  const badges = [
    item("none-yet", "locked", 0, 10),
    item("burned", "burned", 1, 1),
    item("half", "locked", 5, 10),
    item("held", "owned", 1, 1),
    item("most", "locked", 82, 100),
    item("ready", "claimable", 1, 1),
    item("most-too", "locked", 41, 50),
  ];

  it("picks the locked badge furthest along, ties going to the one with less left", () => {
    expect(closestBadge({ badges })?.badge.slug).toBe("most-too");
    expect(closestBadge({ badges })?.share).toBe(0.82);
    expect(closestBadge({ badges: [item("none", "locked", 0, 5), item("held", "owned", 1, 1)] })).toBeNull();
    expect(closestBadge({ badges, chainOnly: true })).toBeNull();
    expect(closestBadge(null)).toBeNull();
  });

  it("orders earned, then closest to unlocking, then everything else", () => {
    expect(rewardsOrder(badges).map((b) => b.slug)).toEqual(["ready", "held", "most", "most-too", "half", "none-yet", "burned"]);
  });
});
