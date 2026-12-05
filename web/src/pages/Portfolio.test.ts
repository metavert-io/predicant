// @vitest-environment happy-dom
// The portfolio in demo mode: Open positions with what to redeem first, then
// what settles next (awaiting a result before still trading); column sorting
// within each group and the phone sort menu; the Past tab (redeemed and lost,
// newest first); and the history filters.
import { afterAll, beforeAll, describe, expect, it } from "vitest";
import { button, click, closePage, firstCells, main, openPage, setValue, waitFor } from "../test/app";

const positions = () => [...main().querySelectorAll("table")].find((t) => t.querySelector("thead")?.textContent?.includes("Settles"))!;
const past = () => [...main().querySelectorAll("table")].find((t) => t.querySelector("thead")?.textContent?.includes("Put in"));
const history = () => [...main().querySelectorAll("table")].find((t) => t.querySelector("thead")?.textContent?.includes("Bought"))!;
const th = (t: Element, name: string) => [...t.querySelectorAll("th")].find((h) => h.textContent?.trim() === name)!;
const rowsOf = (t: Element, group?: string) => [...t.querySelectorAll<HTMLTableRowElement>(group ? `tbody tr[data-group="${group}"]` : "tbody tr[data-group]")];
const tab = (name: string) => [...main().querySelectorAll<HTMLButtonElement>('[role="tab"]')].find((b) => b.textContent?.startsWith(name));
/** The "Now worth" column as numbers, in row order, for a group. */
const worth = (group: string) => {
  const t = positions();
  const col = [...t.querySelectorAll("thead th")].findIndex((h) => h.textContent?.trim() === "Now worth");
  return rowsOf(t, group).map((r) => Number(r.querySelectorAll("td")[col].textContent!.replace(/,/g, "")));
};
const names = (group: string) => rowsOf(positions(), group).map((r) => r.querySelector("td")!.textContent!.trim());

beforeAll(() => openPage("/portfolio", (t) => t.includes("Your record") && t.includes("Now worth")));
afterAll(closePage);

describe("the portfolio page", () => {
  it("opens on Open: what to redeem first, then awaiting a result, then still trading", () => {
    expect(tab("Open")!.getAttribute("aria-selected")).toBe("true");
    expect(th(positions(), "Settles").getAttribute("aria-sort")).toBe("ascending");
    const groups = rowsOf(positions()).map((r) => r.dataset.group);
    expect(groups.filter((g) => g === "redeem").length).toBeGreaterThan(0);
    expect(groups.filter((g) => g === "awaiting").length).toBeGreaterThan(0);
    expect(groups.filter((g) => g === "trading").length).toBeGreaterThan(1);
    expect(groups).toEqual([...groups].sort((a, b) => ["redeem", "awaiting", "trading"].indexOf(a!) - ["redeem", "awaiting", "trading"].indexOf(b!)));
    // Each redeem row has its Redeem button, with the shimmering border.
    for (const r of rowsOf(positions(), "redeem")) expect(r.querySelector("button.btn--shimmer")?.textContent).toMatch(/^Redeem /);
    expect(main().querySelector('[data-testid="redeem-all"]')?.classList.contains("btn--shimmer")).toBe(true);
    // Losing positions are in Past, not here.
    expect(positions().textContent).not.toContain("worth nothing");
  });

  it("sorts by a column within each group, both ways, and keeps the choice in the URL", async () => {
    await click(button("Now worth", positions()));
    await waitFor(() => th(positions(), "Now worth").getAttribute("aria-sort") === "descending");
    expect(window.location.hash).toContain("sort=worth-desc");
    const down = worth("trading");
    expect(down).toEqual([...down].sort((a, b) => b - a));
    expect(rowsOf(positions())[0].dataset.group).toBe("redeem");
    await click(button("Now worth", positions()));
    await waitFor(() => th(positions(), "Now worth").getAttribute("aria-sort") === "ascending");
    expect(worth("trading")).toEqual([...down].sort((a, b) => a - b));
  });

  it("offers the same orders in the phone sort menu", async () => {
    const select = main().querySelector<HTMLSelectElement>("select")!;
    const labels = [...select.options].map((o) => o.textContent);
    expect(labels).toEqual(expect.arrayContaining(["Settles soonest", "Settles latest", "Worth the most", "Market, A to Z"]));
    await setValue(select, "market-asc");
    await waitFor(() => th(positions(), "Market").getAttribute("aria-sort") === "ascending");
    const trading = names("trading");
    expect(trading).toEqual([...trading].sort((a, b) => a.localeCompare(b)));
    await setValue(select, "settles-asc");
    await waitFor(() => !window.location.hash.includes("sort="));
  });

  it("lists finished markets under Past, newest settlement first, redeemed and lost", async () => {
    await click(tab("Past"));
    await waitFor(() => !!past());
    expect(window.location.hash).toContain("positions=past");
    const rows = [...past()!.querySelectorAll<HTMLTableRowElement>("tbody tr")];
    const kinds = rows.map((r) => r.dataset.kind);
    expect(kinds).toContain("redeemed");
    expect(kinds).toContain("lost");
    // The lost market whose worthless shares are still in the wallet.
    expect(rows.some((r) => r.dataset.kind === "lost" && r.textContent!.includes("still in your wallet, worth nothing"))).toBe(true);
    const dates = rows.map((r) => Date.parse(r.lastElementChild!.textContent!.replace(" UTC", "Z").replace(",", "")));
    expect(dates.every((d) => !Number.isNaN(d))).toBe(true);
    expect(dates).toEqual([...dates].sort((a, b) => b - a));
    await click(tab("Open"));
    await waitFor(() => !past() && !window.location.hash.includes("positions="));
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
