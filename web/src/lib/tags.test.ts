/**
 * The tag normalizer and the MarketTags layout, checked against the program's
 * own Rust code (rust-vectors.json; see web/README.md, "Test vectors").
 */
import { BorshCoder, Idl } from "@anchor-lang/core";
import { PublicKey } from "@solana/web3.js";
import { describe, expect, it } from "vitest";
import idl from "../idl/predicant.json";
import v from "./rust-vectors.json";
import {
  codeHasInstruction,
  decodeMarketTags,
  MARKET_TAGS_LEN,
  marketTagsPda,
  MAX_TAG_LEN,
  MAX_TAGS,
  memcmpBytes,
  normalizeTag,
  normalizeTags,
  slotOffset,
  TAG_MARKET_DISCRIMINATOR,
} from "./tags";

describe("market tags match the program", () => {
  it("normalizes each tag like tags::normalize_tag", () => {
    expect(v.tags.one.length).toBeGreaterThan(20);
    for (const c of v.tags.one) expect(normalizeTag(c.input), JSON.stringify(c.input)).toEqual(c.result);
  });

  it("checks a market's list like tags::normalize_tags", () => {
    for (const c of v.tags.lists) expect(normalizeTags(c.input), JSON.stringify(c.input)).toEqual(c.result);
  });

  it("has the program's limits, layout and address", () => {
    expect(MAX_TAGS).toBe(v.tags.max_tags);
    expect(MAX_TAG_LEN).toBe(v.tags.max_tag_len);
    expect(MARKET_TAGS_LEN).toBe(v.tags.account_len);
    expect([0, 1, 2].map(slotOffset)).toEqual(v.tags.slot_offsets);
    expect(marketTagsPda(new PublicKey(v.tags.pda.market)).toBase58()).toBe(v.tags.pda.tags);
  });

  it("decodes a MarketTags account written by the Anchor coder", async () => {
    const coder = new BorshCoder(idl as Idl);
    const market = new PublicKey(v.tags.pda.market);
    const slot = (t: string) => ({ len: t.length, bytes: Array.from({ length: 24 }, (_, i) => t.charCodeAt(i) || 0) });
    const data = await coder.accounts.encode("MarketTags", { market, tags: [slot("nba"), slot("playoffs-2027"), { len: 0, bytes: new Array(24).fill(0) }], bump: 254 });
    expect(data.length).toBe(MARKET_TAGS_LEN);
    expect(decodeMarketTags(data)).toEqual({ market: market.toBase58(), tags: ["nba", "playoffs-2027"] });
    expect(Array.from(data.subarray(slotOffset(1), slotOffset(1) + 14))).toEqual(Array.from(memcmpBytes("playoffs-2027")));
    const wrong = Uint8Array.from(data);
    wrong[0] ^= 1;
    expect(decodeMarketTags(wrong)).toBeNull();
  });

  it("tells a program with tag_market from one without", () => {
    const code = new Uint8Array(64);
    code.set(TAG_MARKET_DISCRIMINATOR, 30);
    expect(codeHasInstruction(code, TAG_MARKET_DISCRIMINATOR)).toBe(true);
    expect(codeHasInstruction(new Uint8Array(64), TAG_MARKET_DISCRIMINATOR)).toBe(false);
  });
});
