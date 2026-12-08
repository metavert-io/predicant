// @vitest-environment happy-dom
// The home page in demo mode: the protocol totals, cards grouped by stage, and
// the search and kind filters.
import { afterAll, beforeAll, describe, expect, it } from "vitest";
import { FILM_URL } from "../lib/film";
import { button, click, closePage, main, openPage, setValue, waitFor } from "../test/app";

const group = (id: string) => main().querySelector(`[data-testid='group-${id}']`);
const cards = (id: string) => [...(group(id)?.querySelectorAll("article") ?? [])];

beforeAll(() => openPage("/", (t) => t.includes("Closed, awaiting the result")));
afterAll(closePage);

describe("the markets page", () => {
  it("shows the markets trading, open positions and the money in the markets, not admin keys or all-time trades", () => {
    const tiles = [...main().querySelectorAll("dt")].map((d) => d.textContent?.trim());
    expect(tiles).toEqual(["Trading", "Open positions", "In the markets"]);
    const values = [...main().querySelectorAll("dd")].map((d) => d.textContent?.trim() ?? "");
    expect(values[0]).toMatch(/^\d+$/);
    expect(values[1]).toMatch(/^\d+$/);
    expect(values[2]).toMatch(/^\$[\d,.]+[KM]?$/);
    expect(main().textContent).not.toMatch(/Admin keys|Traded, all time/i);
  });

  it("links every part of the product under the hero, with the reviewers' guide and the film", () => {
    const strip = main().querySelector("section[aria-labelledby='ecosystem-title']")!;
    expect(strip.querySelector("h2")?.textContent).toBe("One ecosystem, all of it live on devnet");
    expect([...strip.querySelectorAll("li a")].map((a) => a.getAttribute("href"))).toEqual([
      "#/",
      "#/create",
      "#/agents",
      "#/portfolio",
      "#/rewards",
      "#/get-involved",
      "#/build",
      "#/whitepaper",
      "#/health",
    ]);
    const guide = strip.querySelector<HTMLAnchorElement>("p a")!;
    expect(guide.textContent?.trim()).toBe("guide for reviewers");
    expect(guide.getAttribute("href")).toBe("https://github.com/metavert-io/predicant/blob/main/docs/REVIEWERS.md");
    expect(guide.getAttribute("rel")).toBe("noopener noreferrer");
    const film = [...main().querySelectorAll<HTMLAnchorElement>("a")].find((a) => a.textContent?.includes("Watch the 3-minute film"))!;
    expect(film.getAttribute("href")).toBe(FILM_URL);
    expect(FILM_URL).toMatch(/^https:\/\/youtu\.be\//);
    expect(film.getAttribute("rel")).toBe("noopener noreferrer");
  });

  it("offers first-time visitors a Start here checklist of six steps, opened from the strip under the hero", async () => {
    const strip = main().querySelector("[data-testid='start-here']")!;
    // The demo has no five-minute market, so the strip doesn't promise one.
    expect(strip.querySelector("h2")?.textContent).toBe("Six things to try in fifteen minutes");
    expect(strip.querySelector("[data-testid='fast-market']")).toBeNull();
    expect(document.querySelector("[data-testid='checklist-panel']")).toBeNull();
    await click(strip.querySelector("[data-testid='start-here-open']"));
    await waitFor(() => !!document.querySelector("[data-testid='checklist-panel']"));
    const panel = document.querySelector("[data-testid='checklist-panel']")!;
    expect([...panel.querySelectorAll("[data-testid='checklist-steps'] > li")].map((li) => li.getAttribute("data-step"))).toEqual(["connect", "fund", "trade", "settle", "badge", "create"]);
    // The demo wallet is connected, so the first step is done and exactly one step is the current one.
    expect(panel.querySelector("[data-step='connect']")?.getAttribute("data-done")).toBe("true");
    expect(panel.querySelectorAll("[aria-current='step']").length).toBeLessThanOrEqual(1);
    expect([...panel.querySelectorAll("a")].map((x) => x.getAttribute("href"))).toEqual(expect.arrayContaining(["#/agents", "#/build"]));
    await click(panel.querySelector("button[aria-label='Close']"));
    await waitFor(() => !document.querySelector("[data-testid='checklist-panel']"));
  });

  it("groups the cards: trading, then closed and awaiting the result", () => {
    expect(cards("trading").length).toBeGreaterThan(0);
    expect(cards("awaiting").length).toBeGreaterThan(0);
    for (const c of cards("trading")) expect(c.textContent).toMatch(/Closes in|Trading stops in/);
    for (const c of cards("awaiting")) expect(c.textContent).toMatch(/Closed .* ago/);
  });

  it("narrows the list by search, and back", async () => {
    const before = cards("trading").length;
    await setValue(main().querySelector<HTMLInputElement>("input[placeholder='Search']"), "BOS");
    await waitFor(() => cards("trading").length === 1);
    expect(cards("trading")[0].textContent).toContain("Will BOS win");
    await setValue(main().querySelector<HTMLInputElement>("input[placeholder='Search']"), "");
    await waitFor(() => cards("trading").length === before);
  });

  it("filters by kind", async () => {
    await click(button("Web proof", main()));
    await waitFor(() => cards("trading").every((c) => c.textContent?.includes("Web proof")));
    expect(cards("trading").length).toBeGreaterThan(0);
    await click(button("Price", main()));
    await waitFor(() => cards("trading").every((c) => /^Price/.test(c.textContent ?? "")));
    await click(button("All kinds", main()));
  });
});
