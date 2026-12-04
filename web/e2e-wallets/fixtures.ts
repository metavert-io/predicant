/**
 * One run per wallet project: a fresh devnet keypair (funded from the e2e treasury), a fresh
 * Chromium profile in a temp folder with the pinned extension loaded, the key imported through
 * the extension's own onboarding and its network set to devnet. Everything is torn down after
 * the project's tests: the profile folder is deleted and the wallet is swept back to the treasury.
 *
 * Collected for the report (<output>/<wallet>-summary.json): every warning the wallet showed
 * and on which request, every browser error report the app tried to send
 * (POST /v1/telemetry/client, answered here and not forwarded unless
 * PREDICANT_WALLETS_FORWARD_TELEMETRY=1), page errors, and the wallet's own simulation calls.
 */
import { test as base, expect, chromium, type BrowserContext, type Page } from "@playwright/test";
import { getBase58Decoder } from "@solana/kit";
import { randomBytes } from "node:crypto";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import type { Keypair } from "@solana/web3.js";
import { decodeTx, diffTx, walletCaptureScript, type DecodedTx } from "./capture";
import { ensureExtension, type WalletName } from "./extensions";
import { newRunWallet, sweep, SITE_URL } from "./fund";
import { backpack } from "./wallets/backpack";
import { phantom } from "./wallets/phantom";
import { solflare } from "./wallets/solflare";
import { nextPopup, type WalletDriver, type WalletWarning } from "./wallets/types";

export const DRIVERS: Record<WalletName, WalletDriver> = { phantom, solflare, backpack };

export interface Run {
  wallet: WalletName;
  version: string;
  extId: string;
  driver: WalletDriver;
  ctx: BrowserContext;
  page: Page;
  kp: Keypair;
  address: string;
  outDir: string;
  warnings: WalletWarning[];
  telemetry: Array<{ at: string; step: string; body: unknown }>;
  pageErrors: Array<{ step: string; text: string }>;
  walletNetwork: Array<{ step: string; url: string; status: number | null; body?: string }>;
  /** Each signTransaction call: what the app handed the wallet, what came back, and the difference. */
  walletTx: Array<{ step: string; method: string; error?: string; before: DecodedTx[]; after: Array<DecodedTx | null>; diff: Array<ReturnType<typeof diffTx> | null> }>;
  /** Each send the page made (gateway /v1/tx/send or the RPC's sendTransaction) and its answer. */
  sends: Array<{ step: string; via: string; tx: DecodedTx | null; status: number | null; answer: string }>;
  steps: Array<{ step: string; result: "passed" | "failed" | "skipped"; note?: string; signature?: string }>;
  /** The step now running, so collected events can be put against it. */
  step: string;
  /** Approve the request `trigger` starts in the wallet's pop-up. */
  approve(request: string, trigger: () => Promise<void>): Promise<void>;
}

/** SOL each run wallet gets: fees, an open order's rent until its batch clears, a badge's rent, the donation. */
const RUN_SOL = Number(process.env.PREDICANT_WALLETS_SOL ?? 0.04);
/** pUSDC each run wallet gets: a 2 pUSDC order and its fees. */
export const RUN_PUSDC = Number(process.env.PREDICANT_WALLETS_PUSDC ?? 5);

/**
 * Headless Chromium says "HeadlessChrome" in its user agent, and wallet back ends may refuse it
 * (Phantom's simulation API answered 403 to it). The extensions' service workers only take the
 * browser-wide --user-agent switch, so pass the same string with "Chrome" instead.
 * PREDICANT_WALLETS_HEADLESS_UA=1 keeps the headless one.
 */
async function userAgentArg(): Promise<string[]> {
  if (process.env.PREDICANT_WALLETS_HEADLESS_UA) return [];
  const b = await chromium.launch({ channel: "chromium", headless: true, args: QUIET_ARGS });
  try {
    const ua = await (await b.newPage()).evaluate(() => navigator.userAgent);
    return [`--user-agent=${ua.replace("HeadlessChrome", "Chrome")}`];
  } finally {
    await b.close();
  }
}

/**
 * Always headless (Chromium's new headless mode, which runs extensions): no window ever appears,
 * takes focus or waits for a person. Nothing touches the login Keychain or asks macOS for
 * anything: a mock keychain, the basic password store and a fresh profile in a temp folder.
 */
const QUIET_ARGS = [
  "--use-mock-keychain",
  "--password-store=basic",
  "--no-first-run",
  "--no-default-browser-check",
  // Headless Chromium's virtual screen is smaller than the 1280 px window, so a wallet that places
  // its pop-up at the window's right edge (Solflare) is refused: "Bounds must be at least 50% within
  // visible screen space", and Solflare then rejects the request. A large virtual screen fixes it.
  "--screen-info={0,0 2560x1600}",
];

export const test = base.extend<{ stepName: string }, { run: Run }>({
  run: [
    async ({}, use, workerInfo) => {
      const wallet = workerInfo.project.name as WalletName;
      const driver = DRIVERS[wallet];
      if (!driver) throw new Error(`no driver for project ${wallet}`);
      const ext = await ensureExtension(wallet);
      const outDir = dirname(workerInfo.project.outputDir);
      mkdirSync(join(outDir, "wallet-warnings"), { recursive: true });

      const kp = await newRunWallet({ sol: RUN_SOL, pusdc: RUN_PUSDC });
      const profile = mkdtempSync(join(tmpdir(), `predicant-e2e-${wallet}-`));
      let ctx: BrowserContext | null = null;
      const run = {
        wallet,
        version: ext.version,
        extId: ext.id,
        driver,
        kp,
        address: kp.publicKey.toBase58(),
        outDir,
        warnings: [],
        telemetry: [],
        pageErrors: [],
        walletNetwork: [],
        walletTx: [],
        sends: [],
        steps: [],
        step: "setup",
      } as unknown as Run;
      try {
        ctx = await chromium.launchPersistentContext(profile, {
          // Chromium's new headless mode (channel "chromium") runs extensions. Never headed.
          channel: "chromium",
          headless: true,
          viewport: { width: 1280, height: 900 },
          locale: "en-US",
          args: [...QUIET_ARGS, `--disable-extensions-except=${ext.dir}`, `--load-extension=${ext.dir}`, ...(await userAgentArg())],
        });
        run.ctx = ctx;
        await ctx.addInitScript(walletCaptureScript);
        // Every signed transaction the page sends, and what the gateway or RPC answered.
        ctx.on("requestfinished", async (req) => {
          if (req.method() !== "POST" || !req.url().startsWith("http")) return;
          const body = req.postData() ?? "";
          let txB64: string | null = null;
          let via = "";
          try {
            if (/\/v1\/tx\/send$/.test(req.url())) {
              txB64 = JSON.parse(body).transaction;
              via = "gateway /v1/tx/send";
            } else if (body.includes('"sendTransaction"')) {
              const j = JSON.parse(body);
              const call = Array.isArray(j) ? j.find((c: { method?: string }) => c.method === "sendTransaction") : j;
              txB64 = call?.params?.[0] ?? null;
              via = `RPC sendTransaction (${new URL(req.url()).host})`;
            }
          } catch {
            /* not ours */
          }
          if (!txB64) return;
          const res = await req.response().catch(() => null);
          let tx: DecodedTx | null = null;
          try {
            tx = decodeTx(txB64);
          } catch {
            /* another encoding: keep the answer */
          }
          run.sends.push({ step: run.step, via, tx, status: res?.status() ?? null, answer: res ? (await res.text().catch(() => "")).slice(0, 2000) : "no answer" });
        });
        await ctx.tracing.start({ screenshots: true, snapshots: true, title: `${wallet} ${ext.version}` });
        // The wallet's own simulation and scanning calls (service-worker requests included, see the config).
        ctx.on("requestfinished", async (req) => {
          const url = req.url();
          if (!url.startsWith("http") || !/simulat|scan|preview|blowfish|blockaid|security/i.test(url)) return;
          const res = await req.response().catch(() => null);
          // Blocklist downloads are routine; keep failures and anything about simulating.
          if (res && res.status() < 400 && !/simulat/i.test(url)) return;
          const body = res ? (await res.text().catch(() => "")).slice(0, 600) : undefined;
          run.walletNetwork.push({ step: run.step, url: url.split("?")[0], status: res?.status() ?? null, body });
        });
        await ctx.route(/\/v1\/telemetry\/client$/, async (route) => {
          const req = route.request();
          let body: unknown = req.postData();
          try {
            body = JSON.parse(String(body));
          } catch {
            /* keep the text */
          }
          run.telemetry.push({ at: new Date().toISOString(), step: run.step, body });
          if (process.env.PREDICANT_WALLETS_FORWARD_TELEMETRY) await route.continue();
          else await route.fulfill({ status: 204, body: "" });
        });

        // A fresh password per run, never shown; the profile is deleted afterwards.
        // Wallets want upper and lower case, a digit and a special character.
        const password = `${randomBytes(18).toString("base64url")}!Aa7`;
        try {
          await driver.setup(ctx, ext.id, getBase58Decoder().decode(kp.secretKey), password);
        } catch (e) {
          // Where the wallet's onboarding stopped: every window, for the report.
          for (const [i, p] of ctx.pages().entries()) await p.screenshot({ path: join(outDir, "failures", `${wallet}-setup-${i}.png`) }).catch(() => undefined);
          throw new Error(`${wallet} ${ext.version} setup failed (screenshots in failures/): ${e instanceof Error ? e.message : e}`);
        }

        const page = await ctx.newPage();
        page.on("pageerror", (e) => run.pageErrors.push({ step: run.step, text: e.message.slice(0, 300) }));
        run.page = page;
        let n = 0;
        run.approve = async (request, trigger) => {
          const popup = await nextPopup(ctx!, ext.id, driver, trigger);
          await driver.approve(popup, {
            request,
            warn: async (p, text) => {
              if (run.warnings.some((w) => w.request === request && w.text === text)) return;
              const shot = join(outDir, "wallet-warnings", `${wallet}-${request}-${++n}.png`);
              await p.screenshot({ path: shot }).catch(() => undefined);
              run.warnings.push({ request, text, screenshot: shot });
              await test.info().attach(`${wallet} warning on ${request}`, { path: shot, contentType: "image/png" }).catch(() => undefined);
              test.info().annotations.push({ type: "wallet warning", description: `${request}: ${text}` });
            },
            shot: async (p, label) => {
              mkdirSync(join(outDir, "approvals"), { recursive: true });
              await p.screenshot({ path: join(outDir, "approvals", `${wallet}-${request}-${label}.png`) }).catch(() => undefined);
            },
            note: (text) => test.info().annotations.push({ type: "note", description: text }),
          });
        };
        await use(run);
      } finally {
        if (ctx) {
          await ctx.tracing.stop({ path: join(outDir, `${wallet}-trace.zip`) }).catch(() => undefined);
          await ctx.close().catch(() => undefined);
        }
        rmSync(profile, { recursive: true, force: true });
        let swept: number | string = 0;
        try {
          swept = await sweep(kp);
        } catch (e) {
          swept = `sweep failed: ${String(e).split("\n")[0]}`;
        }
        writeFileSync(
          join(outDir, `${wallet}-summary.json`),
          JSON.stringify(
            {
              wallet,
              extension: { id: ext.id, version: ext.version },
              site: SITE_URL,
              address: run.address,
              steps: run.steps,
              warnings: run.warnings,
              telemetry: run.telemetry,
              pageErrors: run.pageErrors,
              walletNetwork: run.walletNetwork,
              walletTx: run.walletTx,
              sends: run.sends,
              sweptLamports: swept,
            },
            null,
            2,
          ),
        );
      }
    },
    { scope: "worker", timeout: 240_000 },
  ],
  // Names the step for the collected events and records how it ended.
  stepName: [
    async ({ run }, use, testInfo) => {
      run.step = testInfo.title;
      await use(testInfo.title);
      // What the wallet did to each transaction it signed in this step.
      const calls = (await run.page
        ?.evaluate(() => (window as unknown as { __predicantWalletTx?: unknown[] }).__predicantWalletTx?.splice(0) ?? [])
        .catch(() => [])) as Array<{ method: string; before: string[]; after?: Array<string | null>; error?: string }> | undefined;
      for (const c of calls ?? []) {
        const before = c.before.map(decodeTx);
        const after = (c.after ?? []).map((a) => (a ? decodeTx(a) : null));
        run.walletTx.push({ step: run.step, method: c.method, error: c.error, before, after, diff: after.map((a, i) => (a && before[i] ? diffTx(before[i], a) : null)) });
      }
      if (testInfo.status !== testInfo.expectedStatus && testInfo.status !== "skipped") {
        // What every window showed when it failed: the site and any wallet window still open.
        for (const [i, p] of run.ctx.pages().entries()) {
          const shot = join(run.outDir, "failures", `${run.wallet}-${testInfo.title}-${i}.png`);
          if (await p.screenshot({ path: shot }).then(() => true, () => false)) await testInfo.attach(`window ${i}: ${p.url().split("?")[0]}`, { path: shot, contentType: "image/png" });
        }
      }
      const result = testInfo.status === "skipped" ? "skipped" : testInfo.status === testInfo.expectedStatus ? "passed" : "failed";
      const note = testInfo.annotations.filter((a) => a.type === "note" || a.type === "skip").map((a) => a.description).join("; ");
      const signature = testInfo.annotations.find((a) => a.type === "signature")?.description;
      run.steps.push({ step: testInfo.title, result, ...(note ? { note } : {}), ...(signature ? { signature } : {}) });
    },
    { auto: true },
  ],
});

export { expect };
