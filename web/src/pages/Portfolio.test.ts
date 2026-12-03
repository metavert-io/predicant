// @vitest-environment happy-dom
// The portfolio in demo mode: positions sorted by when they settle (soonest
// first) and by any column, the phone sort menu, and the history filters.
import { afterAll, beforeAll, describe, expect, it } from "vitest";
import { button, click, closePage, firstCells, main, openPage, setValue, waitFor } from "../test/app";

const positions = () => [...main().querySelectorAll("table")].find((t) => t.querySelector("thead")?.textContent?.includes("Settles"))!;
const history = () => [...main().querySelectorAll("table")].find((t) => t.querySelector("thead")?.textContent?.includes("Bought"))!;
const th = (t: Element, name: string) => [...t.querySelectorAll("th")].find((h) => h.textContent?.trim() === name)!;
/** The "Now worth" column as numbers, in row order. */
const worth = () => {
  const t = positions();
  const col = [...t.querySelectorAll("th")].findIndex((h) => h.textContent?.trim() === "Now worth");
  return [...t.querySelectorAll("tbody tr")].map((r) => Number(r.querySelectorAll("td")[col].textContent!.replace(/,/g, "")));
};

beforeAll(() => openPage("/portfolio", (t) => t.includes("Your record") && t.includes("Now worth")));
afterAll(closePage);

describe("the portfolio page", () => {
  it("lists positions soonest-settling first, and settled ones after the open ones", () => {
    expect(th(positions(), "Settles").getAttribute("aria-sort")).toBe("ascending");
    const rows = firstCells(positions());
    expect(rows.length).toBeGreaterThan(3);
    const settledAt = rows.findIndex((r) => r.includes("Settled"));
    expect(settledAt).toBeGreaterThan(0);
    // Nothing still open after the first settled one, except a market with no settle date.
    expect(rows.slice(settledAt).every((r) => r.includes("Settled") || !/YES at|NO at/.test(r))).toBe(true);
  });

  it("sorts by a column, both ways", async () => {
    await click(button("Now worth", positions()));
    await waitFor(() => th(positions(), "Now worth").getAttribute("aria-sort") === "descending");
    const down = worth();
    expect(down).toEqual([...down].sort((a, b) => b - a));
    await click(button("Now worth", positions()));
    await waitFor(() => th(positions(), "Now worth").getAttribute("aria-sort") === "ascending");
    expect(worth()).toEqual([...down].sort((a, b) => a - b));
  });

  it("offers the same orders in the phone sort menu", async () => {
    const select = main().querySelector<HTMLSelectElement>("select")!;
    const labels = [...select.options].map((o) => o.textContent);
    expect(labels).toEqual(expect.arrayContaining(["Settles soonest", "Settles latest", "Worth the most", "Market, A to Z"]));
    await setValue(select, "market-asc");
    await waitFor(() => th(positions(), "Market").getAttribute("aria-sort") === "ascending");
    const names = firstCells(positions());
    expect(names).toEqual([...names].sort((a, b) => a.localeCompare(b)));
    await setValue(select, "settles-asc");
  });

  it("shows the record and filters the history by result", async () => {
    expect(main().textContent).toContain("Win rate");
    const all = firstCells(history()).length;
    const won = Number(button(/^Won \d+$/, main())!.textContent!.replace(/\D/g, ""));
    expect(all).toBeGreaterThan(won);
    await click(button(/^Won \d+$/, main()));
    await waitFor(() => firstCells(history()).length === won);
    await click(button(/^All \d+$/, main()));
    await waitFor(() => firstCells(history()).length === all);
  });
});
