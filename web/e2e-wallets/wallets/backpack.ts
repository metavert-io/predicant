/**
 * Backpack, driven through its own pages. Written against Backpack 0.10.222.1 (Chrome Web Store,
 * December 2026).
 *
 * Onboarding: onboarding.html (it doesn't open by itself) → agree to the terms → "I already
 * have a wallet" → Solana → "Private key" → password. Backpack has no devnet switch: Settings →
 * Solana → RPC Connection → Custom takes the devnet RPC URL. Its pages are React Native Web:
 * few roles, so most selectors are visible words.
 *
 * Approvals open popup.html in a window (or take over a popup.html tab that is already open, so
 * setup closes its own).
 */
import { expect, type Page } from "@playwright/test";
import { RPC_URL } from "../fund";
import { warningTexts, type WalletDriver } from "./types";

async function open(p: Page, label: RegExp): Promise<void> {
  await p.getByText(label).first().click();
}

export const backpack: WalletDriver = {
  label: "Backpack",
  popup: /popup\.html/,
  host: "popup.html",
  hostAsks: /^(Approve|Deny)$/,

  async setup(ctx, extId, secret, password) {
    const ob = await ctx.newPage();
    await ob.goto(`chrome-extension://${extId}/onboarding.html`);
    await ob.getByRole("checkbox", { name: /I agree to the Terms/ }).click();
    await ob.getByRole("button", { name: /^I already have a wallet$/ }).click();
    await ob.getByRole("radio", { name: /^Solana/ }).click();
    await open(ob, /^Private key$/);
    await ob.getByRole("textbox", { name: /private key/i }).fill(secret);
    await ob.getByRole("button", { name: /^Import$/ }).click();
    const pw = ob.locator("input[type=password]");
    await expect(pw).toHaveCount(2, { timeout: 30_000 });
    await pw.nth(0).fill(password);
    await pw.nth(1).fill(password);
    await ob.getByRole("button", { name: /^Next$/ }).click();
    await expect(ob.getByText(/You're all good/)).toBeVisible({ timeout: 30_000 });
    await ob.close();

    // Devnet through a custom RPC: Settings (the avatar menu) → Solana → RPC Connection → Custom.
    const pop = await ctx.newPage();
    await pop.goto(`chrome-extension://${extId}/popup.html`);
    await expect(pop.getByText(/^Tokens$/).first()).toBeVisible({ timeout: 30_000 });
    await pop.mouse.click(28, 28);
    await open(pop, /^Settings$/);
    await pop.getByText(/^Solana$/).last().click();
    await open(pop, /^RPC Connection$/);
    await open(pop, /^Custom$/);
    await pop.getByPlaceholder("RPC URL").fill(RPC_URL);
    await open(pop, /^Update$/);
    await expect(pop.getByText(`Custom Rpc: ${RPC_URL}`)).toBeAttached({ timeout: 15_000 });
    await pop.close();
  },

  async approve(popup, a) {
    const action = popup.getByRole("button", { name: /^(Approve|Connect|Confirm|Sign)$/i });
    await expect(action.first()).toBeVisible({ timeout: 30_000 });
    await expect(action.first()).toBeEnabled({ timeout: 30_000 });
    await popup.waitForTimeout(1_500);
    await a.shot(popup, "asked");
    for (const w of await warningTexts(popup)) await a.warn(popup, w);
    await action.first().click();
    // In a pop-up window the window closes; in the kept-open popup.html tab the request goes away.
    const closed = await Promise.race([
      popup.waitForEvent("close", { timeout: 20_000 }),
      action.first().waitFor({ state: "hidden", timeout: 20_000 }),
    ]).then(
      () => true,
      () => false,
    );
    if (!closed && !popup.isClosed()) {
      // A second screen (a warning to acknowledge) in the same window.
      await a.shot(popup, "second");
      for (const w of await warningTexts(popup)) await a.warn(popup, w);
      const again = popup.getByRole("button", { name: /^(Approve|Confirm|Sign|Continue|Proceed|I understand)/i });
      if (await again.first().isVisible().catch(() => false)) {
        await again.first().click();
        await popup.waitForEvent("close", { timeout: 30_000 }).catch(() => undefined);
      }
    }
  },
};
