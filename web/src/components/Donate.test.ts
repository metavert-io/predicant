// @vitest-environment happy-dom
import { SystemInstruction, Transaction } from "@solana/web3.js";
import { act, createElement } from "react";
import { createRoot, Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { ChainSource } from "../lib/chain";

const OWNER = "Vote111111111111111111111111111111111111111";
const wallet: { address: string | null; connects: number } = { address: null, connects: 0 };
const sent: Transaction[][] = [];

vi.mock("../lib/wallet", () => ({
  useActor: () => ({
    address: wallet.address,
    signer: wallet.address ? { publicKey: wallet.address } : null,
    demo: false,
    walletName: "Test",
    connect: () => void wallet.connects++,
    disconnect: () => undefined,
  }),
}));
vi.mock("../lib/data", () => ({
  useData: () => ({
    submit: async () => ({ timings: [] }),
    sendBuilt: async (build: (c: ChainSource) => Promise<Transaction[]>) => {
      sent.push(await build({} as ChainSource));
      return { timings: [] };
    },
  }),
}));
vi.mock("../lib/balances", () => ({ useBalances: () => ({ sol: 2e9, cash: null, pnl: null, reload: () => undefined }) }));

const { DialogProvider } = await import("./Dialog");
const { DonateButton } = await import("./Donate");
const { config, DEVNET_DONATE_ADDRESS } = await import("../lib/config");

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let host: HTMLDivElement;
let root: Root;
const render = () => act(async () => root.render(createElement(DialogProvider, null, createElement(DonateButton))));
const button = (name: string) => [...document.querySelectorAll("button")].find((b) => b.textContent?.trim() === name || b.getAttribute("aria-label") === name)!;
const dialog = () => document.querySelector<HTMLElement>("[role='dialog']");

beforeEach(() => {
  wallet.address = null;
  wallet.connects = 0;
  sent.length = 0;
  host = document.createElement("div");
  document.body.appendChild(host);
  root = createRoot(host);
});

afterEach(async () => {
  await act(async () => root.unmount());
  host.remove();
});

describe("the footer's Donate button", () => {
  it("defaults to the project's devnet wallet off mainnet", () => {
    expect(DEVNET_DONATE_ADDRESS).toBe("2itiytomjHAhN3y6Ld7Ebu1duhb7zqHH883sr8PNX7Mb");
    expect(config.cluster).toBe("devnet");
    expect(config.donateAddress).toBe(DEVNET_DONATE_ADDRESS);
  });

  it("connects a wallet first, then opens", async () => {
    await render();
    await act(async () => button("Donate").click());
    expect(wallet.connects).toBe(1);
    expect(dialog()).toBeNull();
    wallet.address = OWNER;
    await render();
    expect(dialog()).not.toBeNull();
  });

  it("says devnet SOL has no value, shows the address and sends one plain transfer", async () => {
    wallet.address = OWNER;
    await render();
    await act(async () => button("Donate").click());
    const d = dialog()!;
    expect(d.querySelector("[data-testid='devnet-note']")?.textContent).toMatch(/devnet tokens with no value.*first SOL.*bots/);
    expect(d.querySelector("[data-testid='donate-address']")?.textContent).toBe(DEVNET_DONATE_ADDRESS);
    expect(document.activeElement?.tagName).toBe("INPUT");

    await act(async () => button("5 SOL").click());
    expect(button("Send 5 SOL").disabled).toBe(true); // the wallet has 2 SOL
    await act(async () => button("0.5 SOL").click());
    await act(async () => button("Send 0.5 SOL").click());
    expect(sent).toHaveLength(1);
    const t = SystemInstruction.decodeTransfer(sent[0][0].instructions[0]);
    expect([t.fromPubkey.toBase58(), t.toPubkey.toBase58(), t.lamports]).toEqual([OWNER, DEVNET_DONATE_ADDRESS, 500_000_000n]);
    expect(button("Done")).toBeTruthy();

    await act(async () => window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape" })));
    expect(dialog()).toBeNull();
  });
});
