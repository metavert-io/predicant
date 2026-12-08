// @vitest-environment happy-dom
import { act, createElement, useEffect } from "react";
import { createRoot, Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

let walletName = "Phantom";
vi.mock("@solana/wallet-adapter-react", () => ({ useWallet: () => ({ wallet: { adapter: { name: walletName } } }) }));

const { NetworkGuideDialog, NetworkGuideProvider, useNetworkGuide } = await import("./WalletNetworkGuide");
const { GUIDES, readChoice } = await import("../lib/walletnet");

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let host: HTMLDivElement;
let root: Root;
const q = (id: string) => document.querySelector<HTMLElement>(`[data-testid='${id}']`);
const flush = () => act(async () => new Promise((r) => setTimeout(r, 0)));

beforeEach(() => {
  localStorage.clear();
  host = document.createElement("div");
  document.body.appendChild(host);
  root = createRoot(host);
});
afterEach(() => {
  act(() => root.unmount());
  host.remove();
});

describe("the devnet guide", () => {
  it("lists each step and the illustration, and answers both ways", async () => {
    const answers: string[] = [];
    await act(async () => root.render(createElement(NetworkGuideDialog, { guide: GUIDES.phantom, onAnswer: (c: string) => answers.push(c) })));
    const dialog = document.querySelector("[role='dialog']")!;
    expect(dialog.textContent).toContain("Put Phantom on devnet");
    for (const s of GUIDES.phantom.steps) expect(dialog.textContent).toContain(s.label);
    expect(dialog.querySelector("[aria-hidden='true'] ul")?.children.length).toBe(GUIDES.phantom.steps.length);
    expect(document.activeElement).toBe(q("network-guide-on"));
    await act(async () => q("network-guide-on")!.click());
    await act(async () => q("network-guide-later")!.click());
    expect(answers).toEqual(["on", "later"]);
  });

  it("Backpack: checks the cluster again before taking 'I've turned it on'", async () => {
    const answers: string[] = [];
    let cluster: "devnet" | "other" = "other";
    await act(async () =>
      root.render(createElement(NetworkGuideDialog, { guide: GUIDES.backpack, onAnswer: (c: string) => answers.push(c), recheck: async () => cluster })),
    );
    expect(document.querySelector("[role='dialog']")!.textContent).toContain("https://api.devnet.solana.com");
    await act(async () => q("network-guide-on")!.click());
    await flush();
    expect(answers).toEqual([]);
    expect(q("network-guide-still")).not.toBeNull();
    cluster = "devnet";
    await act(async () => q("network-guide-on")!.click());
    await flush();
    expect(answers).toEqual(["on"]);
  });
});

describe("before the first transaction", () => {
  let api: ReturnType<typeof useNetworkGuide> = null;
  function Probe() {
    const g = useNetworkGuide();
    useEffect(() => {
      api = g;
    });
    return null;
  }
  async function mount() {
    await act(async () => root.render(createElement(NetworkGuideProvider, null, createElement(Probe))));
  }

  it("Phantom: shows the guide, waits for the answer and remembers it", async () => {
    walletName = "Phantom";
    await mount();
    let done: boolean | null = null;
    await act(async () => {
      void api!.ensure().then((v) => (done = v));
    });
    await flush();
    expect(q("network-guide")?.dataset.wallet).toBe("phantom");
    expect(done).toBeNull();
    await act(async () => q("network-guide-on")!.click());
    await flush();
    expect(done).toBe(true);
    expect(q("network-guide")).toBeNull();
    expect(readChoice("phantom")?.choice).toBe("on");
    // Remembered: the next transaction goes straight to the wallet.
    let again: boolean | null = null;
    await act(async () => {
      again = await api!.ensure();
    });
    expect(again).toBe(false);
    expect(q("network-guide")).toBeNull();
  });

  it("Phantom: closing the guide without an answer calls the transaction off", async () => {
    walletName = "Phantom";
    await mount();
    let err: Error | null = null;
    await act(async () => {
      void api!.ensure().catch((e) => (err = e));
    });
    await flush();
    // The visitor is told the transaction waits and where the wallet will ask.
    expect(q("network-guide-waiting")?.textContent).toContain("nothing has been sent");
    await act(async () => document.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true })));
    await flush();
    expect(q("network-guide")).toBeNull();
    expect(err!.message).toBe("Cancelled: nothing was sent.");
    // Not remembered as an answer: the guide shows again next time.
    expect(readChoice("phantom")).toBeNull();
  });

  it("other wallets: nothing to show", async () => {
    walletName = "Glow";
    await mount();
    let v: boolean | null = null;
    await act(async () => {
      v = await api!.ensure();
    });
    expect(v).toBe(false);
    expect(api!.wallet).toBeNull();
    expect(q("network-guide")).toBeNull();
  });
});
