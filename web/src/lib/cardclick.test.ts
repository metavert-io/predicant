import { describe, expect, it } from "vitest";
import { DRAG_SLOP_PX, isSelecting, selectionInside } from "./cardclick";

const click = (x: number, y: number, detail = 1) => ({ clientX: x, clientY: y, detail });

describe("a click on a market card", () => {
  it("opens the market when it is a plain click", () => {
    expect(isSelecting({ x: 10, y: 10, hadSelection: false }, click(10, 10), false)).toBe(false);
    expect(isSelecting({ x: 10, y: 10, hadSelection: false }, click(10 + DRAG_SLOP_PX, 10 - DRAG_SLOP_PX), false)).toBe(false);
    expect(isSelecting(null, click(10, 10), false)).toBe(false);
  });

  it("doesn't when it is part of selecting text", () => {
    // A drag.
    expect(isSelecting({ x: 10, y: 10, hadSelection: false }, click(60, 12), false)).toBe(true);
    // A double or triple click selects a word or a line.
    expect(isSelecting({ x: 10, y: 10, hadSelection: false }, click(10, 10, 2), false)).toBe(true);
    expect(isSelecting(null, click(10, 10, 3), false)).toBe(true);
    // Text selected in the card now, or when the button went down (the click only clears it).
    expect(isSelecting({ x: 10, y: 10, hadSelection: false }, click(10, 10), true)).toBe(true);
    expect(isSelecting({ x: 10, y: 10, hadSelection: true }, click(10, 10), false)).toBe(true);
  });

  it("counts only a non-empty selection inside the card", () => {
    const root = { contains: (n: unknown) => n === "inside" } as unknown as Element;
    const sel = (anchor: string, focus: string, text: string, collapsed = false) => ({ isCollapsed: collapsed, anchorNode: anchor as unknown as Node, focusNode: focus as unknown as Node, toString: () => text });
    expect(selectionInside(root, sel("inside", "inside", "Will BTC/USD"))).toBe(true);
    expect(selectionInside(root, sel("outside", "inside", "BTC"))).toBe(true);
    expect(selectionInside(root, sel("outside", "outside", "BTC"))).toBe(false);
    expect(selectionInside(root, sel("inside", "inside", "  "))).toBe(false);
    expect(selectionInside(root, sel("inside", "inside", "x", true))).toBe(false);
    expect(selectionInside(root, null)).toBe(false);
  });
});
