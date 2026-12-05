/**
 * npm run e2e:live:sweep [lane/index ...]  sweeps run wallets back to the treasury.
 *
 * With no arguments it checks every run wallet of every lane for SOL left behind
 * (a run killed before its teardown), in batches of 100 accounts per RPC call
 * (about 21 calls), and sweeps those that hold any. Prints addresses only.
 */
import { LANES, connection, loadTreasury, POOL_SIZE, retry, runWalletAt, sweep, type Lane } from "./fund";

const treasury = loadTreasury();
const targets: Array<{ lane: Lane; index: number }> = [];
for (const a of process.argv.slice(2)) {
  const [lane, index] = a.split("/");
  if (!LANES.includes(lane as Lane) || !/^\d+$/.test(index ?? "")) throw new Error(`expected lane/index, like live/12: ${a}`);
  targets.push({ lane: lane as Lane, index: Number(index) });
}
if (!targets.length) {
  for (const lane of LANES) {
    const all = Array.from({ length: POOL_SIZE }, (_, i) => ({ lane, index: i, key: runWalletAt(treasury, lane, i).publicKey }));
    for (let i = 0; i < all.length; i += 100) {
      const chunk = all.slice(i, i + 100);
      const infos = await retry(() => connection().getMultipleAccountsInfo(chunk.map((c) => c.key)));
      infos.forEach((info, j) => {
        if (info && info.lamports > 0) targets.push({ lane, index: chunk[j].index });
      });
    }
  }
}
if (!targets.length) console.log("No run wallet holds anything.");
for (const t of targets) {
  const kp = runWalletAt(treasury, t.lane, t.index);
  const r = await sweep(kp);
  console.log(`${t.lane}/${t.index} ${kp.publicKey.toBase58()}: ${r.returned / 1e9} SOL, ${Number(r.cash) / 1e6} pUSDC, ${r.closedAccounts} token accounts${r.left.length ? `; left: ${r.left.join("; ")}` : ""}`);
}
