// @vitest-environment happy-dom
// The faucet in demo mode: a claim sends 100 pUSDC (and the first claim's SOL),
// says so without any note about SOL that didn't come, then waits an hour.
import { afterAll, beforeAll, describe, expect, it } from "vitest";
import { click, closePage, main, openPage, waitFor } from "../test/app";

const claim = () => main().querySelector<HTMLButtonElement>("[data-testid='faucet-claim']")!;
const cash = () => main().querySelector("section[aria-labelledby], section")?.textContent ?? "";

beforeAll(() => openPage("/faucet", (t) => t.includes("Get 100 pUSDC")));
afterAll(closePage);

describe("the faucet page", () => {
  it("sends 100 pUSDC and the first claim's SOL, then waits an hour", async () => {
    expect(claim().textContent).toBe("Get 100 pUSDC + 0.03 SOL");
    expect(cash()).toContain("2,480.00");
    await click(claim());
    await waitFor(() => (document.body.textContent ?? "").includes("100 pUSDC and 0.03 SOL sent"));
    await waitFor(() => main().textContent!.includes("2,580.00"));
    expect(claim().textContent).toMatch(/^Next claim in /);
    expect(claim().disabled).toBe(true);
    expect(document.body.textContent).not.toContain("No SOL with it");
  });
});
