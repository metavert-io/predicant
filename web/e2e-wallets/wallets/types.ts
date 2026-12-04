import type { BrowserContext, Page } from "@playwright/test";

/** What a wallet showed while asking to approve something: a warning, its words and a screenshot. */
export interface WalletWarning {
  /** Which of our requests it was about: "connect", "donate", "order", "badge"… */
  request: string;
  text: string;
  screenshot?: string;
}

export interface ApproveContext {
  /** Which of our requests this approval is for. */
  request: string;
  /** Record a warning the wallet showed (with a screenshot of its window). */
  warn(popup: Page, text: string): Promise<void>;
  /** Keep a screenshot of the wallet's window as it asked (approvals/<wallet>-<request>-<label>.png). */
  shot(popup: Page, label: string): Promise<void>;
  /** A note for the report (e.g. the wallet closed its window by itself). */
  note(text: string): void;
}

/**
 * One wallet extension, driven only through its own pages: onboarding with the run's private
 * key, its network set to devnet, and approving pop-ups. Selectors are roles and visible words,
 * so small layout changes don't break them; each driver names the version it was written against.
 */
export interface WalletDriver {
  /** As it appears in the app's wallet list (Wallet Standard name). */
  label: string;
  /** The URL path of the window it opens to ask for approval (e.g. Phantom's notification.html). */
  popup: RegExp;
  /**
   * Headless Chromium can't show an extension's toolbar pop-up, and some wallets ask only there.
   * With `host` set, that page (e.g. "popup.html") is kept open as a tab, where those wallets show
   * the request instead; `hostAsks` names the buttons that mean a request is showing.
   */
  host?: string;
  hostAsks?: RegExp;
  /** Onboard: import `secret` (base58, 64 bytes), lock with `password`, switch to devnet. */
  setup(ctx: BrowserContext, extId: string, secret: string, password: string): Promise<void>;
  /** Approve one request in the wallet's pop-up, recording any warning it shows. */
  approve(popup: Page, ctx: ApproveContext): Promise<void>;
}

/** Words wallets use when they warn about a request. */
export const WARNING_WORDS =
  /simulat|unsafe|malicious|blocked|could(?:n't| not)|unable to|failed|warning|risk|suspicious|not (?:be )?verified|unknown|insufficient|error|reverted|expected to fail/i;

/** The wallet pop-up for the next request: the next extension page that opens (or one already open). */
export async function nextPopup(ctx: BrowserContext, extId: string, driver: WalletDriver, trigger: () => Promise<void>, timeout = 30_000): Promise<Page> {
  const isPopup = (p: Page) => p.url().startsWith(`chrome-extension://${extId}/`) && driver.popup.test(new URL(p.url()).pathname + new URL(p.url()).search);
  let host: Page | null = null;
  if (driver.host) {
    const url = `chrome-extension://${extId}/${driver.host}`;
    host = ctx.pages().find((p) => p.url().startsWith(url)) ?? (await ctx.newPage());
    if (!host.url().startsWith(url)) await host.goto(url);
  }
  const opened = ctx.waitForEvent("page", { predicate: isPopup, timeout });
  const inHost = host && driver.hostAsks ? host.getByRole("button", { name: driver.hostAsks }).first().waitFor({ timeout }).then(() => host!) : null;
  // Whichever shows the request first; the other wait is left to time out quietly.
  opened.catch(() => undefined);
  inHost?.catch(() => undefined);
  await trigger();
  const p = await (inHost ? Promise.any([opened, inHost]) : opened).catch(() => {
    throw new Error(`${driver.label} showed no approval window within ${timeout / 1000} s`);
  });
  await p.waitForLoadState("domcontentloaded");
  return p;
}

/** The visible text of elements that look like warnings or alerts in a wallet page. */
export async function warningTexts(p: Page): Promise<string[]> {
  const texts = await p
    .locator('[role="alert"], [role="status"], [class*="arn" i], [class*="rror" i], [class*="anger" i], [data-testid*="warn" i], [data-testid*="error" i]')
    .allInnerTexts()
    .catch(() => [] as string[]);
  const body = (await p.locator("body").innerText().catch(() => "")).split("\n");
  // Button labels ("Confirm (unsafe)") say the same as the warning above them.
  const buttons = new Set((await p.getByRole("button").allInnerTexts().catch(() => [] as string[])).map((t) => t.replace(/\s+/g, " ").trim()));
  const out = new Set<string>();
  for (const t of [...texts, ...body]) {
    const s = t.replace(/\s+/g, " ").trim();
    if (s && s.length < 400 && WARNING_WORDS.test(s) && !buttons.has(s)) out.add(s);
  }
  return [...out];
}
