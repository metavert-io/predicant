# Live end-to-end tests

`web/e2e-live` drives the deployed web app in Chromium with a real (test) wallet
against devnet and the live gateway: real simulation, real transactions, real
confirmations, real keeper clearing and settlement. The demo-build tests in
`web/e2e` can't catch a transaction the chain refuses (a donation once failed with
"max loaded accounts data size cap") or a send whose error panel never finishes
(a badge mint once spun forever); these can.

```sh
cd web && npm run e2e:live                                    # https://predicant.metavert.io
PREDICANT_E2E_URL=https://staging.example npm run e2e:live    # another deployment
```

The suite refuses to run unless the gateway's `/v1/health` and the RPC's genesis
hash both say devnet. It runs serially in one worker, with no retries: it never
load-tests the live site, and a flaky send is a finding, not noise.

## What it covers

| Test | What it does |
|---|---|
| `01-connect` | The test wallet appears in the wallet picker and connects; the first-visit welcome shows |
| `02-faucet` | Claims pUSDC on the Faucet page (skipped, with the gateway's words, when the faucet's per-address hourly limit refuses it) |
| `03-create` | Creates a SOL price market tagged `e2e-test` (YES if SOL/USD is at least $1, closing ten minutes later, liquidity 5): `create_market`, the witnesses' volume check, a fresh Pyth opening price and `open_market`, then buys YES in it. As soon as the market exists it is marked as a test market on the gateway (`POST /v1/ops/test-markets` with `PREDICANT_OPS_TOKEN`), so the site's lists leave it out; afterwards any other market the run wallet created is marked too. Marking can't fail the run: a failure prints a warning (and `scripts/canary.sh` repeats it with the addresses) |
| `04-trade` | Buys YES in the open market closest to 50/50, waits for the batch to clear and deliver, checks the position on the market page and in the Portfolio, then sells it |
| `06-donate` | Sends 0.001 SOL from the footer's Donate window |
| `07-badge` | Mints a badge the run wallet has earned (First Prediction, after its first fill) and checks the mint finishes |
| `08-agents` | Gives an agent a budget with a passkey (Chromium's virtual authenticator), then stops it |
| `09-health` | The Health page and each of its tabs render with no page errors |
| `10-redeem` | Waits (one market-list read every 30 s, up to `PREDICANT_E2E_SETTLE_MIN`, default 20) for the run's market to settle, then redeems from the Portfolio; skipped with the reason if it hasn't settled |

Every test also fails on an uncaught page error, a browser error report (the app's
`POST /v1/telemetry/client` is intercepted and answered locally, so test failures
never reach the live Health page), a send the gateway refused, or an error toast
left on screen. Each test attaches `live-evidence.json`: the error reports, refused
sends, every toast that appeared and console errors.

Some tests recognise a known bug by its exact signature, record it as a `known-bug`
annotation (and a line in the output), and work around it so the rest of the flow still
runs; any other failure fails the test. Each file's header describes its own:
`03-create` (a tagged market refused by the app's own transaction check; price rules the
program refuses, so the market is created through the gateway's builder and opened from
the market page) and `08-agents` (Chrome's random extra `clientDataJSON` key, and
remove-authority never verifying through WebAuthn). When a bug is fixed its annotation
stops appearing. `03-create` also presses "Try again" (after 20 s, at most 8 times) when
devnet's Pyth account is too old for the opening price, as a person would.

## The test wallet

`web/e2e-live/wallet.ts` registers a Wallet Standard wallet ("Predicant E2E") in the
page with `addInitScript`, before the app loads. The app's wallet adapter finds it the
way it finds Phantom; no app code changes. It offers `standard:connect`, `standard:events`,
`solana:signTransaction`, `solana:signAndSendTransaction` and `solana:signMessage`. The
page holds only the public key: each signature is made in the test process through a
Playwright binding, so no secret key ever enters the browser, and the treasury key never
leaves Node.

## Funding, the treasury and cost

Each run gets a fresh wallet. `web/e2e-live/fund.ts` (also used by the real-extension
tests) exports:

- `newRunWallet({ sol, pusdc, lane })`: a run wallet with `sol` SOL from the treasury,
  and `pusdc` pUSDC from the treasury's pUSDC reserve, or one faucet claim
  (`POST /v1/faucet`, 100 pUSDC) when the reserve is short;
- `sweep(kp)`: the run wallet's pUSDC back to the treasury's reserve, other tokens
  burned, every token account closed and the remaining SOL returned to the treasury.
  Global teardown runs it after every run, passed or failed; `npm run e2e:live:sweep`
  finds and sweeps what's left in any run wallet: a killed run's, or the refunds and sale
  proceeds a keeper delivers after a run's sweep. The nightly workflow runs it after the tests.

The treasury is a devnet-only keypair: `PREDICANT_E2E_TREASURY` names its file
(default `~/.config/predicant/devnet/e2e-treasury.json`); in CI it is the repository
secret `PREDICANT_E2E_TREASURY`. Top it up with devnet SOL from
[faucet.solana.com](https://faucet.solana.com) or
`solana transfer --url devnet <treasury address> 1 --allow-unfunded-recipient` from
another devnet wallet; its address is the first key in `web/e2e-live/known-keys.txt`.

A run prints and saves (`web/test-results-live-state/cost.json`, and the CI job's
summary) what it cost: SOL by the treasury's own ledger (what it sent out less what came
back), the pUSDC reserve, the browser's gateway requests and RPC calls, and the
helpers' RPC calls. Measured on 2026-12-04, four full runs:

| | Per run |
|---|---|
| SOL | about 0.004 without a new market; about 0.021 with one (most of it the new market's rent, which stays with the market). The first run against a deployment also creates the e2e agent wallet: about 0.065 SOL once |
| pUSDC | about 10 spent (the market's deposit, orders, fees); the faucet test's 100 goes to the treasury's reserve in the sweep, so the reserve grows |
| Gateway requests (browser) | 470 to 550, about 220 of them on routes that call the gateway's RPC (market, positions, balances, PnL, feeds, transaction builds, relay sends and status): a few hundred credits |
| Public devnet RPC | 340 to 640 calls from the browser (the app's own reads and simulations) and about 30 from the helpers; neither is billed |
| Time | about 7 minutes, plus up to `PREDICANT_E2E_SETTLE_MIN` waiting for the run's market to settle (it took about 11 minutes) |

At about 0.02 SOL a run, 0.5 devnet SOL lasts some 25 runs: top the treasury up monthly
for a nightly schedule.

## Test wallets count as ours

`/v1/stats` splits activity into "ours" and "others" by the gateway's known keys. Run
wallets are not random: each is derived from the treasury key (HKDF-SHA256, label
`<lane>/<index>`, 1,024 per lane), and `web/e2e-live/known-keys.txt` lists every one of
them, with the treasury and the e2e agent wallet. The Docker image copies that file to
`/app/e2e-known-keys.txt` and `scripts/container-start.sh` adds it to
`PREDICANT_KNOWN_KEYS_FILE` (`PREDICANT_E2E_KNOWN_KEYS=0` leaves it out), so the tests'
markets and orders count as ours from the next deploy on, past runs included (the split
is computed from history). A run picks an index with no transaction history, so each run
still starts with a fresh wallet that can earn badges. The list holds public keys only;
regenerate it with `npm run e2e:live:keys` (it needs the treasury key) after raising
`POOL_SIZE` or changing the treasury. The gateway also gets the file as
`PREDICANT_TEST_KEYS_FILE`: the Health page shows the late deadlines of the markets these
wallets create (a short price market whose window devnet's Pyth feed skipped) as notes,
not warnings.

## The e2e agent wallet

The Agents test needs a passkey. `web/e2e-live/passkey.ts` derives a P-256 key, a
credential id and a Swig id from the treasury key and gives them to Chromium's virtual
authenticator over CDP (not to the page). The first run against a deployment creates
that Swig wallet through the app ("Finish with your passkey"; its 0.06 SOL deposit stays
in it); later runs give and stop budgets on it, and remove any budget left over from
Node with the raw key.

## Running it automatically

- Nightly and on demand: `.github/workflows/e2e-live.yml` (manual runs take a URL and the
  settle wait). Failures upload the Playwright report, traces and videos.
- After a deploy: `scripts/canary.sh` runs the suite after its read-only checks when the
  treasury key and `web/node_modules` are present and the deployment is on devnet
  (`CANARY_E2E=0` skips it; it doesn't wait for settlement unless `CANARY_E2E_SETTLE_MIN`
  is set). The local deploy script already runs the canary.
- The CI secret: `gh secret set PREDICANT_E2E_TREASURY < ~/.config/predicant/devnet/e2e-treasury.json`.
