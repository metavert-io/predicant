/**
 * Every test starts with the clock frozen at T0 (timers run only when a test
 * advances them with page.clock.runFor), so the demo's simulated keeper and bots,
 * every countdown and every screenshot repeat exactly. Any uncaught error in the
 * page fails the test.
 */
import { expect, test as base, type Page } from "@playwright/test";
import { routePickerApis } from "./apis";

/** 2026-12-04 00:00 UTC: on a half-hour, so the demo's NBA game tips off exactly two days later. */
export const T0 = new Date("2026-12-04T00:00:00Z");
/** Demo markets (their addresses come from fixed seeds). */
export const SOL_MARKET = "9SeTK6bft24nzvwpGm8AUTx4bgVWkFn2aiKpQK7dMtvH";
export const BOS_MARKET = "6TpSraEyFsxyDaKEMDaaZFXppgn7imWQFxK2qZEMP1BH";
export const BOS_CLOSES = T0.getTime() + 2 * 86_400_000;
/** Demo markets the lists leave out (lib/listing.ts): a test market, and an INVALID result from before launch. */
export const TEST_MARKET = "AYTdcgXEMUyrtpMK51UzQbZTES3ua3X1EwfB4K582Bpm";
export const OLD_INVALID_MARKET = "5W1b835rj2qf9dxbi2G1YWkpZQxUbnHATCTHnqECHNPM";

export const test = base.extend<{ pageErrors: string[] }>({
  pageErrors: [
    async ({ page }, use) => {
      const errors: string[] = [];
      page.on("pageerror", (e) => errors.push(e.message));
      // The create form's pickers answer from saved responses, never the network.
      await routePickerApis(page);
      await page.clock.install({ time: T0 });
      await page.clock.pauseAt(T0);
      await use(errors);
      expect(errors, "uncaught errors in the page").toEqual([]);
    },
    { auto: true },
  ],
});

export { expect };

/** Open a hash route and let the first loads and a tick of the demo run. */
export async function open(page: Page, path: string): Promise<void> {
  await page.goto(`/#${path}`);
  await page.clock.runFor(500);
  await expect(page.locator("main")).toBeVisible();
}

/** Let the demo run, a second at a time, until `l` shows `text` (or the time is up). */
export async function runUntil(page: Page, l: import("@playwright/test").Locator, text: RegExp, maxMs = 30_000): Promise<void> {
  for (let t = 0; t < maxMs; t += 1_000) {
    if (text.test((await l.textContent()) ?? "")) return;
    await page.clock.runFor(1_000);
  }
  await expect(l).toContainText(text);
}

/** The page's width against the viewport: more means it scrolls sideways. */
export async function overflowX(page: Page): Promise<number> {
  return page.evaluate(() => document.documentElement.scrollWidth - document.documentElement.clientWidth);
}
