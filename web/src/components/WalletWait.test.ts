// @vitest-environment happy-dom
import { act, createElement } from "react";
import { createRoot, Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { askWallet, WAIT_CANCELLED } from "../lib/walletwait";
import { NOTICE_AFTER_MS, WalletWaitNotice } from "./WalletWait";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let host: HTMLDivElement;
let root: Root;
const q = (id: string) => document.querySelector<HTMLElement>(`[data-testid='${id}']`);

beforeEach(() => {
  vi.useFakeTimers();
  host = document.createElement("div");
  document.body.appendChild(host);
  root = createRoot(host);
});
afterEach(() => {
  act(() => root.unmount());
  host.remove();
  vi.useRealTimers();
});

describe("waiting for the wallet", () => {
  it("says nothing while the wallet answers quickly", async () => {
    await act(async () => root.render(createElement(WalletWaitNotice)));
    let answer!: (v: string) => void;
    let p!: Promise<string>;
    await act(async () => {
      p = askWallet("Phantom", () => new Promise<string>((r) => (answer = r)));
    });
    await act(async () => vi.advanceTimersByTime(NOTICE_AFTER_MS - 1000));
    expect(q("wallet-wait")).toBeNull();
    await act(async () => {
      answer("signed");
      await p;
    });
    await act(async () => vi.advanceTimersByTime(5000));
    expect(q("wallet-wait")).toBeNull();
  });

  it("after a few seconds says where to look, and Cancel ends the wait", async () => {
    await act(async () => root.render(createElement(WalletWaitNotice)));
    let p!: Promise<unknown>;
    await act(async () => {
      p = askWallet("Phantom", () => new Promise<string>(() => undefined)).catch((e) => e);
    });
    await act(async () => vi.advanceTimersByTime(NOTICE_AFTER_MS + 50));
    const notice = q("wallet-wait")!;
    expect(notice.textContent).toContain("Waiting for Phantom");
    expect(notice.textContent).toContain("behind this one");
    expect(notice.textContent).toContain("Nothing has been sent yet");
    await act(async () => q("wallet-wait-cancel")!.click());
    expect(((await p) as Error).message).toBe(WAIT_CANCELLED);
    expect(q("wallet-wait")).toBeNull();
  });
});
