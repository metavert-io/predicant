/**
 * Solflare, driven through its own pages. Written against Solflare 2.44.2 (Chrome Web Store,
 * December 2026).
 *
 * Onboarding (wallet.html#/onboard) takes only a recovery phrase, so the extension first makes a
 * wallet of its own ("I need a new wallet": password only), which is never funded or used. The
 * run's key then comes in through My wallets → Add wallet → Import existing wallets → Private key,
 * and is selected. Network: Settings → General → Network → Devnet, then "Continue" in the
 * "Switching to Devnet" window.
 *
 * Approvals open confirm_popup.html.
 */
import { expect, type BrowserContext, type Page } from "@playwright/test";
import { warningTexts, type WalletDriver } from "./types";

const ACCOUNT = "Predicant e2e";

/** The extension's own onboarding tab (it opens one on install), or a new one after 10 s. */
async function walletPage(ctx: BrowserContext, extId: string, hash: string): Promise<Page> {
  const mine = (x: Page) => x.url().startsWith(`chrome-extension://${extId}/wallet.html`);
  const p = ctx.pages().find(mine) ?? (await ctx.waitForEvent("page", { predicate: mine, timeout: 10_000 }).catch(() => null)) ?? (await ctx.newPage());
  await p.goto(`chrome-extension://${extId}/wallet.html#${hash}`);
  return p;
}

export const solflare: WalletDriver = {
  label: "Solflare",
  popup: /confirm_popup\.html/,

  async setup(ctx, extId, secret, password) {
    const w = await walletPage(ctx, extId, "/onboard");
    // A wallet of the extension's own first (never funded): "Get started" → "Create new wallet".
    await w.getByRole("button", { name: /^Get started$/ }).click();
    const create = w.getByRole("button", { name: /^Create new wallet$/ });
    if (await create.isVisible({ timeout: 5_000 }).catch(() => false)) await create.click();
    await w.getByRole("textbox", { name: /^New Password/ }).fill(password);
    await w.getByRole("textbox", { name: /^Repeat Password/ }).fill(password);
    // The terms box is a hidden input styled by its wrapper.
    await w.locator("div:has(> input[name=termsAccepted])").click();
    await w.getByRole("button", { name: /^Continue$/ }).click();
    await expect(w).toHaveURL(/#\/portfolio/, { timeout: 30_000 });

    // Import the run's key and make it the active wallet.
    await w.goto(`chrome-extension://${extId}/wallet.html#/wallet-management/add-wallet/import-wallet/private-key`);
    await w.getByRole("textbox", { name: /^Wallet name$/ }).fill(ACCOUNT);
    await w.getByRole("textbox", { name: /private key/i }).fill(secret);
    await w.getByRole("button", { name: /^Import$/ }).click();
    await expect(w).toHaveURL(/#\/wallet-management$/, { timeout: 30_000 });
    await w.getByRole("button", { name: ACCOUNT, exact: true }).click();
    // The header's wallet button now names it ("PE Predicant e2e yGGT…UAvJ").
    await expect(w.getByRole("button", { name: new RegExp(`${ACCOUNT} [1-9A-HJ-NP-Za-km-z]{4}`) }).first()).toBeVisible({ timeout: 30_000 });

    // Devnet.
    await w.goto(`chrome-extension://${extId}/wallet.html#/settings`);
    const network = w.locator("div", { has: w.getByText(/^Network$/) }).getByRole("combobox").last();
    await network.click();
    await w.getByRole("option", { name: /^Devnet$/ }).click();
    const sure = w.getByRole("button", { name: /^Continue$/ });
    if (await sure.isVisible({ timeout: 5_000 }).catch(() => false)) await sure.click();
    await expect(network).toContainText(/Devnet/);
    await w.close();
  },

  async approve(popup, a) {
    await popup.waitForLoadState("load").catch(() => undefined);
    const action = popup.getByRole("button", { name: /^(Connect|Confirm|Approve|Sign|Continue)\b/i });
    await expect(action.first()).toBeVisible({ timeout: 30_000 });
    // Solflare simulates and scans before it settles what it shows.
    await popup.waitForTimeout(2_000);
    await a.shot(popup, "asked");
    for (const w of await warningTexts(popup)) await a.warn(popup, w);
    // "Unknown site" keeps Approve disabled until "I trust this site" is ticked.
    const trust = popup.getByText(/^I trust this site$/);
    if (await trust.isVisible().catch(() => false)) {
      await trust.click();
      a.note(`${a.request}: ticked Solflare's "I trust this site"`);
    }
    await expect(action.first()).toBeEnabled({ timeout: 30_000 });
    await action.first().click();
    // A risky request can lead to a second confirmation in the same window.
    const closed = await popup.waitForEvent("close", { timeout: 20_000 }).then(
      () => true,
      () => false,
    );
    if (!closed && !popup.isClosed()) {
      await a.shot(popup, "second");
      for (const w of await warningTexts(popup)) await a.warn(popup, w);
      const again = popup.getByRole("button", { name: /^(Connect|Confirm|Approve|Sign|Continue|Proceed|I understand)/i });
      await again.first().click();
      await popup.waitForEvent("close", { timeout: 30_000 });
    }
  },
};
