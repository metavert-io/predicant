/**
 * Price markets in the browser: which witness readings the program accepts
 * for the opening checks, and the witness answers the app refuses.
 */
import { sha256 } from "@noble/hashes/sha2";
import { afterEach, describe, expect, it, vi } from "vitest";
import { askWitness, gather } from "./attest";
import { bytesToHex, statementDigest } from "./eventspec";
import { bpsPercent, priceCheck, priceEvidence, priceInExpo, PriceReading, volumeEvidence } from "./price";
import type { WitnessView } from "./types";
import { signDigest, witnessAddressOf } from "./webproof";

const reading = (i: number, fetchedAt: number, extracted: string, result = 1): PriceReading => ({
  witness: "0x" + String(i).repeat(40),
  result,
  extracted,
  fetchedAt,
  httpStatus: 200,
  contentSha256: "00".repeat(32),
  signature: "00".repeat(65),
  reason: "",
});

describe("opening readings", () => {
  // Pyth at $150.00, published at t = 1000.
  const rs = [reading(1, 990, "150.1"), reading(2, 995, "160"), reading(3, 1_100, "149.5"), reading(4, 850, "150"), reading(5, 1_010, "151.2"), reading(6, 1_000, "150", 2)];

  it("prices: fetched near the Pyth reading and within 2% of it, one per witness", () => {
    expect(priceEvidence(rs, 3, -8, 15_000_000_000n, 1_000)?.map((r) => r.witness[2])).toEqual(["1", "3", "5"]);
    expect(priceEvidence(rs, 4, -8, 15_000_000_000n, 1_000)).toBeNull();
    expect(priceEvidence([...rs, reading(1, 1_001, "150")], 4, -8, 15_000_000_000n, 1_000)).toBeNull();
  });

  it("volume: readings that hold, fetched in the last ten minutes", () => {
    expect(volumeEvidence(rs, 2, 1_100)?.map((r) => r.witness[2])).toEqual(["1", "2"]);
    expect(volumeEvidence(rs, 2, 1_700)).toBeNull();
  });

  it("form input: prices and percentages, exactly", () => {
    expect(priceInExpo("180.25", -8)).toBe(18_025_000_000n);
    expect(priceInExpo("$95,000", -8)).toBe(9_500_000_000_000n);
    expect(priceInExpo("2.555", -2)).toBeNull();
    expect(priceInExpo("-1", -8)).toBeNull();
    expect([bpsPercent(500), bpsPercent(-250), bpsPercent(1), bpsPercent(9_999)]).toEqual(["5.00", "2.50", "0.01", "99.99"]);
  });
});

describe("asking witnesses from the browser", () => {
  afterEach(() => vi.unstubAllGlobals());
  const key = sha256(new TextEncoder().encode("browser-witness"));
  const address = witnessAddressOf(key);
  const mint = "So11111111111111111111111111111111111111112";
  const check = priceCheck(mint, 0);
  const url = "https://api.coingecko.com/x";

  function answer(signWith: Uint8Array, extracted = "146.4") {
    vi.stubGlobal("fetch", async () => {
      const st = { url, check, fetchedAt: 1_800_000_000, httpStatus: 200, contentSha256: "cd".repeat(32), extracted, result: 1 };
      const signature = bytesToHex(signDigest(signWith, statementDigest(st)));
      return new Response(JSON.stringify({ statement: { version: 2, fetched_at: st.fetchedAt, http_status: 200, content_sha256: st.contentSha256, extracted, result: 1 }, signature: `0x${signature}` }), { status: 200 });
    });
  }

  it("accepts a reading signed by the witness asked", async () => {
    answer(key);
    const r = await askWitness("https://w.example/", address, url, check);
    expect(r).toMatchObject({ witness: address, result: 1, extracted: "146.4", fetchedAt: 1_800_000_000 });
  });

  it("refuses one signed by another key, and reports who didn't answer", async () => {
    answer(sha256(new TextEncoder().encode("someone else")));
    await expect(askWitness("https://w.example", address, url, check)).rejects.toThrow(/different witness/);
    const registry = [{ address, endpoint: "https://w.example", slashed: false }, { address: "0x" + "99".repeat(20), endpoint: "https://x.example", slashed: true }] as WitnessView[];
    const g = await gather([address, "0x" + "99".repeat(20), "0x" + "77".repeat(20)], registry, url, check);
    expect(g.readings).toHaveLength(0);
    expect(g.errors.map((e) => e.error)).toEqual(["slashed or withdrawn", "not registered", expect.stringMatching(/different witness/)]);
  });
});
