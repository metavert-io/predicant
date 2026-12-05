// @vitest-environment happy-dom
import { act, createElement } from "react";
import { createRoot, Root } from "react-dom/client";
import { createMemoryRouter, RouterProvider } from "react-router";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { FaucetClaim, FaucetStatus } from "../lib/types";

const OWNER = "Vote111111111111111111111111111111111111111";
let status: FaucetStatus;
let claim: FaucetClaim;
const claims: string[] = [];
// Stable, like the real provider's memoized functions.
const api = {
  faucetStatus: async () => status,
  faucet: async (owner: string) => {
    claims.push(owner);
    return claim;
  },
};
vi.mock("../lib/data", () => ({ useData: () => api }));
vi.mock("../lib/balances", () => ({ useBalances: () => ({ sol: 0, cash: 0, pnl: null, reload: () => undefined }) }));
vi.mock("../lib/wallet", () => ({ useActor: () => ({ address: OWNER, demo: false, walletName: "Test" }) }));

const { WelcomeDialog } = await import("./Welcome");

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const U = 1_000_000;
const base: FaucetStatus = { enabled: true, symbol: "pUSDC", mint: null, amount: 100 * U, every_secs: 3600, next_claim_at: null, now: 0 };
let host: HTMLDivElement;
let root: Root;

async function render() {
  const router = createMemoryRouter([{ path: "/", element: createElement(WelcomeDialog, { owner: OWNER, onClose: () => undefined }) }]);
  await act(async () => root.render(createElement(RouterProvider, { router })));
  await act(async () => new Promise((r) => setTimeout(r, 0)));
}
const dialog = () => document.querySelector<HTMLElement>("[role='dialog']")!;
const claimButton = () => document.querySelector<HTMLButtonElement>("[data-testid='welcome-claim']")!;

beforeEach(() => {
  claims.length = 0;
  host = document.createElement("div");
  document.body.appendChild(host);
  root = createRoot(host);
});
afterEach(async () => {
  await act(async () => root.unmount());
  host.remove();
});

describe("the Welcome modal's faucet step", () => {
  it("offers pUSDC and SOL in one claim the first time", async () => {
    status = { ...base, sol: { amount: 30_000_000, available: true, received: false, note: null } };
    claim = { signature: "s", sol_sent: 30_000_000, sol_note: null };
    await render();
    expect(claimButton().textContent).toContain("Get 100 pUSDC + 0.03 SOL");
    expect(dialog().textContent).toContain("covers creating a market and placing orders on devnet");
    // No separate SOL-faucet step while the claim brings SOL.
    expect(dialog().textContent).not.toContain("faucet.solana.com");
    await act(async () => claimButton().click());
    expect(claims).toEqual([OWNER]);
    expect(document.querySelector("[data-testid='welcome-sent']")?.textContent).toContain("100 pUSDC and 0.03 SOL are on the way");
  });

  it("gives pUSDC only once the SOL is had, says nothing more about SOL, and points to Solana's faucet", async () => {
    status = { ...base, sol: { amount: 30_000_000, available: false, received: true, note: null } };
    claim = { signature: "s", sol_sent: 0, sol_note: "This wallet already got its SOL." };
    await render();
    expect(claimButton().textContent?.trim()).toBe("Get 100 pUSDC");
    expect(dialog().textContent).toContain("faucet.solana.com");
    await act(async () => claimButton().click());
    expect(document.querySelector("[data-testid='welcome-sent']")?.textContent).toContain("100 pUSDC is on the way");
    expect(dialog().textContent).not.toContain("No SOL with it");
    expect(dialog().textContent).not.toContain("already got its SOL");
  });

  it("works with a gateway that has no SOL drop", async () => {
    status = { ...base };
    claim = { signature: "s" };
    await render();
    expect(claimButton().textContent?.trim()).toBe("Get 100 pUSDC");
    expect(dialog().textContent).toContain("faucet.solana.com");
  });

  it("says when the next claim opens instead of offering a claim that would fail", async () => {
    // The faucet's clock, not the browser's: next claim 42 minutes after its "now".
    status = { ...base, now: 1_000_000, next_claim_at: 1_000_000 + 42 * 60 };
    claim = { signature: "s" };
    await render();
    expect(claimButton()).toBeNull();
    expect(document.querySelector("[data-testid='welcome-wait']")?.textContent).toContain("next claim opens in 42 minutes");
    expect(claims).toEqual([]);
  });

  it("checks the faucet before offering the claim", async () => {
    const real = api.faucetStatus;
    api.faucetStatus = () => new Promise<FaucetStatus>(() => undefined);
    try {
      await render();
      expect(claimButton().disabled).toBe(true);
      expect(claimButton().textContent).toContain("Checking the faucet");
    } finally {
      api.faucetStatus = real;
    }
  });
});
