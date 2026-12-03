/**
 * predicant agent: trade Predicant markets for a person, within the mandate
 * they gave this agent's key on the web app's Agents page.
 *
 *   npx tsx tools/agent/cli.ts key                          make the agent's key (prints its public key)
 *   npx tsx tools/agent/cli.ts status --swig <address>      what the mandate allows now
 *   npx tsx tools/agent/cli.ts trade  --swig <address> --market <address> --side yes --budget 5
 *   npx tsx tools/agent/cli.ts wrap   --swig <address> --tx <base64 | ->   send an order from MCP build_order
 *
 * Options: --keypair <file> (default ~/.config/predicant/agent.json or $PREDICANT_AGENT_KEYPAIR),
 * --rpc <url> (default $PREDICANT_RPC_URL or devnet), --gateway <url> (optional, $PREDICANT_GATEWAY_URL),
 * --slippage-bps <n> (default 100), --dry-run (build and simulate, send nothing), --json.
 */
import { Connection, Keypair, PublicKey } from "@solana/web3.js";
import { existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { homedir } from "node:os";
import { dirname, resolve } from "node:path";
import { ChainSource } from "../../src/lib/chain";
import { parseAmount } from "../../src/lib/format";
import { fetchSwig } from "@swig-wallet/classic";
import { measureSlotSeconds, swigRefusal, walletAddressOf } from "../../src/lib/mandate";
import { friendlyError } from "../../src/lib/send";
import { agentTransaction, buildOrderLocally, checkMandate, fmt, keypairFromJson, keypairToJson, loadMandate, ordersFromUnsigned, orderLimit, parseArgs } from "./lib";

const HELP = `predicant agent — trade within the budget a person gave this agent

  key     [--out <file>]                                        make the agent's key
  status  --swig <address>                                      what the mandate allows now
  trade   --swig <address> --market <address> --side yes|no --budget <USDC>
  wrap    --swig <address> --tx <base64 | ->                    send an order built by MCP build_order

Options: --keypair <file>  --rpc <url>  --gateway <url>  --slippage-bps <n>  --dry-run  --json`;

const { _: [cmd], flags } = parseArgs(process.argv.slice(2));
const json = flags.json === true;
const str = (k: string): string | undefined => (typeof flags[k] === "string" ? (flags[k] as string) : undefined);
const need = (k: string): string => {
  const v = str(k);
  if (!v) throw new Error(`--${k} is required. Run with --help for usage.`);
  return v;
};
const keypairPath = resolve(str("keypair") ?? process.env.PREDICANT_AGENT_KEYPAIR ?? `${homedir()}/.config/predicant/agent.json`);
const rpc = str("rpc") ?? process.env.PREDICANT_RPC_URL ?? "https://api.devnet.solana.com";
const gateway = (str("gateway") ?? process.env.PREDICANT_GATEWAY_URL)?.replace(/\/+$/, "");

function print(human: string, data: Record<string, unknown>) {
  if (json) console.log(JSON.stringify(data, (_, v) => (typeof v === "bigint" ? v.toString() : v), 2));
  else console.log(human);
}

function loadKey(): Keypair {
  if (!existsSync(keypairPath)) throw new Error(`No agent key at ${keypairPath}. Make one with: npx tsx tools/agent/cli.ts key`);
  return keypairFromJson(readFileSync(keypairPath, "utf8"));
}

/** The collateral mint the mandate's budget is in: the market's, or the first market's when none is named. */
async function collateralOf(chain: ChainSource, market?: string): Promise<{ mint: PublicKey; decimals: number }> {
  if (market) {
    const d = await chain.getMarket(market);
    return { mint: new PublicKey(d.market.collateral_mint), decimals: d.market.collateral_decimals };
  }
  const mint = str("mint") ?? process.env.PREDICANT_COLLATERAL_MINT;
  if (!mint) throw new Error("Pass --market or --mint (the test USDC mint) so the budget can be read.");
  return { mint: new PublicKey(mint), decimals: 6 };
}

async function send(connection: Connection, agent: Keypair, tx: Awaited<ReturnType<typeof agentTransaction>>) {
  const { blockhash, lastValidBlockHeight } = await connection.getLatestBlockhash("confirmed");
  tx.recentBlockhash = blockhash;
  tx.lastValidBlockHeight = lastValidBlockHeight;
  tx.sign(agent);
  if (flags["dry-run"]) {
    const sim = await connection.simulateTransaction(tx);
    const logs = sim.value.logs ?? [];
    if (sim.value.err) throw new Error(swigRefusal(logs.join("\n")) ?? `Simulation failed: ${JSON.stringify(sim.value.err)}\n${logs.slice(-6).join("\n")}`);
    return { signature: null, simulated: true, units: sim.value.unitsConsumed };
  }
  try {
    const signature = await connection.sendRawTransaction(tx.serialize(), { preflightCommitment: "confirmed", maxRetries: 5 });
    const res = await connection.confirmTransaction({ signature, blockhash, lastValidBlockHeight }, "confirmed");
    if (res.value.err) throw new Error(JSON.stringify(res.value.err));
    return { signature, simulated: false };
  } catch (e) {
    const logs = (e as { logs?: string[] }).logs?.join("\n") ?? "";
    throw new Error(swigRefusal(`${String(e)}\n${logs}`) ?? (await friendlyError(e, connection)));
  }
}

async function main() {
  if (!cmd || flags.help) {
    console.log(HELP);
    return;
  }
  if (cmd === "key") {
    const out = resolve(str("out") ?? keypairPath);
    if (existsSync(out)) throw new Error(`${out} already exists; not overwriting it. Pass --out for another file.`);
    const k = Keypair.generate();
    mkdirSync(dirname(out), { recursive: true });
    writeFileSync(out, keypairToJson(k), { mode: 0o600 });
    print(
      `Agent key saved to ${out}\nPublic key: ${k.publicKey.toBase58()}\n\nPaste the public key into "Give an agent a budget" on the Agents page.\nThe agent pays its own network fees, so send this key a little SOL (devnet: solana airdrop 1 ${k.publicKey.toBase58()} -u devnet).`,
      { publicKey: k.publicKey.toBase58(), file: out },
    );
    return;
  }

  const connection = new Connection(rpc, "confirmed");
  const chain = new ChainSource(connection);
  const agent = loadKey();
  const swigAddr = new PublicKey(need("swig"));

  if (cmd === "status") {
    const { mint, decimals } = await collateralOf(chain, str("market"));
    const m = await loadMandate(connection, swigAddr, agent.publicKey, mint);
    const slot = BigInt(await connection.getSlot("confirmed"));
    const problem = checkMandate(m.view, 1n, slot);
    const left = m.view.expirySlot > slot ? Number(m.view.expirySlot - slot) : 0;
    const perSlot = await measureSlotSeconds(connection);
    print(
      [
        `Wallet ${m.wallet.toBase58()} (role ${m.roleId})`,
        `Budget left: ${fmt(m.view.remaining, decimals)}`,
        m.view.expirySlot > 0n ? `Time window: ${left > 0 ? `about ${(left * perSlot / 3600).toFixed(1)} h left (${left} slots)` : "ended"}` : "Time window: none set",
        problem ? `Can trade now: no. ${problem}` : "Can trade now: yes",
      ].join("\n"),
      { wallet: m.wallet.toBase58(), roleId: m.roleId, remaining: m.view.remaining, expirySlot: m.view.expirySlot, slot, canTrade: !problem, problem },
    );
    return;
  }

  if (cmd === "trade") {
    const market = need("market");
    const side = need("side").toLowerCase();
    if (side !== "yes" && side !== "no") throw new Error("--side is yes or no.");
    const { mint, decimals } = await collateralOf(chain, market);
    const budget = parseAmount(need("budget"), decimals);
    if (!budget || budget <= 0n) throw new Error("--budget is an amount of USDC, like 5 or 2.50.");
    const slippageBps = Number(str("slippage-bps") ?? 100);
    const m = await loadMandate(connection, swigAddr, agent.publicKey, mint);
    const problem = checkMandate(m.view, budget, BigInt(await connection.getSlot("confirmed")));
    if (problem) throw new Error(problem);

    let inner;
    let via: "gateway" | "chain" = "chain";
    if (gateway) {
      try {
        const r = await fetch(`${gateway}/v1/tx/order`, {
          method: "POST",
          headers: { "content-type": "application/json" },
          body: JSON.stringify({ owner: m.wallet.toBase58(), market, side, action: "buy", budget: Number(budget), slippage_bps: slippageBps }),
        });
        if (!r.ok) throw new Error(await r.text());
        // The placement fee comes out of the budget, so the limit can be at most what's left.
        const fee = BigInt((await chain.getMarket(market)).market.order_fee ?? 0);
        inner = ordersFromUnsigned(((await r.json()) as { transaction: string }).transaction, m.wallet, {
          market,
          side,
          isBuy: true,
          maxLimit: budget > fee ? budget - fee : 0n,
        });
        via = "gateway";
      } catch (e) {
        if (!json) console.error(`Gateway did not build the order (${e instanceof Error ? e.message.slice(0, 120) : e}); building it from chain instead.`);
      }
    }
    let shares: bigint | null = null;
    if (!inner) {
      const built = await buildOrderLocally(chain, m.wallet, market, side, budget, slippageBps);
      inner = built.ixs;
      shares = built.quote.shares;
    }
    const tx = await agentTransaction(m, agent.publicKey, inner);
    const res = await send(connection, agent, tx);
    const limit = orderLimit(inner[0]).limit;
    print(
      res.simulated
        ? `Dry run: the order would go through (${res.units ?? "?"} compute units). Nothing was sent.`
        : `Order placed for the owner's wallet: buy ${side.toUpperCase()} spending at most ${fmt(limit, decimals)} plus the market's placement fee (burned).\nTransaction: ${res.signature}\nIt fills when the batch clears; a keeper delivers the shares to the wallet.`,
      { ...res, wallet: m.wallet.toBase58(), market, side, limit, shares, built: via },
    );
    return;
  }

  if (cmd === "wrap") {
    const raw = need("tx");
    const b64 = raw === "-" ? readFileSync(0, "utf8") : raw;
    const wallet = await walletAddressOf(await fetchSwig(connection, swigAddr));
    const inner = ordersFromUnsigned(b64, wallet);
    // The budget is in the market's collateral: read the mandate again for that mint.
    const marketKey = inner[0].keys[1].pubkey.toBase58();
    const { mint, decimals } = await collateralOf(chain, marketKey);
    const m = await loadMandate(connection, swigAddr, agent.publicKey, mint);
    const spend = inner.reduce((s, ix) => s + (orderLimit(ix).isBuy ? orderLimit(ix).limit : 0n), 0n);
    const problem = checkMandate(m.view, spend, BigInt(await connection.getSlot("confirmed")));
    if (problem) throw new Error(problem);
    const res = await send(connection, agent, await agentTransaction(m, agent.publicKey, inner));
    print(res.simulated ? "Dry run: the order would go through. Nothing was sent." : `Order sent for the owner's wallet, spending at most ${fmt(spend, decimals)}.\nTransaction: ${res.signature}`, {
      ...res,
      wallet: m.wallet.toBase58(),
      market: marketKey,
      limit: spend,
    });
    return;
  }

  throw new Error(`Unknown command "${cmd}".\n\n${HELP}`);
}

main().catch((e) => {
  const msg = e instanceof Error ? e.message : String(e);
  if (json) console.log(JSON.stringify({ error: msg }));
  else console.error(msg);
  process.exit(1);
});
