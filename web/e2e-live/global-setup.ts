/**
 * Once per run: refuse anything but devnet, then fund a fresh run wallet: SOL
 * from the treasury and a little pUSDC from the treasury's reserve (or the
 * faucet, when the reserve is short). The faucet test claims more through the app.
 */
import { rmSync } from "node:fs";
import { dirname, join } from "node:path";
import { assertDevnet, connection, fundCash, ledger, loadTreasury, rpcCalls, newRunWallet, retry, treasuryCash } from "./fund";
import { saveState, STATE_FILE } from "./run-state";

/** SOL per run: fees, order and position rent, a market's rent, a badge, a donation. Most comes back in the sweep. */
export const RUN_SOL = Number(process.env.PREDICANT_E2E_RUN_SOL ?? 0.15);
/** pUSDC to start with: a market's deposit and a few small orders. */
export const RUN_PUSDC = 25;

export default async function globalSetup(): Promise<void> {
  // Notes and tallies from an earlier run don't carry over.
  for (const f of ["notes.json", "tally.jsonl"]) rmSync(join(dirname(STATE_FILE), f), { force: true });
  const health = await assertDevnet();
  const treasury = loadTreasury();
  const treasuryBefore = await retry(() => connection().getBalance(treasury.publicKey));
  const reserveBefore = await treasuryCash();
  const w = await newRunWallet({ sol: RUN_SOL, lane: "live" });
  const state = { lane: w.lane, index: w.index, address: w.address, startedAt: Date.now(), treasuryBefore, reserveBefore: reserveBefore.toString(), funded: w.funded, commit: health.commit, setupLedger: { ...ledger } };
  saveState(state);
  console.log(`e2e-live: ${process.env.PREDICANT_E2E_URL ?? "https://predicant.metavert.io"} (commit ${health.commit?.slice(0, 12) ?? "?"})`);
  console.log(`e2e-live: run wallet ${w.lane}/${w.index} ${w.address}, ${RUN_SOL} SOL from the treasury`);
  try {
    const from = await fundCash(w.keypair.publicKey, RUN_PUSDC);
    console.log(`e2e-live: ${from === "treasury" ? `${RUN_PUSDC} pUSDC from the treasury's reserve` : "100 pUSDC from the faucet (the reserve was short)"}`);
  } catch (e) {
    // Tests that need pUSDC try again (fixtures.ts ensureCash); the faucet test claims its own.
    console.warn(`e2e-live: no pUSDC for the run wallet yet: ${String(e).slice(0, 200)}`);
  }
  // Teardown adds this to its own ledger (it may run in this same process: start it from zero).
  saveState({ ...state, setupLedger: { ...ledger }, setupRpc: { ...rpcCalls } });
  ledger.out = 0;
  ledger.in = 0;
  for (const k of Object.keys(rpcCalls)) delete rpcCalls[k];
}
