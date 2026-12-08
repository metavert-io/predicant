import { describe, expect, it } from "vitest";
import { askWallet, currentWait, isCancelled, subscribeWait, WAIT_CANCELLED } from "./walletwait";

describe("askWallet", () => {
  it("shows the wait until the wallet answers", async () => {
    let answer!: (v: string) => void;
    let changes = 0;
    const off = subscribeWait(() => changes++);
    const p = askWallet("Phantom", () => new Promise<string>((r) => (answer = r)), () => 1000);
    expect(currentWait()).toMatchObject({ wallet: "Phantom", since: 1000 });
    answer("signed");
    expect(await p).toBe("signed");
    expect(currentWait()).toBeNull();
    expect(changes).toBe(2);
    off();
  });

  it("passes the wallet's refusal on and clears the wait", async () => {
    await expect(askWallet("Phantom", () => Promise.reject(new Error("User rejected the request.")))).rejects.toThrow("User rejected");
    expect(currentWait()).toBeNull();
  });

  it("a cancel ends the wait, and the wallet's late answer is dropped", async () => {
    let answer!: (v: string) => void;
    const p = askWallet("Phantom", () => new Promise<string>((r) => (answer = r)));
    currentWait()!.cancel();
    const err = await p.catch((e) => e);
    expect(err.message).toBe(WAIT_CANCELLED);
    expect(isCancelled(err)).toBe(true);
    expect(currentWait()).toBeNull();
    answer("signed too late");
  });

  it("a late refusal after a cancel is not an unhandled rejection", async () => {
    let refuse!: (e: Error) => void;
    const p = askWallet(null, () => new Promise<string>((_, r) => (refuse = r)));
    currentWait()!.cancel();
    await p.catch(() => undefined);
    refuse(new Error("User rejected the request."));
    await new Promise((r) => setTimeout(r, 0));
  });
});
