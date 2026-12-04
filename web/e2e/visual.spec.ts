/**
 * The main pages, compared pixel by pixel with their baselines in __screenshots__.
 * The baselines are Linux renders (the CI image), so this runs on Linux only:
 * locally, run it in that image with e2e/docker.sh (add --update-snapshots after a
 * deliberate design change, then look at every changed image before committing).
 */
import { expect, open, SOL_MARKET, test } from "./fixtures";

test.skip(process.platform !== "linux", "screenshot baselines are Linux renders: run e2e/docker.sh");

const PAGES: Array<[name: string, path: string, fullPage: boolean]> = [
  ["markets", "/", true],
  ["market", `/m/${SOL_MARKET}`, false],
  ["portfolio", "/portfolio", true],
  ["rewards", "/rewards", true],
  ["faucet", "/faucet", false],
  ["build", "/build", false],
  ["health", "/health", true],
];

for (const [w, h] of [
  [1440, 900],
  [390, 844],
] as const) {
  test.describe(`at ${w} px`, () => {
    test.use({ viewport: { width: w, height: h } });
    for (const [name, path, fullPage] of PAGES) {
      test(`${name} looks the same`, async ({ page }) => {
        await open(page, path);
        await page.evaluate(() => document.fonts.ready);
        await expect(page).toHaveScreenshot(`${name}-${w}.png`, { fullPage });
      });
    }
  });
}
