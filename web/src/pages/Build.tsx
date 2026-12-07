import { ArrowSquareOut, Binoculars, Browsers, CaretDown, ChartLineUp, Gavel, Robot, ShieldCheck, Stack, Wrench } from "@phosphor-icons/react";
import { ReactNode, useEffect, useRef, useState } from "react";
import { Link } from "react-router";
import { ExplorerLink } from "../components/bits";
import { CodeBlock } from "../components/CodeBlock";
import { CASH, PUSDC_MINT } from "../lib/cash";
import { config } from "../lib/config";
import { PROGRAM_ID } from "../lib/constants";
import { scrollToSection } from "../lib/scroll";

const REPO = "https://github.com/metavert-io/predicant";
const doc = (path: string) => `${REPO}/blob/main/${path}`;

const SECTIONS: Array<[string, string]> = [
  ["what", "What you can build"],
  ["trust", "What you can rely on"],
  ["lifecycle", "A market's life"],
  ["accounts", "Accounts and addresses"],
  ["money", "Where the money goes"],
  ["events", "Events"],
  ["integrate", "Ways in, with code"],
  ["reference", "Reference"],
];

const sectionHref = (id: string) => `#/build?section=${encodeURIComponent(id)}`;

function Section({ id, title, lead, children }: { id: string; title: string; lead?: ReactNode; children: ReactNode }) {
  return (
    <section id={id} className="scroll-mt-[104px] border-t border-line py-12" aria-labelledby={`${id}-h`}>
      <h2 id={`${id}-h`} className="text-[30px] leading-tight">
        {title}
      </h2>
      {lead && <p className="mt-3 max-w-[68ch] text-[17px] leading-relaxed text-soft">{lead}</p>}
      <div className="mt-7 min-w-0">{children}</div>
    </section>
  );
}

function Mono({ children }: { children: ReactNode }) {
  return <span className="num text-[0.92em] text-ink [overflow-wrap:anywhere]">{children}</span>;
}

function Ext({ href, children }: { href: string; children: ReactNode }) {
  return (
    <a className="link inline-flex items-center gap-1" href={href} target="_blank" rel="noopener noreferrer">
      {children}
      <ArrowSquareOut size={13} aria-hidden />
    </a>
  );
}

const IDEAS: Array<{ icon: ReactNode; title: string; body: ReactNode }> = [
  {
    icon: <ChartLineUp size={22} aria-hidden />,
    title: "Trading bots and market makers",
    body: (
      <>
        Quote with the same clearing maths the program runs, place orders in the open batch and manage exposure. The CLI&apos;s <Mono>predicant mm</Mono> is a working
        example for SOL/USD price markets.
      </>
    ),
  },
  {
    icon: <Robot size={22} aria-hidden />,
    title: "AI agents",
    body: (
      <>
        Give an agent the gateway&apos;s MCP server: it finds markets, quotes and gets back unsigned transactions it signs with its own key, within a budget you set.
      </>
    ),
  },
  {
    icon: <Browsers size={22} aria-hidden />,
    title: "Your own front end",
    body: <>Every action is one instruction anyone can build. This app is one client; a wallet, a sports site or a game can be another, with no permission needed.</>,
  },
  {
    icon: <Binoculars size={22} aria-hidden />,
    title: "Analytics and dashboards",
    body: <>Accounts and events are public. Index them yourself or read a gateway&apos;s trades, history, integrity and stats endpoints.</>,
  },
  {
    icon: <Stack size={22} aria-hidden />,
    title: "Market creation tools",
    body: <>Create markets from your own data: price markets on Pyth feeds, or web markets that name their sources and witnesses. The creator funds the market and earns its trading fees.</>,
  },
  {
    icon: <Gavel size={22} aria-hidden />,
    title: "Keepers and witnesses",
    body: (
      <>
        Keepers clear batches, deliver orders, post readings and settle markets for a share of fees and bounties. Witnesses stake SOL and sign what public web pages show, for
        a fixed fee per reading.
      </>
    ),
  },
];

/** The stages of a market, in order, with the instructions that move it on and who sends them. */
const STAGES: Array<{ title: string; ixs: string[]; who: string; body: ReactNode }> = [
  {
    title: "Create",
    ixs: ["create_market"],
    who: "The creator",
    body: (
      <>
        A market is a typed rule fixed at creation. Its <Mono>event_id</Mono> must equal sha256 of the rule&apos;s borsh bytes, and the market&apos;s address is derived from
        it and the creator, so the rule can never change. Price markets then need witnesses to show the token trades enough (<Mono>check_volume</Mono>) and a fresh Pyth
        price as the opening price (<Mono>record_open_price</Mono>).
      </>
    ),
  },
  {
    title: "Open",
    ixs: ["open_market"],
    who: "The creator",
    body: (
      <>
        Creates the market&apos;s token accounts and funds them: the LMSR subsidy goes to the vault (it is the most the market maker can ever lose, fixed before opening),
        and the keeper bounty, witness budget and clearing reserve go to escrow. A web market&apos;s money is capped at 20 times its cheapest quorum of witnesses&apos; stake.
      </>
    ),
  },
  {
    title: "Trade in batches",
    ixs: ["place_order", "clear_batch", "claim_order", "close_batch", "sets"],
    who: "Traders, then anyone",
    body: (
      <>
        Orders join the open batch (up to 32, for <Mono>batch_slots</Mono> slots) with a limit: buys escrow their collateral, sells escrow their shares. Once the batch closes,
        anyone clears it: every filled order on a side gets the same price from the LMSR, and only orders whose limits can&apos;t be met are left out and refunded. Anyone can
        then deliver each order&apos;s shares or collateral. Complete YES + NO sets can be minted or turned in at exactly 1 each, without moving the price.
      </>
    ),
  },
  {
    title: "Observe",
    ixs: ["observe_pyth", "observe_web", "contradict_web", "observe_account"],
    who: "Anyone",
    body: (
      <>
        After close, a price market takes three verified Pyth readings (at close, +30 s and +60 s) and settles on their median. A web market takes evidence signed by{" "}
        <Mono>threshold</Mono> of its listed witnesses (n ≥ 3f + 1, a claim needs n − f); during the challenge window, f + 1 witnesses reading the opposite make it settle
        INVALID.
      </>
    ),
  },
  {
    title: "Settle",
    ixs: ["settle"],
    who: "Anyone, for the bounty",
    body: (
      <>
        Settles YES or NO from the observation, or INVALID when the readings or evidence never arrived in time (price markets get a day&apos;s grace after the last reading
        was due). INVALID pays each token what the market said it was worth: the YES price averaged over time up to the end of trading.
      </>
    ),
  },
  {
    title: "Redeem and withdraw",
    ixs: ["redeem", "creator_withdraw", "pay_witness"],
    who: "Holders, the creator, witnesses",
    body: (
      <>
        Holders exchange winning tokens for collateral. The creator withdraws trading fees at any time and, after settlement, whatever the vault holds beyond what winning
        tokens can still claim. Witnesses collect their fee for each timely signed reading.
      </>
    ),
  },
];

const ACCOUNTS: Array<[string, string, string]> = [
  ["Market", `["market", event_id, creator]`, "The rule, LMSR state (q_yes, q_no, b), fees, status, outcome, observation and budgets"],
  ["Batch", `["batch", market, batch_id (u64 LE)]`, "Up to 32 orders with their limits; after clearing, each one's state, amount and fee"],
  ["YES / NO mints", `["yes", market] · ["no", market]`, "Token-2022 outcome tokens, minted when orders are delivered or sets are minted"],
  ["Vault", `["vault", market]`, "Collateral backing the outcome tokens: the subsidy plus what trading brought in"],
  ["Fee vault", `["fees", market]`, "Trading fees owed to the market's creator (its liquidity provider)"],
  ["Escrow", `["escrow", market]`, "Buy limits waiting for their batch, placement fees until burned, keeper bounty, witness budget, clearing reserve"],
  ["Share escrow", `["escrow_yes", market] · ["escrow_no", market]`, "Shares offered by sell orders waiting for their batch"],
  ["Price readings", `["readings", market]`, "A price market's three Pyth readings"],
  ["Web proof", `["webproof", market]`, "A web market's posted evidence and challenge state"],
  ["Witness", `["witness", address (20 bytes)]`, "A registered witness: operator, endpoint, SOL stake, unbonding"],
  ["Source", `["source", sha256(host)]`, "A web source's record: what witnesses reported, disagreements, retractions"],
  ["Tags", `["tags", market]`, "1–3 tags the creator attached, once"],
];

const EVENTS: Array<[string, string]> = [
  ["MarketCreated", "creator, close time, b, subsidy, opening price"],
  ["MarketTagged", "a market's tags"],
  ["VolumeChecked / OpenPriceRecorded", "a price market's opening steps"],
  ["OrderPlaced", "owner, side, buy or sell, shares, limit, batch"],
  ["BatchCleared", "prices per side, fills, left out, volume, fees, keeper and reward"],
  ["OrderClaimed", "an order delivered: shares, amount paid or received, fee"],
  ["SetsMinted", "complete sets minted or turned in"],
  ["PriceReadingPosted / Observed", "a reading or observation posted"],
  ["WebProven / WebChallenged", "web evidence posted or challenged"],
  ["Settled", "outcome, value, who settled it and the bounty"],
  ["Redeemed", "tokens turned in and collateral paid"],
  ["WitnessRegistered / WitnessPaid / WitnessSlashed", "the witness registry"],
  ["SourceReported / SourceDisagreement / SourceRetraction", "what witnesses saw at each source"],
];

export function BuildPage() {
  const base = config.gatewayUrl ?? "https://predicant.metavert.io";
  const program = PROGRAM_ID.toBase58();
  const [active, setActive] = useState("");
  const [open, setOpen] = useState(false);
  const body = useRef<HTMLDivElement>(null);

  // Highlight the section being read, as the white paper does.
  useEffect(() => {
    const heads = SECTIONS.map(([id]) => document.getElementById(id)).filter((h): h is HTMLElement => !!h);
    let frame = 0;
    const update = () => {
      frame = 0;
      let current = "";
      for (const h of heads) {
        if (h.getBoundingClientRect().top <= 140) current = h.id;
        else break;
      }
      setActive(current);
    };
    const onScroll = () => {
      if (!frame) frame = requestAnimationFrame(update);
    };
    update();
    window.addEventListener("scroll", onScroll, { passive: true });
    window.addEventListener("resize", onScroll);
    return () => {
      window.removeEventListener("scroll", onScroll);
      window.removeEventListener("resize", onScroll);
      if (frame) cancelAnimationFrame(frame);
    };
  }, []);

  // A shared link (?section=id) opens at that section.
  useEffect(() => {
    const id = new URLSearchParams(window.location.hash.split("?")[1] ?? "").get("section");
    if (!id) return;
    const t = window.setTimeout(() => scrollToSection(id, false), 60);
    return () => window.clearTimeout(t);
  }, []);

  const toc = (onPick?: () => void) => (
    <ol className="grid gap-0.5">
      {SECTIONS.map(([id, text]) => (
        <li key={id}>
          <a
            href={sectionHref(id)}
            className="toc-link"
            aria-current={active === id ? "location" : undefined}
            onClick={(e) => {
              if (e.metaKey || e.ctrlKey || e.shiftKey || e.button !== 0) return;
              e.preventDefault();
              if (onPick) {
                onPick();
                requestAnimationFrame(() => scrollToSection(id));
              } else scrollToSection(id);
            }}
          >
            {text}
          </a>
        </li>
      ))}
    </ol>
  );

  return (
    <div className="wrap pb-8 pt-10 lg:grid lg:grid-cols-[220px_minmax(0,1fr)] lg:gap-16 xl:grid-cols-[240px_minmax(0,1fr)] xl:gap-24">
      <aside className="hidden lg:block" aria-label="Contents">
        <nav className="sticky top-[104px] max-h-[calc(100vh-136px)] overflow-y-auto pb-6">
          <p className="label mb-3">Contents</p>
          {toc()}
        </nav>
      </aside>

      <div className="min-w-0" ref={body}>
        <header className="enter max-w-[860px]">
          <p className="label flex items-center gap-2">
            <Wrench size={16} aria-hidden /> Build on Predicant
          </p>
          <h1 className="mt-3 text-[36px] leading-[1.08] sm:text-[52px]">Build on an open prediction market</h1>
          <p className="mt-5 max-w-[62ch] text-[19px] leading-relaxed text-soft">
            Predicant is one Solana program with no admin key. Its markets, orders and outcomes are public accounts and events, every action is one instruction anyone can send,
            and nothing has to be asked of anyone to build on it.
          </p>
          <div className="mt-7 flex flex-wrap gap-3">
            <a
              href={sectionHref("integrate")}
              className="btn btn--primary"
              onClick={(e) => {
                if (e.metaKey || e.ctrlKey || e.shiftKey || e.button !== 0) return;
                if (scrollToSection("integrate")) e.preventDefault();
              }}
            >
              Start with code
            </a>
            <a className="btn btn--secondary" href={REPO} target="_blank" rel="noopener noreferrer">
              Source on GitHub <ArrowSquareOut size={15} aria-hidden />
            </a>
          </div>
          <dl className="mt-8 grid gap-x-8 gap-y-3 border-t border-line pt-5 text-[14px] sm:grid-cols-3">
            <div className="min-w-0">
              <dt className="label">Program</dt>
              <dd className="mt-1">
                <ExplorerLink id={program} />
              </dd>
            </div>
            <div>
              <dt className="label">Network</dt>
              <dd className="mt-1 text-ink">Solana {config.cluster}</dd>
            </div>
            <div>
              <dt className="label">Licence</dt>
              <dd className="mt-1 text-ink">MIT</dd>
            </div>
          </dl>
        </header>

        <div className="card mt-8 lg:hidden">
          <button type="button" className="flex min-h-[52px] w-full items-center justify-between px-5 text-left text-[16px] font-medium" aria-expanded={open} aria-controls="build-toc" onClick={() => setOpen((o) => !o)}>
            Contents
            <CaretDown size={18} aria-hidden style={{ transform: open ? "rotate(180deg)" : undefined, transition: "transform 150ms var(--ease)" }} />
          </button>
          <nav id="build-toc" hidden={!open} className="border-t border-line px-3 py-3" aria-label="Contents">
            {toc(() => setOpen(false))}
          </nav>
        </div>

        <div className="mt-10">
          <Section id="what" title="What you can build" lead="Anything that reads markets, trades in them, creates them or helps settle them. Some starting points:">
            <ul className="grid gap-4 sm:grid-cols-2 xl:grid-cols-3">
              {IDEAS.map((i) => (
                <li key={i.title} className="card p-5">
                  <span className="grid h-10 w-10 place-items-center rounded-md" style={{ color: "var(--p-accent)", background: "color-mix(in oklab, var(--p-accent) 12%, transparent)" }}>
                    {i.icon}
                  </span>
                  <h3 className="mt-4 text-[18px] leading-snug">{i.title}</h3>
                  <p className="mt-2 text-[15px] leading-relaxed text-soft">{i.body}</p>
                </li>
              ))}
            </ul>
          </Section>

          <Section id="trust" title="What you can rely on">
            <ul className="grid max-w-[72ch] gap-4 text-[16px] leading-relaxed text-soft">
              {[
                [
                  "No admin key.",
                  "The program has no administrator, pause, fee switch or protocol wallet. Nobody can stop a market, change its rule or move its money.",
                ],
                ["Code settles.", "Outcomes come from Pyth readings verified on-chain or from witness-signed web evidence under each market's declared fault tolerance. Nobody votes."],
                [
                  "The chain is the source of truth.",
                  "A gateway's database is a cache rebuilt from Solana, so any two gateways agree. Anyone can run one, and this app works without one.",
                ],
                [
                  "Writes come back unsigned.",
                  "A gateway builds transactions but never holds keys. Check what it built before you sign (see Ways in).",
                ],
                [
                  "One honest caveat.",
                  "On devnet the program is still upgradeable, so until its upgrade authority is removed you also trust whoever holds it. The plan is to make it final; every deployed build can be checked against the source (see Reference).",
                ],
              ].map(([b, t]) => (
                <li key={b} className="flex gap-3">
                  <ShieldCheck size={20} className="mt-1 shrink-0" style={{ color: "var(--p-accent)" }} aria-hidden />
                  <span>
                    <span className="font-medium text-ink">{b}</span> {t}
                  </span>
                </li>
              ))}
            </ul>
          </Section>

          <Section id="lifecycle" title="A market's life" lead="Six stages, each moved on by a few instructions. Most can be sent by anyone, and the program pays whoever does the work.">
            <ol className="relative grid gap-0">
              {STAGES.map((s, i) => (
                <li key={s.title} className="relative grid grid-cols-[40px_minmax(0,1fr)] gap-x-4 pb-8 last:pb-0 sm:grid-cols-[48px_minmax(0,1fr)]">
                  {i < STAGES.length - 1 && <span className="absolute bottom-0 left-[19px] top-10 w-[2px] sm:left-[23px] sm:top-12" style={{ background: "var(--line)" }} aria-hidden />}
                  <span
                    className="num relative grid h-10 w-10 place-items-center rounded-full text-[15px] sm:h-12 sm:w-12 sm:text-[17px]"
                    style={{ border: "1px solid var(--line-strong)", background: "var(--p-surface)", color: "var(--p-accent)" }}
                    aria-hidden
                  >
                    {i + 1}
                  </span>
                  <div className="min-w-0 pt-1.5 sm:pt-2.5">
                    <div className="flex flex-wrap items-baseline gap-x-3 gap-y-1">
                      <h3 className="text-[20px] leading-snug">{s.title}</h3>
                      <span className="text-[13px] text-muted">{s.who}</span>
                    </div>
                    <p className="mt-2 flex flex-wrap gap-1.5">
                      {s.ixs.map((x) => (
                        <span key={x} className="num rounded-sm px-2 py-0.5 text-[13px]" style={{ background: "color-mix(in oklab, var(--p-ink) 7%, var(--p-bg))", color: "var(--p-ink)" }}>
                          {x}
                        </span>
                      ))}
                    </p>
                    <p className="mt-3 max-w-[70ch] text-[15px] leading-relaxed text-soft">{s.body}</p>
                  </div>
                </li>
              ))}
            </ol>
          </Section>

          <Section
            id="accounts"
            title="Accounts and addresses"
            lead={
              <>
                Every account is a program-derived address under the program id, so a client can work out any address from the market alone. Read them with{" "}
                <Mono>getProgramAccounts</Mono> and decode them with the IDL.
              </>
            }
          >
            <div className="card overflow-x-auto" role="region" aria-label="Accounts" tabIndex={0}>
              <table className="w-full min-w-[680px] text-left text-[14px]">
                <thead>
                  <tr className="text-[13px] text-muted">
                    <th className="px-5 py-3 font-medium">Account</th>
                    <th className="px-3 py-3 font-medium">Seeds</th>
                    <th className="px-5 py-3 font-medium">Holds</th>
                  </tr>
                </thead>
                <tbody>
                  {ACCOUNTS.map(([name, seeds, holds]) => (
                    <tr key={name} className="border-t border-line align-top">
                      <td className="whitespace-nowrap px-5 py-3 text-[15px] text-ink">{name}</td>
                      <td className="num px-3 py-3 text-[13px]" style={{ color: "var(--p-accent)" }}>
                        {seeds}
                      </td>
                      <td className="px-5 py-3 text-soft">{holds}</td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
            <p className="mt-4 max-w-[70ch] text-[15px] text-soft">
              Helpers that derive all of these: <Mono>predicant_sdk::pda</Mono> in Rust (<Mono>pda::market</Mono>, <Mono>pda::batch</Mono>, <Mono>pda::vault</Mono>, …) and{" "}
              <Mono>web/src/lib/pda.ts</Mono> in TypeScript (<Mono>marketPda</Mono>, <Mono>batchPda</Mono>, <Mono>vaultPda</Mono>, …).
            </p>
          </Section>

          <Section id="money" title="Where the money goes" lead="Every flow is fixed by the program. None of it goes to Predicant.">
            <dl className="grid gap-px overflow-hidden rounded-lg border border-line sm:grid-cols-2" style={{ background: "var(--line)" }}>
              {[
                ["Trading fees", "Each market's fee rate (fee_bps) on filled orders goes to its fee vault for the creator, its liquidity provider, less 20% to whoever clears the batch."],
                ["Clearing reward", "A batch with at least one fill also pays its clearer the market's clearing reward, from the reserve the creator funded, while it lasts."],
                ["Placement fee", "Every order pays the market's order_fee whether it fills or not, so nobody can fill a batch's 32 places for free. It is burned."],
                ["Settlement bounty", "Whoever settles the market is paid its keeper bounty, funded at opening."],
                ["Witness fees", "Each listed witness is paid a fixed fee for one timely signed reading, from the witness budget, whatever it reported."],
                ["Slashing", "A witness that signs two contradicting statements about the same fetch loses its stake: half to whoever reported it, half burned."],
                ["Complete sets", "One YES plus one NO is always worth exactly 1 collateral: mint or turn them in at that price, any time before settlement."],
                ["Leftovers", "After settlement the creator takes back what the vault holds beyond what winning tokens can claim, plus unspent reserves."],
              ].map(([t, d]) => (
                <div key={t} className="p-5" style={{ background: "var(--p-surface)" }}>
                  <dt className="text-[16px] text-ink">{t}</dt>
                  <dd className="mt-1.5 text-[15px] leading-relaxed text-soft">{d}</dd>
                </div>
              ))}
            </dl>
          </Section>

          <Section
            id="events"
            title="Events"
            lead={
              <>
                The program emits Anchor events in its transaction logs (<Mono>Program data: …</Mono>). Decode them with the IDL&apos;s event coder, and only trust lines logged
                inside Predicant&apos;s own invocation: another program can log the same bytes.
              </>
            }
          >
            <ul className="grid gap-x-8 gap-y-3 md:grid-cols-2">
              {EVENTS.map(([n, d]) => (
                <li key={n} className="min-w-0 border-b border-line pb-3">
                  <span className="num block break-words text-[14px]" style={{ color: "var(--p-accent)" }}>
                    {n}
                  </span>
                  <span className="mt-0.5 block text-[15px] text-soft">{d}</span>
                </li>
              ))}
            </ul>
          </Section>

          <Section
            id="integrate"
            title="Ways in, with code"
            lead={
              <>
                Pick the layer that suits you. Amounts are integers in base units ({CASH} has 6 decimals, so 1,000,000 is $1); prices run from 0 to 1. The full API is on the{" "}
                <Link className="link" to="/agents">
                  API page
                </Link>{" "}
                and in <Ext href={doc("docs/API.md")}>docs/API.md</Ext>.
              </>
            }
          >
            <div className="grid gap-10">
              <Way title="Command line" note={<>Every action, with JSON output for scripts. It also runs the keeper (<Mono>predicant keeper</Mono>) and market-maker (<Mono>predicant mm</Mono>) bots.</>}>
                <CodeBlock
                  label="CLI"
                  code={`curl -fsSL https://predicant.metavert.io/install.sh | sh
predicant wallet new
predicant faucet claim                         # 100 ${CASH} on devnet
predicant markets --json
predicant quote <market> yes --shares 25 --json
predicant buy <market> yes --budget 5 --json   # joins the open batch
predicant positions --json
predicant redeem <market>                      # after it settles`}
                />
              </Way>

              <Way title="REST: read, quote, build, send" note="Reads say which slot they reflect. Builders return unsigned base64 transactions: sign them yourself, then send them through any RPC or the gateway.">
                <CodeBlock
                  label="REST"
                  code={`GW=${base}

curl "$GW/v1/markets?status=open&limit=20"
curl "$GW/v1/quote?market=<address>&side=yes&action=buy&budget=5000000"

# An unsigned order for <wallet>: 5 ${CASH} of YES, 1% price protection
curl -X POST "$GW/v1/tx/order" -H 'content-type: application/json' \\
  -d '{"owner":"<wallet>","market":"<address>","side":"yes","action":"buy","budget":5000000,"slippage_bps":100}'
# -> { "transaction": "<base64>", "batch_id": …, "quote": {…}, "limit": …, "order_fee": … }

# After signing: send it (or use your own RPC)
curl -X POST "$GW/v1/tx/send" -H 'content-type: application/json' \\
  -d '{"transaction":"<signed base64>"}'`}
                />
              </Way>

              <Way title="Live stream" note="A WebSocket of program events and market changes as the gateway indexes them.">
                <CodeBlock
                  label="WebSocket"
                  code={`const ws = new WebSocket("${base.replace(/^http/, "ws")}/v1/stream");
ws.onmessage = (e) => {
  const m = JSON.parse(e.data);
  // m.type: "market" | "order_placed" | "batch_cleared" | "order_claimed" | "observed" | "settled" | "redeemed" | …
  if (m.type === "batch_cleared") console.log(m.market, m.slot);
};`}
                />
              </Way>

              <Way title="MCP for AI agents" note="Streamable HTTP. Tools include find_markets, describe_market, quote, build_order, build_settle and positions; build tools return unsigned transactions.">
                <CodeBlock label="MCP client configuration" code={JSON.stringify({ mcpServers: { predicant: { type: "http", url: `${base}/mcp` } } }, null, 2)} />
              </Way>

              <Way title="Rust" note={<>The <Mono>predicant-sdk</Mono> crate has PDAs, instruction builders, account decoding and quotes with the program&apos;s own clearing code. This is how the CLI buys.</>}>
                <CodeBlock
                  label="Rust SDK"
                  code={`use predicant_sdk::{client, ix::{self, MarketKeys}, quote, rpc::Rpc, side, tx};

let rpc = Rpc::new("https://api.devnet.solana.com");
let key = client::parse_pubkey("<market>").map_err(anyhow::Error::msg)?;
// wallet: your solana Keypair
let m = client::market(&rpc, &key).await?.expect("no such market");
let slot = rpc.slot("confirmed").await?;
let open = client::open_batch(&rpc, &key, &m, slot).await?;

// 25 YES shares (6 decimals), 1% price protection
let q = quote::quote(&m, open.as_ref(), side::YES, true, 25_000_000, 100).expect("no fill possible");
let k = MarketKeys::from_market(key, &m);
let batch_id = client::batch_for_new_order(&m, slot);
let order = ix::place_order(&k, &wallet.pubkey(), batch_id, side::YES, true, q.shares, q.suggested_limit);
let sent = tx::send(&rpc, &[order], &wallet, &[], false).await?;`}
                />
              </Way>

              <Way
                title="TypeScript, straight from Solana"
                note={
                  <>
                    No gateway needed: load the IDL (<Mono>web/src/idl/predicant.json</Mono> in the repo) into Anchor and read accounts and events. This app does exactly this
                    when no gateway answers.
                  </>
                }
              >
                <CodeBlock
                  label="TypeScript"
                  code={`import { Program, type Idl } from "@anchor-lang/core";
import { Connection } from "@solana/web3.js";
import idl from "./predicant.json";

const connection = new Connection("https://api.devnet.solana.com", "confirmed");
const program = new Program(idl as Idl, { connection } as never);

const markets = await program.account.market.all();  // every Market, decoded
const ev = program.coder.events.decode(programDataLine); // "Program data: …" from Predicant's own frame`}
                />
              </Way>

              <Way
                title="Check before you sign"
                note={
                  <>
                    Anyone can run a gateway, so never sign what one returns without reading it. This app checks every gateway-built transaction with{" "}
                    <Mono>checkBuilt</Mono> (<Mono>web/src/lib/txcheck.ts</Mono>): the fee payer is you, only the expected programs run, the Predicant instruction is the one you
                    asked for, on your market, for your wallet, with your amounts, and compute and priority fees stay under caps. Copy it, or do the same in your language.
                  </>
                }
              >
                <CodeBlock
                  label="Check a built transaction"
                  code={`import { Transaction } from "@solana/web3.js";
import { checkBuilt } from "./txcheck";

const { transaction } = await (await fetch(\`\${GW}/v1/tx/order\`, { method: "POST", body, headers })).json();
const tx = Transaction.from(Buffer.from(transaction, "base64"));
// market: the MarketView from /v1/markets/{address}; shares and limit as bigints, from the response's quote and limit
checkBuilt({ type: "order", owner, market, batchId, side: "yes", action: "buy", shares, limit, slippageBps: 100 }, [tx]); // throws if anything is off
const signed = await wallet.signTransaction(tx);`}
                />
              </Way>

              <Way title="Run a witness" note="Witnesses fetch public pages themselves, apply a market's check and sign what they saw. Stake at least 0.1 SOL; unbonding takes 7 days.">
                <CodeBlock
                  label="Witness"
                  code={`predicant witness keygen ~/.config/predicant/witness.key
predicant witness register --key-file ~/.config/predicant/witness.key \\
  --name "My witness" --endpoint https://witness.example.org --stake 0.5
# then run the predicant-witness service with that key, behind HTTPS`}
                />
              </Way>
            </div>
          </Section>

          <Section id="reference" title="Reference">
            <dl className="grid max-w-[880px] gap-x-10 gap-y-6 text-[15px] sm:grid-cols-[180px_minmax(0,1fr)]">
              <dt className="label pt-0.5">Program id</dt>
              <dd className="min-w-0">
                <span className="num break-all text-ink">{program}</span>{" "}
                <span className="ml-1 inline-block">
                  <ExplorerLink id={program}>Explorer</ExplorerLink>
                </span>
              </dd>
              <dt className="label pt-0.5">IDL</dt>
              <dd className="min-w-0 text-soft">
                <Mono>web/src/idl/predicant.json</Mono> in the repo, and on-chain: <Mono>anchor idl fetch {program} --provider.cluster devnet</Mono>
              </dd>
              <dt className="label pt-0.5">Verified build</dt>
              <dd className="min-w-0 text-soft">
                The <Ext href={`${REPO}/actions/workflows/verified-build.yml`}>Verified build</Ext> workflow rebuilds any commit in the pinned solana-verifiable-build image and
                prints the program&apos;s SHA-256; compare it with <Mono>solana-verify get-program-hash -u devnet {program}</Mono>.
              </dd>
              <dt className="label pt-0.5">Devnet money</dt>
              <dd className="min-w-0 text-soft">
                {CASH} (<Mono>{PUSDC_MINT}</Mono>) from the{" "}
                <Link className="link" to="/faucet">
                  Faucet
                </Link>{" "}
                or <Mono>predicant faucet claim</Mono>; devnet SOL from <Ext href="https://faucet.solana.com">faucet.solana.com</Ext>.
              </dd>
              <dt className="label pt-0.5">Read more</dt>
              <dd className="min-w-0">
                <ul className="grid gap-1.5 text-soft">
                  <li>
                    <Link className="link" to="/whitepaper">
                      White paper
                    </Link>{" "}
                    — the design and its reasoning
                  </li>
                  <li>
                    <Ext href={doc("docs/ARCHITECTURE.md")}>Architecture</Ext> — how the pieces fit
                  </li>
                  <li>
                    <Ext href={doc("docs/API.md")}>API reference</Ext> — every endpoint, message and MCP tool
                  </li>
                  <li>
                    <Ext href={doc("docs/BUILDING-ON-PREDICANT.md")}>Building on Predicant</Ext> — reading Predicant from another program, with the badges program as the
                    worked example
                  </li>
                  <li>
                    <Ext href={doc("SECURITY.md")}>Security policy</Ext> — how to report a problem
                  </li>
                </ul>
              </dd>
            </dl>
          </Section>
        </div>
      </div>
    </div>
  );
}

function Way({ title, note, children }: { title: string; note: ReactNode; children: ReactNode }) {
  return (
    <div className="grid min-w-0 gap-4">
      <div className="min-w-0 max-w-[720px]">
        <h3 className="text-[20px] leading-snug">{title}</h3>
        <p className="mt-2 text-[15px] leading-relaxed text-soft">{note}</p>
      </div>
      <div className="min-w-0">{children}</div>
    </div>
  );
}
