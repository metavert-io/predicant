/**
 * npm run e2e:live:keys  writes web/e2e-live/known-keys.txt: the e2e treasury and
 * every run wallet it can derive (each lane, indexes 0..POOL_SIZE-1), plus the
 * e2e agent wallet, one public key per line with a comment, in the format the
 * gateway's PREDICANT_KNOWN_KEYS_FILE reads. The deployment adds this file to
 * its known keys (scripts/container-start.sh), so /v1/stats counts the tests'
 * markets and orders as "ours". Public keys only; it needs the treasury key to
 * derive them. Run it again after changing POOL_SIZE or the treasury.
 */
import { writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { configAddressFor, predictedWalletAddress } from "../src/lib/mandate";
import { LANES, loadTreasury, POOL_SIZE, runWalletAt } from "./fund";
import { agentOwner } from "./passkey";

const out = join(dirname(fileURLToPath(import.meta.url)), "known-keys.txt");
const treasury = loadTreasury();
const owner = agentOwner(treasury);
const config = configAddressFor(Uint8Array.from(Buffer.from(owner.stored.swigId, "hex")));
const wallet = await predictedWalletAddress(config);
const lines = [
  "# Predicant live end-to-end tests: public keys only (npm run e2e:live:keys writes this file).",
  "# The deployment adds them to the gateway's known keys, so /v1/stats counts test activity as \"ours\".",
  `${treasury.publicKey.toBase58()}  # e2e treasury`,
  `${config.toBase58()}  # e2e agent wallet config`,
  `${wallet.toBase58()}  # e2e agent wallet`,
];
for (const lane of LANES) {
  for (let i = 0; i < POOL_SIZE; i++) lines.push(`${runWalletAt(treasury, lane, i).publicKey.toBase58()}  # e2e ${lane}/${i}`);
}
writeFileSync(out, lines.join("\n") + "\n");
console.log(`wrote ${lines.length - 2} keys to ${out}`);
