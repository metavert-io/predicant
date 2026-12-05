/**
 * Always runs after the tests, passed or failed: sweep the run wallet back to
 * the treasury and print what the run cost: SOL and pUSDC, the gateway requests
 * the browser made, and the RPC calls (the browser's straight to Solana, and the
 * helpers'). Also written to test-results-live-state/cost.json.
 */
import { existsSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { connection, ledger, loadTreasury, retry, rpcCalls, rpcUrl, runWalletAt, sweep, treasuryCash } from "./fund";
import { loadState, STATE_FILE } from "./run-state";

type Counts = Record<string, number>;
const add = (into: Counts, from: Counts | undefined) => {
  for (const [k, v] of Object.entries(from ?? {})) into[k] = (into[k] ?? 0) + v;
};
const list = (c: Counts) =>
  Object.entries(c)
    .sort((a, b) => b[1] - a[1])
    .map(([k, n]) => `${k} ${n}`)
    .join(", ");

export default async function globalTeardown(): Promise<void> {
  if (!existsSync(STATE_FILE)) return;
  const s = loadState();
  const treasury = loadTreasury();
  const kp = runWalletAt(treasury, s.lane, s.index);
  let swept;
  try {
    swept = await sweep(kp);
  } catch (e) {
    console.error(`e2e-live: the sweep of ${s.lane}/${s.index} ${s.address} failed (${e}); run npm run e2e:live:sweep later.`);
    return;
  }
  const after = await retry(() => connection().getBalance(treasury.publicKey));
  const reserve = await treasuryCash();

  // The tests' own tallies (fixtures.ts), one line per test.
  const gateway: Counts = {};
  const browserRpc: Counts = {};
  const helperRpc: Counts = { ...rpcCalls };
  add(helperRpc, s.setupRpc);
  // Setup and this teardown run in this process: their ledger is here; the workers' come from the tallies.
  const own = { out: ledger.out + s.setupLedger.out, in: ledger.in + s.setupLedger.in };
  const tallyFile = join(dirname(STATE_FILE), "tally.jsonl");
  if (existsSync(tallyFile)) {
    const lastByWorker = new Map<number, Counts>();
    const ledgerByWorker = new Map<number, { out: number; in: number }>();
    for (const line of readFileSync(tallyFile, "utf8").split("\n").filter(Boolean)) {
      const t = JSON.parse(line);
      add(gateway, t.gatewayByPath);
      add(browserRpc, t.browserRpcByMethod);
      lastByWorker.set(t.worker, t.helperRpc);
      if (t.ledger) ledgerByWorker.set(t.worker, t.ledger);
    }
    for (const c of lastByWorker.values()) add(helperRpc, c);
    for (const l of ledgerByWorker.values()) {
      own.out += l.out;
      own.in += l.in;
    }
  }
  const sum = (c: Counts) => Object.values(c).reduce((a, b) => a + b, 0);
  const cost = {
    wallet: `${s.lane}/${s.index} ${s.address}`,
    minutes: Math.round((Date.now() - s.startedAt) / 6_000) / 10,
    sol_cost: (own.out - own.in) / 1e9,
    treasury_balance_change: (after - s.treasuryBefore) / 1e9,
    treasury_sol_now: after / 1e9,
    pusdc_reserve_change: Number(reserve - BigInt(s.reserveBefore)) / 1e6,
    pusdc_reserve_now: Number(reserve) / 1e6,
    swept: { sol: swept.returned / 1e9, token_account_rent: swept.rentReturned / 1e9, pusdc: Number(swept.cash) / 1e6, token_accounts_closed: swept.closedAccounts, left: swept.left },
    gateway_requests: sum(gateway),
    gateway_by_route: gateway,
    browser_rpc_calls: sum(browserRpc),
    browser_rpc_by_method: browserRpc,
    helper_rpc_calls: sum(helperRpc),
    helper_rpc_by_method: helperRpc,
    helper_rpc: process.env.PREDICANT_E2E_RPC ? "PREDICANT_E2E_RPC" : rpcUrl(),
  };
  writeFileSync(join(dirname(STATE_FILE), "cost.json"), JSON.stringify(cost, null, 2));
  const lines = [
    `e2e-live: swept ${cost.swept.sol} SOL, ${cost.swept.pusdc} pUSDC and ${swept.closedAccounts} token accounts back from ${s.address}` +
      (swept.left.length ? ` (left: ${swept.left.join("; ")})` : ""),
    `e2e-live: cost ${cost.sol_cost.toFixed(6)} SOL (treasury now ${cost.treasury_sol_now} SOL; ${cost.treasury_balance_change.toFixed(6)} since the start, other users included), ` +
      `pUSDC reserve ${cost.pusdc_reserve_change >= 0 ? "+" : ""}${cost.pusdc_reserve_change} (now ${cost.pusdc_reserve_now}), ${cost.minutes} min`,
    `e2e-live: ${cost.gateway_requests} gateway requests from the browser: ${list(gateway)}`,
    `e2e-live: ${cost.browser_rpc_calls} browser RPC calls (the app's own RPC): ${list(browserRpc)}`,
    `e2e-live: ${cost.helper_rpc_calls} helper RPC calls (${cost.helper_rpc}): ${list(helperRpc)}`,
  ];
  writeFileSync(join(dirname(STATE_FILE), "cost.txt"), lines.join("\n") + "\n");
  process.stdout.write(lines.join("\n") + "\n");
  rmSync(STATE_FILE);
}
