// One-off: render web/tools/token/pusdc.svg to a 512x512 PNG (transparent corners).
import { chromium } from "@playwright/test";
import { readFileSync } from "node:fs";
const [src, out] = process.argv.slice(2);
const svg = readFileSync(src, "utf8");
const browser = await chromium.launch({ headless: true, args: ["--use-mock-keychain", "--password-store=basic"] });
const page = await browser.newPage({ viewport: { width: 512, height: 512 } });
await page.setContent(`<html><body style="margin:0;background:transparent">${svg}</body></html>`);
await page.locator("svg").screenshot({ path: out, omitBackground: true });
await browser.close();
