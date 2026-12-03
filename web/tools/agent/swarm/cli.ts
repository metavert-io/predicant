/**
 * swarm: thirty-four procedural test agents for Predicant on devnet.
 *
 *   swarm addresses            every swarm public key and wallet, one per line (for PREDICANT_KNOWN_KEYS_FILE)
 *   swarm setup [--dry-run]    create wallets and mandates, fund them (idempotent)
 *   swarm run [--dry-run]      the trading loop
 *   swarm status [--json]      balances, mandates and last trades
 *
 * Environment:
 *   SWARM_SEED          the secret every key is derived from (required)
 *   SWARM_ENABLE=0      turns the swarm off (exits at once)
 *   SWARM_GATEWAY_URL   the gateway (default http://127.0.0.1:4881); orders are built with its MCP tools
 *   SWARM_RPC_URL       Solana RPC (default $PREDICANT_RPC, then https://api.devnet.solana.com)
 *   SWARM_STATE_FILE    where `run` keeps recent trades between restarts (default ~/.local/state/predicant-swarm/state.json)
 *
 * It refuses to run unless the RPC's genesis hash is devnet's and the gateway reports cluster "devnet".
 */
import { PublicKey } from "@solana/web3.js";
import { readFileSync } from "node:fs";
import { homedir } from "node:os";
import { parseArgs } from "../lib";
import { USER_AGENT } from "./fairvalue";
import { devnetRefusal, RpcIO, swarmDisabled } from "./io";
import { addressLines, checkSeed } from "./keys";
import { HttpMcp } from "./mcp";
import { checkPersonas, PERSONAS } from "./personas";
import { isLocalUrl, startWriter, wsUrlOf } from "./health";
import { Swarm } from "./swarm";

const HELP = `swarm — Predicant devnet test agents (never production)

  addresses              print every swarm key and wallet address, one per line
  setup   [--dry-run]    create wallets and mandates, fund them (safe to repeat)
  run     [--dry-run]    trade: one global clock, a tick every 15-30 s
  status  [--json]       balances, mandates and last trades

Environment: SWARM_SEED (required), SWARM_ENABLE=0 to turn off, SWARM_GATEWAY_URL,
SWARM_RPC_URL, SWARM_STATE_FILE.`;

const { _: [cmd], flags } = parseArgs(process.argv.slice(2));
const env = process.env;

async function main() {
  if (!cmd || flags.help) {
    console.log(HELP);
    return;
  }
  if (swarmDisabled(env)) {
    console.error("SWARM_ENABLE=0: the swarm is turned off.");
    return;
  }
  checkPersonas();
  const seed = checkSeed(env.SWARM_SEED);
  const names = PERSONAS.map((p) => p.name);

  if (cmd === "addresses") {
    console.log(`# Predicant devnet agent swarm: ${names.length} agents (agent key, wallet, wallet config) and the treasury`);
    for (const l of await addressLines(seed, names)) console.log(l);
    return;
  }

  const gatewayUrl = (typeof flags.gateway === "string" ? flags.gateway : (env.SWARM_GATEWAY_URL ?? "http://127.0.0.1:4881")).replace(/\/+$/, "");
  const rpcUrl = typeof flags.rpc === "string" ? flags.rpc : (env.SWARM_RPC_URL ?? env.PREDICANT_RPC ?? "https://api.devnet.solana.com");
  // Through the gateway's localhost endpoint, confirmations still subscribe at the provider.
  const wsUrl = env.SWARM_WS_URL ?? (isLocalUrl(rpcUrl) && env.PREDICANT_RPC ? wsUrlOf(env.PREDICANT_RPC) : undefined);
  const io = new RpcIO(rpcUrl, wsUrl);
  if (cmd === "run") startWriter("swarm");

  // The gateway may still be starting (the container starts it after the swarm): wait for it.
  type Health = { cluster?: string; collateral_mint?: string | null };
  let health: Health | null = null as Health | null;
  for (let i = 0; ; i++) {
    try {
      const r = await fetch(`${gatewayUrl}/v1/health`, { headers: { "user-agent": USER_AGENT }, signal: AbortSignal.timeout(10_000) });
      if (r.ok) {
        health = (await r.json()) as Health;
        break;
      }
    } catch {
      // not up yet
    }
    if (i >= 60 || cmd !== "run") throw new Error(`The gateway at ${gatewayUrl} is not answering /v1/health.`);
    await new Promise((r) => setTimeout(r, 5_000));
  }
  const refusal = devnetRefusal(await io.genesisHash().catch(() => null), health?.cluster ?? null);
  if (refusal) {
    // Under the container's restart loop, don't spin: wait half an hour before exiting.
    if (cmd === "run") {
      console.error(`${refusal} Checking again in 30 minutes.`);
      await new Promise((r) => setTimeout(r, 30 * 60_000));
      process.exit(1);
    }
    throw new Error(refusal);
  }
  if (!health?.collateral_mint) throw new Error("The gateway has no collateral mint (PREDICANT_COLLATERAL); the swarm trades pUSDC markets only.");

  const stateFile = env.SWARM_STATE_FILE ?? `${homedir()}/.local/state/predicant-swarm/state.json`;
  const swarm = await Swarm.create({
    seed,
    personas: PERSONAS,
    io,
    mcp: new HttpMcp(`${gatewayUrl}/mcp`, USER_AGENT),
    gatewayUrl,
    mint: new PublicKey(health.collateral_mint!),
    dryRun: flags["dry-run"] === true,
    stateFile,
  });

  if (cmd === "setup") {
    await swarm.setup();
    return;
  }
  if (cmd === "status") {
    const s = await swarm.status();
    let saved: { updated?: string; agents?: { name: string; trades?: unknown[] }[] } = {};
    try {
      saved = JSON.parse(readFileSync(stateFile, "utf8"));
    } catch {
      // the loop hasn't saved anything here
    }
    for (const a of s.agents as { name: string; lastTrades: unknown[] }[]) {
      const t = saved.agents?.find((x) => x.name === a.name)?.trades;
      if (t?.length) a.lastTrades = t.slice(0, 5);
    }
    if (flags.json) {
      console.log(JSON.stringify({ ...s, stateUpdated: saved.updated ?? null }, null, 2));
      return;
    }
    const tr = s.treasury as { address: string; sol: number };
    console.log(`treasury ${tr.address}  ${tr.sol.toFixed(3)} SOL`);
    for (const a of s.agents as { name: string; agentSol: number; walletSol: number; pusdc: number; walletExists: boolean; mandate: { budgetLeft: number; hoursLeft: number; solAllowanceLeft: number; approved: boolean } | null; lastTrades: { at: string; side: string; spend: number; title: string }[] }[]) {
      const m = a.mandate ? `budget ${a.mandate.budgetLeft.toFixed(2)}, ${a.mandate.hoursLeft} h, SOL allowance ${a.mandate.solAllowanceLeft.toFixed(3)}${a.mandate.approved ? "" : " (not approved)"}` : "no mandate";
      const last = a.lastTrades[0] ? `last ${a.lastTrades[0].at.slice(5, 16)} ${a.lastTrades[0].side} ${a.lastTrades[0].spend.toFixed(2)}` : "no trades";
      console.log(`${a.name.padEnd(16)} ${a.walletExists ? "" : "(no wallet) "}key ${a.agentSol.toFixed(3)} SOL  wallet ${a.walletSol.toFixed(3)} SOL ${a.pusdc.toFixed(2)} pUSDC  ${m}  ${last}`);
    }
    return;
  }
  if (cmd === "run") {
    const ac = new AbortController();
    for (const sig of ["SIGINT", "SIGTERM"] as const) process.on(sig, () => ac.abort());
    await swarm.run(ac.signal);
    return;
  }
  throw new Error(`Unknown command "${cmd}".\n\n${HELP}`);
}

main().catch((e) => {
  console.error(e instanceof Error ? e.message : String(e));
  process.exit(1);
});
