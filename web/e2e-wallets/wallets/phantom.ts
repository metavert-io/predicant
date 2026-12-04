/**
 * Phantom, driven through its own pages. Written against Phantom 26.44.0 (Chrome Web Store,
 * December 2026).
 *
 * Onboarding: onboarding.html → "I Already Have a Wallet" → "Import Private Key" (Solana) →
 * password → "Choose a username", which is skipped: the wallet already works, and a username
 * would register the test wallet with Phantom's servers. Testnet Mode: popup.html → account
 * menu → Settings → Developer Settings → Testnet Mode (Solana Devnet is its default).
 *
 * Approvals open notification.html. When Phantom can't simulate a transaction it shows
 * "Failed to simulate the results of this request", its button reads "Confirm (unsafe)", and
 * a second screen ("Are you sure?") needs a box ticked before "Yes, confirm (unsafe)".
 */
import { expect, type BrowserContext, type Page } from "@playwright/test";
import { warningTexts, type WalletDriver } from "./types";

const ACCOUNT = "Predicant e2e";

async function extPage(ctx: BrowserContext, extId: string, path: string): Promise<Page> {
  const existing = ctx.pages().find((p) => p.url().startsWith(`chrome-extension://${extId}/${path}`));
  if (existing) return existing;
  const p = await ctx.newPage();
  await p.goto(`chrome-extension://${extId}/${path}`);
  return p;
}

export const phantom: WalletDriver = {
  label: "Phantom",
  popup: /notification\.html/,

  async setup(ctx, extId, secret, password) {
    // The extension opens its onboarding tab on install; open it ourselves if it hasn't yet.
    const ob = await extPage(ctx, extId, "onboarding.html");
    await ob.getByRole("button", { name: /I already have a wallet/i }).click();
    await ob.getByRole("button", { name: /Import Private Key/i }).click();
    // Solana is the default chain for a private key.
    await expect(ob.getByRole("button", { name: /^Solana/ })).toBeVisible();
    await ob.getByRole("textbox", { name: /^Name$/i }).fill(ACCOUNT);
    await ob.getByRole("textbox", { name: /Private key/i }).fill(secret);
    await ob.getByRole("button", { name: /^Import$/i }).click();

    await ob.getByPlaceholder(/^Password$/i).fill(password);
    await ob.getByPlaceholder(/^Confirm Password$/i).fill(password);
    // A custom checkbox: its input doesn't report the change, the Continue button does.
    await ob.getByRole("checkbox").click();
    await expect(ob.getByRole("button", { name: /^Continue$/i })).toBeEnabled();
    await ob.getByRole("button", { name: /^Continue$/i }).click();
    // The username screen means the wallet exists; leave it there.
    await expect(ob.getByText(/Choose a username|all done|You're all set/i).first()).toBeVisible({ timeout: 30_000 });
    await ob.close();

    const pop = await extPage(ctx, extId, "popup.html");
    await expect(pop.getByRole("button", { name: ACCOUNT }).first()).toBeVisible({ timeout: 30_000 });
    // PREDICANT_PHANTOM_MAINNET_MODE=1 leaves Testnet Mode off, as a visitor who skipped the
    // devnet hint has it: Phantom then treats our devnet transactions as mainnet ones.
    if (process.env.PREDICANT_PHANTOM_MAINNET_MODE) {
      await pop.close();
      return;
    }
    await pop.getByRole("button", { name: ACCOUNT.charAt(0), exact: true }).first().click();
    await pop.getByRole("button", { name: /^Settings$/ }).first().click();
    await pop.getByRole("button", { name: /^Developer Settings/ }).click();
    const devnet = pop.getByRole("button", { name: /^Solana Devnet/ });
    if (!(await devnet.isVisible())) await pop.getByRole("button", { name: /^Testnet Mode/ }).click();
    await expect(devnet).toBeVisible();
    const box = devnet.getByRole("checkbox");
    if (!(await box.isChecked())) await devnet.click();
    await expect(box).toBeChecked();
    await expect(pop.getByText(/You are currently in Testnet Mode/i).first()).toBeVisible();
    await pop.close();
  },

  async approve(popup, a) {
    const action = popup.getByRole("button", { name: /^(Connect|Confirm|Approve|Sign)\b/i });
    // "Request blocked" (Testnet Mode off: it simulates our devnet transaction on mainnet) offers only
    // "Close" and "Proceed anyway (unsafe)".
    const blocked = popup.getByText(/^Proceed anyway \(unsafe\)$/i);
    await expect(action.or(blocked).first()).toBeVisible({ timeout: 30_000 });
    // Phantom simulates before it enables the button; give it a moment to show what it found.
    await popup.waitForTimeout(1_500);
    await a.shot(popup, "asked");
    for (const w of await warningTexts(popup)) await a.warn(popup, w);
    if (await blocked.isVisible().catch(() => false)) {
      a.note(`${a.request}: Phantom blocked the request; chose "Proceed anyway (unsafe)"`);
      await blocked.click();
      await expect(action.first()).toBeVisible({ timeout: 30_000 });
      await popup.waitForTimeout(1_500);
      await a.shot(popup, "after-block");
      for (const w of await warningTexts(popup)) await a.warn(popup, w);
    }
    await action.first().click();
    // "Confirm (unsafe)" leads to a second screen that has to be acknowledged.
    const sure = popup.getByText(/^Are you sure\?$/i);
    const next = await Promise.race([
      popup.waitForEvent("close", { timeout: 60_000 }).then(
        () => "closed" as const,
        () => "closed" as const,
      ),
      sure.waitFor({ timeout: 60_000 }).then(
        () => "sure" as const,
        () => "closed" as const,
      ),
    ]);
    if (next === "sure") {
      for (const w of await warningTexts(popup)) await a.warn(popup, w);
      await popup.getByRole("button", { name: /I understand/i }).click();
      await popup.getByText(/Yes, confirm \(unsafe\)/i).click();
      if (!popup.isClosed()) await popup.waitForEvent("close", { timeout: 30_000 });
    }
  },
};
