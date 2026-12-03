// @vitest-environment happy-dom
import { afterEach, describe, expect, it, vi } from "vitest";
import { pollVisible } from "./visible";

function setHidden(hidden: boolean) {
  Object.defineProperty(document, "visibilityState", { configurable: true, get: () => (hidden ? "hidden" : "visible") });
  document.dispatchEvent(new Event("visibilitychange"));
}

describe("polling while the tab is visible", () => {
  afterEach(() => {
    vi.useRealTimers();
    setHidden(false);
  });

  it("skips ticks while hidden and catches up once when shown", () => {
    vi.useFakeTimers();
    const fn = vi.fn();
    const stop = pollVisible(fn, 1000);
    vi.advanceTimersByTime(2000);
    expect(fn).toHaveBeenCalledTimes(2);
    setHidden(true);
    vi.advanceTimersByTime(10_000);
    expect(fn).toHaveBeenCalledTimes(2);
    setHidden(false);
    expect(fn).toHaveBeenCalledTimes(3);
    // Shown again without a missed tick: no extra run.
    setHidden(true);
    setHidden(false);
    expect(fn).toHaveBeenCalledTimes(3);
    stop();
    vi.advanceTimersByTime(5000);
    expect(fn).toHaveBeenCalledTimes(3);
  });
});
