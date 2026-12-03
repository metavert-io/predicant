/**
 * Set up an agent mandate on devnet without a browser: the same steps as the
 * Agents page, with a software P-256 key standing in for the owner's passkey.
 * For testing and demos only (a real owner uses a passkey on the Agents page).
 *
 *   npx tsx tools/agent/devnet-setup.ts --payer <keypair.json> --agent <agent public key> \
 *     --mint <collateral mint> --fund 20 --budget 5 --hours 24
 *
 * Prints the wallet's config address (pass it to `cli.ts trade --swig ...`).
 */
import { ComputeBudgetProgram, Connection, Keypair, PublicKey, Transaction, TransactionInstruction } from "@solana/web3.js";
import { readFileSync } from "node:fs";
import { p256 } from "@noble/curves/p256";
import { fetchSwig, getSigningFnForSecp256r1PrivateKey } from "@swig-wallet/classic";
import { addMandateIxs, approveAgentIxs, compressP256, createWalletIxs, newestRoleId, newSwigId, transferCheckedIx, OWNER_COMPUTE_UNITS } from "../../src/lib/mandate";
import { parseArgs } from "./lib";

const { flags } = parseArgs(process.argv.slice(2));
const need = (k: string) => {
  const v = flags[k];
  if (typeof v !== "string") throw new Error(`--${k} is required`);
  return v;
};
const rpc = (flags.rpc as string) ?? process.env.PREDICANT_RPC_URL ?? "https://api.devnet.solana.com";
const conn = new Connection(rpc, "confirmed");
const payer = Keypair.fromSecretKey(Uint8Array.from(JSON.parse(readFileSync(need("payer"), "utf8"))));
const agent = new PublicKey(need("agent"));
const mint = new PublicKey(need("mint"));
const USDC = 1_000_000n;
const fund = BigInt(Math.round(Number(flags.fund ?? "20") * 1e6));
const budget = BigInt(Math.round(Number(flags.budget ?? "5") * 1e6));
const hours = Number(flags.hours ?? "24");

async function send(ixs: TransactionInstruction[], label: string) {
  const tx = new Transaction().add(ComputeBudgetProgram.setComputeUnitLimit({ units: OWNER_COMPUTE_UNITS }), ...ixs);
  tx.feePayer = payer.publicKey;
  tx.recentBlockhash = (await conn.getLatestBlockhash("confirmed")).blockhash;
  tx.sign(payer);
  const t0 = Date.now();
  const sig = await conn.sendRawTransaction(tx.serialize(), { skipPreflight: false });
  await conn.confirmTransaction(sig, "confirmed");
  console.log(`${label}: ${sig} (${Date.now() - t0} ms)`);
}

const slot = async () => BigInt(await conn.getSlot("confirmed"));

(async () => {
  const ownerSecret = p256.utils.randomPrivateKey();
  const ownerPublicKey = compressP256(p256.getPublicKey(ownerSecret, false));
  const owner = async () => ({ payer: payer.publicKey, signingFn: getSigningFnForSecp256r1PrivateKey(ownerSecret), currentSlot: await slot() });

  const made = await createWalletIxs({ payer: payer.publicKey, id: newSwigId(), ownerPublicKey, mint });
  await send(made.ixs, "create wallet");
  await send([transferCheckedIx(payer.publicKey, made.walletAddress, mint, fund, 6)], `fund ${Number(fund) / 1e6} USDC`);
  const slotsPerHour = 9000n; // ~400 ms devnet slots
  const duration = BigInt(Math.ceil(hours)) * slotsPerHour;
  await send(await addMandateIxs(await fetchSwig(conn, made.configAddress), { ...(await owner()), ownerPublicKey, mint, budget, maxDurationSlots: duration * 2n }), `mandate ${Number(budget) / Number(USDC)} USDC`);
  const roleId = newestRoleId(await fetchSwig(conn, made.configAddress));
  await send(await approveAgentIxs(await fetchSwig(conn, made.configAddress), roleId, agent, duration, await owner()), `approve agent for ${hours} h`);
  console.log(`swig ${made.configAddress.toBase58()}`);
  console.log(`wallet ${made.walletAddress.toBase58()}`);
})().catch((e) => {
  console.error(e?.message ?? e);
  process.exit(1);
});
