// @vitest-environment happy-dom
import { act, createElement } from "react";
import { createRoot, Root } from "react-dom/client";
import { createMemoryRouter, RouterProvider } from "react-router";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { StreamMessage, TradesPage, TradeView } from "../lib/types";

// A fake data source: a first page of trades and a stream the test drives.
const listeners = new Set<(m: StreamMessage) => void>();
let page: TradesPage;
const api = {
  trades: async () => page,
  onStream(cb: (m: StreamMessage) => void) {
    listeners.add(cb);
    return () => listeners.delete(cb);
  },
  epoch: 0,
};
vi.mock("../lib/data", () => ({ useData: () => api }));

const { RecentTrades } = await import("./Trades");

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const M = "Mkt1111111111111111111111111111111111111111";

function trade(i: number, over: Partial<TradeView> = {}): TradeView {
  return {
    id: `${M}:${i}:0`,
    market: M,
    title: "Will it rain?",
    kind: "web_proof",
    batch_id: i,
    index: 0,
    trader: "Trader111111111111111111111111111111111111",
    side: i % 2 ? "yes" : "no",
    action: "buy",
    shares: 2_000_000,
    price: null,
    amount: null,
    fee: null,
    status: "placed",
    slot: 1000 + i,
    ts: Math.floor(Date.now() / 1000) - 100 + i,
    signature: `sig${i}`,
    updated_slot: 1000 + i,
    ...over,
  };
}

function emit(t: TradeView) {
  for (const cb of listeners) cb({ type: "trade", market: t.market, slot: t.updated_slot, ts: t.ts, trade: t });
}

let host: HTMLDivElement;
let root: Root;

async function mount() {
  const router = createMemoryRouter([{ path: "/", element: createElement(RecentTrades, { market: M, title: "Will it rain?" }) }]);
  await act(async () => root.render(createElement(RouterProvider, { router })));
  await act(async () => {}); // the first page resolves
}

const section = () => host.querySelector("section")!;
const dialog = () => document.querySelector<HTMLElement>("[role='dialog']");
const tableRows = (el: ParentNode) => [...el.querySelectorAll("table tbody tr")];
const seeAll = () => [...section().querySelectorAll("button")].find((b) => b.textContent?.includes("See all trades"))!;

beforeEach(() => {
  page = { slot: 2000, now: Date.now() / 1000, trades: Array.from({ length: 25 }, (_, i) => trade(i)).reverse(), next: null, summary: { trades_1h: 0, volume_24h: 0, traders_24h: 0 } };
  listeners.clear();
  host = document.createElement("div");
  document.body.appendChild(host);
  root = createRoot(host);
});

afterEach(async () => {
  await act(async () => root.unmount());
  host.remove();
});

describe("a market's recent trades", () => {
  it("lists the newest five and counts the rest", async () => {
    await mount();
    expect(tableRows(section())).toHaveLength(5);
    expect(section().querySelectorAll("li")).toHaveLength(5); // the phone layout of the same five
    expect(section().querySelector("[data-testid='trades-rest']")?.textContent).toBe("20 more");
    expect(dialog()).toBeNull();
  });

  it("opens every trade in a modal that keeps updating while open", async () => {
    await mount();
    const button = seeAll();
    button.focus();
    await act(async () => button.click());
    const d = dialog()!;
    expect(d).not.toBeNull();
    expect(d.getAttribute("aria-modal")).toBe("true");
    expect(tableRows(d)).toHaveLength(25);
    expect(document.activeElement?.getAttribute("aria-label")).toBe("Close");
    expect(document.documentElement.classList.contains("modal-open")).toBe(true);

    // A new order streams in while the modal is open: it lands on top, in both views.
    await act(async () => emit(trade(30)));
    expect(tableRows(dialog()!)).toHaveLength(26);
    expect(tableRows(dialog()!)[0].textContent).toContain("In batch #30");
    expect(section().querySelector("[data-testid='trades-rest']")?.textContent).toBe("21 more");

    // Its batch clears: the same row updates in place.
    await act(async () => emit(trade(30, { status: "filled", price: 0.6, amount: 1_200_000, updated_slot: 1040 })));
    expect(tableRows(dialog()!)).toHaveLength(26);
    expect(tableRows(dialog()!)[0].textContent).toContain("Filled");

    // Escape closes it and gives the focus back to the button.
    await act(async () => window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape" })));
    expect(dialog()).toBeNull();
    expect(document.activeElement).toBe(button);
    expect(document.documentElement.classList.contains("modal-open")).toBe(false);
  });

  it("shows no See all with five trades or fewer", async () => {
    page = { ...page, trades: page.trades.slice(0, 4) };
    await mount();
    expect(tableRows(section())).toHaveLength(4);
    expect(seeAll()).toBeUndefined();
  });
});
