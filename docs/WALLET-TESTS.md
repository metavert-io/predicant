# Wallet smoke tests (Tier 2)

`web/e2e-wallets` checks the live site (https://predicant.metavert.io, or `PREDICANT_E2E_SITE`)
with the real browser wallets people use: Phantom, Solflare and Backpack. Unit tests and the
demo-build end-to-end tests can't catch what a wallet does to a transaction: wallets add
instructions before they sign, simulate and warn, and drop connections. These tests do.

## What a run covers

For each wallet, in one headless Chromium profile:

1. **Setup.** A fresh devnet keypair, funded from the e2e treasury, is imported into the
   extension through its own import-private-key screen, with a random password, and the
   wallet is switched to devnet.
2. **connect**: Connect wallet, pick the wallet, approve in its window.
3. **donate**: reload the page (the wallet reconnects by itself and must still sign), send
   0.001 SOL with the footer's Donate button.
4. **order**: a 2 pUSDC buy in the busiest pUSDC price market that trades for at least
   another hour.
5. **badge**: once the gateway counts the order's fill (First Prediction), mint it on the
   Rewards page. Skipped with a note if nothing becomes mintable within 3 minutes.

A step fails when the app reports a failed simulation or send (its `POST /v1/telemetry/client`
browser error reports are intercepted and answered locally, so test runs don't reach the Health
page; `PREDICANT_WALLETS_FORWARD_TELEMETRY=1` forwards them), shows "That did not go through",
throws an uncaught error, or a transaction doesn't confirm on chain without an error.

`midflow.spec.ts` covers a first-time visitor whose Phantom is still on mainnet, where the devnet
guide interrupts the first order: closing the guide calls the order off; a request left unanswered
in Phantom's window (it opens on its own, often behind the browser) brings up "Waiting for
Phantom" with a Cancel button after a few seconds; and turning Testnet Mode on while the order
waits lets it land. It runs only with `PREDICANT_PHANTOM_MAINNET_MODE=1`
(`npm run e2e:wallets -- --project=phantom midflow.spec.ts`), which sets the wallet up without
Testnet Mode.

Recorded for every run (in `<wallet>-summary.json` and `summary.md`):

- **Wallet warnings** with a screenshot of the wallet's window (`wallet-warnings/`), and a
  screenshot of every approval (`approvals/`). They are recorded, not failed on, unless
  `PREDICANT_WALLETS_STRICT=1`.
- **What the wallet changed before signing.** An init script wraps each Wallet Standard
  wallet's `solana:signTransaction`, so the run has the bytes the app handed the wallet and the
  bytes it got back; `capture.ts` decodes both and lists added, removed and changed
  instructions (Compute Budget limits and prices with their values, Lighthouse and others).
- **Every send** (gateway `/v1/tx/send` or an RPC's `sendTransaction`, the wallet's own
  included) and its answer.
- The wallet back end's simulation calls, the Playwright trace and, on failure, a screenshot of
  every window.

## Running it

```sh
cd web
npm run e2e:wallets                         # all three, one after another
npm run e2e:wallets -- --project phantom    # or solflare, backpack
```

Output goes to `web/test-results/e2e-wallets` (or `PREDICANT_WALLETS_OUT`): `report.json`, an
HTML report in `html/`, `<wallet>-summary.json`, `<wallet>-trace.zip` and the screenshots.
`npx tsx e2e-wallets/summarize.ts <out>` writes `summary.md` from them.

It needs the e2e treasury key (`~/.config/predicant/devnet/e2e-treasury.json`, or
`PREDICANT_E2E_TREASURY`; devnet only) and network access. It isn't part of CI.

**Always headless.** Chromium's new headless mode (`channel: "chromium"`) runs extensions, so
no window ever appears and nothing waits for a person. The profile is a fresh temp folder,
deleted afterwards, with `--use-mock-keychain` and `--password-store=basic`, so nothing touches
the login Keychain or raises a macOS prompt. Two switches make the wallets behave as they do
for people:

- The user agent says "Chrome", not "HeadlessChrome". Phantom's simulation API answered
  `403` to the headless one (so every transaction showed "Failed to simulate the results of
  this request" and a "Confirm (unsafe)" screen), and Solflare's back end refused it too.
- A 2560×1600 virtual screen (`--screen-info`). Solflare places its window at the browser
  window's right edge; on headless Chromium's smaller default screen that position is refused
  ("Bounds must be at least 50% within visible screen space") and Solflare rejects the
  connection ("WalletConnectionError: Connection rejected") without showing anything.
  Backpack opened no approval window either until the screen was larger.

## Money

Each wallet gets 0.04 SOL and 5 pUSDC from the treasury and is swept back at the end: pUSDC
returns to the treasury's stock, other tokens (shares, the badge) are burned and their accounts
closed for the rent, then all SOL goes back. A run of all three costs about 0.008 SOL net: three
0.001 SOL donations, the badge mints' rent (the badge's mint account keeps its rent), the
wallets' priority fees and network fees. The treasury tops up its pUSDC from the live faucet only
when it holds less than a wallet needs (one claim of 100 pUSDC covers 20 wallets). Keep an eye
on the treasury's SOL: `solana balance -ud $(solana address -k ~/.config/predicant/devnet/e2e-treasury.json)`.

`fund.ts` here is a private stand-in with the same signature as `web/e2e-live/fund.ts`
(`newRunWallet({ sol, pusdc })`, `sweep(kp)`); it should be replaced by an import from there
once that is on main.

## Nightly

`web/e2e-wallets/nightly.sh` works in its own clone (`~/.cache/predicant-e2e-wallets/repo`,
reset to `origin/main` each run), installs dependencies when the lock file changed, runs all
three wallets and writes `~/Library/Logs/predicant-e2e-wallets/<UTC time>/` (`run.log`,
`summary.md`, reports, traces, screenshots; `latest` points at the newest; 30 runs are kept).
It exits non-zero when anything failed; it never blocks anything else.

To schedule it (a per-user launchd agent, no sudo), after this is merged:

```sh
zsh ~/install-predicant-e2e-wallets.sh     # a copy of web/e2e-wallets/install-nightly.sh
launchctl kickstart gui/$(id -u)/com.metavert.predicant-e2e-wallets   # run once now
```

It runs at 04:40 local time. The script's header says how to undo it.

## Versions

The extensions come from the Chrome Web Store, pinned by version and sha256 in
`web/e2e-wallets/extensions.json`, and are kept unpacked in `~/.cache/predicant-e2e-wallets/extensions`
(never in the repo). The store serves only its newest build, so a pinned build is re-downloaded
only while the store still serves it; each download goes into its own new folder and must match
both the store's and the pin's sha256. `npx tsx e2e-wallets/extensions.ts check` compares the
pins with the store (the nightly log shows it); `... pin <wallet>` moves a pin to the store's
current build, after which the selectors may need a look.

| Wallet | Version tested | Pinned |
| --- | --- | --- |
| Phantom | 26.44.0 | 2026-12-04 |
| Solflare | 2.44.2 | 2026-12-04 |
| Backpack | 0.10.222.1 | 2026-12-04 |

Synpress (4.1.2) was considered: its Phantom support (`@synthetixio/synpress-phantom` 0.0.14,
January 2026) pins Playwright 1.48 and an old Phantom build, is aimed at EVM, and it has no
Solflare or Backpack. The drivers here (`wallets/*.ts`) use the extensions' own pages with roles
and visible words.

## How each wallet is driven

- **Phantom**: onboarding.html → "I Already Have a Wallet" → "Import Private Key" → password.
  The "Choose a username" step is left alone (the wallet already works, and a username would
  register the test wallet with Phantom). Settings → Developer Settings → Testnet Mode (Solana
  Devnet). Approvals open `notification.html`; "Confirm (unsafe)" leads to an "Are you sure?"
  screen that needs its box ticked. `PREDICANT_PHANTOM_MAINNET_MODE=1` leaves Testnet Mode off,
  as for a visitor who skipped the devnet hint: Phantom then shows "Request blocked: This dApp
  could be malicious" on every transaction (its simulation runs on mainnet), and the driver
  takes "Proceed anyway (unsafe)" so the run can still record what Phantom signs.
- **Solflare**: onboarding takes only a recovery phrase, so the extension first makes a wallet of
  its own (never funded or used); the run's key comes in through Add wallet → Import existing
  wallets → Private key, and is selected. Settings → Network → Devnet. Approvals open
  `confirm_popup.html`; on this site it warns "Unknown site" and keeps Approve disabled until "I
  trust this site" is ticked, which the driver does every time.
- **Backpack**: onboarding.html (it doesn't open by itself) → "I already have a wallet" → Solana
  → Private key → password. It has no devnet switch: Settings → Solana → RPC Connection → Custom,
  with the devnet RPC. Approvals open `popout.html`.

## Known flakiness

- **Public devnet RPC limits.** Confirmation checks use `https://api.devnet.solana.com`
  (`PREDICANT_E2E_RPC` to change it), which answers 429 under load; checks wait and retry.
- **Badges arrive late.** The app refreshes badges every 60 s, so Rewards can show nothing to
  mint for a while after the gateway counted the fill. The test reloads after 15 s and notes it.
- **Wallet updates.** A new extension build can move or rename buttons. The nightly keeps using
  the pinned build until someone pins the new one; when a store build replaces a pin that isn't
  cached any more (a fresh machine), the run stops and says which `pin` command to run.
- **The faucet's limits.** Three claims per IP address an hour. Only a treasury short of pUSDC
  claims, but other test runs from the same address count against it.

## If a wallet can't be automated headless

All three work headless today. If a future build can only be approved by a person, or refuses to
run headless, the fallback is the metacomputer VM (an isolated virtual desktop, not anyone's
screen): run the same Playwright tests there with a headed browser inside the VM's own display,
which needs Chromium and Node in the VM image, the pinned extensions copied in, the treasury key
passed in for the run only (or a VM-side funding call), and the logs copied out afterwards.
