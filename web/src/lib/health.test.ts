import { describe, expect, it } from "vitest";
import { ago, buckets, count } from "./health";

describe("health page helpers", () => {
  it("says durations and counts plainly", () => {
    expect(ago(42)).toBe("42 s");
    expect(ago(420)).toBe("7 min");
    expect(ago(3 * 3600)).toBe("3.0 h");
    expect(ago(3 * 86_400)).toBe("3 days");
    expect(count(1234)).toBe("1,234");
    expect(count(248_000)).toBe("248k");
    expect(count(2_500_000)).toBe("2.5M");
    expect(count(12_000_000)).toBe("12M");
  });

  it("fills a day of 10-minute buckets, zero where nothing was counted", () => {
    const now = 1_800_000_123;
    const end = now - (now % 600);
    const b = buckets([{ ts: end, credits: 5 }, { ts: end - 600, credits: 3 }, { ts: end - 200 * 600, credits: 9 }], now);
    expect(b).toHaveLength(144);
    expect(b[143]).toEqual({ ts: end, credits: 5 });
    expect(b[142].credits).toBe(3);
    expect(b.reduce((a, p) => a + p.credits, 0)).toBe(8);
  });
});
