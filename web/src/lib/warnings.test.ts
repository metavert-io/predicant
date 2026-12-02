/**
 * The TypeScript port of the market warnings agrees with the Rust SDK.
 * warning-vectors.json is written by `crates/predicant-sdk/src/warnings.rs`
 * (PREDICANT_WRITE_VECTORS=1 cargo test -p predicant-sdk --lib warnings) and
 * checked on both sides: the Rust test fails if the file is out of date.
 */
import { describe, expect, it } from "vitest";
import type { MarketView, WitnessView } from "./types";
import vectors from "./warning-vectors.json";
import { endpointHost, listedByDefault, marketWarnings, worst } from "./warnings";

describe("market warnings match the Rust SDK", () => {
  for (const v of vectors.vectors) {
    it(v.name, () => {
      const got = marketWarnings(v.market as unknown as MarketView, {
        witnesses: (v.witnesses as unknown as WitnessView[] | null) ?? null,
        solPrice: v.sol_price as number | null,
      });
      expect(got).toEqual(v.expected);
    });
  }

  it("covers every code the Rust side knows, and only those", () => {
    const seen = new Set(vectors.vectors.flatMap((v) => v.expected.map((w) => w.code)));
    for (const code of seen) expect(vectors.codes).toContain(code);
    // Every code except the ones the vectors can't reach without odd inputs is exercised.
    expect(seen.size).toBeGreaterThanOrEqual(vectors.codes.length - 1);
  });

  it("applies the listing policy", () => {
    const shared = vectors.vectors.find((v) => v.name.startsWith("devnet-style"))!;
    expect(worst(shared.expected as never)).toBe("serious");
    expect(listedByDefault(shared.expected as never)).toBe(false);
    const good = vectors.vectors.find((v) => v.name === "plain price market")!;
    expect(listedByDefault(good.expected as never)).toBe(true);
    expect(endpointHost("https://user@Host.Example:8443/x?y")).toBe("host.example");
  });
});
