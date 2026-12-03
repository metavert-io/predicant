// @vitest-environment happy-dom
// The market page with a fake data layer: an older gateway's portfolio shape
// must not crash it, an order just placed shows as pending at once, and a
// failed refresh keeps the page up.
import { act, createElement, useCallback, useEffect, useRef, useState } from "react";
import { createRoot, Root } from "react-dom/client";
import { createMemoryRouter, RouterProvider } from "react-router";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { DataSource } from "../lib/source";
import type { MarketDetail, MarketView } from "../lib/types";

const OWNER = "Vote111111111111111111111111111111111111111";

/** Every mounted useLoad's reload, so a test can play "the next refresh". */
const reloads = new Set<() => void>();

// What the fake source answers; tests change these.
const state: { detail: MarketDetail | null; portfolio: unknown; failPortfolio: boolean; submitted: unknown[] } = { detail: null, portfolio: null, failPortfolio: false, submitted: [] };

const overrides: Record<string, unknown> = {
  getMarket: async () => structuredClone(state.detail!),
  history: async () => [],
  portfolio: async () => {
    if (state.failPortfolio) throw new Error("429 Too Many Requests");
    return structuredClone(state.portfolio);
  },
};
// Everything else (explainers, witnesses, …) from the demo fixtures.
const fakeSource = new Proxy({} as DataSource, {
  get: (_t, k: string) => {
    if (k in overrides) return overrides[k];
    const real = demo() as unknown as Record<string, unknown>;
    const v = real[k];
    return typeof v === "function" ? (v as (...a: unknown[]) => unknown).bind(real) : v;
  },
});
let demo: () => import("../lib/mock").MockSource;

vi.mock("../lib/data", () => ({
  useData: () => ({
    submit: async (action: unknown) => {
      state.submitted.push(action);
      return { timings: [], extra: { batch_id: 777 } };
    },
    sendBuilt: async () => ({ timings: [] }),
    onStream: () => () => undefined,
    read: (fn: (s: DataSource) => Promise<unknown>) => fn(fakeSource),
    trades: null,
    epoch: 0,
    kind: "gateway",
    slotRef: { current: { slot: 0, at: 0 } },
  }),
  useSlot: () => 0,
  // The real hook's contract, without timers: keeps the last data when a load fails.
  useLoad: (fn: ((s: DataSource) => Promise<unknown>) | null) => {
    const [data, setData] = useState<unknown>(null);
    const [error, setError] = useState<string | null>(null);
    const fnRef = useRef(fn);
    fnRef.current = fn;
    const reload = useCallback(() => {
      const f = fnRef.current;
      if (!f) return;
      f(fakeSource).then(
        (d) => {
          setData(d);
          setError(null);
        },
        (e: unknown) => setError(String(e)),
      );
    }, []);
    useEffect(() => {
      reloads.add(reload);
      reload();
      return () => void reloads.delete(reload);
    }, [reload]);
    return { data, error, loading: data === null, reload };
  },
}));

vi.mock("../lib/wallet", () => ({
  useActor: () => ({ address: OWNER, signer: { publicKey: OWNER }, demo: false, walletName: "Test", connect: () => undefined, disconnect: () => undefined }),
}));

vi.mock("../lib/balances", () => ({ useBalances: () => ({ sol: 5e9, cash: 100e6, pnl: null, reload: () => undefined }) }));

const { DialogProvider } = await import("../components/Dialog");
const { MarketPage } = await import("./Market");
const { mockSource } = await import("../lib/mock");
demo = mockSource;

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let host: HTMLDivElement;
let root: Root;
let m: MarketView;

async function mount() {
  const router = createMemoryRouter([{ path: "/m/:address", element: createElement(MarketPage), errorElement: createElement("p", null, "ROUTE ERROR") }], { initialEntries: [`/m/${m.address}`] });
  await act(async () => root.render(createElement(DialogProvider, null, createElement(RouterProvider, { router }))));
  await act(async () => {});
  await act(async () => {});
}

const text = () => host.textContent ?? "";

beforeEach(async () => {
  // A real market from the demo fixtures, trading, with a cleared batch.
  const src = mockSource();
  const { markets } = await src.listMarkets({});
  m = markets.find((x) => x.status === "trading" && x.rule_kind === "pyth_price") ?? markets[0];
  state.detail = await src.getMarket(m.address);
  state.failPortfolio = false;
  state.submitted = [];
  host = document.createElement("div");
  document.body.appendChild(host);
  root = createRoot(host);
});

afterEach(async () => {
  await act(async () => root.unmount());
  host.remove();
});

describe("the market page", () => {
  it("survives an older gateway's flat unclaimed rows and fills them in from the batch", async () => {
    const cleared = state.detail!.batches.find((b) => b.status === "cleared" && b.orders.some((o) => o.state === "filled"))!;
    const o = cleared.orders.find((x) => x.state === "filled")!;
    // Exactly what the old gateway sent: no title, no order, no price, and no `pending` at all.
    state.portfolio = { slot: 1, positions: [], usdc: 50_000_000, unclaimed: [{ market: m.address, batch_id: cleared.id, index: o.index, state: "filled" }, { market: m.address, batch_id: 9999, index: 0, state: "excluded" }] };
    await mount();
    expect(text()).not.toContain("ROUTE ERROR");
    expect(text()).toContain("On its way to you");
    expect(text()).toContain(`${o.side.toUpperCase()} filled, on its way to your wallet`);
    // The row the batches don't know about still shows, without a Claim button.
    expect(text()).toContain("Refund from batch #9999");
    expect([...host.querySelectorAll("button")].filter((b) => b.textContent === "Claim now")).toHaveLength(1);
  });

  it("shows an order as pending the moment it's placed", async () => {
    state.portfolio = { slot: 1, positions: [], usdc: 50_000_000, unclaimed: [], pending: [] };
    await mount();
    expect(host.querySelector("[data-testid='pending-orders']")).toBeNull();
    const buy = [...host.querySelectorAll("button")].find((b) => b.textContent === "Buy YES")!;
    expect(buy).toBeTruthy();
    await act(async () => buy.click());
    await act(async () => {});
    expect(state.submitted).toHaveLength(1);
    const pending = host.querySelector("[data-testid='pending-orders']");
    expect(pending?.textContent).toMatch(/Pending in batch #777: up to [\d.,]+ \S+ for [\d.,]+ YES\./);
    expect(pending?.textContent).toContain("It fills when the batch clears");
    expect(pending?.textContent).toContain("Sent; waiting for the network to show it.");
  });

  it("swaps the placed order for the gateway's pending entry", async () => {
    state.portfolio = { slot: 1, positions: [], usdc: 50_000_000, unclaimed: [], pending: [] };
    await mount();
    const buy = [...host.querySelectorAll("button")].find((b) => b.textContent === "Buy YES")!;
    await act(async () => buy.click());
    await act(async () => {});
    const sent = state.submitted[0] as { shares: bigint; limit: bigint };
    // The gateway now reports it (with its index), as the new `pending` field.
    state.portfolio = {
      slot: 2,
      positions: [],
      usdc: 48_000_000,
      unclaimed: [],
      pending: [{ market: m.address, title: m.title, batch_id: 777, close_slot: 0, order: { index: 4, owner: OWNER, side: "yes", action: "buy", shares: Number(sent.shares), limit: Number(sent.limit), state: "pending", amount: 0, fee: 0 } }],
    };
    await act(async () => reloads.forEach((r) => r()));
    await act(async () => {});
    const rows = host.querySelectorAll("[data-testid='pending-orders'] li");
    // The gateway's entry replaced the one shown on placing: one row, without the "Sent;" note.
    expect(rows).toHaveLength(1);
    expect(rows[0].textContent).toContain("Pending in batch #777");
    expect(rows[0].textContent).not.toContain("Sent;");
  });

  it("keeps the page up when a refresh fails", async () => {
    state.portfolio = { slot: 1, positions: [], usdc: 50_000_000, unclaimed: [], pending: [] };
    await mount();
    state.failPortfolio = true;
    const buy = [...host.querySelectorAll("button")].find((b) => b.textContent === "Buy YES")!;
    await act(async () => buy.click());
    await act(async () => {});
    expect(text()).not.toContain("ROUTE ERROR");
    expect(host.querySelector("[data-testid='pending-orders']")?.textContent).toContain("Pending in batch #777");
  });
});
