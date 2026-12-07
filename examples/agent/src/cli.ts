/**
 * predicant example agent.
 *
 *   npm run agent                                   dry run against the public devnet gateway
 *   npm run agent -- --owner <address>              also build and check each order (still sends nothing)
 *   npm run agent -- --live --keypair agent.json    trade on devnet with the agent's own funded key
 *   npm run agent -- --live --swig <agent wallet address> --funds <funds address>
 *                                                   trade under a person's agent budget (Swig mandate)
 *
 * Options: --gateway <url> (default https://predicant.metavert.io), --max-stake 2 (pUSDC per market),
 * --max-total 5 (pUSDC per pass), --max-markets 3, --min-edge 0.05, --market <address>,
 * --allow-unverified, --llm, --json.
 */
import { spawn } from "node:child_process";
import { existsSync } from "node:fs";
import { homedir } from "node:os";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { formatReport, PUSDC_DEVNET, runOnce, type Deps, type Options } from "./agent.ts";
import { HttpMcp } from "./mcp.ts";
import { isAddress, loadKeypair, signOrder, submit } from "./order.ts";

function parse(argv: string[]): Record<string, string | true> {
  const out: Record<string, string | true> = {};
  for (let i = 0; i < argv.length; i++) {
    const a = argv[i];
    if (!a.startsWith("--")) throw new Error(`unexpected argument "${a}"`);
    const eq = a.indexOf("=");
    if (eq > 0) out[a.slice(2, eq)] = a.slice(eq + 1);
    else if (argv[i + 1] !== undefined && !argv[i + 1].startsWith("--")) out[a.slice(2)] = argv[++i];
    else out[a.slice(2)] = true;
  }
  return out;
}

const here = dirname(fileURLToPath(import.meta.url));

/** Wrap an order under the agent's Swig role and send it, with the repository's agent tool (web/tools/agent). */
function wrapWithMandate(swig: string, keypair: string | undefined, transaction: string): Promise<string> {
  const web = resolve(here, "../../../web");
  if (!existsSync(resolve(web, "node_modules"))) throw new Error(`run "npm ci" in ${web} first: the mandate wrapper lives there`);
  return new Promise((ok, fail) => {
    const env = { ...process.env, ...(keypair ? { PREDICANT_AGENT_KEYPAIR: resolve(keypair) } : {}) };
    const child = spawn("npx", ["tsx", "tools/agent/cli.ts", "wrap", "--swig", swig, "--tx", "-", "--json"], { cwd: web, env, stdio: ["pipe", "pipe", "inherit"] });
    let out = "";
    child.stdout.on("data", (d) => (out += d));
    child.on("error", fail);
    child.on("close", () => {
      try {
        const j = JSON.parse(out.trim().split("\n").filter(Boolean).join("")) as { signature?: string; error?: string };
        if (j.signature) ok(j.signature);
        else fail(new Error(j.error ?? "the mandate wrapper sent nothing"));
      } catch {
        fail(new Error(`the mandate wrapper's answer wasn't JSON: ${out.slice(0, 200)}`));
      }
    });
    child.stdin.end(transaction);
  });
}

async function main() {
  const flags = parse(process.argv.slice(2));
  if (flags.help) {
    console.log((await import("node:fs")).readFileSync(fileURLToPath(import.meta.url), "utf8").split("*/")[0]);
    return;
  }
  const str = (k: string) => (typeof flags[k] === "string" ? (flags[k] as string) : undefined);
  const num = (k: string, d: number) => {
    const v = str(k);
    if (v === undefined) return d;
    const n = Number(v);
    if (!Number.isFinite(n) || n < 0) throw new Error(`--${k} must be a number`);
    return n;
  };
  const gateway = (str("gateway") ?? "https://predicant.metavert.io").replace(/\/+$/, "");
  const live = flags.live === true;
  const swig = str("swig");
  const keypairPath = str("keypair") ?? process.env.PREDICANT_AGENT_KEYPAIR ?? `${homedir()}/.config/predicant/agent.json`;

  // Who the orders are for, and how they get signed.
  let owner = str("owner");
  let send: Deps["send"];
  if (swig) {
    const funds = str("funds");
    if (!funds || !isAddress(funds) || !isAddress(swig)) throw new Error("--swig <agent wallet address> needs --funds <the budget's funds address> (npx tsx tools/agent/cli.ts status prints it)");
    owner = funds;
    send = (tx) => wrapWithMandate(swig, str("keypair"), tx);
  } else if (live || (!owner && existsSync(keypairPath))) {
    if (!existsSync(keypairPath)) throw new Error(`--live needs the agent's key: ${keypairPath} not found (make one with: solana-keygen new -o ${keypairPath})`);
    const key = loadKeypair(keypairPath);
    owner = key.publicKey.toBase58();
    send = (tx) => submit(gateway, signOrder(tx, key));
  }
  if (owner && !isAddress(owner)) throw new Error("--owner is not a Solana address");

  const opts: Options = {
    live,
    owner,
    maxStake: Math.round(num("max-stake", 2) * 1e6),
    maxTotal: Math.round(num("max-total", 5) * 1e6),
    maxMarkets: num("max-markets", 3),
    minEdge: num("min-edge", 0.05),
    minSecondsLeft: 300,
    maxVerify: num("max-verify", 8),
    collateralMint: str("mint") ?? PUSDC_DEVNET,
    allowUnverified: flags["allow-unverified"] === true,
    market: str("market"),
  };
  const deps: Deps = {
    mcp: new HttpMcp(`${gateway}/mcp`),
    now: () => Math.floor(Date.now() / 1000),
    send,
    log: flags.json ? undefined : (l) => console.error(l),
  };
  if (flags.llm) deps.choose = (await import("./llm.ts")).choose;

  const report = await runOnce(opts, deps);
  console.log(flags.json ? JSON.stringify(report, null, 2) : formatReport(report));
}

main().catch((e) => {
  console.error(e instanceof Error ? e.message : String(e));
  process.exit(1);
});
