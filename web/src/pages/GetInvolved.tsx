import { ArrowRight, ArrowSquareOut, Browsers, ChartLineUp, Gear, GitPullRequest, Globe, Handshake, Robot, ShieldCheck, UsersThree } from "@phosphor-icons/react";
import { ReactNode } from "react";
import { Link } from "react-router";
import { CASH } from "../lib/cash";
import { config } from "../lib/config";
import { PROGRAM_ID } from "../lib/constants";

const REPO = "https://github.com/metavert-io/predicant";

function Mono({ children }: { children: ReactNode }) {
  return <span className="num text-[0.9em] text-ink [overflow-wrap:anywhere]">{children}</span>;
}

/** A card's way in: a page of this app, or a page elsewhere (opens in a new tab). */
type Go = { label: string; to: string } | { label: string; href: string };

interface Role {
  id: string;
  icon: ReactNode;
  title: string;
  what: ReactNode;
  takes: ReactNode;
  pays: ReactNode;
  /** What the pay is on this test network and on a mainnet deployment. */
  net: string;
  steps: ReactNode[];
  go: Go;
  flag?: string;
}

/**
 * Every way to take part, roughly from the easiest to the most involved. What
 * each one pays is what the program does (programs/predicant/src): fees and
 * the clearing reward in clear_batch, the bounty in settle, witness pay in
 * pay_witness, slashing in slash_witness, the creator's take in creator_withdraw.
 */
function roles(): Role[] {
  const devnet = config.cluster !== "mainnet-beta";
  const testPay = devnet ? `On ${config.cluster}: test ${CASH}, with no value. On mainnet: the same rule, in real collateral such as USDC.` : "";
  const noPay = devnet ? `No pay on ${config.cluster} or on mainnet.` : "";
  return [
    {
      id: "trade",
      icon: <ChartLineUp size={22} aria-hidden />,
      title: "Trade and create markets",
      what: "Buy YES or NO in an open market, or create a market and fund its market maker.",
      takes: "A Solana wallet. Creating also takes the market maker's subsidy and small budgets that pay keepers and witnesses.",
      pays: "Each winning token pays 1. A market's creator is its liquidity provider: it gets the trading fees, less 20% to whoever clears each batch, and can withdraw them any time. The subsidy is the most the market maker can lose.",
      net: testPay,
      steps: [
        <>
          Claim test {CASH} on the{" "}
          <Link className="link" to="/faucet">
            Faucet
          </Link>
          .
        </>,
        <>
          Pick a market on{" "}
          <Link className="link" to="/">
            Markets
          </Link>{" "}
          and place an order.
        </>,
        "Or create one: pick what it settles on, fund it, sign.",
      ],
      go: { label: "Create a market", to: "/create" },
    },
    {
      id: "agent",
      icon: <Robot size={22} aria-hidden />,
      title: "Build an AI agent",
      what: "Let an agent find markets, quote and trade through the MCP server.",
      takes: "An agent that speaks MCP, and a passkey (Face ID, Touch ID or a security key) to set its limits.",
      pays: "Whatever its trades win. Solana holds it to the budget and end date your passkey approved; it can't sell or send your tokens anywhere else.",
      net: testPay,
      steps: [
        "Give it a budget and an end date on the API page.",
        <>
          Point it at a gateway&apos;s <Mono>/mcp</Mono>.
        </>,
        <>
          It asks <Mono>build_order</Mono> and signs within the budget.
        </>,
      ],
      go: { label: "Open the API page", to: "/agents" },
    },
    {
      id: "app",
      icon: <Browsers size={22} aria-hidden />,
      title: "Build an app",
      what: "A front end, bot, dashboard or wallet feature on the program. Nobody has to say yes.",
      takes: "REST, WebSocket and MCP from any gateway, the Rust SDK, or the IDL read straight from Solana.",
      pays: "The program pays apps nothing. A gateway you run can sell bulk trade history through x402, to an address you choose.",
      net: devnet ? `On ${config.cluster}: the gateway's test dollar. On mainnet: real USDC.` : "",
      steps: [
        "Read how the program works and where its money goes.",
        "Start from the CLI, REST or TypeScript examples.",
        <>
          Run your own gateway: <Mono>cargo run --release -p predicant-gateway -- serve</Mono>
        </>,
      ],
      go: { label: "Build on Predicant", to: "/build" },
    },
    {
      id: "keeper",
      icon: <Gear size={22} aria-hidden />,
      title: "Run a keeper",
      what: "A bot that clears batches, posts price readings and web evidence, and settles markets.",
      takes: "An always-on machine, the predicant CLI and SOL for transaction fees. By default it stops at 0.05 SOL a pass and 1 SOL an hour.",
      pays: "Whoever clears a batch gets 20% of its trading fees, plus the market's clearing reward while its reserve lasts. The settlement bounty goes to whoever posted the reading, evidence or challenge that decided the market. Delivering orders and paying witnesses earn nothing; it does those only in markets it sponsors.",
      net: testPay,
      steps: [
        "Install the CLI (API page).",
        <>
          <Mono>predicant wallet new</Mono>, then add SOL for fees.
        </>,
        <>
          <Mono>predicant keeper</Mono>
        </>,
      ],
      go: { label: "See where the money goes", to: "/build?section=money" },
    },
    {
      id: "witness",
      icon: <UsersThree size={22} aria-hidden />,
      title: "Run a witness",
      flag: "Most needed",
      what: "Fetch the public pages web markets settle on, and sign what you saw. On devnet every demo witness is run by one operator; independent operators are what make web markets trustworthy.",
      takes: "A server at a public https address, a key you never run in two places, and at least 0.1 SOL staked. It unlocks 7 days after you unbond, once the markets that list you are done.",
      pays: "A fixed fee, once per web market that lists your witness, for one timely signed reading of any result. Creators choose whom to list. Signing two different readings of one fetch loses the whole stake.",
      net: devnet ? `On ${config.cluster}: test ${CASH} fees and a devnet SOL stake. On mainnet: both real.` : "",
      steps: [
        <>
          <Mono>predicant witness keygen witness.key</Mono>
        </>,
        <>
          Build <Mono>predicant-witness</Mono> from the repo and run it with that key, behind https.
        </>,
        <>
          <Mono>predicant witness register</Mono> with a name, endpoint and stake.
        </>,
      ],
      go: { label: "Open Witnesses", to: "/witnesses" },
    },
    {
      id: "sources",
      icon: <Globe size={22} aria-hidden />,
      title: "Vet data sources",
      what: "Check the sites web markets read, and pick good ones when you create a market.",
      takes: "A careful eye. There's no list to get onto: each market's creator names its sources.",
      pays: "Nothing directly. Each site has an on-chain record written only from witness-signed evidence: claims settled YES, disagreements, retractions. Counts, not a rating; it doesn't change how any market settles.",
      net: noPay,
      steps: [
        "Read a site's record on the Sources page.",
        "When you create a market, prefer a data feed to words on a page: pages change more often.",
        <>
          Report a site that misbehaves, or suggest a good feed, in a{" "}
          <a className="link" href={`${REPO}/issues`} target="_blank" rel="noopener noreferrer">
            GitHub issue
          </a>
          .
        </>,
      ],
      go: { label: "Open Sources", to: "/sources" },
    },
    {
      id: "audit",
      icon: <ShieldCheck size={22} aria-hidden />,
      title: "Audit and verify",
      what: "Check that the deployed program is the code in the repository, and look for ways to break it.",
      takes: "Docker, solana-verify and the patience to read Rust.",
      pays: "There's no bug bounty. The program hasn't been audited, and on devnet it can still be upgraded by whoever holds its upgrade authority.",
      net: noPay,
      steps: [
        <>
          Rebuild a commit reproducibly with <Mono>solana-verify build</Mono> (the repo&apos;s Verified build workflow runs the same build).
        </>,
        <>
          Compare with <Mono>solana-verify get-program-hash -u devnet {PROGRAM_ID.toBase58()}</Mono>
        </>,
        "Report a problem privately through a GitHub security advisory.",
      ],
      go: { label: "Read the security policy", href: `${REPO}/blob/main/SECURITY.md` },
    },
    {
      id: "code",
      icon: <GitPullRequest size={22} aria-hidden />,
      title: "Contribute code",
      what: "Improve the program, SDK, CLI, gateway, witness service or this app.",
      takes: "Rust or TypeScript. Everything is MIT licensed.",
      pays: "Nothing. It's open source.",
      net: noPay,
      steps: ["Build and test it with the steps in the README.", "Open an issue, or pick one up.", "Send a pull request; CI runs the tests."],
      go: { label: "Open the repository", href: REPO },
    },
  ];
}

function RoleCard({ r, n }: { r: Role; n: number }) {
  return (
    <li className="card flex min-w-0 flex-col p-5" aria-labelledby={`role-${r.id}`} style={r.flag ? { borderColor: "color-mix(in oklab, var(--p-accent) 55%, transparent)" } : undefined}>
      <div className="flex items-start justify-between gap-3">
        <span className="grid h-10 w-10 shrink-0 place-items-center rounded-md" style={{ color: "var(--p-accent)", background: "color-mix(in oklab, var(--p-accent) 12%, transparent)" }}>
          {r.icon}
        </span>
        {r.flag ? (
          <span className="rounded-sm px-2 py-0.5 text-[12px] font-medium" style={{ color: "var(--p-accent-ink)", background: "var(--p-accent)" }}>
            {r.flag}
          </span>
        ) : (
          <span className="num text-[13px] text-muted" aria-hidden>
            {String(n).padStart(2, "0")}
          </span>
        )}
      </div>
      <h2 id={`role-${r.id}`} className="mt-4 text-[20px] leading-snug">
        {r.title}
      </h2>
      <p className="mt-2 text-[15px] leading-relaxed text-soft">{r.what}</p>

      <dl className="mt-4 grid gap-3 border-t border-line pt-4 text-[14px] leading-relaxed">
        <div>
          <dt className="label">Takes</dt>
          <dd className="mt-0.5 text-soft">{r.takes}</dd>
        </div>
        <div>
          <dt className="label">Pays</dt>
          <dd className="mt-0.5 text-soft">{r.pays}</dd>
          {r.net && <dd className="mt-1.5 text-[13px] text-muted">{r.net}</dd>}
        </div>
        <div>
          <dt className="label">Start</dt>
          <dd className="mt-1">
            <ol className="grid gap-1.5 text-soft">
              {r.steps.map((s, i) => (
                <li key={i} className="grid grid-cols-[18px_minmax(0,1fr)] gap-1.5">
                  <span className="num text-[13px] leading-[1.75] text-muted" aria-hidden>
                    {i + 1}
                  </span>
                  <span className="min-w-0">{s}</span>
                </li>
              ))}
            </ol>
          </dd>
        </div>
      </dl>

      <div className="mt-auto pt-5">
        {"to" in r.go ? (
          <Link to={r.go.to} className="btn btn--secondary btn--sm w-full justify-between">
            {r.go.label}
            <ArrowRight size={15} aria-hidden />
          </Link>
        ) : (
          <a href={r.go.href} target="_blank" rel="noopener noreferrer" className="btn btn--secondary btn--sm w-full justify-between">
            {r.go.label}
            <ArrowSquareOut size={15} aria-hidden />
          </a>
        )}
      </div>
    </li>
  );
}

export function GetInvolvedPage() {
  const list = roles();
  const devnet = config.cluster !== "mainnet-beta";
  return (
    <div className="wrap pb-8 pt-10">
      <header className="enter max-w-[860px]">
        <p className="label flex items-center gap-2">
          <Handshake size={16} aria-hidden /> Get involved
        </p>
        <h1 className="mt-3 text-[36px] leading-[1.08] sm:text-[52px]">Eight ways to take part in Predicant</h1>
        <p className="mt-5 max-w-[64ch] text-[18px] leading-relaxed text-soft">
          The program has no admin and takes no cut. Markets run on the people who trade, build, keep, witness and check them, and the program pays several of those jobs
          itself. They range from a few clicks to a server you look after.
        </p>
      </header>

      {devnet && (
        <p className="card mt-8 max-w-[860px] p-4 text-[15px] leading-relaxed text-soft sm:p-5">
          <span className="font-medium text-ink">This is Solana {config.cluster}, a test network.</span> Everything paid here is test {CASH} and devnet SOL, with no value. The
          same program pays the same roles in real collateral on a mainnet deployment; none exists yet and none is promised (
          <Link className="link" to="/disclaimer">
            disclaimer
          </Link>
          ).
        </p>
      )}

      <ul className="mt-10 grid gap-4 sm:grid-cols-2 xl:grid-cols-4" aria-label="Ways to take part">
        {list.map((r, i) => (
          <RoleCard key={r.id} r={r} n={i + 1} />
        ))}
      </ul>
    </div>
  );
}
