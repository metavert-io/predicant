import { SystemInstruction, SystemProgram } from "@solana/web3.js";
import { describe, expect, it } from "vitest";
import { DEVNET_DONATE_ADDRESS } from "./config";
import { donationProblem, donationTx, FEE_ROOM, solToLamports } from "./donate";

const FROM = "Vote111111111111111111111111111111111111111";

describe("donations", () => {
  it("reads SOL amounts as lamports", () => {
    expect(solToLamports("0.5")).toBe(500_000_000n);
    expect(solToLamports("1")).toBe(1_000_000_000n);
    expect(solToLamports(" 5 ")).toBe(5_000_000_000n);
    expect(solToLamports("0.000000001")).toBe(1n);
    for (const bad of ["", "0", "-1", "abc", "1.0000000001", "."]) expect(solToLamports(bad)).toBeNull();
  });

  it("says plainly what's wrong", () => {
    expect(donationProblem("", null)).toBe("Enter an amount.");
    expect(donationProblem("lots", null)).toMatch(/amount in SOL/);
    expect(donationProblem("1", 1_000_000_000)).toMatch(/more than this wallet holds/);
    expect(donationProblem("1", 1_000_000_000 + Number(FEE_ROOM))).toBeNull();
    expect(donationProblem("1", null)).toBeNull();
  });

  it("is one plain SystemProgram transfer, paid by the donor", () => {
    const tx = donationTx(FROM, DEVNET_DONATE_ADDRESS, 1_500_000_000n);
    expect(tx.feePayer?.toBase58()).toBe(FROM);
    expect(tx.instructions).toHaveLength(1);
    const ix = tx.instructions[0];
    expect(ix.programId.equals(SystemProgram.programId)).toBe(true);
    const t = SystemInstruction.decodeTransfer(ix);
    expect(t.fromPubkey.toBase58()).toBe(FROM);
    expect(t.toPubkey.toBase58()).toBe(DEVNET_DONATE_ADDRESS);
    expect(t.lamports).toBe(1_500_000_000n);
  });
});
