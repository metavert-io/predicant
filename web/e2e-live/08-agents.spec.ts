/**
 * Agents: give an agent a budget on the e2e agent wallet (a Swig wallet owned by
 * a passkey in Chromium's virtual authenticator), then stop it. The connected run
 * wallet pays the fees. The first run ever creates the agent wallet itself
 * ("Finish with your passkey"); later runs reuse it (e2e-live/passkey.ts).
 *
 * Two known bugs, both in how Swig checks a WebAuthn signature, are recognised
 * here by their exact signature and recorded as "known-bug" annotations (and in
 * the run's output) instead of failing the run; anything else fails it:
 *
 * 1. Chrome adds a random "other_keys_can_be_added_here" key to about one
 *    clientDataJSON in five, on purpose. Swig rebuilds clientDataJSON from a
 *    template (type, challenge, origin, crossOrigin), so that approval fails
 *    simulation with custom error 3026 (PermissionDeniedSecp256r1InvalidMessageHash)
 *    and the person must press again. The test presses again, at most twice.
 * 2. Removing a role ("Stop agent") signed through WebAuthn fails with 3026 every
 *    time, even with a plain clientDataJSON; the same removal signed with the raw
 *    P-256 key succeeds, and WebAuthn-signed approvals and withdrawals succeed.
 *    So a person can never stop an agent from the app. The test checks that this
 *    is still the failure, then removes the role from Node with the raw key
 *    (revokeLeftovers) so the wallet doesn't grow. When the app's Stop works,
 *    the test says so and passes.
 */
import type { Locator, Page } from "@playwright/test";
import { Keypair } from "@solana/web3.js";
import { loadTreasury } from "./fund";
import { expect, expectClean, open, test, type Watch } from "./fixtures";
import { note, noted } from "./live";
import { agentOwner, installPasskey, revokeLeftovers, type Passkey } from "./passkey";

test.describe.configure({ mode: "serial" });

const EXTRA_KEY = "other_keys_can_be_added_here";
const owner = () => agentOwner(loadTreasury());

type Outcome = { ok: true } | { ok: false; reports: Watch["reports"]; clientData: string[][]; toast: string };

/** Press `button` (then `confirm` in the dialog, if given) and wait for `success` or the failure toast. */
async function press(page: Page, watch: Watch, passkey: Passkey, button: Locator, success: string | RegExp, confirm?: string): Promise<Outcome> {
  const seen = passkey.clientData.length;
  const reports = watch.reports.length;
  await button.click();
  if (confirm) await page.getByRole("dialog").getByRole("button", { name: confirm }).click();
  const ok = page.getByRole("status").filter({ hasText: success }).last();
  const failed = page.getByRole("alert").filter({ hasText: "That did not go through" }).last();
  await expect(ok.or(failed)).toBeVisible({ timeout: 180_000 });
  if (await ok.isVisible()) return { ok: true };
  // The browser's error report leaves on a later tick: let it arrive before reading it.
  await page.waitForTimeout(1_500);
  const out = { ok: false as const, reports: watch.reports.slice(reports), clientData: passkey.clientData.slice(seen), toast: (await failed.textContent()) ?? "" };
  // Recognised failures are taken off the run's error list (the caller decides which they are).
  watch.reports.splice(reports);
  await failed.waitFor({ state: "detached", timeout: 30_000 }).catch(() => undefined);
  return out;
}

/** Custom error 3026 in a report, or a repeat the browser didn't report again (it reports one failure once in five minutes). */
const is3026 = (o: Exclude<Outcome, { ok: true }>, seenBefore: boolean) =>
  o.reports.length ? o.reports.some((r) => /"Custom":\s*3026/.test(r.error ?? "")) : seenBefore && /Simulation failed/.test(o.toast);

function knownBug(text: string): void {
  test.info().annotations.push({ type: "known-bug", description: text });
  console.warn(`known bug: ${text}`);
}

test("give an agent a budget with a passkey", async ({ page, wallet, watch }) => {
  const passkey = await installPasskey(page, owner());
  await open(page, "/agents");

  const finish = page.getByRole("button", { name: "Finish with your passkey" });
  const card = page.getByText("Your agent wallet", { exact: true });
  await expect(finish.or(card)).toBeVisible({ timeout: 60_000 });
  if (await finish.isVisible()) {
    // First run against this deployment: create the e2e agent wallet (its 0.06 SOL deposit stays there).
    await finish.click();
    await expect(page.getByRole("status").filter({ hasText: "Your agent wallet is ready" })).toBeVisible({ timeout: 120_000 });
  }
  await expect(card).toBeVisible({ timeout: 60_000 });

  const agent = Keypair.generate().publicKey.toBase58();
  await page.locator("#agent-key").fill(agent);
  await page.locator("#agent-budget").fill("1");
  await page.getByRole("button", { name: "1 day" }).click();
  const agents = page.getByRole("list", { name: "Agents with a budget" });
  const mine = agents.getByRole("listitem").filter({ hasText: agent.slice(0, 4) });

  // Two approvals: the budget, then the agent's key. If the second fails, the role waits with
  // an "Approve key" button, which is where a person would press again.
  let retries = 0;
  let seen3026 = false;
  for (;;) {
    const approveKey = mine.getByRole("button", { name: "Approve key" });
    const button = (await approveKey.count()) ? approveKey : page.getByRole("button", { name: "Approve with your passkey" });
    const o = await press(page, watch, passkey, button, /Your agent has its budget|Time window set/);
    if (o.ok) break;
    const extra = o.clientData.some((k) => k.includes(EXTRA_KEY));
    if (!(extra && is3026(o, seen3026)) || retries >= 2) {
      throw new Error(`a passkey approval failed: ${JSON.stringify(o)}`);
    }
    seen3026 = true;
    retries++;
  }
  if (retries) knownBug(`${retries} passkey approval(s) refused with Swig error 3026: Chrome added "${EXTRA_KEY}" to clientDataJSON; pressed again.`);
  await expect(mine).toContainText(/Can spend 1\.00 more pUSDC/, { timeout: 60_000 });
  note("agent", agent);
  expect(wallet.requests.filter((r) => r.kind === "signTransaction").length).toBeGreaterThanOrEqual(2);
  await expectClean(page, watch);
});

test("stop the agent with a passkey", async ({ page, watch }) => {
  const agent = noted("agent");
  test.skip(!agent, "No agent was given a budget in this run.");
  const passkey = await installPasskey(page, owner());
  await open(page, "/agents");
  const mine = page.getByRole("list", { name: "Agents with a budget" }).getByRole("listitem").filter({ hasText: agent!.slice(0, 4) });
  await expect(mine).toBeVisible({ timeout: 60_000 });
  const o = await press(page, watch, passkey, mine.getByRole("button", { name: "Stop agent" }), "Agent stopped", "Stop agent");
  if (o.ok) {
    console.log("Stop agent worked through WebAuthn: known bug 2 in 08-agents.spec.ts looks fixed; remove its handling.");
    await expect(mine).toHaveCount(0, { timeout: 60_000 });
  } else {
    const plain = o.clientData.length > 0 && o.clientData.every((k) => !k.includes(EXTRA_KEY));
    if (!is3026(o, false)) throw new Error(`Stop agent failed in a new way: ${JSON.stringify(o)}`);
    knownBug(
      plain
        ? "Stop agent (Swig remove-authority) signed through WebAuthn fails with error 3026 even with a plain clientDataJSON; removed from Node with the raw key instead."
        : `Stop agent failed with error 3026 (Chrome also added "${EXTRA_KEY}" this time); removed from Node with the raw key instead.`,
    );
  }
  await expectClean(page, watch);
});

// Whatever happened above, no budget role is left on the e2e agent wallet.
test.afterAll(async ({}, testInfo) => {
  void testInfo;
  const { runWalletAt } = await import("./fund");
  const { loadState } = await import("./run-state");
  const s = loadState();
  const removed = await revokeLeftovers(owner(), runWalletAt(loadTreasury(), s.lane, s.index)).catch((e) => {
    console.warn(`agent wallet cleanup failed: ${String(e).slice(0, 200)}`);
    return 0;
  });
  if (removed) console.log(`agent wallet cleanup: removed ${removed} budget role(s) from Node`);
});
