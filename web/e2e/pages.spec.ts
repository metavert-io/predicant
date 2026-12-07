import { expect, open, test } from "./fixtures";

test.describe("faucet, protocol menu and the build page", () => {
  test("the faucet sends 100 pUSDC and the first SOL, then waits an hour", async ({ page }) => {
    await open(page, "/faucet");
    const claim = page.getByTestId("faucet-claim");
    await expect(claim).toHaveText("Get 100 pUSDC + 0.03 SOL");
    await claim.click();
    await page.clock.runFor(1_000);
    await expect(page.getByText("100 pUSDC and 0.03 SOL sent")).toBeVisible();
    await expect(page.getByText("No SOL with it")).toHaveCount(0);
    await expect(page.getByRole("banner").getByRole("link", { name: /pUSDC$/ })).toHaveText("2,580.00 pUSDC");
    await expect(claim).toHaveText(/^Next claim in /);
    await expect(claim).toBeDisabled();
  });

  test("the protocol menu leads to the build page", async ({ page }) => {
    await open(page, "/");
    await page.getByRole("navigation", { name: "Main" }).getByRole("button", { name: "Protocol" }).click();
    const menu = page.getByRole("list", { name: "Protocol" });
    for (const name of ["White paper", "Get involved", "API", "Build on Predicant", "Sources", "Witnesses", "Health"]) await expect(menu.getByRole("link", { name: new RegExp(name) })).toBeVisible();
    await menu.getByRole("link", { name: /Build on Predicant/ }).click();
    await expect(page).toHaveURL(/#\/build$/);
    await expect(page.getByRole("heading", { level: 1 })).toHaveText("Build on an open prediction market");
    await expect(page.getByRole("heading", { name: "What you can build" })).toBeVisible();
    await expect(page.getByRole("heading", { name: "A market's life" })).toBeVisible();
    await expect(page.locator("main pre").first()).toBeVisible();
  });

  test("the protocol menu leads to a card for each way to take part", async ({ page }) => {
    await open(page, "/");
    await page.getByRole("navigation", { name: "Main" }).getByRole("button", { name: "Protocol" }).click();
    await page.getByRole("list", { name: "Protocol" }).getByRole("link", { name: /Get involved/ }).click();
    await expect(page).toHaveURL(/#\/get-involved$/);
    await expect(page.getByRole("heading", { level: 1 })).toHaveText("Eight ways to take part in Predicant");
    await expect(page.getByText("a test network.")).toBeVisible();
    const cards = page.getByRole("list", { name: "Ways to take part" }).locator(":scope > li");
    await expect(cards).toHaveCount(8);
    for (const name of ["Trade and create markets", "Build an AI agent", "Build an app", "Run a keeper", "Run a witness", "Vet data sources", "Audit and verify", "Contribute code"])
      await expect(page.getByRole("heading", { level: 2, name })).toBeVisible();
    await page.getByRole("link", { name: "Open Witnesses" }).click();
    await expect(page).toHaveURL(/#\/witnesses$/);
  });
});

test.describe("the white paper", () => {
  test("a footnote marker jumps to its note and back", async ({ page }) => {
    await open(page, "/whitepaper");
    const marker = page.locator("#note-ref-1");
    await marker.click();
    await page.clock.runFor(1_000);
    await expect(page.locator("#note-1")).toBeInViewport();
    await page.locator("#note-1").getByRole("link", { name: /back to the text/ }).click();
    await page.clock.runFor(1_000);
    await expect(marker).toBeInViewport();
  });

  test("every figure keeps its height before it loads", async ({ page }) => {
    await open(page, "/whitepaper");
    const sized = await page.locator(".paper-figure img").evaluateAll((imgs) => imgs.map((i) => Number(i.getAttribute("width")) > 0 && Number(i.getAttribute("height")) > 0));
    expect(sized.length).toBeGreaterThan(0);
    expect(sized.every(Boolean)).toBe(true);
  });
});
