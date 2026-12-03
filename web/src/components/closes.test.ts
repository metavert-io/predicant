import { describe, expect, it } from "vitest";
import { countdown } from "../lib/format";
import { closesLine } from "./bits";

const NOW = 1_800_000_000;

describe("closing countdown", () => {
  it("counts minutes and seconds under an hour, rounding up", () => {
    expect(countdown(754)).toBe("12 min 34 s");
    expect(countdown(65.2)).toBe("1 min 06 s");
    expect(countdown(9)).toBe("9 s");
    expect(countdown(0.2)).toBe("1 s");
    expect(countdown(-3)).toBe("0 s");
  });

  it("switches to minutes and seconds only in the last hour", () => {
    expect(closesLine({ close_ts: NOW + 754, trading_end_ts: null }, NOW)).toBe("Closes in 12 min 34 s");
    expect(closesLine({ close_ts: NOW + 3600, trading_end_ts: null }, NOW)).toBe("Closes in 60 min 00 s");
    expect(closesLine({ close_ts: NOW + 3660, trading_end_ts: null }, NOW)).toBe("Closes in 1 h 1 min");
    expect(closesLine({ close_ts: NOW - 120, trading_end_ts: null }, NOW)).toBe("Closed 2 min ago");
  });

  it("counts down to an early end of trading while it's ahead", () => {
    expect(closesLine({ close_ts: NOW + 7200, trading_end_ts: NOW + 90 }, NOW)).toBe("Trading stops in 1 min 30 s");
    expect(closesLine({ close_ts: NOW + 600, trading_end_ts: NOW - 10 }, NOW)).toBe("Closes in 10 min 00 s");
  });
});
