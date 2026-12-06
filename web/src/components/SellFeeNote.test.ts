// @vitest-environment happy-dom
// The order ticket's note for a sell that can't pay the placement fee: one faucet
// claim right there, plain words when the faucet won't send.
import { act, createElement } from "react";
import { createRoot, Root } from "react-dom/client";
import { createMemoryRouter, RouterProvider } from "react-router";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { FaucetClaim, FaucetStatus } from "../lib/types";

const OWNER = "Vote111111111111111111111111111111111111111";
const U = 1_000_000;
const base: FaucetStatus = { enabled: true, symbol: "pUSDC", mint: null, amount: 100 * U, every_secs: 3600, next_claim_at: null, now: Math.floor(Date.now() / 1000) };
let status: FaucetStatus;
let claim: () => Promise<FaucetClaim>;
const claims: string[] = [];
let reloads = 0;
const api = {
  gateway: "up",
  faucetStatus: async () => status,
  faucet: async (owner: string) => {
    claims.push(owner);
    return claim();
  },
};
vi.mock("../lib/data", () => ({ useData: () => api }));
vi.mock("../lib/balances", () => ({ useBalances: () => ({ sol: 1, cash: 0, pnl: null, reload: () => void reloads++ }) }));
vi.mock("../lib/wallet", () => ({ useActor: () => ({ address: OWNER, demo: false, walletName: "Test" }) }));

const { SellFeeNote } = await import("./SellFeeNote");

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let host: HTMLDivElement;
let root: Root;

async function render(props: Partial<{ cash: number; isCash: boolean }> = {}) {
  const el = createElement(SellFeeNote, { orderFee: 10_000, cash: 0, unit: "pUSDC", decimals: 6, isCash: true, ...props });
  const router = createMemoryRouter([{ path: "/", element: el }]);
  await act(async () => root.render(createElement(RouterProvider, { router })));
  await act(async () => new Promise((r) => setTimeout(r, 0)));
}
const note = () => document.querySelector<HTMLElement>("[data-testid='sell-fee-note']")!;
const button = () => document.querySelector<HTMLButtonElement>("[data-testid='sell-fee-claim']");

beforeEach(() => {
  claims.length = 0;
  reloads = 0;
  status = { ...base };
  claim = async () => ({ signature: "s" });
  host = document.createElement("div");
  document.body.appendChild(host);
  root = createRoot(host);
});
afterEach(async () => {
  await act(async () => root.unmount());
  host.remove();
});

describe("the sell fee note", () => {
  it("says what selling needs, and one click claims pUSDC and reads the balance again", async () => {
    await render();
    expect(note().textContent).toContain("Selling needs a small order fee of 0.01 pUSDC");
    expect(note().textContent).toContain("This wallet has no pUSDC.");
    expect(button()!.textContent).toBe("Get 100 pUSDC free");
    await act(async () => button()!.click());
    expect(claims).toEqual([OWNER]);
    expect(reloads).toBeGreaterThan(0);
    expect(document.querySelector("[data-testid='sell-fee-sent']")?.textContent).toContain("100 pUSDC is on the way. Sell turns on when it arrives.");
  });

  it("says plainly when the faucet won't send yet", async () => {
    claim = async () => {
      throw new Error("at most 3 claims per hour from one address: try again in 12 minutes");
    };
    await render();
    await act(async () => button()!.click());
    expect(document.querySelector("[data-testid='sell-fee-error']")?.textContent).toBe(
      "The faucet won't send to this wallet yet. At most 3 claims per hour from one address: try again in 12 minutes.",
    );
  });

  it("gives the wait instead of a button when this wallet claimed in the last hour", async () => {
    status = { ...base, next_claim_at: base.now + 20 * 60 };
    await render();
    expect(button()).toBeNull();
    expect(document.querySelector("[data-testid='sell-fee-wait']")?.textContent).toMatch(/next claim opens in 20 minutes; until then this wallet can't pay\s+the fee/);
  });

  it("offers no faucet for a market in another token", async () => {
    await render({ isCash: false, cash: 0 });
    expect(button()).toBeNull();
    expect(note().textContent).toContain("Add some pUSDC to this wallet, then sell.");
  });
});
