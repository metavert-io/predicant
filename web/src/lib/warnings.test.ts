/**
 * The TypeScript port of the market warnings agrees with the Rust SDK.
 * warning-vectors.json is written by `crates/predicant-sdk/src/warnings.rs`
 * (PREDICANT_WRITE_VECTORS=1 cargo test -p predicant-sdk --lib warnings) and
 * checked on both sides: the Rust test fails if the file is out of date.
 */
import { describe, expect, it } from "vitest";
import type { MarketView, SourceView, WitnessView } from "./types";
import vectors from "./warning-vectors.json";
import { endpointHost, FREEZABLE_TEXT, listedByDefault, marketWarnings, mintFreezeAuthority, worst } from "./warnings";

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

  // Codes the Rust vectors don't reach yet; checked against the Rust texts below instead.
  const CHECKED_HERE = ["volume_check_no_tolerance", "collateral_not_stablecoin", "single_source", "any_one_source"];

  it("web markets: one source, or any one of several, is noted (warnings.rs one_source_or_any_one_of_several_is_noted)", () => {
    const web = vectors.vectors.find((v) => (v.market as { rule_kind: string }).rule_kind === "web_proof" && v.expected.length === 0)
      ?? vectors.vectors.find((v) => (v.market as { rule_kind: string }).rule_kind === "web_proof")!;
    const base = web.market as unknown as MarketView;
    const sources = base.rule.sources as SourceView[];
    expect(sources.length).toBeGreaterThan(1);
    const codes = (m: MarketView) => marketWarnings(m).map((w) => w.code);
    expect(codes(base)).not.toContain("single_source");
    expect(codes(base)).not.toContain("any_one_source");
    const anyOne = { ...base, rule: { ...base.rule, sources_needed: 1 } };
    expect(marketWarnings(anyOne).find((w) => w.code === "any_one_source")).toEqual({
      code: "any_one_source",
      severity: "info",
      text: `Any one of its ${sources.length} sources can show the result (another stands in if one is down); a listed source showing the opposite voids it.`,
    });
    const one = { ...base, rule: { ...base.rule, sources: sources.slice(0, 1), sources_needed: 1 } };
    expect(marketWarnings(one).find((w) => w.code === "single_source")).toEqual({
      code: "single_source",
      severity: "info",
      text: "It reads one source. If that source publishes something wrong, the witnesses will report it faithfully; a market that lists more sources can catch it.",
    });
    expect(codes(one)).not.toContain("any_one_source");
    // A view from before sources were lists: one source.
    const old = { ...base, rule: { ...base.rule } };
    delete (old.rule as Record<string, unknown>).sources;
    delete (old.rule as Record<string, unknown>).sources_needed;
    expect(codes(old)).toContain("single_source");
  });

  it("covers every code the Rust side knows, and only those", () => {
    const seen = new Set([...vectors.vectors.flatMap((v) => v.expected.map((w) => w.code)), ...CHECKED_HERE]);
    for (const code of seen) expect(vectors.codes).toContain(code);
    // Every code except the ones the vectors can't reach without odd inputs is exercised.
    expect(seen.size).toBeGreaterThanOrEqual(vectors.codes.length - 1);
  });

  it("price markets: a volume-check panel without fault tolerance, and collateral that isn't a known stablecoin", () => {
    const plain = vectors.vectors.find((v) => v.name === "plain price market")!;
    const base = plain.market as unknown as MarketView;
    const codes = (m: MarketView) => marketWarnings(m).map((w) => w.code);
    expect(codes(base)).not.toContain("volume_check_no_tolerance");
    expect(codes(base)).not.toContain("collateral_not_stablecoin");
    const three = { ...base, rule: { ...base.rule, witnesses: (base.rule.witnesses as string[]).slice(0, 3), threshold: 3 } };
    expect(marketWarnings(three).find((w) => w.code === "volume_check_no_tolerance")).toEqual({
      code: "volume_check_no_tolerance",
      severity: "caution",
      text: "The check that this token trades at least $50M a day relied on all 3 witnesses with no room for a faulty one.",
    });
    const one = { ...base, rule: { ...base.rule, witnesses: (base.rule.witnesses as string[]).slice(0, 1), threshold: 1 } };
    expect(marketWarnings(one).find((w) => w.code === "volume_check_no_tolerance")?.text).toBe(
      "The check that this token trades at least $50M a day relied on one witness with no room for a faulty one.",
    );
    const other = { ...base, collateral_mint: "So11111111111111111111111111111111111111112" };
    expect(marketWarnings(other).find((w) => w.code === "collateral_not_stablecoin")).toEqual({
      code: "collateral_not_stablecoin",
      severity: "caution",
      text: "It is settled in a token this app doesn't know as a dollar stablecoin, so payouts can gain or lose value on their own.",
    });
  });

  it("collateral with a freeze authority is noted only when the mint was read and has one (warnings.rs collateral_with_a_freeze_authority_is_noted)", () => {
    const base = vectors.vectors.find((v) => v.name === "plain price market")!.market as unknown as MarketView;
    const find = (m: MarketView) => marketWarnings(m).find((w) => w.code === "collateral_freezable");
    expect(find({ ...base, collateral_freezable: true })).toEqual({ code: "collateral_freezable", severity: "info", text: FREEZABLE_TEXT });
    expect(find({ ...base, collateral_freezable: false })).toBeUndefined();
    expect(find({ ...base, collateral_freezable: null })).toBeUndefined();
    const { collateral_freezable: _, ...older } = base;
    expect(find(older as MarketView)).toBeUndefined();
  });

  it("reads a mint's freeze authority from its COption tag", () => {
    const mint = new Uint8Array(82);
    expect(mintFreezeAuthority(mint)).toBe(false);
    mint[46] = 1;
    expect(mintFreezeAuthority(mint)).toBe(true);
    const t22 = new Uint8Array(170);
    t22.set(mint);
    expect(mintFreezeAuthority(t22)).toBe(true);
    expect(mintFreezeAuthority(mint.subarray(0, 81))).toBeNull();
    expect(mintFreezeAuthority(null)).toBeNull();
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
