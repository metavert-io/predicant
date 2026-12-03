// @vitest-environment happy-dom
// Rewards in demo mode: earned badges first, then the ones closest to
// unlocking; the header's gift shows the nearest one; minting moves a badge to
// "In your wallet"; nothing offers to burn one.
import { afterAll, beforeAll, describe, expect, it } from "vitest";
import { button, click, closePage, main, openPage, waitFor } from "../test/app";

const items = () => [...main().querySelectorAll("li")].filter((li) => li.querySelector("h3"));
/** A locked badge's progress, 0–1, from its meter. */
const progress = (li: Element) => {
  const bar = li.querySelector("[role='progressbar']");
  const max = Number(bar?.getAttribute("aria-valuemax") ?? 0);
  return bar && max > 0 ? Number(bar.getAttribute("aria-valuenow")) / max : 0;
};
const gift = () => document.querySelector<HTMLAnchorElement>("header a[href='#/rewards']")!;

beforeAll(() => openPage("/rewards", (t) => t.includes("Not earned yet")));
afterAll(closePage);

describe("the rewards page", () => {
  it("orders badges: ready to mint, in your wallet, closest to unlocking, the rest", () => {
    const kind = items().map((li) => (button(/Mint/, li) ? "mint" : li.textContent?.includes("In your wallet") ? "owned" : progress(li) > 0 ? "near" : "rest"));
    const rank = { mint: 0, owned: 1, near: 2, rest: 3 } as const;
    expect(kind.map((k) => rank[k])).toEqual([...kind.map((k) => rank[k])].sort((a, b) => a - b));
    expect(kind).toContain("mint");
    expect(kind).toContain("near");
    const near = items().filter((li) => !button(/Mint/, li) && progress(li) > 0).map(progress);
    expect(near).toEqual([...near].sort((a, b) => b - a));
  });

  it("puts the closest badge's percentage on the header's gift", () => {
    const top = items().find((li) => !button(/Mint/, li) && progress(li) > 0)!;
    const pct = Math.floor(progress(top) * 100);
    expect(gift().getAttribute("aria-label")).toContain(`${pct}% of the way to ${top.querySelector("h3")!.textContent}`);
    expect(gift().querySelector(".gift-pct")?.textContent).toBe(`${pct}%`);
  });

  it("mints a badge into the wallet, and never offers to burn one", async () => {
    expect(button(/burn/i, main())).toBeUndefined();
    const ready = items().filter((li) => button(/Mint/, li)).length;
    await click(button(/Mint/, items()[0]));
    await waitFor(() => items().filter((li) => button(/Mint/, li)).length === ready - 1, 8000);
    expect(gift().getAttribute("aria-label")).toContain(`${ready - 1} badge${ready - 1 === 1 ? "" : "s"} ready to mint`);
  });
});
