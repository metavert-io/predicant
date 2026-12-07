import { Cube, HandCoins, Robot, Terminal, Plugs } from "@phosphor-icons/react";
import { lazy, ReactNode, Suspense } from "react";
import { ExplorerLink } from "../components/bits";
import { CodeBlock } from "../components/CodeBlock";
import { config } from "../lib/config";
import { PROGRAM_ID } from "../lib/constants";
import { useData } from "../lib/data";
import { CASH } from "../lib/cash";

/** The one-line CLI installer, served by this site. */
const INSTALL_URL = `${window.location.origin}/install.sh`;

// The Swig SDK is only needed here, so it loads with this section.
const AgentBudget = lazy(() => import("../components/AgentBudget").then((m) => ({ default: m.AgentBudget })));

function Way({ icon, title, children }: { icon: ReactNode; title: string; children: ReactNode }) {
  return (
    <section className="grid gap-6 border-t border-line py-12 lg:grid-cols-12">
      <div className="min-w-0 lg:col-span-4">
        <h2 className="flex items-center gap-3 text-[28px]">
          <span style={{ color: "var(--p-accent)" }}>{icon}</span>
          {title}
        </h2>
      </div>
      <div className="grid min-w-0 grid-cols-1 gap-5 lg:col-span-8">{children}</div>
    </section>
  );
}

const TOOLS: Array<[string, string]> = [
  ["find_markets", "Search markets by status, kind or words"],
  ["describe_market", "A market's rule, price, open batch and settlement state"],
  ["verify_market", "Checks from chain data that the rule shown is what settles the market; call it before trading"],
  ["quote", "What an order would cost in the open batch"],
  ["build_order", "An unsigned order transaction"],
  ["build_create_market", "Unsigned transactions that create and fund a market"],
  ["build_settle", "An unsigned settle transaction"],
  ["positions", "An owner's holdings and redeemable winnings"],
];

export function AgentsPage() {
  const { gateway, kind } = useData();
  const base = config.gatewayUrl ?? "http://127.0.0.1:4881";
  const mcp = JSON.stringify({ mcpServers: { predicant: { type: "http", url: `${base}/mcp` } } }, null, 2);

  return (
    <div className="wrap pb-8 pt-10">
      <header className="enter max-w-[820px]">
        <h1 className="text-[40px] leading-[1.05] sm:text-[56px]">An open API for prediction markets, for apps and AI agents</h1>
        <p className="mt-5 text-[18px] leading-relaxed text-soft">
          Every action in Predicant is one Solana instruction. Read and trade through any gateway&apos;s REST and WebSocket API, give an agent the MCP server, script it from
          the command line, or skip all of them and talk to Solana directly. Gateways never hold keys: writes come back unsigned.
        </p>
        <p className="mt-5 flex flex-wrap items-center gap-x-4 gap-y-1 text-[14px] text-muted">
          <span>
            Program <ExplorerLink id={PROGRAM_ID.toBase58()} />
          </span>
          <span>
            {config.gatewayUrl
              ? `Gateway for this page: ${gateway === "up" ? "answering" : gateway === "down" ? "not answering" : "checking"}`
              : kind === "mock"
                ? "Demo build: no gateway"
                : "No gateway configured for this page"}
          </span>
        </p>
      </header>

      <div className="mt-12">
        <Way icon={<HandCoins size={26} aria-hidden />} title="Give an agent a budget">
          <Suspense fallback={<div className="skel h-[180px]" />}>
            <AgentBudget />
          </Suspense>
        </Way>

        <Way icon={<Plugs size={26} aria-hidden />} title="REST and live stream">
          <p className="text-soft">
            Reads include the slot they reflect and every on-chain address involved, so any answer can be checked against RPC. Amounts are integers in base units; prices are 0
            to 1. The full contract is in <span className="num">docs/API.md</span> and at <span className="num">/openapi.json</span>.
          </p>
          <CodeBlock
            label="REST examples"
            code={`# Open markets, newest first
curl ${base}/v1/markets?status=open

# What 25 YES shares cost in the open batch
curl "${base}/v1/quote?market=<address>&side=yes&action=buy&shares=25000000"

# An unsigned order: sign it with your own key, send it to Solana
curl -X POST ${base}/v1/tx/order \\
  -H 'content-type: application/json' \\
  -d '{"owner":"<wallet>","market":"<address>","side":"yes","action":"buy","budget":10000000,"slippage_bps":100}'`}
          />
          <p className="text-soft">
            <span className="num text-ink">GET /v1/stream</span> is a WebSocket: <span className="num">market</span>, <span className="num">order_placed</span>,{" "}
            <span className="num">batch_cleared</span>, <span className="num">observed</span> and <span className="num">settled</span> messages as they happen.
          </p>
        </Way>

        <Way icon={<Robot size={26} aria-hidden />} title="MCP server for agents">
          <p className="text-soft">
            <span className="num text-ink">POST /mcp</span> speaks the Model Context Protocol over streamable HTTP. Build tools return unsigned transactions, so an agent signs
            with its own key and the gateway never can.
          </p>
          <CodeBlock label="MCP client configuration" code={mcp} />
          <ul className="grid gap-2 sm:grid-cols-2">
            {TOOLS.map(([name, what]) => (
              <li key={name} className="rounded-md border border-line p-3">
                <span className="num text-[14px]" style={{ color: "var(--p-accent)" }}>
                  {name}
                </span>
                <span className="mt-1 block text-[15px] text-soft">{what}</span>
              </li>
            ))}
          </ul>
          <p className="text-soft">
            Trading for a person with a budget they gave it above: the agent asks <span className="num text-ink">build_order</span> for an order with the owner set to their
            agent wallet&apos;s funds address, then hands the transaction to the agent tool, which wraps it so the wallet signs within the budget and the agent signs and pays the fee.
          </p>
          <CodeBlock
            label="Send an MCP order under a budget"
            code={`# tx = the "transaction" field from build_order (owner = the funds address)
npx tsx tools/agent/cli.ts wrap --swig <agent wallet> --tx "$tx"`}
          />
        </Way>

        <Way icon={<Terminal size={26} aria-hidden />} title="Command line">
          <p className="text-soft">
            The <span className="num text-ink">predicant</span> CLI covers every action, prints JSON with <span className="num">--json</span>, and runs the keeper and
            market-maker bots that clear batches and post readings for a share of fees and bounties.
          </p>
          <CodeBlock label="Install (macOS or Linux)" code={`curl -fsSL ${INSTALL_URL} | sh`} />
          <p className="text-[14px] text-soft">
            It downloads the build for your machine (Apple silicon or Intel Mac, Linux x86_64 or arm64), checks its SHA-256 and puts{" "}
            <span className="num text-ink">predicant</span> in <span className="num">~/.local/bin</span>.{" "}
            <a className="link" href={INSTALL_URL} target="_blank" rel="noopener noreferrer">
              Read the script
            </a>{" "}
            before you run it.
          </p>
          <CodeBlock
            label="Get started on devnet"
            code={`predicant wallet new              # a wallet of your own (~/.config/predicant/id.json)
predicant faucet claim            # 100 ${CASH}, once an hour
# devnet SOL for fees: https://faucet.solana.com
predicant wallet show             # address, SOL and ${CASH}
predicant markets                 # what's trading
predicant buy <market> yes --budget 5
predicant --help`}
          />
        </Way>

        <Way icon={<Cube size={26} aria-hidden />} title="No gateway at all">
          <p className="text-soft">
            This page itself works without one. With no gateway, or when it stops answering, it reads market and batch accounts straight from Solana RPC, decodes them with the
            program&apos;s IDL, computes quotes with the same clearing maths the program runs, and builds every transaction in your browser. The source switch in the header
            shows which path you are on.
          </p>
          <CodeBlock
            label="Direct read example"
            code={`// TypeScript: every market, straight from RPC
const markets = await connection.getProgramAccounts(
  new PublicKey("${PROGRAM_ID.toBase58()}"),
  { filters: [{ memcmp: { offset: 0, bytes: "${Buffer.from([219, 190, 213, 55, 0, 227, 198, 154]).toString("base64")}", encoding: "base64" } }] },
);
const market = program.coder.accounts.decode("market", markets[0].account.data);`}
          />
          <p className="text-soft">
            Anyone can run a gateway: its database is only a cache rebuilt from the chain, so two gateways always agree with each other and with Solana.
          </p>
        </Way>
      </div>
    </div>
  );
}
